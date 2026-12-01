const BASE64URL_RE = /^[A-Za-z0-9_-]*$/;
const HEX_RE = /^[0-9a-fA-F]*$/;

const textEncoder = new TextEncoder();

export function utf8Encode(value: string): Uint8Array {
  return textEncoder.encode(value);
}

export function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

export function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const chunk = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...chunk);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function base64UrlDecode(input: string): Uint8Array {
  if (typeof input !== "string" || input.length === 0 || !BASE64URL_RE.test(input)) {
    throw new Error("Invalid base64url string");
  }
  const mod = input.length % 4;
  if (mod === 1) {
    throw new Error("Invalid base64url length");
  }
  const padded =
    input.replace(/-/g, "+").replace(/_/g, "/") +
    (mod === 2 ? "==" : mod === 3 ? "=" : "");
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

export function hexEncode(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

export function hexDecode(input: string): Uint8Array {
  if (typeof input !== "string" || input.length % 2 !== 0 || !HEX_RE.test(input)) {
    throw new Error("Invalid hex string");
  }
  const out = new Uint8Array(input.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = Number.parseInt(input.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export async function sha256(data: Uint8Array): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest("SHA-256", toArrayBuffer(data));
  return new Uint8Array(digest);
}

export async function sha256Hex(data: Uint8Array | string): Promise<string> {
  const bytes = typeof data === "string" ? utf8Encode(data) : data;
  return hexEncode(await sha256(bytes));
}

export async function sha256Base64Url(data: Uint8Array): Promise<string> {
  return base64UrlEncode(await sha256(data));
}

export function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.byteLength !== b.byteLength) {
    return false;
  }
  const subtle = crypto.subtle as SubtleCrypto & {
    timingSafeEqual?: (a: BufferSource, b: BufferSource) => boolean;
  };
  if (typeof subtle.timingSafeEqual === "function") {
    return subtle.timingSafeEqual(toArrayBuffer(a), toArrayBuffer(b));
  }
  let diff = 0;
  for (let i = 0; i < a.byteLength; i++) {
    diff |= a[i]! ^ b[i]!;
  }
  return diff === 0;
}

export function generateRandomToken(prefix: string, byteLength = 32): string {
  const bytes = new Uint8Array(byteLength);
  crypto.getRandomValues(bytes);
  return `${prefix}${base64UrlEncode(bytes)}`;
}

/**
 * HMAC-SHA-256 of `message` under `secret`, in hex. Keyed hashes are for values that are not
 * long enough to survive a bare hash if the database leaks: a pairing code, an address.
 */
export async function hmacSha256Hex(secret: string, message: string): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    toArrayBuffer(utf8Encode(secret)),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const mac = await crypto.subtle.sign("HMAC", key, toArrayBuffer(utf8Encode(message)));
  return hexEncode(new Uint8Array(mac));
}
