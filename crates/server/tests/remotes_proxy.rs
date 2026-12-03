//! A local `/ws` bound to a remembered computer: the task runs on that computer, and this
//! computer keeps none of it.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{IncomingFrame, PATIENCE, TestServer, fake_agent};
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

#[tokio::test]
async fn a_task_on_the_other_computer_streams_here_and_stays_off_this_computer() {
    let mut pair = pair(false).await;
    let remote_id = remember(&mut pair).await;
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
    assert_eq!(pair.pushes.0.load(Ordering::SeqCst), 0, "a push was sent");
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
    ];
    for (method, params, code, message) in blocked {
        let error = proxy.call(method, params).await.unwrap_err();
        assert_eq!(error.code, code, "{method}");
        assert_eq!(error.message, message, "{method}");
    }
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
    assert_eq!(
        ids.iter().filter(|id| id.as_str() == "7").count(),
        ids.iter().filter(|id| id.as_str() == "7").count().min(1),
        "companies.list was sent more than once: {texts:?}"
    );
    assert!(ids.iter().filter(|id| id.as_str() == "7").count() <= 1);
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
