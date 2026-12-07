use super::*;
use crate::{
    crypto::{Jwk, PendingSecureChannel, SecureChannel, key_from_ikm, parse_jwks_document},
    http::MAX_HTTP_RESPONSE_BYTES,
    relay::{
        MAX_CONCURRENT_CONNECTIONS, MAX_DEVICE_ID_BYTES, backoff_delay_with_rng, read_status,
        set_status,
    },
};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use axum::extract::ws::{
    CloseFrame as AxumCloseFrame, Message as AxumWsMessage, WebSocket, WebSocketUpgrade,
};
use axum::{
    Json, Router,
    extract::{OriginalUri, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{delete, get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hpke::{
    Deserializable, OpModeS, Serializable,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, Kem},
    setup_sender,
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use rand::{SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use zeroize::Zeroize;

type HpkeSender = hpke::aead::AeadCtxS<AesGcm256, HkdfSha256, DhP256HkdfSha256>;

fn vector(path: &str) -> Value {
    serde_json::from_str(match path {
        "keys" => include_str!("../../../connect/protocol/vectors/key-generation.json"),
        "device" => include_str!("../../../connect/protocol/vectors/device-session.json"),
        "hook" => include_str!("../../../connect/protocol/vectors/hook-delivery.json"),
        _ => include_str!("../../../connect/protocol/vectors/session-roundtrip.json"),
    })
    .unwrap()
}

fn hexbytes(s: &str) -> Vec<u8> {
    hex::decode(s).unwrap()
}

fn compact(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).unwrap())
}

fn signed_token(header: Value, claims: Value, key: &SigningKey) -> String {
    let input = format!("{}.{}", compact(&header), compact(&claims));
    let signature: Signature = key.sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

fn unique_jti(prefix: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    format!("{prefix}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn computer_id_for_test() -> &'static str {
    "computer-id"
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct TestDeviceClient {
    sender: HpkeSender,
    c2d_key: [u8; 32],
    c2d_nonce: [u8; 12],
    next_d2c_seq: u64,
    expected_c2d_seq: u64,
}

impl TestDeviceClient {
    fn create_handshake(
        computer: &ComputerKeys,
        computer_id: &str,
        sender_ikm: &[u8],
        plaintext: &[u8],
    ) -> (Self, Vec<u8>) {
        let (sk_s, pk_s) = DhP256HkdfSha256::derive_keypair(sender_ikm);
        let pk_r = <DhP256HkdfSha256 as Kem>::PublicKey::from_bytes(&computer.public_key).unwrap();
        let info = format!("zerohead-connect-e2ee-v1:{computer_id}");
        let mut rng = rand::rngs::OsRng;
        let (enc, mut sender) = setup_sender::<AesGcm256, HkdfSha256, DhP256HkdfSha256, _>(
            &OpModeS::Auth((sk_s, pk_s.clone())),
            &pk_r,
            info.as_bytes(),
            &mut rng,
        )
        .unwrap();
        let mut aad = vec![1];
        aad.extend_from_slice(&enc.to_bytes());
        aad.extend_from_slice(&pk_s.to_bytes());
        let ciphertext = sender.seal(plaintext, &aad).unwrap();
        aad.extend_from_slice(&ciphertext);

        let mut c2d_key = [0u8; 32];
        let mut c2d_nonce = [0u8; 12];
        sender
            .export(b"zerohead-connect-e2ee-v1-c2d-key", &mut c2d_key)
            .unwrap();
        sender
            .export(b"zerohead-connect-e2ee-v1-c2d-nonce", &mut c2d_nonce)
            .unwrap();

        (
            Self {
                sender,
                c2d_key,
                c2d_nonce,
                next_d2c_seq: 1,
                expected_c2d_seq: 0,
            },
            aad,
        )
    }

    fn seal_d2c(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let seq = self.next_d2c_seq;
        self.next_d2c_seq += 1;
        let seq_bytes = seq.to_be_bytes();
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 0;
        aad[2..].copy_from_slice(&seq_bytes);
        let ct = self.sender.seal(plaintext, &aad).unwrap();
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq_bytes);
        out.extend_from_slice(&ct);
        out
    }

    fn open_c2d(&mut self, frame: &[u8]) -> Vec<u8> {
        assert!(frame.len() >= 24);
        let seq = u64::from_be_bytes(frame[..8].try_into().unwrap());
        assert_eq!(seq, self.expected_c2d_seq);
        self.expected_c2d_seq += 1;
        let mut nonce = self.c2d_nonce;
        for (i, b) in frame[..8].iter().enumerate() {
            nonce[i + 4] ^= b;
        }
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 1;
        aad[2..].copy_from_slice(&frame[..8]);
        let cipher = Aes256Gcm::new_from_slice(&self.c2d_key).unwrap();
        cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &frame[8..],
                    aad: &aad,
                },
            )
            .unwrap()
    }
}

fn make_handshake(
    computer: &ComputerKeys,
    _device_id: &str,
    sender_ikm: &[u8],
    token: &str,
) -> Vec<u8> {
    let plaintext = serde_json::to_vec(&json!({"access_pass": token})).unwrap();
    make_handshake_plaintext(computer, sender_ikm, &plaintext)
}

fn make_handshake_plaintext(
    computer: &ComputerKeys,
    sender_ikm: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    TestDeviceClient::create_handshake(computer, computer_id_for_test(), sender_ikm, plaintext).1
}

fn make_jwk(signing: &SigningKey, kid: &str) -> Jwk {
    let public = signing.verifying_key().to_encoded_point(false);
    Jwk {
        kty: "EC".into(),
        crv: "P-256".into(),
        kid: kid.into(),
        x: URL_SAFE_NO_PAD.encode(public.x().unwrap()),
        y: URL_SAFE_NO_PAD.encode(public.y().unwrap()),
        alg: Some("ES256".into()),
        use_: Some("sig".into()),
    }
}

fn jwk_json(signing: &SigningKey, kid: &str) -> Value {
    let point = signing.verifying_key().to_encoded_point(false);
    json!({
        "kty": "EC",
        "crv": "P-256",
        "alg": "ES256",
        "use": "sig",
        "kid": kid,
        "x": URL_SAFE_NO_PAD.encode(point.x().unwrap()),
        "y": URL_SAFE_NO_PAD.encode(point.y().unwrap()),
    })
}

#[derive(Default)]
struct MemoryPins(std::sync::Mutex<HashMap<String, Vec<u8>>>);
impl DevicePins for MemoryPins {
    fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn pin(&self, id: &str, key: &[u8]) {
        self.0.lock().unwrap().insert(id.into(), key.into());
    }
    fn is_refused(&self, _: &str) -> bool {
        false
    }
}

async fn fake_me(headers: HeaderMap) -> impl IntoResponse {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        == Some("Bearer credential-secret")
    {
        Json(json!({"computer": {"user_id": "user-id"}})).into_response()
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"code": "unauthenticated"}})),
        )
            .into_response()
    }
}

async fn fake_jwks() -> Json<Value> {
    Json(json!({"keys": []}))
}

// ---------------------------------------------------------------------------
// 1. Vectors (including Minor 1 & Minor 16 wrong sender key fix)
// ---------------------------------------------------------------------------

#[test]
fn deterministic_key_generation_vector_matches() {
    let v = vector("keys");
    for entry in [&v["computer_key"], &v["device_key"]] {
        let (sk, pk) = key_from_ikm(&hexbytes(entry["ikm_hex"].as_str().unwrap()));
        assert_eq!(hex::encode(sk), entry["private_key_hex"].as_str().unwrap());
        assert_eq!(hex::encode(&pk), entry["public_key_hex"].as_str().unwrap());
        assert_eq!(b64(&pk), entry["public_key_base64url"].as_str().unwrap());
        if let Some(expected_hash) = entry["public_key_sha256_base64url"].as_str() {
            assert_eq!(crate::crypto::hash_b64(&pk), expected_hash);
        }
    }
}

/// `hook-delivery.json` was sealed by the Connect service's own code (PROTOCOL.md §12.3).
#[test]
fn committed_hook_vector_opens_with_the_computer_key_and_nothing_else() {
    let v = vector("hook");
    let k = vector("keys");
    let keys = ComputerKeys {
        private_key: hexbytes(k["computer_key"]["private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(k["computer_key"]["public_key_hex"].as_str().unwrap()),
    };
    let computer_id = v["computer_id"].as_str().unwrap();
    let sealed = hexbytes(v["sealed_hex"].as_str().unwrap());
    let opened = crate::crypto::open_hook(&keys, computer_id, &sealed).unwrap();
    assert_eq!(
        opened.received_at_ms,
        v["headers"]["received_at"].as_i64().unwrap()
    );
    assert_eq!(
        opened.webhook_id.as_deref(),
        v["headers"]["webhook_id"].as_str()
    );
    assert_eq!(
        opened.webhook_timestamp.as_deref(),
        v["headers"]["webhook_timestamp"].as_str()
    );
    assert_eq!(
        opened.webhook_signature.as_deref(),
        v["headers"]["webhook_signature"].as_str()
    );
    assert_eq!(
        String::from_utf8(opened.body.clone()).unwrap(),
        v["body_utf8"].as_str().unwrap()
    );

    // Another computer's id, another key, a changed byte, a wrong version: all refused.
    assert!(
        crate::crypto::open_hook(&keys, "01950000-0000-7000-8000-00000000ffff", &sealed).is_err()
    );
    assert!(crate::crypto::open_hook(&generate_computer_keys(), computer_id, &sealed).is_err());
    let mut tampered = sealed.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(crate::crypto::open_hook(&keys, computer_id, &tampered).is_err());
    let mut wrong_version = sealed.clone();
    wrong_version[0] = 2;
    assert!(crate::crypto::open_hook(&keys, computer_id, &wrong_version).is_err());
    assert!(crate::crypto::open_hook(&keys, computer_id, &sealed[..70]).is_err());

    // What the stand-in service seals, the computer opens.
    let resealed = crate::crypto::seal_hook(
        &keys.public_key,
        computer_id,
        &opened.header_for_test(),
        &opened.body,
    )
    .unwrap();
    let again = crate::crypto::open_hook(&keys, computer_id, &resealed).unwrap();
    assert_eq!(again.body, opened.body);
    assert_eq!(again.webhook_id, opened.webhook_id);
}

#[test]
fn committed_session_vectors_match_both_directions_and_wrong_keys_fail() {
    let v = vector("session");
    let computer_id = v["computer_id"].as_str().unwrap();
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(v["computer_public_key_hex"].as_str().unwrap()),
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let opened = SecureChannel::open_handshake(&keys, computer_id, &frame).unwrap();
    assert_eq!(
        hex::encode(&opened.public_key),
        v["device_public_key_hex"].as_str().unwrap()
    );
    assert_eq!(
        opened.device_pub_hash,
        v["device_public_key_sha256_base64url"].as_str().unwrap()
    );
    assert_eq!(
        String::from_utf8(opened.plaintext.to_vec()).unwrap(),
        v["handshake_message_0"]["plaintext_utf8"].as_str().unwrap()
    );
    let mut channel = opened.pending.finish().unwrap();
    for m in v["device_to_computer_messages"].as_array().unwrap() {
        let wire = hexbytes(m["wire_frame_hex"].as_str().unwrap());
        let plaintext = channel.open_device_message(&wire).unwrap();
        assert_eq!(
            String::from_utf8(plaintext).unwrap(),
            m["plaintext_utf8"].as_str().unwrap()
        );
    }
    for m in v["computer_to_device_messages"].as_array().unwrap() {
        let wire = channel
            .seal_computer_message(m["plaintext_utf8"].as_str().unwrap().as_bytes())
            .unwrap();
        assert_eq!(hex::encode(wire), m["wire_frame_hex"].as_str().unwrap());
    }

    // Wrong recipient key fails.
    let mut wrong_recipient = keys.clone();
    wrong_recipient.private_key = hexbytes(v["device_private_key_hex"].as_str().unwrap());
    assert!(SecureChannel::open_handshake(&wrong_recipient, computer_id, &frame).is_err());

    // Wrong sender public key (a different valid P-256 point in header pkS) fails HPKE auth mode.
    let (_, other_valid_pk) = key_from_ikm(&[0x77; 32]);
    let mut wrong_sender_header = frame.clone();
    wrong_sender_header[66..131].copy_from_slice(&other_valid_pk);
    assert!(SecureChannel::open_handshake(&keys, computer_id, &wrong_sender_header).is_err());

    // An attacker sealing with their own valid keypair decrypts (proving possession of pkA),
    // but fails access-pass verification because device_pub_hash does not match pkA.
    let (_, victim_pk) = key_from_ikm(&[0x11; 32]);
    let victim_hash = crate::crypto::hash_b64(&victim_pk);
    let signing = SigningKey::from_bytes((&[0x42u8; 32]).into()).unwrap();
    let jwk = make_jwk(&signing, "kid-vec");
    let now = now_unix_secs();
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid-vec"}),
        json!({
            "iss": "https://connect.example",
            "aud": computer_id,
            "sub": "user",
            "device_id": "device-1",
            "device_pub_hash": victim_hash,
            "scope": "computer:connect",
            "jti": unique_jti("attacker-pass"),
            "iat": now,
            "exp": now + 60,
        }),
        &signing,
    );
    let attacker_pt = serde_json::to_vec(&json!({"access_pass": token})).unwrap();
    let (_, attacker_frame) =
        TestDeviceClient::create_handshake(&keys, computer_id, &[0x99; 32], &attacker_pt);
    let opened_attacker =
        SecureChannel::open_handshake(&keys, computer_id, &attacker_frame).unwrap();
    assert_ne!(opened_attacker.device_pub_hash, victim_hash);
    let verifier = AccessPassVerifier::new();
    assert!(
        verifier
            .verify(
                &token,
                &[jwk],
                &AccessPassBindings {
                    expected_issuer: "https://connect.example",
                    expected_computer_id: computer_id,
                    expected_user_id: "user",
                    expected_device_id: "device-1",
                    expected_device_pub_hash: &opened_attacker.device_pub_hash,
                },
                now,
                0,
            )
            .is_err()
    );
}

/// `device-session.json` was produced by the device library (`connect/device`).
/// The computer must open every frame of it and seal exactly the reply frames
/// the device library is tested against.
#[test]
fn device_library_vector_opens_and_reply_frames_match() {
    let v = vector("device");
    let computer_id = v["computer_id"].as_str().unwrap();
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(v["computer_public_key_hex"].as_str().unwrap()),
    };
    let frame = hexbytes(v["handshake_wire_frame_hex"].as_str().unwrap());
    let opened = SecureChannel::open_handshake(&keys, computer_id, &frame).unwrap();
    assert_eq!(
        hex::encode(&opened.public_key),
        v["device_public_key_hex"].as_str().unwrap()
    );
    assert_eq!(
        opened.device_pub_hash,
        v["device_public_key_sha256_base64url"].as_str().unwrap()
    );
    assert_eq!(
        String::from_utf8(opened.plaintext.to_vec()).unwrap(),
        v["handshake_plaintext_utf8"].as_str().unwrap()
    );
    let payload: crate::relay::HandshakePayload =
        serde_json::from_slice(&opened.plaintext).unwrap();
    assert_eq!(payload.access_pass, v["access_pass"].as_str().unwrap());

    let mut channel = opened.pending.finish().unwrap();
    let device_messages = v["device_to_computer_messages"].as_array().unwrap();
    assert_eq!(device_messages.len(), 2);
    for m in device_messages {
        let wire = hexbytes(m["wire_frame_hex"].as_str().unwrap());
        assert_eq!(
            String::from_utf8(channel.open_device_message(&wire).unwrap()).unwrap(),
            m["plaintext_utf8"].as_str().unwrap()
        );
    }
    let computer_messages = v["computer_to_device_messages"].as_array().unwrap();
    assert_eq!(computer_messages.len(), 3);
    for m in computer_messages {
        let wire = channel
            .seal_computer_message(m["plaintext_utf8"].as_str().unwrap().as_bytes())
            .unwrap();
        assert_eq!(hex::encode(wire), m["wire_frame_hex"].as_str().unwrap());
    }

    // The frame is bound to this computer: another computer id does not open it.
    assert!(SecureChannel::open_handshake(&keys, "another-computer", &frame).is_err());
}

// ---------------------------------------------------------------------------
// 2. Messages: duplicate, gap, reorder, short, oversize, tamper, overflow (Minor 3 + brief gaps)
// ---------------------------------------------------------------------------

fn fresh_vector_channel() -> (SecureChannel, Value) {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(v["computer_public_key_hex"].as_str().unwrap()),
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let opened =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    (opened.pending.finish().unwrap(), v)
}

#[test]
fn sequence_duplicate_gap_reorder_tamper_oversize_and_overflow_wipe_channel() {
    // 1. Duplicate sequence after a successful open wipes channel.
    let (mut channel, v) = fresh_vector_channel();
    let msg1 = hexbytes(
        v["device_to_computer_messages"][0]["wire_frame_hex"]
            .as_str()
            .unwrap(),
    );
    let msg2 = hexbytes(
        v["device_to_computer_messages"][1]["wire_frame_hex"]
            .as_str()
            .unwrap(),
    );
    assert!(channel.open_device_message(&msg1).is_ok());
    assert!(channel.open_device_message(&msg1).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.seal_computer_message(b"after dup").is_err());
    assert!(channel.open_device_message(&msg2).is_err());

    // 2. Gap (seq 1 accepted, then seq 3 skipping seq 2) wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    assert!(channel.open_device_message(&msg1).is_ok());
    let mut seq3 = msg2.clone();
    seq3[7] = 3;
    assert!(channel.open_device_message(&seq3).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.open_device_message(&msg2).is_err());
    assert!(channel.seal_computer_message(b"after gap").is_err());

    // 3. Reorder (seq 2 arriving before seq 1) wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    assert!(channel.open_device_message(&msg2).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.open_device_message(&msg1).is_err());

    // 4. Short incoming frame (< 24 bytes) wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    assert!(channel.open_device_message(&[0u8; 23]).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.seal_computer_message(b"after short").is_err());

    // 5. Oversized incoming frame (> 1_048_576 bytes) wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    let mut oversized_in = vec![0u8; 1_048_577];
    oversized_in[7] = 1;
    assert!(channel.open_device_message(&oversized_in).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.seal_computer_message(b"after oversize in").is_err());

    // 6. Tampered ciphertext/tag wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    let mut tampered = msg1.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(channel.open_device_message(&tampered).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.seal_computer_message(b"after tamper").is_err());

    // 7. Max valid outgoing plaintext (1_048_552 bytes) succeeds; 1_048_553 fails & wipes.
    let (mut channel, _) = fresh_vector_channel();
    let max_sealed = channel
        .seal_computer_message(&vec![0xab; 1_048_552])
        .unwrap();
    assert_eq!(max_sealed.len(), 1_048_576);
    assert!(
        channel
            .seal_computer_message(&vec![0u8; 1_048_553])
            .is_err()
    );
    assert!(channel.is_wiped_for_test());
    assert!(
        channel
            .seal_computer_message(b"after oversize out")
            .is_err()
    );

    // 8. C2D counter overflow at u64::MAX wipes channel.
    let (mut channel, _) = fresh_vector_channel();
    channel.force_sequences_for_test(1, u64::MAX);
    assert!(channel.seal_computer_message(b"at max").is_err());
    assert!(channel.is_wiped_for_test());
    assert!(channel.seal_computer_message(b"retry").is_err());

    // 9. D2C counter overflow at u64::MAX wipes channel even on valid frame.
    let (mut channel, _) = fresh_vector_channel();
    channel.force_sequences_for_test(u64::MAX, 0);
    assert!(channel.open_device_message(&msg1).is_err());
    assert!(channel.is_wiped_for_test());
    assert!(
        channel
            .seal_computer_message(b"after d2c overflow")
            .is_err()
    );
}

#[test]
fn handshake_structure_and_bad_point_fail_closed() {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: vec![],
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    assert!(SecureChannel::open_handshake(&keys, "id", &frame[..146]).is_err());
    let mut bad_version = frame.clone();
    bad_version[0] = 2;
    assert!(SecureChannel::open_handshake(&keys, "id", &bad_version).is_err());
    let mut bad_enc = frame.clone();
    bad_enc[1] = 3;
    assert!(
        SecureChannel::open_handshake(&keys, "01950000-0000-7000-8000-000000000001", &bad_enc)
            .is_err()
    );
    let mut bad_sender = frame.clone();
    bad_sender[66] = 3;
    assert!(
        SecureChannel::open_handshake(&keys, "01950000-0000-7000-8000-000000000001", &bad_sender)
            .is_err()
    );
    let mut invalid_enc_point = frame.clone();
    invalid_enc_point[1..66].fill(0);
    invalid_enc_point[1] = 4;
    assert!(SecureChannel::open_handshake(&keys, "id", &invalid_enc_point).is_err());
    let mut invalid_sender_point = frame;
    invalid_sender_point[66..131].fill(0);
    invalid_sender_point[66] = 4;
    assert!(SecureChannel::open_handshake(&keys, "id", &invalid_sender_point).is_err());
}

// ---------------------------------------------------------------------------
// 3. AccessPassVerifier: all 14 rules, Important 2, Minor 2, Minor 8, Minor 9
// ---------------------------------------------------------------------------

#[test]
fn verifier_enforces_bindings_signature_integer_times_replay_restart_and_skew_clamp() {
    let signing = SigningKey::from_bytes((&[7u8; 32]).into()).unwrap();
    let jwk = make_jwk(&signing, "kid");
    let bindings = AccessPassBindings {
        expected_issuer: "https://connect.example",
        expected_computer_id: "computer",
        expected_user_id: "user",
        expected_device_id: "device",
        expected_device_pub_hash: "1234567890123456789012345678901234567890123",
    };
    let verifier1 = AccessPassVerifier::new();
    let verifier2 = AccessPassVerifier::new();
    let started = AccessPassVerifier::process_started_secs();
    let now = now_unix_secs().max(started);
    let header = json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid"});
    let base_claims = |jti: String| {
        json!({
            "iss": bindings.expected_issuer,
            "aud": bindings.expected_computer_id,
            "sub": bindings.expected_user_id,
            "device_id": bindings.expected_device_id,
            "device_pub_hash": bindings.expected_device_pub_hash,
            "scope": "computer:connect",
            "jti": jti,
            "iat": now,
            "exp": now + 60,
        })
    };

    // Important 2: Process-wide replay cache shared across distinct AccessPassVerifier instances.
    let token = signed_token(
        header.clone(),
        base_claims(unique_jti("shared-replay")),
        &signing,
    );
    verifier1
        .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
        .unwrap();
    assert!(
        verifier1
            .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
            .is_err()
    );
    assert!(
        verifier2
            .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
            .is_err(),
        "second verifier in same process must reject replayed jti"
    );

    // Concurrent race across 8 threads with separate verifiers accepts exactly once.
    let accepted = AtomicUsize::new(0);
    let race_token = signed_token(
        header.clone(),
        base_claims(unique_jti("racing-global")),
        &signing,
    );
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let v = AccessPassVerifier::new();
                if v.verify(&race_token, std::slice::from_ref(&jwk), &bindings, now, 0)
                    .is_ok()
                {
                    accepted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(accepted.load(Ordering::SeqCst), 1);

    // Exact 300-second lifetime is accepted; 301-second lifetime is rejected.
    let mut exact_300 = base_claims(unique_jti("exact-300"));
    exact_300["exp"] = json!(now + 300);
    verifier1
        .verify(
            &signed_token(header.clone(), exact_300, &signing),
            std::slice::from_ref(&jwk),
            &bindings,
            now,
            0,
        )
        .expect("lifetime of exactly 300s must succeed");

    let mut over_300 = base_claims(unique_jti("over-300"));
    over_300["exp"] = json!(now + 301);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), over_300, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0,
            )
            .is_err()
    );

    // Fractional timestamp rejected; integral decimal accepted.
    let mut fractional = base_claims(unique_jti("frac-iat"));
    fractional["iat"] = json!(now as f64 + 0.5);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), fractional, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0,
            )
            .is_err()
    );
    let mut fractional_exp = base_claims(unique_jti("frac-exp"));
    fractional_exp["exp"] = json!(now as f64 + 60.5);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), fractional_exp, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0,
            )
            .is_err()
    );
    let mut integral_floats = base_claims(unique_jti("integral-floats"));
    integral_floats["iat"] = json!(now as f64);
    integral_floats["exp"] = json!((now + 60) as f64);
    verifier1
        .verify(
            &signed_token(header.clone(), integral_floats, &signing),
            std::slice::from_ref(&jwk),
            &bindings,
            now,
            0,
        )
        .expect("integral float spelling satisfies safe-integer check");

    // Minor 8: clock skew is clamped at 30 seconds (u64::MAX cannot bypass time checks).
    let mut expired_31 = base_claims(unique_jti("skew-exp-31"));
    expired_31["iat"] = json!(now);
    expired_31["exp"] = json!(now + 10);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), expired_31, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now + 41,
                u64::MAX,
            )
            .is_err(),
        "u64::MAX skew must be clamped to 30s and reject token expired by 31s"
    );
    let mut future_31 = base_claims(unique_jti("skew-future-31"));
    future_31["iat"] = json!(now + 31);
    future_31["exp"] = json!(now + 91);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), future_31, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                u64::MAX,
            )
            .is_err(),
        "u64::MAX skew must be clamped to 30s and reject token 31s in the future"
    );
    let mut pre_start_31 = base_claims(unique_jti("skew-prestart-31"));
    pre_start_31["iat"] = json!(started.saturating_sub(31));
    pre_start_31["exp"] = json!(now + 60);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), pre_start_31, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                u64::MAX,
            )
            .is_err(),
        "u64::MAX skew must not bypass process-start rule"
    );
    let mut within_skew = base_claims(unique_jti("skew-ok-20"));
    within_skew["iat"] = json!(now + 20);
    within_skew["exp"] = json!(now + 80);
    verifier1
        .verify(
            &signed_token(header.clone(), within_skew, &signing),
            std::slice::from_ref(&jwk),
            &bindings,
            now,
            30,
        )
        .expect("20s within 30s skew is allowed");

    // Incomplete bindings rejected.
    for (issuer, computer, user, device, hash) in [
        (
            "",
            "computer",
            "user",
            "device",
            bindings.expected_device_pub_hash,
        ),
        (
            bindings.expected_issuer,
            "",
            "user",
            "device",
            bindings.expected_device_pub_hash,
        ),
        (
            bindings.expected_issuer,
            "computer",
            "",
            "device",
            bindings.expected_device_pub_hash,
        ),
        (
            bindings.expected_issuer,
            "computer",
            "user",
            "",
            bindings.expected_device_pub_hash,
        ),
        (
            bindings.expected_issuer,
            "computer",
            "user",
            "device",
            "short",
        ),
    ] {
        let incomplete = AccessPassBindings {
            expected_issuer: issuer,
            expected_computer_id: computer,
            expected_user_id: user,
            expected_device_id: device,
            expected_device_pub_hash: hash,
        };
        assert!(
            verifier1
                .verify(&token, std::slice::from_ref(&jwk), &incomplete, now, 0)
                .is_err()
        );
    }

    // Missing claims rejected.
    for field in ["iat", "exp", "jti", "sub", "device_id", "scope"] {
        let mut missing = base_claims(unique_jti("missing"));
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            verifier1
                .verify(
                    &signed_token(header.clone(), missing, &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0,
                )
                .is_err(),
            "missing {field} rejected"
        );
    }

    // Malformed compact tokens & 63-byte signature rejected.
    for malformed in ["", "a.b", "..", "not-a-jws", "e30.e30.A"] {
        assert!(
            verifier1
                .verify(malformed, std::slice::from_ref(&jwk), &bindings, now, 0)
                .is_err()
        );
    }
    let (prefix, _) = token.rsplit_once('.').unwrap();
    let short_sig = format!("{prefix}.{}", URL_SAFE_NO_PAD.encode([0u8; 63]));
    assert!(
        verifier1
            .verify(&short_sig, std::slice::from_ref(&jwk), &bindings, now, 0)
            .is_err()
    );

    // Incompatible JWKs rejected.
    let mut incompatible = jwk.clone();
    incompatible.use_ = Some("enc".into());
    assert!(
        verifier1
            .verify(&token, &[incompatible], &bindings, now, 0)
            .is_err()
    );
    for (field, value) in [("kty", "RSA"), ("crv", "P-384"), ("alg", "RS256")] {
        let mut bad_jwk = jwk.clone();
        match field {
            "kty" => bad_jwk.kty = value.into(),
            "crv" => bad_jwk.crv = value.into(),
            _ => bad_jwk.alg = Some(value.into()),
        }
        assert!(
            verifier1
                .verify(&token, &[bad_jwk], &bindings, now, 0)
                .is_err()
        );
    }

    // Minor 9: JWKS document containing an RSA key (no x/y/crv) plus a valid EC P-256 key succeeds.
    let mixed_jwks = serde_json::to_vec(&json!({
        "keys": [
            {"kty": "RSA", "kid": "rsa-key", "n": "AQAB", "e": "AQAB"},
            {"kty": "oct", "kid": "sym-key", "k": "secret"},
            jwk_json(&signing, "kid"),
        ]
    }))
    .unwrap();
    let parsed_jwks = parse_jwks_document(&mixed_jwks).unwrap();
    assert_eq!(parsed_jwks.len(), 1);
    assert_eq!(parsed_jwks[0].kid, "kid");
    let mixed_token = signed_token(
        header.clone(),
        base_claims(unique_jti("mixed-jwks")),
        &signing,
    );
    verifier1
        .verify(&mixed_token, &parsed_jwks, &bindings, now, 0)
        .unwrap();

    // Also direct Jwk deserialization with missing x/y/crv does not fail.
    let direct_jwks: Vec<Jwk> = serde_json::from_value(json!([
        {"kty": "RSA", "kid": "rsa-key", "n": "AQAB", "e": "AQAB"},
        jwk_json(&signing, "kid"),
    ]))
    .unwrap();
    let direct_token = signed_token(
        header.clone(),
        base_claims(unique_jti("direct-jwks")),
        &signing,
    );
    verifier1
        .verify(&direct_token, &direct_jwks, &bindings, now, 0)
        .unwrap();

    // Header checks: alg=none, alg=HS256, wrong typ, missing typ, missing kid, unknown kid, crit.
    let invalid_headers = [
        json!({"alg":"none","typ":"zerohead-access-pass+jwt","kid":"kid"}),
        json!({"alg":"HS256","typ":"zerohead-access-pass+jwt","kid":"kid"}),
        json!({"alg":"ES256","typ":"JWT","kid":"kid"}),
        json!({"alg":"ES256","kid":"kid"}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt"}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"unknown"}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid","crit":["exp"]}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid","crit":null}),
    ];
    for invalid_header in invalid_headers {
        assert!(
            verifier1
                .verify(
                    &signed_token(invalid_header, base_claims(unique_jti("bad-hdr")), &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0,
                )
                .is_err()
        );
    }

    // Wrong claims & array audience.
    let mut array_aud = base_claims(unique_jti("arr-aud"));
    array_aud["aud"] = json!([bindings.expected_computer_id]);
    assert!(
        verifier1
            .verify(
                &signed_token(header.clone(), array_aud, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0,
            )
            .is_err()
    );
    for (field, value) in [
        ("iss", json!("https://wrong.example")),
        ("aud", json!("other")),
        ("sub", json!("other")),
        ("device_id", json!("other")),
        ("device_pub_hash", json!("bad")),
        ("scope", json!("other")),
        ("exp", json!(now)),
        ("iat", json!(now + 60)),
        ("exp", json!("later")),
        ("jti", json!("")),
    ] {
        let mut invalid = base_claims(unique_jti("bad-claim"));
        invalid[field] = value;
        assert!(
            verifier1
                .verify(
                    &signed_token(header.clone(), invalid, &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0,
                )
                .is_err(),
            "claim {field} should reject"
        );
    }

    // Bad signature rejected.
    let bad_signature = format!(
        "{}.{}",
        token.rsplit_once('.').unwrap().0,
        URL_SAFE_NO_PAD.encode([0u8; 64])
    );
    assert!(
        verifier1
            .verify(
                &bad_signature,
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );

    // Pre-process-start token rejected on any verifier.
    let mut old = base_claims(unique_jti("pre-start"));
    old["iat"] = json!(started.saturating_sub(100));
    old["exp"] = json!(now + 60);
    assert!(
        verifier2
            .verify(
                &signed_token(header, old, &signing),
                &[jwk],
                &bindings,
                now,
                0,
            )
            .is_err()
    );
}

#[test]
fn pending_channel_finish_failure_rolls_back_jti_and_does_not_pin() {
    let signing = SigningKey::from_bytes((&[0x33u8; 32]).into()).unwrap();
    let jwk = make_jwk(&signing, "kid-rollback");
    let verifier = AccessPassVerifier::new();
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());
    let bindings = AccessPassBindings {
        expected_issuer: "https://connect.example",
        expected_computer_id: "computer",
        expected_user_id: "user",
        expected_device_id: "device",
        expected_device_pub_hash: "1234567890123456789012345678901234567890123",
    };
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid-rollback"}),
        json!({
            "iss": bindings.expected_issuer,
            "aud": bindings.expected_computer_id,
            "sub": bindings.expected_user_id,
            "device_id": bindings.expected_device_id,
            "device_pub_hash": bindings.expected_device_pub_hash,
            "scope": "computer:connect",
            "jti": unique_jti("rollback-jti"),
            "iat": now,
            "exp": now + 60,
        }),
        &signing,
    );
    let jti = verifier
        .verify_returning_jti(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
        .unwrap();
    let pins = MemoryPins::default();

    // Simulate PendingSecureChannel::finish() failing: pin is NOT stored and jti is rolled back.
    let pending = PendingSecureChannel::empty_for_test();
    assert!(pending.finish().is_err());
    verifier.rollback_jti(&jti);
    assert!(pins.get("device").is_none());

    // After rollback, the exact token can be verified once.
    verifier
        .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
        .unwrap();
    assert!(
        verifier
            .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// 4. Config validation (Minor 12), Backoff jitter (Minor 4), Status poison (Minor 15)
// ---------------------------------------------------------------------------

#[test]
fn connect_config_validates_scheme_and_returns_result() {
    assert!(ConnectConfig::new("http://127.0.0.1:8787".parse().unwrap()).is_ok());
    assert!(ConnectConfig::new("https://connect.zerohead.example".parse().unwrap()).is_ok());
    assert_eq!(
        ConnectConfig::new("ftp://connect.zerohead.example".parse().unwrap()).unwrap_err(),
        LinkError::InvalidConfiguration
    );
    assert_eq!(
        ConnectConfig::new("data:text/plain,hello".parse().unwrap()).unwrap_err(),
        LinkError::InvalidConfiguration
    );
}

#[test]
fn backoff_delay_grows_exponentially_and_keeps_jitter_inside_60s_cap() {
    let mut rng = StdRng::seed_from_u64(42);
    for (backoff, min_ms, max_ms) in [
        (1, 750, 1_000),
        (2, 1_500, 2_000),
        (4, 3_000, 4_000),
        (8, 6_000, 8_000),
        (16, 12_000, 16_000),
        (32, 24_000, 32_000),
        (60, 45_000, 60_000),
        (120, 45_000, 60_000),
    ] {
        for _ in 0..32 {
            let d = backoff_delay_with_rng(backoff, &mut rng);
            assert!(
                d >= Duration::from_millis(min_ms) && d <= Duration::from_millis(max_ms),
                "backoff {backoff}s produced {d:?}, expected {min_ms}..={max_ms}ms"
            );
        }
    }
    let cap_samples: std::collections::HashSet<u128> = (0..32)
        .map(|_| backoff_delay_with_rng(60, &mut rng).as_millis())
        .collect();
    assert!(
        cap_samples.len() > 5,
        "jitter at the 60s cap must not be clipped to a single constant: {cap_samples:?}"
    );
}

#[test]
fn poisoned_status_mutex_preserves_last_status_instead_of_unlinked() {
    let status = Arc::new(std::sync::Mutex::new(LinkStatus::Online));
    let cloned = status.clone();
    let _ = std::thread::spawn(move || {
        let _guard = cloned.lock().unwrap();
        panic!("intentional poison");
    })
    .join();
    assert!(status.lock().is_err());
    assert_eq!(read_status(&status), LinkStatus::Online);
    set_status(&status, LinkStatus::Connecting);
    assert_eq!(read_status(&status), LinkStatus::Connecting);
}

// ---------------------------------------------------------------------------
// 5. Secrets: Debug redaction, serde visibility, and error non-leakage (Minor 7, Minor 16)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn secret_types_redact_debug_preserve_serde_and_never_leak_in_errors() {
    let login = DeviceLogin {
        device_code: "device-secret-999".into(),
        user_code: "ABCD1234".into(),
        verification_uri: "https://example.com/device".parse().unwrap(),
        verification_uri_complete: "https://example.com/device?user_code=ABCD1234"
            .parse()
            .unwrap(),
        expires_in: 900,
        interval: 5,
        poll_state: super::new_poll_state(),
    };
    let login_debug = format!("{login:?}");
    assert!(!login_debug.contains("device-secret-999"));
    assert!(!login_debug.contains("ABCD1234"));
    let login_json = serde_json::to_string(&login).unwrap();
    assert!(login_json.contains("device-secret-999"));
    assert!(login_json.contains("ABCD1234"));

    let session = AccountSession {
        token: "account-secret-888".into(),
        expires_in: 10,
    };
    assert!(!format!("{session:?}").contains("account-secret-888"));
    assert!(
        serde_json::to_string(&session)
            .unwrap()
            .contains("account-secret-888")
    );

    let keys = generate_computer_keys();
    assert!(!format!("{keys:?}").contains(&b64(keys.private_key_bytes())));
    let keys_json = serde_json::to_string(&keys).unwrap();
    assert!(keys_json.contains("\"private_key\""));

    let link = ComputerLink {
        computer_id: "comp-id".into(),
        user_id: "user-id".into(),
        credential: "zhc_credential-secret-777".into(),
    };
    assert!(!format!("{link:?}").contains("zhc_credential-secret-777"));
    assert!(
        serde_json::to_string(&link)
            .unwrap()
            .contains("zhc_credential-secret-777")
    );

    let push = PushKeys {
        endpoint: "https://push.example/secret-endpoint".parse().unwrap(),
        p256dh: "pubsecret-666".into(),
        auth: "authsecret-555".into(),
    };
    let push_debug = format!("{push:?}");
    assert!(!push_debug.contains("secret-endpoint"));
    assert!(!push_debug.contains("pubsecret-666"));
    assert!(!push_debug.contains("authsecret-555"));
    let push_json = serde_json::to_string(&push).unwrap();
    assert!(push_json.contains("pubsecret-666"));
    assert!(push_json.contains("authsecret-555"));

    // Trigger real errors carrying secrets and verify Display and Debug contain none of them.
    let err_app = Router::new()
        .route(
            "/v1/computers",
            post(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": {"code": "unauthenticated", "message": "bad account-secret-888"}})),
                )
            }),
        )
        .route(
            "/v1/push/send",
            post(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": {"code": "unauthenticated", "message": "bad zhc_credential-secret-777"}})),
                )
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, err_app).await.unwrap() });
    let cfg = ConnectConfig::new(url.parse().unwrap()).unwrap();

    let reg_err = register_computer(&cfg, &session, "pc", &keys)
        .await
        .unwrap_err();
    assert!(!format!("{reg_err}").contains("account-secret-888"));
    assert!(!format!("{reg_err:?}").contains("account-secret-888"));

    let secret = web_push_native::p256::SecretKey::from_slice(&[9u8; 32]).unwrap();
    let valid_push = PushKeys {
        endpoint: "https://updates.push.services.mozilla.com/wpush/v1/test"
            .parse()
            .unwrap(),
        p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_bytes()),
        auth: URL_SAFE_NO_PAD.encode([3u8; 16]),
    };
    let push_err = send_push(
        &cfg,
        &link,
        "dev-1",
        &valid_push,
        b"hi",
        60,
        Urgency::Normal,
    )
    .await
    .unwrap_err();
    assert_eq!(push_err, LinkError::Unlinked);
    assert!(!format!("{push_err}").contains("zhc_credential-secret-777"));
    assert!(!format!("{push_err:?}").contains("zhc_credential-secret-777"));

    let verify_err = AccessPassVerifier::new()
        .verify(
            "secret-pass-token-12345.bad.sig",
            &[],
            &AccessPassBindings {
                expected_issuer: "https://connect.example",
                expected_computer_id: "comp",
                expected_user_id: "user",
                expected_device_id: "dev",
                expected_device_pub_hash: "1234567890123456789012345678901234567890123",
            },
            now_unix_secs(),
            0,
        )
        .unwrap_err();
    assert!(!format!("{verify_err}").contains("secret-pass-token-12345"));
    assert!(!format!("{verify_err:?}").contains("secret-pass-token-12345"));

    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 6. Sign-in, linking, timing, empty token, percent-encoding (Minor 6, Minor 10)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakeHttp {
    polls: Arc<AtomicUsize>,
    mode: &'static str,
    interval: u64,
    captured_unlink_uri: Arc<std::sync::Mutex<Option<String>>>,
}

async fn fake_code(State(state): State<FakeHttp>) -> Json<Value> {
    Json(json!({
        "device_code": state.mode,
        "user_code": "CODE1234",
        "verification_uri": "http://127.0.0.1/device",
        "verification_uri_complete": "http://127.0.0.1/device?user_code=CODE1234",
        "expires_in": 900,
        "interval": state.interval,
    }))
}

async fn fake_token(
    State(state): State<FakeHttp>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(body["client_id"], "zerohead-server");
    assert_eq!(
        body["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );
    let call = state.polls.fetch_add(1, Ordering::SeqCst);
    match state.mode {
        "deny" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "access_denied"})),
        ),
        "expired" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "expired_token"})),
        ),
        "slow" => (StatusCode::BAD_REQUEST, Json(json!({"error": "slow_down"}))),
        "empty_token" => (
            StatusCode::OK,
            Json(json!({"access_token": "", "expires_in": 604800})),
        ),
        "ok" if call == 0 => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "authorization_pending"})),
        ),
        "slow_then_ok" if call == 0 => {
            (StatusCode::BAD_REQUEST, Json(json!({"error": "slow_down"})))
        }
        _ => (
            StatusCode::OK,
            Json(json!({"access_token": "session-secret", "expires_in": 604800})),
        ),
    }
}

async fn fake_register(headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    assert_eq!(
        headers.get("authorization").and_then(|v| v.to_str().ok()),
        Some("Bearer session-secret")
    );
    if body["name"] == "limit" {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": {"code": "plan_limit_exceeded"}})),
        );
    }
    assert_eq!(body["name"], "test computer");
    assert_eq!(body["public_key"].as_str().unwrap().len(), 87);
    (
        StatusCode::CREATED,
        Json(json!({
            "computer": {"id": "computer-id", "user_id": "user-id"},
            "credential": "credential-secret",
        })),
    )
}

async fn fake_unlink(
    State(state): State<FakeHttp>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    assert_eq!(
        headers.get("authorization").and_then(|v| v.to_str().ok()),
        Some("Bearer session-secret")
    );
    *state.captured_unlink_uri.lock().unwrap() = Some(uri.to_string());
    (
        StatusCode::OK,
        Json(json!({"unlinked": true, "computer_id": "computer-id"})),
    )
}

async fn fake_server(
    mode: &'static str,
    interval: u64,
) -> (ConnectConfig, tokio::task::JoinHandle<()>, FakeHttp) {
    let state = FakeHttp {
        polls: Arc::new(AtomicUsize::new(0)),
        mode,
        interval,
        captured_unlink_uri: Arc::new(std::sync::Mutex::new(None)),
    };
    let app = Router::new()
        .route("/api/auth/device/code", post(fake_code))
        .route("/api/auth/device/token", post(fake_token))
        .route("/v1/computers", post(fake_register))
        .route("/v1/computers/{id}", delete(fake_unlink))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        ConnectConfig::new(url.parse().unwrap()).unwrap(),
        task,
        state,
    )
}

#[tokio::test]
async fn device_code_and_link_routes_enforce_first_poll_interval_and_auth() {
    let (cfg, server, state) = fake_server("ok", 1).await;
    let login = start_device_login(&cfg).await.unwrap();
    assert_eq!(login.user_code, "CODE1234");

    // Minor 6: First poll runs immediately without waiting for `interval`.
    let start = tokio::time::Instant::now();
    assert_eq!(
        poll_device_login(&cfg, &login).await.unwrap(),
        LoginPoll::Pending
    );
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "first poll must not sleep for interval; elapsed {:?}",
        start.elapsed()
    );

    // Second poll actually waits for `interval` (1s).
    let before_second = tokio::time::Instant::now();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected approval")
    };
    assert!(
        before_second.elapsed() >= Duration::from_millis(900),
        "second poll must respect interval; elapsed {:?}",
        before_second.elapsed()
    );
    assert_eq!(session.token, "session-secret");

    let keys = generate_computer_keys();
    let link = register_computer(&cfg, &session, "test computer", &keys)
        .await
        .unwrap();
    assert_eq!(link.computer_id, "computer-id");
    assert_eq!(link.user_id, "user-id");
    assert_eq!(
        register_computer(&cfg, &session, "limit", &keys)
            .await
            .unwrap_err(),
        LinkError::PlanLimit
    );
    unlink_computer(&cfg, &session, &link).await.unwrap();
    assert_eq!(
        state.captured_unlink_uri.lock().unwrap().as_deref(),
        Some("/v1/computers/computer-id")
    );
    assert_eq!(state.polls.load(Ordering::SeqCst), 2);
    server.abort();
    let _ = server.await;
}

/// The service answers `slow_down` when two polls reach it less than `interval`
/// apart (it measures from when it handled the previous one). A first poll that
/// is slow to be handled must therefore push the next one back: the wait starts
/// when the answer arrives, not when the request was sent.
#[tokio::test]
async fn device_code_poll_waits_a_full_interval_after_the_previous_answer() {
    const INTERVAL: Duration = Duration::from_secs(1);
    let handled: Arc<std::sync::Mutex<Vec<std::time::Instant>>> = Arc::default();
    let seen = handled.clone();
    let token = move || {
        let seen = seen.clone();
        async move {
            let first = seen.lock().unwrap().is_empty();
            if first {
                // The first poll takes a while to be handled; the second does not.
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            let now = std::time::Instant::now();
            let previous = seen.lock().unwrap().last().copied();
            seen.lock().unwrap().push(now);
            match previous {
                None => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "authorization_pending"})),
                ),
                // The service's rule, as in Better Auth's device authorization plugin.
                Some(previous) if now.duration_since(previous) < INTERVAL => {
                    (StatusCode::BAD_REQUEST, Json(json!({"error": "slow_down"})))
                }
                Some(_) => (
                    StatusCode::OK,
                    Json(json!({"access_token": "session-secret", "expires_in": 604800})),
                ),
            }
        }
    };
    let app = Router::new()
        .route(
            "/api/auth/device/code",
            post(|| async {
                Json(json!({
                    "device_code": "device-secret", "user_code": "CODE1234",
                    "verification_uri": "http://127.0.0.1/device",
                    "verification_uri_complete": "http://127.0.0.1/device?user_code=CODE1234",
                    "expires_in": 900, "interval": 1,
                }))
            }),
        )
        .route("/api/auth/device/token", post(token));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cfg = ConnectConfig::new(base.parse().unwrap()).unwrap();

    let login = start_device_login(&cfg).await.unwrap();
    assert_eq!(
        poll_device_login(&cfg, &login).await.unwrap(),
        LoginPoll::Pending
    );
    let second = poll_device_login(&cfg, &login).await.unwrap();
    assert!(
        matches!(second, LoginPoll::Approved(_)),
        "the second poll reached the service too early: {second:?}"
    );
    let handled = handled.lock().unwrap().clone();
    assert!(handled[1].duration_since(handled[0]) >= INTERVAL);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn device_code_poll_maps_slow_down_denied_expired_and_rejects_empty_token() {
    for (mode, expected) in [
        ("slow", LoginPoll::SlowDown),
        ("deny", LoginPoll::Denied),
        ("expired", LoginPoll::Expired),
    ] {
        let (cfg, server, _) = fake_server(mode, 1).await;
        let login = start_device_login(&cfg).await.unwrap();
        assert_eq!(poll_device_login(&cfg, &login).await.unwrap(), expected);
        if mode == "slow" {
            let guard = login.poll_state.lock().await;
            assert_eq!(guard.interval, 6);
            let remaining = guard
                .next_poll
                .unwrap()
                .saturating_duration_since(tokio::time::Instant::now());
            assert!(remaining >= Duration::from_secs(5));
        }
        server.abort();
        let _ = server.await;
    }

    // Minor 6: Empty access_token must be rejected as InvalidResponse.
    let (cfg, server, _) = fake_server("empty_token", 1).await;
    let login = start_device_login(&cfg).await.unwrap();
    assert_eq!(
        poll_device_login(&cfg, &login).await.unwrap_err(),
        LinkError::InvalidResponse
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn unlink_computer_percent_encodes_computer_id() {
    let (cfg, server, state) = fake_server("ok", 1).await;
    let session = AccountSession {
        token: "session-secret".into(),
        expires_in: 600,
    };
    let tricky = ComputerLink {
        computer_id: "id/../other?admin=1#frag".into(),
        user_id: "user-id".into(),
        credential: "credential-secret".into(),
    };
    unlink_computer(&cfg, &session, &tricky).await.unwrap();
    assert_eq!(
        state.captured_unlink_uri.lock().unwrap().as_deref(),
        Some("/v1/computers/id%2F..%2Fother%3Fadmin%3D1%23frag")
    );
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 7. Important 8: HTTP never follows redirects
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_client_refuses_redirects_without_replaying_bodies_or_credentials() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = target_hits.clone();
    let target_app = Router::new().fallback(move || {
        let hits = hits_clone.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            StatusCode::OK
        }
    });
    let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_url = format!("http://{}/capture", target_listener.local_addr().unwrap());
    let target_server =
        tokio::spawn(async move { axum::serve(target_listener, target_app).await.unwrap() });

    let loc = target_url.clone();
    let redirect_app = Router::new().fallback(move || {
        let loc = loc.clone();
        async move { (StatusCode::TEMPORARY_REDIRECT, [("location", loc)]) }
    });
    let redirect_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_base = format!("http://{}", redirect_listener.local_addr().unwrap());
    let redirect_server =
        tokio::spawn(async move { axum::serve(redirect_listener, redirect_app).await.unwrap() });

    let cfg = ConnectConfig::new(redirect_base.parse().unwrap()).unwrap();
    let session = AccountSession {
        token: "account-secret".into(),
        expires_in: 600,
    };
    let keys = generate_computer_keys();
    let link = ComputerLink {
        computer_id: "comp-1".into(),
        user_id: "user-1".into(),
        credential: "cred-secret".into(),
    };
    let login = DeviceLogin {
        device_code: "device-code-secret".into(),
        user_code: "ABCD1234".into(),
        verification_uri: "http://127.0.0.1/device".parse().unwrap(),
        verification_uri_complete: "http://127.0.0.1/device?user_code=ABCD1234"
            .parse()
            .unwrap(),
        expires_in: 900,
        interval: 1,
        poll_state: super::new_poll_state(),
    };
    let push_secret = web_push_native::p256::SecretKey::from_slice(&[9u8; 32]).unwrap();
    let push_keys = PushKeys {
        endpoint: "https://updates.push.services.mozilla.com/wpush/v1/test"
            .parse()
            .unwrap(),
        p256dh: URL_SAFE_NO_PAD.encode(push_secret.public_key().to_sec1_bytes()),
        auth: URL_SAFE_NO_PAD.encode([3u8; 16]),
    };

    assert_eq!(
        start_device_login(&cfg).await.unwrap_err(),
        LinkError::Request
    );
    assert_eq!(
        poll_device_login(&cfg, &login).await.unwrap_err(),
        LinkError::Request
    );
    assert_eq!(
        register_computer(&cfg, &session, "pc", &keys)
            .await
            .unwrap_err(),
        LinkError::Request
    );
    assert_eq!(
        unlink_computer(&cfg, &session, &link).await.unwrap_err(),
        LinkError::Request
    );
    assert_eq!(
        send_push(&cfg, &link, "dev-1", &push_keys, b"hi", 60, Urgency::Normal)
            .await
            .unwrap_err(),
        LinkError::Request
    );
    // Relay /v1/computers/me redirect also refuses to follow and moves to Offline.
    let (conn, _rx) = Link::start(cfg, link, keys, Arc::new(MemoryPins::default()));
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(conn.status(), LinkStatus::Offline { .. }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    conn.shutdown().await;
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "redirect target must never receive any replayed request"
    );

    redirect_server.abort();
    target_server.abort();
    let _ = redirect_server.await;
    let _ = target_server.await;
}

// ---------------------------------------------------------------------------
// 8. Important 6: Bounded HTTP response bodies
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_client_enforces_response_size_limit_including_chunked_and_relay_routes() {
    use axum::body::Body;
    let oversized_len = MAX_HTTP_RESPONSE_BYTES + 1024;
    let app = Router::new()
        .route(
            "/api/auth/device/code",
            post(move || async move { "x".repeat(oversized_len) }),
        )
        .route(
            "/v1/computers",
            post(move || async move {
                // Chunked stream without Content-Length header.
                let chunks = (0..10).map(|_| Ok::<_, std::io::Error>(vec![b'a'; 8192]));
                Body::from_stream(futures_util::stream::iter(chunks))
            }),
        )
        .route(
            "/v1/push/send",
            post(move || async move { (StatusCode::BAD_REQUEST, "x".repeat(oversized_len)) }),
        )
        .route(
            "/v1/computers/me",
            get(move || async move { Json(json!({"computer": {"user_id": "user"}})) }),
        )
        .route(
            "/.well-known/jwks.json",
            get(move || async move { "x".repeat(oversized_len) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cfg = ConnectConfig::new(base.parse().unwrap()).unwrap();
    let session = AccountSession {
        token: "tok".into(),
        expires_in: 60,
    };
    let keys = generate_computer_keys();
    let link = ComputerLink {
        computer_id: "comp".into(),
        user_id: "user".into(),
        credential: "cred".into(),
    };
    let push_secret = web_push_native::p256::SecretKey::from_slice(&[9u8; 32]).unwrap();
    let push_keys = PushKeys {
        endpoint: "https://updates.push.services.mozilla.com/wpush/v1/test"
            .parse()
            .unwrap(),
        p256dh: URL_SAFE_NO_PAD.encode(push_secret.public_key().to_sec1_bytes()),
        auth: URL_SAFE_NO_PAD.encode([3u8; 16]),
    };

    assert_eq!(
        start_device_login(&cfg).await.unwrap_err(),
        LinkError::InvalidResponse
    );
    assert_eq!(
        register_computer(&cfg, &session, "pc", &keys)
            .await
            .unwrap_err(),
        LinkError::InvalidResponse
    );
    assert_eq!(
        send_push(&cfg, &link, "dev-1", &push_keys, b"hi", 60, Urgency::Normal)
            .await
            .unwrap_err(),
        LinkError::InvalidResponse
    );

    // Relay `/.well-known/jwks.json` returning an oversized body fails and transitions to Offline.
    let (conn, _rx) = Link::start(
        cfg,
        link.clone(),
        keys.clone(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if matches!(conn.status(), LinkStatus::Offline { .. }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    conn.shutdown().await;
    server.abort();
    let _ = server.await;

    // Relay `/v1/computers/me` returning an oversized body also fails and transitions to Offline.
    let me_app = Router::new().route(
        "/v1/computers/me",
        get(move || async move { "x".repeat(oversized_len) }),
    );
    let me_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let me_base = format!("http://{}", me_listener.local_addr().unwrap());
    let me_server = tokio::spawn(async move { axum::serve(me_listener, me_app).await.unwrap() });
    let (me_conn, _rx) = Link::start(
        ConnectConfig::new(me_base.parse().unwrap()).unwrap(),
        link,
        keys,
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(me_conn.status(), LinkStatus::Offline { .. }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    me_conn.shutdown().await;
    me_server.abort();
    let _ = me_server.await;
}

// ---------------------------------------------------------------------------
// 9. Push: RFC 8291 encryption, ttl/input bounds, Important 7, Minor 14
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FakePush {
    body: Arc<std::sync::Mutex<Option<Value>>>,
    result: &'static str,
}

async fn fake_push(
    State(state): State<FakePush>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(
        headers.get("authorization").unwrap(),
        "Bearer credential-secret"
    );
    *state.body.lock().unwrap() = Some(body);
    match state.result {
        "gone" => (
            StatusCode::GONE,
            Json(json!({"error": {"code": "push_subscription_gone"}})),
        ),
        "not_found" => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"code": "push_subscription_not_found"}})),
        ),
        "invalid_endpoint" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"code": "invalid_push_endpoint"}})),
        ),
        "unauth" => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"code": "unauthenticated"}})),
        ),
        "delivery_failed" => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": {"code": "push_delivery_failed"}})),
        ),
        "bad_request" => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"code": "invalid_request"}})),
        ),
        "internal" => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": {"code": "internal_error"}})),
        ),
        _ => (
            StatusCode::OK,
            Json(json!({"delivered": true, "status": 201})),
        ),
    }
}

#[tokio::test]
async fn push_payload_encrypts_enforces_bounds_and_maps_every_outcome_and_error() {
    use web_push_native::{Auth, decrypt, p256::SecretKey};
    let secret = SecretKey::from_slice(&[9u8; 32]).unwrap();
    let public = secret.public_key().to_sec1_bytes();
    let auth = Auth::clone_from_slice(&[3u8; 16]);
    let subscription = PushKeys {
        endpoint: "https://updates.push.services.mozilla.com/wpush/v1/test"
            .parse()
            .unwrap(),
        p256dh: URL_SAFE_NO_PAD.encode(public),
        auth: URL_SAFE_NO_PAD.encode([3u8; 16]),
    };
    let link = ComputerLink {
        computer_id: "computer-id".into(),
        user_id: "user-id".into(),
        credential: "credential-secret".into(),
    };

    // Client-side validation: ttl bounds, empty device_id, bad auth length, oversized payload.
    let dummy_cfg = ConnectConfig::new("http://127.0.0.1:9".parse().unwrap()).unwrap();
    assert_eq!(
        send_push(
            &dummy_cfg,
            &link,
            "device-id",
            &subscription,
            b"x",
            2_419_201,
            Urgency::Normal
        )
        .await
        .unwrap_err(),
        LinkError::Rejected
    );
    assert_eq!(
        send_push(
            &dummy_cfg,
            &link,
            "   ",
            &subscription,
            b"x",
            60,
            Urgency::Normal
        )
        .await
        .unwrap_err(),
        LinkError::Rejected
    );
    let mut bad_auth = subscription.clone();
    bad_auth.auth = URL_SAFE_NO_PAD.encode([3u8; 15]);
    assert_eq!(
        send_push(
            &dummy_cfg,
            &link,
            "device-id",
            &bad_auth,
            b"x",
            60,
            Urgency::Normal
        )
        .await
        .unwrap_err(),
        LinkError::Crypto
    );
    assert_eq!(
        send_push(
            &dummy_cfg,
            &link,
            "device-id",
            &subscription,
            &vec![b'p'; 4096],
            60,
            Urgency::Normal
        )
        .await
        .unwrap_err(),
        LinkError::Rejected
    );

    let cases: [(&str, u32, Result<PushOutcome, LinkError>); 9] = [
        ("ok", 0, Ok(PushOutcome::Sent { status: 201 })),
        ("ok", 2_419_200, Ok(PushOutcome::Sent { status: 201 })),
        ("gone", 300, Ok(PushOutcome::SubscriptionGone)),
        ("not_found", 300, Ok(PushOutcome::Rejected)),
        ("invalid_endpoint", 300, Ok(PushOutcome::Rejected)),
        ("unauth", 300, Err(LinkError::Unlinked)),
        ("delivery_failed", 300, Err(LinkError::DeliveryFailed)),
        ("bad_request", 300, Err(LinkError::Rejected)),
        ("internal", 300, Err(LinkError::Request)),
    ];

    for (mode, ttl, expected) in cases {
        let state = FakePush {
            body: Arc::new(std::sync::Mutex::new(None)),
            result: mode,
        };
        let app = Router::new()
            .route("/v1/push/send", post(fake_push))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = ConnectConfig::new(url.parse().unwrap()).unwrap();
        let result = send_push(
            &config,
            &link,
            "device-id",
            &subscription,
            b"private notice",
            ttl,
            Urgency::High,
        )
        .await;
        assert_eq!(result, expected, "mode={mode} ttl={ttl}");
        let body = state.body.lock().unwrap().clone().unwrap();
        assert_eq!(body["device_id"], "device-id");
        assert_eq!(body["ttl"], ttl);
        assert_eq!(body["urgency"], "high");
        if mode == "ok" && ttl == 0 {
            let encrypted = URL_SAFE_NO_PAD
                .decode(body["ciphertext"].as_str().unwrap())
                .unwrap();
            assert_eq!(
                decrypt(encrypted, &secret, &auth).unwrap(),
                b"private notice"
            );
        }
        server.abort();
        let _ = server.await;
    }
}

// ---------------------------------------------------------------------------
// 10. Relay lifecycle: Important 1 (4001), Important 3 (1008), 4003, HTTP 401, TCP drop
// ---------------------------------------------------------------------------

async fn close_fake_socket(mut socket: WebSocket, code: u16, pongs: Arc<AtomicUsize>) {
    let _ = socket.send(AxumWsMessage::Text("ping".into())).await;
    if let Some(Ok(AxumWsMessage::Text(reply))) = socket.recv().await
        && reply == "pong"
    {
        pongs.fetch_add(1, Ordering::SeqCst);
    }
    let _ = socket
        .send(AxumWsMessage::Close(Some(AxumCloseFrame {
            code,
            reason: "test".into(),
        })))
        .await;
}

#[tokio::test]
async fn relay_stops_with_replaced_on_4001_without_reconnecting() {
    let connections = Arc::new(AtomicUsize::new(0));
    let pongs = Arc::new(AtomicUsize::new(0));
    let c = connections.clone();
    let p = pongs.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
                let c = c.clone();
                let p = p.clone();
                async move {
                    assert_eq!(
                        headers.get("authorization").and_then(|h| h.to_str().ok()),
                        Some("Bearer credential-secret")
                    );
                    c.fetch_add(1, Ordering::SeqCst);
                    ws.on_upgrade(move |socket| close_fake_socket(socket, 4001, p))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while link.status() != LinkStatus::Replaced {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // Wait past initial backoff (1s) to prove no reconnect attempt is made.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(link.status(), LinkStatus::Replaced);
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(pongs.load(Ordering::SeqCst), 1);
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_stops_with_unlinked_on_4003_and_http_401() {
    // 1. WebSocket close 4003 -> Unlinked.
    let connections = Arc::new(AtomicUsize::new(0));
    let pongs = Arc::new(AtomicUsize::new(0));
    let c = connections.clone();
    let p = pongs.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
                let c = c.clone();
                let p = p.clone();
                async move {
                    assert_eq!(
                        headers.get("authorization").and_then(|h| h.to_str().ok()),
                        Some("Bearer credential-secret")
                    );
                    c.fetch_add(1, Ordering::SeqCst);
                    ws.on_upgrade(move |socket| close_fake_socket(socket, 4003, p))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while link.status() != LinkStatus::Unlinked {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(pongs.load(Ordering::SeqCst), 1);
    link.shutdown().await;
    server.abort();
    let _ = server.await;

    // 2. HTTP 401 on /v1/computers/me -> Unlinked.
    let app = Router::new().route("/v1/computers/me", get(fake_me));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "wrong-credential".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while link.status() != LinkStatus::Unlinked {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    link.shutdown().await;
    server.abort();
    let _ = server.await;

    // 3. HTTP 401 on WebSocket upgrade -> Unlinked.
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(|| async { (StatusCode::UNAUTHORIZED, "unauthorized") }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while link.status() != LinkStatus::Unlinked {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_does_not_treat_1008_as_unlinked_and_reconnects() {
    let connections = Arc::new(AtomicUsize::new(0));
    let pongs = Arc::new(AtomicUsize::new(0));
    let c = connections.clone();
    let p = pongs.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let c = c.clone();
                let p = p.clone();
                async move {
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    ws.on_upgrade(move |mut socket| async move {
                        if n == 1 {
                            close_fake_socket(socket, 1008, p).await;
                        } else {
                            // Stay online until client shuts down.
                            while socket.recv().await.is_some() {}
                        }
                    })
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            assert_ne!(link.status(), LinkStatus::Unlinked);
            if connections.load(Ordering::SeqCst) >= 2 && link.status() == LinkStatus::Online {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_reconnects_with_measured_backoff_after_tcp_drop() {
    let connections = Arc::new(AtomicUsize::new(0));
    let timestamps = Arc::new(std::sync::Mutex::new(Vec::<tokio::time::Instant>::new()));
    let c = connections.clone();
    let ts = timestamps.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let c = c.clone();
                let ts = ts.clone();
                async move {
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    ts.lock().unwrap().push(tokio::time::Instant::now());
                    ws.on_upgrade(move |mut socket| async move {
                        if n == 1 {
                            // Abrupt drop without sending a WebSocket Close frame.
                            drop(socket);
                        } else {
                            while socket.recv().await.is_some() {}
                        }
                    })
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );

    let mut observed_retry: Option<Duration> = None;
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let LinkStatus::Offline { retry_in } = link.status() {
                observed_retry = Some(retry_in);
            }
            if connections.load(Ordering::SeqCst) >= 2 && link.status() == LinkStatus::Online {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let times = timestamps.lock().unwrap().clone();
    assert_eq!(times.len(), 2);
    let gap = times[1].duration_since(times[0]);
    assert!(
        gap >= Duration::from_millis(700) && gap <= Duration::from_secs(2),
        "expected backoff gap around 0.75s..1s, got {gap:?}"
    );
    if let Some(retry_in) = observed_retry {
        assert!(retry_in >= Duration::from_millis(750) && retry_in <= Duration::from_secs(1));
    }

    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 11. Full multiplexing, per-case handshake close codes, reply decryption, CLOSE(1000)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct SecureRelay {
    handshakes: Arc<Vec<(u32, String, Vec<u8>)>>,
    d2c_messages: Arc<Vec<(u32, Vec<u8>)>>,
    jwks: Value,
    not_before: u64,
    jwks_requests: Arc<AtomicUsize>,
    replies_by_conn: Arc<std::sync::Mutex<HashMap<u32, Vec<Vec<u8>>>>>,
    close_by_conn: Arc<std::sync::Mutex<HashMap<u32, u16>>>,
}

async fn secure_jwks(State(state): State<SecureRelay>) -> Json<Value> {
    state.jwks_requests.fetch_add(1, Ordering::SeqCst);
    Json(state.jwks.clone())
}

async fn secure_relay_socket(
    State(state): State<SecureRelay>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        != Some("Bearer credential-secret")
    {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let state2 = state.clone();
    ws.on_upgrade(move |mut socket| async move {
        let now = now_unix_secs();
        tokio::time::sleep(Duration::from_secs(state2.not_before.saturating_sub(now))).await;
        for (conn, id, handshake) in state2.handshakes.iter() {
            let open = Frame {
                kind: FrameType::Open,
                conn_id: *conn,
                payload: id.as_bytes().to_vec(),
            }
            .encode()
            .unwrap();
            let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
            let data = Frame {
                kind: FrameType::Data,
                conn_id: *conn,
                payload: handshake.clone(),
            }
            .encode()
            .unwrap();
            let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
        }
        for (conn, payload) in state2.d2c_messages.iter() {
            let data = Frame {
                kind: FrameType::Data,
                conn_id: *conn,
                payload: payload.clone(),
            }
            .encode()
            .unwrap();
            let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
        }
        while let Some(Ok(message)) = socket.recv().await {
            if let AxumWsMessage::Binary(bytes) = message
                && let Ok(frame) = Frame::decode(&bytes)
            {
                match frame.kind {
                    FrameType::Data => {
                        state2
                            .replies_by_conn
                            .lock()
                            .unwrap()
                            .entry(frame.conn_id)
                            .or_default()
                            .push(frame.payload);
                    }
                    FrameType::Close => {
                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                        state2
                            .close_by_conn
                            .lock()
                            .unwrap()
                            .insert(frame.conn_id, code);
                    }
                    FrameType::Open | FrameType::Hook | FrameType::HookAck => {}
                }
            }
        }
    })
    .into_response()
}

#[tokio::test]
async fn relay_multiplexes_devices_verifies_every_handshake_case_and_decrypts_replies() {
    let signing = SigningKey::from_bytes((&[11u8; 32]).into()).unwrap();
    let jwks = json!({"keys": [jwk_json(&signing, "relay-key")]});
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs()) + 1;

    let mut handshakes: Vec<(u32, String, Vec<u8>)> = Vec::new();
    let mut expected_closes: HashMap<u32, u16> = HashMap::new();

    // Device A (conn 21) and Device B (conn 22) with real HPKE clients we keep to decrypt replies!
    let seed_a = [21u8; 32];
    let (_, pk_a) = key_from_ikm(&seed_a);
    let token_a = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "device-a", "device_pub_hash": crate::crypto::hash_b64(&pk_a),
            "scope": "computer:connect", "jti": unique_jti("relay-a"), "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    let (mut client_a, hs_a) = TestDeviceClient::create_handshake(
        &computer,
        "computer-id",
        &seed_a,
        &serde_json::to_vec(&json!({"access_pass": token_a})).unwrap(),
    );
    handshakes.push((21, "device-a".into(), hs_a.clone()));

    let seed_b = [22u8; 32];
    let (_, pk_b) = key_from_ikm(&seed_b);
    let token_b = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "device-b", "device_pub_hash": crate::crypto::hash_b64(&pk_b),
            "scope": "computer:connect", "jti": unique_jti("relay-b"), "iat": now, "exp": now + 300,
        }),
        &signing,
    );
    let (mut client_b, hs_b) = TestDeviceClient::create_handshake(
        &computer,
        "computer-id",
        &seed_b,
        &serde_json::to_vec(&json!({"access_pass": token_b})).unwrap(),
    );
    handshakes.push((22, "device-b".into(), hs_b));

    let d2c_messages = vec![
        (21, client_a.seal_d2c(b"from device a")),
        (22, client_b.seal_d2c(b"from device b")),
    ];

    // Device C: OPEN device_id mismatch -> 4401.
    let seed_c = [23u8; 32];
    let (_, pk_c) = key_from_ikm(&seed_c);
    let token_c = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "other-device", "device_pub_hash": crate::crypto::hash_b64(&pk_c),
            "scope": "computer:connect", "jti": unique_jti("relay-c"), "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    handshakes.push((
        23,
        "device-c".into(),
        make_handshake(&computer, "device-c", &seed_c, &token_c),
    ));
    expected_closes.insert(23, 4401);

    // Device D: pre-pinned key mismatch -> 4401.
    let seed_d = [24u8; 32];
    let (_, pk_d) = key_from_ikm(&seed_d);
    let token_d = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "device-d", "device_pub_hash": crate::crypto::hash_b64(&pk_d),
            "scope": "computer:connect", "jti": unique_jti("relay-d"), "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    handshakes.push((
        24,
        "device-d".into(),
        make_handshake(&computer, "device-d", &seed_d, &token_d),
    ));
    expected_closes.insert(24, 4401);

    // 4400 structure / point / decrypt / wrong sender header cases.
    handshakes.push((25, "device-short".into(), vec![0; 146]));
    expected_closes.insert(25, 4400);

    let mut bad_prefix = hs_a.clone();
    bad_prefix[1] = 3;
    handshakes.push((26, "device-prefix".into(), bad_prefix));
    expected_closes.insert(26, 4400);

    let mut bad_ct = hs_a.clone();
    *bad_ct.last_mut().unwrap() ^= 1;
    handshakes.push((27, "device-ct".into(), bad_ct));
    expected_closes.insert(27, 4400);

    let mut invalid_enc = hs_a.clone();
    invalid_enc[1..66].fill(0);
    invalid_enc[1] = 4;
    handshakes.push((51, "invalid-enc".into(), invalid_enc));
    expected_closes.insert(51, 4400);

    let mut invalid_sender = hs_a.clone();
    invalid_sender[66..131].fill(0);
    invalid_sender[66] = 4;
    handshakes.push((52, "invalid-sender".into(), invalid_sender));
    expected_closes.insert(52, 4400);

    let (_, other_pk) = key_from_ikm(&[0xaa; 32]);
    let mut wrong_sender_pk = hs_a.clone();
    wrong_sender_pk[66..131].copy_from_slice(&other_pk);
    handshakes.push((53, "wrong-sender-pk".into(), wrong_sender_pk));
    expected_closes.insert(53, 4400);

    // 4401 header, signature, and claim failure cases.
    {
        let mut add_case =
            |conn: u32, device_id: &str, header: Value, mut claims: Value, signer: &SigningKey| {
                let seed = [conn as u8; 32];
                let (_, public) = key_from_ikm(&seed);
                if claims.get("device_id").is_none() {
                    claims["device_id"] = json!(device_id);
                }
                if claims.get("device_pub_hash").is_none() {
                    claims["device_pub_hash"] = json!(crate::crypto::hash_b64(&public));
                }
                let token = signed_token(header, claims, signer);
                handshakes.push((
                    conn,
                    device_id.to_owned(),
                    make_handshake(&computer, device_id, &seed, &token),
                ));
                expected_closes.insert(conn, 4401);
            };
        let base_claims = |tag: &str| {
            json!({
                "iss": base, "aud": "computer-id", "sub": "user-id",
                "scope": "computer:connect", "jti": unique_jti(tag),
                "iat": now, "exp": now + 60,
            })
        };
        for (conn, header) in [
            (
                28,
                json!({"alg":"none","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
            ),
            (29, json!({"alg":"ES256","typ":"JWT","kid":"relay-key"})),
            (
                30,
                json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"unknown"}),
            ),
            (
                31,
                json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"another-unknown"}),
            ),
            (
                54,
                json!({"alg":"HS256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
            ),
            (
                55,
                json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key","crit":["x"]}),
            ),
        ] {
            add_case(
                conn,
                &format!("hdr-{conn}"),
                header,
                base_claims("hdr"),
                &signing,
            );
        }
        let wrong_signer = SigningKey::from_bytes((&[12u8; 32]).into()).unwrap();
        add_case(
            32,
            "bad-sig",
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
            base_claims("bad-sig"),
            &wrong_signer,
        );

        let claim_cases = [
            ("issuer", "iss", Some(json!("https://wrong.example"))),
            ("audience", "aud", Some(json!(["computer-id"]))),
            ("subject", "sub", Some(json!("other-user"))),
            ("relay-device", "device_id", Some(json!("other-device"))),
            ("key-hash", "device_pub_hash", Some(json!("wrong-hash"))),
            ("scope", "scope", Some(json!("other-scope"))),
            ("missing-iat", "iat", None),
            ("missing-exp", "exp", None),
            ("fractional-iat", "iat", Some(json!(now as f64 + 0.5))),
            ("fractional-exp", "exp", Some(json!(now as f64 + 60.5))),
            ("expired", "exp", Some(json!(now - 1))),
            ("not-yet-valid", "iat", Some(json!(now + 60))),
            ("process-restart", "iat", Some(json!(now - 120))),
            ("missing-jti", "jti", None),
            ("long-lifetime", "exp", Some(json!(now + 301))),
        ];
        for (offset, (case, field, value)) in claim_cases.into_iter().enumerate() {
            let conn = 33 + offset as u32;
            let device_id = format!("case-{case}");
            let mut claims = base_claims(case);
            if case == "expired" {
                claims["iat"] = json!(now - 60);
            }
            if case == "not-yet-valid" {
                claims["exp"] = json!(now + 120);
            }
            if case == "process-restart" {
                claims["exp"] = json!(now + 60);
            }
            if let Some(value) = value {
                claims[field] = value;
            } else {
                claims.as_object_mut().unwrap().remove(field);
            }
            add_case(
                conn,
                &device_id,
                json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
                claims,
                &signing,
            );
        }
    }

    handshakes.push((
        48,
        "malformed-json".into(),
        make_handshake_plaintext(&computer, &[48u8; 32], b"{"),
    ));
    expected_closes.insert(48, 4401);

    handshakes.push((
        49,
        "missing-pass".into(),
        make_handshake_plaintext(&computer, &[49u8; 32], b"{}"),
    ));
    expected_closes.insert(49, 4401);

    // Replay of Device A's Message 0 on conn 50 -> 4401.
    handshakes.push((50, "device-a".into(), hs_a));
    expected_closes.insert(50, 4401);

    let shared = SecureRelay {
        handshakes: Arc::new(handshakes),
        d2c_messages: Arc::new(d2c_messages),
        jwks,
        not_before: now,
        jwks_requests: Arc::new(AtomicUsize::new(0)),
        replies_by_conn: Arc::new(std::sync::Mutex::new(HashMap::new())),
        close_by_conn: Arc::new(std::sync::Mutex::new(HashMap::new())),
    };
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(secure_jwks))
        .route("/v1/relay/computer", get(secure_relay_socket))
        .with_state(shared.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let pins = Arc::new(MemoryPins::default());
    pins.pin("device-d", &[4u8; 65]);
    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        pins,
    );

    let mut sessions = Vec::new();
    for _ in 0..2 {
        sessions.push(
            tokio::time::timeout(Duration::from_secs(6), rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    sessions.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    assert_eq!(sessions[0].device_id, "device-a");
    assert_eq!(sessions[1].device_id, "device-b");

    // Verify decrypted D->C messages arrive on the right Session.
    let msg_a = tokio::time::timeout(Duration::from_secs(2), sessions[0].incoming.recv())
        .await
        .unwrap()
        .unwrap();
    let msg_b = tokio::time::timeout(Duration::from_secs(2), sessions[1].incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg_a, b"from device a");
    assert_eq!(msg_b, b"from device b");

    // Send replies from computer -> both devices and verify actual decryption per conn_id!
    sessions[0]
        .outgoing
        .send(b"reply a".to_vec())
        .await
        .unwrap();
    sessions[1]
        .outgoing
        .send(b"reply b".to_vec())
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let ready = {
                let map = shared.replies_by_conn.lock().unwrap();
                map.get(&21).is_some_and(|v| !v.is_empty())
                    && map.get(&22).is_some_and(|v| !v.is_empty())
            };
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let reply_a_ct = shared.replies_by_conn.lock().unwrap()[&21][0].clone();
    let reply_b_ct = shared.replies_by_conn.lock().unwrap()[&22][0].clone();
    assert_eq!(client_a.open_c2d(&reply_a_ct), b"reply a");
    assert_eq!(client_b.open_c2d(&reply_b_ct), b"reply b");

    // Wait for every rejected handshake and assert exact close code per conn_id.
    tokio::time::timeout(Duration::from_secs(3), async {
        while shared.close_by_conn.lock().unwrap().len() < expected_closes.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let observed_closes = shared.close_by_conn.lock().unwrap().clone();
    for (conn_id, expected_code) in &expected_closes {
        assert_eq!(
            observed_closes.get(conn_id),
            Some(expected_code),
            "conn_id {conn_id} expected close code {expected_code}"
        );
    }
    assert_eq!(shared.jwks_requests.load(Ordering::SeqCst), 2);
    assert!(matches!(
        rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    // Dropping sessions must send CLOSE(1000) for both conn_ids before shutdown.
    drop(sessions);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let ready = {
                let map = shared.close_by_conn.lock().unwrap();
                map.get(&21) == Some(&1000) && map.get(&22) == Some(&1000)
            };
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 12. JWKS refresh adds rotated key & skips non-EC key (Minor 9 + missing brief test)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_jwks_refresh_adds_rotated_key_and_accepts_handshake() {
    let old_key = SigningKey::from_bytes((&[0x61u8; 32]).into()).unwrap();
    let rotated_key = SigningKey::from_bytes((&[0x62u8; 32]).into()).unwrap();
    let jwks_calls = Arc::new(AtomicUsize::new(0));
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    let seed = [0x63u8; 32];
    let (_, pk) = key_from_ikm(&seed);
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"rotated-key"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "device-rotated", "device_pub_hash": crate::crypto::hash_b64(&pk),
            "scope": "computer:connect", "jti": unique_jti("rotated"),
            "iat": now, "exp": now + 60,
        }),
        &rotated_key,
    );
    let hs = make_handshake(&computer, "device-rotated", &seed, &token);

    let jc = jwks_calls.clone();
    let old_jwk = jwk_json(&old_key, "old-key");
    let rot_jwk = jwk_json(&rotated_key, "rotated-key");
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let n = jc.fetch_add(1, Ordering::SeqCst);
                let old_jwk = old_jwk.clone();
                let rot_jwk = rot_jwk.clone();
                async move {
                    if n == 0 {
                        Json(json!({
                            "keys": [
                                {"kty": "RSA", "kid": "rsa-ignored", "n": "AQAB", "e": "AQAB"},
                                old_jwk,
                            ]
                        }))
                    } else {
                        Json(json!({
                            "keys": [
                                {"kty": "RSA", "kid": "rsa-ignored", "n": "AQAB", "e": "AQAB"},
                                old_jwk,
                                rot_jwk,
                            ]
                        }))
                    }
                }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let hs = hs.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let open = Frame {
                            kind: FrameType::Open,
                            conn_id: 1,
                            payload: b"device-rotated".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let data = Frame {
                            kind: FrameType::Data,
                            conn_id: 1,
                            payload: hs,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
                        while socket.recv().await.is_some() {}
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        Arc::new(MemoryPins::default()),
    );
    let session = tokio::time::timeout(Duration::from_secs(4), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.device_id, "device-rotated");
    assert_eq!(jwks_calls.load(Ordering::SeqCst), 2);
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 13. Important 2 end-to-end: Replay & restart rule shared across two Links
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_enforces_process_wide_replay_and_restart_across_two_links() {
    let signing = SigningKey::from_bytes((&[0x71u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let started = AccessPassVerifier::process_started_secs();
    let now = now_unix_secs().max(started);

    let seed = [0x72u8; 32];
    let (_, pk) = key_from_ikm(&seed);
    let hash = crate::crypto::hash_b64(&pk);
    let valid_token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k1"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "dev-replay", "device_pub_hash": hash,
            "scope": "computer:connect", "jti": unique_jti("cross-link-replay"),
            "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    let recorded_hs = make_handshake(&computer, "dev-replay", &seed, &valid_token);

    let pre_start_token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k1"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "dev-old", "device_pub_hash": hash,
            "scope": "computer:connect", "jti": unique_jti("cross-link-prestart"),
            "iat": started.saturating_sub(10), "exp": now + 60,
        }),
        &signing,
    );
    let pre_start_hs = make_handshake(&computer, "dev-old", &seed, &pre_start_token);

    let conn_num = Arc::new(AtomicUsize::new(0));
    let link2_closes = Arc::new(std::sync::Mutex::new(HashMap::<u32, u16>::new()));
    let c_num = conn_num.clone();
    let l2_closes = link2_closes.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k1")]});
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let n = c_num.fetch_add(1, Ordering::SeqCst) + 1;
                let recorded_hs = recorded_hs.clone();
                let pre_start_hs = pre_start_hs.clone();
                let l2_closes = l2_closes.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let send_pair = |conn_id: u32, dev: &str, hs: Vec<u8>| {
                            let o = Frame {
                                kind: FrameType::Open,
                                conn_id,
                                payload: dev.as_bytes().to_vec(),
                            }
                            .encode()
                            .unwrap();
                            let d = Frame {
                                kind: FrameType::Data,
                                conn_id,
                                payload: hs,
                            }
                            .encode()
                            .unwrap();
                            (o, d)
                        };
                        let (o1, d1) = send_pair(1, "dev-replay", recorded_hs);
                        let _ = socket.send(AxumWsMessage::Binary(o1.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(d1.into())).await;
                        if n >= 2 {
                            let (o2, d2) = send_pair(2, "dev-old", pre_start_hs);
                            let _ = socket.send(AxumWsMessage::Binary(o2.into())).await;
                            let _ = socket.send(AxumWsMessage::Binary(d2.into())).await;
                        }
                        while let Some(Ok(msg)) = socket.recv().await {
                            if n >= 2
                                && let AxumWsMessage::Binary(bytes) = msg
                                && let Ok(frame) = Frame::decode(&bytes)
                                && frame.kind == FrameType::Close
                            {
                                let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                l2_closes.lock().unwrap().insert(frame.conn_id, code);
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let comp_link = ComputerLink {
        computer_id: "computer-id".into(),
        user_id: "user-id".into(),
        credential: "credential-secret".into(),
    };

    // First Link accepts Message 0.
    let (link1, mut rx1) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        comp_link.clone(),
        computer.clone(),
        Arc::new(MemoryPins::default()),
    );
    let s1 = tokio::time::timeout(Duration::from_secs(3), rx1.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s1.device_id, "dev-replay");
    link1.shutdown().await;

    // Second Link in the same process must refuse BOTH the replayed Message 0 AND the pre-start pass.
    let (link2, mut rx2) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        comp_link,
        computer,
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ready = {
                let map = link2_closes.lock().unwrap();
                map.get(&1) == Some(&4401) && map.get(&2) == Some(&4401)
            };
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        rx2.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    link2.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 14. Important 4: Cap concurrent OPENs (16) and device_id length (36)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_caps_concurrent_opens_and_device_id_length() {
    // 1. 17 concurrent OPEN frames -> 17th rejected with CLOSE(4008), socket stays alive.
    let closes = Arc::new(std::sync::Mutex::new(HashMap::<u32, u16>::new()));
    let got_pong = Arc::new(AtomicUsize::new(0));
    let cl = closes.clone();
    let gp = got_pong.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let cl = cl.clone();
                let gp = gp.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        for conn_id in 1..=(MAX_CONCURRENT_CONNECTIONS as u32 + 1) {
                            let open = Frame {
                                kind: FrameType::Open,
                                conn_id,
                                payload: format!("dev-{conn_id}").into_bytes(),
                            }
                            .encode()
                            .unwrap();
                            let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                        }
                        let _ = socket.send(AxumWsMessage::Text("ping".into())).await;
                        while let Some(Ok(msg)) = socket.recv().await {
                            match msg {
                                AxumWsMessage::Binary(bytes) => {
                                    if let Ok(frame) = Frame::decode(&bytes)
                                        && frame.kind == FrameType::Close
                                    {
                                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                        cl.lock().unwrap().insert(frame.conn_id, code);
                                    }
                                }
                                AxumWsMessage::Text(t) if t == "pong" => {
                                    gp.fetch_add(1, Ordering::SeqCst);
                                }
                                _ => {}
                            }
                        }
                    })
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ready = {
                let map = closes.lock().unwrap();
                map.get(&(MAX_CONCURRENT_CONNECTIONS as u32 + 1)) == Some(&4008)
            } && got_pong.load(Ordering::SeqCst) >= 1;
            if ready {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(closes.lock().unwrap().len(), 1);
    link.shutdown().await;
    server.abort();
    let _ = server.await;

    // 2. Oversized device_id (> 36 bytes) closes computer socket with 1002.
    let ws_close_code = Arc::new(std::sync::Mutex::new(None::<u16>));
    let wcc = ws_close_code.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let wcc = wcc.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let open = Frame {
                            kind: FrameType::Open,
                            conn_id: 1,
                            payload: vec![b'd'; MAX_DEVICE_ID_BYTES + 1],
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                        while let Some(Ok(msg)) = socket.recv().await {
                            if let AxumWsMessage::Close(Some(frame)) = msg {
                                *wcc.lock().unwrap() = Some(frame.code);
                                break;
                            }
                        }
                    })
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, _rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while ws_close_code.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(*ws_close_code.lock().unwrap(), Some(1002));
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 15. Important 5: Full channels never deadlock shutdown/other devices; hung connect cancels & times out
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_hung_connect_times_out_and_shutdown_cancels_immediately() {
    // Serve /v1/computers/me and /.well-known/jwks.json normally, but stall /v1/relay/computer TCP!
    // Even simpler: use a raw TCP listener on a separate port? No, both share base_url, so handle HTTP manually on one raw TCP listener.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut held_sockets = Vec::new();
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /v1/computers/me ") {
                let body = r#"{"computer":{"user_id":"user-id"}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if req.starts_with("GET /.well-known/jwks.json ") {
                let body = r#"{"keys":[]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else {
                // Keep socket open without sending HTTP 101 upgrade so connect_async hangs!
                held_sockets.push(stream);
            }
        }
    });

    let base = format!("http://{addr}");
    // 1. Long connect timeout (30s): shutdown() must cancel immediately!
    let cfg_long = ConnectConfig::new(base.parse().unwrap())
        .unwrap()
        .with_ws_connect_timeout(Duration::from_secs(30));
    let (link1, _rx1) = Link::start(
        cfg_long,
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    tokio::time::timeout(Duration::from_millis(500), link1.shutdown())
        .await
        .expect("shutdown must cancel a hung connect_async promptly");

    // 2. Short connect timeout (150ms): must time out and transition to Offline without hanging.
    let cfg_short = ConnectConfig::new(base.parse().unwrap())
        .unwrap()
        .with_ws_connect_timeout(Duration::from_millis(150));
    let (link2, _rx2) = Link::start(
        cfg_short,
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(link2.status(), LinkStatus::Offline { .. }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("hung connect_async must time out to Offline");
    link2.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_full_incoming_channel_closes_slow_device_without_blocking_other_device_or_shutdown()
{
    let signing = SigningKey::from_bytes((&[0x81u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    let make_dev = |seed: [u8; 32], dev_id: &str| {
        let (_, pk) = key_from_ikm(&seed);
        let token = signed_token(
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
            json!({
                "iss": base, "aud": "computer-id", "sub": "user-id",
                "device_id": dev_id, "device_pub_hash": crate::crypto::hash_b64(&pk),
                "scope": "computer:connect", "jti": unique_jti(dev_id),
                "iat": now, "exp": now + 60,
            }),
            &signing,
        );
        TestDeviceClient::create_handshake(
            &computer,
            "computer-id",
            &seed,
            &serde_json::to_vec(&json!({"access_pass": token})).unwrap(),
        )
    };
    let (mut slow_client, slow_hs) = make_dev([0x82u8; 32], "slow-dev");
    let (mut fast_client, fast_hs) = make_dev([0x83u8; 32], "fast-dev");

    // 33 encrypted messages for slow-dev overflows its 32-message incoming buffer.
    let slow_msgs: Vec<Vec<u8>> = (0..33)
        .map(|i| slow_client.seal_d2c(format!("msg-{i}").as_bytes()))
        .collect();
    let fast_msg = fast_client.seal_d2c(b"fast-alive");

    let closes = Arc::new(std::sync::Mutex::new(HashMap::<u32, u16>::new()));
    let got_pong = Arc::new(AtomicUsize::new(0));
    let cl = closes.clone();
    let gp = got_pong.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let slow_hs = slow_hs.clone();
                let fast_hs = fast_hs.clone();
                let slow_msgs = slow_msgs.clone();
                let fast_msg = fast_msg.clone();
                let cl = cl.clone();
                let gp = gp.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        for (conn_id, dev, hs) in
                            [(1, "slow-dev", slow_hs), (2, "fast-dev", fast_hs)]
                        {
                            let o = Frame {
                                kind: FrameType::Open,
                                conn_id,
                                payload: dev.as_bytes().to_vec(),
                            }
                            .encode()
                            .unwrap();
                            let d = Frame {
                                kind: FrameType::Data,
                                conn_id,
                                payload: hs,
                            }
                            .encode()
                            .unwrap();
                            let _ = socket.send(AxumWsMessage::Binary(o.into())).await;
                            let _ = socket.send(AxumWsMessage::Binary(d.into())).await;
                        }
                        for msg in slow_msgs {
                            let d = Frame {
                                kind: FrameType::Data,
                                conn_id: 1,
                                payload: msg,
                            }
                            .encode()
                            .unwrap();
                            let _ = socket.send(AxumWsMessage::Binary(d.into())).await;
                        }
                        let d_fast = Frame {
                            kind: FrameType::Data,
                            conn_id: 2,
                            payload: fast_msg,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(d_fast.into())).await;
                        let _ = socket.send(AxumWsMessage::Text("ping".into())).await;
                        while let Some(Ok(msg)) = socket.recv().await {
                            match msg {
                                AxumWsMessage::Binary(bytes) => {
                                    if let Ok(frame) = Frame::decode(&bytes)
                                        && frame.kind == FrameType::Close
                                    {
                                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                        cl.lock().unwrap().insert(frame.conn_id, code);
                                    }
                                }
                                AxumWsMessage::Text(t) if t == "pong" => {
                                    gp.fetch_add(1, Ordering::SeqCst);
                                }
                                _ => {}
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        Arc::new(MemoryPins::default()),
    );

    // Receive both sessions, intentionally NEVER read slow_session.incoming!
    let s1 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let s2 = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let (_slow, mut fast) = if s1.device_id == "slow-dev" {
        (s1, s2)
    } else {
        (s2, s1)
    };

    // Fast device still gets its message, ping still gets pong, and slow device gets CLOSE(4009).
    let received = tokio::time::timeout(Duration::from_secs(3), fast.incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received, b"fast-alive");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if closes.lock().unwrap().get(&1) == Some(&4009) && got_pong.load(Ordering::SeqCst) >= 1
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!closes.lock().unwrap().contains_key(&2));

    // Shutdown finishes immediately even though slow's incoming channel is full.
    tokio::time::timeout(Duration::from_millis(500), link.shutdown())
        .await
        .expect("shutdown must not deadlock on full incoming channel");
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_full_sessions_channel_does_not_block_pings_or_shutdown() {
    let signing = SigningKey::from_bytes((&[0x85u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    // Prepare 17 sequential handshakes where conn 1..16 fill sessions_tx, then conn 1 closes and conn 17 tries to open -> still full!
    let mut handshakes = Vec::new();
    for i in 1u32..=17 {
        let seed = [i as u8 + 100; 32];
        let (_, pk) = key_from_ikm(&seed);
        let dev = format!("full-dev-{i}");
        let token = signed_token(
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
            json!({
                "iss": base, "aud": "computer-id", "sub": "user-id",
                "device_id": dev, "device_pub_hash": crate::crypto::hash_b64(&pk),
                "scope": "computer:connect", "jti": unique_jti(&dev),
                "iat": now, "exp": now + 60,
            }),
            &signing,
        );
        handshakes.push((i, dev, make_handshake(&computer, "d", &seed, &token)));
    }

    let closes = Arc::new(std::sync::Mutex::new(HashMap::<u32, u16>::new()));
    let got_pong = Arc::new(AtomicUsize::new(0));
    let cl = closes.clone();
    let gp = got_pong.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let handshakes = handshakes.clone();
                let cl = cl.clone();
                let gp = gp.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        for (conn_id, dev, hs) in handshakes.iter().take(16) {
                            let o = Frame {
                                kind: FrameType::Open,
                                conn_id: *conn_id,
                                payload: dev.as_bytes().to_vec(),
                            }
                            .encode()
                            .unwrap();
                            let d = Frame {
                                kind: FrameType::Data,
                                conn_id: *conn_id,
                                payload: hs.clone(),
                            }
                            .encode()
                            .unwrap();
                            let _ = socket.send(AxumWsMessage::Binary(o.into())).await;
                            let _ = socket.send(AxumWsMessage::Binary(d.into())).await;
                        }
                        // Close conn 1 so live.len() drops to 15, allowing conn 17's OPEN to pass the 16-connection cap
                        // and specifically hit sessions_tx.try_send() == Full!
                        let c1 = Frame {
                            kind: FrameType::Close,
                            conn_id: 1,
                            payload: vec![],
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(c1.into())).await;
                        let (conn_id, dev, hs) = &handshakes[16];
                        let o = Frame {
                            kind: FrameType::Open,
                            conn_id: *conn_id,
                            payload: dev.as_bytes().to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let d = Frame {
                            kind: FrameType::Data,
                            conn_id: *conn_id,
                            payload: hs.clone(),
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(o.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(d.into())).await;
                        let _ = socket.send(AxumWsMessage::Text("ping".into())).await;

                        while let Some(Ok(msg)) = socket.recv().await {
                            match msg {
                                AxumWsMessage::Binary(bytes) => {
                                    if let Ok(frame) = Frame::decode(&bytes)
                                        && frame.kind == FrameType::Close
                                    {
                                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                        cl.lock().unwrap().insert(frame.conn_id, code);
                                    }
                                }
                                AxumWsMessage::Text(t) if t == "pong" => {
                                    gp.fetch_add(1, Ordering::SeqCst);
                                }
                                _ => {}
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let pins = Arc::new(MemoryPins::default());
    let (link, _rx_never_read) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        pins.clone(),
    );

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if closes.lock().unwrap().get(&17) == Some(&4008)
                && got_pong.load(Ordering::SeqCst) >= 1
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        pins.get("full-dev-17").is_none(),
        "rejected full-channel session must not be pinned"
    );

    tokio::time::timeout(Duration::from_millis(500), link.shutdown())
        .await
        .expect("shutdown must not deadlock when sessions_rx is full and unread");
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 16. Important 9: Closed connection cannot leak into reused conn_id
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_closed_connection_cannot_leak_into_reused_conn_id() {
    let signing = SigningKey::from_bytes((&[0x91u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    let make_dev = |seed: [u8; 32], dev_id: &str| {
        let (_, pk) = key_from_ikm(&seed);
        let token = signed_token(
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
            json!({
                "iss": base, "aud": "computer-id", "sub": "user-id",
                "device_id": dev_id, "device_pub_hash": crate::crypto::hash_b64(&pk),
                "scope": "computer:connect", "jti": unique_jti(dev_id),
                "iat": now, "exp": now + 60,
            }),
            &signing,
        );
        TestDeviceClient::create_handshake(
            &computer,
            "computer-id",
            &seed,
            &serde_json::to_vec(&json!({"access_pass": token})).unwrap(),
        )
    };
    let (_client_a, hs_a) = make_dev([0x92u8; 32], "dev-old-a");
    let (mut client_b, hs_b) = make_dev([0x93u8; 32], "dev-new-b");

    let (trigger_reuse_tx, trigger_reuse_rx) = tokio::sync::oneshot::channel::<()>();
    let trigger_rx = Arc::new(tokio::sync::Mutex::new(Some(trigger_reuse_rx)));
    let frames_for_conn7 = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let f7 = frames_for_conn7.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});

    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let hs_a = hs_a.clone();
                let hs_b = hs_b.clone();
                let trigger_rx = trigger_rx.clone();
                let f7 = f7.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let o_a = Frame {
                            kind: FrameType::Open,
                            conn_id: 7,
                            payload: b"dev-old-a".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let d_a = Frame {
                            kind: FrameType::Data,
                            conn_id: 7,
                            payload: hs_a,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(o_a.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(d_a.into())).await;

                        if let Some(rx) = trigger_rx.lock().await.take() {
                            let _ = rx.await;
                        }
                        // Close conn_id 7 and immediately reuse conn_id 7 for dev-new-b!
                        let close7 = Frame {
                            kind: FrameType::Close,
                            conn_id: 7,
                            payload: vec![],
                        }
                        .encode()
                        .unwrap();
                        let o_b = Frame {
                            kind: FrameType::Open,
                            conn_id: 7,
                            payload: b"dev-new-b".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let d_b = Frame {
                            kind: FrameType::Data,
                            conn_id: 7,
                            payload: hs_b,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(close7.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(o_b.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(d_b.into())).await;

                        while let Some(Ok(msg)) = socket.recv().await {
                            if let AxumWsMessage::Binary(bytes) = msg
                                && let Ok(frame) = Frame::decode(&bytes)
                                && frame.kind == FrameType::Data
                                && frame.conn_id == 7
                            {
                                f7.lock().unwrap().push(frame.payload);
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        Arc::new(MemoryPins::default()),
    );

    let mut session_a = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session_a.device_id, "dev-old-a");

    // Trigger relay CLOSE(7) + immediate OPEN(7, dev-new-b).
    let _ = trigger_reuse_tx.send(());

    let session_b = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session_b.device_id, "dev-new-b");

    // Old session's incoming is closed and outgoing is closed; any late send cannot reach Device B.
    assert!(session_a.incoming.recv().await.is_none());
    let _ = session_a.outgoing.send(b"SECRET-ONLY-FOR-A".to_vec()).await;
    // Wait briefly to confirm outgoing is closed after abort.
    tokio::time::timeout(Duration::from_secs(1), async {
        while !session_a.outgoing.is_closed() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        session_a
            .outgoing
            .send(b"STILL-ONLY-FOR-A".to_vec())
            .await
            .is_err()
    );

    // Now send from session_b and verify Device B's VERY FIRST message (seq 0) is "for-b".
    session_b.outgoing.send(b"for-b".to_vec()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while frames_for_conn7.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let captured = frames_for_conn7.lock().unwrap().clone();
    assert_eq!(captured.len(), 1);
    assert_eq!(client_b.open_c2d(&captured[0]), b"for-b");

    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 17. Minor 11: Unknown conn_id DATA frame does not drop other live devices
// ---------------------------------------------------------------------------

#[tokio::test]
async fn relay_unknown_conn_id_data_does_not_drop_other_live_devices() {
    let signing = SigningKey::from_bytes((&[0xa1u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    let seed = [0xa2u8; 32];
    let (_, pk) = key_from_ikm(&seed);
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "live-dev", "device_pub_hash": crate::crypto::hash_b64(&pk),
            "scope": "computer:connect", "jti": unique_jti("live-dev"),
            "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    let (mut client, hs) = TestDeviceClient::create_handshake(
        &computer,
        "computer-id",
        &seed,
        &serde_json::to_vec(&json!({"access_pass": token})).unwrap(),
    );
    let d2c_after = client.seal_d2c(b"still-connected");

    let closes = Arc::new(std::sync::Mutex::new(HashMap::<u32, u16>::new()));
    let replies = Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let cl = closes.clone();
    let rep = replies.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});

    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let hs = hs.clone();
                let d2c_after = d2c_after.clone();
                let cl = cl.clone();
                let rep = rep.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        // 1. Open valid conn 1.
                        let o1 = Frame {
                            kind: FrameType::Open,
                            conn_id: 1,
                            payload: b"live-dev".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let d1 = Frame {
                            kind: FrameType::Data,
                            conn_id: 1,
                            payload: hs,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(o1.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(d1.into())).await;

                        // 2. Open conn 2 with invalid handshake + a second pipelined DATA(2) + unsolicited DATA(999).
                        let o2 = Frame {
                            kind: FrameType::Open,
                            conn_id: 2,
                            payload: b"bad-dev".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let bad_hs = Frame {
                            kind: FrameType::Data,
                            conn_id: 2,
                            payload: vec![0; 10],
                        }
                        .encode()
                        .unwrap();
                        let late_data2 = Frame {
                            kind: FrameType::Data,
                            conn_id: 2,
                            payload: vec![1, 2, 3],
                        }
                        .encode()
                        .unwrap();
                        let unknown_data = Frame {
                            kind: FrameType::Data,
                            conn_id: 999,
                            payload: vec![4, 5, 6],
                        }
                        .encode()
                        .unwrap();
                        for raw in [o2, bad_hs, late_data2, unknown_data] {
                            let _ = socket.send(AxumWsMessage::Binary(raw.into())).await;
                        }

                        // 3. Send valid application message on conn 1 to prove socket stayed alive!
                        let app1 = Frame {
                            kind: FrameType::Data,
                            conn_id: 1,
                            payload: d2c_after,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(app1.into())).await;

                        while let Some(Ok(msg)) = socket.recv().await {
                            if let AxumWsMessage::Binary(bytes) = msg
                                && let Ok(frame) = Frame::decode(&bytes)
                            {
                                match frame.kind {
                                    FrameType::Close => {
                                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                        cl.lock().unwrap().insert(frame.conn_id, code);
                                    }
                                    FrameType::Data if frame.conn_id == 1 => {
                                        rep.lock().unwrap().push(frame.payload);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        Arc::new(MemoryPins::default()),
    );

    let mut session = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let msg = tokio::time::timeout(Duration::from_secs(3), session.incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg, b"still-connected");
    session.outgoing.send(b"pong-live".to_vec()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while replies.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(client.open_c2d(&replies.lock().unwrap()[0]), b"pong-live");
    assert_eq!(closes.lock().unwrap().get(&2), Some(&4400));
    assert_eq!(link.status(), LinkStatus::Online);

    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

// ---------------------------------------------------------------------------
// 18. Minor 13: Handshake plaintext Zeroizing wipes bytes on drop
// ---------------------------------------------------------------------------

#[test]
fn handshake_plaintext_and_payload_are_zeroizing_and_strict() {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(v["computer_public_key_hex"].as_str().unwrap()),
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let opened =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    let payload: crate::relay::HandshakePayload =
        serde_json::from_slice(&opened.plaintext).unwrap();
    assert!(!payload.access_pass.is_empty());
    // Type-level check: opened.plaintext is Zeroizing<Vec<u8>>.
    let mut owned_plaintext: zeroize::Zeroizing<Vec<u8>> = opened.plaintext;
    owned_plaintext.zeroize();
    assert!(owned_plaintext.iter().all(|&b| b == 0));

    // Non-object JSON and missing access_pass fail parsing cleanly.
    assert!(serde_json::from_slice::<crate::relay::HandshakePayload>(b"[]").is_err());
    assert!(serde_json::from_slice::<crate::relay::HandshakePayload>(b"\"str\"").is_err());
    assert!(serde_json::from_slice::<crate::relay::HandshakePayload>(b"{}").is_err());
}

// ---------------------------------------------------------------------------
// Review minors: bounded socket writes, jti rollback, oversized 401, claims parse
// ---------------------------------------------------------------------------

/// A relay that completes one handshake and then never reads again, so the
/// computer's socket writes block. Returns the link, the accepted session, and
/// a counter of relay connections.
async fn link_to_stalled_peer(
    write_timeout: Option<Duration>,
) -> (Link, Session, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let signing = SigningKey::from_bytes((&[0xA1u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());
    let seed = [0xA2u8; 32];
    let (_, pk) = key_from_ikm(&seed);
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
        json!({
            "iss": base, "aud": "computer-id", "sub": "user-id",
            "device_id": "stall-dev", "device_pub_hash": crate::crypto::hash_b64(&pk),
            "scope": "computer:connect", "jti": unique_jti("stall"),
            "iat": now, "exp": now + 60,
        }),
        &signing,
    );
    let hs = make_handshake(&computer, "stall-dev", &seed, &token);
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});
    let connections = Arc::new(AtomicUsize::new(0));
    let counter = connections.clone();
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let hs = hs.clone();
                let counter = counter.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        let open = Frame {
                            kind: FrameType::Open,
                            conn_id: 1,
                            payload: b"stall-dev".to_vec(),
                        }
                        .encode()
                        .unwrap();
                        let data = Frame {
                            kind: FrameType::Data,
                            conn_id: 1,
                            payload: hs,
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
                        // Never read. The computer's next socket write has to block.
                        std::future::pending::<()>().await;
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut cfg = ConnectConfig::new(base.parse().unwrap()).unwrap();
    if let Some(timeout) = write_timeout {
        cfg = cfg.with_ws_write_timeout(timeout);
    }
    let (link, mut rx) = Link::start(
        cfg,
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        Arc::new(MemoryPins::default()),
    );
    let session = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    (link, session, connections, server)
}

/// Sends large messages until the outgoing queue stays full, which only
/// happens once the connection task is stuck inside a socket write.
async fn fill_until_the_socket_write_blocks(session: &Session) {
    let outgoing = session.outgoing.clone();
    tokio::spawn(async move {
        loop {
            if outgoing.send(vec![0x61; 1_000_000]).await.is_err() {
                return;
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if session.outgoing.try_send(vec![0x62; 1_000_000]).is_err() {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if session.outgoing.try_send(vec![0x63; 256]).is_err() {
                    break;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("outbound queue never stayed full; the peer did not block a socket write");
}

#[tokio::test]
async fn relay_shutdown_interrupts_a_socket_write_to_a_stalled_peer() {
    // The default 30 second write bound is in force, so only the stop signal
    // can end the blocked write this quickly.
    let (link, session, connections, server) = link_to_stalled_peer(None).await;
    fill_until_the_socket_write_blocks(&session).await;
    assert_eq!(link.status(), LinkStatus::Online);
    tokio::time::timeout(Duration::from_secs(2), link.shutdown())
        .await
        .expect("shutdown waited for a socket write to a peer that stopped reading");
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_gives_up_on_a_socket_write_that_exceeds_the_write_timeout() {
    let (link, session, connections, server) =
        link_to_stalled_peer(Some(Duration::from_millis(400))).await;
    fill_until_the_socket_write_blocks(&session).await;
    // Without any shutdown, the stuck write ends and the link reconnects.
    tokio::time::timeout(Duration::from_secs(6), async {
        while connections.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the link stayed inside a socket write to a peer that stopped reading");
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn relay_full_sessions_channel_rolls_back_jti_for_a_later_retry() {
    let signing = SigningKey::from_bytes((&[0xB1u8; 32]).into()).unwrap();
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());

    let mut handshakes = Vec::new();
    for i in 1u32..=17 {
        let seed = [i as u8 + 140; 32];
        let (_, pk) = key_from_ikm(&seed);
        let dev = format!("retry-dev-{i}");
        let token = signed_token(
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"k"}),
            json!({
                "iss": base, "aud": "computer-id", "sub": "user-id",
                "device_id": dev, "device_pub_hash": crate::crypto::hash_b64(&pk),
                "scope": "computer:connect", "jti": unique_jti(&dev),
                "iat": now, "exp": now + 60,
            }),
            &signing,
        );
        handshakes.push((i, dev, make_handshake(&computer, "d", &seed, &token)));
    }

    let closes = Arc::new(std::sync::Mutex::new(Vec::<(u32, u16)>::new()));
    let (retry_tx, retry_rx) = tokio::sync::watch::channel(false);
    let cl = closes.clone();
    let jwks = json!({"keys": [jwk_json(&signing, "k")]});
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(move || {
                let jwks = jwks.clone();
                async move { Json(jwks) }
            }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let handshakes = handshakes.clone();
                let cl = cl.clone();
                let mut retry_rx = retry_rx.clone();
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        for (conn_id, dev, hs) in handshakes.iter().take(16) {
                            let open = Frame {
                                kind: FrameType::Open,
                                conn_id: *conn_id,
                                payload: dev.as_bytes().to_vec(),
                            }
                            .encode()
                            .unwrap();
                            let data = Frame {
                                kind: FrameType::Data,
                                conn_id: *conn_id,
                                payload: hs.clone(),
                            }
                            .encode()
                            .unwrap();
                            let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                            let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
                        }
                        let close_first = Frame {
                            kind: FrameType::Close,
                            conn_id: 1,
                            payload: vec![],
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send(AxumWsMessage::Binary(close_first.into())).await;
                        let (conn_id, dev, hs) = &handshakes[16];
                        let send_seventeen = |conn_id: u32, dev: &str, hs: &[u8]| {
                            let open = Frame {
                                kind: FrameType::Open,
                                conn_id,
                                payload: dev.as_bytes().to_vec(),
                            }
                            .encode()
                            .unwrap();
                            let data = Frame {
                                kind: FrameType::Data,
                                conn_id,
                                payload: hs.to_vec(),
                            }
                            .encode()
                            .unwrap();
                            (open, data)
                        };
                        let (open, data) = send_seventeen(*conn_id, dev, hs);
                        let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                        let _ = socket.send(AxumWsMessage::Binary(data.into())).await;

                        // Read closes while waiting. The resend happens only after the
                        // test has observed 4008 and freed a session slot.
                        let mut resent = false;
                        loop {
                            tokio::select! {
                                changed = retry_rx.changed(), if !resent => {
                                    if changed.is_err() {
                                        break;
                                    }
                                    resent = true;
                                    let (conn_id, dev, hs) = &handshakes[16];
                                    let (open, data) = send_seventeen(*conn_id, dev, hs);
                                    let _ = socket.send(AxumWsMessage::Binary(open.into())).await;
                                    let _ = socket.send(AxumWsMessage::Binary(data.into())).await;
                                }
                                msg = socket.recv() => {
                                    let Some(Ok(msg)) = msg else { break };
                                    if let AxumWsMessage::Binary(bytes) = msg
                                        && let Ok(frame) = Frame::decode(&bytes)
                                        && frame.kind == FrameType::Close
                                    {
                                        let code = CloseFrame::decode(&frame.payload).unwrap().code;
                                        cl.lock().unwrap().push((frame.conn_id, code));
                                    }
                                }
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let pins = Arc::new(MemoryPins::default());
    let (link, mut rx) = Link::start(
        ConnectConfig::new(base.parse().unwrap()).unwrap(),
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        computer,
        pins.clone(),
    );

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if closes
                .lock()
                .unwrap()
                .iter()
                .any(|(id, code)| *id == 17 && *code == 4008)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("conn 17 was not refused while the sessions channel was full");
    assert!(pins.get("retry-dev-17").is_none());

    let _freed = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    retry_tx.send(true).unwrap();

    let retried = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let session = rx.recv().await.unwrap();
            if session.device_id == "retry-dev-17" {
                break session;
            }
        }
    })
    .await
    .expect("replayed handshake was refused; jti was not rolled back");
    assert_eq!(retried.device_id, "retry-dev-17");
    assert!(
        pins.get("retry-dev-17").is_some(),
        "a delivered retry must pin the device key"
    );
    assert!(
        !closes
            .lock()
            .unwrap()
            .iter()
            .any(|(id, code)| *id == 17 && *code == 4401),
        "rolled-back jti must not be treated as a replay"
    );

    link.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn push_oversized_unauthorized_body_is_unlinked() {
    use web_push_native::{Auth, p256::SecretKey};
    let secret = SecretKey::from_slice(&[9u8; 32]).unwrap();
    let public = secret.public_key().to_sec1_bytes();
    let _auth = Auth::clone_from_slice(&[3u8; 16]);
    let subscription = PushKeys {
        endpoint: "https://updates.push.services.mozilla.com/wpush/v1/test"
            .parse()
            .unwrap(),
        p256dh: URL_SAFE_NO_PAD.encode(public),
        auth: URL_SAFE_NO_PAD.encode([3u8; 16]),
    };
    let link = ComputerLink {
        computer_id: "computer-id".into(),
        user_id: "user-id".into(),
        credential: "credential-secret".into(),
    };
    let app = Router::new().route(
        "/v1/push/send",
        post(|| async {
            (
                StatusCode::UNAUTHORIZED,
                "x".repeat(MAX_HTTP_RESPONSE_BYTES + 1024),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let config = ConnectConfig::new(url.parse().unwrap()).unwrap();
    let err = send_push(
        &config,
        &link,
        "device-id",
        &subscription,
        b"notice",
        60,
        Urgency::Normal,
    )
    .await
    .unwrap_err();
    assert_eq!(err, LinkError::Unlinked);
    server.abort();
    let _ = server.await;
}

#[test]
fn access_pass_claims_parse_goes_through_parse_claims() {
    let signing = SigningKey::from_bytes((&[0xC1u8; 32]).into()).unwrap();
    let jwk = make_jwk(&signing, "kid-parse");
    let verifier = AccessPassVerifier::new();
    let now = now_unix_secs().max(AccessPassVerifier::process_started_secs());
    let bindings = AccessPassBindings {
        expected_issuer: "https://connect.example",
        expected_computer_id: "computer",
        expected_user_id: "user",
        expected_device_id: "device",
        expected_device_pub_hash: "1234567890123456789012345678901234567890123",
    };
    let token = signed_token(
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid-parse"}),
        json!({
            "iss": bindings.expected_issuer,
            "aud": bindings.expected_computer_id,
            "sub": bindings.expected_user_id,
            "device_id": bindings.expected_device_id,
            "device_pub_hash": bindings.expected_device_pub_hash,
            "scope": "computer:connect",
            "jti": unique_jti("parse-claims"),
            "iat": now,
            "exp": now + 60,
        }),
        &signing,
    );
    let _ = crate::crypto::take_parse_claims_calls();
    verifier
        .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
        .unwrap();
    let calls = crate::crypto::take_parse_claims_calls();
    assert!(
        calls >= 1,
        "claims must be parsed by parse_claims, calls={calls}"
    );
}

/// A relay that accepts the computer's socket and answers pings like the edge does
/// (`answer_pings`), or goes silent while keeping the connection open (a half-open link
/// after a sleep or a network change). Counts the sockets and the pings it gets.
async fn keepalive_relay(
    answer_pings: bool,
) -> (
    String,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let sockets = Arc::new(AtomicUsize::new(0));
    let pings = Arc::new(AtomicUsize::new(0));
    let (s, p) = (sockets.clone(), pings.clone());
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route(
            "/.well-known/jwks.json",
            get(|| async { Json(json!({"keys": []})) }),
        )
        .route(
            "/v1/relay/computer",
            get(move |ws: WebSocketUpgrade| {
                let (s, p) = (s.clone(), p.clone());
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        s.fetch_add(1, Ordering::SeqCst);
                        while let Some(Ok(msg)) = socket.recv().await {
                            if matches!(&msg, AxumWsMessage::Text(t) if *t == "ping") {
                                p.fetch_add(1, Ordering::SeqCst);
                                if answer_pings {
                                    let _ = socket.send(AxumWsMessage::Text("pong".into())).await;
                                }
                            }
                        }
                    })
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, sockets, pings, server)
}

fn keepalive_link(base: &str) -> Link {
    let cfg = ConnectConfig::new(base.parse().unwrap())
        .unwrap()
        .with_ws_keepalive(Duration::from_millis(100), Duration::from_millis(400));
    let (link, _rx) = Link::start(
        cfg,
        ComputerLink {
            computer_id: "computer-id".into(),
            user_id: "user-id".into(),
            credential: "credential-secret".into(),
        },
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    link
}

#[tokio::test]
async fn a_silent_relay_is_left_and_dialled_again() {
    let (base, sockets, pings, server) = keepalive_relay(false).await;
    let link = keepalive_link(&base);
    tokio::time::timeout(Duration::from_secs(10), async {
        while sockets.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a link that hears nothing must drop the socket and connect again");
    assert!(
        pings.load(Ordering::SeqCst) >= 1,
        "the computer pings the relay"
    );
    link.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn a_relay_that_answers_pings_keeps_one_link() {
    let (base, sockets, pings, server) = keepalive_relay(true).await;
    let link = keepalive_link(&base);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(link.status(), LinkStatus::Online) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("online");
    // Five silence limits: only the pongs keep it alive.
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert_eq!(
        sockets.load(Ordering::SeqCst),
        1,
        "an answered link is kept"
    );
    assert!(matches!(link.status(), LinkStatus::Online));
    assert!(pings.load(Ordering::SeqCst) >= 10, "a ping every interval");
    link.shutdown().await;
    server.abort();
}
