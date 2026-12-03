//! One local `/ws` carried to one remembered computer.
//!
//! The module has no engine, store, or push sender. It forwards the owner's frames and the
//! other computer's answers, and it never sends a frame twice.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use serde_json::{Value, value::RawValue};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio_util::sync::CancellationToken;
use zerohead_core::{DeviceId, ErrorCode, RemoteId, Response, RpcError};
use zerohead_link::{CloseFrame as LinkClose, DeviceChannel, DeviceError, DeviceSender, LinkError};

use super::remote::{self, MAX_MESSAGE};

const LAST: u8 = 0x00;
const MORE: u8 = 0x01;
/// How long a close frame may take to leave. The socket is going away either way.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

pub(crate) struct Handoff {
    pub channel: DeviceChannel,
    pub device_id: DeviceId,
    pub remote_id: RemoteId,
    pub removed: broadcast::Receiver<RemoteId>,
    pub revoked: broadcast::Receiver<DeviceId>,
}

/// Carries `socket` until either side stops. Each outbound piece is sent once.
pub(crate) async fn run(mut socket: WebSocket, handoff: Handoff, shutdown: CancellationToken) {
    let Handoff {
        channel,
        device_id,
        remote_id,
        mut removed,
        mut revoked,
    } = handoff;
    let (sender, mut receiver) = channel.split();
    let _close_channel = CloseChannel(&sender);
    let mut partial = Vec::new();
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(answer) = blocked_answer(text.as_str()) {
                            if socket.send(Message::text(answer)).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        if let Err(error) = forward(&sender, text.as_str()).await {
                            let (code, reason) = map_dial_error(&error);
                            close_socket(&mut socket, code, &reason).await;
                            return;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return,
                }
            }
            incoming = receiver.recv() => {
                match incoming {
                    Ok(piece) => match assemble(&mut partial, &piece) {
                        Assembled::Wait => {}
                        Assembled::Frames(frames) => {
                            for frame in frames {
                                let refused = remote_unauthenticated(&frame);
                                if socket.send(Message::text(frame)).await.is_err() {
                                    return;
                                }
                                if refused {
                                    close_socket(&mut socket, 4401, zerohead_link::DEVICE_REFUSED).await;
                                    return;
                                }
                            }
                        }
                        Assembled::Bad { code, reason } => {
                            close_socket(&mut socket, code, reason).await;
                            return;
                        }
                    },
                    Err(frame) => {
                        let (code, reason) = map_channel_close(&frame);
                        close_socket(&mut socket, code, &reason).await;
                        return;
                    }
                }
            }
            device = revoked.recv() => {
                if revoke_closes(&device, &device_id) {
                    close_socket(&mut socket, 4401, zerohead_link::DEVICE_REFUSED).await;
                    return;
                }
            }
            id = removed.recv() => {
                if removal_closes(&id, &remote_id) {
                    close_socket(&mut socket, 4004, "device_removed").await;
                    return;
                }
            }
            () = shutdown.cancelled() => {
                close_socket(&mut socket, 1000, "server_stopping").await;
                return;
            }
        }
    }
}

struct CloseChannel<'a>(&'a DeviceSender);

impl Drop for CloseChannel<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One attempt per piece. `Err` stops the rest of this message; nothing is sent again.
async fn forward(sender: &DeviceSender, text: &str) -> Result<(), DeviceError> {
    for piece in remote::pieces(text.as_bytes().to_vec()) {
        sender.send(piece).await?;
    }
    Ok(())
}

enum Assembled {
    Wait,
    Frames(Vec<String>),
    Bad { code: u16, reason: &'static str },
}

fn assemble(partial: &mut Vec<u8>, piece: &[u8]) -> Assembled {
    let Some(&flag) = piece.first() else {
        return Assembled::Bad {
            code: 1003,
            reason: "unsupported_data",
        };
    };
    if flag != LAST && flag != MORE {
        return Assembled::Bad {
            code: 1003,
            reason: "unsupported_data",
        };
    }
    if partial.len() + piece.len() - 1 > MAX_MESSAGE {
        partial.clear();
        return Assembled::Bad {
            code: 1009,
            reason: "message_too_big",
        };
    }
    partial.extend_from_slice(&piece[1..]);
    if flag == MORE {
        return Assembled::Wait;
    }
    let whole = std::mem::take(partial);
    // Invalid UTF-8 is ignored, the same as a binary `/ws` frame. The piece is already taken.
    let Ok(text) = String::from_utf8(whole) else {
        return Assembled::Wait;
    };
    match unpack(&text) {
        Ok(frames) => Assembled::Frames(frames),
        Err(()) => Assembled::Bad {
            code: 1002,
            reason: "protocol_error",
        },
    }
}

/// One JSON object stays as the bytes that arrived. A batch becomes one string per envelope.
fn unpack(text: &str) -> Result<Vec<String>, ()> {
    let raw: Box<RawValue> = serde_json::from_str(text).map_err(|_| ())?;
    let value: Value = serde_json::from_str(raw.get()).map_err(|_| ())?;
    match value {
        Value::Object(_) => Ok(vec![raw.get().to_owned()]),
        Value::Array(_) => {
            let items: Vec<Box<RawValue>> = serde_json::from_str(raw.get()).map_err(|_| ())?;
            if items.is_empty() {
                return Err(());
            }
            let mut frames = Vec::with_capacity(items.len());
            for item in items {
                let parsed: Value = serde_json::from_str(item.get()).map_err(|_| ())?;
                if !parsed.is_object() {
                    return Err(());
                }
                frames.push(item.get().to_owned());
            }
            Ok(frames)
        }
        _ => Err(()),
    }
}

fn remote_unauthenticated(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    value.get("ok") == Some(&Value::Bool(false))
        && value.pointer("/error/code").and_then(|code| code.as_str()) == Some("unauthenticated")
}

fn blocked_answer(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let method = value.get("method")?.as_str()?;
    let (code, message) = blocked(method)?;
    let id = value
        .get("id")
        .and_then(|id| id.as_str())
        .unwrap_or("")
        .to_owned();
    serde_json::to_string(&Response::failure(id, RpcError::new(code, message))).ok()
}

fn blocked(method: &str) -> Option<(ErrorCode, &'static str)> {
    match method {
        "auth.login" => Some((ErrorCode::Invalid, "already logged in")),
        "connect.account" | "connect.pair_start" => {
            Some((ErrorCode::Conflict, "Do this on the computer itself."))
        }
        "remotes.list" | "remotes.add_by_code" | "remotes.rename" | "remotes.remove" => Some((
            ErrorCode::Conflict,
            "Manage remembered computers on the computer itself.",
        )),
        "push.public_key" | "push.subscribe" | "push.unsubscribe" | "push.test" => Some((
            ErrorCode::Conflict,
            "Notifications for a remote computer are not supported through a local proxy.",
        )),
        _ => None,
    }
}

pub(crate) fn map_dial_error(error: &DeviceError) -> (u16, String) {
    match error {
        DeviceError::Closed(frame) => map_channel_close(frame),
        DeviceError::MessageTooLarge => (1009, "message_too_big".into()),
        DeviceError::Link(link) => map_link_error(link),
    }
}

pub(crate) fn map_channel_close(frame: &LinkClose) -> (u16, String) {
    if frame.code == 1006 {
        return (4903, "network".into());
    }
    (frame.code, close_reason(&frame.reason))
}

fn map_link_error(error: &LinkError) -> (u16, String) {
    match error {
        LinkError::Unlinked => (4901, "device_not_found".into()),
        LinkError::Refused(reason) => match reason.as_str() {
            "device_not_registered" | "device_not_found" => (4901, "device_not_found".into()),
            "computer_not_found" => (4902, "computer_not_found".into()),
            _ => (1002, "protocol_error".into()),
        },
        LinkError::Request | LinkError::Rejected => (4904, "service_error".into()),
        _ => (1002, "protocol_error".into()),
    }
}

fn revoke_closes(event: &Result<DeviceId, RecvError>, device_id: &DeviceId) -> bool {
    match event {
        Ok(id) => id == device_id,
        Err(RecvError::Lagged(_) | RecvError::Closed) => true,
    }
}

fn removal_closes(event: &Result<RemoteId, RecvError>, remote_id: &RemoteId) -> bool {
    match event {
        Ok(id) => id == remote_id,
        Err(RecvError::Lagged(_) | RecvError::Closed) => true,
    }
}

pub(crate) fn close_reason(reason: &str) -> String {
    let mut end = reason.len().min(123);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

async fn close_socket(socket: &mut WebSocket, code: u16, reason: &str) {
    let _ = tokio::time::timeout(
        CLOSE_WAIT,
        socket.send(Message::Close(Some(CloseFrame {
            code,
            reason: close_reason(reason).into(),
        }))),
    )
    .await;
}

/// A queued revocation of this device, or a broadcast this socket fell behind.
pub(crate) fn revoke_pending(
    revoked: &mut broadcast::Receiver<DeviceId>,
    device_id: &DeviceId,
) -> bool {
    loop {
        match revoked.try_recv() {
            Ok(id) if &id == device_id => return true,
            Ok(_) => continue,
            Err(broadcast::error::TryRecvError::Empty) => return false,
            Err(broadcast::error::TryRecvError::Lagged(_))
            | Err(broadcast::error::TryRecvError::Closed) => return true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(code: u16, reason: &str) -> DeviceError {
        DeviceError::Closed(LinkClose {
            code,
            reason: reason.into(),
        })
    }

    #[test]
    fn dial_and_channel_closes_match_the_app() {
        let cases = [
            (closed(1006, "connect_failed"), 4903, "network"),
            (closed(4002, "computer_offline"), 4002, "computer_offline"),
            (closed(4003, "computer_unlinked"), 4003, "computer_unlinked"),
            (closed(4004, "device_removed"), 4004, "device_removed"),
            (
                closed(4005, "computer_reconnected"),
                4005,
                "computer_reconnected",
            ),
            (
                closed(4001, "replaced_by_new_connection"),
                4001,
                "replaced_by_new_connection",
            ),
            (closed(4008, "rate_limited"), 4008, "rate_limited"),
            (
                closed(4009, "too_many_connections"),
                4009,
                "too_many_connections",
            ),
            (closed(4010, "too_many_messages"), 4010, "too_many_messages"),
            (closed(1000, "events_lagged"), 1000, "events_lagged"),
            (closed(1000, "server_stopping"), 1000, "server_stopping"),
            (closed(1011, "internal_error"), 1011, "internal_error"),
            (
                closed(4400, "computer_key_mismatch"),
                4400,
                "computer_key_mismatch",
            ),
            (
                closed(4400, "invalid_computer_key"),
                4400,
                "invalid_computer_key",
            ),
            (closed(4400, "decryption_failed"), 4400, "decryption_failed"),
            (closed(4401, "device_refused"), 4401, "device_refused"),
            (closed(4401, "unauthorized"), 4401, "unauthorized"),
            (closed(1002, "protocol_error"), 1002, "protocol_error"),
            (closed(1003, "unsupported_data"), 1003, "unsupported_data"),
            (closed(1009, "message_too_big"), 1009, "message_too_big"),
            (DeviceError::MessageTooLarge, 1009, "message_too_big"),
            (
                DeviceError::Link(LinkError::Unlinked),
                4901,
                "device_not_found",
            ),
            (
                DeviceError::Link(LinkError::Refused("device_not_registered".into())),
                4901,
                "device_not_found",
            ),
            (
                DeviceError::Link(LinkError::Refused("device_not_found".into())),
                4901,
                "device_not_found",
            ),
            (
                DeviceError::Link(LinkError::Refused("computer_not_found".into())),
                4902,
                "computer_not_found",
            ),
            (DeviceError::Link(LinkError::Request), 4904, "service_error"),
            (
                DeviceError::Link(LinkError::Rejected),
                4904,
                "service_error",
            ),
            (
                DeviceError::Link(LinkError::Protocol),
                1002,
                "protocol_error",
            ),
        ];
        for (error, code, reason) in cases {
            assert_eq!(
                map_dial_error(&error),
                (code, reason.to_owned()),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_batch_becomes_one_frame_each_and_an_object_keeps_its_bytes() {
        let object = r#"{"id":"1","ok":true,"result":{}}"#;
        assert_eq!(unpack(object).unwrap(), vec![object.to_owned()]);
        let batch = r#"[{"event":"run.event","seq":1},{"event":"run.finished","seq":2}]"#;
        assert_eq!(
            unpack(batch).unwrap(),
            vec![
                r#"{"event":"run.event","seq":1}"#.to_owned(),
                r#"{"event":"run.finished","seq":2}"#.to_owned(),
            ]
        );
        assert!(unpack("[]").is_err());
        assert!(unpack("[1]").is_err());
        assert!(unpack("null").is_err());
        assert!(unpack("").is_err());
    }

    #[test]
    fn the_blocklist_is_answered_locally() {
        let login = blocked_answer(r#"{"id":"9","method":"auth.login","params":{}}"#).unwrap();
        assert!(login.contains("already logged in"));
        assert!(login.contains(r#""id":"9""#));
        let push = blocked_answer(r#"{"id":"2","method":"push.public_key","params":{}}"#).unwrap();
        assert!(push.contains("not supported through a local proxy"));
        assert!(blocked_answer(r#"{"id":"3","method":"companies.list","params":{}}"#).is_none());
        assert!(blocked_answer("not json").is_none());
    }

    #[test]
    fn a_remote_unauthenticated_answer_is_recognized() {
        assert!(remote_unauthenticated(
            r#"{"id":"1","ok":false,"error":{"code":"unauthenticated","message":"no"}}"#
        ));
        assert!(!remote_unauthenticated(
            r#"{"id":"1","ok":false,"error":{"code":"not_found","message":"no"}}"#
        ));
        assert!(!remote_unauthenticated(r#"{"event":"run.event","seq":1}"#));
    }
}
