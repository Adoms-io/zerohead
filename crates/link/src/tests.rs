use super::*;
use crate::crypto::{Jwk, SecureChannel, key_from_ikm};
use axum::{Json, extract::State};
use axum::{
    extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    response::IntoResponse,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn vector(path: &str) -> Value {
    serde_json::from_str(match path {
        "keys" => include_str!("../../../connect/protocol/vectors/key-generation.json"),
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

fn make_handshake(
    computer: &ComputerKeys,
    _device_id: &str,
    sender_ikm: &[u8],
    token: &str,
) -> Vec<u8> {
    let plaintext = serde_json::to_vec(&json!({"access_pass":token})).unwrap();
    make_handshake_plaintext(computer, sender_ikm, &plaintext)
}

fn make_handshake_plaintext(
    computer: &ComputerKeys,
    sender_ikm: &[u8],
    plaintext: &[u8],
) -> Vec<u8> {
    use hpke::{
        Deserializable, OpModeS, Serializable,
        aead::AesGcm256,
        kdf::HkdfSha256,
        kem::{DhP256HkdfSha256, Kem},
        setup_sender,
    };
    let (sk_s, pk_s) = DhP256HkdfSha256::derive_keypair(sender_ikm);
    let pk_r = <DhP256HkdfSha256 as Kem>::PublicKey::from_bytes(&computer.public_key).unwrap();
    let info = format!("zerohead-connect-e2ee-v1:{}", computer_id_for_test());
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
    aad
}
fn computer_id_for_test() -> &'static str {
    "computer-id"
}

#[test]
fn deterministic_key_generation_vector_matches() {
    let v = vector("keys");
    for entry in [&v["computer_key"], &v["device_key"]] {
        let (sk, pk) = key_from_ikm(&hexbytes(entry["ikm_hex"].as_str().unwrap()));
        assert_eq!(hex::encode(sk), entry["private_key_hex"].as_str().unwrap());
        assert_eq!(hex::encode(&pk), entry["public_key_hex"].as_str().unwrap());
        assert_eq!(b64(&pk), entry["public_key_base64url"].as_str().unwrap());
    }
}

#[test]
fn committed_session_vectors_match_both_directions_and_wrong_sender_fails() {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: hexbytes(v["computer_public_key_hex"].as_str().unwrap()),
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let (pending, plain, pk_s) =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    assert_eq!(
        hex::encode(pk_s),
        v["device_public_key_hex"].as_str().unwrap()
    );
    assert_eq!(
        String::from_utf8(plain).unwrap(),
        v["handshake_message_0"]["plaintext_utf8"].as_str().unwrap()
    );
    let mut channel = pending.finish().unwrap();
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
    let mut wrong = keys.clone();
    wrong.private_key = hexbytes(v["device_private_key_hex"].as_str().unwrap());
    assert!(
        SecureChannel::open_handshake(&wrong, v["computer_id"].as_str().unwrap(), &frame).is_err()
    );
}

#[test]
fn sequence_tamper_oversize_and_close_wipe_channel() {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: vec![],
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let (pending, _, _) =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    let mut channel = pending.finish().unwrap();
    let mut wrong = hexbytes(
        v["device_to_computer_messages"][0]["wire_frame_hex"]
            .as_str()
            .unwrap(),
    );
    wrong[7] = 2;
    assert!(channel.open_device_message(&wrong).is_err());
    assert!(channel.open_device_message(&wrong).is_err());
    let (pending, _, _) =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    let mut channel = pending.finish().unwrap();
    let mut tampered = hexbytes(
        v["device_to_computer_messages"][0]["wire_frame_hex"]
            .as_str()
            .unwrap(),
    );
    *tampered.last_mut().unwrap() ^= 1;
    assert!(channel.open_device_message(&tampered).is_err());
    assert!(channel.seal_computer_message(b"x").is_err());
    let (pending, _, _) =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    let mut channel = pending.finish().unwrap();
    assert!(channel.seal_computer_message(&vec![0; 1_048_553]).is_err());
    assert!(channel.seal_computer_message(b"x").is_err());
}

#[test]
fn sequence_counter_overflow_wipes_channel_without_reusing_nonce() {
    let v = vector("session");
    let keys = ComputerKeys {
        private_key: hexbytes(v["computer_private_key_hex"].as_str().unwrap()),
        public_key: vec![],
    };
    let frame = hexbytes(v["handshake_message_0"]["wire_frame_hex"].as_str().unwrap());
    let (pending, _, _) =
        SecureChannel::open_handshake(&keys, v["computer_id"].as_str().unwrap(), &frame).unwrap();
    let mut channel = pending.finish().unwrap();
    channel.force_sequences_for_test(1, u64::MAX);
    assert!(channel.seal_computer_message(b"at max sequence").is_err());
    assert!(channel.seal_computer_message(b"retry must fail").is_err());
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

#[test]
fn verifier_enforces_bindings_signature_integer_times_replay_and_restart() {
    let signing = SigningKey::from_bytes((&[7u8; 32]).into()).unwrap();
    let public = signing.verifying_key().to_encoded_point(false);
    let jwk = Jwk {
        kty: "EC".into(),
        crv: "P-256".into(),
        kid: "kid".into(),
        x: URL_SAFE_NO_PAD.encode(public.x().unwrap()),
        y: URL_SAFE_NO_PAD.encode(public.y().unwrap()),
        alg: Some("ES256".into()),
        use_: Some("sig".into()),
    };
    let bindings = AccessPassBindings {
        expected_issuer: "https://connect.example",
        expected_computer_id: "computer",
        expected_user_id: "user",
        expected_device_id: "device",
        expected_device_pub_hash: "1234567890123456789012345678901234567890123",
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let header = json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"kid"});
    let claims = json!({"iss":bindings.expected_issuer,"aud":bindings.expected_computer_id,"sub":bindings.expected_user_id,"device_id":bindings.expected_device_id,"device_pub_hash":bindings.expected_device_pub_hash,"scope":"computer:connect","jti":"once","iat":now,"exp":now+60});
    let verifier = AccessPassVerifier::new();
    let token = signed_token(header.clone(), claims.clone(), &signing);
    verifier
        .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
        .unwrap();
    assert!(
        verifier
            .verify(&token, std::slice::from_ref(&jwk), &bindings, now, 0)
            .is_err()
    );
    let racing = AccessPassVerifier::new();
    let accepted = AtomicUsize::new(0);
    let mut race_claims = claims.clone();
    race_claims["jti"] = json!("racing");
    race_claims["iat"] = json!(now + 1);
    race_claims["exp"] = json!(now + 61);
    let race_token = signed_token(header.clone(), race_claims, &signing);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                if racing
                    .verify(
                        &race_token,
                        std::slice::from_ref(&jwk),
                        &bindings,
                        now + 1,
                        0,
                    )
                    .is_ok()
                {
                    accepted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
    let mut fractional = claims.clone();
    fractional["iat"] = json!(now as f64 + 0.5);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), fractional, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let mut integral_floats = claims.clone();
    integral_floats["jti"] = json!("integral-floats");
    integral_floats["iat"] = json!(now as f64);
    integral_floats["exp"] = json!((now + 60) as f64);
    AccessPassVerifier::new()
        .verify(
            &signed_token(header.clone(), integral_floats, &signing),
            std::slice::from_ref(&jwk),
            &bindings,
            now,
            0,
        )
        .expect("JSON numbers with an integral decimal part satisfy the protocol");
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
            AccessPassVerifier::new()
                .verify(&token, std::slice::from_ref(&jwk), &incomplete, now, 0)
                .is_err()
        );
    }
    for field in ["iat", "exp", "jti", "sub", "device_id", "scope"] {
        let mut missing = claims.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            AccessPassVerifier::new()
                .verify(
                    &signed_token(header.clone(), missing, &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0
                )
                .is_err(),
            "missing {field} rejected"
        );
    }
    for malformed in ["", "a.b", "..", "not-a-jws", "e30.e30.A"] {
        assert!(
            AccessPassVerifier::new()
                .verify(malformed, std::slice::from_ref(&jwk), &bindings, now, 0)
                .is_err()
        );
    }
    let (prefix, _) = token.rsplit_once('.').unwrap();
    let malformed_signature = format!("{prefix}.{}", URL_SAFE_NO_PAD.encode([0u8; 63]));
    assert!(
        AccessPassVerifier::new()
            .verify(
                &malformed_signature,
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let mut incompatible = jwk.clone();
    incompatible.use_ = Some("enc".into());
    assert!(
        AccessPassVerifier::new()
            .verify(&token, &[incompatible], &bindings, now, 0)
            .is_err()
    );
    for (field, value) in [("kty", "RSA"), ("crv", "P-384"), ("alg", "RS256")] {
        let mut incompatible = jwk.clone();
        match field {
            "kty" => incompatible.kty = value.into(),
            "crv" => incompatible.crv = value.into(),
            _ => incompatible.alg = Some(value.into()),
        }
        assert!(
            AccessPassVerifier::new()
                .verify(&token, &[incompatible], &bindings, now, 0)
                .is_err(),
            "incompatible JWK {field} rejected"
        );
    }
    let mut wrong = claims.clone();
    wrong["aud"] = json!([bindings.expected_computer_id]);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), wrong, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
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
        ("exp", json!(now + 301)),
        ("iat", json!(now - 1)),
        ("exp", json!(now)),
        ("iat", json!(now + 60)),
        ("exp", json!("later")),
    ] {
        let mut invalid = claims.clone();
        invalid[field] = value;
        assert!(
            AccessPassVerifier::new()
                .verify(
                    &signed_token(header.clone(), invalid, &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0
                )
                .is_err(),
            "claim {field} should reject"
        );
    }
    let mut expired = claims.clone();
    expired["iat"] = json!(now + 1);
    expired["exp"] = json!(now + 2);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), expired, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now + 2,
                0
            )
            .is_err()
    );
    let mut future = claims.clone();
    future["iat"] = json!(now + 1);
    future["exp"] = json!(now + 61);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), future, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let invalid_headers = [
        json!({"alg":"none","typ":"zerohead-access-pass+jwt","kid":"kid"}),
        json!({"alg":"ES256","typ":"JWT","kid":"kid"}),
        json!({"alg":"ES256","kid":"kid"}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt"}),
        json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"unknown"}),
    ];
    for invalid_header in invalid_headers {
        assert!(
            AccessPassVerifier::new()
                .verify(
                    &signed_token(invalid_header, claims.clone(), &signing),
                    std::slice::from_ref(&jwk),
                    &bindings,
                    now,
                    0
                )
                .is_err()
        );
    }
    let bad_signature = format!(
        "{}.{}",
        token.rsplit_once('.').unwrap().0,
        URL_SAFE_NO_PAD.encode([0u8; 64])
    );
    assert!(
        AccessPassVerifier::new()
            .verify(
                &bad_signature,
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let mut no_jti = claims.clone();
    no_jti["jti"] = json!("");
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), no_jti, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let mut fractional_exp = claims.clone();
    fractional_exp["exp"] = json!(now as f64 + 60.5);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header.clone(), fractional_exp, &signing),
                std::slice::from_ref(&jwk),
                &bindings,
                now,
                0
            )
            .is_err()
    );
    let mut old = claims;
    old["jti"] = json!("old");
    old["iat"] = json!(now.saturating_sub(100));
    old["exp"] = json!(now + 60);
    assert!(
        AccessPassVerifier::new()
            .verify(
                &signed_token(header, old, &signing),
                &[jwk],
                &bindings,
                now,
                0
            )
            .is_err()
    );
}

#[test]
fn secret_types_redact_debug_and_errors() {
    let login = DeviceLogin {
        device_code: "device-secret".into(),
        user_code: "ABCD1234".into(),
        verification_uri: "https://example.com/device".parse().unwrap(),
        verification_uri_complete: "https://example.com/device?user_code=ABCD1234"
            .parse()
            .unwrap(),
        expires_in: 900,
        interval: 5,
        poll_state: super::new_poll_state(),
    };
    assert!(!format!("{login:?}").contains("device-secret"));
    assert!(!format!("{login:?}").contains("ABCD1234"));
    let session = AccountSession {
        token: "account-secret".into(),
        expires_in: 10,
    };
    assert!(!format!("{session:?}").contains("account-secret"));
    let keys = generate_computer_keys();
    assert!(!format!("{keys:?}").contains(&b64(keys.private_key_bytes())));
    let link = ComputerLink {
        computer_id: "id".into(),
        user_id: "user".into(),
        credential: "credential-secret".into(),
    };
    assert!(!format!("{link:?}").contains("credential-secret"));
    let push = PushKeys {
        endpoint: "https://push.example/secret".parse().unwrap(),
        p256dh: "pubsecret".into(),
        auth: "authsecret".into(),
    };
    assert!(!format!("{push:?}").contains("authsecret"));
    assert!(!format!("{}", LinkError::Rejected).contains("credential-secret"));
}

#[derive(Clone)]
struct FakeHttp {
    polls: Arc<AtomicUsize>,
    mode: &'static str,
}
async fn fake_code(State(state): State<FakeHttp>) -> Json<Value> {
    Json(
        json!({"device_code":state.mode,"user_code":"CODE1234","verification_uri":"http://127.0.0.1/device","verification_uri_complete":"http://127.0.0.1/device?user_code=CODE1234","expires_in":900,"interval":1}),
    )
}
async fn fake_token(
    State(state): State<FakeHttp>,
    Json(body): Json<Value>,
) -> (axum::http::StatusCode, Json<Value>) {
    assert_eq!(body["client_id"], "zerohead-server");
    assert_eq!(
        body["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );
    match state.mode {
        "deny" => (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":"access_denied"})),
        ),
        "expired" => (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":"expired_token"})),
        ),
        "slow" => (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":"slow_down"})),
        ),
        "ok" if state.polls.fetch_add(1, Ordering::SeqCst) == 0 => (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":"authorization_pending"})),
        ),
        _ => (
            axum::http::StatusCode::OK,
            Json(json!({"access_token":"session-secret","expires_in":604800})),
        ),
    }
}
async fn fake_register(Json(body): Json<Value>) -> (axum::http::StatusCode, Json<Value>) {
    if body["name"] == "limit" {
        return (
            axum::http::StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":"plan_limit_exceeded"}})),
        );
    }
    assert_eq!(body["name"], "test computer");
    assert_eq!(body["public_key"].as_str().unwrap().len(), 87);
    (
        axum::http::StatusCode::CREATED,
        Json(
            json!({"computer":{"id":"computer-id","user_id":"user-id"},"credential":"credential-secret"}),
        ),
    )
}
async fn fake_unlink(headers: axum::http::HeaderMap) -> (axum::http::StatusCode, Json<Value>) {
    assert_eq!(headers["authorization"], "Bearer session-secret");
    (
        axum::http::StatusCode::OK,
        Json(json!({"unlinked":true,"computer_id":"computer-id"})),
    )
}
async fn fake_server(mode: &'static str) -> (ConnectConfig, tokio::task::JoinHandle<()>, FakeHttp) {
    use axum::{
        Router,
        routing::{delete, post},
    };
    let state = FakeHttp {
        polls: Arc::new(AtomicUsize::new(0)),
        mode,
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
    (ConnectConfig::new(url.parse().unwrap()), task, state)
}

#[tokio::test]
async fn device_code_and_link_routes_use_local_fake_service() {
    let (cfg, server, state) = fake_server("ok").await;
    let login = start_device_login(&cfg).await.unwrap();
    assert_eq!(login.user_code, "CODE1234");
    login.poll_state.lock().await.next_poll = Some(tokio::time::Instant::now());
    assert_eq!(
        poll_device_login(&cfg, &login).await.unwrap(),
        LoginPoll::Pending
    );
    login.poll_state.lock().await.next_poll = Some(tokio::time::Instant::now());
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected approval")
    };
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
    assert_eq!(state.polls.load(Ordering::SeqCst), 2);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn device_code_poll_maps_slow_down_denied_and_expired() {
    for (mode, expected) in [
        ("slow", LoginPoll::SlowDown),
        ("deny", LoginPoll::Denied),
        ("expired", LoginPoll::Expired),
    ] {
        let (cfg, server, _) = fake_server(mode).await;
        let login = start_device_login(&cfg).await.unwrap();
        login.poll_state.lock().await.next_poll = Some(tokio::time::Instant::now());
        assert_eq!(poll_device_login(&cfg, &login).await.unwrap(), expected);
        if mode == "slow" {
            assert_eq!(login.poll_state.lock().await.interval, 6)
        }
        server.abort();
        let _ = server.await;
    }
}

#[derive(Clone)]
struct FakeRelay {
    connections: Arc<AtomicUsize>,
    authorized: Arc<AtomicUsize>,
    pongs: Arc<AtomicUsize>,
}
async fn fake_me(headers: axum::http::HeaderMap) -> impl IntoResponse {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        == Some("Bearer credential-secret")
    {
        Json(json!({"computer":{"user_id":"user-id"}})).into_response()
    } else {
        (
            axum::http::StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"code":"unauthenticated"}})),
        )
            .into_response()
    }
}
async fn fake_jwks() -> Json<Value> {
    Json(json!({"keys":[]}))
}
async fn fake_relay_socket(
    State(state): State<FakeRelay>,
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        != Some("Bearer credential-secret")
    {
        return (axum::http::StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    state.authorized.fetch_add(1, Ordering::SeqCst);
    let n = state.connections.fetch_add(1, Ordering::SeqCst) + 1;
    let pongs = state.pongs.clone();
    ws.on_upgrade(move |socket| async move {
        close_fake_socket(socket, if n == 1 { 4001 } else { 4003 }, pongs).await
    })
    .into_response()
}
async fn close_fake_socket(mut socket: WebSocket, code: u16, pongs: Arc<AtomicUsize>) {
    let _ = socket.send(Message::Text("ping".into())).await;
    if let Some(Ok(Message::Text(reply))) = socket.recv().await
        && reply == "pong"
    {
        pongs.fetch_add(1, Ordering::SeqCst);
    }
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: "test".into(),
        })))
        .await;
}
#[derive(Default)]
struct MemoryPins(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
impl DevicePins for MemoryPins {
    fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(id).cloned()
    }
    fn pin(&self, id: &str, key: &[u8]) {
        self.0.lock().unwrap().insert(id.into(), key.into());
    }
}

#[tokio::test]
async fn relay_uses_credential_reconnects_after_replacement_and_stops_when_unlinked() {
    use axum::{Router, routing::get};
    let relay = FakeRelay {
        connections: Arc::new(AtomicUsize::new(0)),
        authorized: Arc::new(AtomicUsize::new(0)),
        pongs: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .route("/v1/computers/me", get(fake_me))
        .route("/.well-known/jwks.json", get(fake_jwks))
        .route("/v1/relay/computer", get(fake_relay_socket))
        .with_state(relay.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let config = ConnectConfig::new(base.parse().unwrap());
    let link = ComputerLink {
        computer_id: "computer-id".into(),
        user_id: "user-id".into(),
        credential: "credential-secret".into(),
    };
    let (connection, _sessions) = Link::start(
        config,
        link,
        generate_computer_keys(),
        Arc::new(MemoryPins::default()),
    );
    tokio::time::timeout(std::time::Duration::from_secs(6), async {
        loop {
            if connection.status() == LinkStatus::Unlinked {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap();
    assert_eq!(relay.connections.load(Ordering::SeqCst), 2);
    assert_eq!(relay.authorized.load(Ordering::SeqCst), 2);
    assert_eq!(relay.pongs.load(Ordering::SeqCst), 2);
    connection.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[derive(Clone)]
struct FakePush {
    body: Arc<std::sync::Mutex<Option<Value>>>,
    result: &'static str,
}
async fn fake_push(
    State(state): State<FakePush>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> (axum::http::StatusCode, Json<Value>) {
    assert_eq!(
        headers.get("authorization").unwrap(),
        "Bearer credential-secret"
    );
    *state.body.lock().unwrap() = Some(body);
    match state.result {
        "gone" => (
            axum::http::StatusCode::GONE,
            Json(json!({"error":{"code":"push_subscription_gone"}})),
        ),
        "reject" => (
            axum::http::StatusCode::NOT_FOUND,
            Json(json!({"error":{"code":"push_subscription_not_found"}})),
        ),
        _ => (
            axum::http::StatusCode::OK,
            Json(json!({"delivered":true,"status":201})),
        ),
    }
}

#[tokio::test]
async fn push_payload_is_rfc8291_encrypted_and_outcomes_map() {
    use axum::Router;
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
    for (mode, expected) in [
        ("ok", PushOutcome::Sent { status: 201 }),
        ("gone", PushOutcome::SubscriptionGone),
        ("reject", PushOutcome::Rejected),
    ] {
        let state = FakePush {
            body: Arc::new(std::sync::Mutex::new(None)),
            result: mode,
        };
        let app = Router::new()
            .route("/v1/push/send", axum::routing::post(fake_push))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = ConnectConfig::new(url.parse().unwrap());
        let result = send_push(
            &config,
            &link,
            "device-id",
            &subscription,
            b"private notice",
            300,
            Urgency::High,
        )
        .await
        .unwrap();
        assert_eq!(result, expected);
        let body = state.body.lock().unwrap().clone().unwrap();
        assert_eq!(body["device_id"], "device-id");
        assert_eq!(body["ttl"], 300);
        assert_eq!(body["urgency"], "high");
        if mode == "ok" {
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

#[derive(Clone)]
struct SecureRelay {
    handshakes: Arc<Vec<(u32, String, Vec<u8>)>>,
    jwks: Value,
    not_before: u64,
    jwks_requests: Arc<AtomicUsize>,
    data_count: Arc<AtomicUsize>,
    close_codes: Arc<std::sync::Mutex<Vec<u16>>>,
}
async fn secure_jwks(State(state): State<SecureRelay>) -> Json<Value> {
    state.jwks_requests.fetch_add(1, Ordering::SeqCst);
    Json(state.jwks.clone())
}
async fn secure_relay_socket(
    State(state): State<SecureRelay>,
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if headers.get("authorization").and_then(|h| h.to_str().ok())
        != Some("Bearer credential-secret")
    {
        return (axum::http::StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let state2 = state.clone();
    ws.on_upgrade(move |mut socket| async move {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        tokio::time::sleep(std::time::Duration::from_secs(
            state2.not_before.saturating_sub(now),
        ))
        .await;
        for (conn, id, handshake) in state2.handshakes.iter() {
            let open = crate::Frame {
                kind: crate::FrameType::Open,
                conn_id: *conn,
                payload: id.as_bytes().to_vec(),
            }
            .encode()
            .unwrap();
            let _ = socket.send(Message::Binary(open.into())).await;
            let data = crate::Frame {
                kind: crate::FrameType::Data,
                conn_id: *conn,
                payload: handshake.clone(),
            }
            .encode()
            .unwrap();
            let _ = socket.send(Message::Binary(data.into())).await;
        }
        while let Some(Ok(message)) = socket.recv().await {
            if let Message::Binary(bytes) = message
                && let Ok(frame) = crate::Frame::decode(&bytes)
            {
                if frame.kind == crate::FrameType::Data {
                    state2.data_count.fetch_add(1, Ordering::SeqCst);
                }
                if frame.kind == crate::FrameType::Close {
                    state2
                        .close_codes
                        .lock()
                        .unwrap()
                        .push(crate::CloseFrame::decode(&frame.payload).unwrap().code);
                }
            }
        }
    })
    .into_response()
}

#[tokio::test]
async fn relay_multiplexes_two_authenticated_devices_and_encrypts_replies() {
    use axum::{Router, routing::get};
    use p256::ecdsa::SigningKey;
    let signing = SigningKey::from_bytes((&[11u8; 32]).into()).unwrap();
    let point = signing.verifying_key().to_encoded_point(false);
    let jwks = json!({"keys":[{"kty":"EC","crv":"P-256","alg":"ES256","use":"sig","kid":"relay-key","x":URL_SAFE_NO_PAD.encode(point.x().unwrap()),"y":URL_SAFE_NO_PAD.encode(point.y().unwrap())}]});
    let computer = generate_computer_keys();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 5;
    let mut handshakes = Vec::new();
    for (conn, id, claim_id, seed, jti) in [
        (21, "device-a", "device-a", &[21u8; 32][..], "jti-a"),
        (22, "device-b", "device-b", &[22u8; 32][..], "jti-b"),
        (23, "device-c", "other-device", &[23u8; 32][..], "jti-c"),
        (24, "device-d", "device-d", &[24u8; 32][..], "jti-d"),
    ] {
        let (_, pk) = key_from_ikm(seed);
        let hash = crate::crypto::hash_b64(&pk);
        let claims = json!({"iss":base,"aud":"computer-id","sub":"user-id","device_id":claim_id,"device_pub_hash":hash,"scope":"computer:connect","jti":jti,"iat":now,"exp":now+60});
        let token = signed_token(
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
            claims,
            &signing,
        );
        handshakes.push((
            conn,
            id.to_owned(),
            make_handshake(&computer, id, seed, &token),
        ));
    }
    let valid = handshakes[0].2.clone();
    handshakes.push((25, "device-e".into(), vec![0; 146]));
    let mut bad_point = valid.clone();
    bad_point[1] = 3;
    handshakes.push((26, "device-f".into(), bad_point));
    let mut bad_ciphertext = valid;
    *bad_ciphertext.last_mut().unwrap() ^= 1;
    handshakes.push((27, "device-g".into(), bad_ciphertext));
    let mut invalid_enc_point = handshakes[0].2.clone();
    invalid_enc_point[1..66].fill(0);
    invalid_enc_point[1] = 4;
    handshakes.push((51, "invalid-enc-point".into(), invalid_enc_point));
    let mut invalid_sender_point = handshakes[0].2.clone();
    invalid_sender_point[66..131].fill(0);
    invalid_sender_point[66] = 4;
    handshakes.push((52, "invalid-sender-point".into(), invalid_sender_point));

    {
        let mut add_case = |conn: u32,
                            device_id: &str,
                            claim_device_id: &str,
                            header: Value,
                            mut claims: Value,
                            signer: &SigningKey| {
            let seed = [conn as u8; 32];
            let (_, public) = key_from_ikm(&seed);
            if claims.get("device_id").is_none() {
                claims["device_id"] = json!(claim_device_id);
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
        };
        let base_claims = |jti: &str| json!({"iss":base,"aud":"computer-id","sub":"user-id","scope":"computer:connect","jti":jti,"iat":now,"exp":now+60});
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
        ] {
            add_case(
                conn,
                &format!("header-{conn}"),
                &format!("header-{conn}"),
                header,
                base_claims(&format!("header-{conn}")),
                &signing,
            );
        }
        let wrong_signer = SigningKey::from_bytes((&[12u8; 32]).into()).unwrap();
        add_case(
            32,
            "bad-signature",
            "bad-signature",
            json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
            base_claims("bad-signature"),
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
            ("long-lifetime", "exp", Some(json!(now + 306))),
        ];
        for (offset, (case, field, value)) in claim_cases.into_iter().enumerate() {
            let conn = 33 + offset as u32;
            let device_id = format!("case-{case}");
            let mut claims = base_claims(&format!("jti-{case}"));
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
                &device_id,
                json!({"alg":"ES256","typ":"zerohead-access-pass+jwt","kid":"relay-key"}),
                claims,
                &signing,
            );
        }
    }
    let seed = [48u8; 32];
    handshakes.push((
        48,
        "malformed-json".into(),
        make_handshake_plaintext(&computer, &seed, b"{"),
    ));
    let seed = [49u8; 32];
    handshakes.push((
        49,
        "missing-pass".into(),
        make_handshake_plaintext(&computer, &seed, b"{}"),
    ));
    let replay_frame = handshakes[0].2.clone();
    handshakes.push((50, "device-a".into(), replay_frame));

    let shared = SecureRelay {
        handshakes: Arc::new(handshakes),
        jwks,
        not_before: now,
        jwks_requests: Arc::new(AtomicUsize::new(0)),
        data_count: Arc::new(AtomicUsize::new(0)),
        close_codes: Arc::new(std::sync::Mutex::new(Vec::new())),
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
        ConnectConfig::new(base.parse().unwrap()),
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
            tokio::time::timeout(std::time::Duration::from_secs(8), rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    sessions.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    assert_eq!(sessions[0].device_id, "device-a");
    assert_eq!(sessions[1].device_id, "device-b");
    assert!(sessions[0].incoming.try_recv().is_err());
    assert!(matches!(
        rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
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
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while shared.data_count.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while shared.close_codes.lock().unwrap().len() < 30 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let extra_session = rx.try_recv().ok().map(|session| session.device_id);
        panic!(
            "expected 30 rejected handshakes, observed {:?}; queued sessions {}; extra session {:?}; status {:?}",
            shared.close_codes.lock().unwrap(),
            rx.len(),
            extra_session,
            link.status()
        )
    });
    let mut close_codes = shared.close_codes.lock().unwrap().clone();
    close_codes.sort_unstable();
    assert_eq!(close_codes, [vec![4400; 5], vec![4401; 25]].concat());
    assert_eq!(shared.jwks_requests.load(Ordering::SeqCst), 2);
    drop(sessions);
    link.shutdown().await;
    server.abort();
    let _ = server.await;
}
