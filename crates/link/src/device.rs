//! Production device-side Connect E2EE and relay channel (PROTOCOL.md §6, §7, §9, §10).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use futures_util::{SinkExt, StreamExt};
use hpke::{
    Deserializable, OpModeS, Serializable,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, Kem},
    setup_sender,
};
use rand::rngs::OsRng;
use thiserror::Error;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        protocol::{
            CloseFrame as WsCloseFrame, Message, WebSocketConfig, frame::coding::CloseCode,
        },
    },
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{validate_p256_keypair, validate_p256_public_key};
use crate::framing::MAX_RELAY_PAYLOAD;
use crate::http::percent_encode_path_segment;
use crate::{CloseFrame, ConnectConfig, DeviceKeys, DeviceLink, LinkError};

type KemSuite = DhP256HkdfSha256;
type HpkeSender = hpke::aead::AeadCtxS<AesGcm256, HkdfSha256, KemSuite>;

const PROTOCOL_VERSION: u8 = 0x01;
const DIR_DEVICE_TO_COMPUTER: u8 = 0x00;
const DIR_COMPUTER_TO_DEVICE: u8 = 0x01;
const MIN_DATA_FRAME_BYTES: usize = 8 + 16;
const SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const OUTBOUND_QUEUE_CAPACITY: usize = 32;
const INCOMING_QUEUE_CAPACITY: usize = 64;

/// Largest plaintext payload per E2EE frame: 1 MiB minus 8-byte seq and 16-byte GCM tag (§7.4).
pub const MAX_DEVICE_PLAINTEXT_BYTES: usize = MAX_RELAY_PAYLOAD - MIN_DATA_FRAME_BYTES;
/// Outbound frames allowed per [`DEVICE_PACE_WINDOW`] (Message 0 included).
/// The relay enforces 120 frames / 10 s on arrival (§6.5); two windows plus Message 0 stay inside it.
pub const DEVICE_PACE_LIMIT: usize = 59;
/// Rolling window for [`DevicePacer`].
pub const DEVICE_PACE_WINDOW: Duration = Duration::from_secs(10);

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum DeviceError {
    #[error("Connect error: {0}")]
    Link(#[from] LinkError),
    #[error("channel closed: {} {}", .0.code, .0.reason)]
    Closed(CloseFrame),
    #[error("plaintext exceeds maximum E2EE frame size ({MAX_DEVICE_PLAINTEXT_BYTES} bytes)")]
    MessageTooLarge,
}

/// Rolling-window outbound frame pacer so a device stays within the relay's 120 msgs / 10 s limit
/// (PROTOCOL.md §6.5). Message 0 counts as the first frame.
#[derive(Clone, Debug)]
pub struct DevicePacer {
    stamps: VecDeque<Instant>,
    max_frames: usize,
    window: Duration,
}

impl Default for DevicePacer {
    fn default() -> Self {
        Self::new(DEVICE_PACE_LIMIT, DEVICE_PACE_WINDOW)
    }
}

impl DevicePacer {
    pub fn new(max_frames: usize, window: Duration) -> Self {
        Self {
            stamps: VecDeque::new(),
            max_frames: max_frames.max(1),
            window,
        }
    }

    fn prune(&mut self, now: Instant) {
        while self
            .stamps
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) >= self.window)
        {
            self.stamps.pop_front();
        }
    }

    /// Counts a frame sent at `now` (used for Message 0 and each sealed data frame).
    pub fn record_at(&mut self, now: Instant) {
        self.prune(now);
        self.stamps.push_back(now);
    }

    /// Returns `None` when a frame may be sent immediately at `now`, or `Some(deadline)` when the
    /// oldest counted frame leaves the rolling window.
    pub fn next_allowed(&mut self, now: Instant) -> Option<Instant> {
        self.prune(now);
        if self.stamps.len() < self.max_frames {
            None
        } else {
            self.stamps.front().map(|first| *first + self.window)
        }
    }

    /// Waits until one more frame may be sent, then records it.
    pub async fn take(&mut self) {
        loop {
            let now = Instant::now();
            match self.next_allowed(now) {
                None => {
                    self.stamps.push_back(now);
                    return;
                }
                Some(deadline) => tokio::time::sleep_until(deadline).await,
            }
        }
    }
}

/// Device half of the HPKE `mode_auth` E2EE session (PROTOCOL.md §7).
pub struct DeviceCrypto {
    sender: Option<HpkeSender>,
    c2d_key: [u8; 32],
    c2d_nonce: [u8; 12],
    next_d2c_seq: u64,
    expected_c2d_seq: u64,
    d2c_exhausted: bool,
    c2d_exhausted: bool,
    failed: bool,
}

impl Drop for DeviceCrypto {
    fn drop(&mut self) {
        self.wipe();
    }
}

#[cfg(any(test, feature = "test-support"))]
struct FixedIkmRng<'a> {
    bytes: &'a [u8],
    pos: usize,
}

#[cfg(any(test, feature = "test-support"))]
impl rand_core::RngCore for FixedIkmRng<'_> {
    fn next_u32(&mut self) -> u32 {
        let mut buf = [0u8; 4];
        self.fill_bytes(&mut buf);
        u32::from_le_bytes(buf)
    }

    fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        self.fill_bytes(&mut buf);
        u64::from_le_bytes(buf)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        let available = self.bytes.len().saturating_sub(self.pos);
        let take = dest.len().min(available);
        dest[..take].copy_from_slice(&self.bytes[self.pos..self.pos + take]);
        dest[take..].fill(0);
        self.pos += take;
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl rand_core::CryptoRng for FixedIkmRng<'_> {}

impl DeviceCrypto {
    /// Runs HPKE `SetupAuthS` and builds Message 0 carrying `access_pass` (§7.2, §7.3).
    pub fn start_handshake(
        keys: &DeviceKeys,
        computer_public_key: &[u8],
        computer_id: &str,
        access_pass: &str,
    ) -> Result<(Self, Vec<u8>), CloseFrame> {
        Self::start_handshake_with_rng(
            keys,
            computer_public_key,
            computer_id,
            access_pass,
            &mut OsRng,
        )
    }

    /// Vector-test entry point: fixes the ephemeral key seed (`ephemeral_ikm_hex`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn start_handshake_deterministic(
        keys: &DeviceKeys,
        computer_public_key: &[u8],
        computer_id: &str,
        access_pass: &str,
        ephemeral_ikm: &[u8],
    ) -> Result<(Self, Vec<u8>), CloseFrame> {
        if ephemeral_ikm.len() < 32 {
            return Err(close_decryption_failed());
        }
        let mut rng = FixedIkmRng {
            bytes: ephemeral_ikm,
            pos: 0,
        };
        Self::start_handshake_with_rng(
            keys,
            computer_public_key,
            computer_id,
            access_pass,
            &mut rng,
        )
    }

    /// Vector-test entry point: builds a session from exported `c2d_key` and `c2d_base_nonce`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_exporter_for_test(c2d_key: [u8; 32], c2d_base_nonce: [u8; 12]) -> Self {
        Self {
            sender: None,
            c2d_key,
            c2d_nonce: c2d_base_nonce,
            next_d2c_seq: 1,
            expected_c2d_seq: 0,
            d2c_exhausted: true,
            c2d_exhausted: false,
            failed: false,
        }
    }

    fn start_handshake_with_rng<R: rand_core::RngCore + rand_core::CryptoRng>(
        keys: &DeviceKeys,
        computer_public_key: &[u8],
        computer_id: &str,
        access_pass: &str,
        csprng: &mut R,
    ) -> Result<(Self, Vec<u8>), CloseFrame> {
        let pk_r = validate_p256_public_key(computer_public_key).map_err(|_| CloseFrame {
            code: 4400,
            reason: "invalid_computer_key".into(),
        })?;
        validate_p256_keypair(keys.private_key_bytes(), &keys.public_key)
            .map_err(|_| close_decryption_failed())?;
        let sk_s = <KemSuite as Kem>::PrivateKey::from_bytes(keys.private_key_bytes())
            .map_err(|_| close_decryption_failed())?;
        let pk_s = <KemSuite as Kem>::PublicKey::from_bytes(&keys.public_key)
            .map_err(|_| close_decryption_failed())?;
        let info = format!("zerohead-connect-e2ee-v1:{computer_id}");
        let (enc, mut sender) = setup_sender::<AesGcm256, HkdfSha256, KemSuite, _>(
            &OpModeS::Auth((sk_s, pk_s)),
            &pk_r,
            info.as_bytes(),
            csprng,
        )
        .map_err(|_| close_decryption_failed())?;

        let mut header = Vec::with_capacity(131);
        header.push(PROTOCOL_VERSION);
        header.extend_from_slice(&enc.to_bytes());
        header.extend_from_slice(&keys.public_key);

        let pt_0 = Zeroizing::new(
            serde_json::to_vec(&serde_json::json!({ "access_pass": access_pass }))
                .map_err(|_| close_decryption_failed())?,
        );
        let ct_0 = sender
            .seal(&pt_0, &header)
            .map_err(|_| close_decryption_failed())?;

        let mut handshake = Vec::with_capacity(header.len() + ct_0.len());
        handshake.extend_from_slice(&header);
        handshake.extend_from_slice(&ct_0);
        if handshake.len() > MAX_RELAY_PAYLOAD {
            return Err(CloseFrame {
                code: 1009,
                reason: "message_too_big".into(),
            });
        }

        let mut c2d_key = [0u8; 32];
        let mut c2d_nonce = [0u8; 12];
        if sender
            .export(b"zerohead-connect-e2ee-v1-c2d-key", &mut c2d_key)
            .is_err()
        {
            c2d_key.zeroize();
            c2d_nonce.zeroize();
            return Err(close_decryption_failed());
        }
        if sender
            .export(b"zerohead-connect-e2ee-v1-c2d-nonce", &mut c2d_nonce)
            .is_err()
        {
            c2d_key.zeroize();
            c2d_nonce.zeroize();
            return Err(close_decryption_failed());
        }

        Ok((
            Self {
                sender: Some(sender),
                c2d_key,
                c2d_nonce,
                next_d2c_seq: 1,
                expected_c2d_seq: 0,
                d2c_exhausted: false,
                c2d_exhausted: false,
                failed: false,
            },
            handshake,
        ))
    }

    /// Seals one Device → Computer message (§7.4). Refuses plaintexts larger than
    /// [`MAX_DEVICE_PLAINTEXT_BYTES`] without ending the session (§9.4).
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, DeviceError> {
        if plaintext.len() > MAX_DEVICE_PLAINTEXT_BYTES {
            return Err(DeviceError::MessageTooLarge);
        }
        if self.failed || self.d2c_exhausted {
            self.wipe();
            return Err(DeviceError::Closed(close_decryption_failed()));
        }
        let seq = self.next_d2c_seq;
        let seq_bytes = seq.to_be_bytes();
        let mut aad = [0u8; 10];
        aad[0] = PROTOCOL_VERSION;
        aad[1] = DIR_DEVICE_TO_COMPUTER;
        aad[2..].copy_from_slice(&seq_bytes);

        let Some(sender) = self.sender.as_mut() else {
            self.wipe();
            return Err(DeviceError::Closed(close_decryption_failed()));
        };
        let Ok(ct) = sender.seal(plaintext, &aad) else {
            self.wipe();
            return Err(DeviceError::Closed(close_decryption_failed()));
        };
        if let Some(next) = seq.checked_add(1) {
            self.next_d2c_seq = next;
        } else {
            self.d2c_exhausted = true;
        }
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Opens one Computer → Device message (§7.5). Enforces strict monotonic `seq` before
    /// decryption; any failure immediately wipes all session keys (§7.6).
    pub fn open(&mut self, frame: &[u8]) -> Result<Vec<u8>, CloseFrame> {
        if frame.len() > MAX_RELAY_PAYLOAD {
            self.wipe();
            return Err(CloseFrame {
                code: 1009,
                reason: "message_too_big".into(),
            });
        }
        if self.failed || self.c2d_exhausted || frame.len() < MIN_DATA_FRAME_BYTES {
            return self.fail_close();
        }
        let Ok(seq_bytes): Result<[u8; 8], _> = frame[..8].try_into() else {
            return self.fail_close();
        };
        let seq = u64::from_be_bytes(seq_bytes);
        if seq != self.expected_c2d_seq {
            return self.fail_close();
        }

        let mut nonce = self.c2d_nonce;
        for (i, b) in seq_bytes.iter().enumerate() {
            nonce[i + 4] ^= b;
        }
        let mut aad = [0u8; 10];
        aad[0] = PROTOCOL_VERSION;
        aad[1] = DIR_COMPUTER_TO_DEVICE;
        aad[2..].copy_from_slice(&seq_bytes);

        let Ok(cipher) = Aes256Gcm::new_from_slice(&self.c2d_key) else {
            nonce.zeroize();
            return self.fail_close();
        };
        let res = cipher.decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &frame[8..],
                aad: &aad,
            },
        );
        nonce.zeroize();

        let Ok(plaintext) = res else {
            return self.fail_close();
        };
        if let Some(next) = self.expected_c2d_seq.checked_add(1) {
            self.expected_c2d_seq = next;
        } else {
            self.c2d_exhausted = true;
        }
        Ok(plaintext)
    }

    /// Discards session key material. Every later `seal`/`open` fails.
    ///
    /// `c2d_key` and `c2d_nonce` are zeroized, then the HPKE sender is dropped.
    /// `hpke` 0.12 `AeadCtx` implements neither `Zeroize` nor its own wiping
    /// `Drop`. Its field drops do wipe the exporter secret, the base nonce, and
    /// the sequence counter. The AES-GCM key schedule inside the context does
    /// not: `hpke` does not enable `aes-gcm`'s `zeroize` feature and the context
    /// has no wipe method. The computer `SecureChannel` drops its receiver the
    /// same way.
    pub fn wipe(&mut self) {
        self.failed = true;
        self.sender.take();
        self.c2d_key.zeroize();
        self.c2d_nonce.zeroize();
    }

    pub fn is_failed(&self) -> bool {
        self.failed
    }

    fn fail_close<T>(&mut self) -> Result<T, CloseFrame> {
        self.wipe();
        Err(close_decryption_failed())
    }
}

fn close_decryption_failed() -> CloseFrame {
    CloseFrame {
        code: 4400,
        reason: "decryption_failed".into(),
    }
}

fn default_close_reason(code: u16) -> &'static str {
    match code {
        1000 => "normal_closure",
        1002 => "protocol_error",
        1003 => "unsupported_data",
        1009 => "message_too_big",
        4001 => "replaced_by_new_connection",
        4002 => "computer_offline",
        4003 => "computer_unlinked",
        4004 => "device_removed",
        4005 => "computer_reconnected",
        4008 => "too_many_connections",
        4009 => "rate_limited",
        4010 => "conn_id_exhausted",
        4400 => "decryption_failed",
        4401 => "unauthorized",
        _ => "",
    }
}

/// PROTOCOL.md §9.5: a device sends 1000 and 3000..=4999 as-is; 1003 and 1009 go on the wire as
/// 4400 with their documented reason string.
fn wire_close_frame(close: &CloseFrame) -> Option<WsCloseFrame> {
    if close.code == 1006 {
        return None;
    }
    let wire_code = if close.code == 1000 || close.code >= 3000 {
        close.code
    } else {
        4400
    };
    let mut reason = close.reason.clone();
    while reason.len() > 123 {
        reason.pop();
    }
    Some(WsCloseFrame {
        code: CloseCode::from(wire_code),
        reason: reason.into(),
    })
}

struct OutboundCmd {
    plaintext: Vec<u8>,
    done: oneshot::Sender<Result<(), DeviceError>>,
}

struct CloseSignal {
    tx: watch::Sender<bool>,
}

impl CloseSignal {
    fn trigger(&self) {
        let _ = self.tx.send(true);
    }
}

impl Drop for CloseSignal {
    fn drop(&mut self) {
        self.trigger();
    }
}

/// An open end-to-end encrypted relay channel from a code-paired device to one computer.
pub struct DeviceChannel {
    sender: DeviceSender,
    receiver: DeviceReceiver,
    task: Option<JoinHandle<()>>,
}

/// Sending half of a [`DeviceChannel`] (see [`DeviceChannel::split`]).
#[derive(Clone)]
pub struct DeviceSender {
    out_tx: mpsc::Sender<OutboundCmd>,
    closed: watch::Receiver<Option<CloseFrame>>,
    close_signal: Arc<CloseSignal>,
}

/// Receiving half of a [`DeviceChannel`] (see [`DeviceChannel::split`]).
pub struct DeviceReceiver {
    incoming: mpsc::Receiver<Vec<u8>>,
    closed: watch::Receiver<Option<CloseFrame>>,
    _close_signal: Arc<CloseSignal>,
}

impl DeviceChannel {
    /// Fetches a fresh 60-second access pass, checks the computer's public key byte-for-byte
    /// against the pin in `link` (§9.2), opens the Connect device relay socket, and sends
    /// Message 0 (§7.3).
    pub async fn connect(
        cfg: &ConnectConfig,
        link: &DeviceLink,
        keys: &DeviceKeys,
    ) -> Result<Self, DeviceError> {
        Self::connect_with_pacer(cfg, link, keys, DevicePacer::default()).await
    }

    /// Same as [`DeviceChannel::connect`] with a caller-supplied [`DevicePacer`].
    pub async fn connect_with_pacer(
        cfg: &ConnectConfig,
        link: &DeviceLink,
        keys: &DeviceKeys,
        pacer: DevicePacer,
    ) -> Result<Self, DeviceError> {
        if link.computer_id.is_empty() || link.device_id.is_empty() || link.credential.is_empty() {
            return Err(DeviceError::Link(LinkError::InvalidConfiguration));
        }
        let pass = crate::fetch_access_pass(cfg, link).await?;
        if pass.computer_id != link.computer_id || pass.device_id != link.device_id {
            return Err(DeviceError::Link(LinkError::InvalidResponse));
        }

        // PROTOCOL.md §9.2: verify key validity and compare against the pinned key byte-for-byte
        // before opening any socket or building Message 0.
        if validate_p256_public_key(&pass.computer_public_key).is_err()
            || validate_p256_public_key(&link.computer_public_key).is_err()
        {
            return Err(DeviceError::Closed(CloseFrame {
                code: 4400,
                reason: "invalid_computer_key".into(),
            }));
        }
        if pass.computer_public_key != link.computer_public_key {
            return Err(DeviceError::Closed(CloseFrame {
                code: 4400,
                reason: "computer_key_mismatch".into(),
            }));
        }

        let (crypto, handshake) = DeviceCrypto::start_handshake(
            keys,
            &pass.computer_public_key,
            &link.computer_id,
            &pass.token,
        )
        .map_err(DeviceError::Closed)?;

        let encoded_computer = percent_encode_path_segment(&link.computer_id);
        let mut ws_url = cfg.endpoint(&format!("v1/relay/device/{encoded_computer}"))?;
        match ws_url.scheme() {
            "https" => {
                ws_url
                    .set_scheme("wss")
                    .map_err(|()| LinkError::InvalidConfiguration)?;
            }
            "http" => {
                ws_url
                    .set_scheme("ws")
                    .map_err(|()| LinkError::InvalidConfiguration)?;
            }
            _ => return Err(DeviceError::Link(LinkError::InvalidConfiguration)),
        }
        ws_url
            .query_pairs_mut()
            .append_pair("device_id", &link.device_id);

        Self::connect_raw_ws_inner(
            ws_url,
            Some(&link.credential),
            crypto,
            handshake,
            pacer,
            cfg.ws_connect_timeout,
            cfg.ws_write_timeout,
        )
        .await
    }

    /// Test helper: connects a pre-built handshake to any WebSocket URL.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn connect_raw_ws(
        ws_url: Url,
        bearer: Option<&str>,
        crypto: DeviceCrypto,
        handshake: Vec<u8>,
        pacer: DevicePacer,
        connect_timeout: Duration,
        write_timeout: Duration,
    ) -> Result<Self, DeviceError> {
        Self::connect_raw_ws_inner(
            ws_url,
            bearer,
            crypto,
            handshake,
            pacer,
            connect_timeout,
            write_timeout,
        )
        .await
    }

    async fn connect_raw_ws_inner(
        ws_url: Url,
        bearer: Option<&str>,
        mut crypto: DeviceCrypto,
        handshake: Vec<u8>,
        mut pacer: DevicePacer,
        connect_timeout: Duration,
        write_timeout: Duration,
    ) -> Result<Self, DeviceError> {
        let mut req = ws_url
            .as_str()
            .into_client_request()
            .map_err(|_| LinkError::InvalidConfiguration)?;
        if let Some(token) = bearer {
            let auth_value = format!("Bearer {token}")
                .parse()
                .map_err(|_| LinkError::InvalidConfiguration)?;
            req.headers_mut().insert("authorization", auth_value);
        }

        // Allow slightly more than 1 MiB into the reader so an oversized frame from the peer
        // reaches our loop and reports 1009 `message_too_big` instead of a generic transport error.
        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(2 * 1024 * 1024);
        ws_config.max_frame_size = Some(2 * 1024 * 1024);

        let connect_res = tokio::time::timeout(
            connect_timeout,
            connect_async_with_config(req, Some(ws_config), false),
        )
        .await;

        let (socket, _) = match connect_res {
            Ok(Ok(pair)) => pair,
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => {
                crypto.wipe();
                return Err(DeviceError::Link(match resp.status().as_u16() {
                    401 => LinkError::Unlinked,
                    403 => LinkError::Refused("device_not_registered".into()),
                    404 => LinkError::Refused("computer_not_found".into()),
                    429 => LinkError::Refused("rate_limited".into()),
                    s if s >= 500 || (300..400).contains(&s) => LinkError::Request,
                    _ => LinkError::Rejected,
                }));
            }
            Ok(Err(_)) => {
                crypto.wipe();
                return Err(DeviceError::Closed(CloseFrame {
                    code: 1006,
                    reason: "connect_failed".into(),
                }));
            }
            Err(_) => {
                crypto.wipe();
                return Err(DeviceError::Closed(CloseFrame {
                    code: 1006,
                    reason: "connect_timeout".into(),
                }));
            }
        };

        let (mut sink, mut stream) = socket.split();
        let send_handshake =
            tokio::time::timeout(write_timeout, sink.send(Message::Binary(handshake.into()))).await;
        if !matches!(send_handshake, Ok(Ok(()))) {
            crypto.wipe();
            // If the relay already closed (for example 4002 `computer_offline`), surface its code.
            if let Ok(Some(Ok(Message::Close(maybe)))) =
                tokio::time::timeout(Duration::from_millis(50), stream.next()).await
            {
                return Err(DeviceError::Closed(extract_peer_close(maybe)));
            }
            return Err(DeviceError::Closed(CloseFrame {
                code: 1006,
                reason: "send_failed".into(),
            }));
        }

        // Message 0 counts against the relay's 120 msgs / 10 s device rate limit.
        pacer.record_at(Instant::now());

        let (out_tx, out_rx) = mpsc::channel(OUTBOUND_QUEUE_CAPACITY);
        let (incoming_tx, incoming_rx) = mpsc::channel(INCOMING_QUEUE_CAPACITY);
        let (close_tx, close_rx) = watch::channel(false);
        let (closed_tx, closed_rx) = watch::channel(None);
        let close_signal = Arc::new(CloseSignal { tx: close_tx });

        let task = tokio::spawn(device_io_loop(
            sink,
            stream,
            crypto,
            pacer,
            write_timeout,
            out_rx,
            incoming_tx,
            close_rx,
            closed_tx,
        ));

        Ok(Self {
            sender: DeviceSender {
                out_tx,
                closed: closed_rx.clone(),
                close_signal: close_signal.clone(),
            },
            receiver: DeviceReceiver {
                incoming: incoming_rx,
                closed: closed_rx,
                _close_signal: close_signal,
            },
            task: Some(task),
        })
    }

    /// Encrypts, paces, and sends one application message in FIFO order.
    pub async fn send(&self, plaintext: Vec<u8>) -> Result<(), DeviceError> {
        self.sender.send(plaintext).await
    }

    /// Receives the next decrypted message in order, or the [`CloseFrame`] once none remain.
    pub async fn recv(&mut self) -> Result<Vec<u8>, CloseFrame> {
        self.receiver.recv().await
    }

    /// Cleanly closes the channel with code `1000` and waits for the I/O task to stop.
    ///
    /// The inbox is dropped first. `close` is not going to read it, so a full
    /// queue must not leave the task blocked on a send that cannot finish.
    pub async fn close(mut self) {
        self.sender.close();
        drop(self.receiver);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }

    /// Splits the channel into independent send and receive halves.
    pub fn split(mut self) -> (DeviceSender, DeviceReceiver) {
        let _ = self.task.take();
        (self.sender, self.receiver)
    }
}

impl DeviceSender {
    /// Encrypts, paces, and sends one application message in FIFO order.
    pub async fn send(&self, plaintext: Vec<u8>) -> Result<(), DeviceError> {
        if plaintext.len() > MAX_DEVICE_PLAINTEXT_BYTES {
            return Err(DeviceError::MessageTooLarge);
        }
        let (done_tx, done_rx) = oneshot::channel();
        if self
            .out_tx
            .send(OutboundCmd {
                plaintext,
                done: done_tx,
            })
            .await
            .is_err()
        {
            return Err(DeviceError::Closed(self.closed_frame()));
        }
        match done_rx.await {
            Ok(result) => result,
            Err(_) => Err(DeviceError::Closed(self.closed_frame())),
        }
    }

    /// Requests a clean `1000` close of the channel.
    pub fn close(&self) {
        self.close_signal.trigger();
    }

    fn closed_frame(&self) -> CloseFrame {
        self.closed.borrow().clone().unwrap_or_else(|| CloseFrame {
            code: 1006,
            reason: "connection_lost".into(),
        })
    }
}

impl DeviceReceiver {
    /// Receives the next decrypted message in order, or the [`CloseFrame`] once none remain.
    pub async fn recv(&mut self) -> Result<Vec<u8>, CloseFrame> {
        if let Some(msg) = self.incoming.recv().await {
            return Ok(msg);
        }
        loop {
            if let Some(closed) = self.closed.borrow().clone() {
                return Err(closed);
            }
            if self.closed.changed().await.is_err() {
                return Err(CloseFrame {
                    code: 1006,
                    reason: "connection_lost".into(),
                });
            }
        }
    }
}

fn extract_peer_close(frame: Option<WsCloseFrame>) -> CloseFrame {
    match frame {
        Some(f) => {
            let code = u16::from(f.code);
            let reason = if f.reason.is_empty() {
                default_close_reason(code).to_owned()
            } else {
                f.reason.to_string()
            };
            CloseFrame { code, reason }
        }
        None => CloseFrame {
            code: 1006,
            reason: "connection_lost".into(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
async fn device_io_loop<S, R>(
    mut sink: S,
    mut stream: R,
    mut crypto: DeviceCrypto,
    mut pacer: DevicePacer,
    write_timeout: Duration,
    mut out_rx: mpsc::Receiver<OutboundCmd>,
    incoming_tx: mpsc::Sender<Vec<u8>>,
    mut close_rx: watch::Receiver<bool>,
    closed_tx: watch::Sender<Option<CloseFrame>>,
) where
    S: futures_util::Sink<Message> + Unpin,
    R: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let mut pending_out: Option<(OutboundCmd, Instant)> = None;
    let mut out_closed = false;
    // Permit held only so the next frame can be queued. The socket is polled
    // only while one is held, so a full inbox leaves that frame unread (TCP
    // backpressure). `try_reserve` runs outside `select`: an always-ready
    // `reserve` arm under `biased` would run ahead of outbound on every turn.
    // `reserve` is awaited only after `try_reserve` saw `Full`, so the task
    // wakes when the app takes a message and close and send still make progress.
    let mut inbox_slot: Option<mpsc::Permit<'_, Vec<u8>>> = None;

    let final_close = loop {
        if *close_rx.borrow() {
            let close = CloseFrame {
                code: 1000,
                reason: "normal_closure".into(),
            };
            let _ = send_ws_close(&mut sink, &close).await;
            break close;
        }

        if inbox_slot.is_none() {
            match incoming_tx.try_reserve() {
                Ok(permit) => inbox_slot = Some(permit),
                Err(TrySendError::Full(())) => {}
                Err(TrySendError::Closed(())) => {
                    let close = CloseFrame {
                        code: 1000,
                        reason: "normal_closure".into(),
                    };
                    let _ = send_ws_close(&mut sink, &close).await;
                    break close;
                }
            }
        }
        let have_slot = inbox_slot.is_some();
        tokio::select! {
            biased;
            changed = close_rx.changed() => {
                if changed.is_err() || *close_rx.borrow() {
                    let close = CloseFrame {
                        code: 1000,
                        reason: "normal_closure".into(),
                    };
                    let _ = send_ws_close(&mut sink, &close).await;
                    break close;
                }
            }
            // Pacer and outbound come before the socket. A readable stream must
            // not hold the next paced frame, and a full inbox never reaches it.
            () = async {
                if let Some((_, deadline)) = pending_out {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if pending_out.is_some() => {
                let (cmd, _) = pending_out.take().expect("pending_out is Some");
                let now = Instant::now();
                if let Some(next_deadline) = pacer.next_allowed(now) {
                    pending_out = Some((cmd, next_deadline));
                    continue;
                }
                if let Err(close) = seal_and_send(&mut sink, &mut crypto, &mut pacer, write_timeout, cmd).await {
                    let _ = send_ws_close(&mut sink, &close).await;
                    break close;
                }
            }
            maybe_cmd = out_rx.recv(), if pending_out.is_none() && !out_closed => {
                match maybe_cmd {
                    Some(cmd) => {
                        let now = Instant::now();
                        if let Some(deadline) = pacer.next_allowed(now) {
                            pending_out = Some((cmd, deadline));
                        } else if let Err(close) = seal_and_send(&mut sink, &mut crypto, &mut pacer, write_timeout, cmd).await {
                            let _ = send_ws_close(&mut sink, &close).await;
                            break close;
                        }
                    }
                    None => {
                        out_closed = true;
                    }
                }
            }
            reserved = incoming_tx.reserve(), if !have_slot => {
                match reserved {
                    Ok(permit) => inbox_slot = Some(permit),
                    Err(_) => {
                        // The receiver is gone, so this task must stop.
                        let close = CloseFrame {
                            code: 1000,
                            reason: "normal_closure".into(),
                        };
                        let _ = send_ws_close(&mut sink, &close).await;
                        break close;
                    }
                }
            }
            msg = stream.next(), if have_slot => {
                let permit = inbox_slot.take().expect("inbox slot");
                match msg {
                    Some(Ok(Message::Binary(bytes))) => {
                        match crypto.open(&bytes) {
                            Ok(plaintext) => permit.send(plaintext),
                            Err(close) => {
                                drop(permit);
                                let _ = send_ws_close(&mut sink, &close).await;
                                break close;
                            }
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        drop(permit);
                        if text == "ping" {
                            // §6.4 / §9.5 keepalive reply.
                            let reply = tokio::time::timeout(
                                write_timeout,
                                sink.send(Message::Text("pong".into())),
                            )
                            .await;
                            if !matches!(reply, Ok(Ok(()))) {
                                break CloseFrame {
                                    code: 1006,
                                    reason: "send_failed".into(),
                                };
                            }
                        } else if text != "pong" {
                            let close = CloseFrame {
                                code: 1003,
                                reason: "unsupported_data".into(),
                            };
                            let _ = send_ws_close(&mut sink, &close).await;
                            break close;
                        }
                    }
                    Some(Ok(Message::Close(maybe))) => {
                        drop(permit);
                        break extract_peer_close(maybe);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {
                        drop(permit);
                    }
                    Some(Err(_)) | None => {
                        drop(permit);
                        break CloseFrame {
                            code: 1006,
                            reason: "connection_lost".into(),
                        };
                    }
                }
            }
        }
    };

    crypto.wipe();
    if let Some((cmd, _)) = pending_out.take() {
        let _ = cmd.done.send(Err(DeviceError::Closed(final_close.clone())));
    }
    while let Ok(cmd) = out_rx.try_recv() {
        let _ = cmd.done.send(Err(DeviceError::Closed(final_close.clone())));
    }
    let _ = closed_tx.send(Some(final_close));
    // Release any reserved slot before dropping the sender. Dropping `incoming_tx`
    // lets `DeviceReceiver::recv()` drain what is already queued and then read `closed_tx`.
    drop(inbox_slot);
    drop(incoming_tx);
}

async fn seal_and_send<S>(
    sink: &mut S,
    crypto: &mut DeviceCrypto,
    pacer: &mut DevicePacer,
    write_timeout: Duration,
    cmd: OutboundCmd,
) -> Result<(), CloseFrame>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let frame = match crypto.seal(&cmd.plaintext) {
        Ok(frame) => frame,
        Err(DeviceError::MessageTooLarge) => {
            let _ = cmd.done.send(Err(DeviceError::MessageTooLarge));
            return Ok(());
        }
        Err(DeviceError::Closed(close)) => {
            let _ = cmd.done.send(Err(DeviceError::Closed(close.clone())));
            return Err(close);
        }
        Err(other) => {
            let _ = cmd.done.send(Err(other));
            return Err(close_decryption_failed());
        }
    };
    pacer.record_at(Instant::now());
    let sent = tokio::time::timeout(write_timeout, sink.send(Message::Binary(frame.into()))).await;
    if matches!(sent, Ok(Ok(()))) {
        let _ = cmd.done.send(Ok(()));
        Ok(())
    } else {
        // §9.4: the frame's sequence number is spent; a failed write ends the channel.
        let close = CloseFrame {
            code: 1006,
            reason: "send_failed".into(),
        };
        let _ = cmd.done.send(Err(DeviceError::Closed(close.clone())));
        Err(close)
    }
}

async fn send_ws_close<S>(sink: &mut S, close: &CloseFrame)
where
    S: futures_util::Sink<Message> + Unpin,
{
    if let Some(ws_frame) = wire_close_frame(close) {
        let _ = tokio::time::timeout(
            SHUTDOWN_CLOSE_TIMEOUT,
            sink.send(Message::Close(Some(ws_frame))),
        )
        .await;
    }
}
