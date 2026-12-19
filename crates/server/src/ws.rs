//! The client protocol socket (design section 3): requests and responses, plus events for the
//! companies a connection subscribed to.

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use zerohead_core::rpc::{
    AuthLoginParams, AuthLoginResult, Empty, EventsSubscribeParams, EventsUnsubscribeParams,
};
use zerohead_core::{
    CompanyId, DeviceId, EventFrame, InstallEvent, InstallEventFrame, Request, RpcError,
};
use zerohead_engine::Published;

use crate::AppState;
use crate::rpc::{self, Failure, params};

const MAX_UNAUTHENTICATED: usize = 64;
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) async fn upgrade(State(state): State<AppState>, upgrade: WebSocketUpgrade) -> Response {
    // Reserve a slot unless the cap is reached. A plain compare-and-swap loop: it reads the
    // same on every Rust version (`fetch_update` was renamed in newer ones).
    let slots = &state.unauthenticated_sockets;
    let mut count = slots.load(Ordering::Acquire);
    loop {
        if count >= MAX_UNAUTHENTICATED {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        match slots.compare_exchange_weak(count, count + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(current) => count = current,
        }
    }
    let guard = UnauthenticatedSocket {
        state: state.clone(),
        active: true,
    };
    upgrade
        .max_message_size(2 * 1024 * 1024)
        .max_frame_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| async move {
            let mut transport = WsTransport(socket);
            match serve(&mut transport, &state, Session::default(), Some(guard)).await {
                Stop::Ended(_) => {}
                Stop::Close { code, reason } => transport.close(code, &reason).await,
                Stop::Proxy(handoff) => {
                    let socket = transport.into_inner();
                    let shutdown = state.shutdown.clone();
                    crate::connect::proxy::run(socket, handoff, shutdown).await;
                }
            }
        })
}

/// What a connection carries the protocol over: a `/ws` socket here, or a Connect session
/// (`connect::remote`). Both are served by [`serve`], so they get the same methods, checks and
/// limits.
pub(crate) trait Transport: Send {
    /// The next message. `None` when the connection is gone or broke a transport limit.
    fn recv(&mut self) -> impl Future<Output = Option<Incoming>> + Send;
    /// Sends one text message. Waits while the peer is slow; `Err` when it is gone.
    fn send_text(&mut self, text: String) -> impl Future<Output = Result<(), ()>> + Send;
}

pub(crate) enum Incoming {
    Text(String),
    /// Something that is not a text message, which the protocol ignores.
    Ignored,
}

/// Why [`serve`] stopped, or a hand-off to the remote proxy.
pub(crate) enum Stop {
    Ended(Ended),
    /// Close the local socket. No login success was sent.
    Close {
        code: u16,
        reason: String,
    },
    /// Login success was sent. Carry this socket to the remembered computer.
    Proxy(crate::connect::proxy::Handoff),
}

/// Why [`serve`] stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The peer went away, or the transport refused a message.
    Gone,
    /// No `auth.login` in time.
    LoginTimeout,
    /// The connection fell too far behind the events.
    Lagged,
    /// The device was revoked or refused.
    Revoked,
    ServerStopping,
}

struct WsTransport(WebSocket);

impl WsTransport {
    fn into_inner(self) -> WebSocket {
        self.0
    }

    async fn close(&mut self, code: u16, reason: &str) {
        let _ = tokio::time::timeout(
            crate::connect::proxy::CLOSE_WAIT,
            self.0.send(Message::Close(Some(CloseFrame {
                code,
                reason: crate::connect::proxy::close_reason(reason).into(),
            }))),
        )
        .await;
    }
}

impl Transport for WsTransport {
    async fn recv(&mut self) -> Option<Incoming> {
        match self.0.recv().await {
            Some(Ok(Message::Text(text))) => Some(Incoming::Text(text.as_str().to_owned())),
            Some(Ok(_)) => Some(Incoming::Ignored),
            _ => None,
        }
    }

    async fn send_text(&mut self, text: String) -> Result<(), ()> {
        self.0.send(Message::text(text)).await.map_err(drop)
    }
}

pub(crate) struct UnauthenticatedSocket {
    state: AppState,
    active: bool,
}

impl UnauthenticatedSocket {
    fn release(&mut self) {
        if self.active {
            self.active = false;
            self.state
                .unauthenticated_sockets
                .fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Drop for UnauthenticatedSocket {
    fn drop(&mut self) {
        self.release();
    }
}

/// One connection's state.
#[derive(Default)]
pub(crate) struct Session {
    /// Set by a successful `auth.login`.
    device: Option<DeviceId>,
    subscriptions: HashSet<CompanyId>,
    /// The `seq` of the last event sent.
    seq: u64,
    /// A session that came through the relay, from another device. It may not mint access
    /// (a code, an account link): that is done on the computer itself.
    remote: bool,
}

impl Session {
    /// A connection that is signed in from the start: a verified Connect session.
    pub(crate) fn signed_in(device: DeviceId) -> Self {
        Self {
            device: Some(device),
            remote: true,
            ..Self::default()
        }
    }

    fn wants(&self, published: &Published) -> bool {
        self.device.is_some()
            && (published.event.is_company_level()
                || self.subscriptions.contains(&published.company_id))
    }
}

/// How many `connectors.test` requests one connection may have running at once.
const MAX_CONCURRENT_TESTS: usize = 4;

/// One of a connection's places for `connectors.test`. It is given back when it is dropped, so
/// a task that panics cannot keep it.
struct TestSlot(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl TestSlot {
    fn take(running: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Option<Self> {
        if running.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT_TESTS {
            running.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self(running.clone()))
    }
}

impl Drop for TestSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Serves one connection until it ends. `unauthenticated` is the `/ws` slot a connection holds
/// until it logs in; a connection that starts signed in has none and no login deadline.
pub(crate) async fn serve<T: Transport>(
    transport: &mut T,
    state: &AppState,
    mut session: Session,
    mut unauthenticated: Option<UnauthenticatedSocket>,
) -> Stop {
    // `connectors.test` waits on an outside server for as long as 30 seconds, so it runs on a
    // task of its own and answers when it finishes; the connection serves everything else
    // meanwhile. The tests end with the connection, `/ws` and relay sessions alike.
    let tests_cancel = state.shutdown.child_token();
    let _end_tests = tests_cancel.clone().drop_guard();
    let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<zerohead_core::Response>();
    let tests_running = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // When the device was last found in the database, for the event branches.
    let mut checked_at: Option<tokio::time::Instant> = None;
    let mut events = state.engine.subscribe();
    let mut connect_events = state.connect.subscribe();
    let mut update_events = state.updates.subscribe();
    let mut composio_events = state.composio.subscribe();
    let mut openrouter_events = state.openrouter.subscribe();
    let mut chat_events = state.chat.subscribe();
    let mut voice_events = state.voice.subscribe();
    let mut install_events = state.install_events.subscribe();
    let mut remote_lists = state.connect.subscribe_remotes();
    let mut revoked = state.revoked.subscribe();
    let login_deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    let login_timeout = tokio::time::sleep_until(login_deadline);
    tokio::pin!(login_timeout);
    loop {
        let waiting_for_login = unauthenticated.as_ref().is_some_and(|slot| slot.active);
        tokio::select! {
            () = &mut login_timeout, if waiting_for_login => return Stop::Ended(Ended::LoginTimeout),
            message = transport.recv() => {
                let Some(message) = message else { return Stop::Ended(Ended::Gone); };
                let Incoming::Text(text) = message else { continue };
                if session.device.is_none() && !session.remote {
                    match bind_remote(state, text.as_str()).await {
                        Bind::Passthrough => {}
                        Bind::Answer(response) => {
                            if send(transport, &response).await.is_err() {
                                return Stop::Ended(Ended::Gone);
                            }
                            continue;
                        }
                        Bind::Close { code, reason } => return Stop::Close { code, reason },
                        Bind::Ready { response, handoff } => {
                            if let Some(slot) = unauthenticated.as_mut() {
                                slot.release();
                            }
                            let sent = tokio::select! {
                                biased;
                                () = state.shutdown.cancelled() => {
                                    handoff.channel.close().await;
                                    return Stop::Close {
                                        code: 1000,
                                        reason: "server_stopping".into(),
                                    };
                                }
                                sent = send(transport, &response) => sent,
                            };
                            if sent.is_err() {
                                handoff.channel.close().await;
                                return Stop::Ended(Ended::Gone);
                            }
                            return Stop::Proxy(handoff);
                        }
                    }
                }
                if let Some(device) = &session.device
                    && !device_exists(state, device).await
                {
                    return Stop::Ended(Ended::Revoked);
                }
                if let Some(device) = session.device.clone()
                    && let Ok(request) = serde_json::from_str::<Request>(text.as_str())
                    && (matches!(
                        request.method.as_str(),
                        "connectors.test"
                            | "harness.check"
                            | "harness.connect"
                            | "composio.set_key"
                            | "composio.test_key"
                            | "composio.toolkits"
                            | "composio.connect"
                            | "composio.import"
                            | "composio.accounts"
                            | "composio.disconnect"
                            | "composio.toolkit_tools"
                            | "composio.update_version"
                            | "composio.set_triggers"
                            | "composio.cli_status"
                            | "composio.cli_login"
                            | "composio.cli_logout"
                            | "composio.cli_install"
                            | "openrouter.set_key"
                            | "openrouter.test_key"
                            | "chat.configure"
                            | "chat.test"
                            | "voice.test"
                            | "capture.audio_finish"
                            | "triggers.list"
                            | "triggers.types"
                            | "triggers.create"
                            | "triggers.update"
                            | "triggers.delete"
                            | "triggers.events"
                    ) || (matches!(
                        request.method.as_str(),
                        "harness.models" | "openrouter.models"
                    ) && wants_refresh(request.params.as_ref()))
                        || (request.method == "update.check" && !session.remote))
                {
                    let Some(slot) = TestSlot::take(&tests_running) else {
                        let busy = zerohead_core::Response::failure(
                            request.id,
                            RpcError::conflict("this device already has checks or tests running; wait for one to finish"),
                        );
                        if send(transport, &busy).await.is_err() {
                            return Stop::Ended(Ended::Gone);
                        }
                        continue;
                    };
                    let (state, answers) = (state.clone(), answers.clone());
                    let cancel = tests_cancel.child_token();
                    let remote = session.remote;
                    tokio::spawn(async move {
                        // The slot is given back when this task ends, however it ends.
                        let _slot = slot;
                        let response = run_slow(&state, &device, request, remote, &cancel).await;
                        let _ = answers.send(response);
                    });
                    continue;
                }
                let response = respond(state, &mut session, text.as_str()).await;
                if session.device.is_some()
                    && let Some(slot) = unauthenticated.as_mut()
                {
                    slot.release();
                }
                if let Some(device) = &session.device
                    && !device_exists(state, device).await
                {
                    return Stop::Ended(Ended::Revoked);
                }
                if send(transport, &response).await.is_err() {
                    return Stop::Ended(Ended::Gone);
                }
            }
            Some(response) = answered.recv() => {
                if send(transport, &response).await.is_err() {
                    return Stop::Ended(Ended::Gone);
                }
            }
            event = events.recv() => match event {
                Ok(published) => {
                    if !session.wants(&published) {
                        continue;
                    }
                    if let Some(device) = &session.device
                        && !still_there(state, device, &mut checked_at).await
                    {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = EventFrame {
                        company_id: published.company_id,
                        seq: session.seq,
                        event: published.event,
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                // This connection fell too far behind and lost events. Closing makes the client
                // reconnect and load fresh state.
                Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => return Stop::Ended(Ended::Lagged),
            },
            event = connect_events.recv() => match event {
                Ok(status) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::ConnectChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                // The status is a snapshot: a connection that fell behind gets the latest one
                // next, and is not closed for it.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = update_events.recv() => match event {
                Ok(status) => {
                    // Every signed-in connection sees the state, a remote one too: it may look
                    // but not change anything.
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::UpdateChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                // The status is a snapshot: a connection that fell behind gets the latest one
                // next, and is not closed for it.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = openrouter_events.recv() => match event {
                Ok(status) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::OpenRouterChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = chat_events.recv() => match event {
                Ok(status) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::ChatChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = voice_events.recv() => match event {
                Ok(status) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::VoiceChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = install_events.recv() => match event {
                Ok(ev) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: ev,
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                Err(RecvError::Lagged(_)) => return Stop::Ended(Ended::Lagged),
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = composio_events.recv() => match event {
                Ok(status) => {
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::ComposioChanged {
                            status: Box::new(status),
                        },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            event = remote_lists.recv() => match event {
                Ok(remotes) => {
                    // A relay session manages nothing on this computer, and neither does a
                    // socket that has not logged in.
                    if session.remote {
                        continue;
                    }
                    let Some(device) = &session.device else { continue };
                    if !still_there(state, device, &mut checked_at).await {
                        return Stop::Ended(Ended::Revoked);
                    }
                    session.seq += 1;
                    let frame = InstallEventFrame {
                        seq: session.seq,
                        event: InstallEvent::RemotesChanged { remotes },
                    };
                    if send(transport, &frame).await.is_err() {
                        return Stop::Ended(Ended::Gone);
                    }
                }
                // The next snapshot is the whole list, so falling behind does not close.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Stop::Ended(Ended::ServerStopping),
            },
            device = revoked.recv() => match device {
                Ok(device) if session.device.as_ref() == Some(&device) => return Stop::Ended(Ended::Revoked),
                Ok(_) => {},
                error if revoke_error_requires_close(&error) => return Stop::Ended(Ended::Revoked),
                Err(_) => {},
            },
            () = state.shutdown.cancelled() => return Stop::Ended(Ended::ServerStopping),
        }
    }
}

fn revoke_error_requires_close(error: &Result<DeviceId, RecvError>) -> bool {
    matches!(error, Err(RecvError::Lagged(_)) | Err(RecvError::Closed))
}

fn wants_refresh(params: Option<&Value>) -> bool {
    params
        .and_then(|p| p.get("refresh"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// How long an event branch trusts the last "the device still exists". A request always looks
/// again; a busy run makes thousands of events, and one database look per event leaves the
/// connection behind. A revocation closes the connection at once anyway (`revoked`).
const DEVICE_RECHECK: Duration = Duration::from_millis(100);

/// [`device_exists`], at most once per [`DEVICE_RECHECK`] while the answer is yes.
async fn still_there(
    state: &AppState,
    device: &DeviceId,
    checked_at: &mut Option<tokio::time::Instant>,
) -> bool {
    let now = tokio::time::Instant::now();
    if checked_at.is_some_and(|at| now.duration_since(at) < DEVICE_RECHECK) {
        return true;
    }
    let exists = device_exists(state, device).await;
    *checked_at = exists.then_some(now);
    exists
}

async fn device_exists(state: &AppState, device: &DeviceId) -> bool {
    let store = state.store.clone();
    let device = device.clone();
    matches!(
        tokio::task::spawn_blocking(move || store.device_exists(&device)).await,
        Ok(Ok(true))
    )
}

async fn send(transport: &mut impl Transport, message: &impl Serialize) -> Result<(), ()> {
    let text = serde_json::to_string(message).map_err(drop)?;
    transport.send_text(text).await
}

/// A request that waits on something outside (an outside server, or a program being run for its
/// version), answered when it has or its limits are up.
async fn run_slow(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    remote: bool,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    match request.method.as_str() {
        "connectors.test" => run_test(state, device, request, cancel).await,
        "update.check" => run_update_check(state, device, request, cancel).await,
        m if m.starts_with("composio.")
            || m.starts_with("triggers.")
            || m.starts_with("openrouter.")
            || m.starts_with("chat.")
            || m.starts_with("voice.")
            || m.starts_with("capture.") =>
        {
            run_composio(state, device, request, remote, cancel).await
        }
        "harness.models" => run_harness_models(state, device, request, cancel).await,
        _ => run_harness(state, device, request, cancel).await,
    }
}

async fn run_composio(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    remote: bool,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    let id = request.id.clone();
    let method = request.method.clone();
    let raw = request
        .params
        .unwrap_or_else(|| Value::Object(Default::default()));
    let outcome = async {
        let (checked, device) = (state.clone(), device.clone());
        blocking(move || {
            if !checked.store.device_exists(&device)? {
                return Err(RpcError::unauthenticated("this device was revoked").into());
            }
            Ok(())
        })
        .await?;
        if method.starts_with("openrouter.") {
            crate::openrouter::dispatch(state, &method, raw, remote, cancel).await
        } else if method.starts_with("chat.") {
            crate::chat::dispatch(state, &method, raw, remote, cancel).await
        } else if method.starts_with("voice.") {
            crate::voice::dispatch(state, &method, raw, remote, cancel).await
        } else if method.starts_with("capture.") {
            crate::capture::dispatch(state, &method, raw, cancel).await
        } else {
            crate::composio::dispatch(state, &method, raw, remote, cancel).await
        }
    }
    .await;
    match outcome {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

/// `harness.check` and `harness.connect`: each runs the program's `--version` and a sign-in
/// command, so the connection serves other requests meanwhile.
async fn run_harness(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    let id = request.id.clone();
    let method = request.method.clone();
    let outcome = async {
        let p: zerohead_core::rpc::HarnessConnectParams = params(
            request
                .params
                .unwrap_or_else(|| Value::Object(Default::default())),
        )?;
        let (checked, device) = (state.clone(), device.clone());
        blocking(move || {
            // A device revoked a moment ago may still have its connection open.
            if !checked.store.device_exists(&device)? {
                return Err(RpcError::unauthenticated("this device was revoked").into());
            }
            Ok(())
        })
        .await?;
        let work = async {
            if method == "harness.connect" {
                state.harnesses.connect(p.harness, p.path.as_deref()).await
            } else {
                state.harnesses.check(p.harness, p.path.as_deref()).await
            }
        };
        let harness = tokio::select! {
            result = work => result?,
            () = cancel.cancelled() => return Err(RpcError::internal("the connection closed").into()),
        };
        if method == "harness.connect"
            && harness.state == zerohead_core::HarnessState::Connected
        {
            let engine = state.engine.clone();
            let kind = p.harness;
            let _ = blocking(move || {
                engine.clear_auth_cooldown_for_adapter(kind);
                Ok(())
            })
            .await;
        }
        let should_refresh = method == "harness.connect"
            || (harness.state == zerohead_core::HarnessState::Connected
                && harness
                    .check
                    .as_ref()
                    .is_some_and(|c| c.sign_in == zerohead_core::SignIn::SignedIn));
        if should_refresh {
            let refresh = state
                .harnesses
                .refresh_models(p.harness, Some(&state.engine));
            let _ = tokio::select! {
                res = refresh => res,
                () = cancel.cancelled() => Err(RpcError::internal("the connection closed")),
            };
        }
        rpc::result(zerohead_core::rpc::HarnessResult {
            harness,
            notice: None,
        })
    }
    .await;
    match outcome {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

/// `harness.models`: reads cached model catalogs or runs coalesced zero-token discovery when
/// `refresh: true`. Allowed on both local and remote sessions.
async fn run_harness_models(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    let id = request.id.clone();
    let outcome = async {
        let p: zerohead_core::HarnessModelsParams = params(
            request
                .params
                .unwrap_or_else(|| Value::Object(Default::default())),
        )?;
        let (checked, device) = (state.clone(), device.clone());
        blocking(move || {
            if !checked.store.device_exists(&device)? {
                return Err(RpcError::unauthenticated("this device was revoked").into());
            }
            Ok(())
        })
        .await?;
        let work = state.harnesses.models(p, Some(&state.engine));
        let catalogs = tokio::select! {
            result = work => result?,
            () = cancel.cancelled() => return Err(RpcError::internal("the connection closed").into()),
        };
        rpc::result(catalogs)
    }
    .await;
    match outcome {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

/// `update.check` asks the site, which may take as long as its timeouts, so the connection serves
/// other requests meanwhile. A remote session never gets here: `handle` refuses it.
async fn run_update_check(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    let id = request.id.clone();
    let outcome = async {
        let (checked, device) = (state.clone(), device.clone());
        blocking(move || {
            // A device revoked a moment ago may still have its connection open.
            if !checked.store.device_exists(&device)? {
                return Err(RpcError::unauthenticated("this device was revoked").into());
            }
            Ok(())
        })
        .await?;
        tokio::select! {
            result = crate::update::dispatch(state, "update.check", Value::Null, false) => result,
            () = cancel.cancelled() => Err(RpcError::internal("the connection closed").into()),
        }
    }
    .await;
    match outcome {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

/// One `connectors.test` request, answered when the outside server has or the limits are up.
async fn run_test(
    state: &AppState,
    device: &DeviceId,
    request: Request,
    cancel: &tokio_util::sync::CancellationToken,
) -> zerohead_core::Response {
    let id = request.id.clone();
    let outcome = async {
        let test_params: zerohead_core::ConnectorsTestParams = params(
            request
                .params
                .unwrap_or_else(|| Value::Object(Default::default())),
        )?;
        let (checked, device) = (state.clone(), device.clone());
        blocking(move || {
            // A device revoked a moment ago may still have its connection open.
            if !checked.store.device_exists(&device)? {
                return Err(RpcError::unauthenticated("this device was revoked").into());
            }
            Ok(())
        })
        .await?;
        rpc::result(crate::connectors::test(state, test_params, cancel).await?)
    }
    .await;
    match outcome {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

/// What [`bind_remote`] decided for one text frame on a socket that is not signed in.
enum Bind {
    /// Not a remote login. [`respond`] answers it.
    Passthrough,
    /// An RPC answer. The socket stays open and logged out.
    Answer(zerohead_core::Response),
    /// Close the socket. No login success was sent.
    Close { code: u16, reason: String },
    /// Login success, then the proxy.
    Ready {
        response: zerohead_core::Response,
        handoff: crate::connect::proxy::Handoff,
    },
}

/// `auth.login` with `remote_id`: check the local token, dial, and hand the socket over.
///
/// The dial runs inside the receive arm, so the login deadline is not counted while it waits.
/// A bad token or an unknown computer is an RPC error. A dial failure is only a close frame.
async fn bind_remote(state: &AppState, text: &str) -> Bind {
    let Ok(request) = serde_json::from_str::<Request>(text) else {
        return Bind::Passthrough;
    };
    if request.method != "auth.login" {
        return Bind::Passthrough;
    }
    let id = request.id;
    let raw = request
        .params
        .unwrap_or_else(|| Value::Object(Default::default()));
    let Ok(AuthLoginParams { token, remote_id }) = params(raw) else {
        return Bind::Passthrough;
    };
    let Some(remote_id) = remote_id else {
        return Bind::Passthrough;
    };
    let device = match blocking({
        let state = state.clone();
        move || Ok(state.store.device_for_token(&token)?)
    })
    .await
    {
        Ok(Some(device)) => device,
        Ok(None) => {
            return Bind::Answer(zerohead_core::Response::failure(
                id,
                RpcError::unauthenticated("unknown or revoked device token"),
            ));
        }
        Err(Failure(error)) => return Bind::Answer(zerohead_core::Response::failure(id, error)),
    };
    let device_id = device.id.clone();
    // Subscribed before the dial, so a revocation during it is still in this receiver.
    let mut revoked = state.revoked.subscribe();
    if proxy_refused(state, &mut revoked, &device_id).await {
        return refused();
    }
    let opened = tokio::select! {
        biased;
        () = state.shutdown.cancelled() => {
            return Bind::Close {
                code: 1000,
                reason: "server_stopping".into(),
            };
        }
        opened = crate::connect::remotes::open_channel(state, &remote_id) => opened,
    };
    match opened {
        crate::connect::remotes::Opened::Missing => Bind::Answer(zerohead_core::Response::failure(
            id,
            RpcError::not_found(crate::connect::remotes::NOT_IN_LIST),
        )),
        crate::connect::remotes::Opened::Unreadable => Bind::Answer(
            zerohead_core::Response::failure(id, RpcError::internal("internal error")),
        ),
        crate::connect::remotes::Opened::Removed => Bind::Close {
            code: 4004,
            reason: "device_removed".into(),
        },
        crate::connect::remotes::Opened::Failed(error) => {
            let (code, reason) = crate::connect::proxy::map_dial_error(&error);
            Bind::Close { code, reason }
        }
        crate::connect::remotes::Opened::Ready {
            channel,
            binding,
            removed,
        } => {
            if proxy_refused(state, &mut revoked, &device_id).await {
                channel.close().await;
                return refused();
            }
            let Ok(result) = rpc::result(AuthLoginResult {
                device,
                server: Some(crate::server_info()),
                remote: Some(binding),
            }) else {
                channel.close().await;
                return Bind::Answer(zerohead_core::Response::failure(
                    id,
                    RpcError::internal("internal error"),
                ));
            };
            Bind::Ready {
                response: zerohead_core::Response::success(id, result),
                handoff: crate::connect::proxy::Handoff {
                    channel,
                    device_id,
                    remote_id,
                    removed,
                    revoked,
                },
            }
        }
    }
}

fn refused() -> Bind {
    Bind::Close {
        code: 4401,
        reason: zerohead_link::DEVICE_REFUSED.into(),
    }
}

/// The device was revoked, or this socket fell behind the revocation broadcast.
async fn proxy_refused(
    state: &AppState,
    revoked: &mut tokio::sync::broadcast::Receiver<DeviceId>,
    device_id: &DeviceId,
) -> bool {
    !device_exists(state, device_id).await
        || crate::connect::proxy::revoke_pending(revoked, device_id)
}

/// Answers one request frame.
async fn respond(state: &AppState, session: &mut Session, text: &str) -> zerohead_core::Response {
    let request: Request = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(error) => {
            // Answer under the request's ID when there is one, so the client can match it.
            let id = serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|frame| frame["id"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let error = RpcError::invalid(format!("not a request: {error}"));
            return zerohead_core::Response::failure(id, error);
        }
    };
    let id = request.id.clone();
    match handle(state, session, request).await {
        Ok(result) => zerohead_core::Response::success(id, result),
        Err(Failure(error)) => zerohead_core::Response::failure(id, error),
    }
}

async fn handle(
    state: &AppState,
    session: &mut Session,
    request: Request,
) -> Result<Value, Failure> {
    let Request {
        method,
        params: raw,
        ..
    } = request;
    let raw = raw.unwrap_or_else(|| Value::Object(Default::default()));
    let state = state.clone();

    // The first request must be auth.login.
    let Some(device) = session.device.clone() else {
        if method != "auth.login" {
            return Err(RpcError::unauthenticated("log in first with auth.login").into());
        }
        let AuthLoginParams { token, remote_id } = params(raw)?;
        let device = blocking(move || Ok(state.store.device_for_token(&token)?)).await?;
        let Some(device) = device else {
            return Err(RpcError::unauthenticated("unknown or revoked device token").into());
        };
        // `bind_remote` dials when `remote_id` is set. This is the backstop: never sign in locally
        // for a computer this install does not remember.
        if remote_id.is_some() {
            return Err(RpcError::not_found(crate::connect::remotes::NOT_IN_LIST).into());
        }
        session.device = Some(device.id.clone());
        return rpc::result(AuthLoginResult {
            device,
            server: Some(crate::server_info()),
            remote: None,
        });
    };

    match method.as_str() {
        "auth.login" => Err(RpcError::invalid("already logged in").into()),
        "events.subscribe" => {
            let EventsSubscribeParams { company_id } = params(raw)?;
            let found = company_id.clone();
            blocking(move || Ok(state.store.get_company(&found)?)).await?;
            session.subscriptions.insert(company_id);
            rpc::result(Empty {})
        }
        "events.unsubscribe" => {
            let EventsUnsubscribeParams { company_id } = params(raw)?;
            session.subscriptions.remove(&company_id);
            rpc::result(Empty {})
        }
        // The owner's Connect calls that wait on the service.
        "connect.account"
        | "connect.pair_start"
        | "connect.pair_cancel"
        | "connect.remove_device" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::connect::pairing::dispatch(&state, &method, raw, session.remote).await
        }
        "update.status"
        | "update.check"
        | "update.apply"
        | "update.set_mode"
        | "update.dismiss_notes" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::update::dispatch(&state, &method, raw, session.remote).await
        }
        "remotes.list" | "remotes.add_by_code" | "remotes.rename" | "remotes.remove" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::connect::remotes::dispatch(&state, &method, raw, session.remote).await
        }
        "harness.models" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let p: zerohead_core::HarnessModelsParams = params(raw)?;
            let catalogs = state.harnesses.models(p, Some(&state.engine)).await?;
            rpc::result(catalogs)
        }
        "openrouter.status"
        | "openrouter.remove_key"
        | "openrouter.waiting"
        | "openrouter.models" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let cancel = state.shutdown.child_token();
            crate::openrouter::dispatch(&state, &method, raw, session.remote, &cancel).await
        }
        "chat.status" | "chat.remove" | "chat.pair_start" | "chat.pair_cancel" | "chat.unpair"
        | "chat.set_options" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let cancel = state.shutdown.child_token();
            crate::chat::dispatch(&state, &method, raw, session.remote, &cancel).await
        }
        "standalone_chat.list"
        | "standalone_chat.get"
        | "standalone_chat.create"
        | "standalone_chat.send"
        | "standalone_chat.cancel"
        | "standalone_chat.update"
        | "standalone_chat.delete" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::standalone_chat::dispatch(&state, &method, raw, session.remote).await
        }
        "slash.execute" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::slash::dispatch(&state, raw, session.remote).await
        }
        "attachments.list"
        | "attachments.read"
        | "attachments.delete"
        | "attachments.upload_start"
        | "attachments.upload_chunk"
        | "attachments.upload_finish"
        | "attachments.upload_abort"
        | "attachments.list_company"
        | "standalone_chat.attachments" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            crate::attachments::dispatch(&state, &method, raw, session.remote).await
        }
        "voice.status" | "voice.configure" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let cancel = state.shutdown.child_token();
            crate::voice::dispatch(&state, &method, raw, session.remote, &cancel).await
        }
        "capture.audio_start"
        | "capture.audio_chunk"
        | "capture.audio_abort"
        | "capture.create"
        | "people.resolve" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let cancel = state.shutdown.child_token();
            crate::capture::dispatch(&state, &method, raw, &cancel).await
        }
        "composio.status" | "composio.remove_key" => {
            let checked = state.clone();
            blocking(move || {
                if !checked.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                Ok(())
            })
            .await?;
            let cancel = state.shutdown.child_token();
            crate::composio::dispatch(&state, &method, raw, session.remote, &cancel).await
        }
        _ => {
            let remote = session.remote;
            blocking(move || {
                // A device revoked a moment ago may still have its socket open.
                if !state.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                rpc::dispatch(&state, &device, &method, raw, remote)
            })
            .await
        }
    }
}

/// Runs database work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) => {
            tracing::error!(%error, "a request handler panicked");
            Err(RpcError::internal("internal error").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lagged_or_closed_revoke_notifications_close_the_socket() {
        assert!(revoke_error_requires_close(&Err(RecvError::Lagged(1))));
        assert!(revoke_error_requires_close(&Err(RecvError::Closed)));
        assert!(!revoke_error_requires_close(&Ok(DeviceId::from("other"))));
    }
}
