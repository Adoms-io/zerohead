/**
 * How a JSON message travels inside the encrypted channel (plan/05 §9, report 20 decision 5):
 * one or more channel messages, each starting with a flag byte. `0x00` marks the last (or only)
 * piece and `0x01` says more follow. A piece is at most 1,048,551 bytes, so flag and piece fit
 * the largest channel message (1,048,552). Pieces are joined in order before the text is read.
 */

/** The largest channel message the device library will send (connect/device `MAX_PLAINTEXT_BYTES`). */
const MAX_CHANNEL_MESSAGE = 1_048_552;
export const MAX_PIECE_BYTES = MAX_CHANNEL_MESSAGE - 1;
/** The computer closes a session that sends a request larger than this once joined, as `/ws` does. */
export const MAX_REQUEST_BYTES = 2 * 1024 * 1024;
/** The most this app will join from the computer before it gives up on a message. */
export const MAX_ASSEMBLED_BYTES = 64 * 1024 * 1024;

const LAST = 0x00;
const MORE = 0x01;

export class FramingError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FramingError";
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

/** The channel messages that carry one JSON message. */
export function splitMessage(text: string): Uint8Array[] {
  const bytes = encoder.encode(text);
  if (bytes.length > MAX_REQUEST_BYTES) {
    throw new RangeError("The request is larger than the computer accepts (2 MiB).");
  }
  const messages: Uint8Array[] = [];
  let offset = 0;
  do {
    const piece = bytes.subarray(offset, offset + MAX_PIECE_BYTES);
    offset += piece.length;
    const message = new Uint8Array(piece.length + 1);
    message[0] = offset >= bytes.length ? LAST : MORE;
    message.set(piece, 1);
    messages.push(message);
  } while (offset < bytes.length);
  return messages;
}

/** Joins what the computer sends. One instance per channel, fed in arrival order. */
export class MessageAssembler {
  private pieces: Uint8Array[] = [];
  private size = 0;

  /** The whole text once its last piece arrived, otherwise `null`. Throws on a malformed piece. */
  push(message: Uint8Array): string | null {
    const flag = message[0];
    if (flag === undefined) throw new FramingError("An empty channel message.");
    if (flag !== LAST && flag !== MORE) throw new FramingError(`An unknown piece flag (${flag}).`);
    this.size += message.length - 1;
    if (this.size > MAX_ASSEMBLED_BYTES) throw new FramingError("A message is too large.");
    this.pieces.push(message.subarray(1));
    if (flag === MORE) return null;
    const joined = new Uint8Array(this.size);
    let offset = 0;
    for (const piece of this.pieces) {
      joined.set(piece, offset);
      offset += piece.length;
    }
    this.pieces = [];
    this.size = 0;
    try {
      return decoder.decode(joined);
    } catch {
      throw new FramingError("A message is not valid UTF-8.");
    }
  }
}
