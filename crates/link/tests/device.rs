//! Production device-side Connect client tests (PROTOCOL.md §6, §7, §9, §10):
//! interop vectors, full in-process sessions through `FakeService`, refusals,
//! frame pacing, and secret redaction.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{CloseFrame as WsCloseFrame, Message as WsMessage, WebSocketUpgrade};
use axum::routing::get;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use url::Url;

use zerohead_link::testing::FakeService;
use zerohead_link::{
    CloseFrame, ComputerKeys, ComputerLink, ConnectConfig, DEVICE_PACE_LIMIT, DEVICE_PACE_WINDOW,
    DEVICE_REFUSED, DeviceChannel, DeviceCrypto, DeviceError, DeviceKeys, DeviceLink, DevicePacer,
    DevicePins, Link, LinkError, LinkStatus, MAX_DEVICE_PLAINTEXT_BYTES, PairingOutcome,
    create_pairing_code, delete_paired_device_self, fetch_access_pass, generate_computer_keys,
    generate_device_keys, pairing_status, redeem_pairing_code, register_computer,
    remove_paired_device, sign_out, sign_up_with_password,
};

fn made_up_password() -> String {
    ["pw", "test", &std::process::id().to_string()].join("-")
}

fn made_up_code() -> String {
    ["ABCDE", "FGHJK"].join("-")
}

fn made_up_credential() -> String {
    ["zh", "d_", "madeup", &std::process::id().to_string()].join("")
}

fn made_up_token() -> String {
    ["hdr", "payload", "sig", &std::process::id().to_string()].join(".")
}

fn hex_bytes(s: &str) -> Vec<u8> {
    hex::decode(s).expect("valid hex")
}

#[derive(Default)]
struct TestPins {
    pins: Mutex<HashMap<String, Vec<u8>>>,
    refused: Mutex<HashSet<String>>,
}

impl TestPins {
    fn refuse(&self, device_id: &str) {
        self.refused.lock().unwrap().insert(device_id.to_owned());
    }
}

impl DevicePins for TestPins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.pins.lock().unwrap().get(device_id).cloned()
    }

    fn pin(&self, device_id: &str, public_key: &[u8]) {
        self.pins
            .lock()
            .unwrap()
            .insert(device_id.to_owned(), public_key.to_vec());
    }

    fn is_refused(&self, device_id: &str) -> bool {
        self.refused.lock().unwrap().contains(device_id)
    }
}

async fn link_computer(service: &FakeService) -> (ConnectConfig, ComputerLink, ComputerKeys) {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let session = sign_up_with_password(
        &cfg,
        "Owner",
        "owner@example.test",
        &made_up_password(),
        false,
    )
    .await
    .unwrap();
    let keys = generate_computer_keys();
    let link = register_computer(&cfg, &session, "Home Desk", &keys)
        .await
        .unwrap();
    sign_out(&cfg, &session).await.unwrap();
    (cfg, link, keys)
}

async fn wait_online(link: &Link) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if link.status() == LinkStatus::Online {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("computer link never came online: {:?}", link.status());
}

// ---------------------------------------------------------------------------
// 1. Interop against committed protocol vectors
// ---------------------------------------------------------------------------

#[test]
fn interop_key_generation_vector_matches_device_keys() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../connect/protocol/vectors/key-generation.json"
    ))
    .unwrap();
    let entry = &v["device_key"];
    let keys = DeviceKeys::derive_from_ikm(&hex_bytes(entry["ikm_hex"].as_str().unwrap()));
    assert_eq!(
        hex::encode(keys.private_key_bytes()),
        entry["private_key_hex"].as_str().unwrap()
    );
    assert_eq!(
        hex::encode(&keys.public_key),
        entry["public_key_hex"].as_str().unwrap()
    );
    assert_eq!(
        URL_SAFE_NO_PAD.encode(&keys.public_key),
        entry["public_key_base64url"].as_str().unwrap()
    );
    assert_eq!(
        keys.public_key_hash(),
        entry["public_key_sha256_base64url"].as_str().unwrap()
    );

    // from_raw accepts the valid pair and rejects mismatched/invalid keys.
    let roundtrip =
        DeviceKeys::from_raw(keys.private_key_bytes().to_vec(), keys.public_key.clone()).unwrap();
    assert_eq!(roundtrip.public_key, keys.public_key);
    assert!(DeviceKeys::from_raw(vec![0; 32], keys.public_key.clone()).is_err());
    assert!(DeviceKeys::from_raw(keys.private_key_bytes().to_vec(), vec![4; 65]).is_err());
}

#[test]
fn interop_device_session_vector_seals_and_opens_byte_for_byte() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../connect/protocol/vectors/device-session.json"
    ))
    .unwrap();
    let computer_id = v["computer_id"].as_str().unwrap();
    let computer_pub = hex_bytes(v["computer_public_key_hex"].as_str().unwrap());
    let device_keys = DeviceKeys::from_raw(
        hex_bytes(v["device_private_key_hex"].as_str().unwrap()),
        hex_bytes(v["device_public_key_hex"].as_str().unwrap()),
    )
    .unwrap();
    let ephemeral_ikm = hex_bytes(v["ephemeral_ikm_hex"].as_str().unwrap());
    let access_pass = v["access_pass"].as_str().unwrap();

    let (mut crypto, handshake) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    assert_eq!(
        hex::encode(&handshake),
        v["handshake_wire_frame_hex"].as_str().unwrap()
    );

    for m in v["device_to_computer_messages"].as_array().unwrap() {
        let pt = m["plaintext_utf8"].as_str().unwrap().as_bytes();
        let wire = crypto.seal(pt).unwrap();
        assert_eq!(hex::encode(wire), m["wire_frame_hex"].as_str().unwrap());
    }

    for m in v["computer_to_device_messages"].as_array().unwrap() {
        let wire = hex_bytes(m["wire_frame_hex"].as_str().unwrap());
        let pt = crypto.open(&wire).unwrap();
        assert_eq!(
            String::from_utf8(pt).unwrap(),
            m["plaintext_utf8"].as_str().unwrap()
        );
    }
}

#[test]
fn interop_session_roundtrip_vector_opens_computer_messages() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../connect/protocol/vectors/session-roundtrip.json"
    ))
    .unwrap();
    let c2d_key: [u8; 32] = hex_bytes(v["exporter"]["c2d_key_hex"].as_str().unwrap())
        .try_into()
        .unwrap();
    let c2d_base_nonce: [u8; 12] = hex_bytes(v["exporter"]["c2d_base_nonce_hex"].as_str().unwrap())
        .try_into()
        .unwrap();
    let mut crypto = DeviceCrypto::from_exporter_for_test(c2d_key, c2d_base_nonce);

    for m in v["computer_to_device_messages"].as_array().unwrap() {
        let wire = hex_bytes(m["wire_frame_hex"].as_str().unwrap());
        let pt = crypto.open(&wire).unwrap();
        assert_eq!(
            String::from_utf8(pt).unwrap(),
            m["plaintext_utf8"].as_str().unwrap()
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Sequence numbers, tampering, and crypto fail-closed rules (§7.6, §9.4, §9.5)
// ---------------------------------------------------------------------------

#[test]
fn replayed_reordered_and_tampered_frames_fail_closed_and_wipe_state() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../connect/protocol/vectors/device-session.json"
    ))
    .unwrap();
    let computer_id = v["computer_id"].as_str().unwrap();
    let computer_pub = hex_bytes(v["computer_public_key_hex"].as_str().unwrap());
    let device_keys = DeviceKeys::from_raw(
        hex_bytes(v["device_private_key_hex"].as_str().unwrap()),
        hex_bytes(v["device_public_key_hex"].as_str().unwrap()),
    )
    .unwrap();
    let ephemeral_ikm = hex_bytes(v["ephemeral_ikm_hex"].as_str().unwrap());
    let access_pass = v["access_pass"].as_str().unwrap();
    let msgs = v["computer_to_device_messages"].as_array().unwrap();
    let frame0 = hex_bytes(msgs[0]["wire_frame_hex"].as_str().unwrap());
    let frame1 = hex_bytes(msgs[1]["wire_frame_hex"].as_str().unwrap());

    // Replay: seq 0 accepted, then seq 0 again fails and wipes so valid seq 1 is refused.
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    assert!(crypto.open(&frame0).is_ok());
    let replay_err = crypto.open(&frame0).unwrap_err();
    assert_eq!(replay_err.code, 4400);
    assert_eq!(replay_err.reason, "decryption_failed");
    assert!(crypto.is_failed());
    assert_eq!(crypto.open(&frame1).unwrap_err().code, 4400);
    assert!(matches!(
        crypto.seal(b"after-wipe"),
        Err(DeviceError::Closed(CloseFrame { code: 4400, .. }))
    ));

    // Reorder: seq 1 before seq 0 fails and wipes so valid seq 0 is refused.
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let reorder_err = crypto.open(&frame1).unwrap_err();
    assert_eq!(reorder_err.code, 4400);
    assert!(crypto.is_failed());
    assert_eq!(crypto.open(&frame0).unwrap_err().code, 4400);

    // Tampered ciphertext tag fails and wipes.
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let mut bad = frame0.clone();
    *bad.last_mut().unwrap() ^= 0xff;
    assert_eq!(crypto.open(&bad).unwrap_err().code, 4400);
    assert!(crypto.is_failed());

    // Truncated frame (< 24 bytes) fails with 4400.
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    assert_eq!(crypto.open(&[0u8; 23]).unwrap_err().code, 4400);
    assert!(crypto.is_failed());

    // Oversized incoming frame (> 1 MiB) fails with 1009 message_too_big.
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let huge = vec![0u8; 1_048_577];
    let err = crypto.open(&huge).unwrap_err();
    assert_eq!(err.code, 1009);
    assert_eq!(err.reason, "message_too_big");
    assert!(crypto.is_failed());

    // Oversized outgoing plaintext (> 1_048_552) is refused WITHOUT ending the session (§9.4).
    let (mut crypto, _) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        computer_id,
        access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let too_big = vec![0u8; MAX_DEVICE_PLAINTEXT_BYTES + 1];
    assert_eq!(
        crypto.seal(&too_big).unwrap_err(),
        DeviceError::MessageTooLarge
    );
    assert!(!crypto.is_failed());
    assert!(crypto.seal(b"still open").is_ok());
}

// ---------------------------------------------------------------------------
// 3. Whole session through FakeService (redeem -> pass -> relay -> Message 0 -> JSON both ways)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_session_through_fake_service_exchanges_json_both_ways_and_deletes_device() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, mut sessions) = Link::start(cfg.clone(), computer_link.clone(), computer_keys, pins);
    wait_online(&link).await;

    // 1. Computer creates a pairing code; device redeems it over HTTP.
    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Work Laptop", &device_keys)
        .await
        .unwrap();
    assert_eq!(device_link.computer_id, computer_link.computer_id);
    assert_eq!(device_link.computer_name, "Home Desk");
    assert_eq!(
        device_link.computer_public_key,
        service.computer_public_key()
    );
    assert!(device_link.credential.starts_with("zhd_"));

    let status = pairing_status(&cfg, &computer_link, &code.id)
        .await
        .unwrap();
    assert_eq!(status.status, PairingOutcome::Redeemed);
    assert_eq!(status.device.unwrap().id, device_link.device_id);

    // 2. Device opens the relay socket and sends Message 0.
    let channel = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .unwrap();
    let mut computer_session = tokio::time::timeout(Duration::from_secs(5), sessions.recv())
        .await
        .unwrap()
        .expect("computer received authenticated session");
    assert_eq!(computer_session.device_id, device_link.device_id);

    // 3. Oversized outgoing plaintext is refused without ending the channel (§9.4).
    assert_eq!(
        channel
            .send(vec![0u8; MAX_DEVICE_PLAINTEXT_BYTES + 1])
            .await
            .unwrap_err(),
        DeviceError::MessageTooLarge
    );

    // 4. Bidirectional JSON messages (also exercising split()).
    let (sender, mut receiver) = channel.split();
    let req = json!({"id": "1", "method": "companies.list", "params": {}}).to_string();
    sender.send(req.as_bytes().to_vec()).await.unwrap();

    let received_by_computer =
        tokio::time::timeout(Duration::from_secs(5), computer_session.incoming.recv())
            .await
            .unwrap()
            .expect("computer received request");
    assert_eq!(String::from_utf8(received_by_computer).unwrap(), req);

    let reply = json!({"id": "1", "ok": true, "result": {"companies": []}}).to_string();
    computer_session
        .outgoing
        .send(reply.as_bytes().to_vec())
        .await
        .unwrap();

    let received_by_device = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .expect("device received reply");
    assert_eq!(String::from_utf8(received_by_device).unwrap(), reply);

    // Second round-trip to verify sequence numbers advance in both directions.
    let req2 = json!({"id": "2", "method": "tasks.list", "params": {}}).to_string();
    sender.send(req2.as_bytes().to_vec()).await.unwrap();
    let got2 = tokio::time::timeout(Duration::from_secs(5), computer_session.incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(String::from_utf8(got2).unwrap(), req2);

    let event = json!({"event": "task.updated", "seq": 1}).to_string();
    computer_session
        .outgoing
        .send(event.as_bytes().to_vec())
        .await
        .unwrap();
    let got_event = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(String::from_utf8(got_event).unwrap(), event);

    // 4. Device deletes itself via DELETE /v1/devices/me: live socket closes 4004, pass fails 401.
    delete_paired_device_self(&cfg, &device_link).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(closed.code, 4004);
    assert_eq!(closed.reason, "device_removed");
    assert!(!service.device_ids().contains(&device_link.device_id));

    assert_eq!(
        fetch_access_pass(&cfg, &device_link).await.unwrap_err(),
        LinkError::Unlinked
    );
    // Deleting an already-removed device is idempotent.
    delete_paired_device_self(&cfg, &device_link).await.unwrap();

    link.shutdown().await;
}

// ---------------------------------------------------------------------------
// 4. Refusals: pin mismatch, refused device, unlinked computer, limits, bad codes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pin_mismatch_and_invalid_computer_key_fail_before_opening_socket() {
    let service = FakeService::start().await;
    let (cfg, computer_link, _computer_keys) = link_computer(&service).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Laptop", &device_keys)
        .await
        .unwrap();

    // Substitute another valid P-256 public key in the access-pass response.
    let rogue_computer_keys = generate_computer_keys();
    service.set_override_access_pass_computer_key(Some(rogue_computer_keys.public_key.clone()));
    let err = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .err()
        .expect("pin mismatch must fail");
    assert_eq!(
        err,
        DeviceError::Closed(CloseFrame {
            code: 4400,
            reason: "computer_key_mismatch".into(),
        })
    );
    assert_eq!(
        service.device_frame_count(),
        0,
        "no relay frame may be sent"
    );

    // Return invalid P-256 bytes in the access-pass response.
    service.set_override_access_pass_computer_key(Some(vec![4u8; 65]));
    let err = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .err()
        .expect("invalid computer key must fail");
    assert_eq!(
        err,
        DeviceError::Closed(CloseFrame {
            code: 4400,
            reason: "invalid_computer_key".into(),
        })
    );
    assert_eq!(service.device_frame_count(), 0);
}

#[tokio::test]
async fn refused_device_receives_4401_device_refused() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, _sessions) = Link::start(
        cfg.clone(),
        computer_link.clone(),
        computer_keys,
        pins.clone(),
    );
    wait_online(&link).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Refused Laptop", &device_keys)
        .await
        .unwrap();

    pins.refuse(&device_link.device_id);

    let mut channel = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(5), channel.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(closed.code, 4401);
    assert_eq!(closed.reason, DEVICE_REFUSED);

    link.shutdown().await;
}

#[tokio::test]
async fn unlinked_computer_closes_live_channel_4003_and_rejects_new_passes() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, mut sessions) = Link::start(cfg.clone(), computer_link.clone(), computer_keys, pins);
    wait_online(&link).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Laptop", &device_keys)
        .await
        .unwrap();

    let mut channel = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .unwrap();
    let _session = tokio::time::timeout(Duration::from_secs(5), sessions.recv())
        .await
        .unwrap()
        .unwrap();

    service.unlink();

    let closed = tokio::time::timeout(Duration::from_secs(5), channel.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(closed.code, 4003);
    assert_eq!(closed.reason, "computer_unlinked");

    assert_eq!(
        fetch_access_pass(&cfg, &device_link).await.unwrap_err(),
        LinkError::Unlinked
    );
    assert!(matches!(
        DeviceChannel::connect(&cfg, &device_link, &device_keys).await,
        Err(DeviceError::Link(LinkError::Unlinked))
    ));
    // A pairing code issued for an unlinked computer is rejected with invalid_pairing_code.
    let other_keys = generate_device_keys();
    assert_eq!(
        redeem_pairing_code(&cfg, &code.code, "Late Laptop", &other_keys)
            .await
            .unwrap_err(),
        LinkError::Refused("invalid_pairing_code".into())
    );

    link.shutdown().await;
}

#[tokio::test]
async fn offline_computer_closes_device_channel_with_4002() {
    let service = FakeService::start().await;
    let (cfg, computer_link, _computer_keys) = link_computer(&service).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Laptop", &device_keys)
        .await
        .unwrap();

    // No Link::start -> computer is offline.
    match DeviceChannel::connect(&cfg, &device_link, &device_keys).await {
        Ok(mut channel) => {
            let closed = tokio::time::timeout(Duration::from_secs(5), channel.recv())
                .await
                .unwrap()
                .unwrap_err();
            assert_eq!(closed.code, 4002);
            assert_eq!(closed.reason, "computer_offline");
        }
        Err(DeviceError::Closed(closed)) => {
            assert_eq!(closed.code, 4002);
            assert_eq!(closed.reason, "computer_offline");
        }
        Err(other) => panic!("unexpected error for offline computer: {other:?}"),
    }
}

#[tokio::test]
async fn too_many_paired_devices_and_expired_or_used_codes_are_refused() {
    let service = FakeService::start().await;
    let (cfg, computer_link, _computer_keys) = link_computer(&service).await;
    service.set_max_paired_devices(1);

    // Pair the first device up to the cap.
    let code1 = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let keys1 = generate_device_keys();
    let link1 = redeem_pairing_code(&cfg, &code1.code, "First", &keys1)
        .await
        .unwrap();

    // Used code returns invalid_pairing_code.
    let keys_dup = generate_device_keys();
    assert_eq!(
        redeem_pairing_code(&cfg, &code1.code, "Second", &keys_dup)
            .await
            .unwrap_err(),
        LinkError::Refused("invalid_pairing_code".into())
    );

    // Expired code returns invalid_pairing_code.
    let code_exp = create_pairing_code(&cfg, &computer_link).await.unwrap();
    service.expire_pairing_code();
    assert_eq!(
        redeem_pairing_code(&cfg, &code_exp.code, "Late", &keys_dup)
            .await
            .unwrap_err(),
        LinkError::Refused("invalid_pairing_code".into())
    );

    // Wrong code returns invalid_pairing_code.
    assert_eq!(
        redeem_pairing_code(&cfg, &made_up_code(), "Wrong", &keys_dup)
            .await
            .unwrap_err(),
        LinkError::Refused("invalid_pairing_code".into())
    );

    // Full computer returns too_many_paired_devices and does NOT burn the code.
    let code2 = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let keys2 = generate_device_keys();
    assert_eq!(
        redeem_pairing_code(&cfg, &code2.code, "Second", &keys2)
            .await
            .unwrap_err(),
        LinkError::Refused("too_many_paired_devices".into())
    );

    // Removing the first device frees the slot; the same code2 now works!
    assert!(
        remove_paired_device(&cfg, &computer_link, &link1.device_id)
            .await
            .unwrap()
    );
    let link2 = redeem_pairing_code(&cfg, &code2.code, "Second", &keys2)
        .await
        .unwrap();
    assert_eq!(link2.computer_id, computer_link.computer_id);
}

// ---------------------------------------------------------------------------
// 5. Wire-level DeviceChannel refusals (replay, reorder, ping/pong, bad text, oversized)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn device_channel_ends_on_replayed_or_reordered_wire_frames_and_answers_ping() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../connect/protocol/vectors/device-session.json"
    ))
    .unwrap();
    let computer_id = v["computer_id"].as_str().unwrap().to_owned();
    let computer_pub = hex_bytes(v["computer_public_key_hex"].as_str().unwrap());
    let device_keys = DeviceKeys::from_raw(
        hex_bytes(v["device_private_key_hex"].as_str().unwrap()),
        hex_bytes(v["device_public_key_hex"].as_str().unwrap()),
    )
    .unwrap();
    let ephemeral_ikm = hex_bytes(v["ephemeral_ikm_hex"].as_str().unwrap());
    let access_pass = v["access_pass"].as_str().unwrap().to_owned();
    let msgs = v["computer_to_device_messages"].as_array().unwrap();
    let frame0 = hex_bytes(msgs[0]["wire_frame_hex"].as_str().unwrap());
    let frame0_pt = msgs[0]["plaintext_utf8"].as_str().unwrap().to_owned();

    // Case A: valid seq 0, then ping -> pong, then replayed seq 0 -> 4400 decryption_failed.
    let (got_pong_tx, got_pong_rx) = oneshot::channel::<bool>();
    let (wire_close_tx, wire_close_rx) = oneshot::channel::<Option<(u16, String)>>();
    let got_pong_tx = Arc::new(Mutex::new(Some(got_pong_tx)));
    let wire_close_tx = Arc::new(Mutex::new(Some(wire_close_tx)));
    let f0 = frame0.clone();
    let app = Router::new().route(
        "/ws",
        get(move |ws: WebSocketUpgrade| {
            let f0 = f0.clone();
            let got_pong_tx = got_pong_tx.clone();
            let wire_close_tx = wire_close_tx.clone();
            async move {
                ws.on_upgrade(move |mut socket| async move {
                    // Read Message 0.
                    let _ = socket.next().await;
                    // Send valid seq 0.
                    let _ = socket.send(WsMessage::Binary(f0.clone().into())).await;
                    // Send keepalive ping and expect pong.
                    let _ = socket.send(WsMessage::Text("ping".into())).await;
                    let pong_ok =
                        matches!(socket.next().await, Some(Ok(WsMessage::Text(t))) if t == "pong");
                    if let Some(tx) = got_pong_tx.lock().unwrap().take() {
                        let _ = tx.send(pong_ok);
                    }
                    // Replay seq 0!
                    let _ = socket.send(WsMessage::Binary(f0.into())).await;
                    let close = match socket.next().await {
                        Some(Ok(WsMessage::Close(Some(WsCloseFrame { code, reason })))) => {
                            Some((code, reason.to_string()))
                        }
                        _ => None,
                    };
                    if let Some(tx) = wire_close_tx.lock().unwrap().take() {
                        let _ = tx.send(close);
                    }
                })
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (crypto, handshake) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        &computer_id,
        &access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let ws_url = Url::parse(&format!("ws://{addr}/ws")).unwrap();
    let mut channel = DeviceChannel::connect_raw_ws(
        ws_url,
        None,
        crypto,
        handshake,
        DevicePacer::default(),
        Duration::from_secs(5),
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let first = channel.recv().await.unwrap();
    assert_eq!(String::from_utf8(first).unwrap(), frame0_pt);
    assert!(got_pong_rx.await.unwrap(), "device must reply pong to ping");

    let closed = channel.recv().await.unwrap_err();
    assert_eq!(closed.code, 4400);
    assert_eq!(closed.reason, "decryption_failed");
    assert_eq!(
        wire_close_rx.await.unwrap(),
        Some((4400, "decryption_failed".into()))
    );
    assert!(channel.send(b"after-replay".to_vec()).await.is_err());

    server.abort();

    // Case B: reordered seq 1 before seq 0 -> 4400 decryption_failed on both local and wire.
    let frame1 = hex_bytes(msgs[1]["wire_frame_hex"].as_str().unwrap());
    let (wire_close_tx, wire_close_rx) = oneshot::channel::<Option<(u16, String)>>();
    let wire_close_tx = Arc::new(Mutex::new(Some(wire_close_tx)));
    let app = Router::new().route(
        "/ws",
        get(move |ws: WebSocketUpgrade| {
            let f1 = frame1.clone();
            let wire_close_tx = wire_close_tx.clone();
            async move {
                ws.on_upgrade(move |mut socket| async move {
                    let _ = socket.next().await; // Message 0
                    let _ = socket.send(WsMessage::Binary(f1.into())).await;
                    let close = match socket.next().await {
                        Some(Ok(WsMessage::Close(Some(WsCloseFrame { code, reason })))) => {
                            Some((code, reason.to_string()))
                        }
                        _ => None,
                    };
                    if let Some(tx) = wire_close_tx.lock().unwrap().take() {
                        let _ = tx.send(close);
                    }
                })
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (crypto, handshake) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        &computer_id,
        &access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let ws_url = Url::parse(&format!("ws://{addr}/ws")).unwrap();
    let mut channel = DeviceChannel::connect_raw_ws(
        ws_url,
        None,
        crypto,
        handshake,
        DevicePacer::default(),
        Duration::from_secs(5),
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let closed = channel.recv().await.unwrap_err();
    assert_eq!(closed.code, 4400);
    assert_eq!(closed.reason, "decryption_failed");
    assert_eq!(
        wire_close_rx.await.unwrap(),
        Some((4400, "decryption_failed".into()))
    );
    server.abort();

    // Case C (§9.6): frames arriving before a peer close are delivered in order first.
    let f0_c = frame0.clone();
    let app = Router::new().route(
        "/ws",
        get(move |ws: WebSocketUpgrade| {
            let f0_c = f0_c.clone();
            async move {
                ws.on_upgrade(move |mut socket| async move {
                    let _ = socket.next().await; // Message 0
                    let _ = socket.send(WsMessage::Binary(f0_c.into())).await;
                    let _ = socket
                        .send(WsMessage::Close(Some(WsCloseFrame {
                            code: 1000,
                            reason: "normal_closure".into(),
                        })))
                        .await;
                })
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (crypto, handshake) = DeviceCrypto::start_handshake_deterministic(
        &device_keys,
        &computer_pub,
        &computer_id,
        &access_pass,
        &ephemeral_ikm,
    )
    .unwrap();
    let ws_url = Url::parse(&format!("ws://{addr}/ws")).unwrap();
    let mut channel = DeviceChannel::connect_raw_ws(
        ws_url,
        None,
        crypto,
        handshake,
        DevicePacer::default(),
        Duration::from_secs(5),
        Duration::from_secs(5),
    )
    .await
    .unwrap();

    let delivered = channel.recv().await.unwrap();
    assert_eq!(String::from_utf8(delivered).unwrap(), frame0_pt);
    let closed = channel.recv().await.unwrap_err();
    assert_eq!(closed.code, 1000);
    assert_eq!(closed.reason, "normal_closure");
    server.abort();
}

#[tokio::test]
async fn device_channel_reports_1003_for_unexpected_text_and_1009_for_oversized_frame() {
    let computer_keys = generate_computer_keys();
    let device_keys = generate_device_keys();

    for (send_msg, expected_report_code, expected_reason) in [
        (
            WsMessage::Text("not-a-ping".into()),
            1003u16,
            "unsupported_data",
        ),
        (
            WsMessage::Binary(vec![0u8; 1_048_577].into()),
            1009u16,
            "message_too_big",
        ),
    ] {
        let (wire_close_tx, wire_close_rx) = oneshot::channel::<Option<(u16, String)>>();
        let wire_close_tx = Arc::new(Mutex::new(Some(wire_close_tx)));
        let msg = send_msg.clone();
        let app = Router::new().route(
            "/ws",
            get(move |ws: WebSocketUpgrade| {
                let msg = msg.clone();
                let wire_close_tx = wire_close_tx.clone();
                async move {
                    ws.max_message_size(2 * 1024 * 1024)
                        .on_upgrade(move |mut socket| async move {
                            let _ = socket.next().await; // Message 0
                            let _ = socket.send(msg).await;
                            let close = match socket.next().await {
                                Some(Ok(WsMessage::Close(Some(WsCloseFrame { code, reason })))) => {
                                    Some((code, reason.to_string()))
                                }
                                _ => None,
                            };
                            if let Some(tx) = wire_close_tx.lock().unwrap().take() {
                                let _ = tx.send(close);
                            }
                        })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let (crypto, handshake) = DeviceCrypto::start_handshake(
            &device_keys,
            &computer_keys.public_key,
            "comp-1",
            &made_up_token(),
        )
        .unwrap();
        let ws_url = Url::parse(&format!("ws://{addr}/ws")).unwrap();
        let mut channel = DeviceChannel::connect_raw_ws(
            ws_url,
            None,
            crypto,
            handshake,
            DevicePacer::default(),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        let err = channel.recv().await.unwrap_err();
        assert_eq!(err.code, expected_report_code);
        assert_eq!(err.reason, expected_reason);
        // PROTOCOL.md §9.5: 1003 and 1009 go on the wire as 4400 with the documented reason.
        assert_eq!(
            wire_close_rx.await.unwrap(),
            Some((4400, expected_reason.into()))
        );
        server.abort();
    }
}

// ---------------------------------------------------------------------------
// 6. A full inbox must not stall close (64-slot queue; the 65th frame blocks)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn close_finishes_when_sixty_five_frames_are_unread() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, mut sessions) = Link::start(cfg.clone(), computer_link.clone(), computer_keys, pins);
    wait_online(&link).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Inbox Laptop", &device_keys)
        .await
        .unwrap();

    let channel = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .unwrap();
    let mut computer_session = tokio::time::timeout(Duration::from_secs(5), sessions.recv())
        .await
        .unwrap()
        .expect("computer received the session");

    // 64 unread plaintexts fill the inbox. One more sits unread on the socket.
    // Close used to wait on the task while the task waited on the inbox, and
    // send waited on the same stuck task.
    for i in 0..65 {
        tokio::time::timeout(
            Duration::from_secs(2),
            computer_session
                .outgoing
                .send(format!("unread-{i}").into_bytes()),
        )
        .await
        .expect("computer enqueue")
        .expect("computer outgoing open");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    tokio::time::timeout(Duration::from_secs(2), channel.send(b"still-open".to_vec()))
        .await
        .expect("send must finish while 65 frames are unread")
        .expect("channel open");
    let echoed = tokio::time::timeout(Duration::from_secs(2), computer_session.incoming.recv())
        .await
        .expect("computer read the device frame")
        .expect("frame delivered");
    assert_eq!(echoed, b"still-open");

    tokio::time::timeout(Duration::from_secs(2), channel.close())
        .await
        .expect("close must finish while 65 frames are unread");

    link.shutdown().await;
}

#[tokio::test]
async fn send_finishes_while_incoming_frames_keep_arriving() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, mut sessions) = Link::start(cfg.clone(), computer_link.clone(), computer_keys, pins);
    wait_online(&link).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Flood Laptop", &device_keys)
        .await
        .unwrap();

    let channel = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .unwrap();
    let computer_session = tokio::time::timeout(Duration::from_secs(5), sessions.recv())
        .await
        .unwrap()
        .expect("computer received the session");
    let mut incoming = computer_session.incoming;
    let outgoing = computer_session.outgoing;

    let (sender, mut receiver) = channel.split();
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(AtomicUsize::new(0));
    let stop_drain = Arc::clone(&stop);
    let seen_drain = Arc::clone(&seen);
    let drain = tokio::spawn(async move {
        while !stop_drain.load(Ordering::Relaxed) {
            match tokio::time::timeout(Duration::from_millis(50), receiver.recv()).await {
                Ok(Ok(_)) => {
                    seen_drain.fetch_add(1, Ordering::Relaxed);
                }
                Ok(Err(_)) => break,
                Err(_) => {}
            }
        }
    });
    let stop_flood = Arc::clone(&stop);
    let flood = tokio::spawn(async move {
        let mut i = 0u32;
        while !stop_flood.load(Ordering::Relaxed) {
            if outgoing
                .send(format!("flood-{i}").into_bytes())
                .await
                .is_err()
            {
                break;
            }
            i += 1;
        }
    });

    let started = tokio::time::Instant::now();
    while seen.load(Ordering::Relaxed) == 0 {
        if started.elapsed() > Duration::from_secs(2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        seen.load(Ordering::Relaxed) > 0,
        "computer frames should be arriving before the device sends"
    );

    tokio::time::timeout(
        Duration::from_secs(2),
        sender.send(b"during-flood".to_vec()),
    )
    .await
    .expect("send must finish while frames keep arriving")
    .expect("channel open");
    let echoed = tokio::time::timeout(Duration::from_secs(2), incoming.recv())
        .await
        .expect("computer read the device frame")
        .expect("frame delivered");
    assert_eq!(echoed, b"during-flood");

    stop.store(true, Ordering::Relaxed);
    sender.close();
    flood.abort();
    drain.abort();
    link.shutdown().await;
}

// ---------------------------------------------------------------------------
// 7. Frame pacing (§6.5)
// ---------------------------------------------------------------------------

#[test]
fn frame_pacer_enforces_59_frames_per_10s_including_message_0() {
    let mut pacer = DevicePacer::default();
    let start = tokio::time::Instant::now();
    // Message 0 counts as frame 1.
    pacer.record_at(start);
    for _ in 1..DEVICE_PACE_LIMIT {
        assert_eq!(
            pacer.next_allowed(start),
            None,
            "first 59 frames (including Message 0) send immediately"
        );
        pacer.record_at(start);
    }

    // The 60th frame must wait until the 10-second window moves past Message 0.
    assert_eq!(
        pacer.next_allowed(start),
        Some(start + DEVICE_PACE_WINDOW),
        "60th frame must wait for the 10s pacing window"
    );
    assert_eq!(
        pacer.next_allowed(start + DEVICE_PACE_WINDOW - Duration::from_millis(1)),
        Some(start + DEVICE_PACE_WINDOW)
    );
    assert_eq!(
        pacer.next_allowed(start + DEVICE_PACE_WINDOW),
        None,
        "room opens once the 10s window elapses"
    );
}

#[tokio::test]
async fn device_channel_paces_outbound_frames_including_message_0() {
    let service = FakeService::start().await;
    let (cfg, computer_link, computer_keys) = link_computer(&service).await;
    let pins = Arc::new(TestPins::default());
    let (link, mut sessions) = Link::start(cfg.clone(), computer_link.clone(), computer_keys, pins);
    wait_online(&link).await;

    let code = create_pairing_code(&cfg, &computer_link).await.unwrap();
    let device_keys = generate_device_keys();
    let device_link = redeem_pairing_code(&cfg, &code.code, "Paced Laptop", &device_keys)
        .await
        .unwrap();

    // Limit to 3 frames per 150ms (Message 0 + 2 data frames immediately, 3rd data frame waits).
    let pacer = DevicePacer::new(3, Duration::from_millis(150));
    let channel = DeviceChannel::connect_with_pacer(&cfg, &device_link, &device_keys, pacer)
        .await
        .unwrap();
    // Message 0 was just counted. Start here, before the computer session is
    // observed: that wait sits inside the pacing window and grows under load.
    let start = tokio::time::Instant::now();
    channel.send(b"msg-1".to_vec()).await.unwrap();
    channel.send(b"msg-2".to_vec()).await.unwrap();
    channel.send(b"msg-3".to_vec()).await.unwrap();
    let elapsed = start.elapsed();
    let mut session = tokio::time::timeout(Duration::from_secs(5), sessions.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        elapsed >= Duration::from_millis(120),
        "4th frame (including Message 0) should be paced, elapsed={elapsed:?}"
    );

    for expected in [b"msg-1", b"msg-2", b"msg-3"] {
        let got = tokio::time::timeout(Duration::from_secs(5), session.incoming.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, expected);
    }

    channel.close().await;
    link.shutdown().await;
}

// ---------------------------------------------------------------------------
// 8. Secrets never appear in Debug output or error messages
// ---------------------------------------------------------------------------

#[tokio::test]
async fn no_key_code_credential_or_pass_in_debug_or_errors() {
    let device_keys = generate_device_keys();
    let priv_hex = hex::encode(device_keys.private_key_bytes());
    let pub_hex = hex::encode(&device_keys.public_key);
    let priv_b64 = URL_SAFE_NO_PAD.encode(device_keys.private_key_bytes());
    let pub_b64 = URL_SAFE_NO_PAD.encode(&device_keys.public_key);

    let keys_dbg = format!("{device_keys:?}");
    assert!(!keys_dbg.contains(&priv_hex));
    assert!(!keys_dbg.contains(&pub_hex));
    assert!(!keys_dbg.contains(&priv_b64));
    assert!(!keys_dbg.contains(&pub_b64));
    assert!(keys_dbg.contains("[REDACTED]"));

    // Serialize/Deserialize round-trip for DeviceKeys and DeviceLink.
    let serialized_keys = serde_json::to_string(&device_keys).unwrap();
    let deserialized_keys: DeviceKeys = serde_json::from_str(&serialized_keys).unwrap();
    assert_eq!(deserialized_keys.public_key, device_keys.public_key);
    assert_eq!(
        deserialized_keys.private_key_bytes(),
        device_keys.private_key_bytes()
    );

    let computer_keys = generate_computer_keys();
    let cred = made_up_credential();
    let device_link = DeviceLink {
        device_id: "dev-1".into(),
        computer_id: "comp-1".into(),
        computer_name: "Desk".into(),
        computer_public_key: computer_keys.public_key.clone(),
        credential: cred.clone(),
    };
    let link_dbg = format!("{device_link:?}");
    assert!(!link_dbg.contains(&cred));
    assert!(!link_dbg.contains(&hex::encode(&computer_keys.public_key)));
    assert!(!link_dbg.contains(&URL_SAFE_NO_PAD.encode(&computer_keys.public_key)));

    let serialized_link = serde_json::to_string(&device_link).unwrap();
    let deserialized_link: DeviceLink = serde_json::from_str(&serialized_link).unwrap();
    assert_eq!(deserialized_link.credential, cred);
    assert_eq!(
        deserialized_link.computer_public_key,
        computer_keys.public_key
    );

    // Test errors do not leak pairing codes, credentials, or keys.
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let secret_code = made_up_code();
    let err = redeem_pairing_code(&cfg, &secret_code, "Laptop", &device_keys)
        .await
        .unwrap_err();
    let err_text = format!("{err} {err:?}");
    assert!(!err_text.contains(&secret_code));
    assert!(!err_text.contains(&priv_hex));

    let pass_err = fetch_access_pass(&cfg, &device_link).await.unwrap_err();
    let pass_err_text = format!("{pass_err} {pass_err:?}");
    assert!(!pass_err_text.contains(&cred));

    let chan_err = DeviceChannel::connect(&cfg, &device_link, &device_keys)
        .await
        .err()
        .unwrap();
    let chan_err_text = format!("{chan_err} {chan_err:?}");
    assert!(!chan_err_text.contains(&cred));
    assert!(!chan_err_text.contains(&priv_hex));

    // Also verify AccessPass Debug redacts token and computer_public_key.
    let (cfg2, computer_link, _) = link_computer(&service).await;
    let live_code = create_pairing_code(&cfg2, &computer_link).await.unwrap();
    let live_link = redeem_pairing_code(&cfg2, &live_code.code, "Laptop", &device_keys)
        .await
        .unwrap();
    let pass = fetch_access_pass(&cfg2, &live_link).await.unwrap();
    let pass_dbg = format!("{pass:?}");
    assert!(!pass_dbg.contains(&pass.token));
    assert!(!pass_dbg.contains(&URL_SAFE_NO_PAD.encode(&pass.computer_public_key)));
    assert!(pass_dbg.contains("[REDACTED]"));
}
