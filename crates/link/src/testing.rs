//! Test support (feature `test-support`): a stand-in Connect service on loopback that plays
//! the account service, the relay and the devices at once, and a device that speaks the real
//! handshake. Used by the tests of the crates that embed the link. Never part of a release
//! build.
//!
//! The stand-in issues real ES256 access passes from its own key and publishes that key in its
//! JWKS, so the link verifies them with the same code as against the real service. It supports
//! both computer-side tests and real device-side relay sessions bridged in-process.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::extract::ws::{CloseFrame as WsCloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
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
use tokio::sync::{mpsc, oneshot};
use url::Url;

use crate::framing::{CloseFrame, Frame, FrameType, MAX_RELAY_PAYLOAD};

type HpkeSender = hpke::aead::AeadCtxS<AesGcm256, HkdfSha256, DhP256HkdfSha256>;

const DEFAULT_MAX_PAIRED_DEVICES: usize = 8;
const MAX_DEVICE_SOCKETS_PER_COMPUTER: usize = 16;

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

/// One device paired to a computer via `POST /v1/pairing/redeem`.
#[derive(Clone)]
struct FakePairedDevice {
    id: String,
    name: String,
    computer_id: String,
    user_id: String,
    public_key: Vec<u8>,
    public_key_hash: String,
    credential: String,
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

struct LiveChannel {
    device_id: String,
    tx: mpsc::UnboundedSender<FakeEvent>,
}

struct ComputerState {
    id: String,
    name: String,
    credential: String,
    public_key: Vec<u8>,
    socket: Option<Socket>,
    channels: HashMap<u32, LiveChannel>,
    pairing: Option<FakePairing>,
    /// The live hook token (PROTOCOL.md §12.1), and the sealed deliveries waiting, by queue id,
    /// with the socket generation each was handed to.
    hook_token: Option<String>,
    whatsapp_hook_token: Option<String>,
    whatsapp_verify_token: Option<String>,
    hooks: std::collections::BTreeMap<u32, (Vec<u8>, Option<u64>)>,
    next_hook: u32,
}

/// The one pairing code the stand-in keeps per computer (a computer has one live code).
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
    /// The computer asked for hook deliveries (`X-Zerohead-Hooks: 1`).
    hooks: bool,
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
    max_computers: AtomicUsize,
    max_paired_devices: AtomicUsize,
    computers: Mutex<HashMap<String, ComputerState>>,
    latest_computer_id: Mutex<Option<String>>,
    devices: Mutex<Vec<FakeDevice>>,
    paired_devices: Mutex<Vec<FakePairedDevice>>,
    generation: AtomicU32,
    next_conn: AtomicU32,
    pushes: Mutex<Vec<RecordedPush>>,
    /// When each message from the computer's relay socket arrived, to check its rate.
    computer_frames: Mutex<Vec<std::time::Instant>>,
    /// When each binary message from a device's relay socket arrived.
    device_frames: Mutex<Vec<std::time::Instant>>,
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
    /// What each sign-up sent, without its password.
    sign_ups: Mutex<Vec<Value>>,
    /// IDs of devices that were paired with a code (both legacy test helper and HTTP redeem).
    paired: Mutex<Vec<(String, String)>>, // (computer_id, device_id)
    pairing_requests: AtomicUsize,
    /// A refusal for the next request to create a code: its error code.
    refuse_pairing: Mutex<Option<(u16, String)>>,
    /// Optional override for `computer_public_key` in `POST /v1/computers/:id/access-pass`.
    override_access_pass_computer_key: Mutex<Option<Vec<u8>>>,
    /// A refusal for the next `POST /v1/computers/:id/access-pass`: status and error code.
    refuse_access_pass: Mutex<Option<(u16, String)>>,
    /// Holds the next `POST /v1/computers/:id/access-pass` until released by the test.
    pause_access_pass: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// Holds the next `DELETE /v1/devices/me` until released by the test (`true` = return 500).
    pause_delete_device_me: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<bool>)>>,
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
            max_computers: AtomicUsize::new(1),
            max_paired_devices: AtomicUsize::new(DEFAULT_MAX_PAIRED_DEVICES),
            computers: Mutex::new(HashMap::new()),
            latest_computer_id: Mutex::new(None),
            devices: Mutex::new(Vec::new()),
            paired_devices: Mutex::new(Vec::new()),
            generation: AtomicU32::new(0),
            next_conn: AtomicU32::new(1),
            pushes: Mutex::new(Vec::new()),
            computer_frames: Mutex::new(Vec::new()),
            device_frames: Mutex::new(Vec::new()),
            close_positions: Mutex::new(HashMap::new()),
            read_delay_ms: AtomicUsize::new(0),
            sign_outs: AtomicUsize::new(0),
            fail_register: AtomicBool::new(false),
            password: Mutex::new(None),
            sign_ins: AtomicUsize::new(0),
            sign_ups: Mutex::new(Vec::new()),
            paired: Mutex::new(Vec::new()),
            pairing_requests: AtomicUsize::new(0),
            refuse_pairing: Mutex::new(None),
            override_access_pass_computer_key: Mutex::new(None),
            refuse_access_pass: Mutex::new(None),
            pause_access_pass: Mutex::new(None),
            pause_delete_device_me: Mutex::new(None),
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
            .route("/v1/pairing/redeem", post(redeem_pairing_code_http))
            .route("/v1/devices/me", delete(delete_paired_device_me))
            .route(
                "/v1/computers/{id}/access-pass",
                post(issue_access_pass_http),
            )
            .route("/v1/relay/device/{id}", get(device_relay))
            .route("/v1/me", get(me))
            .route("/v1/computers", post(register))
            .route("/v1/computers/me", get(computer_me).delete(unlink_me))
            .route("/v1/computers/me/devices", get(account_devices))
            .route("/.well-known/jwks.json", get(jwks))
            .route("/v1/push/send", post(push_send))
            .route("/v1/relay/computer", get(relay))
            .route(
                "/v1/computers/me/hook",
                post(create_hook_route).delete(delete_hook_route),
            )
            .route(
                "/v1/computers/me/hooks/whatsapp",
                post(create_whatsapp_hook_route).delete(delete_whatsapp_hook_route),
            )
            .route(
                "/hooks/whatsapp/{id}/{token}",
                get(get_whatsapp_hook).post(post_whatsapp_hook),
            )
            .route("/hooks/{id}/{token}", post(post_hook))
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
    /// How many hook deliveries wait for this computer.
    pub fn queued_hooks(&self, computer_id: &str) -> usize {
        self.inner
            .computers
            .lock()
            .unwrap()
            .get(computer_id)
            .map_or(0, |comp| comp.hooks.len())
    }

    /// Queues bytes as if they were a sealed delivery (for a delivery that cannot be opened).
    pub fn queue_raw_hook(&self, computer_id: &str, bytes: Vec<u8>) {
        assert!(self.inner.queue_hook(computer_id, bytes));
    }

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

    /// Sets how many computers may be registered simultaneously (default `1`).
    pub fn set_max_computers(&self, limit: usize) {
        self.inner.max_computers.store(limit, Ordering::SeqCst);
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
        most_frames_in(&frames, window)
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

    /// Messages any device has written to its relay socket so far.
    pub fn device_frame_count(&self) -> usize {
        self.inner.device_frames.lock().unwrap().len()
    }

    /// The most messages written from devices to the relay in any `window`.
    pub fn most_device_frames_in(&self, window: Duration) -> usize {
        let frames = self.inner.device_frames.lock().unwrap().clone();
        most_frames_in(&frames, window)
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
        self.inner.default_computer_id()
    }

    pub fn computer_online(&self) -> bool {
        let Some(id) = self.inner.default_computer_id() else {
            return false;
        };
        self.inner
            .computers
            .lock()
            .unwrap()
            .get(&id)
            .is_some_and(|c| c.socket.is_some())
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

    /// What each sign-up sent, oldest first, without its password.
    pub fn sign_ups(&self) -> Vec<Value> {
        self.inner.sign_ups.lock().unwrap().clone()
    }

    /// Requests for a pairing code, its status or its cancellation.
    pub fn pairing_requests(&self) -> usize {
        self.inner.pairing_requests.load(Ordering::SeqCst)
    }

    /// Makes the next request for a pairing code fail with this status and error code.
    pub fn refuse_next_pairing(&self, status: u16, code: &str) {
        *self.inner.refuse_pairing.lock().unwrap() = Some((status, code.to_owned()));
    }

    /// Makes the next `POST /v1/computers/:id/access-pass` fail with this status and error code.
    pub fn refuse_next_access_pass(&self, status: u16, code: &str) {
        *self.inner.refuse_access_pass.lock().unwrap() = Some((status, code.to_owned()));
    }

    /// Holds the next `POST /v1/computers/:id/access-pass` until the returned sender fires.
    pub fn pause_next_access_pass(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        *self.inner.pause_access_pass.lock().unwrap() = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Holds the next `DELETE /v1/devices/me` until the returned sender fires (`true` fails it
    /// with 500 without deleting the device at the stand-in).
    pub fn pause_next_delete_device_me(&self) -> (oneshot::Receiver<()>, oneshot::Sender<bool>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        *self.inner.pause_delete_device_me.lock().unwrap() = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Open device relay channels currently held for `computer_id`.
    pub fn live_device_channels(&self, computer_id: &str) -> usize {
        self.inner
            .computers
            .lock()
            .unwrap()
            .get(computer_id)
            .map_or(0, |c| c.channels.len())
    }

    /// Makes password sign-ins and sign-ups answer this much later (to hold one call open).
    pub fn set_sign_in_delay(&self, delay: Duration) {
        self.inner
            .sign_in_delay_ms
            .store(delay.as_millis() as usize, Ordering::SeqCst);
    }

    /// The live pairing code, as the computer shows it (`ABCDE-FGHJK`).
    pub fn pairing_code(&self) -> Option<String> {
        let id = self.inner.default_computer_id()?;
        self.inner
            .computers
            .lock()
            .unwrap()
            .get(&id)?
            .pairing
            .as_ref()
            .map(|p| format!("{}-{}", &p.code[..5], &p.code[5..]))
    }

    /// Another device enters the code at the service: it becomes a device of the computer and the
    /// code is used up. `None` for a code that is not the live one, or one already used.
    pub fn redeem_pairing_code(&self, code: &str, name: &str) -> Option<FakeDevice> {
        let normalized = normalize_pairing_code(code);
        let mut computers = self.inner.computers.lock().unwrap();
        let (comp_id, live) = computers.iter_mut().find_map(|(id, comp)| {
            let live = comp.pairing.as_mut()?;
            if live.code == normalized && live.redeemed.is_none() && live.expires_at > now_ms() {
                Some((id.clone(), live))
            } else {
                None
            }
        })?;
        let device = FakeDevice {
            id: uuid_like(),
            name: name.into(),
            key: Arc::new(TestDevice::new()),
        };
        live.redeemed = Some((device.id.clone(), device.name.clone()));
        drop(computers);
        self.inner.devices.lock().unwrap().push(device.clone());
        self.inner
            .paired
            .lock()
            .unwrap()
            .push((comp_id, device.id.clone()));
        Some(device)
    }

    /// The IDs of the devices the service holds now (account devices and paired ones).
    pub fn device_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .inner
            .devices
            .lock()
            .unwrap()
            .iter()
            .map(|d| d.id.clone())
            .collect();
        for d in self.inner.paired_devices.lock().unwrap().iter() {
            if !ids.contains(&d.id) {
                ids.push(d.id.clone());
            }
        }
        ids
    }

    /// Makes the live code expire now.
    pub fn expire_pairing_code(&self) {
        let mut computers = self.inner.computers.lock().unwrap();
        for comp in computers.values_mut() {
            if let Some(pairing) = comp.pairing.as_mut() {
                pairing.expires_at = now_ms() - 1;
            }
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
        self.inner
            .paired_devices
            .lock()
            .unwrap()
            .retain(|device| device.id != device_id);
        self.inner
            .paired
            .lock()
            .unwrap()
            .retain(|(_, id)| id != device_id);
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
        self.inner.sign_pass(claims)
    }

    /// Opens a device socket for `device_id` (the relay's `OPEN`), without a handshake.
    pub fn open_socket(&self, device_id: &str) -> FakeChannel {
        let comp_id = self.computer_id().expect("no computer is linked");
        let conn_id = self.inner.next_conn.fetch_add(1, Ordering::SeqCst);
        let (events_tx, events) = mpsc::unbounded_channel();
        let out = {
            let mut computers = self.inner.computers.lock().unwrap();
            let comp = computers.get_mut(&comp_id).expect("no computer is linked");
            let out = comp
                .socket
                .as_ref()
                .map(|s| s.out.clone())
                .expect("the computer is not connected to the relay");
            comp.channels.insert(
                conn_id,
                LiveChannel {
                    device_id: device_id.to_owned(),
                    tx: events_tx,
                },
            );
            out
        };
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
        let id = self.computer_id().expect("no computer is linked");
        self.inner
            .computers
            .lock()
            .unwrap()
            .get(&id)
            .map(|c| c.public_key.clone())
            .expect("no computer is linked")
    }

    /// Closes the computer's relay socket abruptly, as a relay that went away does.
    pub fn drop_relay(&self) {
        let mut computers = self.inner.computers.lock().unwrap();
        for comp in computers.values_mut() {
            if let Some(socket) = comp.socket.take() {
                let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                    code: 1011,
                    reason: "going away".into(),
                })));
            }
            end_computer_channels(comp, 4002, "computer_offline");
        }
    }

    /// Closes the computer's socket with `4001`, as a second connection for it would.
    pub fn replace(&self) {
        let Some(id) = self.inner.default_computer_id() else {
            return;
        };
        let mut computers = self.inner.computers.lock().unwrap();
        if let Some(comp) = computers.get_mut(&id) {
            if let Some(socket) = comp.socket.take() {
                let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                    code: 4001,
                    reason: "replaced_by_new_connection".into(),
                })));
            }
            end_computer_channels(comp, 4005, "computer_reconnected");
        }
    }

    /// Unlinks the computer from the service side (`DELETE /v1/computers/:id`).
    pub fn unlink(&self) {
        if let Some(id) = self.inner.default_computer_id() {
            self.inner.unlink_computer(&id);
        }
    }

    /// Unlinks one specific computer by ID.
    pub fn unlink_computer(&self, computer_id: &str) {
        self.inner.unlink_computer(computer_id);
    }

    /// Sets the per-computer limit for code-paired devices (default 8, PROTOCOL.md §10.3).
    pub fn set_max_paired_devices(&self, limit: usize) {
        self.inner.max_paired_devices.store(limit, Ordering::SeqCst);
    }

    /// Overrides the `computer_public_key` returned by `POST /v1/computers/:id/access-pass`
    /// (for testing pin-mismatch and invalid-key refusals, PROTOCOL.md §9.2).
    pub fn set_override_access_pass_computer_key(&self, public_key: Option<Vec<u8>>) {
        *self.inner.override_access_pass_computer_key.lock().unwrap() = public_key;
    }
}

fn most_frames_in(frames: &[std::time::Instant], window: Duration) -> usize {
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

fn normalize_pairing_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_uppercase()
}

fn end_computer_channels(comp: &mut ComputerState, code: u16, reason: &str) {
    for (_, channel) in comp.channels.drain() {
        let _ = channel.tx.send(FakeEvent::Closed {
            code,
            reason: reason.into(),
        });
    }
}

impl Inner {
    fn default_computer_id(&self) -> Option<String> {
        let computers = self.computers.lock().unwrap();
        if let Some(id) = self.latest_computer_id.lock().unwrap().as_ref()
            && computers.contains_key(id)
        {
            return Some(id.clone());
        }
        computers.keys().next().cloned()
    }

    /// Queues one sealed delivery (at most 1,000) and hands it over if the computer is there.
    fn queue_hook(&self, comp_id: &str, sealed: Vec<u8>) -> bool {
        {
            let mut computers = self.computers.lock().unwrap();
            let Some(comp) = computers.get_mut(comp_id) else {
                return false;
            };
            if comp.hooks.len() >= 1000 {
                return false;
            }
            let id = comp.next_hook;
            comp.next_hook += 1;
            comp.hooks.insert(id, (sealed, None));
        }
        pump_hooks(self, comp_id);
        true
    }

    fn computer_id_for_headers(&self, headers: &HeaderMap) -> Option<String> {
        let token = bearer(headers)?;
        self.computers
            .lock()
            .unwrap()
            .values()
            .find(|c| c.credential == token)
            .map(|c| c.id.clone())
    }

    fn paired_device_for_headers(&self, headers: &HeaderMap) -> Option<FakePairedDevice> {
        let token = bearer(headers)?;
        self.paired_devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.credential == token)
            .cloned()
    }

    fn sign_pass(&self, claims: Value) -> String {
        let header = json!({"alg": "ES256", "typ": "zerohead-access-pass+jwt", "kid": self.kid});
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature: Signature = self.signing.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }

    fn disconnect_device(&self, computer_id: &str, device_id: &str, code: u16, reason: &str) {
        let mut computers = self.computers.lock().unwrap();
        let Some(comp) = computers.get_mut(computer_id) else {
            return;
        };
        let to_close: Vec<u32> = comp
            .channels
            .iter()
            .filter(|(_, ch)| ch.device_id == device_id)
            .map(|(conn_id, _)| *conn_id)
            .collect();
        let computer_out = comp.socket.as_ref().map(|s| s.out.clone());
        let close_payload = CloseFrame {
            code,
            reason: reason.to_owned(),
        }
        .encode()
        .unwrap_or_default();
        for conn_id in to_close {
            if let Some(ch) = comp.channels.remove(&conn_id) {
                let _ = ch.tx.send(FakeEvent::Closed {
                    code,
                    reason: reason.to_owned(),
                });
            }
            if let Some(ref out) = computer_out {
                let frame = Frame {
                    kind: FrameType::Close,
                    conn_id,
                    payload: close_payload.clone(),
                };
                if let Ok(encoded) = frame.encode() {
                    let _ = out.send(Message::Binary(encoded.into()));
                }
            }
        }
    }

    fn unlink_computer(&self, computer_id: &str) {
        let removed = self.computers.lock().unwrap().remove(computer_id);
        if let Some(mut comp) = removed {
            if let Some(socket) = comp.socket.take() {
                let _ = socket.out.send(Message::Close(Some(WsCloseFrame {
                    code: 4003,
                    reason: "computer_unlinked".into(),
                })));
            }
            end_computer_channels(&mut comp, 4003, "computer_unlinked");
        }
        // Cascade-delete code-paired devices belonging to this computer (0003_pairing.sql).
        let removed_device_ids: Vec<String> = {
            let mut paired = self.paired_devices.lock().unwrap();
            let mut ids = Vec::new();
            paired.retain(|d| {
                if d.computer_id == computer_id {
                    ids.push(d.id.clone());
                    false
                } else {
                    true
                }
            });
            ids
        };
        self.paired
            .lock()
            .unwrap()
            .retain(|(cid, _)| cid != computer_id);
        self.devices
            .lock()
            .unwrap()
            .retain(|d| !removed_device_ids.contains(&d.id));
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
    let max_computers = inner.max_computers.load(Ordering::SeqCst);
    let current = inner.computers.lock().unwrap().len();
    Json(json!({
        "user": {"id": inner.user_id, "email": inner.email, "name": "Owner"},
        "plan": {"id": "free", "max_computers": max_computers, "max_devices": 1},
        "usage": {"computers": current, "devices": 0},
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
    let mut computers = inner.computers.lock().unwrap();
    let limit = inner.max_computers.load(Ordering::SeqCst);
    if computers.len() >= limit {
        return error(StatusCode::FORBIDDEN, "plan_limit_exceeded");
    }
    let Some(public_key) = body["public_key"]
        .as_str()
        .and_then(|key| URL_SAFE_NO_PAD.decode(key).ok())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_public_key");
    };
    let name = body["name"]
        .as_str()
        .unwrap_or("Computer")
        .trim()
        .to_owned();
    let id = uuid_like();
    let credential = format!("zhc_{}", uuid_like());
    computers.insert(
        id.clone(),
        ComputerState {
            id: id.clone(),
            name: name.clone(),
            credential: credential.clone(),
            public_key,
            socket: None,
            channels: HashMap::new(),
            pairing: None,
            hook_token: None,
            whatsapp_hook_token: None,
            whatsapp_verify_token: None,
            hooks: std::collections::BTreeMap::new(),
            next_hook: 1,
        },
    );
    *inner.latest_computer_id.lock().unwrap() = Some(id.clone());
    (
        StatusCode::CREATED,
        Json(json!({
            "computer": {"id": id, "user_id": inner.user_id, "name": name},
            "credential": credential,
        })),
    )
        .into_response()
}

async fn computer_me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    let Some(id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    Json(json!({"computer": {"id": id, "user_id": inner.user_id}})).into_response()
}

async fn unlink_me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    inner.unlink_requests.fetch_add(1, Ordering::SeqCst);
    let Some(id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    inner.unlink_computer(&id);
    Json(json!({"unlinked": true, "computer_id": id})).into_response()
}

async fn account_devices(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut devices: Vec<Value> = inner
        .devices
        .lock()
        .unwrap()
        .iter()
        .map(|d| json!({"id": d.id, "name": d.name}))
        .collect();
    for d in inner.paired_devices.lock().unwrap().iter() {
        if d.computer_id == comp_id {
            devices.push(json!({"id": d.id, "name": d.name}));
        }
    }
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
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let device_id = body["device_id"].as_str().unwrap_or_default().to_owned();
    let exists = inner
        .devices
        .lock()
        .unwrap()
        .iter()
        .any(|d| d.id == device_id)
        || inner
            .paired_devices
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.id == device_id && d.computer_id == comp_id);
    if !exists {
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
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    inner.relay_connects.fetch_add(1, Ordering::SeqCst);
    let hooks = headers
        .get("x-zerohead-hooks")
        .is_some_and(|value| value == "1");
    upgrade
        .max_message_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| relay_socket(inner, comp_id, socket, hooks))
}

async fn relay_socket(inner: Arc<Inner>, comp_id: String, socket: WebSocket, hooks: bool) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
    let generation = u64::from(inner.generation.fetch_add(1, Ordering::SeqCst)) + 1;
    {
        let mut computers = inner.computers.lock().unwrap();
        let Some(comp) = computers.get_mut(&comp_id) else {
            return;
        };
        let previous = comp.socket.replace(Socket {
            generation,
            out: out.clone(),
            hooks,
        });
        for (_, sent) in comp.hooks.values_mut() {
            *sent = None;
        }
        if let Some(previous) = previous {
            let _ = previous.out.send(Message::Close(Some(WsCloseFrame {
                code: 4001,
                reason: "replaced_by_new_connection".into(),
            })));
            end_computer_channels(comp, 4005, "computer_reconnected");
        }
    }
    pump_hooks(&inner, &comp_id);
    let writer = tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            let closing = matches!(message, Message::Close(_));
            if sink.send(message).await.is_err() || closing {
                break;
            }
        }
    });
    while let Some(Ok(message)) = stream.next().await {
        // The edge answers the computer's keepalive before the relay sees it (PROTOCOL.md §6.4).
        if matches!(&message, Message::Text(text) if *text == "ping") {
            let _ = out.send(Message::Text("pong".into()));
            continue;
        }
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
        if frame.kind == FrameType::HookAck {
            if let Some(comp) = inner.computers.lock().unwrap().get_mut(&comp_id)
                && comp
                    .hooks
                    .get(&frame.conn_id)
                    .is_some_and(|(_, sent)| *sent == Some(generation))
            {
                comp.hooks.remove(&frame.conn_id);
            }
            pump_hooks(&inner, &comp_id);
            continue;
        }
        let channel_tx = {
            let computers = inner.computers.lock().unwrap();
            computers
                .get(&comp_id)
                .and_then(|c| c.channels.get(&frame.conn_id))
                .map(|ch| ch.tx.clone())
        };
        let Some(channel_tx) = channel_tx else {
            continue;
        };
        match frame.kind {
            FrameType::Data => {
                let _ = channel_tx.send(FakeEvent::Data(frame.payload));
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
                if let Some(comp) = inner.computers.lock().unwrap().get_mut(&comp_id) {
                    comp.channels.remove(&frame.conn_id);
                }
                let _ = channel_tx.send(FakeEvent::Closed {
                    code: close.code,
                    reason: close.reason,
                });
            }
            FrameType::Open | FrameType::Hook | FrameType::HookAck => break,
        }
    }
    writer.abort();
    let mut computers = inner.computers.lock().unwrap();
    if let Some(comp) = computers.get_mut(&comp_id)
        && comp
            .socket
            .as_ref()
            .is_some_and(|s| s.generation == generation)
    {
        comp.socket = None;
        end_computer_channels(comp, 4002, "computer_offline");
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
    let mut said = body.clone();
    if let Some(fields) = said.as_object_mut() {
        fields.remove("password");
    }
    inner.sign_ups.lock().unwrap().push(said);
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

/// Hands waiting deliveries to a computer that asked for them, 16 unacknowledged at a time.
fn pump_hooks(inner: &Inner, comp_id: &str) {
    let mut computers = inner.computers.lock().unwrap();
    let Some(comp) = computers.get_mut(comp_id) else {
        return;
    };
    let Some(socket) = comp.socket.as_ref().filter(|socket| socket.hooks) else {
        return;
    };
    let generation = socket.generation;
    let out = socket.out.clone();
    let mut in_flight = comp
        .hooks
        .values()
        .filter(|(_, sent)| *sent == Some(generation))
        .count();
    for (id, (sealed, sent)) in comp.hooks.iter_mut() {
        if in_flight >= 16 {
            break;
        }
        if sent.is_some() {
            continue;
        }
        let frame = Frame {
            kind: FrameType::Hook,
            conn_id: *id,
            payload: sealed.clone(),
        };
        if let Ok(encoded) = frame.encode()
            && out.send(Message::Binary(encoded.into())).is_ok()
        {
            *sent = Some(generation);
            in_flight += 1;
        }
    }
}

async fn create_hook_route(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = URL_SAFE_NO_PAD.encode(bytes);
    if let Some(comp) = inner.computers.lock().unwrap().get_mut(&comp_id) {
        comp.hook_token = Some(token.clone());
    }
    let base = inner.url.lock().unwrap().trim_end_matches('/').to_owned();
    (
        StatusCode::CREATED,
        Json(json!({"hook": {"url": format!("{base}/hooks/{comp_id}/{token}"), "created_at": now_ms()}})),
    )
        .into_response()
}

async fn delete_hook_route(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut computers = inner.computers.lock().unwrap();
    let removed = computers.get_mut(&comp_id).is_some_and(|comp| {
        comp.hooks.clear();
        comp.hook_token.take().is_some()
    });
    Json(json!({"removed": removed})).into_response()
}

async fn post_hook(
    State(inner): State<Arc<Inner>>,
    Path((comp_id, token)): Path<(String, String)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let public_key = {
        let computers = inner.computers.lock().unwrap();
        match computers.get(&comp_id) {
            Some(comp) if comp.hook_token.as_deref() == Some(token.as_str()) => {
                comp.public_key.clone()
            }
            _ => return error(StatusCode::NOT_FOUND, "hook_not_found"),
        }
    };
    if body.len() > 1_000_000 {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
    }
    let sealed = match crate::crypto::seal_hook(
        &public_key,
        &comp_id,
        &crate::crypto::HookHeader {
            received_at: now_ms(),
            webhook_id: header("webhook-id"),
            webhook_timestamp: header("webhook-timestamp"),
            webhook_signature: header("webhook-signature"),
        },
        &body,
    ) {
        Ok(sealed) => sealed,
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    if !inner.queue_hook(&comp_id, sealed) {
        return error(StatusCode::TOO_MANY_REQUESTS, "queue_full");
    }
    Json(json!({"received": true})).into_response()
}

async fn create_whatsapp_hook_route(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let Some(verify_token) = body
        .get("verify_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token = URL_SAFE_NO_PAD.encode(bytes);
    if let Some(comp) = inner.computers.lock().unwrap().get_mut(&comp_id) {
        comp.whatsapp_hook_token = Some(token.clone());
        comp.whatsapp_verify_token = Some(verify_token.to_owned());
    }
    let base = inner.url.lock().unwrap().trim_end_matches('/').to_owned();
    (
        StatusCode::CREATED,
        Json(json!({"hook": {"url": format!("{base}/hooks/whatsapp/{comp_id}/{token}"), "created_at": now_ms()}})),
    )
        .into_response()
}

async fn delete_whatsapp_hook_route(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut computers = inner.computers.lock().unwrap();
    let removed = computers.get_mut(&comp_id).is_some_and(|comp| {
        comp.whatsapp_verify_token = None;
        comp.whatsapp_hook_token.take().is_some()
    });
    Json(json!({"removed": removed})).into_response()
}

async fn get_whatsapp_hook(
    State(inner): State<Arc<Inner>>,
    Path((comp_id, token)): Path<(String, String)>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> Response {
    let expected_verify = {
        let computers = inner.computers.lock().unwrap();
        match computers.get(&comp_id) {
            Some(comp) if comp.whatsapp_hook_token.as_deref() == Some(token.as_str()) => {
                comp.whatsapp_verify_token.clone()
            }
            _ => return error(StatusCode::NOT_FOUND, "hook_not_found"),
        }
    };
    let mode = params.get("hub.mode").map(String::as_str);
    let verify = params.get("hub.verify_token").map(String::as_str);
    let challenge = params.get("hub.challenge").map(String::as_str);
    if mode != Some("subscribe")
        || verify != expected_verify.as_deref()
        || challenge.is_none_or(str::is_empty)
    {
        return error(StatusCode::FORBIDDEN, "invalid_verify_token");
    }
    (StatusCode::OK, challenge.unwrap().to_owned()).into_response()
}

async fn post_whatsapp_hook(
    State(inner): State<Arc<Inner>>,
    Path((comp_id, token)): Path<(String, String)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let sig = headers
        .get("x-hub-signature-256")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let public_key = {
        let computers = inner.computers.lock().unwrap();
        match computers.get(&comp_id) {
            Some(comp) if comp.whatsapp_hook_token.as_deref() == Some(token.as_str()) => {
                comp.public_key.clone()
            }
            _ => return error(StatusCode::NOT_FOUND, "hook_not_found"),
        }
    };
    if body.len() > 1_000_000 {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
    }
    let received_at = headers
        .get("x-test-received-at-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or_else(now_ms);
    let sealed = match crate::crypto::seal_hook(
        &public_key,
        &comp_id,
        &crate::crypto::HookHeader {
            received_at,
            webhook_id: None,
            webhook_timestamp: None,
            webhook_signature: sig,
        },
        &body,
    ) {
        Ok(sealed) => sealed,
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    if !inner.queue_hook(&comp_id, sealed) {
        return error(StatusCode::TOO_MANY_REQUESTS, "queue_full");
    }
    Json(json!({"received": true})).into_response()
}

async fn create_pairing_code(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    inner.pairing_requests.fetch_add(1, Ordering::SeqCst);
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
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
    if let Some(comp) = inner.computers.lock().unwrap().get_mut(&comp_id) {
        comp.pairing = Some(FakePairing {
            id: id.clone(),
            code,
            expires_at,
            redeemed: None,
        });
    }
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
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let computers = inner.computers.lock().unwrap();
    let Some(live) = computers
        .get(&comp_id)
        .and_then(|c| c.pairing.as_ref())
        .filter(|p| p.id == id)
    else {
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
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut computers = inner.computers.lock().unwrap();
    let Some(comp) = computers.get_mut(&comp_id) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let cancelled = comp
        .pairing
        .as_ref()
        .is_some_and(|p| p.id == id && p.redeemed.is_none());
    if cancelled {
        comp.pairing = None;
    }
    Json(json!({"cancelled": cancelled})).into_response()
}

async fn remove_paired_device(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(comp_id) = inner.computer_id_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    let mut paired = inner.paired.lock().unwrap();
    let existed = paired.iter().any(|(c, d)| c == &comp_id && d == &id);
    if !existed {
        return error(StatusCode::NOT_FOUND, "device_not_found");
    }
    paired.retain(|(c, d)| !(c == &comp_id && d == &id));
    drop(paired);
    inner
        .paired_devices
        .lock()
        .unwrap()
        .retain(|d| !(d.computer_id == comp_id && d.id == id));
    inner.devices.lock().unwrap().retain(|d| d.id != id);
    Json(json!({"removed": true, "device_id": id})).into_response()
}

// ---------------------------------------------------------------------------
// Code-paired device HTTP routes & real device relay bridge (PROTOCOL.md §4.5, §6.2, §10.2)
// ---------------------------------------------------------------------------

async fn redeem_pairing_code_http(
    State(inner): State<Arc<Inner>>,
    Json(body): Json<Value>,
) -> Response {
    let Some(name) = body["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 100)
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let Some(public_key) = body["public_key"]
        .as_str()
        .and_then(|key| URL_SAFE_NO_PAD.decode(key).ok())
        .filter(|bytes| crate::crypto::validate_p256_public_key(bytes).is_ok())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_public_key");
    };
    let Some(raw_code) = body["code"].as_str() else {
        return error(StatusCode::BAD_REQUEST, "invalid_pairing_code");
    };
    let normalized = normalize_pairing_code(raw_code);
    if normalized.is_empty() {
        return error(StatusCode::BAD_REQUEST, "invalid_pairing_code");
    }

    let now = now_ms();
    let mut computers = inner.computers.lock().unwrap();
    let matched_comp_id = computers.iter().find_map(|(id, comp)| {
        let live = comp.pairing.as_ref()?;
        (live.code == normalized && live.redeemed.is_none() && live.expires_at > now)
            .then(|| id.clone())
    });
    let Some(comp_id) = matched_comp_id else {
        return error(StatusCode::BAD_REQUEST, "invalid_pairing_code");
    };

    let limit = inner.max_paired_devices.load(Ordering::SeqCst);
    let mut paired_devices = inner.paired_devices.lock().unwrap();
    let mut paired = inner.paired.lock().unwrap();

    // Re-pairing with the same public key replaces the old row without consuming a slot (§10.4).
    let existing_same_key_id = paired_devices
        .iter()
        .find(|d| d.computer_id == comp_id && d.public_key == public_key)
        .map(|d| d.id.clone());
    let current_count = paired
        .iter()
        .filter(|(cid, did)| {
            cid == &comp_id && existing_same_key_id.as_deref() != Some(did.as_str())
        })
        .count();
    if current_count >= limit {
        // PROTOCOL.md §10.2: do not burn the code when the computer is full.
        return error(StatusCode::FORBIDDEN, "too_many_paired_devices");
    }

    if let Some(old_id) = existing_same_key_id {
        paired_devices.retain(|d| d.id != old_id);
        paired.retain(|(_, did)| did != &old_id);
    }

    let device_id = uuid_like();
    let credential = format!("zhd_{}", uuid_like());
    let public_key_hash = crate::crypto::hash_b64(&public_key);
    let record = FakePairedDevice {
        id: device_id.clone(),
        name: name.clone(),
        computer_id: comp_id.clone(),
        user_id: inner.user_id.clone(),
        public_key: public_key.clone(),
        public_key_hash: public_key_hash.clone(),
        credential: credential.clone(),
    };
    paired_devices.push(record);
    paired.push((comp_id.clone(), device_id.clone()));

    let comp = computers.get_mut(&comp_id).expect("matched computer");
    if let Some(live) = comp.pairing.as_mut() {
        live.redeemed = Some((device_id.clone(), name.clone()));
    }
    let comp_name = comp.name.clone();
    let comp_pub_b64 = URL_SAFE_NO_PAD.encode(&comp.public_key);
    let comp_online = comp.socket.is_some();

    (
        StatusCode::CREATED,
        Json(json!({
            "device": {
                "id": device_id,
                "name": name,
                "public_key": URL_SAFE_NO_PAD.encode(&public_key),
                "public_key_hash": public_key_hash,
                "computer_id": comp_id,
                "created_at": now,
                "updated_at": now,
            },
            "computer": {
                "id": comp_id,
                "name": comp_name,
                "public_key": comp_pub_b64,
                "last_seen_at": null,
                "online": comp_online,
            },
            "credential": credential,
        })),
    )
        .into_response()
}

async fn issue_access_pass_http(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(computer_id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let pause = inner.pause_access_pass.lock().unwrap().take();
    if let Some((entered, release)) = pause {
        let _ = entered.send(());
        let _ = release.await;
    }
    if let Some((status, code)) = inner.refuse_access_pass.lock().unwrap().take() {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return error(status, &code);
    }
    let Some(device_id) = body["device_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let Some(paired) = inner.paired_device_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    if paired.id != device_id {
        return error(StatusCode::NOT_FOUND, "device_not_found");
    }
    if paired.computer_id != computer_id {
        return error(StatusCode::NOT_FOUND, "computer_not_found");
    }
    let computer_public_key = {
        let computers = inner.computers.lock().unwrap();
        let Some(comp) = computers.get(&computer_id) else {
            return error(StatusCode::NOT_FOUND, "computer_not_found");
        };
        inner
            .override_access_pass_computer_key
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| comp.public_key.clone())
    };
    let iat = now_secs();
    let exp = iat + 60;
    let token = inner.sign_pass(json!({
        "iss": inner.url.lock().unwrap().trim_end_matches('/'),
        "aud": computer_id,
        "sub": paired.user_id,
        "device_id": paired.id,
        "device_pub_hash": paired.public_key_hash,
        "scope": "computer:connect",
        "jti": uuid_like(),
        "iat": iat,
        "exp": exp,
    }));
    Json(json!({
        "token": token,
        "expires_at": (exp * 1000) as i64,
        "computer_id": computer_id,
        "computer_public_key": URL_SAFE_NO_PAD.encode(&computer_public_key),
        "device_id": paired.id,
    }))
    .into_response()
}

async fn delete_paired_device_me(State(inner): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    let pause = inner.pause_delete_device_me.lock().unwrap().take();
    if let Some((entered, release)) = pause {
        let _ = entered.send(());
        if matches!(release.await, Ok(true)) {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "service_error");
        }
    }
    let Some(paired) = inner.paired_device_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    inner
        .paired_devices
        .lock()
        .unwrap()
        .retain(|d| d.id != paired.id);
    inner
        .paired
        .lock()
        .unwrap()
        .retain(|(_, did)| did != &paired.id);
    inner.devices.lock().unwrap().retain(|d| d.id != paired.id);
    inner.disconnect_device(&paired.computer_id, &paired.id, 4004, "device_removed");
    Json(json!({"removed": true, "device_id": paired.id})).into_response()
}

async fn device_relay(
    State(inner): State<Arc<Inner>>,
    headers: HeaderMap,
    Path(computer_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let device_id = query
        .get("device_id")
        .cloned()
        .or_else(|| {
            headers
                .get("x-zerohead-device-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .unwrap_or_default();

    let Some(paired) = inner.paired_device_for_headers(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated");
    };
    if device_id.is_empty() {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }
    if paired.id != device_id {
        return error(StatusCode::FORBIDDEN, "device_not_registered");
    }
    if paired.computer_id != computer_id
        || !inner.computers.lock().unwrap().contains_key(&computer_id)
    {
        return error(StatusCode::NOT_FOUND, "computer_not_found");
    }

    upgrade
        .max_message_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| device_relay_socket(inner, computer_id, device_id, socket))
}

async fn device_relay_socket(
    inner: Arc<Inner>,
    computer_id: String,
    device_id: String,
    mut socket: WebSocket,
) {
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let conn_id = inner.next_conn.fetch_add(1, Ordering::SeqCst);

    let setup: Result<mpsc::UnboundedSender<Message>, (u16, &'static str)> = {
        let mut computers = inner.computers.lock().unwrap();
        if let Some(comp) = computers.get_mut(&computer_id) {
            if let Some(sock) = comp.socket.as_ref() {
                if comp.channels.len() >= MAX_DEVICE_SOCKETS_PER_COMPUTER {
                    Err((4008, "too_many_connections"))
                } else {
                    comp.channels.insert(
                        conn_id,
                        LiveChannel {
                            device_id: device_id.clone(),
                            tx: events_tx,
                        },
                    );
                    Ok(sock.out.clone())
                }
            } else {
                Err((4002, "computer_offline"))
            }
        } else {
            Err((4003, "computer_unlinked"))
        }
    };
    let computer_out = match setup {
        Ok(out) => out,
        Err((code, reason)) => {
            let _ = socket
                .send(Message::Close(Some(WsCloseFrame {
                    code,
                    reason: reason.into(),
                })))
                .await;
            return;
        }
    };

    // Send OPEN to the computer before reading any frames from the device so OPEN always
    // precedes DATA(Message 0).
    let open_frame = Frame {
        kind: FrameType::Open,
        conn_id,
        payload: device_id.as_bytes().to_vec(),
    };
    if let Ok(encoded) = open_frame.encode() {
        let _ = computer_out.send(Message::Binary(encoded.into()));
    }

    let (mut sink, mut stream) = socket.split();
    let mut computer_initiated_close = false;

    loop {
        tokio::select! {
            event = events_rx.recv() => {
                match event {
                    Some(FakeEvent::Data(payload)) => {
                        if sink.send(Message::Binary(payload.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(FakeEvent::Closed { code, reason }) => {
                        computer_initiated_close = true;
                        let _ = sink
                            .send(Message::Close(Some(WsCloseFrame {
                                code,
                                reason: reason.into(),
                            })))
                            .await;
                        break;
                    }
                    None => {
                        computer_initiated_close = true;
                        let _ = sink
                            .send(Message::Close(Some(WsCloseFrame {
                                code: 4002,
                                reason: "computer_offline".into(),
                            })))
                            .await;
                        break;
                    }
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Binary(bytes))) => {
                        inner.device_frames.lock().unwrap().push(std::time::Instant::now());
                        if bytes.len() > MAX_RELAY_PAYLOAD {
                            let _ = sink
                                .send(Message::Close(Some(WsCloseFrame {
                                    code: 1009,
                                    reason: "message_too_big".into(),
                                })))
                                .await;
                            let payload = CloseFrame {
                                code: 1009,
                                reason: "message_too_big".into(),
                            }
                            .encode()
                            .unwrap_or_default();
                            send_close_to_computer(&computer_out, conn_id, payload);
                            computer_initiated_close = true;
                            break;
                        }
                        let frame = Frame {
                            kind: FrameType::Data,
                            conn_id,
                            payload: bytes.to_vec(),
                        };
                        if let Ok(encoded) = frame.encode() {
                            let _ = computer_out.send(Message::Binary(encoded.into()));
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if text == "ping" {
                            if sink.send(Message::Text("pong".into())).await.is_err() {
                                break;
                            }
                        } else {
                            let _ = sink
                                .send(Message::Close(Some(WsCloseFrame {
                                    code: 1003,
                                    reason: "unsupported_data".into(),
                                })))
                                .await;
                            let payload = CloseFrame {
                                code: 1003,
                                reason: "unsupported_data".into(),
                            }
                            .encode()
                            .unwrap_or_default();
                            send_close_to_computer(&computer_out, conn_id, payload);
                            computer_initiated_close = true;
                            break;
                        }
                    }
                    Some(Ok(Message::Close(maybe))) => {
                        let payload = maybe
                            .and_then(|c| {
                                CloseFrame {
                                    code: c.code,
                                    reason: c.reason.to_string(),
                                }
                                .encode()
                                .ok()
                            })
                            .unwrap_or_default();
                        send_close_to_computer(&computer_out, conn_id, payload);
                        computer_initiated_close = true;
                        break;
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Err(_)) | None => {
                        break;
                    }
                }
            }
        }
    }

    let was_present = inner
        .computers
        .lock()
        .unwrap()
        .get_mut(&computer_id)
        .is_some_and(|c| c.channels.remove(&conn_id).is_some());
    if was_present && !computer_initiated_close {
        send_close_to_computer(&computer_out, conn_id, Vec::new());
    }
}

fn send_close_to_computer(
    computer_out: &mpsc::UnboundedSender<Message>,
    conn_id: u32,
    payload: Vec<u8>,
) {
    let frame = Frame {
        kind: FrameType::Close,
        conn_id,
        payload,
    };
    if let Ok(encoded) = frame.encode() {
        let _ = computer_out.send(Message::Binary(encoded.into()));
    }
}
