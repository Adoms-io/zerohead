//! zerohead Connect on the server, against the link crate's stand-in service: a registered
//! device's session through the relay is served like `/ws`, every refusal comes before a request
//! is read, the `/ws` limits hold, the owner can cut a device or the whole link off from the
//! computer, and nothing here touches the agents.

mod common;
#[path = "../../connectors/tests/standin/mod.rs"]
mod standin;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{PATIENCE, TestServer, fake_agent};
use serde_json::{Value, json};
use zerohead_core::RpcError;
use zerohead_link::testing::{FakeChannel, FakeDevice, FakeService};
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_server::{PushMessage, PushTransport};

const LAST: u8 = 0x00;
const MORE: u8 = 0x01;
const MAX_PIECE: usize = 1_048_551;

/// Links a computer at the stand-in, the way `zerohead connect` does, and returns what it stores.
async fn link_at(service: &FakeService) -> StoredLink {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "test computer", &keys)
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

fn home(server: &TestServer) -> std::path::PathBuf {
    server.dir.path().join("data")
}

/// Waits until `check` holds, or fails with `what`.
async fn until(what: &str, mut check: impl FnMut() -> bool) {
    tokio::time::timeout(PATIENCE, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// The relay state a signed-in `/ws` client sees.
async fn relay_state(client: &mut common::Client) -> String {
    client.ok("connect.status", json!({})).await["status"]["relay"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn until_relay(client: &mut common::Client, wanted: &str) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let now = relay_state(client).await;
        if now == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the relay stayed {now}, not {wanted}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A linked server: the stand-in, the server, a `/ws` client, and the relay online.
async fn linked_server() -> (FakeService, TestServer, common::Client) {
    linked_server_with(|_| {}).await
}

async fn linked_server_with(
    configure: impl FnOnce(&mut zerohead_server::Config),
) -> (FakeService, TestServer, common::Client) {
    let service = FakeService::start().await;
    let stored = link_at(&service).await;
    let server = TestServer::start_with(|config| {
        connect_link::save(&config.home, &stored).unwrap();
        configure(config);
    })
    .await;
    let mut client = server.client().await;
    until_relay(&mut client, "online").await;
    (service, server, client)
}

/// A device's side of the protocol through the relay: JSON in the channel's pieces.
struct Remote {
    channel: FakeChannel,
    next_id: u64,
    events: VecDeque<Value>,
    /// Envelopes of a batch not handed out yet.
    batched: VecDeque<Value>,
    /// Joined messages received (one per envelope or batch).
    frames: usize,
}

impl Remote {
    fn new(channel: FakeChannel) -> Self {
        Self {
            channel,
            next_id: 0,
            events: VecDeque::new(),
            batched: VecDeque::new(),
            frames: 0,
        }
    }

    fn send_text(&mut self, text: &str) {
        let mut message = vec![LAST];
        message.extend_from_slice(text.as_bytes());
        self.channel.send(&message);
    }

    /// The next whole protocol message, or how the channel ended.
    /// The next envelope, whether it came alone or in a batch.
    async fn frame(&mut self) -> Result<Value, (u16, String)> {
        if let Some(next) = self.batched.pop_front() {
            return Ok(next);
        }
        let mut joined = Vec::new();
        loop {
            let piece = self.channel.recv(PATIENCE).await?;
            assert!(!piece.is_empty(), "an empty channel message");
            joined.extend_from_slice(&piece[1..]);
            match piece[0] {
                LAST => {
                    let mut envelopes: VecDeque<Value> = zerohead_link::testing::envelopes(&joined)
                        .expect("an envelope or a batch")
                        .into();
                    self.frames += 1;
                    let first = envelopes.pop_front().expect("a batch is not empty");
                    self.batched.extend(envelopes);
                    return Ok(first);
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
            let frame = self.frame().await.expect("the channel closed");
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

    async fn event_named(&mut self, name: &str) -> Value {
        loop {
            let frame = match self.events.pop_front() {
                Some(frame) => frame,
                None => self.frame().await.expect("the channel closed"),
            };
            if frame["event"] == name {
                return frame;
            }
        }
    }

    async fn closed(&mut self) -> Option<u16> {
        self.channel.closed(PATIENCE).await
    }

    /// The close code and reason, as the hosted app reads them.
    async fn closed_with(&mut self) -> Option<(u16, String)> {
        self.channel.closed_with(PATIENCE).await
    }
}

async fn open_remote(service: &FakeService, device: &FakeDevice) -> Remote {
    let mut remote = Remote::new(service.connect(device));
    // The computer sends nothing until asked; the first answer proves the session is up.
    remote.ok("companies.list", json!({})).await;
    remote
}

#[tokio::test]
async fn a_registered_device_calls_methods_and_receives_events_through_the_relay() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("Alice's phone");
    let mut remote = open_remote(&service, &phone).await;

    // The verified session is the sign-in: no token, and logging in again is refused.
    let again = remote.call("auth.login", json!({"token": "x"})).await;
    assert_eq!(again.unwrap_err().message, "already logged in");

    let company = remote.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    assert_eq!(
        remote.event_named("company.created").await["data"]["company"]["id"],
        company["id"]
    );
    remote
        .ok("events.subscribe", json!({"company_id": company["id"]}))
        .await;
    client
        .ok(
            "agents.create",
            json!({"company_id": company["id"], "name": "Ada", "title": "Engineer",
                   "adapter": "claude_code", "adapter_config": fake_agent("text_only")}),
        )
        .await;
    let created = remote.event_named("agent.created").await;
    assert_eq!(created["company_id"], company["id"]);

    // It is in the device list, marked as a Connect device, with its registered name.
    let mut named = false;
    for _ in 0..100 {
        let devices = client.ok("devices.list", json!({})).await["devices"].clone();
        let entry = devices
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["connect_device_id"] == phone.id.as_str())
            .cloned()
            .expect("the Connect device is listed");
        assert!(entry["last_seen_at"].as_i64().is_some());
        if entry["name"] == "Alice's phone" {
            named = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(named, "the device got its registered name");
    let status = client.ok("connect.status", json!({})).await["status"].clone();
    assert_eq!(status["linked"], true);
    assert_eq!(status["account"]["email"], service.email());
    let device = &status["devices"][0];
    assert_eq!(device["connect_device_id"], phone.id.as_str());
    assert_eq!(device["sessions"], 1);
    assert_eq!(device["refused"], false);

    // A paired browser sees the device's session close as a status event.
    remote.channel.close();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let event = client.event_named("connect.changed").await;
        assert!(event.get("company_id").is_none());
        if event["data"]["status"]["devices"][0]["sessions"] == 0 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
    }
    server.stop().await;
}

#[tokio::test]
async fn the_same_request_gets_the_same_answer_on_ws_and_through_the_relay() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    client.ok("companies.create", json!({"name": "Acme"})).await;
    remote.event_named("company.created").await;

    for request in [
        r#"{"id":"same","method":"companies.list"}"#,
        r#"{"id":"same","method":"companies.get","params":{"company_id":"nope"}}"#,
        r#"{"id":"same","method":"no.such.method"}"#,
        r#"{"id":"same","method":"companies.create","params":{"name":"  "}}"#,
        r#"{"id":"same","method":"#,
        r#"{"id":"same","method":"usage.windows"}"#,
    ] {
        client.send_text(request).await;
        let mut by_ws = client.frame().await.unwrap();
        while by_ws.get("event").is_some() {
            by_ws = client.frame().await.unwrap();
        }
        remote.send_text(request);
        let mut by_relay = remote.frame().await.unwrap();
        while by_relay.get("event").is_some() {
            by_relay = remote.frame().await.unwrap();
        }
        assert_eq!(by_ws, by_relay, "{request}");
    }
    server.stop().await;
}

#[tokio::test]
async fn every_refusal_comes_before_a_request_is_read() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let other = service.add_device("other");
    // Pin the phone's key with one good session.
    let first = open_remote(&service, &phone).await;
    first.channel.close();

    let computer_id = service.computer_id().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let claims = |device: &FakeDevice, change: &dyn Fn(&mut Value)| {
        let mut claims = json!({
            "iss": service.url.as_str().trim_end_matches('/'),
            "aud": computer_id,
            "sub": service.user_id(),
            "device_id": device.id,
            "device_pub_hash": device.key.public_key_hash(),
            "scope": "computer:connect",
            "jti": format!("jti-{}", rand_suffix()),
            "iat": now,
            "exp": now + 60,
        });
        change(&mut claims);
        service.sign_pass(claims)
    };
    let used = service.access_pass(&phone);
    {
        let mut ok = Remote::new(service.connect_with_pass(&phone, &used));
        ok.ok("companies.list", json!({})).await;
        ok.channel.close();
    }
    // One character in the middle of the signature changed.
    let valid = service.access_pass(&phone);
    let at = valid.rfind('.').unwrap() + 20;
    let mut forged = valid.clone().into_bytes();
    forged[at] = if forged[at] == b'A' { b'B' } else { b'A' };
    let forged = String::from_utf8(forged).unwrap();

    // (what, socket opened for, key the handshake is made with, pass, expected close)
    let cases: Vec<(&str, &FakeDevice, &FakeDevice, String, u16)> = vec![
        (
            "a pass for another computer",
            &phone,
            &phone,
            claims(&phone, &|c| c["aud"] = json!("another-computer")),
            4401,
        ),
        (
            "a pass from another issuer",
            &phone,
            &phone,
            claims(&phone, &|c| c["iss"] = json!("https://evil.example")),
            4401,
        ),
        (
            "a pass of another account",
            &phone,
            &phone,
            claims(&phone, &|c| c["sub"] = json!("someone-else")),
            4401,
        ),
        (
            "a pass for another device than the relay names",
            &phone,
            &phone,
            claims(&other, &|_| {}),
            4401,
        ),
        (
            "another device's key with this device's pass",
            &phone,
            &other,
            claims(&phone, &|_| {}),
            4401,
        ),
        (
            "an expired pass",
            &phone,
            &phone,
            claims(&phone, &|c| {
                c["iat"] = json!(now - 120);
                c["exp"] = json!(now - 60);
            }),
            4401,
        ),
        (
            "a pass with the wrong scope",
            &phone,
            &phone,
            claims(&phone, &|c| c["scope"] = json!("computer:link")),
            4401,
        ),
        (
            "a pass that was used already",
            &phone,
            &phone,
            used.clone(),
            4401,
        ),
        ("a forged signature", &phone, &phone, forged, 4401),
        (
            "not a pass at all",
            &phone,
            &phone,
            "opaque-session-token".to_owned(),
            4401,
        ),
        // The pinned key of the phone is not the other device's: a pass the service issued for
        // the phone's ID with another key is refused by the pin (PROTOCOL.md §7.3 step 4).
        (
            "a key that differs from the pinned one",
            &phone,
            &other,
            claims(&phone, &|c| {
                c["device_pub_hash"] = json!(other.key.public_key_hash())
            }),
            4401,
        ),
    ];
    for (what, opened_for, key_of, pass, code) in cases {
        let mut channel = service.open_socket(&opened_for.id);
        let plaintext = json!({"access_pass": pass}).to_string();
        let (mut crypto, frame) = key_of.key.handshake(
            &service.computer_public_key(),
            &computer_id,
            plaintext.as_bytes(),
        );
        channel.send_raw(frame);
        // A request right behind the handshake, which must never be read.
        let request = json!({"id": "1", "method": "companies.create", "params": {"name": what}});
        let mut message = vec![LAST];
        message.extend_from_slice(request.to_string().as_bytes());
        channel.send_raw(crypto.seal(&message));
        // A pass, a key or a handshake the computer will not take: `unauthorized`, never
        // `device_refused`, so the app tries again with a fresh pass.
        assert_eq!(
            channel.closed_with(PATIENCE).await,
            Some((code, "unauthorized".to_owned())),
            "{what}"
        );
    }
    // A handshake that does not decrypt.
    let mut garbage = service.open_socket(&phone.id);
    garbage.send_raw(vec![1; 200]);
    assert_eq!(garbage.closed(PATIENCE).await, Some(4400));

    let companies = client.ok("companies.list", json!({})).await["companies"].clone();
    assert_eq!(companies, json!([]), "no refused request was served");
    let status = client.ok("connect.status", json!({})).await["status"].clone();
    let names: Vec<&str> = status["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["connect_device_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![phone.id.as_str()],
        "only the accepted device is known"
    );
    server.stop().await;
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos() as u64;
    NEXT.fetch_add(1, Ordering::Relaxed) * 1_000_000_007 + nanos
}

#[tokio::test]
async fn the_ws_limits_hold_through_the_relay() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");

    // A large answer crosses in pieces, and a request of up to 2 MiB in pieces is read.
    let mut remote = open_remote(&service, &phone).await;
    let long_name = "n".repeat(1_500_000);
    let mut pieces = Vec::new();
    let request = json!({"id": "big", "method": "companies.create", "params": {"name": long_name}})
        .to_string();
    for chunk in request.as_bytes().chunks(MAX_PIECE) {
        pieces.push(chunk.to_vec());
    }
    let count = pieces.len();
    for (index, chunk) in pieces.into_iter().enumerate() {
        let mut message = vec![if index + 1 == count { LAST } else { MORE }];
        message.extend_from_slice(&chunk);
        remote.channel.send(&message);
    }
    let answer = loop {
        let frame = remote.frame().await.unwrap();
        if frame.get("event").is_none() {
            break frame;
        }
    };
    assert_eq!(answer["ok"], true);
    assert_eq!(
        answer["result"]["company"]["name"].as_str().unwrap().len(),
        1_500_000
    );

    // Oversized: more than 2 MiB joined closes the session with 1009, as /ws refuses it.
    let filler = vec![b'x'; MAX_PIECE];
    for _ in 0..3 {
        let mut message = vec![MORE];
        message.extend_from_slice(&filler);
        remote.channel.send(&message);
    }
    assert_eq!(remote.closed().await, Some(1009));

    // An unknown piece flag closes with 1003.
    let mut odd = open_remote(&service, &phone).await;
    odd.channel.send(&[0x07, b'{']);
    assert_eq!(odd.closed().await, Some(1003));

    // A flood: more frames than the computer holds for a session closes it with 4009, and
    // nothing else is disturbed.
    let mut flood = open_remote(&service, &phone).await;
    let request = json!({"id": "f", "method": "companies.list"}).to_string();
    let mut message = vec![LAST];
    message.extend_from_slice(request.as_bytes());
    for _ in 0..400 {
        flood.channel.send(&message);
    }
    let mut closed = None;
    while closed.is_none() {
        match flood.channel.recv(PATIENCE).await {
            Ok(_) => {}
            Err((code, _)) => closed = Some(code),
        }
    }
    assert_eq!(closed, Some(4009));
    client.ok("companies.list", json!({})).await;
    let mut after = open_remote(&service, &phone).await;
    after.ok("companies.list", json!({})).await;
    server.stop().await;
}

#[tokio::test]
async fn a_session_that_falls_behind_the_events_is_closed() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    // Far more events than the server buffers per connection (1024), published at once without
    // a pause, leave the session behind. A `/ws` client falls behind the same way.
    let company: zerohead_core::Company = serde_json::from_value(company).unwrap();
    for n in 0..3_000 {
        let mut renamed = company.clone();
        renamed.name = format!("Acme {n}");
        server.server.engine().publish(
            &company.id,
            zerohead_core::Event::CompanyUpdated { company: renamed },
        );
    }
    let mut code = None;
    while code.is_none() {
        match remote.channel.recv(Duration::from_secs(30)).await {
            Ok(_) => {}
            Err((closed, reason)) => {
                assert_eq!(reason, "events_lagged", "closed with {closed}");
                code = Some(closed);
            }
        }
    }
    assert_eq!(code, Some(1000), "the session that fell behind was closed");
    // The `/ws` client that did not read was closed too.
    while client.frame().await.is_some() {}
    // The server is fine, and the device can come back.
    let mut fresh = server.client().await;
    fresh.ok("companies.list", json!({})).await;
    open_remote(&service, &phone).await;
    server.stop().await;
}

#[tokio::test]
async fn a_device_refused_locally_is_closed_at_once_and_cannot_come_back() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let listed = client.ok("devices.list", json!({})).await["devices"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 2);

    let started = std::time::Instant::now();
    let status = client
        .ok("connect.refuse", json!({"connect_device_id": phone.id}))
        .await["status"]
        .clone();
    // An open session ended because the device was refused says so.
    assert_eq!(
        remote.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(status["devices"][0]["refused"], true);
    assert_eq!(status["devices"][0]["device_id"], Value::Null);
    let listed = client.ok("devices.list", json!({})).await["devices"].clone();
    assert_eq!(
        listed.as_array().unwrap().len(),
        1,
        "it left the device list"
    );

    // Turned away as its socket opens, before any handshake, whatever the service says.
    let mut again = Remote::new(service.connect(&phone));
    assert_eq!(
        again.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );

    client
        .ok("connect.allow", json!({"connect_device_id": phone.id}))
        .await;
    let mut back = open_remote(&service, &phone).await;
    back.ok("companies.list", json!({})).await;

    // Refused from the CLI, which writes only the database: closed within a second.
    server
        .server
        .store()
        .refuse_connect_device(&phone.id)
        .unwrap();
    let started = std::time::Instant::now();
    assert_eq!(
        back.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    let mut refused = Remote::new(service.connect(&phone));
    assert_eq!(
        refused.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    client
        .ok("connect.allow", json!({"connect_device_id": phone.id}))
        .await;

    // Revoking a Connect device in the device list refuses it too.
    let mut fresh = open_remote(&service, &phone).await;
    let entry = client.ok("devices.list", json!({})).await["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["connect_device_id"] == phone.id.as_str())
        .cloned()
        .unwrap();
    client
        .ok("devices.revoke", json!({"device_id": entry["id"]}))
        .await;
    assert_eq!(
        fresh.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    let mut after = Remote::new(service.connect(&phone));
    assert_eq!(
        after.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );

    assert_eq!(
        client
            .fails("connect.allow", json!({"connect_device_id": "never-seen"}))
            .await,
        "not_found"
    );
    server.stop().await;
}

#[tokio::test]
async fn unlinking_drops_the_relay_and_every_session_even_with_the_service_down() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;

    // The service is unreachable, then the owner unlinks on the computer (what
    // `zerohead disconnect` does locally: it deletes the link file and nothing else).
    service.set_down(true);
    assert!(remote.closed().await.is_some());
    connect_link::remove(&home(&server)).unwrap();
    until_relay(&mut client, "not_linked").await;
    let connects = service.relay_connects();
    let requests = service.requests();
    service.set_down(false);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(service.relay_connects(), connects, "no reconnection");
    assert_eq!(service.requests(), requests, "no request of any kind");
    let status = client.ok("connect.status", json!({})).await["status"].clone();
    assert_eq!(status["linked"], false);
    let listed = client.ok("devices.list", json!({})).await["devices"].clone();
    assert_eq!(
        listed.as_array().unwrap().len(),
        1,
        "the server removed the Connect device from the list itself"
    );
    server.stop().await;
}

#[tokio::test]
async fn unlinking_with_the_service_up_closes_open_sessions_within_a_second() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let started = std::time::Instant::now();
    connect_link::remove(&home(&server)).unwrap();
    assert!(remote.closed().await.is_some());
    assert!(started.elapsed() < Duration::from_secs(3));
    until_relay(&mut client, "not_linked").await;
    assert!(!service.computer_online());
    server.stop().await;
}

/// Counts connections to a port that is not a service, for the never-linked server.
async fn counting_listener() -> (std::net::SocketAddr, Arc<Mutex<usize>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let count = Arc::new(Mutex::new(0));
    let counted = count.clone();
    tokio::spawn(async move {
        while let Ok((_socket, _)) = listener.accept().await {
            *counted.lock().unwrap() += 1;
        }
    });
    (address, count)
}

#[tokio::test]
async fn a_server_that_was_never_linked_makes_no_outbound_connection() {
    // That a never-linked server contacts no service holds by construction: the only place the
    // server builds a `ConnectConfig` or starts a `Link` is `connect::start`, fed by the link
    // file, and there is no default address. Counting connections to a service it was never
    // told about would prove nothing, so this checks what can fail: it does not read the
    // refusals while unlinked, and an unusable link file connects nowhere.
    let (address, connections) = counting_listener().await;
    let server = TestServer::start().await;
    let mut client = server.client().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let status = client.ok("connect.status", json!({})).await["status"].clone();
    assert_eq!(status["relay"], "not_linked");
    assert_eq!(status["linked"], false);
    assert_eq!(
        server.server.connect_refusal_reads(),
        0,
        "an unlinked install does not query the refusals"
    );
    // An unusable link file is reported and connects nowhere either.
    let link_file = connect_link::path(&home(&server));
    std::fs::write(
        &link_file,
        format!("{{\"service_url\":\"http://{address}\"}}"),
    )
    .unwrap();
    until_relay(&mut client, "failed").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*connections.lock().unwrap(), 0);
    // The server keeps working locally.
    client.ok("companies.create", json!({"name": "Acme"})).await;
    server.stop().await;
}

#[tokio::test]
async fn a_relay_that_goes_away_and_comes_back_is_reconnected() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    // The service goes away: every request fails and the relay drops the computer. (It stays
    // on its port: closing a listener and binding the same port again is not reliable on every
    // system.)
    service.set_down(true);
    assert!(remote.closed().await.is_some());
    until_relay(&mut client, "offline").await;
    let status = client.ok("connect.status", json!({})).await["status"].clone();
    assert!(status["retry_at"].as_i64().is_some());
    assert!(status["detail"].as_str().is_some());
    client.ok("companies.list", json!({})).await;

    service.set_down(false);
    until_relay(&mut client, "online").await;
    let mut back = open_remote(&service, &phone).await;
    back.ok("companies.list", json!({})).await;
    server.stop().await;
}

#[tokio::test]
async fn a_replaced_link_stops_and_does_not_reconnect() {
    let (service, server, mut client) = linked_server().await;
    let connects = service.relay_connects();
    service.replace();
    until_relay(&mut client, "replaced").await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(service.relay_connects(), connects);
    assert_eq!(relay_state(&mut client).await, "replaced");
    server.stop().await;
}

#[tokio::test]
async fn the_service_unlinking_the_computer_stops_the_link_for_good() {
    let (service, server, mut client) = linked_server().await;
    service.unlink();
    until_relay(&mut client, "unlinked").await;
    let requests = service.requests();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(service.requests(), requests);
    server.stop().await;
}

#[derive(Default)]
struct Recorder(Mutex<Vec<PushMessage>>);

impl PushTransport for Recorder {
    fn send(&self, message: &PushMessage) -> Result<u16, String> {
        self.0.lock().unwrap().push(message.clone());
        Ok(201)
    }
}

#[tokio::test]
async fn a_connect_device_gets_its_notifications_through_the_service_encrypted() {
    let direct = Arc::new(Recorder::default());
    let transport = direct.clone();
    let (service, server, _client) =
        linked_server_with(move |config| config.push = Some(transport)).await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;

    // Any P-256 public key will do as the browser's subscription key.
    let p256dh = zerohead_link::testing::TestDevice::new().public_key();
    let b64 = |bytes: &[u8]| {
        use ct_codecs::{Base64UrlSafeNoPadding, Encoder};
        Base64UrlSafeNoPadding::encode_to_string(bytes).unwrap()
    };
    let subscription = json!({"subscription": {
        // A public https address, which the direct sender would accept: a send there would be
        // caught (the sender is a fake; nothing is contacted).
        "endpoint": "https://push.example.test/push/phone",
        "keys": {"p256dh": b64(&p256dh), "auth": b64(&[3u8; 16])},
    }});
    remote.ok("push.subscribe", subscription).await;
    let bad = remote
        .call(
            "push.subscribe",
            json!({"subscription": {"endpoint": "http://127.0.0.1:9/x",
                   "keys": {"p256dh": "AAAA", "auth": b64(&[3u8; 16])}}}),
        )
        .await;
    assert_eq!(bad.unwrap_err().code, zerohead_core::ErrorCode::Invalid);

    remote.ok("push.test", json!({})).await;
    until("a push through the service", || {
        !service.pushes().is_empty()
    })
    .await;
    let pushes = service.pushes();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].device_id, phone.id);
    let ciphertext = &pushes[0].ciphertext;
    assert!(ciphertext.len() > 40);
    assert!(
        !String::from_utf8_lossy(ciphertext).contains("Push is working"),
        "the service sees only ciphertext"
    );
    assert!(
        direct.0.lock().unwrap().is_empty(),
        "nothing went to a push service directly"
    );
    server.stop().await;
}

#[tokio::test]
async fn losing_and_regaining_the_relay_does_not_start_stop_or_repeat_a_run() {
    let (service, server, mut client) = linked_server().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap().to_owned();
    let agent = client
        .ok(
            "agents.create",
            json!({"company_id": company_id, "name": "Ada", "title": "Engineer",
                   "adapter": "claude_code", "adapter_config": fake_agent("hang")}),
        )
        .await["agent"]
        .clone();
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Keep going", "assignee_agent_id": agent["id"]}),
        )
        .await;
    let runs = |value: &Value| value["runs"].as_array().unwrap().clone();
    let mut listed = Vec::new();
    for _ in 0..400 {
        listed = runs(
            &client
                .ok("runs.list", json!({"company_id": company_id}))
                .await,
        );
        if listed.first().is_some_and(|run| run["status"] == "running") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(listed.len(), 1, "one run started");
    assert_eq!(listed[0]["status"], "running");

    let phone = service.add_device("phone");
    let _remote = open_remote(&service, &phone).await;
    for _ in 0..2 {
        service.set_down(true);
        until_relay(&mut client, "offline").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        service.set_down(false);
        until_relay(&mut client, "online").await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = runs(
        &client
            .ok("runs.list", json!({"company_id": company_id}))
            .await,
    );
    assert_eq!(after.len(), 1, "no run was started or repeated");
    assert_eq!(after[0]["id"], listed[0]["id"]);
    assert_eq!(after[0]["status"], "running", "the run was not stopped");
    server.stop().await;
    drop(service);
}

/// The link's outbound window and data limit (`OUTBOUND_WINDOW` and `OUTBOUND_LIMIT` in
/// `crates/link/src/relay.rs`, not public).
const OUTBOUND_WINDOW: Duration = Duration::from_secs(16);
const OUTBOUND_LIMIT: usize = 500;
/// What the cut-off and its checks may take on a slow machine, on top of the test's own bound.
const CUTOFF_SLACK: Duration = Duration::from_secs(2);
const SPEND_ATTEMPTS: usize = 3;

/// Spends the link's outbound budget while `remote` is watching, so that `remote`'s later events
/// are held back, and returns when the cut-off the caller makes next can be judged fairly.
///
/// A held-back event goes out, legitimately, as soon as the oldest frame of the window is 16
/// seconds old. A test that cuts `remote` off must therefore finish the cut-off, and the `bound`
/// in which it expects the close, well before that. When the spend ends too late for that (a slow
/// machine: the age of the oldest frame is read from what the stand-in service received), the
/// window is let empty and the budget is spent again, up to [`SPEND_ATTEMPTS`] times, then the
/// test fails saying so. The caller's assertion stays exactly as strict.
async fn spend_the_budget(
    service: &FakeService,
    server: &TestServer,
    client: &mut common::Client,
    remote: &mut Remote,
    bound: Duration,
) {
    let company: zerohead_core::Company = serde_json::from_value(
        client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone(),
    )
    .unwrap();
    let room = OUTBOUND_WINDOW.saturating_sub(bound + CUTOFF_SLACK);
    let mut tried = Vec::new();
    for _ in 0..SPEND_ATTEMPTS {
        spend_once(service, server, remote, &company).await;
        let (in_window, oldest) = service.computer_frames_within(OUTBOUND_WINDOW);
        let oldest = oldest.unwrap_or_default();
        if in_window >= OUTBOUND_LIMIT - 10 && oldest < room {
            return;
        }
        tried.push(format!(
            "{in_window} frames in the window, the oldest {oldest:?} old"
        ));
        eprintln!(
            "the budget was spent too slowly ({}); trying again",
            tried.last().unwrap()
        );
        // Every frame written so far, and the held-back events that go out as the window
        // empties (the last of them at most one window after the last frame), must be gone.
        tokio::time::sleep(OUTBOUND_WINDOW * 2 + Duration::from_secs(1)).await;
        while remote
            .channel
            .recv(Duration::from_millis(400))
            .await
            .is_ok()
        {}
    }
    panic!(
        "the machine is too slow for this test: the outbound budget was not spent within {room:?} \
         in {SPEND_ATTEMPTS} attempts ({tried:?})"
    );
}

/// One go at spending the budget: a steady stream of events to `remote` and to eight sessions of
/// another device. One session sends at most 20 frames a second (its writer gathers for 50 ms), so
/// it takes several to spend the shared 500. Stops once the window holds about 500 frames and
/// `remote` has events waiting that are not sent, and nothing more reaches `remote`.
async fn spend_once(
    service: &FakeService,
    server: &TestServer,
    remote: &mut Remote,
    company: &zerohead_core::Company,
) {
    let filler = service.add_device("filler");
    let mut fillers = Vec::new();
    for _ in 0..8 {
        fillers.push(open_remote(service, &filler).await);
    }
    let mut spent_at = None;
    for n in 0..2_000 {
        let mut renamed = company.clone();
        renamed.name = format!("Acme {n}");
        server.server.engine().publish(
            &company.id,
            zerohead_core::Event::CompanyUpdated { company: renamed },
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
        if spent_at.is_none()
            && service.computer_frames_within(OUTBOUND_WINDOW).0 >= OUTBOUND_LIMIT - 10
        {
            spent_at = Some(n);
        }
        // A little more after that, so `remote` has events waiting that are not sent.
        if spent_at.is_some_and(|at| n >= at + 40) {
            break;
        }
    }
    // What the computer could still send in this window is gone; the rest is held.
    while remote
        .channel
        .recv(Duration::from_millis(400))
        .await
        .is_ok()
    {}
    // The fillers have done their part; their places are given back.
    for filler in fillers {
        filler.channel.close();
    }
}

/// After `act`, the device's very next event is its session closing with `code`, within
/// `bound`: nothing queued for it was sent after the cut-off.
async fn closes_at_once(
    remote: &mut Remote,
    code: u16,
    bound: Duration,
    started: std::time::Instant,
) {
    closes_at_once_with(remote, code, None, bound, started).await;
}

async fn closes_at_once_with(
    remote: &mut Remote,
    code: u16,
    reason: Option<&str>,
    bound: Duration,
    started: std::time::Instant,
) {
    match remote.channel.recv(bound).await {
        Err((closed, said)) if closed == code => {
            if let Some(reason) = reason {
                assert_eq!(said, reason);
            }
        }
        Ok(_) => panic!("a data frame reached the device after it was cut off"),
        Err(other) => panic!("expected close {code}, got {other:?}"),
    }
    assert!(
        started.elapsed() < bound,
        "closed after {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_refusal_closes_the_session_at_once_even_when_the_outbound_budget_is_spent() {
    let bound = Duration::from_millis(900);
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    spend_the_budget(&service, &server, &mut client, &mut remote, bound).await;
    let started = std::time::Instant::now();
    client
        .ok("connect.refuse", json!({"connect_device_id": phone.id}))
        .await;
    closes_at_once_with(&mut remote, 4401, Some("device_refused"), bound, started).await;
    server.stop().await;
}

#[tokio::test]
async fn revoking_a_connect_device_closes_it_at_once_under_load() {
    let bound = Duration::from_millis(900);
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let entry = client.ok("devices.list", json!({})).await["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["connect_device_id"] == phone.id.as_str())
        .cloned()
        .unwrap();
    spend_the_budget(&service, &server, &mut client, &mut remote, bound).await;
    let started = std::time::Instant::now();
    client
        .ok("devices.revoke", json!({"device_id": entry["id"]}))
        .await;
    closes_at_once_with(&mut remote, 4401, Some("device_refused"), bound, started).await;
    server.stop().await;
}

#[tokio::test]
async fn a_cli_refusal_or_unlinking_closes_the_session_at_once_once_the_server_sees_it() {
    // The server reads the database and the link file every 500 ms; after that the close is
    // as immediate as from the API.
    let bound = Duration::from_millis(1_500);
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    spend_the_budget(&service, &server, &mut client, &mut remote, bound).await;
    let started = std::time::Instant::now();
    server
        .server
        .store()
        .refuse_connect_device(&phone.id)
        .unwrap();
    closes_at_once_with(&mut remote, 4401, Some("device_refused"), bound, started).await;

    client
        .ok("connect.allow", json!({"connect_device_id": phone.id}))
        .await;
    let mut again = open_remote(&service, &phone).await;
    // Let the link's 16-second window pass so this spends a fresh budget.
    tokio::time::sleep(OUTBOUND_WINDOW).await;
    spend_the_budget(&service, &server, &mut client, &mut again, bound).await;
    let started = std::time::Instant::now();
    connect_link::remove(&home(&server)).unwrap();
    closes_at_once(&mut again, 4002, bound, started).await;
    server.stop().await;
}

#[tokio::test]
async fn a_connect_device_notification_is_not_sent_when_the_device_list_cannot_be_read() {
    let direct = Arc::new(Recorder::default());
    let transport = direct.clone();
    let server = TestServer::start_with(move |config| config.push = Some(transport)).await;
    let store = server.server.store();
    let company = store.create_company("Acme").unwrap();
    let device = store
        .connect_session_opened("phone-1", "the-old-computer")
        .unwrap()
        .unwrap();
    let keys = zerohead_link::testing::TestDevice::new().public_key();
    let b64 = |bytes: &[u8]| {
        use ct_codecs::{Base64UrlSafeNoPadding, Encoder};
        Base64UrlSafeNoPadding::encode_to_string(bytes).unwrap()
    };
    store
        .upsert_push_subscription(
            &device.id,
            &zerohead_core::PushSubscription {
                // A public https address the direct sender would take, so a fallback to it
                // shows (the sender is a fake; nothing is contacted).
                endpoint: "https://push.example.test/push/phone".into(),
                keys: zerohead_core::PushSubscriptionKeys {
                    p256dh: b64(&keys),
                    auth: b64(&[3u8; 16]),
                },
            },
            None,
        )
        .unwrap();
    // Make the device list unreadable while the subscriptions still are.
    let database = rusqlite::Connection::open(home(&server).join("instance.sqlite")).unwrap();
    database
        .execute_batch("ALTER TABLE devices RENAME TO devices_gone;")
        .unwrap();
    server.server.engine().publish(
        &company.id,
        zerohead_core::Event::BudgetFaultRaised {
            fault: zerohead_core::SpendFault {
                raised_at: 1,
                run_id: None,
                detail: "test".into(),
            },
        },
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        direct.0.lock().unwrap().is_empty(),
        "a Connect device's subscription went to the direct sender"
    );
    database
        .execute_batch("ALTER TABLE devices_gone RENAME TO devices;")
        .unwrap();
    server.stop().await;
}

#[tokio::test]
async fn many_sessions_make_few_status_events_and_a_removed_device_gets_none() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let watcher = service.add_device("watcher");
    let mut watching = open_remote(&service, &watcher).await;
    // Let the first session's events go by.
    tokio::time::sleep(Duration::from_millis(600)).await;
    while !client.no_event_within(Duration::from_millis(100)).await {
        client.event().await;
    }

    for _ in 0..20 {
        let remote = open_remote(&service, &phone).await;
        remote.channel.close();
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let mut events = 0;
    while !client.no_event_within(Duration::from_millis(300)).await {
        let event = client.event().await;
        if event["event"] == "connect.changed" {
            events += 1;
        }
    }
    assert!(
        (1..10).contains(&events),
        "20 sessions opening and closing made {events} status events"
    );
    // The paired browser is still connected.
    client.ok("companies.list", json!({})).await;

    // The watcher's entry is deleted behind its back; the next status change must not reach it.
    let entry = client.ok("devices.list", json!({})).await["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["connect_device_id"] == watcher.id.as_str())
        .cloned()
        .unwrap();
    let id = zerohead_core::DeviceId::from(entry["id"].as_str().unwrap());
    // What the watcher was sent before this point does not count.
    while watching
        .channel
        .recv(Duration::from_millis(400))
        .await
        .is_ok()
    {}
    server.server.store().delete_device(&id).unwrap();
    let _trigger = open_remote(&service, &phone).await;
    loop {
        match watching.channel.recv(PATIENCE).await {
            Ok(piece) => {
                for frame in zerohead_link::testing::envelopes(&piece[1..]).unwrap() {
                    assert_ne!(
                        frame["event"], "connect.changed",
                        "a device whose entry is gone got the status"
                    );
                }
            }
            Err((code, reason)) => {
                // Its entry was deleted on this computer: refused, as far as it can tell.
                assert_eq!((code, reason.as_str()), (4401, "device_refused"));
                break;
            }
        }
    }
    server.stop().await;
}

#[tokio::test]
async fn the_server_keeps_device_entries_of_the_linked_computer_only() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut old = open_remote(&service, &phone).await;
    let connect_entries = |devices: &Value| {
        devices
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d.get("connect_device_id").is_some())
            .count()
    };
    assert_eq!(
        connect_entries(&client.ok("devices.list", json!({})).await["devices"]),
        1
    );

    // Relinked to another computer (what `zerohead connect --relink` writes): the old link's
    // entries go, and a session accepted under the new link keeps its entry.
    service.unlink();
    assert!(old.closed().await.is_some());
    let relinked = link_at(&service).await;
    connect_link::save(&home(&server), &relinked).unwrap();
    until_relay(&mut client, "online").await;
    let mut deadline = 0;
    while service.computer_id().as_deref() != Some(relinked.computer.computer_id.as_str())
        || !service.computer_online()
    {
        deadline += 1;
        assert!(deadline < 200);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        connect_entries(&client.ok("devices.list", json!({})).await["devices"]),
        0,
        "the previous computer's entries are gone"
    );
    let mut fresh = open_remote(&service, &phone).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    fresh.ok("companies.list", json!({})).await;
    assert_eq!(
        connect_entries(&client.ok("devices.list", json!({})).await["devices"]),
        1,
        "the entry made under the new link stays"
    );
    server.stop().await;
}

#[tokio::test]
async fn entries_left_by_an_unlinking_while_the_server_was_stopped_go_at_start() {
    let server = TestServer::start_with(|config| {
        // What a stopped install holds after `zerohead disconnect`: no link file, and a Connect
        // entry that belonged to the link.
        let store = zerohead_store::Store::open(&config.home).unwrap();
        store
            .connect_session_opened("phone-1", "the-old-computer")
            .unwrap()
            .unwrap();
        store
            .set_setting("connect_entries_for", "the-old-computer")
            .unwrap();
    })
    .await;
    let mut client = server.client().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let devices = client.ok("devices.list", json!({})).await["devices"].clone();
    assert!(
        devices
            .as_array()
            .unwrap()
            .iter()
            .all(|device| device.get("connect_device_id").is_none()),
        "{devices}"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_connection_that_falls_behind_the_status_events_stays_open() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    // Far more than the 64 a connection can hold, sent without a pause, so it falls behind.
    server.server.flood_connect_status_for_tests(200);
    client.ok("companies.list", json!({})).await;
    client.event_named("connect.changed").await;
    client.ok("companies.list", json!({})).await;
    server.stop().await;
}

#[tokio::test]
async fn a_connectors_method_gives_the_same_answer_through_the_relay_as_on_ws() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let outside = standin::Standin::start(standin::Era::Modern).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let connector = client
        .ok(
            "connectors.create",
            json!({"company_id": company["id"], "slug": "stand", "name": "Stand-in",
                   "url": outside.url, "auth": {"type": "none"}}),
        )
        .await["connector"]
        .clone();
    let by_id = json!({"company_id": company["id"], "connector_id": connector["id"]});
    for (method, params) in [
        ("connectors.presets", json!({})),
        ("connectors.list", json!({"company_id": company["id"]})),
        // The one method that runs on a task of its own and waits on the outside server.
        ("connectors.test", by_id.clone()),
        ("connectors.grants", json!({"company_id": company["id"]})),
    ] {
        let on_ws = client.ok(method, params.clone()).await;
        let by_relay = remote.ok(method, params).await;
        assert_eq!(on_ws, by_relay, "{method}");
    }
    let tested = remote.ok("connectors.test", by_id).await;
    assert_eq!(tested["ok"], true, "{tested}");
    // A relay session can change them too, like a paired browser.
    remote
        .ok(
            "connectors.update",
            json!({"company_id": company["id"], "connector_id": connector["id"], "enabled": false}),
        )
        .await;
    server.stop().await;
}

#[tokio::test]
async fn a_refusal_the_server_reads_before_the_link_does_still_says_device_refused() {
    // Refused in the database (as the CLI does) and connecting at once, before the server's
    // next look at the refusals: the link has not heard of it, so the server turns the session
    // away itself, with the same reason.
    let (service, server, _client) = linked_server().await;
    let phone = service.add_device("phone");
    open_remote(&service, &phone).await.channel.close();
    server
        .server
        .store()
        .refuse_connect_device(&phone.id)
        .unwrap();
    let mut refused = Remote::new(service.connect(&phone));
    assert_eq!(
        refused.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    server.stop().await;
}

// On several threads, as `zerohead serve` runs: on one, the engine can publish the whole burst
// before the session's loop gets a turn, which says nothing about the relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_session_watches_a_busy_run_to_the_end_in_batches() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    remote
        .ok("events.subscribe", json!({"company_id": company["id"]}))
        .await;
    let mut agent = fake_agent("busy_log");
    agent["env"]["ZEROHEAD_FAKE_LINES"] = json!("2500");
    let ada = client
        .ok(
            "agents.create",
            json!({"company_id": company["id"], "name": "Ada", "title": "Engineer",
                   "adapter": "claude_code", "adapter_config": agent}),
        )
        .await["agent"]
        .clone();
    let frames_before = remote.frames;
    let computer_frames_before = service.computer_frame_count();
    let started = std::time::Instant::now();
    client
        .ok(
            "agents.run_now",
            json!({"company_id": company["id"], "agent_id": ada["id"]}),
        )
        .await;
    // Every line of the run's log, once and in order, then the end of the run.
    let mut run_id = None;
    let mut next_seq = 1;
    loop {
        let frame = match remote.events.pop_front() {
            Some(frame) => frame,
            None => remote
                .frame()
                .await
                .unwrap_or_else(|end| panic!("the session was closed: {end:?}")),
        };
        match frame["event"].as_str() {
            Some("run.started") => run_id = Some(frame["data"]["run"]["id"].clone()),
            Some("run.event") => {
                assert_eq!(Some(&frame["data"]["run_id"]), run_id.as_ref());
                assert_eq!(
                    frame["data"]["entry"]["seq"], next_seq,
                    "events arrive once and in order"
                );
                next_seq += 1;
            }
            Some("run.finished") => break,
            _ => {}
        }
    }
    let events = next_seq - 1;
    let frames = remote.frames - frames_before;
    let written = service.computer_frame_count() - computer_frames_before;
    eprintln!(
        "busy run: {events} log events reached the device in {frames} messages ({written} frames written) in {:?}",
        started.elapsed()
    );
    assert!(events >= 2_500, "{events} log events");
    // Batches, whatever the machine's speed: events that go alone while the budget lasts are
    // at most its 500 a window, and every event after that waits and is joined.
    assert!(
        written * 4 < events,
        "{events} events took {written} frames"
    );
    remote.ok("companies.list", json!({})).await;
    server.stop().await;
}

#[tokio::test]
async fn the_status_lists_the_current_links_devices_and_every_refused_one() {
    let (first, server, mut client) = linked_server().await;
    let kept = first.add_device("first account's phone");
    let refused = first.add_device("first account's tablet");
    open_remote(&first, &kept).await.channel.close();
    open_remote(&first, &refused).await.channel.close();
    client
        .ok("connect.refuse", json!({"connect_device_id": refused.id}))
        .await;

    // Linked again, to another account at another service (what `zerohead connect --relink`
    // writes).
    let second = FakeService::start().await;
    let relinked = link_at(&second).await;
    connect_link::save(&home(&server), &relinked).unwrap();
    let mut online = false;
    for _ in 0..200 {
        let status = client.ok("connect.status", json!({})).await["status"].clone();
        if status["computer_id"] == relinked.computer.computer_id.as_str()
            && status["relay"] == "online"
        {
            online = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(online, "the server took the new link");
    let phone = second.add_device("second account's phone");
    open_remote(&second, &phone).await.channel.close();

    let status = client.ok("connect.status", json!({})).await["status"].clone();
    let mut listed: Vec<(String, bool)> = status["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["connect_device_id"].as_str().unwrap().to_owned(),
                d["refused"].as_bool().unwrap(),
            )
        })
        .collect();
    listed.sort();
    let mut expected = vec![(phone.id.clone(), false), (refused.id.clone(), true)];
    expected.sort();
    assert_eq!(listed, expected, "{status}");
    // The answer also says which server this is.
    let answer = client.ok("connect.status", json!({})).await;
    assert_eq!(answer["server"]["api_level"], zerohead_core::API_LEVEL);
    assert_eq!(answer["server"]["min_app_level"], 1);
    assert_eq!(answer["server"]["version"], env!("CARGO_PKG_VERSION"));
    server.stop().await;
}

#[tokio::test]
async fn auth_login_reports_the_server_version_and_levels() {
    let server = TestServer::start().await;
    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    let login = client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(
        login["server"],
        json!({"version": env!("CARGO_PKG_VERSION"), "api_level": zerohead_core::API_LEVEL, "min_app_level": 1})
    );
    // `connect.changed` does not carry it.
    server.server.flood_connect_status_for_tests(1);
    let event = client.event_named("connect.changed").await;
    assert!(event["data"].get("server").is_none(), "{event}");
    server.stop().await;
}

#[tokio::test]
async fn a_relay_session_may_have_four_connection_tests_running_and_is_served_meanwhile() {
    let service = FakeService::start().await;
    let stored = link_at(&service).await;
    let dir = tempfile::tempdir().unwrap();
    let config = zerohead_server::Config {
        home: dir.path().join("data"),
        bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(dir.path().join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: zerohead_engine::EngineConfig {
            tick: Duration::from_millis(20),
            ..zerohead_engine::EngineConfig::default()
        },
        max_runs_override: None,
        push: Some(Arc::new(Recorder::default())),
        connect_url: None,
        update: Default::default(),
        composio_cli: zerohead_server::ComposioCliOptions {
            search_path: false,
            ..Default::default()
        },
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(dir.path().join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    };
    connect_link::save(&config.home, &stored).unwrap();
    let limits = zerohead_connectors::Limits {
        connect_timeout: Duration::from_secs(3),
        list_timeout: Duration::from_secs(3),
        call_timeout: Duration::from_secs(3),
        ..zerohead_connectors::Limits::default()
    };
    let server = TestServer {
        server: zerohead_server::Server::start_with_limits(config, limits)
            .await
            .unwrap(),
        dir,
    };
    let mut client = server.client().await;
    until_relay(&mut client, "online").await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;

    let outside = standin::Standin::start(standin::Era::Modern).await;
    outside.trick(|tricks| tricks.hang_on = Some("tools/list"));
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let connector = client
        .ok(
            "connectors.create",
            json!({"company_id": company["id"], "slug": "slow", "name": "Slow",
                   "url": outside.url, "auth": {"type": "none"}}),
        )
        .await["connector"]
        .clone();
    for id in ["t1", "t2", "t3", "t4", "t5"] {
        remote.send_text(
            &json!({"id": id, "method": "connectors.test",
                    "params": {"company_id": company["id"], "connector_id": connector["id"]}})
            .to_string(),
        );
    }
    remote.send_text(r#"{"id":"meanwhile","method":"companies.list"}"#);
    let mut answers = Vec::new();
    while answers.len() < 6 {
        let frame = remote.frame().await.expect("the session stays open");
        if frame.get("event").is_none() {
            answers.push(frame);
        }
    }
    let ids: Vec<&str> = answers.iter().map(|a| a["id"].as_str().unwrap()).collect();
    // The fifth is refused at once and the other request is answered while the four wait on
    // the outside server; the four answer last, when their limit is up.
    assert_eq!(&ids[..2], &["t5", "meanwhile"], "{answers:?}");
    assert_eq!(answers[0]["error"]["code"], "conflict");
    assert_eq!(answers[1]["ok"], true);
    for answer in &answers[2..] {
        assert_eq!(answer["ok"], true, "{answer}");
        assert_eq!(answer["result"]["ok"], false, "{answer}");
    }
    server.stop().await;
}

// On several threads, as `zerohead serve` runs, so the timing is the relay's and not one thread's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steady_stream_reaches_a_relay_session_on_time_and_in_few_frames() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    let company: zerohead_core::Company = serde_json::from_value(
        client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone(),
    )
    .unwrap();
    remote.event_named("company.created").await;

    // 100 events a second for 13 seconds, each stamped with when it was published.
    const COUNT: usize = 1_300;
    let sent: Arc<Mutex<Vec<Option<std::time::Instant>>>> = Arc::new(Mutex::new(vec![None; COUNT]));
    let engine = server.server.engine().clone();
    let stamps = sent.clone();
    let before = service.computer_frame_count();
    let started = tokio::time::Instant::now();
    let publisher = tokio::spawn(async move {
        for n in 0..COUNT {
            tokio::time::sleep_until(started + Duration::from_millis(10 * n as u64)).await;
            let mut renamed = company.clone();
            renamed.name = format!("steady {n}");
            stamps.lock().unwrap()[n] = Some(std::time::Instant::now());
            engine.publish(
                &company.id,
                zerohead_core::Event::CompanyUpdated { company: renamed },
            );
        }
    });

    let mut next = 0usize;
    let mut worst = Duration::ZERO;
    let mut late = 0usize;
    let mut asked: Option<std::time::Instant> = None;
    let mut answered: Option<Duration> = None;
    while next < COUNT {
        let frame = remote
            .frame()
            .await
            .unwrap_or_else(|end| panic!("the session was closed: {end:?}"));
        let now = std::time::Instant::now();
        if frame["id"] == "middle" {
            answered = asked.map(|at| now - at);
            continue;
        }
        if frame["event"] != "company.updated" {
            continue;
        }
        let name = frame["data"]["company"]["name"].as_str().unwrap();
        let n: usize = name.strip_prefix("steady ").unwrap().parse().unwrap();
        assert_eq!(n, next, "every event once and in order");
        let delay = now - sent.lock().unwrap()[n].expect("published before it arrived");
        worst = worst.max(delay);
        if delay > Duration::from_millis(250) {
            late += 1;
        }
        next += 1;
        // A request in the middle of the stream.
        if n == COUNT / 2 {
            asked = Some(std::time::Instant::now());
            remote.send_text(r#"{"id":"middle","method":"companies.list"}"#);
        }
    }
    publisher.await.unwrap();
    while answered.is_none() {
        let frame = remote.frame().await.expect("the session stays open");
        if frame["id"] == "middle" {
            answered = asked.map(|at| at.elapsed());
        }
    }
    let frames = service.computer_frame_count() - before;
    let answer = answered.unwrap();
    eprintln!(
        "steady stream: {COUNT} events at 100 a second in {frames} frames; worst delay {worst:?}, {late} over 250 ms; answer in the middle after {answer:?}"
    );
    assert!(
        worst < Duration::from_secs(1),
        "an event was {worst:?} late"
    );
    assert!(
        answer < Duration::from_secs(1),
        "the answer took {answer:?}"
    );
    // At most 20 frames a second for one session: about 260 in 13 s, far below the 500 a
    // 16-second window allows.
    assert!(frames < 320, "{frames} frames for {COUNT} events");
    server.stop().await;
}

// Pairing a device by code from the app (PROTOCOL.md §10).

/// A server that is not linked, offering the stand-in as its Connect service.
async fn unlinked_server() -> (FakeService, TestServer, common::Client) {
    let service = FakeService::start().await;
    let url = service.url.as_str().trim_end_matches('/').to_owned();
    let server = TestServer::start_with(|config| config.connect_url = Some(url)).await;
    let client = server.client().await;
    (service, server, client)
}

/// A made-up password, built at run time.
fn made_up_password() -> String {
    format!("pw-{}-{}", std::process::id(), 7_000_123)
}

async fn account(client: &mut common::Client, mode: &str, email: &str, password: &str) -> Value {
    client
        .ok(
            "connect.account",
            json!({"mode": mode, "email": email, "password": password, "name": "Owner"}),
        )
        .await
}

async fn until_status(
    client: &mut common::Client,
    what: &str,
    check: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let status = client.ok("connect.status", json!({})).await["status"].clone();
        if check(&status) {
            return status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}: {status}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_sign_up_carries_the_choice_about_email_only_when_it_was_ticked() {
    for (choice, sent) in [
        (None, None),
        (Some(json!(false)), None),
        (Some(json!(true)), Some(true)),
    ] {
        let (service, server, mut client) = unlinked_server().await;
        let mut params = json!({
            "mode": "sign_up",
            "email": "owner@example.test",
            "password": made_up_password(),
            "name": "Owner",
        });
        if let Some(choice) = choice {
            params["marketing_opt_in"] = choice;
        }
        client.ok("connect.account", params).await;
        let said = service.sign_ups();
        assert_eq!(said.len(), 1);
        assert_eq!(
            said[0].get("marketing_opt_in").and_then(Value::as_bool),
            sent,
            "{}",
            said[0]
        );
        server.stop().await;
    }
}

#[tokio::test]
async fn a_choice_about_email_that_is_not_true_or_false_is_refused_before_anything_is_sent() {
    let (service, server, mut client) = unlinked_server().await;
    let refused = client
        .call(
            "connect.account",
            json!({
                "mode": "sign_up",
                "email": "owner@example.test",
                "password": made_up_password(),
                "marketing_opt_in": "yes",
            }),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(service.sign_ins(), 0);
    server.stop().await;
}

#[tokio::test]
async fn the_app_signs_the_server_up_links_it_and_never_keeps_the_password() {
    let (service, server, mut client) = unlinked_server().await;
    let offered = client.ok("connect.status", json!({})).await;
    assert_eq!(offered["status"]["linked"], false);
    assert_eq!(
        offered["default_service_url"],
        service.url.as_str().trim_end_matches('/')
    );

    // A code needs a link first.
    let early = client
        .call("connect.pair_start", json!({}))
        .await
        .unwrap_err();
    assert_eq!(early.code, zerohead_core::ErrorCode::Invalid);

    let password = made_up_password();
    // Refused for the owner's sake, in words, and the answer never repeats the password.
    let wrong = client
        .call(
            "connect.account",
            json!({"mode": "sign_in", "email": "owner@example.test", "password": password}),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.message, "The email or the password is wrong.");
    let short = client
        .call(
            "connect.account",
            json!({"mode": "sign_up", "email": "owner@example.test", "password": "short"}),
        )
        .await
        .unwrap_err();
    assert_eq!(short.message, "Use a password of at least 8 characters.");
    let taken = client
        .call(
            "connect.account",
            json!({"mode": "sign_up", "email": "taken@example.test", "password": password}),
        )
        .await
        .unwrap_err();
    assert!(taken.message.contains("already exists"));
    // A malformed request does not quote the password back either.
    let odd = client
        .call(
            "connect.account",
            json!({"mode": 5, "email": "owner@example.test", "password": password}),
        )
        .await
        .unwrap_err();
    assert!(!odd.message.contains(&password), "{odd:?}");
    let not_text = client
        .call(
            "connect.account",
            json!({"mode": "sign_in", "email": "owner@example.test", "password": 987_654_321}),
        )
        .await
        .unwrap_err();
    assert!(!not_text.message.contains("987654321"), "{not_text:?}");

    let status =
        account(&mut client, "sign_up", "owner@example.test", &password).await["status"].clone();
    assert_eq!(status["linked"], true, "{status}");
    assert_eq!(status["account"]["email"], "owner@example.test");
    until_relay(&mut client, "online").await;
    assert_eq!(service.sign_outs(), 1, "the session was signed out");

    // Nothing the computer keeps holds the password.
    let link_file = std::fs::read_to_string(connect_link::path(&home(&server))).unwrap();
    assert!(!link_file.contains(&password));
    let recorded = server
        .server
        .store()
        .get_setting(zerohead_server::CONNECT_STATUS_SETTING)
        .unwrap()
        .unwrap_or_default();
    assert!(!recorded.contains(&password));

    // Linked once: the app cannot sign in again over it.
    let again = client
        .call(
            "connect.account",
            json!({"mode": "sign_in", "email": "owner@example.test", "password": password}),
        )
        .await
        .unwrap_err();
    assert_eq!(again.code, zerohead_core::ErrorCode::Conflict);
    server.stop().await;
}

#[tokio::test]
async fn a_code_is_shown_once_seen_to_be_used_and_the_device_that_used_it_connects() {
    let (service, server, mut client) = unlinked_server().await;
    account(
        &mut client,
        "sign_up",
        "owner@example.test",
        &made_up_password(),
    )
    .await;
    until_relay(&mut client, "online").await;

    let started = client.ok("connect.pair_start", json!({})).await;
    let code = started["code"].as_str().unwrap().to_owned();
    assert_eq!(service.pairing_code().as_deref(), Some(code.as_str()));
    assert_eq!(
        started["link_url"],
        format!("{}/#code={code}", started["service_url"].as_str().unwrap())
    );
    assert_eq!(started["status"]["pairing"]["phase"], "waiting");

    // The code is in that answer and nowhere else: not in the status other connections see,
    // not in what the CLI reads.
    let mut other = server.client().await;
    let seen = other.ok("connect.status", json!({})).await;
    assert_eq!(seen["status"]["pairing"]["phase"], "waiting");
    assert!(!seen.to_string().contains(&code));
    let recorded = server
        .server
        .store()
        .get_setting(zerohead_server::CONNECT_STATUS_SETTING)
        .unwrap()
        .unwrap_or_default();
    assert!(!recorded.contains(&code));
    assert!(!recorded.contains(&code.replace('-', "")));

    // The other device enters it at the service.
    let phone = service
        .redeem_pairing_code(&code, "Chrome on Mac")
        .expect("the code works");
    let paired = until_status(&mut client, "the pairing to be seen", |status| {
        status["pairing"]["phase"] == "paired"
    })
    .await;
    assert_eq!(paired["pairing"]["device_name"], "Chrome on Mac");
    assert_eq!(paired["pairing"]["connect_device_id"], phone.id.as_str());

    // It reaches the computer like any device, and is listed under the name it gave.
    let mut remote = open_remote(&service, &phone).await;
    let connected = until_status(&mut client, "the device to be listed", |status| {
        status["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["connect_device_id"] == phone.id.as_str() && d["sessions"] == 1)
    })
    .await;
    let listed = connected["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["connect_device_id"] == phone.id.as_str())
        .unwrap();
    assert_eq!(listed["name"], "Chrome on Mac");
    assert_eq!(connected["pairing"]["phase"], "paired");

    // The code is used up.
    assert!(service.redeem_pairing_code(&code, "Another").is_none());

    // Removing it refuses it here and deletes it at the service.
    let removed = client
        .ok(
            "connect.remove_device",
            json!({"connect_device_id": phone.id}),
        )
        .await;
    // The service deleted it, so the computer has nothing left to refuse and forgets it.
    assert_eq!(removed["status"]["devices"], json!([]));
    assert_eq!(
        remote.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    assert!(!service.device_ids().contains(&phone.id));
    server.stop().await;
}

#[tokio::test]
async fn a_refused_paired_device_stays_out_whatever_the_service_says() {
    let (service, server, mut client) = linked_server_with(|config| {
        config.connect_url = None;
    })
    .await;
    let started = client.ok("connect.pair_start", json!({})).await;
    let phone = service
        .redeem_pairing_code(started["code"].as_str().unwrap(), "Phone")
        .unwrap();
    until_status(&mut client, "the pairing", |s| {
        s["pairing"]["phase"] == "paired"
    })
    .await;
    let mut first = open_remote(&service, &phone).await;
    client
        .ok("connect.refuse", json!({"connect_device_id": phone.id}))
        .await;
    assert_eq!(
        first.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    // The service still holds the device and still issues it passes; the computer turns it away.
    assert!(service.device_ids().contains(&phone.id));
    let mut again = Remote::new(service.connect(&phone));
    assert_eq!(
        again.closed_with().await,
        Some((4401, "device_refused".to_owned()))
    );
    server.stop().await;
}

#[tokio::test]
async fn a_code_can_be_taken_back_replaced_or_left_to_expire_and_the_service_can_refuse_one() {
    let (service, server, mut client) = linked_server().await;
    let first = client.ok("connect.pair_start", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let cancelled = client.ok("connect.pair_cancel", json!({})).await;
    assert_eq!(cancelled["status"]["pairing"], Value::Null);
    assert!(service.pairing_code().is_none());
    assert!(service.redeem_pairing_code(&first, "x").is_none());
    // Cancelling again, with nothing on show, is not an error.
    client.ok("connect.pair_cancel", json!({})).await;

    // A new code replaces the one before.
    client.ok("connect.pair_start", json!({})).await;
    let second = service.pairing_code().unwrap();
    let third = client.ok("connect.pair_start", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(second, third);
    assert!(service.redeem_pairing_code(&second, "x").is_none());

    // One that nobody uses runs out.
    service.expire_pairing_code();
    let expired = until_status(&mut client, "the code to expire", |s| {
        s["pairing"]["phase"] == "expired"
    })
    .await;
    assert_eq!(expired["pairing"]["device_name"], Value::Null);

    // The service saying no is told to the owner.
    service.refuse_next_pairing(403, "too_many_paired_devices");
    let full = client
        .call("connect.pair_start", json!({}))
        .await
        .unwrap_err();
    assert!(full.message.contains("most devices"), "{full:?}");
    service.refuse_next_pairing(429, "rate_limited");
    let busy = client
        .call("connect.pair_start", json!({}))
        .await
        .unwrap_err();
    assert!(busy.message.contains("Wait"), "{busy:?}");
    server.stop().await;
}

#[tokio::test]
async fn a_code_belongs_to_its_link_and_goes_when_the_computer_is_unlinked() {
    let (_service, server, mut client) = linked_server().await;
    client.ok("connect.pair_start", json!({})).await;
    connect_link::remove(&home(&server)).unwrap();
    until_status(&mut client, "the link to go", |s| {
        s["linked"] == false && s["pairing"].is_null()
    })
    .await;
    server.stop().await;
}

// Fix round 1: what a remote session may do, an older service, and one sign-in at a time.

#[tokio::test]
async fn a_remote_session_cannot_turn_triggers_on_or_off() {
    let (service, _server, _client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    for on in [true, false] {
        let refused = remote
            .call("composio.set_triggers", json!({"on": on}))
            .await
            .unwrap_err();
        assert_eq!(refused.message, "Do this on the computer itself.");
    }
}

#[tokio::test]
async fn a_remote_session_cannot_run_host_local_worktree_or_environment_rpcs() {
    let (service, _server, mut client) = linked_server().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task_id = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Remote check"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;

    for (method, params) in [
        ("projects.inspect_git", json!({"path": "/tmp"})),
        ("environments.check", json!({"kind": "local"})),
        (
            "tasks.worktree_merge",
            json!({"company_id": company_id, "task_id": task_id}),
        ),
        (
            "tasks.worktree_open_pr",
            json!({"company_id": company_id, "task_id": task_id}),
        ),
        (
            "tasks.worktree_discard",
            json!({"company_id": company_id, "task_id": task_id, "force": false}),
        ),
    ] {
        let refused = remote.call(method, params).await.unwrap_err();
        assert_eq!(refused.code, zerohead_core::ErrorCode::Conflict, "{method}");
        assert_eq!(
            refused.message, "Do this on the computer itself.",
            "{method}"
        );
    }

    // Read-only diff RPCs remain allowed remotely.
    let diff = remote
        .ok(
            "tasks.worktree_diff",
            json!({"company_id": company_id, "task_id": task_id}),
        )
        .await;
    assert_eq!(diff["diff"], Value::Null);
}

#[tokio::test]
async fn a_remote_session_cannot_mint_access_but_can_take_it_away() {
    let (service, server, mut client) = linked_server().await;
    let phone = service.add_device("phone");
    let mut remote = open_remote(&service, &phone).await;
    for method in ["connect.pair_start", "connect.account"] {
        let params = if method == "connect.account" {
            json!({"mode": "sign_in", "email": "owner@example.test", "password": made_up_password()})
        } else {
            json!({})
        };
        let refused = remote.call(method, params).await.unwrap_err();
        assert_eq!(
            refused.message, "Do this on the computer itself.",
            "{method}"
        );
    }
    assert!(service.pairing_code().is_none(), "no code was made");

    // Taking access away from a distance stays open.
    client.ok("connect.pair_start", json!({})).await;
    let cancelled = remote.ok("connect.pair_cancel", json!({})).await;
    assert_eq!(cancelled["status"]["pairing"], Value::Null);
    let other = service.add_device("other");
    let removed = remote
        .ok(
            "connect.remove_device",
            json!({"connect_device_id": other.id}),
        )
        .await;
    let listed = removed["status"]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["connect_device_id"] == other.id.as_str())
        .cloned();
    assert_eq!(listed.unwrap()["refused"], true);
    // And a session on the computer itself may mint a code.
    client.ok("connect.pair_start", json!({})).await;
    server.stop().await;
}

#[tokio::test]
async fn a_service_without_pairing_says_so_and_does_not_say_it_refused() {
    let (service, server, mut client) = linked_server().await;
    service.refuse_next_pairing(404, "not_found");
    let error = client
        .call("connect.pair_start", json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "This Connect service cannot pair devices yet."
    );
    server.stop().await;
}

#[tokio::test]
async fn only_one_sign_in_runs_at_a_time() {
    let (service, server, mut first) = unlinked_server().await;
    let mut second = server.client().await;
    service.set_sign_in_delay(Duration::from_millis(1_500));
    let password = made_up_password();
    let one = first.call(
        "connect.account",
        json!({"mode": "sign_up", "email": "owner@example.test", "password": password}),
    );
    let two = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        second
            .call(
                "connect.account",
                json!({"mode": "sign_up", "email": "owner@example.test", "password": password}),
            )
            .await
    };
    let (one, two) = tokio::join!(one, two);
    assert!(one.is_ok(), "{one:?}");
    let refused = two.unwrap_err();
    assert_eq!(refused.code, zerohead_core::ErrorCode::Conflict);
    assert_eq!(
        service.sign_ins(),
        1,
        "only one sign-up reached the service"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_remote_session_reads_and_changes_routines_like_any_company_data() {
    let (service, server, _client) = linked_server().await;
    let phone = service.add_device("Alice's phone");
    let mut remote = open_remote(&service, &phone).await;
    let company = remote.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    remote
        .ok("events.subscribe", json!({"company_id": company["id"]}))
        .await;
    let agent = remote
        .ok(
            "agents.create",
            json!({"company_id": company["id"], "name": "Ada", "title": "Operations",
                   "adapter": "claude_code", "adapter_config": {}}),
        )
        .await["agent"]
        .clone();
    let routine = remote
        .ok(
            "routines.create",
            json!({"company_id": company["id"], "title": "Morning check", "agent_id": agent["id"],
                   "schedule": {"kind": "daily", "at": "09:00"}, "time_zone": "Europe/London"}),
        )
        .await["routine"]
        .clone();
    assert_eq!(
        remote.event_named("routine.updated").await["data"]["routine"]["id"],
        routine["id"]
    );
    let paused = remote
        .ok(
            "routines.pause",
            json!({"company_id": company["id"], "routine_id": routine["id"]}),
        )
        .await;
    assert_eq!(paused["routine"]["paused"], true);
    let listed = remote
        .ok("routines.list", json!({"company_id": company["id"]}))
        .await;
    assert_eq!(listed["routines"][0]["paused"], true);
    server.stop().await;
}
