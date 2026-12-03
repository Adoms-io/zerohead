//! Remembered computers: two local servers and the stand-in Connect service.
//! A pairing code and a device credential are built while the test runs. Neither may show up in
//! an answer, an event, an error, or a zerohead log line.

mod common;

use std::sync::Mutex;
use std::time::Duration;

use common::{PATIENCE, TestServer};
use serde_json::{Value, json};
use zerohead_core::{ErrorCode, RpcError};
use zerohead_link::testing::{FakeChannel, FakeService};
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};

const LAST: u8 = 0x00;
const MORE: u8 = 0x01;

const TOO_MANY: &str =
    "That computer already has 8 paired devices. Remove one on that computer first.";
const BAD_CODE: &str = "That code is not valid or has expired.";
const ALREADY: &str = "That computer is already in this list. Remove it first.";
const ON_THE_COMPUTER: &str = "Manage remembered computers on the computer itself.";
const NAME_LIMIT: &str = "The name must be between 1 and 100 characters.";

struct Pair {
    service: FakeService,
    home: TestServer,
    home_client: common::Client,
    work: TestServer,
    work_client: common::Client,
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

fn origin_of(service: &FakeService) -> String {
    service.url.as_str().trim_end_matches('/').to_owned()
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

/// Home and Work, both linked at one stand-in, each with a logged-in local client.
async fn pair() -> Pair {
    let service = FakeService::start().await;
    service.set_max_computers(2);
    let home_link = link_named(&service, "Home").await;
    let work_link = link_named(&service, "Work").await;
    let origin = origin_of(&service);
    let home = TestServer::start_unconnected_with(|config| {
        connect_link::save(&config.home, &home_link).unwrap();
        config.connect_url = Some(origin.clone());
    })
    .await;
    let work = TestServer::start_unconnected_with(|config| {
        connect_link::save(&config.home, &work_link).unwrap();
        config.connect_url = Some(origin);
    })
    .await;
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
    }
}

async fn show_code(home: &mut common::Client) -> String {
    home.ok("connect.pair_start", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn remotes_file(server: &TestServer) -> std::path::PathBuf {
    server.dir.path().join("data").join("connect-remotes.json")
}

fn credential_in(server: &TestServer) -> String {
    let file: Value =
        serde_json::from_slice(&std::fs::read(remotes_file(server)).unwrap()).unwrap();
    file["remotes"][0]["credential"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn assert_secret_absent(label: &str, text: &str, secret: &str) {
    assert!(
        !secret.is_empty() && !text.contains(secret),
        "{label} included a secret it must not"
    );
}

fn assert_clean(label: &str, text: &str, code: &str, credential: Option<&str>) {
    assert_secret_absent(label, text, code);
    if let Some(credential) = credential {
        assert_secret_absent(label, text, credential);
    }
}

/// A device's side of the protocol through the relay.
struct Remote {
    channel: FakeChannel,
    next_id: u64,
    events: std::collections::VecDeque<Value>,
    batched: std::collections::VecDeque<Value>,
}

impl Remote {
    async fn open(service: &FakeService) -> Self {
        let phone = service.add_device("Phone");
        let mut remote = Self {
            channel: service.connect(&phone),
            next_id: 0,
            events: std::collections::VecDeque::new(),
            batched: std::collections::VecDeque::new(),
        };
        remote.ok("companies.list", json!({})).await;
        remote
    }

    fn send_text(&mut self, text: &str) {
        let mut message = vec![LAST];
        message.extend_from_slice(text.as_bytes());
        self.channel.send(&message);
    }

    async fn frame_within(&mut self, patience: Duration) -> Option<Value> {
        if let Some(next) = self.batched.pop_front() {
            return Some(next);
        }
        let mut joined = Vec::new();
        loop {
            let piece = self.channel.recv(patience).await.ok()?;
            assert!(!piece.is_empty(), "an empty channel message");
            joined.extend_from_slice(&piece[1..]);
            match piece[0] {
                LAST => {
                    let mut envelopes: std::collections::VecDeque<Value> =
                        zerohead_link::testing::envelopes(&joined)
                            .expect("an envelope or a batch")
                            .into();
                    let first = envelopes.pop_front().expect("a batch is not empty");
                    self.batched.extend(envelopes);
                    return Some(first);
                }
                MORE => continue,
                other => panic!("unknown piece flag {other}"),
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        self.send_text(&json!({"id": id, "method": method, "params": params}).to_string());
        loop {
            let frame = self
                .frame_within(PATIENCE)
                .await
                .expect("the channel closed");
            if frame.get("event").is_some() {
                self.events.push_back(frame);
                continue;
            }
            assert_eq!(frame["id"], id.as_str());
            return match frame["ok"].as_bool() {
                Some(true) => Ok(frame["result"].clone()),
                _ => Err(serde_json::from_value(frame["error"].clone()).unwrap()),
            };
        }
    }

    async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error:?}"))
    }

    fn take_events(&mut self) -> Vec<Value> {
        self.events.drain(..).collect()
    }

    async fn collect(&mut self, wait: Duration) -> Vec<Value> {
        let mut found = self.take_events();
        let deadline = tokio::time::Instant::now() + wait;
        while let Some(frame) = self
            .frame_within(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .await
        {
            found.push(frame);
            if tokio::time::Instant::now() >= deadline {
                break;
            }
        }
        found
    }
}

fn no_remotes_event(frames: &[Value]) {
    for frame in frames {
        assert_ne!(
            frame["event"], "remotes.changed",
            "a remote session was told about remembered computers"
        );
    }
}

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

#[derive(Clone, Copy)]
struct LogWriter;

impl std::io::Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> LogWriter {
        LogWriter
    }
}

fn capture_logs() {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::filter::filter_fn;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let layer = tracing_subscriber::fmt::layer()
            .with_writer(LogWriter)
            .with_ansi(false)
            .with_filter(filter_fn(|meta| meta.target().starts_with("zerohead")));
        let _ = tracing_subscriber::registry().with(layer).try_init();
    });
}

fn logs() -> String {
    let log = LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    String::from_utf8_lossy(&log).into_owned()
}

#[tokio::test]
async fn a_code_adds_renames_and_removes_a_computer_without_leaking_secrets() {
    capture_logs();
    let mut pair = pair().await;
    pair.service.set_max_paired_devices(1);
    let mut spectator = pair.work.client().await;

    let listed = pair.work_client.ok("remotes.list", json!({})).await;
    assert_eq!(listed["remotes"].as_array().unwrap().len(), 0);
    let local_name = listed["local_name"].as_str().unwrap();
    assert!(!local_name.is_empty() && local_name.chars().count() <= 100);

    let code = show_code(&mut pair.home_client).await;
    let added = pair
        .work_client
        .ok(
            "remotes.add_by_code",
            json!({"code": code, "name": "Home computer"}),
        )
        .await;
    let remote = &added["remote"];
    assert_eq!(remote["name"], "Home computer");
    assert!(remote["id"].as_str().unwrap().len() > 10);
    assert!(!remote["computer_id"].as_str().unwrap().is_empty());
    assert!(!remote["device_id"].as_str().unwrap().is_empty());
    assert!(remote["added_at"].as_i64().unwrap() > 0);
    assert!(remote.get("last_connected_at").is_none() || remote["last_connected_at"].is_null());
    assert!(remote.get("credential").is_none());
    assert!(remote.get("private_key").is_none());
    let device_id = remote["device_id"].as_str().unwrap().to_owned();
    let remote_id = remote["id"].as_str().unwrap().to_owned();

    let event = pair.work_client.event_named("remotes.changed").await;
    assert!(event.get("company_id").is_none() || event["company_id"].is_null());
    assert_eq!(event["data"]["remotes"][0]["id"], remote_id);
    let spectator_event = spectator.event_named("remotes.changed").await;
    assert_eq!(
        spectator_event["data"]["remotes"][0]["name"],
        "Home computer"
    );

    let credential = credential_in(&pair.work);
    let answer = added.to_string();
    let event_text = format!("{event}{spectator_event}");
    assert_clean("add answer", &answer, &code, Some(&credential));
    assert_clean("remotes.changed", &event_text, &code, Some(&credential));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(remotes_file(&pair.work))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(
        pair.service.device_ids().iter().any(|id| id == &device_id),
        "the paired device was not registered"
    );

    pair.service.set_down(true);
    let renamed = pair
        .work_client
        .ok(
            "remotes.rename",
            json!({"remote_id": remote_id, "name": "  House  "}),
        )
        .await;
    assert_eq!(renamed["remote"]["name"], "House");
    assert_eq!(renamed["remote"]["id"], remote_id);
    let rename_event = pair.work_client.event_named("remotes.changed").await;
    assert_eq!(rename_event["data"]["remotes"][0]["name"], "House");
    assert_clean("rename", &renamed.to_string(), &code, Some(&credential));

    pair.work_client
        .ok("remotes.remove", json!({"remote_id": remote_id}))
        .await;
    let removed = pair.work_client.event_named("remotes.changed").await;
    assert_eq!(removed["data"]["remotes"].as_array().unwrap().len(), 0);
    let after = pair.work_client.ok("remotes.list", json!({})).await;
    assert_eq!(after["remotes"].as_array().unwrap().len(), 0);
    // The service was down, so the delete warned. The credential must not be in that warning.
    assert_clean(
        "log after a remove while the service is down",
        &logs(),
        &code,
        Some(&credential),
    );
    pair.service.set_down(false);

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn remove_deletes_the_paired_device_and_frees_its_slot() {
    capture_logs();
    let mut pair = pair().await;
    pair.service.set_max_paired_devices(1);
    let code = show_code(&mut pair.home_client).await;
    let added = pair
        .work_client
        .ok("remotes.add_by_code", json!({"code": code}))
        .await;
    let device_id = added["remote"]["device_id"].as_str().unwrap().to_owned();
    let remote_id = added["remote"]["id"].as_str().unwrap().to_owned();
    assert_eq!(added["remote"]["name"], "Home");
    let _ = pair.work_client.event_named("remotes.changed").await;

    pair.work_client
        .ok("remotes.remove", json!({"remote_id": remote_id}))
        .await;
    let _ = pair.work_client.event_named("remotes.changed").await;
    assert!(
        !pair.service.device_ids().iter().any(|id| id == &device_id),
        "DELETE /v1/devices/me did not remove the paired device"
    );

    let again = show_code(&mut pair.home_client).await;
    let second = pair
        .work_client
        .ok(
            "remotes.add_by_code",
            json!({"code": again, "name": "Home again"}),
        )
        .await;
    assert_eq!(second["remote"]["name"], "Home again");
    assert_ne!(second["remote"]["device_id"], device_id);
    assert_clean(
        "second add",
        &second.to_string(),
        &again,
        Some(&credential_in(&pair.work)),
    );

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn a_bad_or_full_code_is_refused_without_being_repeated() {
    capture_logs();
    let mut pair = pair().await;

    // A file that cannot be read fails here, and does not burn the code.
    let unreadable = show_code(&mut pair.home_client).await;
    std::fs::write(remotes_file(&pair.work), "{ not json").unwrap();
    let unread = pair
        .work_client
        .call(
            "remotes.add_by_code",
            json!({"code": unreadable, "name": "Home"}),
        )
        .await
        .unwrap_err();
    assert_eq!(unread.code, ErrorCode::Internal);
    assert_clean("unreadable file", &unread.message, &unreadable, None);
    assert_clean("log after an unreadable file", &logs(), &unreadable, None);
    std::fs::remove_file(remotes_file(&pair.work)).unwrap();
    let saved = pair
        .work_client
        .ok(
            "remotes.add_by_code",
            json!({"code": unreadable, "name": "Home"}),
        )
        .await;
    assert_eq!(saved["remote"]["name"], "Home");
    let saved_id = saved["remote"]["id"].as_str().unwrap().to_owned();
    let _ = pair.work_client.event_named("remotes.changed").await;
    pair.work_client
        .ok("remotes.remove", json!({"remote_id": saved_id}))
        .await;
    let _ = pair.work_client.event_named("remotes.changed").await;

    // A field that is not the code, and is the wrong type, must not echo the code.
    let malformed = show_code(&mut pair.home_client).await;
    let malformed_error = pair
        .work_client
        .call(
            "remotes.add_by_code",
            json!({"code": malformed, "name": 123}),
        )
        .await
        .unwrap_err();
    assert_eq!(malformed_error.code, ErrorCode::Invalid);
    assert_clean("malformed name", &malformed_error.message, &malformed, None);
    assert_clean("log after a malformed name", &logs(), &malformed, None);

    let blank = show_code(&mut pair.home_client).await;
    let empty = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": blank, "name": "  "}))
        .await
        .unwrap_err();
    assert_eq!(empty.code, ErrorCode::Invalid);
    assert_eq!(empty.message, NAME_LIMIT);
    assert_clean("empty name", &empty.message, &blank, None);
    // The code was not burned by the rejected name.
    let added = pair
        .work_client
        .ok(
            "remotes.add_by_code",
            json!({"code": blank, "name": "Home"}),
        )
        .await;
    let remote_id = added["remote"]["id"].as_str().unwrap().to_owned();
    let _ = pair.work_client.event_named("remotes.changed").await;

    let long = "n".repeat(101);
    let too_long = pair
        .work_client
        .call(
            "remotes.rename",
            json!({"remote_id": remote_id, "name": long}),
        )
        .await
        .unwrap_err();
    assert_eq!(too_long.code, ErrorCode::Invalid);
    assert_eq!(too_long.message, NAME_LIMIT);
    let unchanged = pair.work_client.ok("remotes.list", json!({})).await;
    assert_eq!(unchanged["remotes"][0]["name"], "Home");
    let missing = pair
        .work_client
        .call(
            "remotes.rename",
            json!({"remote_id": "018f0b1c-2d3e-7f4a-8b5c-6d7e8f901234", "name": "Nope"}),
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    let missing_remove = pair
        .work_client
        .call(
            "remotes.remove",
            json!({"remote_id": "018f0b1c-2d3e-7f4a-8b5c-6d7e8f901234"}),
        )
        .await
        .unwrap_err();
    assert_eq!(missing_remove.code, ErrorCode::NotFound);
    assert_eq!(missing_remove.message, "That computer is not in this list.");

    let used = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": blank}))
        .await
        .unwrap_err();
    assert_eq!(used.code, ErrorCode::Conflict);
    assert_eq!(used.message, BAD_CODE);
    assert_clean("used code", &used.message, &blank, None);
    assert_clean("log after a used code", &logs(), &blank, None);

    let expired = show_code(&mut pair.home_client).await;
    pair.service.expire_pairing_code();
    let expired_error = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": expired}))
        .await
        .unwrap_err();
    assert_eq!(expired_error.code, ErrorCode::Conflict);
    assert_eq!(expired_error.message, BAD_CODE);
    assert_clean("expired code", &expired_error.message, &expired, None);

    let garbage = "not-a-real-code";
    let garbage_error = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": garbage}))
        .await
        .unwrap_err();
    assert_eq!(garbage_error.message, BAD_CODE);
    assert_clean("garbage code", &garbage_error.message, garbage, None);

    pair.service.set_max_paired_devices(1);
    let blocked = show_code(&mut pair.home_client).await;
    let full = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": blocked}))
        .await
        .unwrap_err();
    assert_eq!(full.code, ErrorCode::Conflict);
    assert_eq!(full.message, TOO_MANY);
    assert_clean("full computer", &full.message, &blocked, None);
    let ids_while_full = pair.service.device_ids();

    pair.service.set_max_paired_devices(8);
    // The same code still works far enough to be recognized as this computer, which is already
    // remembered. A burned code would be reported as not valid instead.
    let duplicate = pair
        .work_client
        .call("remotes.add_by_code", json!({"code": blocked}))
        .await
        .unwrap_err();
    assert_eq!(duplicate.code, ErrorCode::Conflict);
    assert_eq!(duplicate.message, ALREADY);
    assert_clean("duplicate", &duplicate.message, &blocked, None);
    assert_eq!(pair.service.device_ids(), ids_while_full);
    let still = pair.work_client.ok("remotes.list", json!({})).await;
    assert_eq!(still["remotes"].as_array().unwrap().len(), 1);

    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn login_with_a_remote_id_checks_the_token_and_stays_logged_out() {
    let pair = pair().await;
    let mut socket = pair.work.connect().await;
    let unknown = "018f0b1c-2d3e-7f4a-8b5c-6d7e8f901234";
    let bad = socket
        .call(
            "auth.login",
            json!({"token": "not-a-token", "remote_id": unknown}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::Unauthenticated);
    let token = pair.work.pair("Laptop").await;
    let early = socket
        .call("auth.login", json!({"token": token, "remote_id": unknown}))
        .await
        .unwrap_err();
    assert_eq!(early.code, ErrorCode::Invalid);
    assert!(
        early.message.contains("not available yet"),
        "{}",
        early.message
    );
    assert_eq!(
        socket.fails("companies.list", json!({})).await,
        "unauthenticated"
    );
    socket.ok("auth.login", json!({"token": token})).await;
    socket.ok("companies.list", json!({})).await;
    pair.home.stop().await;
    pair.work.stop().await;
}

#[tokio::test]
async fn a_remote_session_cannot_manage_remembered_computers() {
    capture_logs();
    let mut pair = pair().await;
    let mut remote = Remote::open(&pair.service).await;
    // The phone has to be on Work. A session on Home would never hear Work's `remotes.changed`.
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let devices = pair.work_client.ok("devices.list", json!({})).await;
        if devices["devices"].to_string().contains("Phone") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the phone never reached Work"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    for method in [
        "remotes.list",
        "remotes.add_by_code",
        "remotes.rename",
        "remotes.remove",
    ] {
        let error = remote.call(method, json!({})).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict, "{method}");
        assert_eq!(error.message, ON_THE_COMPUTER, "{method}");
    }
    no_remotes_event(&remote.take_events());

    let code = show_code(&mut pair.home_client).await;
    pair.work_client
        .ok("remotes.add_by_code", json!({"code": code, "name": "Home"}))
        .await;
    let event = pair.work_client.event_named("remotes.changed").await;
    assert_eq!(event["event"], "remotes.changed");
    let seen = remote.collect(Duration::from_millis(400)).await;
    no_remotes_event(&seen);
    remote.ok("companies.list", json!({})).await;

    pair.home.stop().await;
    pair.work.stop().await;
}
