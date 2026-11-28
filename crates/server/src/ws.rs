//! The client protocol socket (design section 3): requests and responses, plus events for the
//! companies a connection subscribed to.

use std::collections::HashSet;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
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

pub(crate) async fn upgrade(State(state): State<AppState>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| serve(socket, state))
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

async fn serve(mut socket: WebSocket, state: AppState) {
    let mut events = state.engine.subscribe();
    let mut revoked = state.revoked.subscribe();
    let mut session = Session::default();
    loop {
        tokio::select! {
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                let Message::Text(text) = message else { continue };
                let response = respond(&state, &mut session, text.as_str()).await;
                if send(&mut socket, &response).await.is_err() {
                    break;
                }
            }
            event = events.recv() => match event {
                Ok(published) => {
                    if !session.wants(&published) {
                        continue;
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
            Ok(device) = revoked.recv() => {
                if session.device == Some(device) {
                    break;
                }
            }
            () = state.shutdown.cancelled() => break,
        }
    }
}

async fn send(socket: &mut WebSocket, message: &impl Serialize) -> Result<(), ()> {
    let text = serde_json::to_string(message).map_err(drop)?;
    socket.send(Message::text(text)).await.map_err(drop)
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
                rpc::dispatch(&state, &method, raw)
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
