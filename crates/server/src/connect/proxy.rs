//! One local `/ws` carried to one remembered computer.
//!
//! The module has no engine, store, or push sender. It forwards the owner's frames and the
//! other computer's answers, and it never sends a frame twice.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, value::RawValue};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use zerohead_core::{DeviceId, ErrorCode, RemoteId, Response, RpcError};
use zerohead_link::{CloseFrame as LinkClose, DeviceChannel, DeviceError, DeviceSender, LinkError};

use super::remote;

const LAST: u8 = 0x00;
const MORE: u8 = 0x01;
/// Largest reassembled response from a remote computer (matches `MAX_ASSEMBLED_BYTES` in
/// `web/src/hosted/framing.ts`). Requests from local `/ws` remain capped at 2 MiB by Axum.
const MAX_RESPONSE: usize = 64 * 1024 * 1024;
/// How long a close frame may take to leave. The socket is going away either way.
pub(crate) const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// How long one local `/ws` text write may block before assuming the local reader is stuck.
const LOCAL_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const LOCAL_OUT_CAPACITY: usize = 64;
const REMOTE_OUT_CAPACITY: usize = 64;

pub(crate) struct Handoff {
    pub channel: DeviceChannel,
    pub device_id: DeviceId,
    pub remote_id: RemoteId,
    pub removed: broadcast::Receiver<RemoteId>,
    pub revoked: broadcast::Receiver<DeviceId>,
}

enum ToLocal {
    Text(String),
    Close { code: u16, reason: String },
}

#[derive(Clone)]
enum UrgentStop {
    Close { code: u16, reason: String },
    Drop,
}

/// Carries `socket` until either side stops. Each outbound piece is sent once.
///
/// The two directions, local writes, and control signals run concurrently so a stalled local
/// reader or an outbound pacing wait never delays incoming frames or teardown.
pub(crate) async fn run(socket: WebSocket, handoff: Handoff, shutdown: CancellationToken) {
    let Handoff {
        channel,
        device_id,
        remote_id,
        mut removed,
        mut revoked,
    } = handoff;
    let (ws_sink, mut ws_stream) = socket.split();
    let (sender, mut receiver) = channel.split();
    let _close_channel = CloseChannel(&sender);

    let stop = CancellationToken::new();
    let (urgent_tx, urgent_rx) = watch::channel::<Option<UrgentStop>>(None);
    let (to_local_tx, to_local_rx) = mpsc::channel::<ToLocal>(LOCAL_OUT_CAPACITY);
    let (to_remote_tx, mut to_remote_rx) = mpsc::channel::<String>(REMOTE_OUT_CAPACITY);

    let control = async {
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => return,
                () = shutdown.cancelled() => {
                    trigger_urgent(&sender, &urgent_tx, &stop, UrgentStop::Close {
                        code: 1000,
                        reason: "server_stopping".into(),
                    });
                    return;
                }
                device = revoked.recv() => {
                    if revoke_closes(&device, &device_id) {
                        trigger_urgent(&sender, &urgent_tx, &stop, UrgentStop::Close {
                            code: 4401,
                            reason: zerohead_link::DEVICE_REFUSED.into(),
                        });
                        return;
                    }
                }
                id = removed.recv() => {
                    if removal_closes(&id, &remote_id) {
                        trigger_urgent(&sender, &urgent_tx, &stop, UrgentStop::Close {
                            code: 4004,
                            reason: "device_removed".into(),
                        });
                        return;
                    }
                }
            }
        }
    };

    let to_local_blocked = to_local_tx.clone();
    let stop_local = stop.clone();
    let sender_local = sender.clone();
    let urgent_local = urgent_tx.clone();
    let read_local = async move {
        loop {
            let incoming = tokio::select! {
                biased;
                () = stop_local.cancelled() => return,
                incoming = ws_stream.next() => incoming,
            };
            match incoming {
                Some(Ok(Message::Text(text))) => {
                    if let Some(answer) = blocked_answer(text.as_str()) {
                        let sent = tokio::select! {
                            biased;
                            () = stop_local.cancelled() => return,
                            res = to_local_blocked.send(ToLocal::Text(answer)) => res,
                        };
                        if sent.is_err() {
                            return;
                        }
                        continue;
                    }
                    let queued = tokio::select! {
                        biased;
                        () = stop_local.cancelled() => return,
                        res = to_remote_tx.send(text.as_str().to_owned()) => res,
                    };
                    if queued.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_))) => {}
                _ => {
                    trigger_urgent(&sender_local, &urgent_local, &stop_local, UrgentStop::Drop);
                    return;
                }
            }
        }
    };

    let forward_remote = async {
        loop {
            let text = tokio::select! {
                biased;
                () = stop.cancelled() => return,
                text = to_remote_rx.recv() => text,
            };
            let Some(text) = text else {
                return;
            };
            if let Err(error) = forward(&sender, &text, &stop).await {
                let (code, reason) = map_dial_error(&error);
                trigger_urgent(
                    &sender,
                    &urgent_tx,
                    &stop,
                    UrgentStop::Close { code, reason },
                );
                return;
            }
        }
    };

    let stop_remote = stop.clone();
    let read_remote = async move {
        let mut partial = Vec::new();
        loop {
            let incoming = tokio::select! {
                biased;
                () = stop_remote.cancelled() => return,
                incoming = receiver.recv() => incoming,
            };
            match incoming {
                Ok(piece) => match assemble(&mut partial, &piece) {
                    Assembled::Wait => {}
                    Assembled::Frames(frames) => {
                        for frame in frames {
                            let refused = remote_unauthenticated(&frame);
                            let sent = tokio::select! {
                                biased;
                                () = stop_remote.cancelled() => return,
                                res = to_local_tx.send(ToLocal::Text(frame)) => res,
                            };
                            if sent.is_err() {
                                return;
                            }
                            if refused {
                                let _ = tokio::select! {
                                    biased;
                                    () = stop_remote.cancelled() => return,
                                    res = to_local_tx.send(ToLocal::Close {
                                        code: 4401,
                                        reason: zerohead_link::DEVICE_REFUSED.into(),
                                    }) => res,
                                };
                                return;
                            }
                        }
                    }
                    Assembled::Bad { code, reason } => {
                        let _ = tokio::select! {
                            biased;
                            () = stop_remote.cancelled() => return,
                            res = to_local_tx.send(ToLocal::Close {
                                code,
                                reason: reason.into(),
                            }) => res,
                        };
                        return;
                    }
                },
                Err(frame) => {
                    let (code, reason) = map_channel_close(&frame);
                    let _ = tokio::select! {
                        biased;
                        () = stop_remote.cancelled() => return,
                        res = to_local_tx.send(ToLocal::Close { code, reason }) => res,
                    };
                    return;
                }
            }
        }
    };

    let write_local = write_local_socket(
        ws_sink,
        to_local_rx,
        urgent_rx,
        stop.clone(),
        sender.clone(),
    );

    tokio::join!(
        control,
        read_local,
        forward_remote,
        read_remote,
        write_local
    );
}

fn trigger_urgent(
    sender: &DeviceSender,
    urgent_tx: &watch::Sender<Option<UrgentStop>>,
    stop: &CancellationToken,
    reason: UrgentStop,
) {
    sender.close();
    urgent_tx.send_if_modified(|slot| {
        if slot.is_some() {
            false
        } else {
            *slot = Some(reason);
            true
        }
    });
    stop.cancel();
}

async fn write_local_socket(
    mut ws_sink: SplitSink<WebSocket, Message>,
    mut to_local_rx: mpsc::Receiver<ToLocal>,
    mut urgent_rx: watch::Receiver<Option<UrgentStop>>,
    stop: CancellationToken,
    sender: DeviceSender,
) {
    let mut pending_close: Option<(u16, String)> = None;
    loop {
        if let Some(urgent) = urgent_rx.borrow().clone() {
            if let UrgentStop::Close { code, reason } = urgent {
                pending_close = Some((code, reason));
            }
            break;
        }
        let item = tokio::select! {
            biased;
            changed = urgent_rx.changed() => {
                if changed.is_ok()
                    && let Some(UrgentStop::Close { code, reason }) = urgent_rx.borrow().clone()
                {
                    pending_close = Some((code, reason));
                }
                break;
            }
            item = to_local_rx.recv() => item,
        };
        let Some(item) = item else {
            break;
        };
        match item {
            ToLocal::Text(text) => {
                if let Some(urgent) = urgent_rx.borrow().clone() {
                    if let UrgentStop::Close { code, reason } = urgent {
                        pending_close = Some((code, reason));
                    }
                    break;
                }
                let write =
                    tokio::time::timeout(LOCAL_WRITE_TIMEOUT, ws_sink.send(Message::text(text)));
                tokio::select! {
                    biased;
                    changed = urgent_rx.changed() => {
                        if changed.is_ok()
                            && let Some(UrgentStop::Close { code, reason }) =
                                urgent_rx.borrow().clone()
                        {
                            pending_close = Some((code, reason));
                        }
                        break;
                    }
                    res = write => {
                        if !matches!(res, Ok(Ok(()))) {
                            break;
                        }
                    }
                }
            }
            ToLocal::Close { code, reason } => {
                pending_close = Some((code, reason));
                break;
            }
        }
    }
    sender.close();
    stop.cancel();
    if let Some((code, reason)) = pending_close {
        close_sink(&mut ws_sink, code, &reason).await;
    }
}

struct CloseChannel<'a>(&'a DeviceSender);

impl Drop for CloseChannel<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// One attempt per piece. `Err` stops the rest of this message; nothing is sent again.
async fn forward(
    sender: &DeviceSender,
    text: &str,
    stop: &CancellationToken,
) -> Result<(), DeviceError> {
    for piece in remote::pieces(text.as_bytes().to_vec()) {
        let result = tokio::select! {
            biased;
            () = stop.cancelled() => return Ok(()),
            res = sender.send(piece) => res,
        };
        result?;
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
    if partial.len() + piece.len() - 1 > MAX_RESPONSE {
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
        "push.public_key" | "push.subscribe" | "push.unsubscribe" | "push.test"
        | "push.set_live" => Some((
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
            "rate_limited" => (4009, "rate_limited".into()),
            _ => (4904, "service_error".into()),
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

async fn close_sink(sink: &mut SplitSink<WebSocket, Message>, code: u16, reason: &str) {
    let _ = tokio::time::timeout(
        CLOSE_WAIT,
        sink.send(Message::Close(Some(CloseFrame {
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
            (
                closed(4008, "too_many_connections"),
                4008,
                "too_many_connections",
            ),
            (closed(4009, "rate_limited"), 4009, "rate_limited"),
            (closed(4010, "conn_id_exhausted"), 4010, "conn_id_exhausted"),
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
            (
                DeviceError::Link(LinkError::Refused("rate_limited".into())),
                4009,
                "rate_limited",
            ),
            (
                DeviceError::Link(LinkError::Refused("unknown_reason".into())),
                4904,
                "service_error",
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

    #[test]
    fn responses_up_to_64_mib_assemble_and_larger_ones_close_1009() {
        // A response over 2 MiB (e.g., a long run log) must assemble like hosted Connect.
        let body = format!(
            r#"{{"id":"1","ok":true,"data":"{}"}}"#,
            "a".repeat(3 * 1024 * 1024)
        );
        let mut partial = Vec::new();
        let pieces = remote::pieces(body.as_bytes().to_vec());
        assert!(pieces.len() > 2);
        let mut got = None;
        for piece in pieces {
            match assemble(&mut partial, &piece) {
                Assembled::Wait => {}
                Assembled::Frames(frames) => got = Some(frames),
                Assembled::Bad { code, reason } => {
                    panic!("3 MiB response was rejected: {code} {reason}")
                }
            }
        }
        assert_eq!(got, Some(vec![body]));

        // Over 64 MiB closes with 1009 message_too_big.
        let mut partial = Vec::new();
        let chunk = [vec![MORE], vec![b'a'; remote::MAX_PIECE]].concat();
        let mut rejected = None;
        for _ in 0..70 {
            if let Assembled::Bad { code, reason } = assemble(&mut partial, &chunk) {
                rejected = Some((code, reason));
                break;
            }
        }
        assert_eq!(rejected, Some((1009, "message_too_big")));
    }
}
