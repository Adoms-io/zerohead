//! What the server embedding the link relies on: an explicit close code, a local refusal at
//! `OPEN`, the handshake deadline, outbound pacing under the relay's limit, and the
//! computer-credential routes.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use zerohead_link::testing::FakeService;
use zerohead_link::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, Link, LinkStatus, LoginPoll, Session,
    account_info, generate_computer_keys, list_account_devices, poll_device_login,
    register_computer, start_device_login, unlink_this_computer,
};

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Pins {
    keys: Mutex<HashMap<String, Vec<u8>>>,
    refused: Mutex<HashSet<String>>,
}

impl DevicePins for Pins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.keys.lock().unwrap().get(device_id).cloned()
    }
    fn pin(&self, device_id: &str, public_key: &[u8]) {
        self.keys
            .lock()
            .unwrap()
            .insert(device_id.into(), public_key.into());
    }
    fn is_refused(&self, device_id: &str) -> bool {
        self.refused.lock().unwrap().contains(device_id)
    }
}

async fn linked(service: &FakeService) -> (ConnectConfig, ComputerLink, ComputerKeys) {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    assert_eq!(account.email, service.email());
    let keys = generate_computer_keys();
    let link = register_computer(&cfg, &session, "test computer", &keys)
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

async fn start() -> (
    FakeService,
    ConnectConfig,
    ComputerLink,
    Link,
    mpsc::Receiver<Session>,
    Arc<Pins>,
) {
    let service = FakeService::start().await;
    let (cfg, computer, keys) = linked(&service).await;
    let pins = Arc::new(Pins::default());
    let (link, sessions) = Link::start(cfg.clone(), computer.clone(), keys, pins.clone());
    online(&link).await;
    (service, cfg, computer, link, sessions, pins)
}

#[tokio::test]
async fn a_session_closed_with_a_code_reaches_the_device_with_that_code() {
    let (service, _, _, link, mut sessions, _) = start().await;
    let device = service.add_device("phone");
    let mut channel = service.connect(&device);
    let session = tokio::time::timeout(PATIENCE, sessions.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.device_id, device.id);
    session.outgoing.send(b"hello".to_vec()).await.unwrap();
    assert_eq!(channel.recv(PATIENCE).await.unwrap(), b"hello");

    session.close(4401, "unauthorized");
    assert_eq!(
        channel.recv(PATIENCE).await,
        Err((4401, "unauthorized".into()))
    );

    // A dropped session still closes with 1000.
    let mut second = service.connect(&device);
    let session = sessions.recv().await.unwrap();
    drop(session);
    assert_eq!(second.closed(PATIENCE).await, Some(1000));
    link.shutdown().await;
}

#[tokio::test]
async fn a_refused_device_is_turned_away_at_open_and_no_session_is_delivered() {
    let (service, _, _, link, mut sessions, pins) = start().await;
    let device = service.add_device("phone");
    pins.refused.lock().unwrap().insert(device.id.clone());
    let mut channel = service.connect(&device);
    assert_eq!(
        channel.closed_with(PATIENCE).await,
        Some((4401, "device_refused".to_owned()))
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(300), sessions.recv())
            .await
            .is_err(),
        "no session for a refused device"
    );
    assert!(
        pins.get(&device.id).is_none(),
        "a refused device is not pinned"
    );

    pins.refused.lock().unwrap().clear();
    let _channel = service.connect(&device);
    assert!(
        tokio::time::timeout(PATIENCE, sessions.recv())
            .await
            .unwrap()
            .is_some()
    );
    link.shutdown().await;
}

#[tokio::test]
async fn a_socket_that_never_sends_its_handshake_is_closed_after_ten_seconds() {
    let (service, _, _, link, _sessions, _) = start().await;
    let device = service.add_device("phone");
    let started = std::time::Instant::now();
    let mut channel = service.open_socket(&device.id);
    // Late is not refused: the device may try again with a fresh pass.
    assert_eq!(
        channel.closed_with(PATIENCE).await,
        Some((4401, "unauthorized".to_owned()))
    );
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(9) && waited < Duration::from_secs(13),
        "{waited:?}"
    );
    link.shutdown().await;
}

#[tokio::test]
async fn outbound_frames_are_paced_below_the_relay_limit() {
    let (service, _, _, link, mut sessions, _) = start().await;
    let device = service.add_device("phone");
    let mut channel = service.connect(&device);
    let session = sessions.recv().await.unwrap();
    let sender = session.outgoing.clone();
    let writer = tokio::spawn(async move {
        for n in 0..600u32 {
            if sender.send(n.to_be_bytes().to_vec()).await.is_err() {
                return;
            }
        }
    });
    let mut received = 0;
    let first_window = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < first_window {
        match tokio::time::timeout_at(first_window, channel.recv(PATIENCE)).await {
            Ok(Ok(_)) => received += 1,
            Ok(Err(end)) => panic!("closed: {end:?}"),
            Err(_) => break,
        }
    }
    assert_eq!(received, 500, "at most 500 frames in the first ten seconds");
    while received < 600 {
        channel.recv(PATIENCE).await.unwrap();
        received += 1;
    }
    writer.await.unwrap();
    drop(session);
    link.shutdown().await;
}

#[tokio::test]
async fn the_computer_lists_device_names_and_unlinks_itself_with_its_credential() {
    let service = FakeService::start().await;
    let (cfg, computer, _) = linked(&service).await;
    let phone = service.add_device("Alice's phone");
    let devices = list_account_devices(&cfg, &computer).await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, phone.id);
    assert_eq!(devices[0].name, "Alice's phone");

    unlink_this_computer(&cfg, &computer).await.unwrap();
    assert!(service.computer_id().is_none());
    // Unlinking again is not an error: the computer is not linked either way.
    unlink_this_computer(&cfg, &computer).await.unwrap();
    assert_eq!(
        list_account_devices(&cfg, &computer).await,
        Err(zerohead_link::LinkError::Unlinked)
    );
}

/// Sends `count` frames on `session` and waits until the device has `expected` of them.
async fn spend_the_budget(session: &Session, channel: &mut zerohead_link::testing::FakeChannel) {
    let sender = session.outgoing.clone();
    tokio::spawn(async move {
        for n in 0..600u32 {
            if sender.send(n.to_be_bytes().to_vec()).await.is_err() {
                return;
            }
        }
    });
    for _ in 0..500 {
        channel.recv(PATIENCE).await.expect("a paced frame");
    }
    // The rest are held by the pacer: nothing more arrives now.
    assert!(matches!(
        channel.recv(Duration::from_millis(300)).await,
        Err((0, _))
    ));
}

#[tokio::test]
async fn a_close_takes_effect_at_once_even_when_the_budget_is_spent() {
    let (service, _, _, link, mut sessions, _) = start().await;
    let device = service.add_device("phone");
    let mut channel = service.connect(&device);
    let session = sessions.recv().await.unwrap();
    spend_the_budget(&session, &mut channel).await;

    let started = std::time::Instant::now();
    let (_parts, closer) = session.split();
    closer.close(4401, "unauthorized").wait().await;
    // Nothing that was queued for the session reaches the device after the close: its next
    // event is the close itself.
    assert_eq!(
        channel.recv(Duration::from_millis(900)).await,
        Err((4401, "unauthorized".into()))
    );
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
    link.shutdown().await;
}

#[tokio::test]
async fn sockets_opened_quickly_by_a_refused_device_never_push_the_computer_past_the_relay_limit() {
    let (service, _, _, link, _sessions, pins) = start().await;
    let device = service.add_device("phone");
    pins.refused.lock().unwrap().insert(device.id.clone());
    let mut channels: Vec<_> = (0..700).map(|_| service.open_socket(&device.id)).collect();
    // Every one of them is closed in the end, the ones past the limit when there is room.
    for channel in &mut channels {
        assert_eq!(channel.closed(Duration::from_secs(30)).await, Some(4401));
    }
    let most = service.most_computer_frames_in(Duration::from_secs(10));
    assert!(
        most <= 590,
        "the computer wrote {most} frames in ten seconds"
    );
    link.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inbound_frames_are_read_while_the_data_queue_is_full() {
    let (service, _, _, link, mut sessions, pins) = start().await;
    let busy = service.add_device("busy");
    let mut channel = service.connect(&busy);
    let session = sessions.recv().await.unwrap();
    // Large frames and a relay that reads slowly keep the computer's data queue full.
    service.set_read_delay(Duration::from_millis(2));
    let sender = session.outgoing.clone();
    let writer = tokio::spawn(async move {
        for _ in 0..450u32 {
            if sender.send(vec![7u8; 64 * 1024]).await.is_err() {
                return;
            }
        }
    });
    for _ in 0..20 {
        channel.recv(PATIENCE).await.expect("data is flowing");
    }
    // A refused device's socket opens while the queue is full of data; the computer reads its
    // `OPEN` and closes it without waiting for the queue to drain.
    let refused = service.add_device("refused");
    pins.refused.lock().unwrap().insert(refused.id.clone());
    let before = service.computer_frame_count();
    let mut turned_away = service.open_socket(&refused.id);
    assert_eq!(turned_away.closed(PATIENCE).await, Some(4401));
    let at = service.frames_before_close(turned_away.conn_id).unwrap();
    assert!(
        // Measured: 3 with a fair `select!`, 61 when data had priority over inbound frames.
        at - before < 30,
        "the OPEN waited behind {} data frames",
        at - before
    );
    service.set_read_delay(Duration::ZERO);
    writer.await.unwrap();
    drop(session);
    link.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_close_with_a_code_wins_over_the_drop_that_follows_it() {
    let (service, _, _, link, mut sessions, _) = start().await;
    let device = service.add_device("phone");
    // Without the fix this failed within the first few rounds.
    for _ in 0..100 {
        let mut channel = service.connect(&device);
        let session = sessions.recv().await.unwrap();
        let (parts, closer) = session.split();
        // What a server does when a session ends: close with its code, then drop the session,
        // whose own close (1000) then follows in the data queue.
        // On another worker than the socket task, as on a server.
        tokio::spawn(async move {
            let _ = closer.close(4401, "unauthorized");
            drop(parts);
        })
        .await
        .unwrap();
        assert_eq!(channel.closed(PATIENCE).await, Some(4401));
    }
    link.shutdown().await;
}

#[tokio::test]
async fn a_handshake_without_a_usable_pass_is_unauthorized_not_refused() {
    let (service, _, _, link, mut sessions, _) = start().await;
    let device = service.add_device("phone");
    let computer_id = service.computer_id().unwrap();
    for plaintext in [&b"not json"[..], br#"{"access_pass": ""}"#] {
        let mut channel = service.open_socket(&device.id);
        let (_, frame) =
            device
                .key
                .handshake(&service.computer_public_key(), &computer_id, plaintext);
        channel.send_raw(frame);
        assert_eq!(
            channel.closed_with(PATIENCE).await,
            Some((4401, "unauthorized".to_owned())),
            "{}",
            String::from_utf8_lossy(plaintext)
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(200), sessions.recv())
            .await
            .is_err()
    );
    link.shutdown().await;
}
