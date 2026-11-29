//! The client protocol socket (design section 3): requests and responses, plus events for the
//! companies a connection subscribed to.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use zerohead_core::rpc::{
    AuthLoginParams, AuthLoginResult, Empty, EventsSubscribeParams, EventsUnsubscribeParams,
};
use zerohead_core::{CompanyId, DeviceId, EventFrame, Request, RpcError};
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
        .on_upgrade(move |socket| serve(socket, state, guard))
}

struct UnauthenticatedSocket {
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
struct Session {
    /// Set by a successful `auth.login`.
    device: Option<DeviceId>,
    subscriptions: HashSet<CompanyId>,
    /// The `seq` of the last event sent.
    seq: u64,
}

impl Session {
    fn wants(&self, published: &Published) -> bool {
        self.device.is_some()
            && (published.event.is_company_level()
                || self.subscriptions.contains(&published.company_id))
    }
}

/// How many `connectors.test` requests one socket may have running at once.
const MAX_CONCURRENT_TESTS: usize = 4;

/// One of a socket's places for `connectors.test`. It is given back when it is dropped, so a
/// task that panics cannot keep it.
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

async fn serve(mut socket: WebSocket, state: AppState, mut unauthenticated: UnauthenticatedSocket) {
    // `connectors.test` waits on an outside server for as long as 30 seconds, so it runs on a
    // task of its own and answers when it finishes; the socket serves everything else meanwhile.
    // The tests end with the socket.
    let tests_cancel = state.shutdown.child_token();
    let _end_tests = tests_cancel.clone().drop_guard();
    let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<zerohead_core::Response>();
    let tests_running = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut events = state.engine.subscribe();
    let mut revoked = state.revoked.subscribe();
    let mut session = Session::default();
    let login_deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    let login_timeout = tokio::time::sleep_until(login_deadline);
    tokio::pin!(login_timeout);
    loop {
        tokio::select! {
            () = &mut login_timeout, if unauthenticated.active => break,
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                let Message::Text(text) = message else { continue };
                if let Some(device) = &session.device
                    && !device_exists(&state, device).await
                {
                    break;
                }
                if let Some(device) = session.device.clone()
                    && let Ok(request) = serde_json::from_str::<Request>(text.as_str())
                    && request.method == "connectors.test"
                {
                    let Some(slot) = TestSlot::take(&tests_running) else {
                        let busy = zerohead_core::Response::failure(
                            request.id,
                            RpcError::conflict("this device already has connection tests running; wait for one to finish"),
                        );
                        if send(&mut socket, &busy).await.is_err() {
                            break;
                        }
                        continue;
                    };
                    let (state, answers) = (state.clone(), answers.clone());
                    let cancel = tests_cancel.child_token();
                    tokio::spawn(async move {
                        // The slot is given back when this task ends, however it ends.
                        let _slot = slot;
                        let response = run_test(&state, &device, request, &cancel).await;
                        let _ = answers.send(response);
                    });
                    continue;
                }
                let response = respond(&state, &mut session, text.as_str()).await;
                if session.device.is_some() {
                    unauthenticated.release();
                }
                if let Some(device) = &session.device
                    && !device_exists(&state, device).await
                {
                    break;
                }
                if send(&mut socket, &response).await.is_err() {
                    break;
                }
            }
            Some(response) = answered.recv() => {
                if send(&mut socket, &response).await.is_err() {
                    break;
                }
            }
            event = events.recv() => match event {
                Ok(published) => {
                    if !session.wants(&published) {
                        continue;
                    }
                    if let Some(device) = &session.device
                        && !device_exists(&state, device).await
                    {
                        break;
                    }
                    session.seq += 1;
                    let frame = EventFrame {
                        company_id: published.company_id,
                        seq: session.seq,
                        event: published.event,
                    };
                    if send(&mut socket, &frame).await.is_err() {
                        break;
                    }
                }
                // This connection fell too far behind and lost events. Closing makes the client
                // reconnect and load fresh state.
                Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => break,
            },
            device = revoked.recv() => match device {
                Ok(device) if session.device.as_ref() == Some(&device) => break,
                Ok(_) => {},
                error if revoke_error_requires_close(&error) => break,
                Err(_) => {},
            },
            () = state.shutdown.cancelled() => break,
        }
    }
}

fn revoke_error_requires_close(error: &Result<DeviceId, RecvError>) -> bool {
    matches!(error, Err(RecvError::Lagged(_)) | Err(RecvError::Closed))
}

async fn device_exists(state: &AppState, device: &DeviceId) -> bool {
    let store = state.store.clone();
    let device = device.clone();
    matches!(
        tokio::task::spawn_blocking(move || store.device_exists(&device)).await,
        Ok(Ok(true))
    )
}

async fn send(socket: &mut WebSocket, message: &impl Serialize) -> Result<(), ()> {
    let text = serde_json::to_string(message).map_err(drop)?;
    socket.send(Message::text(text)).await.map_err(drop)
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
            // A device revoked a moment ago may still have its socket open.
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
        let AuthLoginParams { token } = params(raw)?;
        let device = blocking(move || Ok(state.store.device_for_token(&token)?)).await?;
        let Some(device) = device else {
            return Err(RpcError::unauthenticated("unknown or revoked device token").into());
        };
        session.device = Some(device.id.clone());
        return rpc::result(AuthLoginResult { device });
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
        _ => {
            blocking(move || {
                // A device revoked a moment ago may still have its socket open.
                if !state.store.device_exists(&device)? {
                    return Err(RpcError::unauthenticated("this device was revoked").into());
                }
                rpc::dispatch(&state, &device, &method, raw)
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
