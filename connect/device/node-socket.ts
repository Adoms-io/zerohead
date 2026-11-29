import { createHash, randomBytes } from "node:crypto";
import http from "node:http";
import https from "node:https";
import type { SocketHandlers, SocketOpener } from "./socket.js";

const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB9DC85B11";

/**
 * WebSocket client for Node. The device library does not import this module:
 * workers tests must not bundle `node:http`. The interop harness imports it.
 */
export const nodeSocketOpener: SocketOpener = {
  open(url, headers, handlers) {
    return connectNodeSocket(url, headers, handlers);
  },
};

function connectNodeSocket(
  rawUrl: string,
  headers: Record<string, string>,
  handlers: SocketHandlers,
): { send(data: Uint8Array): void; sendText(text: string): void; close(code: number, reason: string): void } {
  const url = new URL(rawUrl);
  const key = randomBytes(16).toString("base64");
  const transport = url.protocol === "wss:" ? https : http;
  const queued: Array<{ binary?: Uint8Array; text?: string; close?: { code: number; reason: string } }> = [];
  let opened = false;
  let socket: import("node:net").Socket | null = null;
  let buffer = Buffer.alloc(0);
  let closed = false;

  const fail = () => {
    if (closed) return;
    closed = true;
    handlers.onError();
    handlers.onClose(1006, "abnormal");
  };

  const sendFrame = (opcode: number, payload: Uint8Array) => {
    if (!socket) return;
    socket.write(encodeClientFrame(opcode, payload));
  };

  const flush = () => {
    for (const item of queued) {
      if (item.close) sendFrame(0x8, closePayload(item.close.code, item.close.reason));
      else if (item.text !== undefined) sendFrame(0x1, Buffer.from(item.text));
      else if (item.binary) sendFrame(0x2, item.binary);
    }
    queued.length = 0;
  };

  const request = transport.request({
    protocol: url.protocol === "wss:" ? "https:" : "http:",
    hostname: url.hostname,
    port: url.port,
    path: `${url.pathname}${url.search}`,
    headers: {
      Connection: "Upgrade",
      Upgrade: "websocket",
      "Sec-WebSocket-Version": "13",
      "Sec-WebSocket-Key": key,
      ...headers,
    },
  });
  request.on("upgrade", (response, upgraded, head) => {
    const accept = response.headers["sec-websocket-accept"];
    const expected = createHash("sha1").update(key + WS_GUID).digest("base64");
    if (accept !== expected) {
      upgraded.destroy();
      fail();
      return;
    }
    socket = upgraded;
    opened = true;
    buffer = head.length > 0 ? Buffer.from(head) : Buffer.alloc(0);
    flush();
    handlers.onOpen();
    upgraded.on("data", (chunk: Buffer) => {
      buffer = buffer.length === 0 ? chunk : Buffer.concat([buffer, chunk]);
      buffer = consumeFrames(buffer, handlers, (opcode, payload) => {
        if (opcode === 0x9) sendFrame(0xa, payload);
      });
    });
    upgraded.on("close", () => {
      if (!closed) {
        closed = true;
        handlers.onClose(1006, "abnormal");
      }
    });
    upgraded.on("error", () => fail());
  });
  request.on("error", () => fail());
  request.end();

  return {
    send(data) {
      if (!opened) queued.push({ binary: data });
      else sendFrame(0x2, data);
    },
    sendText(text) {
      if (!opened) queued.push({ text });
      else sendFrame(0x1, Buffer.from(text));
    },
    close(code, reason) {
      if (closed) return;
      if (!opened) queued.push({ close: { code, reason } });
      else {
        closed = true;
        sendFrame(0x8, closePayload(code, reason));
        socket?.end();
      }
    },
  };
}

function closePayload(code: number, reason: string): Uint8Array {
  const reasonBytes = Buffer.from(reason);
  const out = Buffer.alloc(2 + reasonBytes.length);
  out.writeUInt16BE(code, 0);
  reasonBytes.copy(out, 2);
  return out;
}

function encodeClientFrame(opcode: number, payload: Uint8Array): Buffer {
  const mask = randomBytes(4);
  const length = payload.byteLength;
  let header: Buffer;
  if (length < 126) header = Buffer.alloc(2);
  else if (length < 65536) {
    header = Buffer.alloc(4);
    header.writeUInt16BE(length, 2);
  } else {
    header = Buffer.alloc(10);
    header.writeUInt32BE(0, 2);
    header.writeUInt32BE(length, 6);
  }
  header[0] = 0x80 | opcode;
  header[1] = 0x80 | (length < 126 ? length : length < 65536 ? 126 : 127);
  const masked = Buffer.alloc(length);
  for (let i = 0; i < length; i++) masked[i] = payload[i]! ^ mask[i % 4]!;
  return Buffer.concat([header, mask, masked]);
}

function consumeFrames(
  buffer: Buffer,
  handlers: SocketHandlers,
  onPing: (opcode: number, payload: Uint8Array) => void,
): Buffer {
  let rest = buffer;
  while (rest.length >= 2) {
    const opcode = rest[0]! & 0x0f;
    const masked = (rest[1]! & 0x80) !== 0;
    let length = rest[1]! & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (rest.length < 4) return rest;
      length = rest.readUInt16BE(2);
      offset = 4;
    } else if (length === 127) {
      if (rest.length < 10) return rest;
      const hi = rest.readUInt32BE(2);
      const lo = rest.readUInt32BE(6);
      if (hi !== 0) {
        handlers.onClose(1009, "message_too_big");
        return Buffer.alloc(0);
      }
      length = lo;
      offset = 10;
    }
    const maskLength = masked ? 4 : 0;
    if (rest.length < offset + maskLength + length) return rest;
    const mask = masked ? rest.subarray(offset, offset + 4) : null;
    offset += maskLength;
    const payload = Buffer.from(rest.subarray(offset, offset + length));
    if (mask) {
      for (let i = 0; i < payload.length; i++) payload[i] = payload[i]! ^ mask[i % 4]!;
    }
    rest = rest.subarray(offset + length);
    if (opcode === 0x1) handlers.onText(payload.toString("utf8"));
    else if (opcode === 0x2) handlers.onBinary(payload);
    else if (opcode === 0x8) {
      const code = payload.length >= 2 ? payload.readUInt16BE(0) : 1005;
      const reason = payload.length > 2 ? payload.subarray(2).toString("utf8") : "";
      handlers.onClose(code, reason);
    } else if (opcode === 0x9) onPing(opcode, payload);
    else if (opcode === 0xa) {
      // pong
    } else if (opcode === 0x0) {
      handlers.onBinary(payload);
    }
  }
  return rest;
}
