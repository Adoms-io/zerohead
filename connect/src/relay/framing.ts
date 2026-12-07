export const RelayFrameType = {
  OPEN: 0x01,
  DATA: 0x02,
  CLOSE: 0x03,
  /** Relay → computer: one sealed hook delivery; `conn_id` is its queue id (PROTOCOL.md §12). */
  HOOK: 0x04,
  /** Computer → relay: the delivery with this `conn_id` was handled; the relay removes it. */
  HOOK_ACK: 0x05,
} as const;

export type RelayFrameTypeValue = (typeof RelayFrameType)[keyof typeof RelayFrameType];

export const RELAY_HEADER_BYTES = 5;
export const RELAY_MAX_PAYLOAD_BYTES = 1024 * 1024; // 1 MiB
export const RELAY_MAX_FRAME_BYTES = RELAY_HEADER_BYTES + RELAY_MAX_PAYLOAD_BYTES;
export const RELAY_MAX_CONN_ID = 0xffffffff;

export const RELAY_CLOSE = {
  NORMAL: { code: 1000, reason: "normal_closure" },
  PROTOCOL_ERROR: { code: 1002, reason: "protocol_error" },
  UNSUPPORTED_DATA: { code: 1003, reason: "unsupported_data" },
  MESSAGE_TOO_BIG: { code: 1009, reason: "message_too_big" },
  REPLACED: { code: 4001, reason: "replaced_by_new_connection" },
  COMPUTER_OFFLINE: { code: 4002, reason: "computer_offline" },
  COMPUTER_UNLINKED: { code: 4003, reason: "computer_unlinked" },
  DEVICE_REMOVED: { code: 4004, reason: "device_removed" },
  COMPUTER_RECONNECTED: { code: 4005, reason: "computer_reconnected" },
  TOO_MANY_CONNECTIONS: { code: 4008, reason: "too_many_connections" },
  RATE_LIMITED: { code: 4009, reason: "rate_limited" },
  CONN_ID_EXHAUSTED: { code: 4010, reason: "conn_id_exhausted" },
  DECRYPTION_FAILED: { code: 4400, reason: "decryption_failed" },
  UNAUTHORIZED: { code: 4401, reason: "unauthorized" },
} as const;

export interface RelayFrame {
  type: RelayFrameTypeValue;
  connId: number;
  payload: Uint8Array;
}

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

/**
 * Encodes a computer <-> relay binary frame:
 *   [type: u8][conn_id: u32 big-endian][payload: 0..1 MiB]
 */
export function encodeRelayFrame(
  type: RelayFrameTypeValue,
  connId: number,
  payload: Uint8Array = new Uint8Array(0),
): Uint8Array {
  if (!Number.isInteger(connId) || connId < 1 || connId > 0xffffffff) {
    throw new RangeError(`connId must be a uint32 >= 1, got ${connId}`);
  }
  if (payload.byteLength > RELAY_MAX_PAYLOAD_BYTES) {
    throw new RangeError(`Payload exceeds ${RELAY_MAX_PAYLOAD_BYTES} bytes`);
  }
  const buf = new Uint8Array(RELAY_HEADER_BYTES + payload.byteLength);
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  buf[0] = type;
  view.setUint32(1, connId, false);
  if (payload.byteLength > 0) {
    buf.set(payload, RELAY_HEADER_BYTES);
  }
  return buf;
}

export function decodeRelayFrame(input: ArrayBuffer | Uint8Array): RelayFrame {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  if (bytes.byteLength < RELAY_HEADER_BYTES) {
    throw new Error("Relay frame shorter than 5-byte header");
  }
  if (bytes.byteLength > RELAY_MAX_FRAME_BYTES) {
    throw new Error("Relay frame exceeds maximum allowed size");
  }

  const rawType = bytes[0]!;
  if (
    rawType !== RelayFrameType.OPEN &&
    rawType !== RelayFrameType.DATA &&
    rawType !== RelayFrameType.CLOSE &&
    rawType !== RelayFrameType.HOOK &&
    rawType !== RelayFrameType.HOOK_ACK
  ) {
    throw new Error(`Unknown relay frame type: 0x${rawType.toString(16)}`);
  }

  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const connId = view.getUint32(1, false);
  if (connId === 0) {
    throw new Error("Relay frame conn_id must be non-zero");
  }

  return {
    type: rawType as RelayFrameTypeValue,
    connId,
    payload: bytes.subarray(RELAY_HEADER_BYTES),
  };
}

/**
 * Encodes CLOSE frame payload: [code: u16 big-endian][reason: UTF-8, max 123 bytes].
 */
export function encodeClosePayload(code: number, reason = ""): Uint8Array {
  const reasonBytes = textEncoder.encode(reason).subarray(0, 123);
  const out = new Uint8Array(2 + reasonBytes.byteLength);
  const view = new DataView(out.buffer);
  view.setUint16(0, code, false);
  out.set(reasonBytes, 2);
  return out;
}

/**
 * Decodes CLOSE frame payload. Empty payload defaults to (1000, "").
 */
export function decodeClosePayload(payload: Uint8Array): { code: number; reason: string } {
  if (payload.byteLength === 0) {
    return { code: 1000, reason: "" };
  }
  if (payload.byteLength < 2) {
    return { code: 1000, reason: "" };
  }
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  const code = view.getUint16(0, false);
  const reason = textDecoder.decode(payload.subarray(2));
  return { code, reason };
}

const ALLOWED_1XXX_CLOSE_CODES = new Set([
  1000, 1001, 1002, 1003, 1007, 1008, 1009, 1010, 1011,
]);

/**
 * Sanitizes a WebSocket close code before calling ws.close(code, reason) in workerd.
 * RFC 6455 forbids sending 1004, 1005, 1006, 1015, etc. on the wire.
 */
export function sanitizeCloseCode(code: number): number {
  if (ALLOWED_1XXX_CLOSE_CODES.has(code)) return code;
  if (code >= 3000 && code <= 4999) return code;
  return 1000;
}

/**
 * Selects the next unused non-zero connection ID in `[1, maxConnId]` starting
 * from `start` and wrapping around to `1`. Never returns an ID present in
 * `liveIds`. Returns `null` when every ID in `[1, maxConnId]` is live.
 */
export function findFreeConnId(
  start: number,
  liveIds: ReadonlySet<number>,
  maxConnId = RELAY_MAX_CONN_ID,
): { connId: number; next: number } | null {
  const bound = Math.min(Math.max(1, Math.trunc(maxConnId)), RELAY_MAX_CONN_ID);
  if (liveIds.size >= bound) {
    return null;
  }

  let candidate =
    Number.isInteger(start) && start >= 1 && start <= bound ? start : 1;
  const maxProbes = Math.min(bound, liveIds.size + 1);
  for (let i = 0; i < maxProbes; i++) {
    if (!liveIds.has(candidate)) {
      const next = candidate >= bound ? 1 : candidate + 1;
      return { connId: candidate, next };
    }
    candidate = candidate >= bound ? 1 : candidate + 1;
  }
  return null;
}
