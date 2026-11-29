import {
  base64UrlDecode,
  base64UrlEncode,
  toArrayBuffer,
  utf8Encode,
} from "./encoding.js";
import { jwkToRawUncompressedP256 } from "./p256.js";

export const VAPID_DEFAULT_TTL_SECONDS = 12 * 3600;
export const VAPID_MAX_TTL_SECONDS = 24 * 3600;

export interface VapidPrivateJwk {
  kty: "EC";
  crv: "P-256";
  x: string;
  y: string;
  d: string;
}

export function parseVapidPrivateJwk(rawJson: string): VapidPrivateJwk {
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    throw new Error("VAPID_PRIVATE_KEY_JWK is not valid JSON");
  }
  if (!parsed || typeof parsed !== "object") {
    throw new Error("VAPID_PRIVATE_KEY_JWK must be a JSON object");
  }
  const obj = parsed as Record<string, unknown>;
  if (
    obj["kty"] !== "EC" ||
    obj["crv"] !== "P-256" ||
    typeof obj["x"] !== "string" ||
    typeof obj["y"] !== "string" ||
    typeof obj["d"] !== "string"
  ) {
    throw new Error("VAPID_PRIVATE_KEY_JWK must be a P-256 EC private JWK with x, y, and d");
  }
  return {
    kty: "EC",
    crv: "P-256",
    x: obj["x"],
    y: obj["y"],
    d: obj["d"],
  };
}

export function getVapidPublicKeyBase64Url(vapidPrivateKeyJwkJson: string): string {
  const jwk = parseVapidPrivateJwk(vapidPrivateKeyJwkJson);
  const raw = jwkToRawUncompressedP256(jwk);
  return base64UrlEncode(raw);
}

export interface SignVapidParams {
  vapidPrivateKeyJwkJson: string;
  subject: string;
  endpoint: string;
  nowSeconds?: number;
  ttlSeconds?: number;
}

/**
 * Creates an RFC 8292 VAPID Authorization header:
 *   Authorization: vapid t=<ES256 JWT>, k=<base64url 65-byte uncompressed P-256 public key>
 */
export async function signVapidAuthorizationHeader(params: SignVapidParams): Promise<{
  authorization: string;
  jwt: string;
  publicKey: string;
}> {
  const jwk = parseVapidPrivateJwk(params.vapidPrivateKeyJwkJson);
  const publicKey = base64UrlEncode(jwkToRawUncompressedP256(jwk));

  const audience = new URL(params.endpoint).origin;
  const nowSeconds = params.nowSeconds ?? Math.floor(Date.now() / 1000);
  const ttlSeconds = Math.min(
    params.ttlSeconds ?? VAPID_DEFAULT_TTL_SECONDS,
    VAPID_MAX_TTL_SECONDS,
  );

  const header = { typ: "JWT", alg: "ES256" };
  const payload = {
    aud: audience,
    exp: nowSeconds + ttlSeconds,
    sub: params.subject,
  };

  const headerB64 = base64UrlEncode(utf8Encode(JSON.stringify(header)));
  const payloadB64 = base64UrlEncode(utf8Encode(JSON.stringify(payload)));
  const signingInput = `${headerB64}.${payloadB64}`;

  const cryptoKey = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign"],
  );

  const sigBuf = await crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    cryptoKey,
    toArrayBuffer(utf8Encode(signingInput)),
  );
  const sig = new Uint8Array(sigBuf);
  if (sig.byteLength !== 64) {
    throw new Error(`Unexpected VAPID ES256 signature length: ${sig.byteLength}`);
  }

  const jwt = `${signingInput}.${base64UrlEncode(sig)}`;
  return {
    authorization: `vapid t=${jwt}, k=${publicKey}`,
    jwt,
    publicKey,
  };
}

export interface VerifiedVapidHeader {
  audience: string;
  exp: number;
  sub: string;
  publicKey: string;
}

/**
 * Verifies an RFC 8292 `Authorization: vapid t=<jwt>, k=<key>` header using WebCrypto.
 */
export async function verifyVapidAuthorizationHeader(
  headerValue: string,
  expectedAudience: string,
  nowSeconds = Math.floor(Date.now() / 1000),
): Promise<VerifiedVapidHeader> {
  const match = /^vapid\s+t=([A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+),\s*k=([A-Za-z0-9_-]+)$/.exec(
    headerValue.trim(),
  );
  if (!match) {
    throw new Error("Invalid RFC 8292 vapid Authorization header format");
  }
  const [, jwt, publicKeyB64] = match as unknown as [string, string, string];
  const rawPub = base64UrlDecode(publicKeyB64);
  if (rawPub.byteLength !== 65 || rawPub[0] !== 0x04) {
    throw new Error("VAPID k parameter must be a 65-byte uncompressed P-256 public key");
  }

  const [headerB64, payloadB64, sigB64] = jwt.split(".") as [string, string, string];
  const header = JSON.parse(new TextDecoder().decode(base64UrlDecode(headerB64))) as Record<
    string,
    unknown
  >;
  const payload = JSON.parse(new TextDecoder().decode(base64UrlDecode(payloadB64))) as Record<
    string,
    unknown
  >;
  const signature = base64UrlDecode(sigB64);

  if (header["typ"] !== "JWT" || header["alg"] !== "ES256") {
    throw new Error("VAPID JWT header must have typ=JWT and alg=ES256");
  }

  const pubKey = await crypto.subtle.importKey(
    "raw",
    toArrayBuffer(rawPub),
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["verify"],
  );
  const valid = await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    pubKey,
    toArrayBuffer(signature),
    toArrayBuffer(utf8Encode(`${headerB64}.${payloadB64}`)),
  );
  if (!valid) {
    throw new Error("VAPID JWT ES256 signature verification failed");
  }

  if (payload["aud"] !== expectedAudience) {
    throw new Error(`VAPID aud mismatch: expected ${expectedAudience}, got ${String(payload["aud"])}`);
  }
  if (typeof payload["exp"] !== "number" || payload["exp"] <= nowSeconds) {
    throw new Error("VAPID JWT is expired");
  }
  if (payload["exp"] - nowSeconds > VAPID_MAX_TTL_SECONDS + 60) {
    throw new Error("VAPID JWT exp exceeds RFC 8292 24h limit");
  }
  if (typeof payload["sub"] !== "string" || payload["sub"].length === 0) {
    throw new Error("VAPID JWT missing sub");
  }

  return {
    audience: payload["aud"],
    exp: payload["exp"],
    sub: payload["sub"],
    publicKey: publicKeyB64,
  };
}
