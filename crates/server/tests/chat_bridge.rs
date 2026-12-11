//! End-to-end integration tests for the chat-app bridge (`plan/35`, API level 39) against
//! loopback stand-in servers. Zero real network calls are made.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use common::TestServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use zerohead_core::{
    Actor, AgentFlagKind, ApprovalDecision, ApprovalStatus, CompanyId, DELETE_AGENT_KIND, Event,
    RpcError, TaskKind, TaskPriority, TaskStatus, WakeReason, now_ms,
};
use zerohead_link::testing::{FakeChannel, FakeService};
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_store::{AgentNoticeParams, ApprovalRequest, NewAgent, NewTask};

#[derive(Default)]
struct TgState {
    expected_token: String,
    updates: VecDeque<Value>,
    sent_messages: Vec<Value>,
    edited_messages: Vec<Value>,
    callback_answers: Vec<Value>,
    next_message_id: i64,
}

struct TelegramStandin {
    url: String,
    state: Arc<Mutex<TgState>>,
    handle: tokio::task::JoinHandle<()>,
}

impl TelegramStandin {
    async fn start(expected_token: &str) -> Self {
        let state = Arc::new(Mutex::new(TgState {
            expected_token: expected_token.to_owned(),
            next_message_id: 100,
            ..Default::default()
        }));
        let app = Router::new()
            .route(
                "/bot{token}/{method}",
                post(
                    |axum::extract::Path((token, method)): axum::extract::Path<(String, String)>,
                     State(st): State<Arc<Mutex<TgState>>>,
                     Json(body): Json<Value>| async move {
                        let mut g = st.lock().unwrap();
                        if token != g.expected_token {
                            return Json(json!({ "ok": false, "description": "Unauthorized" }));
                        }
                        match method.as_str() {
                            "getMe" => Json(json!({
                                "ok": true,
                                "result": { "id": 999, "is_bot": true, "username": "zerohead_test_bot" }
                            })),
                            "deleteWebhook" => Json(json!({ "ok": true, "result": true })),
                            "getUpdates" => {
                                let mut batch = Vec::new();
                                while let Some(u) = g.updates.pop_front() {
                                    batch.push(u);
                                }
                                Json(json!({ "ok": true, "result": batch }))
                            }
                            "sendMessage" => {
                                g.next_message_id += 1;
                                let mid = g.next_message_id;
                                let mut record = body.clone();
                                record["_message_id"] = json!(mid);
                                g.sent_messages.push(record);
                                Json(json!({
                                    "ok": true,
                                    "result": {
                                        "message_id": mid,
                                        "chat": { "id": 4242, "type": "private" },
                                        "text": body["text"]
                                    }
                                }))
                            }
                            "editMessageText" => {
                                g.edited_messages.push(body);
                                Json(json!({ "ok": true, "result": true }))
                            }
                            "answerCallbackQuery" => {
                                g.callback_answers.push(body);
                                Json(json!({ "ok": true, "result": true }))
                            }
                            other => Json(json!({
                                "ok": false,
                                "description": format!("unknown method {other}")
                            })),
                        }
                    },
                ),
            )
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: format!("http://{addr}"),
            state,
            handle,
        }
    }

    fn push_update(&self, update: Value) {
        self.state.lock().unwrap().updates.push_back(update);
    }

    fn sent(&self) -> Vec<Value> {
        self.state.lock().unwrap().sent_messages.clone()
    }

    fn edited(&self) -> Vec<Value> {
        self.state.lock().unwrap().edited_messages.clone()
    }

    fn callback_answers(&self) -> Vec<Value> {
        self.state.lock().unwrap().callback_answers.clone()
    }
}

impl Drop for TelegramStandin {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn wait_for<F>(mut cond: F)
where
    F: FnMut() -> bool,
{
    for _ in 0..100 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition was not met in time");
}

fn hmac_sha256_hex(secret: &str, body: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    let key = secret.as_bytes();
    if key.len() > BLOCK {
        let d = Sha256::digest(key);
        k[..32].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(body);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut s = String::from("sha256=");
    for b in out {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
    }
    s
}

struct RemoteRpc {
    channel: FakeChannel,
    next_id: u64,
}

impl RemoteRpc {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        let mut piece = vec![0x00u8];
        piece.extend_from_slice(text.as_bytes());
        self.channel.send(&piece);
        loop {
            let mut full = Vec::new();
            loop {
                let msg = self
                    .channel
                    .recv(Duration::from_secs(10))
                    .await
                    .expect("remote channel closed");
                let (&flag, body) = msg.split_first().unwrap();
                full.extend_from_slice(body);
                if flag == 0x00 {
                    break;
                }
            }
            let candidates =
                zerohead_link::testing::envelopes(&full).expect("valid connect envelope");
            for item in candidates {
                if item.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    continue;
                }
                return match item["ok"].as_bool() {
                    Some(true) => Ok(item["result"].clone()),
                    _ => Err(serde_json::from_value(item["error"].clone()).unwrap()),
                };
            }
        }
    }
}

#[tokio::test]
async fn telegram_pairing_stranger_drop_mirror_buttons_delete_guard_reply_and_rate_limit() {
    let token = "123456:TEST-TELEGRAM-TOKEN-SECRET";
    let standin = TelegramStandin::start(token).await;
    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);

    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = CompanyId::from(company["company"]["id"].as_str().unwrap());

    // Create an agent Ada.
    let db = server.server.store().company(&company_id).unwrap();
    let ada = db
        .create_agent(NewAgent {
            name: "Ada".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::Process,
            adapter_config: json!({}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
        })
        .unwrap();

    // Configure Telegram with sealed token.
    let configured = client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": token,
                "config": {
                    "enabled": true,
                    "default_company_id": company_id.as_str(),
                    "default_agent_id": ada.id.as_str(),
                    "max_tasks_per_hour": 2
                }
            }),
        )
        .await;
    assert!(!configured.to_string().contains(token));
    let db_bytes = std::fs::read(server.dir.path().join("data/instance.sqlite")).unwrap();
    assert!(
        !db_bytes.windows(token.len()).any(|w| w == token.as_bytes()),
        "bot token must never appear in plaintext in instance.sqlite"
    );

    // Start pairing.
    let pair_res = client
        .ok("chat.pair_start", json!({"platform": "telegram"}))
        .await;
    let code = pair_res["pair"]["code"].as_str().unwrap().to_owned();

    // Group chat attempt with the valid code MUST be dropped.
    standin.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 10,
            "chat": { "id": -100999, "type": "group" },
            "from": { "id": 777, "username": "alice" },
            "text": format!("/pair {code}")
        }
    }));

    // Private DM with valid code succeeds.
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 11,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": format!("/pair {code}")
        }
    }));

    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Paired with zerohead")
        })
    })
    .await;

    // Stranger DM MUST be silently dropped (zero reply).
    let sent_before_stranger = standin.sent().len();
    standin.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 12,
            "chat": { "id": 9999, "type": "private" },
            "from": { "id": 8888, "username": "eve" },
            "text": "/status"
        }
    }));
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        standin.sent().len(),
        sent_before_stranger,
        "stranger must receive zero reply"
    );

    // 1. Outbound mirror: standard Approval gets Approve & Reject buttons.
    db.add_wakeup(&ada.id, None, WakeReason::Manual).unwrap();
    let wakeups = db.pending_wakeups().unwrap();
    let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
    let ap = db
        .request_approval(&ApprovalRequest {
            kind: "external_action".into(),
            title: "Send weekly email".into(),
            details: "Send summary to subscribers".into(),
            agent_id: ada.id.clone(),
            task_id: None,
            run_id: run.id.clone(),
            actor: Actor::Agent(ada.id.clone()).to_string(),
        })
        .unwrap();
    let inbox_items = db.list_inbox_items(false, now_ms()).unwrap().items;
    let ap_item = inbox_items
        .iter()
        .find(|i| i.approval_id.as_ref() == Some(&ap.id))
        .unwrap()
        .clone();
    server.server.engine().publish(
        &company_id,
        Event::InboxUpdated {
            item: Box::new(ap_item),
        },
    );
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Send weekly email")
        })
    })
    .await;

    let ap_msg = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Send weekly email")
        })
        .unwrap();
    let approve_token = ap_msg["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(approve_token.starts_with("cb:"));
    let ap_msg_id = ap_msg["_message_id"].as_i64().unwrap();

    // Tap Approve button -> approves in Engine.
    standin.push_update(json!({
        "update_id": 4,
        "callback_query": {
            "id": "cbq-1",
            "from": { "id": 777, "username": "alice" },
            "message": { "message_id": ap_msg_id, "chat": { "id": 4242, "type": "private" } },
            "data": approve_token
        }
    }));
    wait_for(|| db.get_approval(&ap.id).unwrap().status == ApprovalStatus::Approved).await;

    // Double-tap same token -> idempotent ("Already handled.").
    standin.push_update(json!({
        "update_id": 5,
        "callback_query": {
            "id": "cbq-2",
            "from": { "id": 777, "username": "alice" },
            "message": { "message_id": ap_msg_id, "chat": { "id": 4242, "type": "private" } },
            "data": approve_token
        }
    }));
    wait_for(|| {
        standin
            .callback_answers()
            .iter()
            .any(|a| a["text"].as_str() == Some("Already handled."))
    })
    .await;

    // 2. High-risk delete_agent approval NEVER gets a one-tap Approve button!
    let del_ap = db
        .request_approval(&ApprovalRequest {
            kind: DELETE_AGENT_KIND.into(),
            title: "Delete Ada".into(),
            details: json!({"agent_name": "Ada"}).to_string(),
            agent_id: ada.id.clone(),
            task_id: None,
            run_id: run.id.clone(),
            actor: Actor::Agent(ada.id.clone()).to_string(),
        })
        .unwrap();
    let del_item = db
        .list_inbox_items(false, now_ms())
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.approval_id.as_ref() == Some(&del_ap.id))
        .unwrap();
    server.server.engine().publish(
        &company_id,
        Event::InboxUpdated {
            item: Box::new(del_item),
        },
    );
    wait_for(|| {
        standin
            .sent()
            .iter()
            .any(|m| m["text"].as_str().unwrap_or("").contains("Delete Ada"))
    })
    .await;
    let del_msg = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("Delete Ada"))
        .unwrap();
    assert!(
        del_msg.get("reply_markup").is_none(),
        "delete_agent must NEVER have one-tap inline buttons"
    );
    assert!(
        del_msg["text"]
            .as_str()
            .unwrap()
            .contains("High-risk action")
    );

    // 3. Swipe-reply to a Question Inbox item answers it and edits the message in place.
    let task = db
        .create_task(NewTask {
            title: "Ship release".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(ada.id.clone()),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            blocked_by: vec![],
        })
        .unwrap();
    let flagged = db
        .flag_for_owner(
            AgentNoticeParams {
                agent_id: ada.id.clone(),
                kind: AgentFlagKind::Question,
                title: "Which domain?".into(),
                body: "Should we use zerohead.app?".into(),
                options: vec![],
                task_id: Some(task.id.clone()),
                run_id: None,
                wait: true,
            },
            now_ms(),
        )
        .unwrap();
    server.server.engine().publish(
        &company_id,
        Event::InboxUpdated {
            item: Box::new(flagged.item),
        },
    );
    wait_for(|| {
        standin
            .sent()
            .iter()
            .any(|m| m["text"].as_str().unwrap_or("").contains("Which domain?"))
    })
    .await;
    let q_msg_id = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("Which domain?"))
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();

    standin.push_update(json!({
        "update_id": 6,
        "message": {
            "message_id": 15,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "Yes, use zerohead.app",
            "reply_to_message": { "message_id": q_msg_id }
        }
    }));
    wait_for(|| {
        db.list_comments(&task.id)
            .unwrap()
            .iter()
            .any(|c| c.body.contains("Yes, use zerohead.app"))
    })
    .await;
    // Also verify in-place edit was triggered.
    wait_for(|| {
        standin
            .edited()
            .iter()
            .any(|e| e["message_id"].as_i64() == Some(q_msg_id))
    })
    .await;

    // 4. Quick task creation + rate limit (configured to 2/hour above).
    for (uid, text) in [
        (7, "@Ada First task"),
        (8, "@Ada Second task"),
        (9, "@Ada Third blocked"),
    ] {
        standin.push_update(json!({
            "update_id": uid,
            "message": {
                "message_id": 20 + uid,
                "chat": { "id": 4242, "type": "private" },
                "from": { "id": 777, "username": "alice" },
                "text": text
            }
        }));
    }
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Hourly chat task limit reached")
        })
    })
    .await;

    // 5. WhatsApp webhook signature check (valid vs tampered).
    let wa_secret = "meta-secret-123";
    client
        .ok(
            "chat.configure",
            json!({
                "platform": "whatsapp",
                "access_token": "wa-access-tok",
                "phone_number_id": "100200300",
                "app_secret": wa_secret,
                "verify_token": "wa-verify"
            }),
        )
        .await;
    let wa_pair = client
        .ok("chat.pair_start", json!({"platform": "whatsapp"}))
        .await;
    let wa_code = wa_pair["pair"]["code"].as_str().unwrap().to_owned();
    let wa_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "value": {
                    "messages": [{
                        "id": "wamid.pair1",
                        "from": "15550001111",
                        "type": "text",
                        "text": { "body": format!("/pair {wa_code}") }
                    }]
                }
            }]
        }]
    }))
    .unwrap();

    // Tampered signature must NOT pair.
    assert!(
        server
            .server
            .deliver_whatsapp_hook_for_test(&wa_body, Some("sha256=deadbeef"))
            .await
    );
    let st_before = server
        .server
        .store()
        .get_chat_bridge(zerohead_core::ChatPlatform::Whatsapp)
        .unwrap()
        .unwrap();
    assert!(st_before.paired_chat_id.is_none());

    // Valid signature pairs the wa_id!
    let valid_sig = hmac_sha256_hex(wa_secret, &wa_body);
    assert!(
        server
            .server
            .deliver_whatsapp_hook_for_test(&wa_body, Some(&valid_sig))
            .await
    );
    let st_after = server
        .server
        .store()
        .get_chat_bridge(zerohead_core::ChatPlatform::Whatsapp)
        .unwrap()
        .unwrap();
    assert_eq!(st_after.paired_chat_id.as_deref(), Some("15550001111"));

    let _ = ApprovalDecision::Approved;
    server.stop().await;
}

#[tokio::test]
async fn remote_connect_sessions_refuse_chat_mutations_and_allow_read_only_status() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected stand-in approval");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "desk", &keys)
        .await
        .unwrap();
    let stored = StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: now_ms(),
    };
    let server = TestServer::start_with(|config| {
        connect_link::save(&config.home, &stored).unwrap();
    })
    .await;

    let mut local = server.client().await;
    for _ in 0..80 {
        let st = local.ok("connect.status", json!({})).await;
        if st["relay"] == "online" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let phone = service.add_device("phone");
    let channel = service.connect(&phone);
    let mut remote = RemoteRpc {
        channel,
        next_id: 0,
    };

    // chat.status is allowed read-only remotely.
    let st = remote.call("chat.status", json!({})).await.unwrap();
    assert_eq!(st["channels"].as_array().unwrap().len(), 3);

    // Every mutating/config/pairing method is refused remotely.
    for (method, params) in [
        (
            "chat.configure",
            json!({"platform": "telegram", "bot_token": "123:abc"}),
        ),
        ("chat.remove", json!({"platform": "telegram"})),
        ("chat.pair_start", json!({"platform": "telegram"})),
        ("chat.pair_cancel", json!({"platform": "telegram"})),
        ("chat.unpair", json!({"platform": "telegram"})),
        (
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": true}}),
        ),
    ] {
        let err = remote.call(method, params).await.unwrap_err();
        assert_eq!(
            err.message, "Do this on the computer itself.",
            "method {method} must be refused remotely"
        );
    }

    server.stop().await;
}
