//! Test support (feature `test-support`): a stand-in Connect service on loopback that plays
//! the account service, the relay and the devices at once, and a device that speaks the real
//! handshake. Used by the tests of the crates that embed the link. Never part of a release
//! build.
//!
//! The stand-in issues real ES256 access passes from its own key and publishes that key in its
//! JWKS, so the link verifies them with the same code as against the real service. It does not
//! check anything a real service checks beyond the bearer credentials: it is a test double for
//! the computer's side.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::extract::ws::{CloseFrame as WsCloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use hpke::aead::AesGcm256;
use hpke::kdf::HkdfSha256;
use hpke::kem::{DhP256HkdfSha256, Kem};
use hpke::{Deserializable, OpModeS, Serializable, setup_sender};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use rand::RngCore;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use url::Url;

use crate::framing::{CloseFrame, Frame, FrameType};

type HpkeSender = hpke::aead::AeadCtxS<AesGcm256, HkdfSha256, DhP256HkdfSha256>;

/// The envelopes in one joined zerohead message from the computer: a JSON object is one
/// envelope, a JSON array is a batch of them, in order. `None` when it is neither.
pub fn envelopes(text: &[u8]) -> Option<Vec<Value>> {
    match serde_json::from_slice::<Value>(text).ok()? {
        Value::Array(batch) if batch.iter().all(Value::is_object) => Some(batch),
        envelope @ Value::Object(_) => Some(vec![envelope]),
        _ => None,
    }
}

/// A device key pair, as a phone holds it.
pub struct TestDevice {
    secret: <DhP256HkdfSha256 as Kem>::PrivateKey,
    public: <DhP256HkdfSha256 as Kem>::PublicKey,
}

impl Default for TestDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl TestDevice {
    pub fn new() -> Self {
        let mut ikm = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut ikm);
        let (secret, public) = DhP256HkdfSha256::derive_keypair(&ikm);
        Self { secret, public }
    }

    /// The 65-byte public key.
    pub fn public_key(&self) -> Vec<u8> {
        self.public.to_bytes().to_vec()
    }

    /// `device_pub_hash`: base64url SHA-256 of the public key.
    pub fn public_key_hash(&self) -> String {
        crate::crypto::hash_b64(&self.public_key())
    }

    /// Message 0 (PROTOCOL.md §7.3) carrying `plaintext`, and the channel it opens.
    pub fn handshake(
        &self,
        computer_public_key: &[u8],
        computer_id: &str,
        plaintext: &[u8],
    ) -> (TestChannel, Vec<u8>) {
        let pk_r = <DhP256HkdfSha256 as Kem>::PublicKey::from_bytes(computer_public_key)
            .expect("the computer key is a P-256 point");
        let info = format!("zerohead-connect-e2ee-v1:{computer_id}");
        let (enc, mut sender) = setup_sender::<AesGcm256, HkdfSha256, DhP256HkdfSha256, _>(
            &OpModeS::Auth((self.secret.clone(), self.public.clone())),
            &pk_r,
            info.as_bytes(),
            &mut rand::rngs::OsRng,
        )
        .expect("HPKE sender setup");
        let mut frame = vec![1];
        frame.extend_from_slice(&enc.to_bytes());
        frame.extend_from_slice(&self.public.to_bytes());
        let ciphertext = sender.seal(plaintext, &frame).expect("seal message 0");
        frame.extend_from_slice(&ciphertext);
        let mut c2d_key = [0u8; 32];
        let mut c2d_nonce = [0u8; 12];
        sender
            .export(b"zerohead-connect-e2ee-v1-c2d-key", &mut c2d_key)
            .expect("export");
        sender
            .export(b"zerohead-connect-e2ee-v1-c2d-nonce", &mut c2d_nonce)
            .expect("export");
        (
            TestChannel {
                sender,
                c2d_key,
                c2d_nonce,
                next_d2c_seq: 1,
                expected_c2d_seq: 0,
            },
            frame,
        )
    }
}

/// The device's half of an open channel.
pub struct TestChannel {
    sender: HpkeSender,
    c2d_key: [u8; 32],
    c2d_nonce: [u8; 12],
    next_d2c_seq: u64,
    expected_c2d_seq: u64,
}

impl TestChannel {
    pub fn seal(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let seq = self.next_d2c_seq.to_be_bytes();
        self.next_d2c_seq += 1;
        let mut aad = vec![1, 0];
        aad.extend_from_slice(&seq);
        let ciphertext = self.sender.seal(plaintext, &aad).expect("seal");
        let mut frame = seq.to_vec();
        frame.extend_from_slice(&ciphertext);
        frame
    }

    /// Opens the next computer frame; `None` when it does not decrypt or is out of order.
    pub fn open(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame.len() < 24 {
            return None;
        }
        let seq_bytes: [u8; 8] = frame[..8].try_into().ok()?;
        if u64::from_be_bytes(seq_bytes) != self.expected_c2d_seq {
            return None;
        }
        let mut nonce = self.c2d_nonce;
        for (i, byte) in seq_bytes.iter().enumerate() {
            nonce[i + 4] ^= byte;
        }
        let mut aad = vec![1, 1];
        aad.extend_from_slice(&seq_bytes);
        let plaintext = Aes256Gcm::new_from_slice(&self.c2d_key)
            .ok()?
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &frame[8..],
                    aad: &aad,
                },
            )
            .ok()?;
        self.expected_c2d_seq += 1;
        Some(plaintext)
    }
}

/// What the stand-in recorded about one push request.
#[derive(Clone, Debug)]
pub struct RecordedPush {
    pub device_id: String,
    pub ciphertext: Vec<u8>,
}

/// One device registered to the stand-in's account.
#[derive(Clone)]
pub struct FakeDevice {
    pub id: String,
    pub name: String,
    pub key: Arc<TestDevice>,
}

/// What reaches a device from the computer.
#[derive(Debug, PartialEq, Eq)]
pub enum FakeEvent {
    Data(Vec<u8>),
    Closed { code: u16, reason: String },
}

/// One device socket through the stand-in relay.
pub struct FakeChannel {
    pub conn_id: u32,
    socket: mpsc::UnboundedSender<Message>,
    events: mpsc::UnboundedReceiver<FakeEvent>,
    pub crypto: Option<TestChannel>,
}

impl FakeChannel {
    /// Seals and sends one message.
    pub fn send(&mut self, plaintext: &[u8]) {
        let frame = self
            .crypto
            .as_mut()
            .expect("this channel has no handshake")
            .seal(plaintext);
        self.send_raw(frame);
    }

    /// Sends bytes as they are, in a `DATA` frame.
    pub fn send_raw(&self, payload: Vec<u8>) {
        let frame = Frame {
            kind: FrameType::Data,
            conn_id: self.conn_id,
            payload,
        };
        let _ = self
            .socket
            .send(Message::Binary(frame.encode().expect("frame").into()));
    }

    /// The device closes its socket, which the relay reports to the computer.
    pub fn close(&self) {
        let frame = Frame {
            kind: FrameType::Close,
            conn_id: self.conn_id,
            payload: Vec::new(),
        };
        let _ = self
            .socket
            .send(Message::Binary(frame.encode().expect("frame").into()));
    }

    /// The next message, decrypted, or how the channel ended. Waits at most `patience`.
    pub async fn recv(&mut self, patience: Duration) -> Result<Vec<u8>, (u16, String)> {
        match tokio::time::timeout(patience, self.events.recv()).await {
            Ok(Some(FakeEvent::Data(frame))) => {
                let crypto = self.crypto.as_mut().expect("this channel has no handshake");
                crypto
                    .open(&frame)
                    .ok_or((4400, "the device could not open a computer frame".into()))
            }
            Ok(Some(FakeEvent::Closed { code, reason })) => Err((code, reason)),
            Ok(None) => Err((4002, "computer_offline".into())),
            Err(_) => Err((0, "timed out".into())),
        }
    }

    /// Waits for the channel to close and returns its code and reason, skipping messages.
    pub async fn closed_with(&mut self, patience: Duration) -> Option<(u16, String)> {
        let deadline = tokio::time::Instant::now() + patience;
        loop {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(FakeEvent::Data(_))) => continue,
                Ok(Some(FakeEvent::Closed { code, reason })) => return Some((code, reason)),
                Ok(None) => return Some((4002, "computer_offline".into())),
                Err(_) => return None,
            }
        }
    }

    /// Waits for the channel to close and returns its code, skipping messages.
    pub async fn closed(&mut self, patience: Duration) -> Option<u16> {
        let deadline = tokio::time::Instant::now() + patience;
        loop {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(FakeEvent::Data(_))) => continue,
                Ok(Some(FakeEvent::Closed { code, .. })) => return Some(code),
                Ok(None) => return Some(4002),
                Err(_) => return None,
            }
        }
    }
}

struct Computer {
    id: String,
    credential: String,
    public_key: Vec<u8>,
}

/// The one pairing code the stand-in keeps (a computer has one live code).
struct FakePairing {
    id: String,
    /// Without the hyphen.
    code: String,
    expires_at: i64,
    redeemed: Option<(String, String)>,
}

struct Socket {
    generation: u64,
    out: mpsc::UnboundedSender<Message>,
}

struct Inner {
    url: Mutex<String>,
    user_id: String,
    email: String,
    signing: SigningKey,
    kid: String,
    down: AtomicBool,
    approve: AtomicBool,
    requests: AtomicUsize,
    relay_connects: AtomicUsize,
    unlink_requests: AtomicUsize,
    computer: Mutex<Option<Computer>>,
    devices: Mutex<Vec<FakeDevice>>,
    socket: Mutex<Option<Socket>>,
    generation: AtomicU32,
    next_conn: AtomicU32,
    channels: Mutex<HashMap<u32, mpsc::UnboundedSender<FakeEvent>>>,
    pushes: Mutex<Vec<RecordedPush>>,
    /// When each message from the computer's relay socket arrived, to check its rate.
    computer_frames: Mutex<Vec<std::time::Instant>>,
    /// For each closed device socket, how many messages the computer had written before its
    /// `CLOSE`.
    close_positions: Mutex<HashMap<u32, usize>>,
    /// Milliseconds the relay waits after reading each message from the computer.
    read_delay_ms: AtomicUsize,
    sign_outs: AtomicUsize,
    fail_register: AtomicBool,
    /// The account's password, set by a sign-up or by [`FakeService::set_password`].
    password: Mutex<Option<String>>,
    sign_ins: AtomicUsize,
    pairing: Mutex<Option<FakePairing>>,
    /// IDs of devices that were paired with a code (so the computer may remove them).
    paired: Mutex<Vec<String>>,
    pairing_requests: AtomicUsize,
    /// A refusal for the next request to create a code: its error code.
    refuse_pairing: Mutex<Option<(u16, String)>>,
    /// Milliseconds a password sign-in or sign-up waits before it answers.
    sign_in_delay_ms: AtomicUsize,
}

/// A stand-in Connect service on `127.0.0.1`. Dropping it stops it.
pub struct FakeService {
    pub url: Url,
    inner: Arc<Inner>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeService {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeService {
    /// Starts on a free loopback port. Logins are approved on the first poll unless
    /// [`FakeService::set_approve`] says otherwise.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        Self::start_on(listener).await
    }

    /// Starts on a listener the test already holds (to bring a service back on the same port).
    pub async fn start_on(listener: tokio::net::TcpListener) -> Self {
        let address: SocketAddr = listener.local_addr().expect("address");
        let url = format!("http://{address}");
        let mut secret = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let inner = Arc::new(Inner {
            url: Mutex::new(url.clone()),
            user_id: "user-1".into(),
            email: "owner@example.test".into(),
            signing: SigningKey::from_bytes((&secret).into()).expect("signing key"),
            kid: "test-key".into(),
            down: AtomicBool::new(false),
            approve: AtomicBool::new(true),
            requests: AtomicUsize::new(0),
            relay_connects: AtomicUsize::new(0),
            unlink_requests: AtomicUsize::new(0),
            computer: Mutex::new(None),
            devices: Mutex::new(Vec::new()),
            socket: Mutex::new(None),
            generation: AtomicU32::new(0),
            next_conn: AtomicU32::new(1),
            channels: Mutex::new(HashMap::new()),
            pushes: Mutex::new(Vec::new()),
            computer_frames: Mutex::new(Vec::new()),
            close_positions: Mutex::new(HashMap::new()),
            read_delay_ms: AtomicUsize::new(0),
            sign_outs: AtomicUsize::new(0),
            fail_register: AtomicBool::new(false),
            password: Mutex::new(None),
            sign_ins: AtomicUsize::new(0),
            pairing: Mutex::new(None),
            paired: Mutex::new(Vec::new()),
            pairing_requests: AtomicUsize::new(0),
            refuse_pairing: Mutex::new(None),
            sign_in_delay_ms: AtomicUsize::new(0),
        });
        Self::serve(listener, url, inner)
    }

    fn serve(listener: tokio::net::TcpListener, url: String, inner: Arc<Inner>) -> Self {
        let app = Router::new()
            .route("/api/auth/device/code", post(device_code))
            .route("/api/auth/device/token", post(device_token))
            .route("/api/auth/sign-out", post(sign_out))
            .route("/api/auth/sign-up/email", post(sign_up))
            .route("/api/auth/sign-in/email", post(sign_in))
            .route("/v1/computers/me/pairing-codes", post(create_pairing_code))
            .route(
                "/v1/computers/me/pairing-codes/{id}",
                get(pairing_status).delete(cancel_pairing_code),
            )
            .route(
                "/v1/computers/me/devices/{id}",
                delete(remove_paired_device),
            )
            .route("/v1/me", get(me))
            .route("/v1/computers", post(register))
            .route("/v1/computers/me", get(computer_me).delete(unlink_me))
            .route("/v1/computers/me/devices", get(account_devices))
            .route("/.well-known/jwks.json", get(jwks))
            .route("/v1/push/send", post(push_send))
            .route("/v1/relay/computer", get(relay))
            .layer(middleware::from_fn_with_state(inner.clone(), count))
            .with_state(inner.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: Url::parse(&url).expect("url"),
            inner,
            task,
        }
    }

    /// While down, every HTTP request answers 503 and the relay refuses sockets.
    pub fn set_down(&self, down: bool) {
        self.inner.down.store(down, Ordering::SeqCst);
        if down {
            self.drop_relay();
        }
    }

    /// Whether device-code logins are approved (`true`) or stay pending.
    pub fn set_approve(&self, approve: bool) {
        self.inner.approve.store(approve, Ordering::SeqCst);
    }

    /// HTTP requests and socket upgrades received so far.
    pub fn requests(&self) -> usize {
        self.inner.requests.load(Ordering::SeqCst)
    }

    /// Account sessions signed out with `POST /api/auth/sign-out`.
    pub fn sign_outs(&self) -> usize {
        self.inner.sign_outs.load(Ordering::SeqCst)
    }

    /// While set, `POST /v1/computers` fails with 500.
    pub fn set_fail_register(&self, fail: bool) {
        self.inner.fail_register.store(fail, Ordering::SeqCst);
    }

    /// The most messages the computer wrote to its relay socket in any `window`. The real relay
    /// closes a computer that writes more than 600 in 10 seconds (PROTOCOL.md §6.5).
    pub fn most_computer_frames_in(&self, window: Duration) -> usize {
        let frames = self.inner.computer_frames.lock().unwrap().clone();
        let mut most = 0;
        let mut start = 0;
        for end in 0..frames.len() {
            while frames[end].duration_since(frames[start]) >= window {
                start += 1;
            }
            most = most.max(end - start + 1);
        }
        most
    }

    /// The messages the computer wrote in the last `window`, and how long ago the oldest of them
    /// was written (`None` when there are none). Times are those of the relay reading them.
    pub fn computer_frames_within(&self, window: Duration) -> (usize, Option<Duration>) {
        let frames = self.inner.computer_frames.lock().unwrap();
        let now = std::time::Instant::now();
        let recent: Vec<Duration> = frames
            .iter()
            .map(|at| now.duration_since(*at))
            .filter(|age| *age < window)
            .collect();
        (recent.len(), recent.iter().max().copied())
    }

    /// Makes the relay read the computer's socket slowly, so the computer's writes back up.
    pub fn set_read_delay(&self, delay: Duration) {
        self.inner
            .read_delay_ms
            .store(delay.as_millis() as usize, Ordering::SeqCst);
    }

    /// Messages the computer has written to its relay socket so far.
    pub fn computer_frame_count(&self) -> usize {
        self.inner.computer_frames.lock().unwrap().len()
    }

    /// How many messages the computer had written when it closed device socket `conn_id`.
    pub fn frames_before_close(&self, conn_id: u32) -> Option<usize> {
        self.inner
            .close_positions
            .lock()
            .unwrap()
            .get(&conn_id)
            .copied()
    }

    pub fn relay_connects(&self) -> usize {
        self.inner.relay_connects.load(Ordering::SeqCst)
    }

    pub fn unlink_requests(&self) -> usize {
        self.inner.unlink_requests.load(Ordering::SeqCst)
    }

    pub fn user_id(&self) -> &str {
        &self.inner.user_id
    }

    pub fn email(&self) -> &str {
        &self.inner.email
    }

    /// The linked computer's ID, if one is registered.
    pub fn computer_id(&self) -> Option<String> {
        self.inner
            .computer
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.id.clone())
    }

    pub fn computer_online(&self) -> bool {
        self.inner.socket.lock().unwrap().is_some()
    }

    pub fn pushes(&self) -> Vec<RecordedPush> {
        self.inner.pushes.lock().unwrap().clone()
    }

    /// Sets the account's password, as a sign-up would.
    pub fn set_password(&self, password: &str) {
        *self.inner.password.lock().unwrap() = Some(password.to_owned());
    }

    /// Password sign-ins that succeeded, and sign-ups.
    pub fn sign_ins(&self) -> usize {
        self.inner.sign_ins.load(Ordering::SeqCst)
    }

    /// Requests for a pairing code, its status or its cancellation.
    pub fn pairing_requests(&self) -> usize {
        self.inner.pairing_requests.load(Ordering::SeqCst)
    }

    /// Makes the next request for a pairing code fail with this status and error code.
    pub fn refuse_next_pairing(&self, status: u16, code: &str) {
        *self.inner.refuse_pairing.lock().unwrap() = Some((status, code.to_owned()));
    }

    /// Makes password sign-ins and sign-ups answer this much later (to hold one call open).
    pub fn set_sign_in_delay(&self, delay: Duration) {
        self.inner
            .sign_in_delay_ms
            .store(delay.as_millis() as usize, Ordering::SeqCst);
    }

    /// The live pairing code, as the computer shows it (`ABCDE-FGHJK`).
    pub fn pairing_code(&self) -> Option<String> {
        self.inner
            .pairing
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| format!("{}-{}", &p.code[..5], &p.code[5..]))
    }

    /// Another device enters the code at the service: it becomes a device of the computer and the
    /// code is used up. `None` for a code that is not the live one, or one already used.
    pub fn redeem_pairing_code(&self, code: &str, name: &str) -> Option<FakeDevice> {
        let normalized: String = code
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect::<String>()
            .to_uppercase();
        let mut pairing = self.inner.pairing.lock().unwrap();
        let live = pairing.as_mut()?;
        if live.code != normalized || live.redeemed.is_some() || live.expires_at <= now_ms() {
            return None;
        }
        let device = FakeDevice {
            id: uuid_like(),
            name: name.into(),
            key: Arc::new(TestDevice::new()),
        };
        live.redeemed = Some((device.id.clone(), device.name.clone()));
        self.inner.devices.lock().unwrap().push(device.clone());
        self.inner.paired.lock().unwrap().push(device.id.clone());
        Some(device)
    }

    /// The IDs of the devices the service holds now (account devices and paired ones).
    pub fn device_ids(&self) -> Vec<String> {
        self.inner
            .devices
            .lock()
            .unwrap()
            .iter()
            .map(|d| d.id.clone())
            .collect()
    }

    /// Makes the live code expire now.
    pub fn expire_pairing_code(&self) {
        if let Some(pairing) = self.inner.pairing.lock().unwrap().as_mut() {
            pairing.expires_at = now_ms() - 1;
        }
    }

    /// Registers a device to the account.
    pub fn add_device(&self, name: &str) -> FakeDevice {
        let device = FakeDevice {
            id: uuid_like(),
            name: name.into(),
            key: Arc::new(TestDevice::new()),
        };
        self.inner.devices.lock().unwrap().push(device.clone());
        device
    }

    /// Removes a device from the account (its open sockets are left alone).
    pub fn remove_device(&self, device_id: &str) {
        self.inner
            .devices
            .lock()
            .unwrap()
            .retain(|device| device.id != device_id);
    }

    /// A valid access pass for `device`, from the service's own key.
    pub fn access_pass(&self, device: &FakeDevice) -> String {
        let computer_id = self.computer_id().expect("no computer is linked");
        self.sign_pass(json!({
            "iss": self.inner.url.lock().unwrap().trim_end_matches('/'),
            "aud": computer_id,
            "sub": self.inner.user_id,
            "device_id": device.id,
            "device_pub_hash": device.key.public_key_hash(),
            "scope": "computer:connect",
            "jti": uuid_like(),
            "iat": now_secs(),
            "exp": now_secs() + 60,
        }))
    }

    /// Signs any claims with the service's key (for passes that must be refused).
    pub fn sign_pass(&self, claims: Value) -> String {
        let header =
            json!({"alg": "ES256", "typ": "zerohead-access-pass+jwt", "kid": self.inner.kid});
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature: Signature = self.inner.signing.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }

    /// Opens a device socket for `device_id` (the relay's `OPEN`), without a handshake.
    pub fn open_socket(&self, device_id: &str) -> FakeChannel {
        let out = self
            .inner
            .socket
            .lock()
            .unwrap()
            .as_ref()
            .map(|socket| socket.out.clone())
            .expect("the computer is not connected to the relay");
        let conn_id = self.inner.next_conn.fetch_add(1, Ordering::SeqCst);
        let (events_tx, events) = mpsc::unbounded_channel();
        self.inner
            .channels
            .lock()
            .unwrap()
            .insert(conn_id, events_tx);
        let open = Frame {
            kind: FrameType::Open,
            conn_id,
            payload: device_id.as_bytes().to_vec(),
        };
        let _ = out.send(Message::Binary(open.encode().expect("frame").into()));
        FakeChannel {
            conn_id,
            socket: out,
            events,
            crypto: None,
        }
    }

    /// Opens a socket for `device` and sends a valid handshake with a fresh pass.
    pub fn connect(&self, device: &FakeDevice) -> FakeChannel {
        let pass = self.access_pass(device);
        self.connect_with_pass(device, &pass)
    }

    /// Opens a socket for `device` and sends a handshake carrying `pass`.
    pub fn connect_with_pass(&self, device: &FakeDevice, pass: &str) -> FakeChannel {
        let plaintext = json!({"access_pass": pass}).to_string();
        let mut channel = self.open_socket(&device.id);
        let (crypto, frame) = device.key.handshake(
            &self.computer_public_key(),
            &self.computer_id().expect("no computer is linked"),
            plaintext.as_bytes(),
        );
        channel.send_raw(frame);
        channel.crypto = Some(crypto);
        channel
    }

    pub fn computer_public_key(&self) -> Vec<u8> {
        self.inner
            .computer
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.public_key.clone())
            .expect("no computer is linked")
    }

    /// Closes the computer's relay socket abruptly, as a relay that went away does.
    pub fn drop_relay(&self) {
        if let Some(socket) = self.inner.socket.lock().unwrap().take() {
            let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                code: 1011,
                reason: "going away".into(),
            })));
        }
        self.end_channels(4002, "computer_offline");
    }

    /// Closes the computer's socket with `4001`, as a second connection for it would.
    pub fn replace(&self) {
        if let Some(socket) = self.inner.socket.lock().unwrap().take() {
            let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                code: 4001,
                reason: "replaced_by_new_connection".into(),
            })));
        }
        self.end_channels(4005, "computer_reconnected");
    }

    /// Unlinks the computer from the service side (`DELETE /v1/computers/:id`).
    pub fn unlink(&self) {
        self.inner.unlink();
    }

    fn end_channels(&self, code: u16, reason: &str) {
        self.inner.end_channels(code, reason);
    }
}

impl Inner {
    fn end_channels(&self, code: u16, reason: &str) {
        for (_, channel) in self.channels.lock().unwrap().drain() {
            let _ = channel.send(FakeEvent::Closed {
                code,
                reason: reason.into(),
            });
        }
    }

    fn unlink(&self) {
        *self.computer.lock().unwrap() = None;
        if let Some(socket) = self.socket.lock().unwrap().take() {
            let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                code: 4003,
                reason: "computer_unlinked".into(),
            })));
        }
        self.end_channels(4003, "computer_unlinked");
    }

    fn credential_ok(&self, headers: &HeaderMap) -> bool {
        let Some(token) = bearer(headers) else {
            return false;
        };
        self.computer
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.credential == token)
    }
}

fn now_ms() -> i64 {
    (now_secs() * 1000) as i64
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn uuid_like() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_owned)
}

fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        Json(json!({"error": {"code": code, "message": code}})),
    )
        .into_response()
}

async fn count(State(inner): State<Arc<Inner>>, request: Request, next: Next) -> Response {
    inner.requests.fetch_add(1, Ordering::SeqCst);
    if inner.down.load(Ordering::SeqCst) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "internal_error");
    }
    next.run(request).await
}

async fn device_code(State(inner): State<Arc<Inner>>) -> Json<Value> {
    let url = inner.url.lock().unwrap().clone();
    Json(json!({
        "device_code": "device-code-secret",
        "user_code": "ABCD1234",
        "verification_uri": format!("{url}/device"),
        "verification_uri_complete": format!("{url}/device?user_code=ABCD1234"),
        "expires_in": 900,
        "interval": 1,
    }))
}

async fn device_token(State(inner): State<Arc<Inner>>) -> Response {
    if inner.approve.load(Ordering::SeqCst) {
        Json(json!({
            "access_token": "account-session-secret",
            "token_type": "Bearer",
            "expires_in": 604800,
            "scope": "computer:link",
        }))
        .into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "authorization_pending"})),
        )
            .into_response()
    }
}

async fn sign_out(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    if !session_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    inner.sign_outs.fetch_add(1, Ordering::SeqCst);
    Json(json!({"success": true})).into_response()
}

fn session_ok(headers: &HeaderMap) -> bool {
    bearer(headers).as_deref() == Some("account-session-secret")
}

async fn me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    if !session_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    Json(json!({
        "user": {"id": inner.user_id, "email": inner.email, "name": "Owner"},
        "plan": {"id": "free", "max_computers": 1, "max_devices": 1},
        "usage": {"computers": 0, "devices": 0},
    }))
    .into_response()
}

async fn register(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !session_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    if inner.fail_register.load(Ordering::SeqCst) {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error");
    }
    let mut computer = inner.computer.lock().unwrap();
    if computer.is_some() {
        return error(StatusCode::FORBIDDEN, "plan_limit_exceeded");
    }
    let Some(public_key) = body["public_key"]
        .as_str()
        .and_then(|key| URL_SAFE_NO_PAD.decode(key).ok())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_public_key");
    };
    let id = uuid_like();
    let credential = format!("zhc_{}", uuid_like());
    *computer = Some(Computer {
        id: id.clone(),
        credential: credential.clone(),
        public_key,
    });
    (
        StatusCode::CREATED,
        Json(json!({
            "computer": {"id": id, "user_id": inner.user_id, "name": body["name"]},
            "credential": credential,
        })),
    )
        .into_response()
}

async fn computer_me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let id = inner
        .computer
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.id.clone());
    Json(json!({"computer": {"id": id, "user_id": inner.user_id}})).into_response()
}

async fn unlink_me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    inner.unlink_requests.fetch_add(1, Ordering::SeqCst);
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let id = inner
        .computer
        .lock()
        .unwrap()
        .as_ref()
        .map(|c| c.id.clone());
    inner.unlink();
    Json(json!({"unlinked": true, "computer_id": id})).into_response()
}

async fn account_devices(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let devices: Vec<Value> = inner
        .devices
        .lock()
        .unwrap()
        .iter()
        .map(|d| json!({"id": d.id, "name": d.name}))
        .collect();
    Json(json!({"devices": devices})).into_response()
}

async fn jwks(State(inner): State<Arc<Inner>>) -> Json<Value> {
    let point = inner.signing.verifying_key().to_encoded_point(false);
    Json(json!({"keys": [{
        "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": inner.kid,
        "x": URL_SAFE_NO_PAD.encode(point.x().expect("x")),
        "y": URL_SAFE_NO_PAD.encode(point.y().expect("y")),
    }]}))
}

async fn push_send(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let device_id = body["device_id"].as_str().unwrap_or_default().to_owned();
    if !inner
        .devices
        .lock()
        .unwrap()
        .iter()
        .any(|d| d.id == device_id)
    {
        return error(StatusCode::NOT_FOUND, "push_subscription_not_found");
    }
    let ciphertext = body["ciphertext"]
        .as_str()
        .and_then(|c| URL_SAFE_NO_PAD.decode(c).ok())
        .unwrap_or_default();
    inner.pushes.lock().unwrap().push(RecordedPush {
        device_id,
        ciphertext,
    });
    Json(json!({"delivered": true, "status": 201})).into_response()
}

async fn relay(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    inner.relay_connects.fetch_add(1, Ordering::SeqCst);
    upgrade
        .max_message_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| relay_socket(inner, socket))
}

async fn relay_socket(inner: Arc<Inner>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
    let generation = u64::from(inner.generation.fetch_add(1, Ordering::SeqCst)) + 1;
    let previous = inner.socket.lock().unwrap().replace(Socket {
        generation,
        out: out.clone(),
    });
    if let Some(previous) = previous {
        let _ = previous.out.send(Message::Close(Some(WsCloseFrame {
            code: 4001,
            reason: "replaced_by_new_connection".into(),
        })));
        inner.end_channels(4005, "computer_reconnected");
    }
    let writer = tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            let closing = matches!(message, Message::Close(_));
            if sink.send(message).await.is_err() || closing {
                break;
            }
        }
    });
    while let Some(Ok(message)) = stream.next().await {
        let position = {
            let mut frames = inner.computer_frames.lock().unwrap();
            frames.push(std::time::Instant::now());
            frames.len()
        };
        let delay = inner.read_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay as u64)).await;
        }
        let Message::Binary(bytes) = message else {
            if let Message::Close(_) = message {
                break;
            }
            continue;
        };
        let Ok(frame) = Frame::decode(&bytes) else {
            break;
        };
        let channel = inner.channels.lock().unwrap().get(&frame.conn_id).cloned();
        let Some(channel) = channel else { continue };
        match frame.kind {
            FrameType::Data => {
                let _ = channel.send(FakeEvent::Data(frame.payload));
            }
            FrameType::Close => {
                inner
                    .close_positions
                    .lock()
                    .unwrap()
                    .insert(frame.conn_id, position);
                let close = CloseFrame::decode(&frame.payload).unwrap_or(CloseFrame {
                    code: 1000,
                    reason: String::new(),
                });
                inner.channels.lock().unwrap().remove(&frame.conn_id);
                let _ = channel.send(FakeEvent::Closed {
                    code: close.code,
                    reason: close.reason,
                });
            }
            FrameType::Open => break,
        }
    }
    writer.abort();
    let mut current = inner.socket.lock().unwrap();
    if current.as_ref().is_some_and(|s| s.generation == generation) {
        *current = None;
        drop(current);
        inner.end_channels(4002, "computer_offline");
    }
}

async fn sign_up(State(inner): State<Arc<Inner>>, Json(body): Json<Value>) -> Response {
    let delay = inner.sign_in_delay_ms.load(Ordering::SeqCst) as u64;
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if body["email"].as_str() == Some("taken@example.test") {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"message": "taken", "code": "USER_ALREADY_EXISTS_USE_ANOTHER_EMAIL"})),
        )
            .into_response();
    }
    let password = body["password"].as_str().unwrap_or_default();
    if password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"message": "short", "code": "PASSWORD_TOO_SHORT"})),
        )
            .into_response();
    }
    *inner.password.lock().unwrap() = Some(password.to_owned());
    inner.sign_ins.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "token": "account-session-secret",
        "user": {"id": inner.user_id, "email": body["email"], "name": body["name"]},
    }))
    .into_response()
}

async fn sign_in(State(inner): State<Arc<Inner>>, Json(body): Json<Value>) -> Response {
    let known = inner.password.lock().unwrap().clone();
    if known.is_none() || body["password"].as_str() != known.as_deref() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"message": "wrong", "code": "INVALID_EMAIL_OR_PASSWORD"})),
        )
            .into_response();
    }
    inner.sign_ins.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "token": "account-session-secret",
        "user": {"id": inner.user_id, "email": body["email"], "name": "Owner"},
    }))
    .into_response()
}

const PAIRING_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

async fn create_pairing_code(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    inner.pairing_requests.fetch_add(1, Ordering::SeqCst);
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    if let Some((status, code)) = inner.refuse_pairing.lock().unwrap().take() {
        return error(
            StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
            &code,
        );
    }
    let mut bytes = [0u8; 10];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let code: String = bytes
        .iter()
        .map(|b| PAIRING_ALPHABET[*b as usize % PAIRING_ALPHABET.len()] as char)
        .collect();
    let id = uuid_like();
    let expires_at = now_ms() + 600_000;
    let shown = format!("{}-{}", &code[..5], &code[5..]);
    *inner.pairing.lock().unwrap() = Some(FakePairing {
        id: id.clone(),
        code,
        expires_at,
        redeemed: None,
    });
    (
        StatusCode::CREATED,
        Json(json!({"pairing": {"id": id, "code": shown, "expires_at": expires_at}})),
    )
        .into_response()
}

async fn pairing_status(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    inner.pairing_requests.fetch_add(1, Ordering::SeqCst);
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let pairing = inner.pairing.lock().unwrap();
    let Some(live) = pairing.as_ref().filter(|p| p.id == id) else {
        return error(StatusCode::NOT_FOUND, "pairing_not_found");
    };
    let status = if live.redeemed.is_some() {
        "redeemed"
    } else if live.expires_at <= now_ms() {
        "expired"
    } else {
        "pending"
    };
    let device = live
        .redeemed
        .as_ref()
        .map(|(id, name)| json!({"id": id, "name": name}));
    Json(json!({"pairing": {
        "id": live.id,
        "status": status,
        "expires_at": live.expires_at,
        "redeemed_at": live.redeemed.as_ref().map(|_| now_ms()),
        "device": device,
    }}))
    .into_response()
}

async fn cancel_pairing_code(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    inner.pairing_requests.fetch_add(1, Ordering::SeqCst);
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let mut pairing = inner.pairing.lock().unwrap();
    let cancelled = pairing
        .as_ref()
        .is_some_and(|p| p.id == id && p.redeemed.is_none());
    if cancelled {
        *pairing = None;
    }
    Json(json!({"cancelled": cancelled})).into_response()
}

async fn remove_paired_device(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !inner.credential_ok(&headers) {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let mut paired = inner.paired.lock().unwrap();
    if !paired.contains(&id) {
        return error(StatusCode::NOT_FOUND, "device_not_found");
    }
    paired.retain(|d| *d != id);
    inner.devices.lock().unwrap().retain(|d| d.id != id);
    Json(json!({"removed": true, "device_id": id})).into_response()
}
