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

pub(crate) struct RemoteTransport {
    incoming: tokio::sync::mpsc::Receiver<Vec<u8>>,
    outgoing: tokio::sync::mpsc::Sender<Vec<u8>>,
    partial: Vec<u8>,
    /// Set when the transport itself ended the connection, with the close code to use.
    pub(crate) refused: Option<(u16, &'static str)>,
}

impl RemoteTransport {
    pub(crate) fn new(parts: SessionParts) -> Self {
        Self {
            incoming: parts.incoming,
            outgoing: parts.outgoing,
            partial: Vec::new(),
            refused: None,
        }
    }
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
        let bytes = text.into_bytes();
        let mut pieces = bytes.chunks(MAX_PIECE).peekable();
        if pieces.peek().is_none() {
            return self.outgoing.send(vec![LAST]).await.map_err(drop);
        }
        while let Some(piece) = pieces.next() {
            let mut message = Vec::with_capacity(piece.len() + 1);
            message.push(if pieces.peek().is_some() { MORE } else { LAST });
            message.extend_from_slice(piece);
            self.outgoing.send(message).await.map_err(drop)?;
        }
        Ok(())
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
    let ended = ws::serve(&mut transport, state, ws::Session::signed_in(device), None).await;
    let code = transport.refused.unwrap_or(match ended {
        Ended::Revoked => (4401, "unauthorized"),
        Ended::Lagged => (1000, "events_lagged"),
        Ended::ServerStopping => (1000, "server_stopping"),
        Ended::Gone | Ended::LoginTimeout => (1000, "normal_closure"),
    });
    (code, transport)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transport() -> (
        RemoteTransport,
        tokio::sync::mpsc::Sender<Vec<u8>>,
        tokio::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        let (in_tx, incoming) = tokio::sync::mpsc::channel(64);
        let (outgoing, out_rx) = tokio::sync::mpsc::channel(64);
        (
            RemoteTransport {
                incoming,
                outgoing,
                partial: Vec::new(),
                refused: None,
            },
            in_tx,
            out_rx,
        )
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
}
