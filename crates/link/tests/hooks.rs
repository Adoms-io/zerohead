//! Hook deliveries (PROTOCOL.md §12) against the stand-in service: the address, the sealed queue,
//! handing over only to a link that asked, acknowledgement, and handing over again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zerohead_link::testing::FakeService;
use zerohead_link::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, Link, LinkStatus, LoginPoll,
    create_hook, delete_hook, generate_computer_keys, poll_device_login, register_computer,
    start_device_login,
};

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Pins(Mutex<HashMap<String, Vec<u8>>>);

impl DevicePins for Pins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(device_id).cloned()
    }
    fn pin(&self, device_id: &str, public_key: &[u8]) {
        self.0
            .lock()
            .unwrap()
            .insert(device_id.into(), public_key.into());
    }
    fn is_refused(&self, _device_id: &str) -> bool {
        false
    }
}

async fn linked(service: &FakeService) -> (ConnectConfig, ComputerLink, ComputerKeys) {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let keys = generate_computer_keys();
    let link = register_computer(&cfg, &session, "hook computer", &keys)
        .await
        .unwrap();
    (cfg, link, keys)
}

async fn online(link: &Link) {
    tokio::time::timeout(PATIENCE, async {
        while link.status() != LinkStatus::Online {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the link came online");
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    tokio::time::timeout(PATIENCE, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never happened: {what}"));
}

async fn post(url: &str, id: &str, body: &str) -> u16 {
    reqwest::Client::new()
        .post(url)
        .header("webhook-id", id)
        .header("webhook-timestamp", "1764350000")
        .header("webhook-signature", "v1,c2ln")
        .body(body.to_owned())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn deliveries_wait_for_the_computer_are_opened_and_removed_only_when_acknowledged() {
    let service = FakeService::start().await;
    let (cfg, computer, keys) = linked(&service).await;
    let id = computer.computer_id.clone();

    let hook = create_hook(&cfg, &computer).await.unwrap();
    assert!(
        hook.url()
            .starts_with(service.url.as_str().trim_end_matches('/'))
    );
    assert!(
        !format!("{hook:?}").contains(hook.url()),
        "the address is a secret"
    );

    // While the computer is away, deliveries wait, sealed.
    assert_eq!(post(hook.url(), "msg_1", r#"{"n":1}"#).await, 200);
    assert_eq!(post(hook.url(), "msg_2", r#"{"n":2}"#).await, 200);
    assert_eq!(service.queued_hooks(&id), 2);

    // A link that did not ask for deliveries (an older zerohead) is handed none.
    let (old, _sessions) = Link::start(
        cfg.clone(),
        computer.clone(),
        keys.clone(),
        Arc::new(Pins::default()),
    );
    online(&old).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(service.queued_hooks(&id), 2);
    old.shutdown().await;

    let (link, _sessions, mut hooks) = Link::start_with_hooks(
        cfg.clone(),
        computer.clone(),
        keys.clone(),
        Arc::new(Pins::default()),
    );
    online(&link).await;
    let first = tokio::time::timeout(PATIENCE, hooks.recv())
        .await
        .unwrap()
        .unwrap();
    let second = tokio::time::timeout(PATIENCE, hooks.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.webhook_id.as_deref(), Some("msg_1"));
    assert_eq!(first.webhook_timestamp.as_deref(), Some("1764350000"));
    assert_eq!(first.webhook_signature.as_deref(), Some("v1,c2ln"));
    assert_eq!(first.body, br#"{"n":1}"#);
    assert!(first.received_at_ms > 0);
    assert_eq!(second.webhook_id.as_deref(), Some("msg_2"));

    first.ack();
    eventually("the first delivery is removed", || {
        service.queued_hooks(&id) == 1
    })
    .await;
    // The second was not acknowledged: it is dropped here and handed over again next time.
    drop(second);
    link.shutdown().await;

    let (again, _sessions, mut hooks) = Link::start_with_hooks(
        cfg.clone(),
        computer.clone(),
        keys,
        Arc::new(Pins::default()),
    );
    online(&again).await;
    let redelivered = tokio::time::timeout(PATIENCE, hooks.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(redelivered.webhook_id.as_deref(), Some("msg_2"));
    redelivered.ack();
    eventually("the queue is empty", || service.queued_hooks(&id) == 0).await;

    // One that arrives while the computer is online comes at once.
    assert_eq!(post(hook.url(), "msg_3", "{}").await, 200);
    let live = tokio::time::timeout(PATIENCE, hooks.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.webhook_id.as_deref(), Some("msg_3"));
    live.ack();

    // A new address replaces the old; turning it off removes the address and the queue.
    let fresh = create_hook(&cfg, &computer).await.unwrap();
    assert_eq!(post(hook.url(), "msg_4", "{}").await, 404);
    again.shutdown().await;
    assert_eq!(post(fresh.url(), "msg_5", "{}").await, 200);
    assert!(delete_hook(&cfg, &computer).await.unwrap());
    assert_eq!(service.queued_hooks(&id), 0);
    assert_eq!(post(fresh.url(), "msg_6", "{}").await, 404);
    assert!(!delete_hook(&cfg, &computer).await.unwrap());
}

#[tokio::test]
async fn a_delivery_that_cannot_be_opened_is_acknowledged_and_never_handed_on() {
    let service = FakeService::start().await;
    let (cfg, computer, keys) = linked(&service).await;
    let id = computer.computer_id.clone();
    create_hook(&cfg, &computer).await.unwrap();
    service.queue_raw_hook(&id, vec![1, 2, 3]);
    let hook = create_hook(&cfg, &computer).await.unwrap();
    assert_eq!(post(hook.url(), "msg_ok", "{}").await, 200);

    let (link, _sessions, mut hooks) =
        Link::start_with_hooks(cfg, computer, keys, Arc::new(Pins::default()));
    online(&link).await;
    let only = tokio::time::timeout(PATIENCE, hooks.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(only.webhook_id.as_deref(), Some("msg_ok"));
    only.ack();
    eventually("both are gone", || service.queued_hooks(&id) == 0).await;
    link.shutdown().await;
}
