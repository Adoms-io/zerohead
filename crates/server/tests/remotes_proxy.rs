//! A local `/ws` bound to a remembered computer: the task runs on that computer, and this
//! computer keeps none of it.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{IncomingFrame, PATIENCE, TestServer, fake_agent};
use ct_codecs::{Base64UrlSafeNoPadding, Encoder};
use serde_json::{Value, json};
use zerohead_core::ErrorCode;
use zerohead_link::testing::FakeService;
use zerohead_link::{
    ConnectConfig, DeviceLink, LoginPoll, account_info, delete_paired_device_self,
    generate_computer_keys, poll_device_login, register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_server::{PushMessage, PushTransport};

const ON_THE_COMPUTER: &str = "Do this on the computer itself.";
const MANAGE_HERE: &str = "Manage remembered computers on the computer itself.";
const NO_PUSH: &str =
    "Notifications for a remote computer are not supported through a local proxy.";

struct CountingPush(AtomicUsize);

impl PushTransport for CountingPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(201)
    }
}

struct Pair {
    service: FakeService,
    home: TestServer,
    home_client: common::Client,
    work: TestServer,
    work_client: common::Client,
    pushes: Arc<CountingPush>,
}

async fn link_named(service: &FakeService, name: &str) -> StoredLink {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, name, &keys)
        .await
        .unwrap();
    StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: 1,
    }
}

async fn until_relay(client: &mut common::Client) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let relay = client.ok("connect.status", json!({})).await["status"]["relay"]
            .as_str()
            .unwrap()
            .to_owned();
        if relay == "online" {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the relay stayed {relay}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// After `drop_relay` or `set_down`, status can still say "online" until the supervisor
/// notices. Wait until both computers have opened a new socket and Home still says online.
async fn until_reconnected(service: &FakeService, client: &mut common::Client) {
    let before = service.relay_connects();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let relay = client.ok("connect.status", json!({})).await["status"]["relay"]
            .as_str()
            .unwrap()
            .to_owned();
        if service.relay_connects() >= before + 2 && relay == "online" {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let again = client.ok("connect.status", json!({})).await["status"]["relay"]
                .as_str()
                .unwrap()
                .to_owned();
            if again == "online" && service.relay_connects() >= before + 2 {
                return;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the relay did not come back ({relay})"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `home_last`: Home is the computer the stand-in treats as current, so `replace` hits it.
async fn pair(home_last: bool) -> Pair {
    let service = FakeService::start().await;
    service.set_max_computers(2);
    let (first_name, second_name) = if home_last {
        ("Work", "Home")
    } else {
        ("Home", "Work")
    };
    let first = link_named(&service, first_name).await;
    let second = link_named(&service, second_name).await;
    let (home_link, work_link) = if home_last {
        (second, first)
    } else {
        (first, second)
    };
    let origin = service.url.as_str().trim_end_matches('/').to_owned();
    let pushes = Arc::new(CountingPush(AtomicUsize::new(0)));
    let recorded = pushes.clone();
    let home = TestServer::start_unconnected_with({
        let origin = origin.clone();
        move |config| {
            connect_link::save(&config.home, &home_link).unwrap();
            config.connect_url = Some(origin);
        }
    })
    .await;
    let work = TestServer::start_unconnected_with(move |config| {
        connect_link::save(&config.home, &work_link).unwrap();
        config.connect_url = Some(origin);
        config.push = Some(recorded);
    })
    .await;
    home.connect_harnesses().await;
    let mut home_client = home.client().await;
    let mut work_client = work.client().await;
    until_relay(&mut home_client).await;
    until_relay(&mut work_client).await;
    Pair {
        service,
        home,
        home_client,
        work,
        work_client,
        pushes,
    }
}

async fn remember(pair: &mut Pair) -> String {
    let code = pair.home_client.ok("connect.pair_start", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let added = pair
        .work_client
        .ok("remotes.add_by_code", json!({"code": code, "name": "Home"}))
        .await;
    added["remote"]["id"].as_str().unwrap().to_owned()
}

async fn login_remote(work: &TestServer, remote_id: &str) -> (common::Client, Value) {
    let token = work.pair("Laptop").await;
    let mut client = work.connect().await;
    let login = client
        .ok(
            "auth.login",
            json!({"token": token, "remote_id": remote_id}),
        )
        .await;
    (client, login)
}

async fn until_close(client: &mut common::Client) -> (u16, String, Vec<Value>) {
    let mut texts = Vec::new();
    loop {
        match client.incoming().await {
            IncomingFrame::Json(frame) => texts.push(frame),
            IncomingFrame::Close { code, reason } => return (code, reason, texts),
        }
    }
}

async fn login_closes(work: &TestServer, remote_id: &str) -> (u16, String, Vec<Value>) {
    let token = work.pair("Laptop").await;
    let mut client = work.connect().await;
    client
        .send_text(
            &json!({"id": "1", "method": "auth.login", "params": {"token": token, "remote_id": remote_id}})
                .to_string(),
        )
        .await;
    until_close(&mut client).await
}

fn device_link(work: &TestServer) -> DeviceLink {
    let file: Value = serde_json::from_slice(
        &std::fs::read(work.dir.path().join("data").join("connect-remotes.json")).unwrap(),
    )
    .unwrap();
    let remote = &file["remotes"][0];
    let computer_public_key = remote["computer_public_key"]
        .as_array()
        .unwrap()
        .iter()
        .map(|byte| byte.as_u64().unwrap() as u8)
        .collect();
    DeviceLink {
        device_id: remote["device_id"].as_str().unwrap().to_owned(),
        computer_id: remote["computer_id"].as_str().unwrap().to_owned(),
        computer_name: remote["name"].as_str().unwrap().to_owned(),
        computer_public_key,
        credential: remote["credential"].as_str().unwrap().to_owned(),
    }
}

fn response_ids(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|frame| {
            frame
                .get("id")
                .and_then(|id| id.as_str())
                .map(str::to_owned)
        })
        .collect()
}

/// Builds a fresh valid Web Push subscription at runtime (no fixed keys in source).
fn test_push_subscription() -> Value {
    use p256::elliptic_curve::sec1::ToSec1Point;
    let secret = loop {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).unwrap();
        if let Ok(key) = p256::SecretKey::from_slice(&bytes) {
            break key;
        }
    };
    let mut auth = [0u8; 16];
    getrandom::fill(&mut auth).unwrap();
    let p256dh = Base64UrlSafeNoPadding::encode_to_string(
        secret.public_key().to_sec1_point(false).as_bytes(),
    )
    .unwrap();
    let auth = Base64UrlSafeNoPadding::encode_to_string(auth).unwrap();
    json!({
        "subscription": {
            "endpoint": "https://push.example.test/sub/work-separation",
            "keys": {
                "p256dh": p256dh,
                "auth": auth,
            }
        }
    })
}

async fn until_live_channels(
    service: &FakeService,
    computer_id: &str,
    expected: usize,
    bound: Duration,
) {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        if service.live_device_channels(computer_id) == expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "live_device_channels stayed {} (expected {expected})",
            service.live_device_channels(computer_id)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Connects a local `/ws` client with a small TCP receive buffer, logs into `remote_id`, and
/// returns the raw WebSocket stream so the test can deliberately never read from it.
async fn login_stalled_remote(
    work: &TestServer,
    remote_id: &str,
) -> (
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    Value,
) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let token = work.pair("Stalled laptop").await;
    let tcp = tokio::net::TcpSocket::new_v4().unwrap();
    let _ = tcp.set_recv_buffer_size(16 * 1024);
    let stream = tcp.connect(work.server.address()).await.unwrap();
    let url = format!("ws://{}/ws", work.server.address());
    let (mut socket, _) = tokio_tungstenite::client_async(url, stream).await.unwrap();
    socket
        .send(Message::text(
            json!({
                "id": "login",
                "method": "auth.login",
                "params": {"token": token, "remote_id": remote_id}
            })
            .to_string(),
        ))
        .await
        .unwrap();
    let login = match tokio::time::timeout(PATIENCE, socket.next())
        .await
        .expect("login timed out")
    {
        Some(Ok(Message::Text(text))) => {
            let frame: Value = serde_json::from_str(text.as_str()).unwrap();
            assert_eq!(frame["ok"], Value::Bool(true), "{frame}");
            frame["result"].clone()
        }
        other => panic!("unexpected login frame: {other:?}"),
    };
    (socket, login)
}

async fn fill_stalled_proxy(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    company_id: &str,
    path: &str,
) {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;

    // 40 blocked requests with large ids (~10 MiB of immediate local answers) PLUS 20 remote
    // `memory.read` requests (~4 MiB of remote answers) guarantee the local `/ws` TCP buffer is
    // completely full while the client never reads a single byte.
    let pad = "p".repeat(128 * 1024);
    for i in 1..=30 {
        let req = json!({
            "id": format!("blk-{i}-{pad}"),
            "method": "remotes.list",
            "params": {},
        })
        .to_string();
        if tokio::time::timeout(Duration::from_millis(500), socket.send(Message::text(req)))
            .await
            .is_err()
        {
            break;
        }
    }
    for i in 1..=20 {
        let req = json!({
            "id": format!("read-{i}"),
            "method": "memory.read",
            "params": {"company_id": company_id, "path": path},
        })
        .to_string();
        if tokio::time::timeout(Duration::from_millis(500), socket.send(Message::text(req)))
            .await
            .is_err()
        {
            break;
        }
    }
}

#[tokio::test]
async fn a_task_on_the_other_computer_streams_here_and_stays_off_this_computer() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;

    // Register a real push subscription on Work and prove its push pipeline is live before
    // running push-worthy events (a failed run and an approval request) on Home through the proxy.
    pair.work_client
        .ok("push.subscribe", test_push_subscription())
        .await;
    pair.work_client.ok("push.test", json!({})).await;
    let push_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while pair.pushes.0.load(Ordering::SeqCst) < 1 {
        assert!(
            tokio::time::Instant::now() < push_deadline,
            "Work's own push.test never reached CountingPush"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pushes_before = pair.pushes.0.load(Ordering::SeqCst);

    let (mut proxy, login) = login_remote(&pair.work, &remote_id).await;
    assert_eq!(login["device"]["name"], "Laptop");
    assert!(login["server"]["api_level"].as_u64().unwrap() >= 7);
    assert_eq!(login["remote"]["id"], remote_id);
    assert_eq!(login["remote"]["name"], "Home");
    assert!(
        !login["remote"]["connect_device_id"]
            .as_str()
            .unwrap()
            .is_empty()
    );

    let listed = pair.work_client.ok("remotes.list", json!({})).await;
    assert!(listed["remotes"][0]["last_connected_at"].as_i64().is_some());

    let home_computer =
        pair.home_client.ok("connect.status", json!({})).await["status"]["computer_id"]
            .as_str()
            .unwrap()
            .to_owned();
    let remote_status = proxy.ok("connect.status", json!({})).await;
    assert_eq!(remote_status["status"]["computer_id"], home_computer);

    let company = proxy.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap();
    proxy
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    let agent = proxy
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": fake_agent("complete_task"),
            }),
        )
        .await["agent"]
        .clone();
    let task = proxy
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Ship the walking skeleton",
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();

    let mut saw_run_event = false;
    loop {
        let event = proxy.event().await;
        assert!(
            event.get("event").is_some(),
            "one envelope, not a batch: {event}"
        );
        if event["event"] == "run.event" {
            saw_run_event = true;
        }
        if event["event"] == "run.finished" {
            break;
        }
    }
    assert!(saw_run_event, "a live run event arrived as its own frame");
    let done = proxy
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task["id"]}),
        )
        .await;
    assert_eq!(done["task"]["status"], "done");

    // Run two push-worthy actions on Home through the proxy: a failing run and an approval
    // request. Either one would trigger a push on Work if remote events reached Work's engine.
    let failing_agent = proxy
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bea",
                "title": "Tester",
                "adapter": "claude_code",
                "adapter_config": fake_agent("fail"),
            }),
        )
        .await["agent"]
        .clone();
    proxy
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Fail on Home",
                "assignee_agent_id": failing_agent["id"],
            }),
        )
        .await;
    let failed = proxy.event_named("run.finished").await;
    assert_eq!(failed["data"]["run"]["status"], "failed");

    let approval_agent = proxy
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Cy",
                "title": "Planner",
                "adapter": "claude_code",
                "adapter_config": fake_agent("ask_approval"),
            }),
        )
        .await["agent"]
        .clone();
    proxy
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Ask approval on Home",
                "assignee_agent_id": approval_agent["id"],
            }),
        )
        .await;
    let mut saw_approval = false;
    loop {
        let event = proxy.event().await;
        if event["event"] == "approval.requested" {
            saw_approval = true;
        }
        if event["event"] == "run.finished" {
            break;
        }
    }
    assert!(saw_approval, "Home emitted approval.requested");
    // Give Work's async push listener a moment in case anything leaked into Work's engine.
    tokio::time::sleep(Duration::from_millis(150)).await;

    assert_eq!(
        pair.work.server.store().list_companies().unwrap().len(),
        0,
        "this computer stored the other computer's company"
    );
    let companies = pair.work.dir.path().join("data").join("companies");
    assert!(
        !companies.exists() || std::fs::read_dir(&companies).unwrap().next().is_none(),
        "this computer wrote a company database"
    );
    assert_eq!(
        pair.pushes.0.load(Ordering::SeqCst),
        pushes_before,
        "a remote failure or approval triggered a local push on Work"
    );
    let work_usage = pair.work_client.ok("usage.windows", json!({})).await;
    assert_eq!(
        work_usage["windows"].as_array().unwrap().len(),
        0,
        "this computer recorded a usage window from the other computer"
    );
    assert_eq!(pair.home.server.store().list_companies().unwrap().len(), 1);

    let blocked = [
        (
            "auth.login",
            json!({"token": "x"}),
            ErrorCode::Invalid,
            "already logged in",
        ),
        (
            "connect.account",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "connect.pair_start",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        ("remotes.list", json!({}), ErrorCode::Conflict, MANAGE_HERE),
        (
            "remotes.add_by_code",
            json!({}),
            ErrorCode::Conflict,
            MANAGE_HERE,
        ),
        (
            "remotes.rename",
            json!({}),
            ErrorCode::Conflict,
            MANAGE_HERE,
        ),
        (
            "remotes.remove",
            json!({}),
            ErrorCode::Conflict,
            MANAGE_HERE,
        ),
        ("push.public_key", json!({}), ErrorCode::Conflict, NO_PUSH),
        ("push.subscribe", json!({}), ErrorCode::Conflict, NO_PUSH),
        ("push.unsubscribe", json!({}), ErrorCode::Conflict, NO_PUSH),
        ("push.test", json!({}), ErrorCode::Conflict, NO_PUSH),
        ("push.set_live", json!({}), ErrorCode::Conflict, NO_PUSH),
        // Updates: the other computer's refusal, in its words (`plan/10` §6).
        (
            "update.check",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "update.apply",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "update.set_mode",
            json!({"mode": "off"}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "update.dismiss_notes",
            json!({"version": "0.14.0"}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        // Composio install-level key controls: same local-only rule (`plan/11` §7).
        (
            "composio.set_key",
            json!({"api_key": (["made", "up", "remote", "key"].join("-"))}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "composio.remove_key",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "composio.test_key",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        // The OpenRouter key: the same rule (`plan/15` §4).
        (
            "openrouter.set_key",
            json!({"api_key": (["made", "up", "remote", "key"].join("-"))}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "openrouter.remove_key",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
        (
            "openrouter.test_key",
            json!({}),
            ErrorCode::Conflict,
            ON_THE_COMPUTER,
        ),
    ];
    for (method, params, code, message) in blocked {
        let error = proxy.call(method, params).await.unwrap_err();
        assert_eq!(error.code, code, "{method}");
        assert_eq!(error.message, message, "{method}");
    }
    // The state of the computer the socket reaches may be seen, and nothing about it changed.
    let seen = proxy.ok("update.status", json!({})).await;
    assert_eq!(seen["running"], env!("CARGO_PKG_VERSION"));
    let composio_seen = proxy.ok("composio.status", json!({})).await;
    assert_eq!(composio_seen["key"], json!({"set": false}));
    let openrouter_seen = proxy.ok("openrouter.status", json!({})).await;
    assert_eq!(openrouter_seen["key"], json!({"set": false}));
    assert_eq!(
        pair.home.server.store().update_state().unwrap().mode,
        None,
        "a remote device changed the other computer's update mode"
    );
    // Binary frames are ignored on `/ws` (matching `WsTransport::recv`) and must not close the
    // proxy.
    proxy.send_binary(vec![0x01, 0x02, 0x03]).await;
    // Forwarded: the next answer still matches this request's id.
    proxy.ok("connect.pair_cancel", json!({})).await;
    proxy.ok("companies.list", json!({})).await;

    let stop = tokio::spawn(async move { pair.work.stop().await });
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (1000, "server_stopping"));
    stop.await.unwrap();
    pair.home.stop().await;
}

#[tokio::test]
async fn close_codes_report_the_relay_and_never_replay_a_request() {
    let mut pair = pair(true).await;
    let remote_id = remember(&mut pair).await;

    let keys = generate_computer_keys();
    pair.service
        .set_override_access_pass_computer_key(Some(keys.public_key.clone()));
    let (code, reason, texts) = login_closes(&pair.work, &remote_id).await;
    assert_eq!((code, reason.as_str()), (4400, "computer_key_mismatch"));
    assert!(
        texts
            .iter()
            .all(|frame| frame.get("ok") != Some(&Value::Bool(true))),
        "a mismatched key still logged in: {texts:?}"
    );
    pair.service.set_override_access_pass_computer_key(None);

    pair.service.refuse_next_access_pass(429, "rate_limited");
    let (code, reason, texts) = login_closes(&pair.work, &remote_id).await;
    assert_eq!((code, reason.as_str()), (4009, "rate_limited"), "{texts:?}");

    pair.service.set_down(true);
    let (code, reason, texts) = login_closes(&pair.work, &remote_id).await;
    assert_eq!(
        (code, reason.as_str()),
        (4904, "service_error"),
        "{texts:?}"
    );
    pair.service.set_down(false);
    until_reconnected(&pair.service, &mut pair.home_client).await;

    let (mut proxy, _) = login_remote(&pair.work, &remote_id).await;
    proxy
        .send_text(r#"{"id":"7","method":"companies.list","params":{}}"#)
        .await;
    pair.service.drop_relay();
    let (code, reason, texts) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4002, "computer_offline"));
    let ids = response_ids(&texts);
    assert!(
        ids.iter().filter(|id| id.as_str() == "7").count() <= 1,
        "companies.list was sent more than once: {texts:?}"
    );
    until_reconnected(&pair.service, &mut pair.home_client).await;

    let (mut proxy, login) = login_remote(&pair.work, &remote_id).await;
    let device_id = login["device"]["id"].as_str().unwrap().to_owned();
    pair.work_client
        .ok("devices.revoke", json!({"device_id": device_id}))
        .await;
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4401, "device_refused"));

    let (mut proxy, login) = login_remote(&pair.work, &remote_id).await;
    let connect_device_id = login["remote"]["connect_device_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let status = pair.home_client.ok("connect.status", json!({})).await;
        if status.to_string().contains(&connect_device_id) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the paired device never showed up on Home"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    pair.home_client
        .ok(
            "connect.refuse",
            json!({"connect_device_id": connect_device_id}),
        )
        .await;
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4401, "device_refused"));
    pair.home_client
        .ok(
            "connect.allow",
            json!({"connect_device_id": connect_device_id}),
        )
        .await;

    let (mut proxy, _) = login_remote(&pair.work, &remote_id).await;
    pair.service.replace();
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4005, "computer_reconnected"));

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn removing_the_remote_or_the_paired_device_closes_the_proxy() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;

    let (mut proxy, _) = login_remote(&pair.work, &remote_id).await;
    let link = device_link(&pair.work);
    let cfg = ConnectConfig::new(pair.service.url.clone()).unwrap();
    delete_paired_device_self(&cfg, &link).await.unwrap();
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4004, "device_removed"));

    let (code, reason, texts) = login_closes(&pair.work, &remote_id).await;
    assert_eq!(
        (code, reason.as_str()),
        (4901, "device_not_found"),
        "{texts:?}"
    );

    // The service credential is gone and the row is still here, so the next dial is refused.
    // Remove the row, then pair again and unlink that computer under a live proxy.
    pair.work_client
        .ok("remotes.remove", json!({"remote_id": remote_id}))
        .await;
    let remote_id = remember(&mut pair).await;
    let (mut proxy, _) = login_remote(&pair.work, &remote_id).await;
    let computer_id = device_link(&pair.work).computer_id.clone();
    pair.service.unlink_computer(&computer_id);
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4003, "computer_unlinked"));

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn removing_the_row_closes_the_open_proxy() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
    let (mut proxy, _) = login_remote(&pair.work, &remote_id).await;
    pair.work_client
        .ok("remotes.remove", json!({"remote_id": remote_id}))
        .await;
    let (code, reason, _) = until_close(&mut proxy).await;
    assert_eq!((code, reason.as_str()), (4004, "device_removed"));
    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn a_stalled_reader_still_tears_down_on_revoke_remove_and_shutdown() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
    let home_computer =
        pair.home_client.ok("connect.status", json!({})).await["status"]["computer_id"]
            .as_str()
            .unwrap()
            .to_owned();
    let company = pair
        .home_client
        .ok("companies.create", json!({"name": "Big"}))
        .await["company"]
        .clone();
    let company_id = company["id"].as_str().unwrap().to_owned();
    let content = format!("# Big\n\n{}\n", "x".repeat(200 * 1024));
    pair.home_client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/big.md",
                "content": content,
                "message": "seed big page",
            }),
        )
        .await;

    // 1. Stalled reader + local device revocation.
    let (mut stalled_revoke, login) = login_stalled_remote(&pair.work, &remote_id).await;
    let device_id = login["device"]["id"].as_str().unwrap().to_owned();
    until_live_channels(&pair.service, &home_computer, 1, Duration::from_secs(3)).await;
    fill_stalled_proxy(&mut stalled_revoke, &company_id, "knowledge/big.md").await;
    // Wait briefly so Work's proxy task is blocked inside `socket.send`.
    tokio::time::sleep(Duration::from_millis(200)).await;
    pair.work_client
        .ok("devices.revoke", json!({"device_id": device_id}))
        .await;
    until_live_channels(&pair.service, &home_computer, 0, Duration::from_secs(4)).await;
    drop(stalled_revoke);

    // 2. Stalled reader + `remotes.remove` (with `DELETE /v1/devices/me` failing so only the
    // local proxy teardown can close the relay channel).
    let (mut stalled_remove, _) = login_stalled_remote(&pair.work, &remote_id).await;
    until_live_channels(&pair.service, &home_computer, 1, Duration::from_secs(3)).await;
    fill_stalled_proxy(&mut stalled_remove, &company_id, "knowledge/big.md").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (delete_entered, release_delete) = pair.service.pause_next_delete_device_me();
    let release = tokio::spawn(async move {
        let _ = delete_entered.await;
        let _ = release_delete.send(true);
    });
    pair.work_client
        .ok("remotes.remove", json!({"remote_id": remote_id}))
        .await;
    release.await.unwrap();
    until_live_channels(&pair.service, &home_computer, 0, Duration::from_secs(4)).await;
    drop(stalled_remove);

    // 3. Stalled reader + server shutdown.
    let remote_id = remember(&mut pair).await;
    let (mut stalled_stop, _) = login_stalled_remote(&pair.work, &remote_id).await;
    until_live_channels(&pair.service, &home_computer, 1, Duration::from_secs(3)).await;
    fill_stalled_proxy(&mut stalled_stop, &company_id, "knowledge/big.md").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let Pair {
        service,
        home,
        work,
        ..
    } = pair;
    tokio::time::timeout(Duration::from_secs(5), work.stop())
        .await
        .expect("shutdown hung on a stalled proxy reader");
    until_live_channels(&service, &home_computer, 0, Duration::from_secs(4)).await;
    drop(stalled_stop);
    home.stop().await;
}

#[tokio::test]
async fn incoming_frames_flow_while_outbound_pacing_waits() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
    let (mut proxy, login) = login_remote(&pair.work, &remote_id).await;
    let device_id = login["device"]["id"].as_str().unwrap().to_owned();

    let company = pair
        .home_client
        .ok("companies.create", json!({"name": "Paced"}))
        .await["company"]
        .clone();
    let company_id = company["id"].as_str().unwrap().to_owned();
    proxy
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    // Fill the 59 frames / 10 s device pacer window cleanly one request at a time (Message 0 +
    // events.subscribe = 2 frames; 57 more `companies.list` calls reach 59 without overflowing
    // Home's 32-message per-session queue).
    for _ in 0..57 {
        proxy.ok("companies.list", json!({})).await;
    }
    // The 60th frame parks the outbound forwarder inside `DevicePacer` for ~10 s.
    proxy
        .send_text(r#"{"id":"pace-hit","method":"companies.list","params":{}}"#)
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Trigger an event directly on Home while the proxy's outbound side is paced.
    pair.home_client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "While paced"}),
        )
        .await;

    // The incoming `task.created` event must arrive well before the 10 s pacing window expires.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match proxy.incoming().await {
                IncomingFrame::Json(frame) if frame["event"] == "task.created" => break,
                IncomingFrame::Json(_) => continue,
                IncomingFrame::Close { code, reason } => {
                    panic!("proxy closed unexpectedly: {code} {reason}")
                }
            }
        }
    })
    .await
    .expect("incoming frames stalled while outbound pacing was waiting");

    // Revoking the local device while outbound is still paced must also tear down promptly.
    pair.work_client
        .ok("devices.revoke", json!({"device_id": device_id}))
        .await;
    let (code, reason, _) = tokio::time::timeout(Duration::from_secs(3), until_close(&mut proxy))
        .await
        .expect("revoke stalled while outbound pacing was waiting");
    assert_eq!((code, reason.as_str()), (4401, "device_refused"));

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn open_channel_racing_remotes_remove_does_not_open_a_proxy() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
    let home_computer =
        pair.home_client.ok("connect.status", json!({})).await["status"]["computer_id"]
            .as_str()
            .unwrap()
            .to_owned();

    // Pause `remotes.remove` inside `forget_at_service` (after `publish_removed`, before
    // `forget_stored` deletes the row from `connect-remotes.json`).
    let (delete_entered, release_delete) = pair.service.pause_next_delete_device_me();
    let mut work_client = pair.work_client;
    let remove_id = remote_id.clone();
    let removing = tokio::spawn(async move {
        work_client
            .ok("remotes.remove", json!({"remote_id": remove_id}))
            .await;
    });
    tokio::time::timeout(Duration::from_secs(5), delete_entered)
        .await
        .expect("remotes.remove did not reach DELETE /v1/devices/me")
        .unwrap();

    // Start `auth.login { remote_id }` during the window: it subscribes after `publish_removed`,
    // reads the still-present row, completes `DeviceChannel::connect`, then waits on `remotes_gate`
    // in `touch_connected`.
    let token = pair.work.pair("Racing laptop").await;
    let mut racing = pair.work.connect().await;
    racing
        .send_text(
            &json!({"id": "1", "method": "auth.login", "params": {"token": token, "remote_id": remote_id}})
                .to_string(),
        )
        .await;
    until_live_channels(&pair.service, &home_computer, 1, Duration::from_secs(5)).await;

    // Release `DELETE /v1/devices/me` with a 500 error so the service leaves the relay channel up;
    // `remotes.remove` still deletes the local row and releases `remotes_gate`.
    let _ = release_delete.send(true);
    tokio::time::timeout(Duration::from_secs(5), removing)
        .await
        .expect("remotes.remove hung")
        .unwrap();

    let (code, reason, texts) =
        tokio::time::timeout(Duration::from_secs(5), until_close(&mut racing))
            .await
            .expect("racing auth.login opened a proxy instead of closing");
    assert_eq!((code, reason.as_str()), (4004, "device_removed"));
    assert!(
        texts
            .iter()
            .all(|frame| frame.get("ok") != Some(&Value::Bool(true))),
        "a removed remote still logged in: {texts:?}"
    );
    until_live_channels(&pair.service, &home_computer, 0, Duration::from_secs(4)).await;

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn shutdown_interrupts_an_in_flight_remote_dial() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
    let (pass_entered, _release_pass) = pair.service.pause_next_access_pass();

    let token = pair.work.pair("Dialing laptop").await;
    let mut dialing = pair.work.connect().await;
    dialing
        .send_text(
            &json!({"id": "1", "method": "auth.login", "params": {"token": token, "remote_id": remote_id}})
                .to_string(),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(5), pass_entered)
        .await
        .expect("dial did not reach access-pass")
        .unwrap();

    let Pair { home, work, .. } = pair;
    let stop = tokio::spawn(async move { work.stop().await });
    let (code, reason, texts) =
        tokio::time::timeout(Duration::from_secs(4), until_close(&mut dialing))
            .await
            .expect("shutdown did not interrupt the in-flight remote dial");
    assert_eq!((code, reason.as_str()), (1000, "server_stopping"));
    assert!(texts.is_empty(), "{texts:?}");
    tokio::time::timeout(Duration::from_secs(4), stop)
        .await
        .expect("server shutdown hung on in-flight dial")
        .unwrap();
    home.stop().await;
}
