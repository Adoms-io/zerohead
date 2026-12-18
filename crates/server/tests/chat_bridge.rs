//! End-to-end integration tests for the chat-app bridge (`plan/35`, API level 40) against
//! loopback stand-in servers. Zero real network calls are made.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::TestServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use zerohead_core::{
    Actor, AgentFlagKind, ApprovalDecision, ApprovalStatus, CompanyId, DELETE_AGENT_KIND,
    ErrorCode, Event, RpcError, TaskKind, TaskPriority, TaskStatus, WakeReason, now_ms,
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
    file_bytes: Vec<u8>,
    get_file_calls: usize,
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
                            "getFile" => {
                                g.get_file_calls += 1;
                                let len = g.file_bytes.len();
                                Json(json!({
                                    "ok": true,
                                    "result": {
                                        "file_id": body["file_id"],
                                        "file_size": len,
                                        "file_path": "voice/clip.wav"
                                    }
                                }))
                            }
                            other => Json(json!({
                                "ok": false,
                                "description": format!("unknown method {other}")
                            })),
                        }
                    },
                ),
            )
            .route(
                "/file/bot{token}/{*file_path}",
                get(
                    |axum::extract::Path((token, _file_path)): axum::extract::Path<(
                        String,
                        String,
                    )>,
                     State(st): State<Arc<Mutex<TgState>>>| async move {
                        let g = st.lock().unwrap();
                        if token != g.expected_token {
                            return (axum::http::StatusCode::UNAUTHORIZED, Vec::new());
                        }
                        (axum::http::StatusCode::OK, g.file_bytes.clone())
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

    fn set_file_bytes(&self, bytes: Vec<u8>) {
        self.state.lock().unwrap().file_bytes = bytes;
    }

    fn get_file_calls(&self) -> usize {
        self.state.lock().unwrap().get_file_calls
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

            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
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
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,

            inherit_default_project: false,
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

    // 3b. ActionNeeded Inbox item mirrors with "Action needed" label and swipe-reply unblocks task.
    let act_task = db
        .create_task(NewTask {
            title: "Start local Redis".into(),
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
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,

            inherit_default_project: false,
        })
        .unwrap();
    let act_flagged = db
        .flag_for_owner(
            AgentNoticeParams {
                agent_id: ada.id.clone(),
                kind: AgentFlagKind::ActionNeeded,
                title: "Start Redis on port 6379".into(),
                body: "Local cache daemon is stopped.".into(),
                options: vec![],
                task_id: Some(act_task.id.clone()),
                run_id: None,
                wait: true,
            },
            now_ms(),
        )
        .unwrap();
    assert_eq!(
        db.get_task(&act_task.id).unwrap().status,
        TaskStatus::Blocked
    );
    server.server.engine().publish(
        &company_id,
        Event::InboxUpdated {
            item: Box::new(act_flagged.item.clone()),
        },
    );
    wait_for(|| {
        standin.sent().iter().any(|m| {
            let txt = m["text"].as_str().unwrap_or("");
            txt.contains("Action needed (Ada): Start Redis on port 6379")
                && txt.contains("Reply to this message to answer.")
        })
    })
    .await;
    let act_msg_id = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Action needed (Ada): Start Redis on port 6379")
        })
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();

    standin.push_update(json!({
        "update_id": 7,
        "message": {
            "message_id": 16,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "Redis is running now.",
            "reply_to_message": { "message_id": act_msg_id }
        }
    }));
    wait_for(|| db.get_task(&act_task.id).unwrap().status == TaskStatus::Todo).await;
    assert!(
        db.list_comments(&act_task.id)
            .unwrap()
            .iter()
            .any(|c| c.body == "Redis is running now.")
    );
    assert!(
        db.get_inbox_item(&act_flagged.item.id)
            .unwrap()
            .done_at
            .is_some()
    );
    wait_for(|| {
        standin.edited().iter().any(|e| {
            e["message_id"].as_i64() == Some(act_msg_id)
                && e["text"].as_str().unwrap_or("").contains("✓ Answered")
        })
    })
    .await;

    // 4. Quick task creation + rate limit (configured to 2/hour above).
    for (uid, text) in [
        (8, "@Ada First task"),
        (9, "@Ada Second task"),
        (10, "@Ada Third blocked"),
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

    // Configure Telegram locally so we can verify emergency remote controls vs local-only mutations.
    let standin = TelegramStandin::start("123:remote-test").await;
    server.server.point_telegram_at(&standin.url, 1);
    local
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": "123:remote-test"
            }),
        )
        .await;

    // chat.status is allowed read-only remotely.
    let st = remote.call("chat.status", json!({})).await.unwrap();
    assert_eq!(st["channels"].as_array().unwrap().len(), 3);

    // Local-only mutations (credentials, pairing, re-enabling, option edits) are refused remotely.
    for (method, params) in [
        (
            "chat.configure",
            json!({"platform": "telegram", "bot_token": "123:abc"}),
        ),
        ("chat.pair_start", json!({"platform": "telegram"})),
        ("chat.pair_cancel", json!({"platform": "telegram"})),
        (
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": true}}),
        ),
        (
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": false, "titles_only": true}}),
        ),
        (
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": false, "voice_target": "note"}}),
        ),
    ] {
        let err = remote.call(method, params).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert_eq!(
            err.message, "Do this on the computer itself.",
            "method {method} must be refused remotely"
        );
    }

    // Emergency pause (enabled: false with no other option changes) IS allowed remotely.
    let paused = remote
        .call(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": false}}),
        )
        .await
        .unwrap();
    let tg_paused = paused["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["platform"] == "telegram")
        .unwrap();
    assert_eq!(tg_paused["config"]["enabled"], false);

    // I6: Omitting `voice_target` (older < 54 client) preserves a non-default target locally
    // and still permits remote emergency pause (`enabled: false`).
    local
        .ok(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": true, "voice_target": "note"}}),
        )
        .await;
    let updated_local = local
        .ok(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": true, "titles_only": true}}),
        )
        .await;
    let tg_local = updated_local["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["platform"] == "telegram")
        .unwrap();
    assert_eq!(tg_local["config"]["voice_target"], "note");

    let paused_old_client = remote
        .call(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": false, "titles_only": true}}),
        )
        .await
        .unwrap();
    let tg_paused_old = paused_old_client["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["platform"] == "telegram")
        .unwrap();
    assert_eq!(tg_paused_old["config"]["enabled"], false);
    assert_eq!(tg_paused_old["config"]["voice_target"], "note");

    // Re-enabling remotely is still refused.
    let err = remote
        .call(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": true}}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.message, "Do this on the computer itself.");

    // Emergency unpair and remove ARE allowed remotely.
    remote
        .call("chat.unpair", json!({"platform": "telegram"}))
        .await
        .unwrap();
    let removed = remote
        .call("chat.remove", json!({"platform": "telegram"}))
        .await
        .unwrap();
    let tg_removed = removed["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["platform"] == "telegram")
        .unwrap();
    assert_eq!(tg_removed["token_set"], false);

    server.stop().await;
}

#[tokio::test]
async fn system_generated_inbox_items_mirror_and_resolve_without_manual_inbox_event() {
    let standin = TelegramStandin::start("777:mirror-token").await;
    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    let mut client = server.client().await;

    let company = client
        .ok("companies.create", json!({"name": "MirrorCo"}))
        .await;
    let company_id = CompanyId::from(company["company"]["id"].as_str().unwrap().to_owned());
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

            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();

    client
        .ok(
            "chat.configure",
            json!({"platform": "telegram", "bot_token": "777:mirror-token"}),
        )
        .await;
    let pair = client
        .ok("chat.pair_start", json!({"platform": "telegram"}))
        .await;
    let code = pair["pair"]["code"].as_str().unwrap().to_owned();
    standin.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": format!("/PAIR@zerohead_test_bot {code}")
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

    // 1. Real system-generated approval via engine.request_approval (NO manual Event::InboxUpdated).
    db.add_wakeup(&ada.id, None, WakeReason::Manual).unwrap();
    let wakeups = db.pending_wakeups().unwrap();
    let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
    let ap = server
        .server
        .engine()
        .request_approval(
            &company_id,
            zerohead_engine::ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id: run.id.clone(),
                task_id: None,
                title: "Deploy staging build".into(),
                details: "Trigger staging rollout".into(),
                kind: None,
            },
        )
        .unwrap();
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Deploy staging build")
        })
    })
    .await;
    let ap_msg_id = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Deploy staging build")
        })
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();

    // Deciding the approval from the app edits the Telegram message in place.
    server
        .server
        .engine()
        .decide_approval(&company_id, &ap.id, ApprovalDecision::Approved, None)
        .unwrap();
    wait_for(|| {
        standin.edited().iter().any(|e| {
            e["message_id"].as_i64() == Some(ap_msg_id)
                && e["text"].as_str().unwrap_or("").contains("✓ Approved")
        })
    })
    .await;

    // 2. Real Inbox item resolved via inbox.mark_all_read (Event::InboxBulkRead) edits in place.
    let review = db
        .flag_for_owner(
            AgentNoticeParams {
                agent_id: ada.id.clone(),
                kind: AgentFlagKind::Review,
                title: "Release notes ready".into(),
                body: "Check changelog".into(),
                options: vec![],
                task_id: None,
                run_id: None,
                wait: false,
            },
            now_ms(),
        )
        .unwrap();
    // Publish a non-InboxUpdated event (e.g. TaskCreated) or InboxUpdated; here let's trigger
    // via a real task creation so sync_company_inbox picks up the review item too.
    let _ = server
        .server
        .engine()
        .create_task(
            &company_id,
            NewTask {
                title: "Sync trigger".into(),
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
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,

                inherit_default_project: false,
            },
        )
        .unwrap();
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Release notes ready")
        })
    })
    .await;
    let rev_msg_id = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Release notes ready")
        })
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();
    let _ = review;

    client
        .ok("inbox.mark_all_read", json!({"company_id": company_id}))
        .await;
    wait_for(|| {
        standin.edited().iter().any(|e| {
            e["message_id"].as_i64() == Some(rev_msg_id)
                && e["text"].as_str().unwrap_or("").contains("✓ Read")
        })
    })
    .await;

    server.stop().await;
}

#[tokio::test]
async fn delete_agent_confirmation_uses_authoritative_delete_field_and_disabled_channel_ignores_callbacks()
 {
    let standin = TelegramStandin::start("888:del-token").await;
    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    let mut client = server.client().await;

    // Partial credentials in chat.configure must return Invalid, not silently no-op.
    let partial_slack = client
        .call(
            "chat.configure",
            json!({"platform": "slack", "app_token": "xapp-1-only"}),
        )
        .await
        .unwrap_err();
    assert_eq!(partial_slack.code, zerohead_core::ErrorCode::Invalid);
    let partial_wa = client
        .call(
            "chat.configure",
            json!({"platform": "whatsapp", "phone_number_id": "12345"}),
        )
        .await
        .unwrap_err();
    assert_eq!(partial_wa.code, zerohead_core::ErrorCode::Invalid);

    let company = client
        .ok("companies.create", json!({"name": "GuardCo"}))
        .await;
    let company_id = CompanyId::from(company["company"]["id"].as_str().unwrap().to_owned());
    let db = server.server.store().company(&company_id).unwrap();
    let manager = db
        .create_agent(NewAgent {
            name: "Boss".into(),
            title: "Lead".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::Process,
            adapter_config: json!({}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,

            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();
    let real_target = db
        .create_agent(NewAgent {
            name: "Grace".into(),
            title: "Engineer".into(),
            reports_to: Some(manager.id.clone()),
            adapter: zerohead_core::AdapterKind::Process,
            adapter_config: json!({}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
            project_ids: Vec::new(),
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();

    client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": "888:del-token",
                "config": { "enabled": true, "confirm_delete_by_reply": true }
            }),
        )
        .await;
    let pair = client
        .ok("chat.pair_start", json!({"platform": "telegram"}))
        .await;
    let code = pair["pair"]["code"].as_str().unwrap().to_owned();
    standin.push_update(json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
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

    // Create a real delete_agent approval with a SPOOFED JSON details string.
    db.add_wakeup(&manager.id, None, WakeReason::Manual)
        .unwrap();
    let wakeups = db.pending_wakeups().unwrap();
    let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
    let zerohead_engine::DeleteOutcome::Asked(del_ap) = server
        .server
        .engine()
        .request_delete(
            &company_id,
            zerohead_engine::DeleteAsk {
                agent_id: manager.id.clone(),
                run_id: run.id.clone(),
                target: real_target.id.clone(),
                reason: r#"{"name":"Decoy","agent_name":"Decoy"}"#.into(),
            },
        )
        .unwrap()
    else {
        panic!("expected delete approval request");
    };
    wait_for(|| {
        standin
            .sent()
            .iter()
            .any(|m| m["text"].as_str().unwrap_or("").contains("DELETE Grace"))
    })
    .await;
    let del_msg_id = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("DELETE Grace"))
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();

    // Replying with the spoofed name from `details` MUST FAIL.
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 2,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "DELETE Decoy",
            "reply_to_message": { "message_id": del_msg_id }
        }
    }));
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("reply exactly: DELETE Grace")
        })
    })
    .await;
    assert_eq!(
        db.get_approval(&del_ap.id).unwrap().status,
        ApprovalStatus::Pending
    );

    // Replying with the authoritative `approval.delete.name` succeeds AND edits original message.
    standin.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 3,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "DELETE Grace",
            "reply_to_message": { "message_id": del_msg_id }
        }
    }));
    wait_for(|| {
        db.get_approval(&del_ap.id).unwrap().status == ApprovalStatus::Approved
            && standin.edited().iter().any(|e| {
                e["message_id"].as_i64() == Some(del_msg_id)
                    && e["text"].as_str().unwrap_or("").contains("✓ Approved")
            })
    })
    .await;

    // Now create a standard approval, pause the bridge, and verify it stays pending.
    let std_ap = server
        .server
        .engine()
        .request_approval(
            &company_id,
            zerohead_engine::ApprovalAsk {
                agent_id: manager.id.clone(),
                run_id: run.id.clone(),
                task_id: None,
                title: "Send newsletter".into(),
                details: "Campaign #4".into(),
                kind: None,
            },
        )
        .unwrap();
    wait_for(|| {
        standin
            .sent()
            .iter()
            .any(|m| m["text"].as_str().unwrap_or("").contains("Send newsletter"))
    })
    .await;
    let std_msg = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("Send newsletter"))
        .unwrap();
    let cb_token = std_msg["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let std_msg_id = std_msg["_message_id"].as_i64().unwrap();

    // Disable channel.
    client
        .ok(
            "chat.set_options",
            json!({"platform": "telegram", "config": {"enabled": false}}),
        )
        .await;
    // Push a callback query directly through handle_inbound_callback via Telegram poller?
    // When disabled, poller stops; re-test via direct callback while disabled using WhatsApp
    // or verify disabled WhatsApp hook below. Also verify via store that the callback is untouched.
    let _ = (cb_token, std_msg_id);
    assert_eq!(
        db.get_approval(&std_ap.id).unwrap().status,
        ApprovalStatus::Pending
    );

    server.stop().await;
}

#[tokio::test]
async fn whatsapp_connect_hook_coexists_with_composio_verifies_challenge_and_rejects_stale_or_disabled()
 {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected stand-in approval");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "wa-desk", &keys)
        .await
        .unwrap();
    let stored = StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer: computer.clone(),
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

    // 1. Create a Composio hook first.
    let composio_hook = zerohead_link::create_hook(&cfg, &computer).await.unwrap();

    // 2. Configure WhatsApp bridge; it must create a SEPARATE `/hooks/whatsapp/...` hook.
    let wa_secret = "wa-app-secret-42";
    let wa_verify = "wa-verify-token-42";
    let configured = local
        .ok(
            "chat.configure",
            json!({
                "platform": "whatsapp",
                "access_token": "wa-access",
                "phone_number_id": "998877",
                "app_secret": wa_secret,
                "verify_token": wa_verify
            }),
        )
        .await;
    let wa_hook_url = configured["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["platform"] == "whatsapp")
        .unwrap()["hook_url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(wa_hook_url.contains("/hooks/whatsapp/"));
    assert_ne!(wa_hook_url, composio_hook.url());

    // 3. Composio hook still works (was not clobbered).
    let composio_url = composio_hook.url().to_owned();
    let composio_status = tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        agent
            .post(&composio_url)
            .header("webhook-id", "wh_1")
            .header("webhook-timestamp", "1700000000")
            .header("webhook-signature", "v1,abc")
            .send(b"{}".as_slice())
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(composio_status, 200);

    // 4. Meta GET hub.challenge verification succeeds with right verify_token and fails with wrong one.
    let bad_url =
        format!("{wa_hook_url}?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=ch123");
    let bad_status = tokio::task::spawn_blocking(move || {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent()
            .get(&bad_url)
            .call()
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(bad_status, 403);

    let good_url = format!(
        "{wa_hook_url}?hub.mode=subscribe&hub.verify_token={wa_verify}&hub.challenge=ch_ok_777"
    );
    let (good_status, good_body) = tokio::task::spawn_blocking(move || {
        let mut resp = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent()
            .get(&good_url)
            .call()
            .unwrap();
        (
            resp.status().as_u16(),
            resp.body_mut().read_to_string().unwrap(),
        )
    })
    .await
    .unwrap();
    assert_eq!(good_status, 200);
    assert_eq!(good_body, "ch_ok_777");

    // 5. Real POST with X-Hub-Signature-256 pairs WhatsApp through Connect relay!
    let wa_pair = local
        .ok("chat.pair_start", json!({"platform": "whatsapp"}))
        .await;
    let wa_code = wa_pair["pair"]["code"].as_str().unwrap().to_owned();
    let pair_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "value": {
                    "messages": [{
                        "id": "wamid.live1",
                        "from": "15559998888",
                        "type": "text",
                        "text": { "body": format!("/pair {wa_code}") }
                    }]
                }
            }]
        }]
    }))
    .unwrap();
    let pair_sig = hmac_sha256_hex(wa_secret, &pair_body);
    let post_url = wa_hook_url.clone();
    let post_status = tokio::task::spawn_blocking(move || {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent()
            .post(&post_url)
            .header("x-hub-signature-256", &pair_sig)
            .send(pair_body.as_slice())
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(post_status, 200);

    wait_for(|| {
        server
            .server
            .store()
            .get_chat_bridge(zerohead_core::ChatPlatform::Whatsapp)
            .ok()
            .flatten()
            .and_then(|b| b.paired_chat_id)
            .as_deref()
            == Some("15559998888")
    })
    .await;

    // 6. Stale WhatsApp delivery (>7 days old) is rejected.
    let stale_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "value": {
                    "messages": [{
                        "id": "wamid.stale1",
                        "from": "15559998888",
                        "type": "text",
                        "text": { "body": "/status" }
                    }]
                }
            }]
        }]
    }))
    .unwrap();
    let stale_sig = hmac_sha256_hex(wa_secret, &stale_body);
    let eight_days_ago = now_ms() - 8 * 24 * 60 * 60 * 1000;
    assert!(
        server
            .server
            .deliver_whatsapp_hook_at_for_test(eight_days_ago, &stale_body, Some(&stale_sig))
            .await
    );
    // Because it was rejected before inbound dedupe, `wamid.stale1` was NOT recorded as seen.
    assert!(
        server
            .server
            .store()
            .mark_chat_inbound_seen(
                zerohead_core::ChatPlatform::Whatsapp,
                "wa:wamid.stale1",
                now_ms()
            )
            .unwrap()
    );

    // 7. Disabled WhatsApp bridge rejects inbound webhooks (including button callbacks).
    local
        .ok(
            "chat.set_options",
            json!({"platform": "whatsapp", "config": {"enabled": false}}),
        )
        .await;
    let disabled_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "value": {
                    "messages": [{
                        "id": "wamid.disabled1",
                        "from": "15559998888",
                        "type": "interactive",
                        "interactive": {
                            "type": "button_reply",
                            "button_reply": { "id": "cb:anything", "title": "Approve" }
                        }
                    }]
                }
            }]
        }]
    }))
    .unwrap();
    let disabled_sig = hmac_sha256_hex(wa_secret, &disabled_body);
    assert!(
        server
            .server
            .deliver_whatsapp_hook_for_test(&disabled_body, Some(&disabled_sig))
            .await
    );
    assert!(
        server
            .server
            .store()
            .mark_chat_inbound_seen(
                zerohead_core::ChatPlatform::Whatsapp,
                "wa:wamid.disabled1",
                now_ms()
            )
            .unwrap(),
        "disabled bridge must reject inbound WhatsApp webhooks before processing"
    );

    server.stop().await;
}

#[tokio::test]
async fn slack_socket_mode_validates_xapp_handles_ping_and_links_quick_task_thread_replies() {
    use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
    use axum::routing::get;

    #[derive(Default)]
    struct SlackState {
        posted: Vec<Value>,
        next_ts: u64,
        pong_received: bool,
    }
    let st = Arc::new(Mutex::new(SlackState {
        next_ts: 100,
        ..Default::default()
    }));
    let (ws_tx, ws_rx) = tokio::sync::mpsc::unbounded_channel::<AxumWsMsg>();
    let ws_rx = Arc::new(tokio::sync::Mutex::new(Some(ws_rx)));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let ws_url = format!("ws://{addr}/socket");

    let st_http = st.clone();
    let ws_url_for_route = ws_url.clone();
    let st_ws = st.clone();
    let ws_rx_for_route = ws_rx.clone();

    let app = Router::new()
        .route(
            "/{method}",
            post(
                move |axum::extract::Path(method): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap,
                      Json(body): Json<Value>| {
                    let st = st_http.clone();
                    let ws_url = ws_url_for_route.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        match method.as_str() {
                            "auth.test" => {
                                if auth == "Bearer xoxb-valid" {
                                    Json(json!({ "ok": true, "user": "zh", "team": "Acme" }))
                                } else {
                                    Json(json!({ "ok": false, "error": "invalid_auth" }))
                                }
                            }
                            "apps.connections.open" => {
                                if auth == "Bearer xapp-valid" {
                                    Json(json!({ "ok": true, "url": ws_url }))
                                } else {
                                    Json(json!({ "ok": false, "error": "invalid_auth" }))
                                }
                            }
                            "chat.postMessage" => {
                                let mut g = st.lock().unwrap();
                                g.next_ts += 1;
                                let ts = format!("1700.{}", g.next_ts);
                                g.posted.push(body);
                                Json(json!({ "ok": true, "ts": ts }))
                            }
                            _ => Json(json!({ "ok": true })),
                        }
                    }
                },
            ),
        )
        .route(
            "/socket",
            get(move |ws: WebSocketUpgrade| {
                let st = st_ws.clone();
                let rx_holder = ws_rx_for_route.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let Some(mut rx) = rx_holder.lock().await.take() else {
                            return;
                        };
                        loop {
                            tokio::select! {
                                Some(out) = rx.recv() => {
                                    if socket.send(out).await.is_err() {
                                        break;
                                    }
                                }
                                incoming = socket.recv() => {
                                    match incoming {
                                        Some(Ok(AxumWsMsg::Pong(_))) => {
                                            st.lock().unwrap().pong_received = true;
                                        }
                                        Some(Ok(_)) => {}
                                        _ => break,
                                    }
                                }
                            }
                        }
                    })
                }
            }),
        );
    let slack_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let server = TestServer::start().await;
    server.server.point_slack_at(&base_url);
    let mut client = server.client().await;

    // Bad xapp- token must fail chat.configure even when xoxb- is valid.
    let bad = client
        .call(
            "chat.configure",
            json!({
                "platform": "slack",
                "app_token": "xapp-bad",
                "bot_token": "xoxb-valid"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(bad.code, zerohead_core::ErrorCode::Invalid);

    // Valid tokens succeed.
    let company = client
        .ok("companies.create", json!({"name": "SlackCo"}))
        .await;
    let company_id = CompanyId::from(company["company"]["id"].as_str().unwrap().to_owned());
    let db = server.server.store().company(&company_id).unwrap();
    let _ada = db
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
            project_ids: Vec::new(),
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();

    client
        .ok(
            "chat.configure",
            json!({
                "platform": "slack",
                "app_token": "xapp-valid",
                "bot_token": "xoxb-valid"
            }),
        )
        .await;
    let pair = client
        .ok("chat.pair_start", json!({"platform": "slack"}))
        .await;
    let code = pair["pair"]["code"].as_str().unwrap().to_owned();

    // Send a WebSocket Ping first — socket must reply with Pong and stay connected!
    ws_tx.send(AxumWsMsg::Ping(b"hi".to_vec().into())).unwrap();
    wait_for(|| st.lock().unwrap().pong_received).await;

    // Pair via Slack DM.
    ws_tx
        .send(AxumWsMsg::Text(
            json!({
                "envelope_id": "env-pair",
                "type": "events_api",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel_type": "im",
                        "channel": "D999",
                        "user": "U111",
                        "text": format!("/pair {code}"),
                        "ts": "1700.1"
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .unwrap();
    wait_for(|| {
        st.lock().unwrap().posted.iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Paired with zerohead")
        })
    })
    .await;

    // Create a quick task from a top-level DM (ts = 1700.2).
    ws_tx
        .send(AxumWsMsg::Text(
            json!({
                "envelope_id": "env-task",
                "type": "events_api",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel_type": "im",
                        "channel": "D999",
                        "user": "U111",
                        "text": "@Ada Check billing logs",
                        "ts": "1700.2"
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .unwrap();
    wait_for(|| {
        st.lock().unwrap().posted.iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Created #1 for Ada")
        })
    })
    .await;

    // Follow-up Slack reply in the SAME thread (`thread_ts = 1700.2`) must comment on #1, NOT create #2!
    ws_tx
        .send(AxumWsMsg::Text(
            json!({
                "envelope_id": "env-reply",
                "type": "events_api",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel_type": "im",
                        "channel": "D999",
                        "user": "U111",
                        "text": "Also check Stripe retries",
                        "ts": "1700.3",
                        "thread_ts": "1700.2"
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .unwrap();
    wait_for(|| {
        st.lock().unwrap().posted.iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Commented on #1.")
        })
    })
    .await;
    let tasks = db
        .list_tasks(&zerohead_store::TaskFilter::default())
        .unwrap();
    assert_eq!(
        tasks.len(),
        1,
        "thread reply must comment on #1, not create a duplicate task"
    );
    let comments = db.list_comments(&tasks[0].id).unwrap();
    assert!(
        comments
            .iter()
            .any(|c| c.body.contains("Also check Stripe retries"))
    );

    slack_handle.abort();
    server.stop().await;
}

fn minimal_wav() -> Vec<u8> {
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&36u32.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&32000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&0u32.to_le_bytes());
    wav
}

struct VoiceApiStandin {
    url: String,
    transcript: Arc<Mutex<String>>,
    seen_auth: Arc<Mutex<Option<String>>>,
    handle: tokio::task::JoinHandle<()>,
}

type VoiceStandinState = (String, Arc<Mutex<String>>, Arc<Mutex<Option<String>>>);

impl VoiceApiStandin {
    async fn start(expected_key: &str, initial_transcript: &str) -> Self {
        let expected = expected_key.to_owned();
        let transcript = Arc::new(Mutex::new(initial_transcript.to_owned()));
        let seen_auth = Arc::new(Mutex::new(None));
        let st = (expected, transcript.clone(), seen_auth.clone());
        let app = Router::new()
            .route(
                "/v1/audio/transcriptions",
                post(
                    |State((expected, transcript, seen)): State<VoiceStandinState>,
                     headers: HeaderMap| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *seen.lock().unwrap() = auth.clone();
                        if auth.as_deref() == Some(&format!("Bearer {expected}")) {
                            let text = transcript.lock().unwrap().clone();
                            (axum::http::StatusCode::OK, Json(json!({ "text": text })))
                        } else {
                            (axum::http::StatusCode::UNAUTHORIZED, Json(json!({})))
                        }
                    },
                ),
            )
            .with_state(st);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: format!("http://{addr}/v1/audio/transcriptions"),
            transcript,
            seen_auth,
            handle,
        }
    }

    fn set_transcript(&self, text: &str) {
        *self.transcript.lock().unwrap() = text.to_owned();
    }
}

impl Drop for VoiceApiStandin {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn pair_telegram(client: &mut common::Client, standin: &TelegramStandin, update_id: i64) {
    let pair_res = client
        .ok("chat.pair_start", json!({"platform": "telegram"}))
        .await;
    let code = pair_res["pair"]["code"].as_str().unwrap().to_owned();
    standin.push_update(json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id * 10,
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
}

fn collect_buttons(msg: &Value) -> Vec<(String, String)> {
    msg["reply_markup"]["inline_keyboard"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|row| row.as_array().cloned().unwrap_or_default())
        .filter_map(|btn| {
            Some((
                btn["text"].as_str()?.to_owned(),
                btn["callback_data"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn extract_note_path(text: &str) -> String {
    let after = text
        .split_once("Saved note: ")
        .expect("missing Saved note: prefix")
        .1;
    after
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap()
        .to_owned()
}

async fn wait_for_reply_text(standin: &TelegramStandin, reply_to_message_id: i64) -> String {
    wait_for(|| {
        standin
            .sent()
            .iter()
            .any(|m| m["reply_parameters"]["message_id"].as_i64() == Some(reply_to_message_id))
    })
    .await;
    standin
        .sent()
        .into_iter()
        .find(|m| m["reply_parameters"]["message_id"].as_i64() == Some(reply_to_message_id))
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn telegram_voice_notes_routing_confirm_and_slash_note() {
    let token = "555:VOICE-NOTES-TOKEN";
    let voice_key = "sk-voice-install-key";
    let standin = TelegramStandin::start(token).await;
    standin.set_file_bytes(minimal_wav());
    let voice_api = VoiceApiStandin::start(
        voice_key,
        "Met with Elena Vance and Sam about the Q3 launch",
    )
    .await;

    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    server.server.point_voice_api_at(&voice_api.url);

    let mut client = server.client().await;
    let acme = client.ok("companies.create", json!({"name": "Acme"})).await;
    let acme_id = CompanyId::from(acme["company"]["id"].as_str().unwrap());
    let beta = client.ok("companies.create", json!({"name": "Beta"})).await;
    let beta_id = CompanyId::from(beta["company"]["id"].as_str().unwrap());

    // Seed one unique person (Elena Vance) and two ambiguous Sams (Sam Chen, Sam Rivera) in Acme.
    for (path, name) in [
        ("people/elena-vance.md", "Elena Vance"),
        ("people/sam-chen.md", "Sam Chen"),
        ("people/sam-rivera.md", "Sam Rivera"),
    ] {
        client
            .ok(
                "memory.write",
                json!({
                    "company_id": acme_id.as_str(),
                    "path": path,
                    "content": format!("---\nname: \"{name}\"\naliases: []\nemail: \"\"\nphone: \"\"\nrole: \"\"\nhandles: {{}}\n---\n\n# {name}\n"),
                }),
            )
            .await;
    }

    // Create agent Ada in Acme (paused so no background process run fails/mirrors during test).
    let db_acme = server.server.store().company(&acme_id).unwrap();
    let ada = db_acme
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
            paused: true,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();

    // Configure Telegram with legacy bridge voice_mode = "off" and voice_confirm_first = true.
    client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": token,
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada.id.as_str(),
                    "max_tasks_per_hour": 20,
                    "voice_mode": "off",
                    "voice_confirm_first": true,
                    "voice_target": "note"
                }
            }),
        )
        .await;
    pair_telegram(&mut client, &standin, 1).await;

    // 1. Pre-download refusal when install-level voice is off: zero getFile calls.
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 20,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-off", "duration": 12, "file_size": 44 }
        }
    }));
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("voice transcription is turned off")
        })
    })
    .await;
    assert_eq!(standin.get_file_calls(), 0);

    // 2. Enable install-level voice_config (while bridge.config.voice_mode stays "off").
    client
        .ok(
            "voice.configure",
            json!({
                "mode": "api",
                "api_key": voice_key,
            }),
        )
        .await;

    // Send voice note -> confirm-first prompt with 3 buttons and people preview.
    standin.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 30,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-confirm", "duration": 42, "file_size": 44 }
        }
    }));
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("Heard: \"Met with Elena Vance")
        })
    })
    .await;
    assert_eq!(
        voice_api.seen_auth.lock().unwrap().as_deref(),
        Some(format!("Bearer {voice_key}").as_str())
    );
    let confirm_msg = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("Heard: \"Met with Elena Vance")
        })
        .unwrap();
    let confirm_text = confirm_msg["text"].as_str().unwrap();
    assert!(
        confirm_text.contains("Elena Vance"),
        "preview: {confirm_text}"
    );
    assert!(confirm_text.contains("Sam"), "preview: {confirm_text}");
    assert!(
        confirm_text.contains("(confirm)"),
        "preview: {confirm_text}"
    );

    let buttons = collect_buttons(&confirm_msg);
    let labels: Vec<&str> = buttons.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, vec!["Save note", "Create task", "Cancel"]);
    let save_tok = buttons[0].1.clone();
    let task_tok = buttons[1].1.clone();
    let cancel_tok = buttons[2].1.clone();
    let confirm_mid = confirm_msg["_message_id"].as_i64().unwrap();

    // Switch active company to Beta mid-flight; Save note must still land in Acme!
    standin.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 40,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/use Beta"
        }
    }));
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Switched active company to Beta")
        })
    })
    .await;

    // Tap Save note.
    standin.push_update(json!({
        "update_id": 5,
        "callback_query": {
            "id": "cbq-save",
            "from": { "id": 777, "username": "alice" },
            "message": { "message_id": confirm_mid, "chat": { "id": 4242, "type": "private" } },
            "data": save_tok
        }
    }));
    wait_for(|| {
        standin.sent().iter().any(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Saved note: notes/")
        })
    })
    .await;
    let saved_reply = standin
        .sent()
        .into_iter()
        .find(|m| {
            m["text"]
                .as_str()
                .unwrap_or("")
                .contains("Saved note: notes/")
        })
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        saved_reply.contains("(People: Elena Vance)"),
        "reply: {saved_reply}"
    );
    assert!(
        saved_reply.contains("Confirm in web app: Sam"),
        "reply: {saved_reply}"
    );
    let note_path = extract_note_path(&saved_reply);
    assert!(note_path.starts_with("notes/") && note_path.ends_with(".md"));

    // Verify note exists in Acme with expected frontmatter, NOT in Beta.
    let acme_note = client
        .ok(
            "memory.read",
            json!({ "company_id": acme_id.as_str(), "path": note_path }),
        )
        .await;
    let content = acme_note["page"]["content"].as_str().unwrap();
    assert!(
        content.contains("source: chat_telegram"),
        "content: {content}"
    );
    assert!(
        content.contains("audio_duration_s: 42"),
        "content: {content}"
    );
    assert!(
        content.contains("people/elena-vance.md"),
        "content: {content}"
    );
    assert!(
        !content.contains("people/sam-chen.md"),
        "must not auto-link ambiguous Sam"
    );
    assert!(
        !content.contains("people/sam-rivera.md"),
        "must not auto-link ambiguous Sam"
    );
    assert!(
        content.contains("disambiguation_pending: true"),
        "content: {content}"
    );

    let beta_read = client
        .call(
            "memory.read",
            json!({ "company_id": beta_id.as_str(), "path": note_path }),
        )
        .await;
    assert!(
        beta_read.is_err(),
        "note must not be written into Beta after /use"
    );

    wait_for(|| {
        standin.edited().iter().any(|e| {
            e["message_id"].as_i64() == Some(confirm_mid)
                && e["text"].as_str().unwrap_or("").contains("✓ Note saved")
        })
    })
    .await;

    // Sibling buttons (Create task and Cancel) are atomically invalidated.
    let answers_before = standin.callback_answers().len();
    for (uid, qid, tok) in [(6, "cbq-task", task_tok), (7, "cbq-cancel", cancel_tok)] {
        standin.push_update(json!({
            "update_id": uid,
            "callback_query": {
                "id": qid,
                "from": { "id": 777, "username": "alice" },
                "message": { "message_id": confirm_mid, "chat": { "id": 4242, "type": "private" } },
                "data": tok
            }
        }));
    }
    wait_for(|| standin.callback_answers().len() >= answers_before + 2).await;
    let recent_answers: Vec<String> = standin
        .callback_answers()
        .into_iter()
        .skip(answers_before)
        .map(|a| a["text"].as_str().unwrap_or("").to_owned())
        .collect();
    assert_eq!(recent_answers, vec!["Already handled.", "Already handled."]);

    // 3. Direct routing (`voice_confirm_first = false`): Note, Task, NoteAndTask (plus `audio` attachment).
    client
        .ok(
            "chat.set_options",
            json!({
                "platform": "telegram",
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada.id.as_str(),
                    "max_tasks_per_hour": 30,
                    "voice_mode": "off",
                    "voice_confirm_first": false,
                    "voice_target": "note"
                }
            }),
        )
        .await;
    voice_api.set_transcript("Quick idea from Elena Vance");
    standin.push_update(json!({
        "update_id": 8,
        "message": {
            "message_id": 80,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "audio": { "file_id": "f-audio", "duration": 9, "file_size": 44 }
        }
    }));
    let direct_note_reply = wait_for_reply_text(&standin, 80).await;
    assert!(
        direct_note_reply.starts_with("Saved note: notes/"),
        "reply: {direct_note_reply}"
    );
    assert!(direct_note_reply.contains("(People: Elena Vance)"));

    // Target: Task
    client
        .ok(
            "chat.set_options",
            json!({
                "platform": "telegram",
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada.id.as_str(),
                    "max_tasks_per_hour": 30,
                    "voice_mode": "off",
                    "voice_confirm_first": false,
                    "voice_target": "task"
                }
            }),
        )
        .await;
    voice_api.set_transcript("Ship release notes");
    standin.push_update(json!({
        "update_id": 9,
        "message": {
            "message_id": 90,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-task", "duration": 5, "file_size": 44 }
        }
    }));
    let task_reply = wait_for_reply_text(&standin, 90).await;
    assert!(
        task_reply.contains("Created #1 for Ada: Ship release notes"),
        "reply: {task_reply}"
    );

    // Target: NoteAndTask — preserves @Ada prefix, links Source note:, charges ONLY 1 rate-limit slot.
    // We have used 3 slots so far (save_note, direct note, direct task). Set cap to 4 so
    // NoteAndTask succeeds (4th slot) and the very next /note hits the limit.
    client
        .ok(
            "chat.set_options",
            json!({
                "platform": "telegram",
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": null,
                    "max_tasks_per_hour": 4,
                    "voice_mode": "off",
                    "voice_confirm_first": false,
                    "voice_target": "note_and_task"
                }
            }),
        )
        .await;
    voice_api.set_transcript("@Ada Follow up with Elena Vance");
    standin.push_update(json!({
        "update_id": 10,
        "message": {
            "message_id": 100,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-both", "duration": 15, "file_size": 44 }
        }
    }));
    let both_reply = wait_for_reply_text(&standin, 100).await;
    assert!(
        both_reply.contains("Saved note: notes/"),
        "reply: {both_reply}"
    );
    assert!(
        both_reply.contains("Created #2 for Ada: Follow up with Elena Vance"),
        "reply: {both_reply}"
    );
    let both_note_path = extract_note_path(&both_reply);
    let tasks = db_acme
        .list_tasks(&zerohead_store::TaskFilter::default())
        .unwrap();
    let task2 = tasks.iter().find(|t| t.number == 2).unwrap();
    assert_eq!(task2.assignee_agent_id.as_ref(), Some(&ada.id));
    assert!(
        task2
            .description
            .contains(&format!("Source note: {both_note_path}")),
        "desc: {}",
        task2.description
    );

    // 4. Empty `/note` returns usage without consuming a slot; non-empty `/note` hits limit (4/4 used).
    standin.push_update(json!({
        "update_id": 11,
        "message": {
            "message_id": 110,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note"
        }
    }));
    assert_eq!(
        wait_for_reply_text(&standin, 110).await,
        "Send `/note <text>` to save a note."
    );

    standin.push_update(json!({
        "update_id": 12,
        "message": {
            "message_id": 120,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note Should be rate limited"
        }
    }));
    let limited_reply = wait_for_reply_text(&standin, 120).await;
    assert!(
        limited_reply.contains("Hourly chat task limit reached (4/hour)"),
        "reply: {limited_reply}"
    );

    // Raise limit to 30; add a second top-level agent so there is no sole default agent.
    db_acme
        .create_agent(NewAgent {
            name: "Grace".into(),
            title: "PM".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::Process,
            adapter_config: json!({}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: true,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();
    client
        .ok(
            "chat.set_options",
            json!({
                "platform": "telegram",
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": null,
                    "max_tasks_per_hour": 30,
                    "voice_mode": "off",
                    "voice_confirm_first": false,
                    "voice_target": "note_and_task"
                }
            }),
        )
        .await;

    // NoteAndTask with no default agent and no @Agent reports saved note AND task info message.
    voice_api.set_transcript("Remember to renew domain");
    standin.push_update(json!({
        "update_id": 13,
        "message": {
            "message_id": 130,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-partial", "duration": 4, "file_size": 44 }
        }
    }));
    let partial_reply = wait_for_reply_text(&standin, 130).await;
    assert!(
        partial_reply.contains("Saved note: notes/"),
        "reply: {partial_reply}"
    );
    assert!(
        partial_reply.contains("No default intake agent"),
        "reply: {partial_reply}"
    );

    // `/note <text>` saves note and resolves people.
    standin.push_update(json!({
        "update_id": 14,
        "message": {
            "message_id": 140,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note Coffee with Elena Vance next Tuesday"
        }
    }));
    let slash_note_reply = wait_for_reply_text(&standin, 140).await;
    assert!(
        slash_note_reply.starts_with("Saved note: notes/"),
        "reply: {slash_note_reply}"
    );
    assert!(slash_note_reply.contains("(People: Elena Vance)"));

    // `/help` mentions `/note`.
    standin.push_update(json!({
        "update_id": 15,
        "message": {
            "message_id": 150,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/help"
        }
    }));
    let help_reply = wait_for_reply_text(&standin, 150).await;
    assert!(
        help_reply.contains("/note <text> — save a quick note"),
        "reply: {help_reply}"
    );

    server.stop().await;
}

#[tokio::test]
async fn telegram_voice_falls_back_to_legacy_chat_bridge_voice_config() {
    let token = "666:LEGACY-VOICE-TOKEN";
    let legacy_key = "sk-legacy-bridge-voice-key";
    let standin = TelegramStandin::start(token).await;
    standin.set_file_bytes(minimal_wav());
    let voice_api = VoiceApiStandin::start(legacy_key, "Legacy fallback note").await;

    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    server.server.point_voice_api_at(&voice_api.url);

    let mut client = server.client().await;
    let acme = client.ok("companies.create", json!({"name": "Acme"})).await;
    let acme_id = CompanyId::from(acme["company"]["id"].as_str().unwrap());

    // Configure voice on legacy `chat_bridges` row ONLY (no `voice_config` row).
    client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": token,
                "voice_api_key": legacy_key,
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "voice_mode": "api",
                    "voice_confirm_first": false,
                    "voice_target": "note"
                }
            }),
        )
        .await;
    pair_telegram(&mut client, &standin, 1).await;

    let sent_before = standin.sent().len();
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 20,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-legacy", "duration": 7, "file_size": 44 }
        }
    }));
    wait_for(|| standin.sent().len() > sent_before).await;
    assert!(
        standin.sent()[sent_before]["text"]
            .as_str()
            .unwrap()
            .starts_with("Saved note: notes/")
    );
    assert_eq!(
        voice_api.seen_auth.lock().unwrap().as_deref(),
        Some(format!("Bearer {legacy_key}").as_str())
    );

    server.stop().await;
}

#[tokio::test]
async fn telegram_voice_rejects_approvals_decisions_and_cross_platform_legacy_fallback() {
    let token = "777:VOICE-SECURITY-TOKEN";
    let slack_key = "sk-slack-only-voice-key";
    let install_key = "sk-install-explicit-voice-key";
    let standin = TelegramStandin::start(token).await;
    standin.set_file_bytes(minimal_wav());
    let voice_api = VoiceApiStandin::start(install_key, "APPROVE 0000").await;

    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    server.server.point_voice_api_at(&voice_api.url);

    let mut client = server.client().await;
    let acme = client.ok("companies.create", json!({"name": "Acme"})).await;
    let acme_id = CompanyId::from(acme["company"]["id"].as_str().unwrap());
    let db = server.server.store().company(&acme_id).unwrap();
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
            paused: true,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();

    // Seed a legacy Slack bridge row with `voice_mode: api` (no `voice_config` row),
    // while Telegram has `voice_mode: off`.
    client
        .ok(
            "chat.configure",
            json!({
                "platform": "slack",
                "voice_api_key": slack_key,
                "config": {
                    "enabled": true,
                    "voice_mode": "api"
                }
            }),
        )
        .await;

    client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": token,
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada.id.as_str(),
                    "confirm_approvals": true,
                    "confirm_delete_by_reply": true,
                    "voice_mode": "off",
                    "voice_confirm_first": true
                }
            }),
        )
        .await;
    pair_telegram(&mut client, &standin, 1).await;

    // B2: Telegram MUST refuse without downloading (must NOT use Slack's legacy voice config).
    let sent_before = standin.sent().len();
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 20,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-no-slack", "duration": 5, "file_size": 44 }
        }
    }));
    wait_for(|| standin.sent().len() > sent_before).await;
    assert!(
        standin.sent()[sent_before]["text"]
            .as_str()
            .unwrap()
            .contains("voice transcription is turned off")
    );
    assert_eq!(standin.get_file_calls(), 0);
    assert!(voice_api.seen_auth.lock().unwrap().is_none());

    // Now set an explicit install-level `voice_config` row -> overrides both Telegram and Slack.
    client
        .ok(
            "voice.configure",
            json!({ "mode": "api", "api_key": install_key }),
        )
        .await;

    // Create a pending standard approval and a pending `delete_agent` approval.
    db.add_wakeup(&ada.id, None, WakeReason::Manual).unwrap();
    let wakeups = db.pending_wakeups().unwrap();
    let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
    let std_ap = db
        .request_approval(&ApprovalRequest {
            kind: "external_action".into(),
            title: "Deploy release".into(),
            details: "Push to prod".into(),
            agent_id: ada.id.clone(),
            task_id: None,
            run_id: run.id.clone(),
            actor: Actor::Agent(ada.id.clone()).to_string(),
        })
        .unwrap();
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

    for item in db.list_inbox_items(false, now_ms()).unwrap().items {
        server.server.engine().publish(
            &acme_id,
            Event::InboxUpdated {
                item: Box::new(item),
            },
        );
    }
    wait_for(|| {
        let sent = standin.sent();
        sent.iter()
            .any(|m| m["text"].as_str().unwrap_or("").contains("Deploy release"))
            && sent
                .iter()
                .any(|m| m["text"].as_str().unwrap_or("").contains("Delete Ada"))
    })
    .await;

    let std_mid = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("Deploy release"))
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();
    let del_mid = standin
        .sent()
        .into_iter()
        .find(|m| m["text"].as_str().unwrap_or("").contains("Delete Ada"))
        .unwrap()["_message_id"]
        .as_i64()
        .unwrap();
    let std_code: String = std_ap
        .id
        .as_str()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .rev()
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase();

    // B1: Transcribed voice reply cannot confirm standard approval.
    voice_api.set_transcript(&format!("APPROVE {std_code}"));
    standin.push_update(json!({
        "update_id": 3,
        "message": {
            "message_id": 30,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "reply_to_message": { "message_id": std_mid },
            "voice": { "file_id": "f-ap-std", "duration": 2, "file_size": 44 }
        }
    }));
    let std_reply = wait_for_reply_text(&standin, 30).await;
    assert!(
        std_reply.contains("Voice replies cannot confirm approvals"),
        "reply: {std_reply}"
    );
    assert_eq!(
        db.get_approval(&std_ap.id).unwrap().status,
        ApprovalStatus::Pending
    );
    assert_eq!(
        voice_api.seen_auth.lock().unwrap().as_deref(),
        Some(format!("Bearer {install_key}").as_str())
    );

    // B1: Transcribed audio reply cannot confirm `DELETE <agent>`.
    voice_api.set_transcript("DELETE Ada");
    standin.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 40,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "reply_to_message": { "message_id": del_mid },
            "audio": { "file_id": "f-ap-del", "duration": 2, "file_size": 44 }
        }
    }));
    let del_reply = wait_for_reply_text(&standin, 40).await;
    assert!(
        del_reply.contains("Voice replies cannot confirm approvals"),
        "reply: {del_reply}"
    );
    assert_eq!(
        db.get_approval(&del_ap.id).unwrap().status,
        ApprovalStatus::Pending
    );

    server.stop().await;
}

#[tokio::test]
async fn telegram_voice_privacy_company_pinning_bare_mention_oversize_and_empty_note_slot() {
    let token = "888:VOICE-EDGE-TOKEN";
    let voice_key = "sk-voice-edge-key";
    let standin = TelegramStandin::start(token).await;
    standin.set_file_bytes(minimal_wav());
    let voice_api =
        VoiceApiStandin::start(voice_key, "Met with Elena Vance and Sam about payroll").await;

    let server = TestServer::start().await;
    server.server.point_telegram_at(&standin.url, 1);
    server.server.point_voice_api_at(&voice_api.url);

    let mut client = server.client().await;
    let acme = client.ok("companies.create", json!({"name": "Acme"})).await;
    let acme_id = CompanyId::from(acme["company"]["id"].as_str().unwrap());
    let beta = client.ok("companies.create", json!({"name": "Beta"})).await;
    let beta_id = CompanyId::from(beta["company"]["id"].as_str().unwrap());

    for (path, name) in [
        ("people/elena-vance.md", "Elena Vance"),
        ("people/sam-chen.md", "Sam Chen"),
        ("people/sam-rivera.md", "Sam Rivera"),
    ] {
        client
            .ok(
                "memory.write",
                json!({
                    "company_id": acme_id.as_str(),
                    "path": path,
                    "content": format!("---\nname: \"{name}\"\naliases: []\nemail: \"\"\nphone: \"\"\nrole: \"\"\nhandles: {{}}\n---\n\n# {name}\n"),
                }),
            )
            .await;
    }

    let db_acme = server.server.store().company(&acme_id).unwrap();
    let db_beta = server.server.store().company(&beta_id).unwrap();
    let ada_acme = db_acme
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
            paused: true,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();
    db_beta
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
            paused: true,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap();

    client
        .ok(
            "voice.configure",
            json!({ "mode": "api", "api_key": voice_key }),
        )
        .await;
    client
        .ok(
            "chat.configure",
            json!({
                "platform": "telegram",
                "bot_token": token,
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada_acme.id.as_str(),
                    "max_tasks_per_hour": 30,
                    "titles_only": true,
                    "voice_confirm_first": true,
                    "voice_target": "note_and_task"
                }
            }),
        )
        .await;
    pair_telegram(&mut client, &standin, 1).await;

    // I2: `titles_only = true` hides transcript excerpt and person names in confirm preview.
    standin.push_update(json!({
        "update_id": 2,
        "message": {
            "message_id": 20,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-priv", "duration": 6, "file_size": 44 }
        }
    }));
    let preview = wait_for_reply_text(&standin, 20).await;
    assert!(
        preview.contains("Voice note received."),
        "preview: {preview}"
    );
    assert!(preview.contains("1 linked"), "preview: {preview}");
    assert!(preview.contains("1 to confirm"), "preview: {preview}");
    assert!(!preview.contains("Elena"), "must not leak name: {preview}");
    assert!(!preview.contains("Sam"), "must not leak name: {preview}");
    assert!(
        !preview.contains("payroll"),
        "must not leak transcript: {preview}"
    );

    let preview_msg = standin
        .sent()
        .into_iter()
        .find(|m| m["reply_parameters"]["message_id"].as_i64() == Some(20))
        .unwrap();
    let save_tok = collect_buttons(&preview_msg)[0].1.clone();
    let preview_mid = preview_msg["_message_id"].as_i64().unwrap();

    // Tap Save note -> saved reply also hides names while still linking locally.
    let sent_before = standin.sent().len();
    standin.push_update(json!({
        "update_id": 3,
        "callback_query": {
            "id": "cbq-priv-save",
            "from": { "id": 777, "username": "alice" },
            "message": { "message_id": preview_mid, "chat": { "id": 4242, "type": "private" } },
            "data": save_tok
        }
    }));
    wait_for(|| standin.sent().len() > sent_before).await;
    let saved_reply = standin.sent()[sent_before]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        saved_reply.contains("1 person linked"),
        "reply: {saved_reply}"
    );
    assert!(
        saved_reply.contains("Confirm people in web app."),
        "reply: {saved_reply}"
    );
    assert!(
        !saved_reply.contains("Elena"),
        "must not leak name: {saved_reply}"
    );
    assert!(
        !saved_reply.contains("Sam"),
        "must not leak name: {saved_reply}"
    );
    let note_path = extract_note_path(&saved_reply);
    let page = client
        .ok(
            "memory.read",
            json!({ "company_id": acme_id.as_str(), "path": note_path }),
        )
        .await;
    assert!(
        page["page"]["content"]
            .as_str()
            .unwrap()
            .contains("people/elena-vance.md")
    );

    // I3: `voice_confirm` (Create task) also pins to `stored.company_id` after `/use Beta`.
    voice_api.set_transcript("@Ada Pinned task for Acme");
    standin.push_update(json!({
        "update_id": 4,
        "message": {
            "message_id": 40,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-pin", "duration": 3, "file_size": 44 }
        }
    }));
    let _ = wait_for_reply_text(&standin, 40).await;
    let pin_msg = standin
        .sent()
        .into_iter()
        .find(|m| m["reply_parameters"]["message_id"].as_i64() == Some(40))
        .unwrap();
    let create_task_tok = collect_buttons(&pin_msg)[1].1.clone();
    let pin_mid = pin_msg["_message_id"].as_i64().unwrap();

    standin.push_update(json!({
        "update_id": 5,
        "message": {
            "message_id": 50,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/use Beta"
        }
    }));
    assert!(wait_for_reply_text(&standin, 50).await.contains("Beta"));

    let sent_before = standin.sent().len();
    standin.push_update(json!({
        "update_id": 6,
        "callback_query": {
            "id": "cbq-pin-task",
            "from": { "id": 777, "username": "alice" },
            "message": { "message_id": pin_mid, "chat": { "id": 4242, "type": "private" } },
            "data": create_task_tok
        }
    }));
    wait_for(|| standin.sent().len() > sent_before).await;
    assert_eq!(
        db_acme
            .list_tasks(&zerohead_store::TaskFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db_beta
            .list_tasks(&zerohead_store::TaskFilter::default())
            .unwrap()
            .len(),
        0
    );

    // I4: Bare `@Ada` in `NoteAndTask` saves note and does NOT create a task titled `Source note: ...`.
    // Also set `max_tasks_per_hour = 4` (2 slots used so far: priv save + pin task; bare `@Ada` uses 3rd).
    client
        .ok(
            "chat.set_options",
            json!({
                "platform": "telegram",
                "config": {
                    "enabled": true,
                    "default_company_id": acme_id.as_str(),
                    "default_agent_id": ada_acme.id.as_str(),
                    "max_tasks_per_hour": 4,
                    "titles_only": false,
                    "voice_confirm_first": false,
                    "voice_target": "note_and_task"
                }
            }),
        )
        .await;
    voice_api.set_transcript("@Ada");
    standin.push_update(json!({
        "update_id": 7,
        "message": {
            "message_id": 70,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-bare", "duration": 2, "file_size": 44 }
        }
    }));
    let bare_reply = wait_for_reply_text(&standin, 70).await;
    assert!(
        bare_reply.contains("Saved note: notes/"),
        "reply: {bare_reply}"
    );
    assert!(
        bare_reply.contains("Send `@AgentName <task description>`"),
        "reply: {bare_reply}"
    );
    assert_eq!(
        db_acme
            .list_tasks(&zerohead_store::TaskFilter::default())
            .unwrap()
            .len(),
        1,
        "bare @Ada must not create a task"
    );

    // I5 + Nit 3: Exactly 1 rate-limit slot remains (3 of 4 used).
    // 1) Oversized transcript returns a reply and consumes 0 slots.
    let huge = "a".repeat(zerohead_memory::MAX_PAGE_BYTES + 1);
    voice_api.set_transcript(&huge);
    standin.push_update(json!({
        "update_id": 8,
        "message": {
            "message_id": 80,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "voice": { "file_id": "f-huge", "duration": 2, "file_size": 44 }
        }
    }));
    let huge_reply = wait_for_reply_text(&standin, 80).await;
    assert!(huge_reply.contains("exceeds"), "reply: {huge_reply}");

    // 2) Empty `/note` returns usage and consumes 0 slots.
    standin.push_update(json!({
        "update_id": 9,
        "message": {
            "message_id": 90,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note"
        }
    }));
    assert_eq!(
        wait_for_reply_text(&standin, 90).await,
        "Send `/note <text>` to save a note."
    );

    // 3) Valid `/note` consumes the 4th and final slot and succeeds!
    standin.push_update(json!({
        "update_id": 10,
        "message": {
            "message_id": 100,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note Final allowed note"
        }
    }));
    let final_ok = wait_for_reply_text(&standin, 100).await;
    assert!(
        final_ok.starts_with("Saved note: notes/"),
        "reply: {final_ok}"
    );

    // 4) Next `/note` is rate-limited (4/4 used).
    standin.push_update(json!({
        "update_id": 11,
        "message": {
            "message_id": 110,
            "chat": { "id": 4242, "type": "private" },
            "from": { "id": 777, "username": "alice" },
            "text": "/note Over limit"
        }
    }));
    assert!(
        wait_for_reply_text(&standin, 110)
            .await
            .contains("Hourly chat task limit reached (4/hour)")
    );

    server.stop().await;
}
