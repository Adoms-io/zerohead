//! A Connect session served as a client-protocol connection.
//!
//! The link has already verified the session (PROTOCOL.md §7.3): the device is registered to the
//! linked account, the access pass is valid, unused and for this computer, and the device proved
//! it holds its key. That verified session is the sign-in: the connection starts signed in as
//! the device's entry in the device list, and `ws::serve` handles it from there, the same code
//! as `/ws`.
//!
//! **Messages inside the channel.** Each protocol message (a request, a response, an event) is
//! UTF-8 JSON, carried in one or more channel messages. Every channel message starts with one
//! byte: `0x00` for the last (or only) piece of a protocol message, `0x01` for a piece that more
//! pieces follow. The rest is the piece's bytes; pieces are joined in order and the whole must
//! be valid UTF-8. A piece is at most 1,048,551 bytes, so the channel message fits the largest
//! plaintext the protocol allows (1,048,552). A request may be at most 2 MiB when joined, the
//! same as a `/ws` message; a longer one closes the session with `1009 message_too_big`. A
//! channel message that is empty or starts with another byte closes it with
//! `1003 unsupported_data`. A message that is not valid UTF-8 is ignored, as `/ws` ignores a
//! binary frame.
//!
//! **Batches.** Towards the device, a joined message is one envelope (a JSON object) or a batch
//! (a JSON array of envelopes, to be handled in order as if each had arrived alone). A writer
//! task per session sends each message as soon as the link's queue has room; what arrives while
//! it waits for room joins one batch, of at most one piece. Nothing is held back to wait for
//! others, so no message waits longer than the link takes to make room. The device never sends
//! a batch. `/ws` is unchanged: one envelope per message.

use zerohead_core::DeviceId;
use zerohead_link::SessionParts;

use crate::AppState;
use crate::ws::{self, Ended, Incoming, Transport};

const LAST: u8 = 0x00;
const MORE: u8 = 0x01;
/// The largest plaintext of one channel message (PROTOCOL.md §7.4, §7.5) less the flag byte.
pub(crate) const MAX_PIECE: usize = 1_048_552 - 1;
/// The largest request, the same as the largest `/ws` message.
pub(crate) const MAX_MESSAGE: usize = 2 * 1024 * 1024;
/// How many bytes of messages may wait for the writer; past that the request loop waits, as it
/// waits on a slow `/ws` socket. Large, so that a burst of events waits here, where it becomes
/// one batch, rather than in the engine's buffer of 1,024 events, where it would close the
/// session; bounded, so a device that stopped reading costs at most this much memory.
const WRITER_QUEUE_BYTES: usize = 8 * 1024 * 1024;

/// A message waiting for the writer, with its share of [`WRITER_QUEUE_BYTES`].
type Queued = (String, tokio::sync::OwnedSemaphorePermit);

pub(crate) struct RemoteTransport {
    incoming: tokio::sync::mpsc::Receiver<Vec<u8>>,
    writer: tokio::sync::mpsc::UnboundedSender<Queued>,
    room: std::sync::Arc<tokio::sync::Semaphore>,
    partial: Vec<u8>,
    /// Set when the transport itself ended the connection, with the close code to use.
    pub(crate) refused: Option<(u16, &'static str)>,
}

impl RemoteTransport {
    pub(crate) fn new(parts: SessionParts) -> Self {
        let (writer, queue) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(write_batches(queue, parts.outgoing));
        Self {
            incoming: parts.incoming,
            writer,
            room: std::sync::Arc::new(tokio::sync::Semaphore::new(WRITER_QUEUE_BYTES)),
            partial: Vec::new(),
            refused: None,
        }
    }
}

/// How long after a session's last frame the writer gathers before it sends the next one. The
/// wire additions allow a message to be held this long to wait for others; it makes a steady
/// stream go as at most 20 frames a second per session, whatever its rate.
pub(crate) const HOLD: std::time::Duration = std::time::Duration::from_millis(50);

/// Sends the session's messages in order. A message with no frame of this session in the last
/// [`HOLD`] goes at once; one that comes sooner waits until [`HOLD`] after that frame, and what
/// arrives meanwhile, or while the link's queue has no room, joins it in one batch. So no message
/// waits more than [`HOLD`] for others (an answer included), and only the link's room can make it
/// wait longer. Ends when the transport is dropped and everything queued is sent, or when the
/// link's side is gone.
async fn write_batches(
    mut queue: tokio::sync::mpsc::UnboundedReceiver<Queued>,
    outgoing: tokio::sync::mpsc::Sender<Vec<u8>>,
) {
    // Each message's share of the queue is given back as soon as the writer has taken it.
    let mut carried: Option<String> = None;
    let mut last_frame: Option<tokio::time::Instant> = None;
    loop {
        let first = match carried.take() {
            Some(first) => first,
            None => match queue.recv().await {
                Some((first, _room)) => first,
                None => return,
            },
        };
        // Soon after the last frame: gather until HOLD has passed since it.
        if let Some(last) = last_frame {
            tokio::time::sleep_until(last + HOLD).await;
        }
        // Wait for room; what arrives meanwhile goes into the same batch.
        let Ok(permit) = outgoing.reserve().await else {
            return;
        };
        let mut batch = vec![first];
        let mut size = batch[0].len() + 2;
        while size < MAX_PIECE {
            match queue.try_recv().map(|(next, _room)| next) {
                Ok(next) if size + next.len() < MAX_PIECE => {
                    size += next.len() + 1;
                    batch.push(next);
                }
                Ok(next) => {
                    carried = Some(next);
                    break;
                }
                Err(_) => break,
            }
        }
        let text = if batch.len() == 1 {
            batch.pop().unwrap_or_default()
        } else {
            format!("[{}]", batch.join(","))
        };
        let mut pieces = pieces(text.into_bytes()).into_iter();
        if let Some(first) = pieces.next() {
            permit.send(first);
        }
        for piece in pieces {
            if outgoing.send(piece).await.is_err() {
                return;
            }
        }
        last_frame = Some(tokio::time::Instant::now());
    }
}

/// One message as channel messages: flag byte, then at most [`MAX_PIECE`] bytes each.
pub(crate) fn pieces(bytes: Vec<u8>) -> Vec<Vec<u8>> {
    if bytes.is_empty() {
        return vec![vec![LAST]];
    }
    let count = bytes.len().div_ceil(MAX_PIECE);
    bytes
        .chunks(MAX_PIECE)
        .enumerate()
        .map(|(index, piece)| {
            let mut message = Vec::with_capacity(piece.len() + 1);
            message.push(if index + 1 < count { MORE } else { LAST });
            message.extend_from_slice(piece);
            message
        })
        .collect()
}

impl Transport for RemoteTransport {
    async fn recv(&mut self) -> Option<Incoming> {
        loop {
            let mut piece = self.incoming.recv().await?;
            let Some(&flag) = piece.first() else {
                self.refused = Some((1003, "unsupported_data"));
                return None;
            };
            if flag != LAST && flag != MORE {
                self.refused = Some((1003, "unsupported_data"));
                return None;
            }
            if self.partial.len() + piece.len() - 1 > MAX_MESSAGE {
                self.refused = Some((1009, "message_too_big"));
                return None;
            }
            self.partial.extend_from_slice(&piece[1..]);
            piece.clear();
            if flag == MORE {
                continue;
            }
            let whole = std::mem::take(&mut self.partial);
            return Some(match String::from_utf8(whole) {
                Ok(text) => Incoming::Text(text),
                Err(_) => Incoming::Ignored,
            });
        }
    }

    async fn send_text(&mut self, text: String) -> Result<(), ()> {
        // A message larger than the whole queue takes all of it, and goes once the queue is empty.
        let share = text.len().clamp(1, WRITER_QUEUE_BYTES) as u32;
        let room = self
            .room
            .clone()
            .acquire_many_owned(share)
            .await
            .map_err(drop)?;
        self.writer.send((text, room)).map_err(drop)
    }
}

/// Serves a session as `device` until it ends, and says how to close it. The transport comes
/// back with the code: the caller closes the session before dropping it, because a dropped
/// transport alone would close the session with `1000` and lose the code.
pub(crate) async fn serve(
    state: &AppState,
    device: DeviceId,
    parts: SessionParts,
) -> ((u16, &'static str), RemoteTransport) {
    let mut transport = RemoteTransport::new(parts);
    let ended = match ws::serve(&mut transport, state, ws::Session::signed_in(device), None).await {
        ws::Stop::Ended(ended) => ended,
        // A relay session is already signed in, so it never binds a proxy. Dropping a handoff
        // here would be a bug in that rule; close the channel and end the session normally.
        ws::Stop::Proxy(handoff) => {
            handoff.channel.close().await;
            ws::Ended::Gone
        }
        ws::Stop::Close { .. } => ws::Ended::Gone,
    };
    let code = transport.refused.unwrap_or(match ended {
        // The device's entry is gone: it was refused or revoked on this computer.
        Ended::Revoked => (4401, zerohead_link::DEVICE_REFUSED),
        Ended::Lagged => (1000, "events_lagged"),
        Ended::ServerStopping => (1000, "server_stopping"),
        Ended::Gone | Ended::LoginTimeout => (1000, "normal_closure"),
    });
    (code, transport)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transport_with(
        room: usize,
    ) -> (
        RemoteTransport,
        tokio::sync::mpsc::Sender<Vec<u8>>,
        tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        let (in_tx, incoming) = tokio::sync::mpsc::channel(64);
        let (outgoing, out_rx) = tokio::sync::mpsc::channel(room);
        let transport = RemoteTransport::new(SessionParts {
            device_id: "phone".into(),
            incoming,
            outgoing,
        });
        (transport, in_tx, out_rx)
    }

    fn transport() -> (
        RemoteTransport,
        tokio::sync::mpsc::Sender<Vec<u8>>,
        tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        transport_with(64)
    }

    fn text(incoming: Option<Incoming>) -> Option<String> {
        match incoming {
            Some(Incoming::Text(text)) => Some(text),
            _ => None,
        }
    }

    #[tokio::test]
    async fn pieces_join_into_one_message_and_long_answers_are_split() {
        let (mut t, tx, mut rx) = transport();
        tx.send(b"\x01{\"id\":".to_vec()).await.unwrap();
        tx.send(b"\x00\"1\"}".to_vec()).await.unwrap();
        assert_eq!(text(t.recv().await).as_deref(), Some(r#"{"id":"1"}"#));
        tx.send(vec![LAST, 0xff]).await.unwrap();
        assert!(matches!(t.recv().await, Some(Incoming::Ignored)));

        let long = "x".repeat(MAX_PIECE * 2 + 5);
        t.send_text(long.clone()).await.unwrap();
        let mut joined = Vec::new();
        for expected_flag in [MORE, MORE, LAST] {
            let piece = rx.recv().await.unwrap();
            assert_eq!(piece[0], expected_flag);
            assert!(piece.len() <= MAX_PIECE + 1);
            joined.extend_from_slice(&piece[1..]);
        }
        assert_eq!(joined, long.as_bytes());
        t.send_text(String::new()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), vec![LAST]);
    }

    #[tokio::test]
    async fn an_oversized_request_or_an_unknown_flag_ends_the_session() {
        let (mut t, tx, _rx) = transport();
        let piece = [vec![MORE], vec![b'x'; MAX_PIECE]].concat();
        tx.send(piece.clone()).await.unwrap();
        tx.send(piece.clone()).await.unwrap();
        tx.send(piece).await.unwrap();
        assert!(t.recv().await.is_none());
        assert_eq!(t.refused, Some((1009, "message_too_big")));

        for bad in [vec![], vec![0x02, b'{']] {
            let (mut t, tx, _rx) = transport();
            tx.send(bad).await.unwrap();
            assert!(t.recv().await.is_none());
            assert_eq!(t.refused, Some((1003, "unsupported_data")));
        }
    }

    #[tokio::test]
    async fn a_message_goes_at_once_and_those_soon_after_a_frame_are_gathered() {
        let (mut t, _tx, mut rx) = transport();
        // Nothing sent for a while: it goes at once, alone.
        let started = tokio::time::Instant::now();
        t.send_text(r#"{"id":"1"}"#.into()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), b"\x00{\"id\":\"1\"}".to_vec());
        assert!(started.elapsed() < HOLD);
        // Within HOLD of that frame: these wait until HOLD after it, and go as one batch, in order.
        t.send_text(r#"{"id":"2"}"#.into()).await.unwrap();
        t.send_text(r#"{"event":"a","seq":1}"#.into())
            .await
            .unwrap();
        t.send_text(r#"{"event":"b","seq":2}"#.into())
            .await
            .unwrap();
        let batch = rx.recv().await.unwrap();
        let waited = started.elapsed();
        assert!(
            waited >= HOLD - std::time::Duration::from_millis(5),
            "{waited:?}"
        );
        assert!(waited < HOLD * 4, "never much more than HOLD: {waited:?}");
        assert_eq!(batch[0], LAST);
        let parsed: serde_json::Value = serde_json::from_slice(&batch[1..]).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([{"id": "2"}, {"event": "a", "seq": 1}, {"event": "b", "seq": 2}])
        );
        // Quiet for longer than HOLD: the next one goes at once again.
        tokio::time::sleep(HOLD * 2).await;
        let quiet = tokio::time::Instant::now();
        t.send_text(r#"{"id":"3"}"#.into()).await.unwrap();
        rx.recv().await.unwrap();
        assert!(quiet.elapsed() < HOLD, "{:?}", quiet.elapsed());
    }

    #[tokio::test]
    async fn messages_that_wait_for_room_go_as_one_batch() {
        // The link's queue has room for one message, and nobody takes it yet.
        let (mut t, _tx, mut rx) = transport_with(1);
        t.send_text(r#"{"id":"0"}"#.into()).await.unwrap();
        tokio::time::sleep(HOLD * 2).await;
        t.send_text(r#"{"id":"2"}"#.into()).await.unwrap();
        tokio::time::sleep(HOLD * 2).await;
        t.send_text(r#"{"event":"a","seq":1}"#.into())
            .await
            .unwrap();
        t.send_text(r#"{"event":"b","seq":2}"#.into())
            .await
            .unwrap();
        tokio::time::sleep(HOLD * 2).await;
        assert_eq!(rx.recv().await.unwrap(), b"\x00{\"id\":\"0\"}".to_vec());
        let batch = rx.recv().await.unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&batch[1..]).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([{"id": "2"}, {"event": "a", "seq": 1}, {"event": "b", "seq": 2}])
        );
    }

    #[tokio::test]
    async fn a_batch_is_never_larger_than_one_piece() {
        let (mut t, _tx, mut rx) = transport_with(1);
        t.send_text("{}".into()).await.unwrap();
        let big = format!("{{\"x\":\"{}\"}}", "y".repeat(MAX_PIECE / 2));
        for _ in 0..3 {
            t.send_text(big.clone()).await.unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let mut envelopes = 0;
        while envelopes < 4 {
            let piece = rx.recv().await.unwrap();
            assert!(piece.len() <= MAX_PIECE + 1);
            assert_eq!(piece[0], LAST, "every message fits one piece here");
            let parsed: serde_json::Value = serde_json::from_slice(&piece[1..]).unwrap();
            envelopes += parsed.as_array().map_or(1, Vec::len);
        }
    }
}
