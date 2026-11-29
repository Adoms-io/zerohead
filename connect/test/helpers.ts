import { exports } from "cloudflare:workers";
import { base64UrlEncode, sha256Base64Url } from "../src/crypto/encoding.js";

export const BASE_URL = "https://connect.test";

export async function generateP256PublicKey(): Promise<{
  raw: Uint8Array;
  base64url: string;
  hash: string;
}> {
  const kp = (await crypto.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    true,
    ["deriveBits"],
  )) as CryptoKeyPair;
  const rawBuf = await crypto.subtle.exportKey("raw", kp.publicKey);
  const raw = new Uint8Array(rawBuf);
  return {
    raw,
    base64url: base64UrlEncode(raw),
    hash: await sha256Base64Url(raw),
  };
}

export function extractSessionCookie(headers: Headers): string {
  const getSetCookie = (headers as Headers & { getSetCookie?: () => string[] }).getSetCookie;
  const cookies = typeof getSetCookie === "function" ? getSetCookie.call(headers) : [];
  const rawList =
    cookies.length > 0
      ? cookies
      : headers.get("set-cookie")
        ? [headers.get("set-cookie")!]
        : [];
  const pairs: string[] = [];
  for (const raw of rawList) {
    const firstPart = raw.split(";")[0]?.trim();
    if (firstPart) pairs.push(firstPart);
  }
  return pairs.join("; ");
}

export async function apiFetch(
  path: string,
  init: RequestInit = {},
): Promise<Response> {
  return exports.default.fetch(new Request(`${BASE_URL}${path}`, init));
}

export async function signUpUser(
  email: string,
  password = "Password1234!",
  name = "Test User",
): Promise<{
  user: { id: string; email: string; name: string };
  cookie: string;
  bearerToken: string;
}> {
  const res = await apiFetch("/api/auth/sign-up/email", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ email, password, name }),
  });
  if (!res.ok) {
    throw new Error(`Sign-up failed (${res.status}): ${await res.text()}`);
  }
  const body = (await res.json()) as {
    token: string;
    user: { id: string; email: string; name: string };
  };
  const cookie = extractSessionCookie(res.headers);
  const bearerToken = res.headers.get("set-auth-token") ?? body.token;
  return { user: body.user, cookie, bearerToken };
}

export interface TestWebSocket {
  ws: WebSocket;
  nextMessage(timeoutMs?: number): Promise<string | Uint8Array>;
  waitForClose(timeoutMs?: number): Promise<{ code: number; reason: string }>;
  close(code?: number, reason?: string): void;
}

export async function connectTestWebSocket(
  path: string,
  headers: Record<string, string> = {},
): Promise<{ status: number; socket: TestWebSocket | null; response: Response }> {
  const res = await apiFetch(path, {
    headers: {
      Upgrade: "websocket",
      ...headers,
    },
  });

  if (res.status !== 101 || !res.webSocket) {
    return { status: res.status, socket: null, response: res };
  }

  const ws = res.webSocket;
  const rawQueue: Array<unknown> = [];
  const messageWaiters: Array<(msg: unknown) => void> = [];
  let closedEvent: { code: number; reason: string } | null = null;
  const closeWaiters: Array<(ev: { code: number; reason: string }) => void> = [];

  async function normalizeMessage(raw: unknown): Promise<string | Uint8Array> {
    if (typeof raw === "string") {
      return raw;
    }
    if (raw instanceof ArrayBuffer) {
      return new Uint8Array(raw);
    }
    if (ArrayBuffer.isView(raw)) {
      return new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
    }
    if (raw instanceof Blob) {
      return new Uint8Array(await raw.arrayBuffer());
    }
    throw new Error(`Unexpected WebSocket message type: ${typeof raw}`);
  }

  ws.addEventListener("message", (event) => {
    const waiter = messageWaiters.shift();
    if (waiter) {
      waiter(event.data);
    } else {
      rawQueue.push(event.data);
    }
  });

  ws.addEventListener("close", (event) => {
    closedEvent = { code: event.code, reason: event.reason };
    while (closeWaiters.length > 0) {
      const waiter = closeWaiters.shift()!;
      waiter(closedEvent);
    }
  });

  ws.accept();

  const socket: TestWebSocket = {
    ws,
    async nextMessage(timeoutMs = 3000) {
      if (rawQueue.length > 0) {
        return normalizeMessage(rawQueue.shift());
      }
      const raw = await new Promise<unknown>((resolve, reject) => {
        const timer = setTimeout(() => {
          const idx = messageWaiters.indexOf(onMsg);
          if (idx >= 0) messageWaiters.splice(idx, 1);
          reject(new Error(`Timed out waiting for WebSocket message (${timeoutMs}ms)`));
        }, timeoutMs);
        const onMsg = (msg: unknown) => {
          clearTimeout(timer);
          resolve(msg);
        };
        messageWaiters.push(onMsg);
      });
      return normalizeMessage(raw);
    },
    waitForClose(timeoutMs = 3000) {
      if (closedEvent) {
        return Promise.resolve(closedEvent);
      }
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          const idx = closeWaiters.indexOf(onClose);
          if (idx >= 0) closeWaiters.splice(idx, 1);
          reject(new Error(`Timed out waiting for WebSocket close (${timeoutMs}ms)`));
        }, timeoutMs);
        const onClose = (ev: { code: number; reason: string }) => {
          clearTimeout(timer);
          resolve(ev);
        };
        closeWaiters.push(onClose);
      });
    },
    close(code = 1000, reason = "") {
      try {
        ws.close(code, reason);
      } catch {
        // Ignore if already closed.
      }
    },
  };

  return { status: res.status, socket, response: res };
}
