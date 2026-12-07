use crate::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, LinkError,
    crypto::{AccessPassVerifier, Jwk, OpenedHandshake, SecureChannel, parse_jwks_document},
    framing::{CloseFrame, Frame, FrameType, MAX_RELAY_PAYLOAD},
    http::{MAX_HTTP_RESPONSE_BYTES, read_bounded_body},
};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        protocol::{CloseFrame as WsCloseFrame, Message, frame::coding::CloseCode},
    },
};
use zeroize::Zeroize;

pub(crate) const MAX_CONCURRENT_CONNECTIONS: usize = 16;
/// Connect issues 36-byte hyphenated lowercase UUIDs for device IDs.
pub(crate) const MAX_DEVICE_ID_BYTES: usize = 36;
const MAX_BACKOFF_SECS: u64 = 60;
const SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long one socket write may take. Long enough for a full-size frame on a
/// slow link; short enough that a peer which stopped reading is noticed.
pub(crate) const DEFAULT_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// The computer pings the relay this often (`PROTOCOL.md` §6.4; the edge answers `"pong"`
/// without waking the relay).
pub(crate) const DEFAULT_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
/// A link that hears nothing at all for this long is treated as dead and dialled again.
pub(crate) const DEFAULT_WS_SILENCE_LIMIT: Duration = Duration::from_secs(90);
/// How long a device socket may stay open before its handshake (Message 0) arrives. The same
/// time a `/ws` connection has to sign in.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The relay closes a computer socket that sends more than 600 messages in 10 seconds
/// (PROTOCOL.md §6.5). The link sends at most this many data frames per window and holds the rest, so
/// a busy session waits (and its application sees the backpressure) instead of every device
/// being dropped.
/// The relay counts a fixed 10 seconds at arrival (PROTOCOL.md §6.5); the link counts 16 at
/// sending. Frames that reach the relay within 10 seconds were written within 10 seconds plus
/// the spread of their transit delays, so while that spread is at most 6 seconds they were
/// written within one 16-second window and cannot exceed the limit. Measured against the real
/// relay code by `pnpm --dir connect interop` with frames held back in 5-second bunches.
pub(crate) const OUTBOUND_WINDOW: Duration = Duration::from_secs(16);
pub(crate) const OUTBOUND_LIMIT: usize = 500;
/// The reason of the `4401` close for a device the owner refused (or revoked) on this computer,
/// decided from the device's ID alone. Every other `4401` (a pass, a key or a handshake the
/// computer will not take) says `unauthorized` (PROTOCOL.md §6.6).
pub const DEVICE_REFUSED: &str = "device_refused";
/// Every frame the computer writes counts, data or not. Data stops at [`OUTBOUND_LIMIT`]; the
/// room above it is kept for `CLOSE` frames, so a close goes out at once even when the data
/// budget is spent. Past this, a `CLOSE` waits for the window too, and the relay's 600 is never
/// reached.
pub(crate) const OUTBOUND_HARD_LIMIT: usize = 590;

/// What the computer has written in the last [`OUTBOUND_WINDOW`], and the `CLOSE` frames that
/// wait for room.
#[derive(Default)]
struct Pacer {
    sent: VecDeque<Instant>,
    deferred: VecDeque<(u32, CloseFrame)>,
}

impl Pacer {
    fn prune(&mut self) {
        let now = Instant::now();
        while self
            .sent
            .front()
            .is_some_and(|first| now.duration_since(*first) >= OUTBOUND_WINDOW)
        {
            self.sent.pop_front();
        }
    }

    fn data_allowed(&self) -> bool {
        self.sent.len() < OUTBOUND_LIMIT && self.deferred.is_empty()
    }

    fn control_allowed(&self) -> bool {
        self.sent.len() < OUTBOUND_HARD_LIMIT
    }

    /// Whether something waits for the window to move.
    fn waiting(&self) -> bool {
        self.sent.len() >= OUTBOUND_LIMIT || !self.deferred.is_empty()
    }

    /// When the oldest counted frame leaves the window.
    fn next_room(&self) -> Instant {
        self.sent
            .front()
            .map_or_else(Instant::now, |first| *first + OUTBOUND_WINDOW)
    }
}

/// A close requested for a live session, carried to the socket task outside the paced queue.
pub(crate) struct CloseRequest {
    conn_id: u32,
    session_id: u64,
    close: CloseFrame,
    done: oneshot::Sender<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkStatus {
    Connecting,
    Online,
    Offline { retry_in: Duration },
    Unlinked,
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    VeryLow,
    Low,
    Normal,
    High,
}
impl Urgency {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::VeryLow => "very-low",
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }
}

pub struct Session {
    pub device_id: String,
    pub incoming: mpsc::Receiver<Vec<u8>>,
    pub outgoing: mpsc::Sender<Vec<u8>>,
    closer: SessionCloser,
}

impl Session {
    /// Ends the session at once with this close code, which the relay passes to the device: the
    /// session leaves the link's live set, messages still queued for it are dropped and never
    /// sent, and the `CLOSE` frame is written ahead of any data, outside the data budget.
    /// Dropping the session instead closes it with `1000` after the queued messages are sent.
    pub fn close(self, code: u16, reason: &str) -> CloseDone {
        self.closer.close(code, reason)
    }

    /// A handle that ends the session like [`Session::close`], for a task that does not own it.
    pub fn split(self) -> (SessionParts, SessionCloser) {
        (
            SessionParts {
                device_id: self.device_id,
                incoming: self.incoming,
                outgoing: self.outgoing,
            },
            self.closer,
        )
    }
}

/// A session without its closer (see [`Session::split`]).
pub struct SessionParts {
    pub device_id: String,
    pub incoming: mpsc::Receiver<Vec<u8>>,
    pub outgoing: mpsc::Sender<Vec<u8>>,
}

/// Ends a session with a close code, like [`Session::close`]. Dropping it does nothing.
pub struct SessionCloser {
    control: mpsc::UnboundedSender<CloseRequest>,
    conn_id: u32,
    session_id: u64,
}

impl SessionCloser {
    pub fn close(self, code: u16, reason: &str) -> CloseDone {
        let mut reason = reason.to_owned();
        while reason.len() > 123 {
            reason.pop();
        }
        let (done, finished) = oneshot::channel();
        let _ = self.control.send(CloseRequest {
            conn_id: self.conn_id,
            session_id: self.session_id,
            close: CloseFrame { code, reason },
            done,
        });
        CloseDone(finished)
    }
}

/// Resolves once the socket task has taken the session out of its live set and written (or, past
/// the relay's limit, queued) the `CLOSE` frame; also when the connection is already gone. From
/// then on nothing more is sent to the device.
pub struct CloseDone(oneshot::Receiver<()>);

impl CloseDone {
    pub async fn wait(self) {
        let _ = self.0.await;
    }
}

/// Deliveries opened and not yet taken by the application. Past this the link waits to hand
/// more over (they stay queued at the service and come again).
const HOOK_BUFFER: usize = 64;

/// One hook delivery, opened (PROTOCOL.md §12): the raw body and the three signature headers as
/// the service read them, and when it read them. Nothing here has been checked yet: the
/// application verifies the signature and the time.
pub struct HookDelivery {
    pub received_at_ms: i64,
    pub webhook_id: Option<String>,
    pub webhook_timestamp: Option<String>,
    pub webhook_signature: Option<String>,
    pub body: Vec<u8>,
    id: u32,
    acks: mpsc::UnboundedSender<u32>,
}

impl HookDelivery {
    /// The delivery was dealt with for good: the service removes it.
    pub fn ack(self) {
        let _ = self.acks.send(self.id);
    }
}

impl std::fmt::Debug for HookDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookDelivery")
            .field("id", &self.id)
            .field("received_at_ms", &self.received_at_ms)
            .field("webhook_id", &self.webhook_id)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// The link's side of hook deliveries.
struct HookSide {
    deliveries: mpsc::Sender<HookDelivery>,
    acks: mpsc::UnboundedSender<u32>,
    acks_rx: mpsc::UnboundedReceiver<u32>,
}

async fn next_ack(hooks: &mut Option<HookSide>) -> Option<u32> {
    match hooks {
        Some(side) => side.acks_rx.recv().await,
        None => std::future::pending().await,
    }
}

pub struct Link {
    status: Arc<Mutex<LinkStatus>>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}
impl Link {
    pub fn start(
        cfg: ConnectConfig,
        link: ComputerLink,
        keys: ComputerKeys,
        pins: Arc<dyn DevicePins>,
    ) -> (Self, mpsc::Receiver<Session>) {
        let (this, sessions, _) = Self::start_inner(cfg, link, keys, pins, false);
        (this, sessions)
    }

    /// As [`Link::start`], and the computer also takes hook deliveries (PROTOCOL.md §12.4): it
    /// says so when it opens its socket, opens each sealed delivery, and hands it over on the
    /// third receiver. A delivery is removed from the service's queue only when
    /// [`HookDelivery::ack`] is called; one that is dropped unacknowledged is handed over again on
    /// the next connection. One that cannot be opened is acknowledged at once and never handed
    /// on, since it never will open.
    pub fn start_with_hooks(
        cfg: ConnectConfig,
        link: ComputerLink,
        keys: ComputerKeys,
        pins: Arc<dyn DevicePins>,
    ) -> (Self, mpsc::Receiver<Session>, mpsc::Receiver<HookDelivery>) {
        let (this, sessions, hooks) = Self::start_inner(cfg, link, keys, pins, true);
        (this, sessions, hooks.expect("hooks were asked for"))
    }

    fn start_inner(
        cfg: ConnectConfig,
        link: ComputerLink,
        keys: ComputerKeys,
        pins: Arc<dyn DevicePins>,
        hooks: bool,
    ) -> (
        Self,
        mpsc::Receiver<Session>,
        Option<mpsc::Receiver<HookDelivery>>,
    ) {
        let (sessions_tx, sessions_rx) = mpsc::channel(16);
        let (stop_tx, stop_rx) = watch::channel(false);
        let status = Arc::new(Mutex::new(LinkStatus::Connecting));
        let (hook_side, hooks_rx) = if hooks {
            let (deliveries, deliveries_rx) = mpsc::channel(HOOK_BUFFER);
            let (acks, acks_rx) = mpsc::unbounded_channel();
            (
                Some(HookSide {
                    deliveries,
                    acks,
                    acks_rx,
                }),
                Some(deliveries_rx),
            )
        } else {
            (None, None)
        };
        let task = tokio::spawn(link_loop(
            cfg,
            link,
            keys,
            pins,
            sessions_tx,
            status.clone(),
            stop_rx,
            hook_side,
        ));
        (
            Self {
                status,
                stop: stop_tx,
                task: Some(task),
            },
            sessions_rx,
            hooks_rx,
        )
    }

    pub fn status(&self) -> LinkStatus {
        read_status(&self.status)
    }

    pub async fn shutdown(mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

#[derive(Deserialize)]
struct MeDoc {
    computer: MeComputer,
}
#[derive(Deserialize)]
struct MeComputer {
    user_id: String,
}

#[derive(Deserialize)]
pub(crate) struct HandshakePayload {
    pub(crate) access_pass: String,
}
impl Drop for HandshakePayload {
    fn drop(&mut self) {
        self.access_pass.zeroize();
    }
}

struct LiveSession {
    session_id: u64,
    secure: SecureChannel,
    incoming: mpsc::Sender<Vec<u8>>,
    bridge_task: JoinHandle<()>,
}
impl Drop for LiveSession {
    fn drop(&mut self) {
        self.bridge_task.abort();
    }
}

enum Outbound {
    Data {
        conn_id: u32,
        session_id: u64,
        payload: Vec<u8>,
    },
    Close {
        conn_id: u32,
        session_id: u64,
        close: CloseFrame,
    },
}

enum ConnectEnd {
    Stopped,
    Unlinked,
    Replaced,
    Retryable { was_online: bool },
}

pub(crate) fn backoff_delay_with_rng(backoff_secs: u64, rng: &mut impl Rng) -> Duration {
    let capped_ms = backoff_secs.clamp(1, MAX_BACKOFF_SECS) * 1000;
    let min_ms = (capped_ms * 3) / 4;
    let delay_ms = rng.gen_range(min_ms..=capped_ms);
    Duration::from_millis(delay_ms)
}

pub(crate) fn read_status(status: &Arc<Mutex<LinkStatus>>) -> LinkStatus {
    status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub(crate) fn set_status(status: &Arc<Mutex<LinkStatus>>, next: LinkStatus) {
    let mut guard = status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = next;
}

async fn cancellable<F, T>(stop: &mut watch::Receiver<bool>, fut: F) -> Option<T>
where
    F: Future<Output = T>,
{
    if *stop.borrow() {
        return None;
    }
    tokio::pin!(fut);
    loop {
        tokio::select! {
            biased;
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    return None;
                }
            }
            out = &mut fut => return Some(out),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn link_loop(
    cfg: ConnectConfig,
    link: ComputerLink,
    keys: ComputerKeys,
    pins: Arc<dyn DevicePins>,
    sessions_tx: mpsc::Sender<Session>,
    status: Arc<Mutex<LinkStatus>>,
    mut stop: watch::Receiver<bool>,
    mut hooks: Option<HookSide>,
) {
    let verifier = AccessPassVerifier::new();
    let mut backoff = 1u64;
    let mut jwks_refresh_at: Option<Instant> = None;
    let mut cached_jwks: Option<Vec<Jwk>> = None;
    let mut jwks_fetched_at: Option<Instant> = None;
    loop {
        if *stop.borrow() {
            break;
        }
        set_status(&status, LinkStatus::Connecting);
        match connect_once(
            &cfg,
            &link,
            &keys,
            &*pins,
            &sessions_tx,
            &verifier,
            &status,
            &mut cached_jwks,
            &mut jwks_fetched_at,
            &mut jwks_refresh_at,
            &mut stop,
            &mut hooks,
        )
        .await
        {
            ConnectEnd::Stopped => break,
            ConnectEnd::Unlinked => {
                set_status(&status, LinkStatus::Unlinked);
                break;
            }
            ConnectEnd::Replaced => {
                set_status(&status, LinkStatus::Replaced);
                break;
            }
            ConnectEnd::Retryable { was_online } => {
                if *stop.borrow() {
                    break;
                }
                if was_online {
                    backoff = 1;
                }
                let delay = backoff_delay_with_rng(backoff, &mut rand::thread_rng());
                set_status(&status, LinkStatus::Offline { retry_in: delay });
                if cancellable(&mut stop, tokio::time::sleep(delay))
                    .await
                    .is_none()
                {
                    break;
                }
                backoff = backoff.saturating_mul(2).min(MAX_BACKOFF_SECS);
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::map_entry)]
async fn connect_once(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    keys: &ComputerKeys,
    pins: &dyn DevicePins,
    sessions_tx: &mpsc::Sender<Session>,
    verifier: &AccessPassVerifier,
    status: &Arc<Mutex<LinkStatus>>,
    cached_jwks: &mut Option<Vec<Jwk>>,
    jwks_fetched_at: &mut Option<Instant>,
    jwks_refresh_at: &mut Option<Instant>,
    stop: &mut watch::Receiver<bool>,
    hooks: &mut Option<HookSide>,
) -> ConnectEnd {
    let Ok(me_url) = cfg.endpoint("v1/computers/me") else {
        return ConnectEnd::Retryable { was_online: false };
    };
    let Some(me_res) = cancellable(
        stop,
        cfg.client.get(me_url).bearer_auth(&link.credential).send(),
    )
    .await
    else {
        return ConnectEnd::Stopped;
    };
    let Ok(me) = me_res else {
        return ConnectEnd::Retryable { was_online: false };
    };
    if me.status().is_redirection() {
        return ConnectEnd::Retryable { was_online: false };
    }
    if me.status().as_u16() == 401 || me.status().as_u16() == 404 {
        return ConnectEnd::Unlinked;
    }
    if !me.status().is_success() {
        return ConnectEnd::Retryable { was_online: false };
    }
    let Some(me_body) = cancellable(stop, read_bounded_body(me, MAX_HTTP_RESPONSE_BYTES)).await
    else {
        return ConnectEnd::Stopped;
    };
    let Ok(me_bytes) = me_body else {
        return ConnectEnd::Retryable { was_online: false };
    };
    let Ok(me_doc) = serde_json::from_slice::<MeDoc>(&me_bytes) else {
        return ConnectEnd::Retryable { was_online: false };
    };
    if me_doc.computer.user_id != link.user_id {
        return ConnectEnd::Unlinked;
    }

    if cached_jwks.is_none()
        || jwks_fetched_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
    {
        let Ok(jwks_url) = cfg.endpoint(".well-known/jwks.json") else {
            return ConnectEnd::Retryable { was_online: false };
        };
        let Some(resp_res) = cancellable(stop, cfg.client.get(jwks_url).send()).await else {
            return ConnectEnd::Stopped;
        };
        let Ok(response) = resp_res else {
            return ConnectEnd::Retryable { was_online: false };
        };
        if response.status().is_redirection() || !response.status().is_success() {
            return ConnectEnd::Retryable { was_online: false };
        }
        let Some(jwks_body) =
            cancellable(stop, read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES)).await
        else {
            return ConnectEnd::Stopped;
        };
        let Ok(jwks_bytes) = jwks_body else {
            return ConnectEnd::Retryable { was_online: false };
        };
        let Ok(parsed_keys) = parse_jwks_document(&jwks_bytes) else {
            return ConnectEnd::Retryable { was_online: false };
        };
        *cached_jwks = Some(parsed_keys);
        *jwks_fetched_at = Some(Instant::now());
    }
    let Some(mut jwks) = cached_jwks.clone() else {
        return ConnectEnd::Retryable { was_online: false };
    };

    let Ok(mut ws_url) = cfg.endpoint("v1/relay/computer") else {
        return ConnectEnd::Retryable { was_online: false };
    };
    match ws_url.scheme() {
        "https" => {
            if ws_url.set_scheme("wss").is_err() {
                return ConnectEnd::Retryable { was_online: false };
            }
        }
        "http" => {
            if ws_url.set_scheme("ws").is_err() {
                return ConnectEnd::Retryable { was_online: false };
            }
        }
        _ => return ConnectEnd::Retryable { was_online: false },
    }
    let Ok(mut req) = ws_url.as_str().into_client_request() else {
        return ConnectEnd::Retryable { was_online: false };
    };
    let Ok(auth_value) = format!("Bearer {}", link.credential).parse() else {
        return ConnectEnd::Retryable { was_online: false };
    };
    req.headers_mut().insert("authorization", auth_value);
    if hooks.is_some() {
        req.headers_mut().insert(
            "x-zerohead-hooks",
            tokio_tungstenite::tungstenite::http::HeaderValue::from_static("1"),
        );
    }

    let Some(connect_res) = cancellable(
        stop,
        tokio::time::timeout(cfg.ws_connect_timeout, connect_async(req)),
    )
    .await
    else {
        return ConnectEnd::Stopped;
    };
    let (socket, _) = match connect_res {
        Ok(Ok(v)) => v,
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response)))
            if response.status() == 401 =>
        {
            return ConnectEnd::Unlinked;
        }
        Ok(Err(_)) | Err(_) => return ConnectEnd::Retryable { was_online: false },
    };

    let (mut sink, mut stream) = socket.split();
    let write_timeout = cfg.ws_write_timeout;
    set_status(status, LinkStatus::Online);
    let (out_tx, mut out_rx) = mpsc::channel::<Outbound>(64);
    let mut live: HashMap<u32, LiveSession> = HashMap::new();
    // Device sockets whose handshake has not arrived yet, with when they opened.
    let mut expect_open: HashMap<u32, (String, Instant)> = HashMap::new();
    let mut next_session_id = 1u64;
    let mut pacer = Pacer::default();
    let (control_tx, mut control_rx) = mpsc::unbounded_channel::<CloseRequest>();
    let mut sweep = tokio::time::interval(Duration::from_secs(1));
    sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The computer pings the relay, and a link that hears nothing at all for the silence limit
    // is dead (a half-open socket after a sleep or a network change): it is dropped and dialled
    // again, so the computer never shows online while the relay has forgotten it.
    let mut last_heard = Instant::now();
    let mut keepalive =
        tokio::time::interval_at(Instant::now() + cfg.ws_ping_interval, cfg.ws_ping_interval);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if *stop.borrow() {
            let close = WsCloseFrame {
                code: CloseCode::Normal,
                reason: "normal_closure".into(),
            };
            let _ = tokio::time::timeout(
                SHUTDOWN_CLOSE_TIMEOUT,
                sink.send(Message::Close(Some(close))),
            )
            .await;
            return ConnectEnd::Stopped;
        }
        // Requested closes come first, ahead of anything the `select!` below may pick; the
        // `select!` itself stays fair, so inbound frames are read while the data queue is full.
        while let Ok(request) = control_rx.try_recv() {
            if apply_close(
                &mut sink,
                stop,
                write_timeout,
                &mut pacer,
                &mut live,
                request,
            )
            .await
            .is_err()
            {
                return ConnectEnd::Retryable { was_online: true };
            }
        }
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    let close = WsCloseFrame {
                        code: CloseCode::Normal,
                        reason: "normal_closure".into(),
                    };
                    let _ = tokio::time::timeout(
                        SHUTDOWN_CLOSE_TIMEOUT,
                        sink.send(Message::Close(Some(close))),
                    )
                    .await;
                    return ConnectEnd::Stopped;
                }
            }
            Some(request) = control_rx.recv() => {
                if apply_close(&mut sink, stop, write_timeout, &mut pacer, &mut live, request).await.is_err() {
                    return ConnectEnd::Retryable { was_online: true };
                }
            }
            () = tokio::time::sleep_until(pacer.next_room()), if pacer.waiting() => {
                pacer.prune();
                if flush_deferred(&mut sink, stop, write_timeout, &mut pacer).await.is_err() {
                    return ConnectEnd::Retryable { was_online: true };
                }
            }
            _ = sweep.tick() => {
                let now = Instant::now();
                let late: Vec<u32> = expect_open
                    .iter()
                    .filter(|(_, (_, opened))| now.duration_since(*opened) >= HANDSHAKE_TIMEOUT)
                    .map(|(conn_id, _)| *conn_id)
                    .collect();
                for conn_id in late {
                    expect_open.remove(&conn_id);
                    if send_close(&mut sink, stop, write_timeout, &mut pacer, conn_id, 4401, "unauthorized").await.is_err() {
                        return ConnectEnd::Retryable { was_online: true };
                    }
                }
                pacer.prune();
                if flush_deferred(&mut sink, stop, write_timeout, &mut pacer).await.is_err() {
                    return ConnectEnd::Retryable { was_online: true };
                }
            }
            _ = keepalive.tick() => {
                if last_heard.elapsed() >= cfg.ws_silence_limit {
                    return ConnectEnd::Retryable { was_online: true };
                }
                if send_bounded(&mut sink, stop, write_timeout, &mut pacer, Message::Text("ping".into()))
                    .await
                    .is_err()
                {
                    return ConnectEnd::Retryable { was_online: true };
                }
            }
            Some(id) = next_ack(hooks), if pacer.data_allowed() => {
                if send_hook_ack(&mut sink, stop, write_timeout, &mut pacer, id).await.is_err() {
                    return ConnectEnd::Retryable { was_online: true };
                }
            }
            outbound = out_rx.recv(), if pacer.data_allowed() => {
                // A close requested before this item was queued is in the control channel by
                // now (a session's own `1000` close comes only after its closer has spoken):
                // apply it first, so the item is dropped as stale and the code is not lost.
                while let Ok(request) = control_rx.try_recv() {
                    if apply_close(&mut sink, stop, write_timeout, &mut pacer, &mut live, request).await.is_err() {
                        return ConnectEnd::Retryable { was_online: true };
                    }
                }
                if let Some(command) = outbound {
                    match command {
                        Outbound::Data { conn_id, session_id, payload } => {
                            if let Some(session) = live.get_mut(&conn_id)
                                && session.session_id == session_id
                            {
                                match session.secure.seal_computer_message(&payload) {
                                    Ok(encrypted) => {
                                        let frame = Frame {
                                            kind: FrameType::Data,
                                            conn_id,
                                            payload: encrypted,
                                        };
                                        let Ok(encoded) = frame.encode() else {
                                            live.remove(&conn_id);
                                            if send_close(&mut sink, stop, write_timeout, &mut pacer, conn_id, 4400, "decryption_failed").await.is_err() {
                                                return ConnectEnd::Retryable { was_online: true };
                                            }
                                            continue;
                                        };
                                        if send_bounded(&mut sink, stop, write_timeout, &mut pacer, Message::Binary(encoded.into()))
                                            .await
                                            .is_err()
                                        {
                                            return ConnectEnd::Retryable { was_online: true };
                                        }
                                    }
                                    Err(_) => {
                                        live.remove(&conn_id);
                                        if send_close(&mut sink, stop, write_timeout, &mut pacer, conn_id, 4400, "decryption_failed").await.is_err() {
                                            return ConnectEnd::Retryable { was_online: true };
                                        }
                                    }
                                }
                            }
                        }
                        Outbound::Close { conn_id, session_id, close } => {
                            if live.get(&conn_id).is_some_and(|s| s.session_id == session_id) {
                                live.remove(&conn_id);
                                if send_close(&mut sink, stop, write_timeout, &mut pacer, conn_id, close.code, &close.reason).await.is_err() {
                                    return ConnectEnd::Retryable { was_online: true };
                                }
                            }
                        }
                    }
                }
            }
            incoming = stream.next() => {
                let Some(message) = incoming else {
                    return ConnectEnd::Retryable { was_online: true };
                };
                let Ok(message) = message else {
                    return ConnectEnd::Retryable { was_online: true };
                };
                last_heard = Instant::now();
                match message {
                    // The answer to the computer's own ping (§6.4).
                    Message::Text(text) if text == "pong" => {}
                    Message::Text(text) if text == "ping" => {
                        if send_bounded(&mut sink, stop, write_timeout, &mut pacer, Message::Text("pong".into()))
                            .await
                            .is_err()
                        {
                            return ConnectEnd::Retryable { was_online: true };
                        }
                    }
                    Message::Text(_) => {
                        let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1003, "unsupported_data").await;
                        return ConnectEnd::Retryable { was_online: true };
                    }
                    Message::Ping(payload) => {
                        if send_bounded(&mut sink, stop, write_timeout, &mut pacer, Message::Pong(payload)).await.is_err() {
                            return ConnectEnd::Retryable { was_online: true };
                        }
                    }
                    Message::Close(frame) => {
                        return match frame.map(|frame| u16::from(frame.code)) {
                            Some(4003) => ConnectEnd::Unlinked,
                            Some(4001) => ConnectEnd::Replaced,
                            _ => ConnectEnd::Retryable { was_online: true },
                        };
                    }
                    Message::Binary(bytes) => {
                        if bytes.len() > 5 + MAX_RELAY_PAYLOAD {
                            let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1009, "message_too_big").await;
                            return ConnectEnd::Retryable { was_online: true };
                        }
                        let frame = match Frame::decode(&bytes) {
                            Ok(frame) => frame,
                            Err(_) => {
                                let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1002, "protocol_error").await;
                                return ConnectEnd::Retryable { was_online: true };
                            }
                        };
                        match frame.kind {
                            FrameType::Hook => {
                                let Some(side) = hooks.as_ref() else {
                                    // Never asked for: a relay that sends one anyway is ignored.
                                    continue;
                                };
                                match crate::crypto::open_hook(keys, &link.computer_id, &frame.payload) {
                                    Ok(opened) => {
                                        // A full or closed receiver leaves it unacknowledged: it
                                        // stays queued and comes again on the next connection.
                                        let _ = side.deliveries.try_send(HookDelivery {
                                            received_at_ms: opened.received_at_ms,
                                            webhook_id: opened.webhook_id,
                                            webhook_timestamp: opened.webhook_timestamp,
                                            webhook_signature: opened.webhook_signature,
                                            body: opened.body,
                                            id: frame.conn_id,
                                            acks: side.acks.clone(),
                                        });
                                    }
                                    Err(_) => {
                                        // It will never open: done with for good.
                                        let _ = side.acks.send(frame.conn_id);
                                    }
                                }
                            }
                            FrameType::HookAck => {
                                // Only the computer sends these.
                                let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1002, "protocol_error").await;
                                return ConnectEnd::Retryable { was_online: true };
                            }
                            FrameType::Open => {
                                if live.contains_key(&frame.conn_id) || expect_open.contains_key(&frame.conn_id) {
                                    let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1002, "protocol_error").await;
                                    return ConnectEnd::Retryable { was_online: true };
                                }
                                if frame.payload.is_empty() || frame.payload.len() > MAX_DEVICE_ID_BYTES {
                                    let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1002, "protocol_error").await;
                                    return ConnectEnd::Retryable { was_online: true };
                                }
                                let Ok(device_id) = String::from_utf8(frame.payload) else {
                                    let _ = close_ws(&mut sink, stop, write_timeout, &mut pacer, 1002, "protocol_error").await;
                                    return ConnectEnd::Retryable { was_online: true };
                                };
                                // A device the owner refused on this computer is turned away
                                // before its handshake is read, whatever the service says. A
                                // session can only ever be accepted for the device the relay
                                // names here (PROTOCOL.md §7.3 step 3), so this covers all of them.
                                if pins.is_refused(&device_id) {
                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4401, DEVICE_REFUSED).await.is_err() {
                                        return ConnectEnd::Retryable { was_online: true };
                                    }
                                    continue;
                                }
                                if live.len() + expect_open.len() >= MAX_CONCURRENT_CONNECTIONS {
                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4008, "too_many_connections").await.is_err() {
                                        return ConnectEnd::Retryable { was_online: true };
                                    }
                                    continue;
                                }
                                expect_open.insert(frame.conn_id, (device_id, Instant::now()));
                            }
                            FrameType::Close => {
                                live.remove(&frame.conn_id);
                                expect_open.remove(&frame.conn_id);
                            }
                            FrameType::Data => {
                                if !live.contains_key(&frame.conn_id) {
                                    let Some((device_id, _)) = expect_open.remove(&frame.conn_id) else {
                                        // Ignore stale or unsolicited DATA frames for unknown/already-closed conn_id
                                        // rather than tearing down the entire computer socket and all live devices.
                                        continue;
                                    };
                                    match establish(&frame.payload, link, keys) {
                                        Ok(OpenedHandshake {
                                            pending,
                                            plaintext,
                                            public_key,
                                            device_pub_hash,
                                        }) => {
                                            let payload: HandshakePayload = match serde_json::from_slice(&plaintext) {
                                                Ok(value) => value,
                                                Err(_) => {
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4401, "unauthorized").await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                    continue;
                                                }
                                            };
                                            drop(plaintext);
                                            if payload.access_pass.is_empty() {
                                                if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4401, "unauthorized").await.is_err() {
                                                    return ConnectEnd::Retryable { was_online: true };
                                                }
                                                continue;
                                            }
                                            let bindings = crate::AccessPassBindings {
                                                expected_issuer: cfg.base_url.as_str().trim_end_matches('/'),
                                                expected_computer_id: &link.computer_id,
                                                expected_user_id: &link.user_id,
                                                expected_device_id: &device_id,
                                                expected_device_pub_hash: &device_pub_hash,
                                            };
                                            if unknown_kid(&payload.access_pass, &jwks)
                                                && jwks_refresh_at.is_none_or(|time| time.elapsed() >= Duration::from_secs(60))
                                            {
                                                *jwks_refresh_at = Some(Instant::now());
                                                if let Ok(refresh_url) = cfg.endpoint(".well-known/jwks.json") {
                                                    let Some(resp_res) = cancellable(stop, cfg.client.get(refresh_url).send()).await else {
                                                        return ConnectEnd::Stopped;
                                                    };
                                                    if let Ok(response) = resp_res
                                                        && !response.status().is_redirection()
                                                        && response.status().is_success()
                                                    {
                                                        let Some(body_res) = cancellable(
                                                            stop,
                                                            read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES),
                                                        )
                                                        .await
                                                        else {
                                                            return ConnectEnd::Stopped;
                                                        };
                                                        if let Ok(bytes) = body_res
                                                            && let Ok(updated) = parse_jwks_document(&bytes)
                                                        {
                                                            jwks = updated.clone();
                                                            *cached_jwks = Some(updated);
                                                            *jwks_fetched_at = Some(Instant::now());
                                                        }
                                                    }
                                                }
                                            }
                                            let jti = match verifier.verify_returning_jti(
                                                &payload.access_pass,
                                                &jwks,
                                                &bindings,
                                                unix_now(),
                                                0,
                                            ) {
                                                Ok(jti) => jti,
                                                Err(_) => {
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4401, "unauthorized").await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                    continue;
                                                }
                                            };
                                            drop(payload);

                                            // Step 4 (§7.3): Local device-key consistency check before exporter.
                                            let existing_pin = pins.get(&device_id);
                                            if existing_pin.as_ref().is_some_and(|pinned| pinned != &public_key) {
                                                if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4401, "unauthorized").await.is_err() {
                                                    return ConnectEnd::Retryable { was_online: true };
                                                }
                                                continue;
                                            }

                                            // Step 5 (§7.3): Export reply keys; roll back jti and do not pin on error.
                                            let secure = match pending.finish() {
                                                Ok(secure) => secure,
                                                Err(_) => {
                                                    verifier.rollback_jti(&jti);
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4400, "decryption_failed").await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                    continue;
                                                }
                                            };

                                            let (incoming_tx, incoming_rx) = mpsc::channel(32);
                                            let (outgoing_tx, outgoing_rx) = mpsc::channel::<Vec<u8>>(32);
                                            let session_id = next_session_id;
                                            next_session_id = next_session_id.wrapping_add(1);
                                            let session = crate::Session {
                                                device_id: device_id.clone(),
                                                incoming: incoming_rx,
                                                outgoing: outgoing_tx,
                                                closer: SessionCloser {
                                                    control: control_tx.clone(),
                                                    conn_id: frame.conn_id,
                                                    session_id,
                                                },
                                            };
                                            match sessions_tx.try_send(session) {
                                                Ok(()) => {
                                                    if existing_pin.is_none() {
                                                        pins.pin(&device_id, &public_key);
                                                    }
                                                    let bridge = out_tx.clone();
                                                    let conn_id = frame.conn_id;
                                                    let bridge_task = tokio::spawn(bridge_session(
                                                        bridge,
                                                        conn_id,
                                                        session_id,
                                                        outgoing_rx,
                                                    ));
                                                    live.insert(
                                                        frame.conn_id,
                                                        LiveSession {
                                                            session_id,
                                                            secure,
                                                            incoming: incoming_tx,
                                                            bridge_task,
                                                        },
                                                    );
                                                }
                                                Err(undelivered) => {
                                                    // No session was handed over and nothing was sealed or
                                                    // opened under this context, so the pass may be presented
                                                    // again (PROTOCOL.md §5.2 rule 14). The device key is not pinned.
                                                    verifier.rollback_jti(&jti);
                                                    let (code, reason) = match undelivered {
                                                        mpsc::error::TrySendError::Full(_) => (4008, "too_many_connections"),
                                                        mpsc::error::TrySendError::Closed(_) => (1000, "normal_closure"),
                                                    };
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, code, reason).await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                }
                                            }
                                        }
                                        Err(_) => {
                                            if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4400, "decryption_failed").await.is_err() {
                                                return ConnectEnd::Retryable { was_online: true };
                                            }
                                        }
                                    }
                                } else if let Some(session) = live.get_mut(&frame.conn_id) {
                                    match session.secure.open_device_message(&frame.payload) {
                                        Ok(plaintext) => {
                                            match session.incoming.try_send(plaintext) {
                                                Ok(()) => {}
                                                Err(mpsc::error::TrySendError::Full(_)) => {
                                                    live.remove(&frame.conn_id);
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4009, "rate_limited").await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                }
                                                Err(mpsc::error::TrySendError::Closed(_)) => {
                                                    live.remove(&frame.conn_id);
                                                    if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 1000, "normal_closure").await.is_err() {
                                                        return ConnectEnd::Retryable { was_online: true };
                                                    }
                                                }
                                            }
                                        }
                                        Err(_) => {
                                            live.remove(&frame.conn_id);
                                            if send_close(&mut sink, stop, write_timeout, &mut pacer, frame.conn_id, 4400, "decryption_failed").await.is_err() {
                                                return ConnectEnd::Retryable { was_online: true };
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// A requested close takes effect now: the session leaves the live set, so any of its data still
/// queued is dropped by the session check, and its `CLOSE` is written outside the data budget.
async fn apply_close<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
    live: &mut HashMap<u32, LiveSession>,
    request: CloseRequest,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let mut written = Ok(());
    if live
        .get(&request.conn_id)
        .is_some_and(|s| s.session_id == request.session_id)
    {
        live.remove(&request.conn_id);
        written = send_close(
            sink,
            stop,
            write_timeout,
            pacer,
            request.conn_id,
            request.close.code,
            &request.close.reason,
        )
        .await;
    }
    let _ = request.done.send(());
    written
}

/// Carries one session's messages to the socket task, then a `1000` close once the session is
/// dropped and its queue is empty. A close with a code goes the other way ([`SessionCloser`]).
async fn bridge_session(
    bridge: mpsc::Sender<Outbound>,
    conn_id: u32,
    session_id: u64,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(payload) = outgoing.recv().await {
        if bridge
            .send(Outbound::Data {
                conn_id,
                session_id,
                payload,
            })
            .await
            .is_err()
        {
            return;
        }
    }
    let _ = bridge
        .send(Outbound::Close {
            conn_id,
            session_id,
            close: CloseFrame {
                code: 1000,
                reason: "normal_closure".into(),
            },
        })
        .await;
}

fn establish(
    frame: &[u8],
    link: &ComputerLink,
    keys: &ComputerKeys,
) -> Result<OpenedHandshake, LinkError> {
    SecureChannel::open_handshake(keys, &link.computer_id, frame)
}

/// Closes one device socket. The `CLOSE` goes out now unless the computer is at the relay's
/// limit, in which case it waits for room (ahead of any data).
#[allow(clippy::too_many_arguments)]
async fn send_close<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
    conn: u32,
    code: u16,
    reason: &str,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    pacer.prune();
    if !pacer.control_allowed() {
        pacer.deferred.push_back((
            conn,
            CloseFrame {
                code,
                reason: reason.into(),
            },
        ));
        return Ok(());
    }
    let frame = Frame {
        kind: FrameType::Close,
        conn_id: conn,
        payload: CloseFrame {
            code,
            reason: reason.into(),
        }
        .encode()?,
    };
    send_bounded(
        sink,
        stop,
        write_timeout,
        pacer,
        Message::Binary(frame.encode()?.into()),
    )
    .await
}

/// Sends the `CLOSE` frames that waited for room, as far as there is room.
async fn flush_deferred<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    while pacer.control_allowed() {
        let Some((conn, close)) = pacer.deferred.pop_front() else {
            break;
        };
        send_close(
            sink,
            stop,
            write_timeout,
            pacer,
            conn,
            close.code,
            &close.reason,
        )
        .await?;
    }
    Ok(())
}

async fn close_ws<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
    code: u16,
    reason: &str,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let code = match code {
        1000 => CloseCode::Normal,
        1002 => CloseCode::Protocol,
        1003 => CloseCode::Unsupported,
        1009 => CloseCode::Size,
        c => CloseCode::Library(c),
    };
    send_bounded(
        sink,
        stop,
        write_timeout,
        pacer,
        Message::Close(Some(WsCloseFrame {
            code,
            reason: reason.into(),
        })),
    )
    .await
}

/// Every socket write outside shutdown goes through here. A peer that stops
/// reading must not hold the connection task inside `Sink::send`: the write
/// ends when `Link::shutdown` is called, or after `write_timeout`. Either way
/// the caller leaves `connect_once` and drops the socket, because a tungstenite
/// send that was cut short cannot be resumed.
/// Every write is counted in `pacer`, whatever it carries.
async fn send_hook_ack<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
    id: u32,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let frame = Frame {
        kind: FrameType::HookAck,
        conn_id: id,
        payload: Vec::new(),
    }
    .encode()?;
    send_bounded(
        sink,
        stop,
        write_timeout,
        pacer,
        Message::Binary(frame.into()),
    )
    .await
}

async fn send_bounded<S>(
    sink: &mut S,
    stop: &mut watch::Receiver<bool>,
    write_timeout: Duration,
    pacer: &mut Pacer,
    message: Message,
) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    pacer.sent.push_back(Instant::now());
    match cancellable(
        stop,
        tokio::time::timeout(write_timeout, sink.send(message)),
    )
    .await
    {
        Some(Ok(Ok(()))) => Ok(()),
        _ => Err(LinkError::Request),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn unknown_kid(token: &str, keys: &[Jwk]) -> bool {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if header.is_empty() || payload.is_empty() || sig.is_empty() {
        return false;
    }
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(header) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    if v["alg"] != "ES256" || v["typ"] != "zerohead-access-pass+jwt" || v.get("crit").is_some() {
        return false;
    }
    let Some(kid) = v["kid"].as_str().filter(|k| !k.is_empty()) else {
        return false;
    };
    !keys.iter().any(|key| {
        key.kid == kid
            && key.kty == "EC"
            && key.crv == "P-256"
            && !key.x.is_empty()
            && !key.y.is_empty()
            && key.use_.as_deref().is_none_or(|u| u == "sig")
            && key.alg.as_deref().is_none_or(|a| a == "ES256")
    })
}
