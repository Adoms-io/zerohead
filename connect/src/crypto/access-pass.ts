import {
  base64UrlDecode,
  base64UrlEncode,
  toArrayBuffer,
  utf8Encode,
} from "./encoding.js";

export const ACCESS_PASS_TYP = "zerohead-access-pass+jwt";
export const ACCESS_PASS_ALG = "ES256";
export const ACCESS_PASS_SCOPE = "computer:connect";
export const ACCESS_PASS_TTL_SECONDS = 60;
export const ACCESS_PASS_MAX_LIFETIME_SECONDS = 300;

export interface AccessPassPublicJwk {
  kty: "EC";
  crv: "P-256";
  alg: "ES256";
  use: "sig";
  kid: string;
  x: string;
  y: string;
}

export interface AccessPassPrivateJwk extends AccessPassPublicJwk {
  d: string;
}

export interface JwksDocument {
  keys: AccessPassPublicJwk[];
}

export interface AccessPassClaims {
  iss: string;
  aud: string;
  sub: string;
  device_id: string;
  device_pub_hash: string;
  scope: typeof ACCESS_PASS_SCOPE;
  jti: string;
  iat: number;
  exp: number;
}

export interface SignAccessPassParams {
  privateKeyJwkJson: string;
  issuer: string;
  computerId: string;
  userId: string;
  deviceId: string;
  devicePubHash: string;
  nowSeconds?: number;
  ttlSeconds?: number;
}

export interface VerifyAccessPassOptions {
  expectedIssuer: string;
  expectedComputerId: string;
  expectedUserId: string;
  expectedDeviceId: string;
  expectedDevicePubHash: string;
  nowSeconds?: number;
  clockSkewSeconds?: number;
}

export class AccessPassVerificationError extends Error {
  public readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = "AccessPassVerificationError";
    this.code = code;
  }
}

export function parseAccessPassPrivateJwk(rawJson: string): AccessPassPrivateJwk {
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    throw new Error("ACCESS_PASS_PRIVATE_KEY_JWK is not valid JSON");
  }
  if (!parsed || typeof parsed !== "object") {
    throw new Error("ACCESS_PASS_PRIVATE_KEY_JWK must be a JSON object");
  }
  const obj = parsed as Record<string, unknown>;
  if (
    obj["kty"] !== "EC" ||
    obj["crv"] !== "P-256" ||
    typeof obj["kid"] !== "string" ||
    obj["kid"].length === 0 ||
    typeof obj["x"] !== "string" ||
    typeof obj["y"] !== "string" ||
    typeof obj["d"] !== "string"
  ) {
    throw new Error(
      "ACCESS_PASS_PRIVATE_KEY_JWK must be a P-256 EC private JWK with kid, x, y, and d",
    );
  }

  return {
    kty: "EC",
    crv: "P-256",
    alg: "ES256",
    use: "sig",
    kid: obj["kid"],
    x: obj["x"],
    y: obj["y"],
    d: obj["d"],
  };
}

export function extractPublicJwk(priv: AccessPassPrivateJwk): AccessPassPublicJwk {
  return {
    kty: "EC",
    crv: "P-256",
    alg: "ES256",
    use: "sig",
    kid: priv.kid,
    x: priv.x,
    y: priv.y,
  };
}

export function buildJwks(
  primaryPrivateJwkJson: string,
  extraPublicJwksJson?: string,
): JwksDocument {
  const primary = extractPublicJwk(parseAccessPassPrivateJwk(primaryPrivateJwkJson));
  const keys: AccessPassPublicJwk[] = [primary];

  if (extraPublicJwksJson && extraPublicJwksJson.trim().length > 0) {
    const extra = JSON.parse(extraPublicJwksJson) as unknown;
    if (!Array.isArray(extra)) {
      throw new Error("ACCESS_PASS_EXTRA_PUBLIC_JWKS must be a JSON array");
    }
    for (const item of extra) {
      if (!item || typeof item !== "object") continue;
      const obj = item as Record<string, unknown>;
      if (
        obj["kty"] === "EC" &&
        obj["crv"] === "P-256" &&
        typeof obj["kid"] === "string" &&
        typeof obj["x"] === "string" &&
        typeof obj["y"] === "string" &&
        obj["kid"] !== primary.kid
      ) {
        keys.push({
          kty: "EC",
          crv: "P-256",
          alg: "ES256",
          use: "sig",
          kid: obj["kid"],
          x: obj["x"],
          y: obj["y"],
        });
      }
    }
  }

  return { keys };
}

export async function signAccessPass(params: SignAccessPassParams): Promise<{
  token: string;
  expiresAt: number;
  claims: AccessPassClaims;
}> {
  const priv = parseAccessPassPrivateJwk(params.privateKeyJwkJson);
  const nowSeconds = params.nowSeconds ?? Math.floor(Date.now() / 1000);
  const ttlSeconds = params.ttlSeconds ?? ACCESS_PASS_TTL_SECONDS;

  const header = {
    alg: ACCESS_PASS_ALG,
    typ: ACCESS_PASS_TYP,
    kid: priv.kid,
  };

  const claims: AccessPassClaims = {
    iss: params.issuer,
    aud: params.computerId,
    sub: params.userId,
    device_id: params.deviceId,
    device_pub_hash: params.devicePubHash,
    scope: ACCESS_PASS_SCOPE,
    jti: crypto.randomUUID(),
    iat: nowSeconds,
    exp: nowSeconds + ttlSeconds,
  };

  const headerB64 = base64UrlEncode(utf8Encode(JSON.stringify(header)));
  const payloadB64 = base64UrlEncode(utf8Encode(JSON.stringify(claims)));
  const signingInput = `${headerB64}.${payloadB64}`;

  const cryptoKey = await crypto.subtle.importKey(
    "jwk",
    priv,
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign"],
  );

  const signatureBuf = await crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    cryptoKey,
    toArrayBuffer(utf8Encode(signingInput)),
  );
  const signature = new Uint8Array(signatureBuf);
  if (signature.byteLength !== 64) {
    throw new Error(`Unexpected ES256 signature length: ${signature.byteLength}`);
  }

  const token = `${signingInput}.${base64UrlEncode(signature)}`;
  return {
    token,
    expiresAt: claims.exp * 1000,
    claims,
  };
}

/**
 * Reference offline verifier matching PROTOCOL.md.
 * Rejects opaque tokens, browser session JWTs, expired tokens, wrong audiences,
 * wrong issuers, wrong `typ`, unknown `kid`, and invalid signatures.
 */
export async function verifyAccessPassOffline(
  token: string,
  jwks: JwksDocument,
  options: VerifyAccessPassOptions,
): Promise<AccessPassClaims> {
  if (!options || typeof options !== "object") {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "Verification options with all expected identity bindings are required",
    );
  }
  if (typeof options.expectedIssuer !== "string" || options.expectedIssuer.length === 0) {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "expectedIssuer is required",
    );
  }
  if (
    typeof options.expectedComputerId !== "string" ||
    options.expectedComputerId.length === 0
  ) {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "expectedComputerId is required",
    );
  }
  if (typeof options.expectedUserId !== "string" || options.expectedUserId.length === 0) {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "expectedUserId is required",
    );
  }
  if (typeof options.expectedDeviceId !== "string" || options.expectedDeviceId.length === 0) {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "expectedDeviceId is required",
    );
  }
  if (
    typeof options.expectedDevicePubHash !== "string" ||
    options.expectedDevicePubHash.length !== 43
  ) {
    throw new AccessPassVerificationError(
      "missing_expected_binding",
      "expectedDevicePubHash must be a 43-character base64url SHA-256 hash",
    );
  }

  if (typeof token !== "string" || token.length === 0) {
    throw new AccessPassVerificationError("malformed_token", "Token must be a non-empty string");
  }

  const parts = token.split(".");
  if (parts.length !== 3) {
    throw new AccessPassVerificationError(
      "malformed_token",
      "Token must be a compact JWS with 3 segments",
    );
  }

  const [headerB64, payloadB64, signatureB64] = parts as [string, string, string];
  let header: Record<string, unknown>;
  let payload: Record<string, unknown>;
  let signature: Uint8Array;

  try {
    header = JSON.parse(new TextDecoder().decode(base64UrlDecode(headerB64))) as Record<
      string,
      unknown
    >;
    payload = JSON.parse(new TextDecoder().decode(base64UrlDecode(payloadB64))) as Record<
      string,
      unknown
    >;
    signature = base64UrlDecode(signatureB64);
  } catch {
    throw new AccessPassVerificationError("malformed_token", "Failed to decode JWS segments");
  }

  if (header["alg"] !== ACCESS_PASS_ALG) {
    throw new AccessPassVerificationError(
      "invalid_algorithm",
      `Expected alg=${ACCESS_PASS_ALG}`,
    );
  }
  if (header["typ"] !== ACCESS_PASS_TYP) {
    throw new AccessPassVerificationError(
      "invalid_token_type",
      `Expected typ=${ACCESS_PASS_TYP}`,
    );
  }
  if (typeof header["kid"] !== "string" || header["kid"].length === 0) {
    throw new AccessPassVerificationError("missing_kid", "Protected header must contain kid");
  }
  if (signature.byteLength !== 64) {
    throw new AccessPassVerificationError(
      "invalid_signature",
      "ES256 signature must be 64 bytes",
    );
  }

  const matchingKey = jwks.keys.find(
    (k) =>
      k.kid === header["kid"] &&
      k.kty === "EC" &&
      k.crv === "P-256" &&
      (k.use === undefined || k.use === "sig") &&
      (k.alg === undefined || k.alg === ACCESS_PASS_ALG),
  );
  if (!matchingKey) {
    throw new AccessPassVerificationError(
      "unknown_key",
      `No matching ES256 key found in JWKS for kid=${header["kid"]}`,
    );
  }

  const verifyKey = await crypto.subtle.importKey(
    "jwk",
    {
      kty: matchingKey.kty,
      crv: matchingKey.crv,
      x: matchingKey.x,
      y: matchingKey.y,
    },
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["verify"],
  );

  const signingInput = `${headerB64}.${payloadB64}`;
  const validSig = await crypto.subtle.verify(
    { name: "ECDSA", hash: "SHA-256" },
    verifyKey,
    toArrayBuffer(signature),
    toArrayBuffer(utf8Encode(signingInput)),
  );
  if (!validSig) {
    throw new AccessPassVerificationError("invalid_signature", "Signature verification failed");
  }

  if (payload["iss"] !== options.expectedIssuer) {
    throw new AccessPassVerificationError("invalid_issuer", "Token issuer does not match");
  }
  if (typeof payload["aud"] !== "string" || payload["aud"] !== options.expectedComputerId) {
    throw new AccessPassVerificationError(
      "invalid_audience",
      "Token audience does not match computer_id",
    );
  }
  if (typeof payload["sub"] !== "string" || payload["sub"].length === 0) {
    throw new AccessPassVerificationError("invalid_claims", "Missing sub claim");
  }
  if (payload["sub"] !== options.expectedUserId) {
    throw new AccessPassVerificationError("invalid_subject", "Token subject does not match");
  }
  if (typeof payload["device_id"] !== "string" || payload["device_id"].length === 0) {
    throw new AccessPassVerificationError("invalid_claims", "Missing device_id claim");
  }
  if (payload["device_id"] !== options.expectedDeviceId) {
    throw new AccessPassVerificationError("invalid_device", "Token device_id does not match");
  }
  if (
    typeof payload["device_pub_hash"] !== "string" ||
    payload["device_pub_hash"].length !== 43
  ) {
    throw new AccessPassVerificationError("invalid_claims", "Missing or invalid device_pub_hash");
  }
  if (payload["device_pub_hash"] !== options.expectedDevicePubHash) {
    throw new AccessPassVerificationError(
      "invalid_device_key",
      "Token device_pub_hash does not match",
    );
  }
  if (payload["scope"] !== ACCESS_PASS_SCOPE) {
    throw new AccessPassVerificationError(
      "invalid_scope",
      `Expected scope=${ACCESS_PASS_SCOPE}`,
    );
  }
  if (typeof payload["jti"] !== "string" || payload["jti"].length === 0) {
    throw new AccessPassVerificationError("invalid_claims", "Missing jti claim");
  }
  if (
    typeof payload["iat"] !== "number" ||
    typeof payload["exp"] !== "number" ||
    !Number.isSafeInteger(payload["iat"]) ||
    !Number.isSafeInteger(payload["exp"])
  ) {
    throw new AccessPassVerificationError(
      "invalid_claims",
      "iat and exp claims must be finite integers",
    );
  }

  const now = options.nowSeconds ?? Math.floor(Date.now() / 1000);
  const skew = options.clockSkewSeconds ?? 0;

  if (payload["exp"] <= payload["iat"]) {
    throw new AccessPassVerificationError("invalid_claims", "exp must be greater than iat");
  }
  if (payload["exp"] - payload["iat"] > ACCESS_PASS_MAX_LIFETIME_SECONDS) {
    throw new AccessPassVerificationError("invalid_claims", "Access pass lifetime too long");
  }
  if (now >= payload["exp"] + skew) {
    throw new AccessPassVerificationError("token_expired", "Access pass has expired");
  }
  if (payload["iat"] > now + skew) {
    throw new AccessPassVerificationError("token_not_yet_valid", "Access pass iat is in the future");
  }

  return {
    iss: payload["iss"],
    aud: payload["aud"],
    sub: payload["sub"],
    device_id: payload["device_id"],
    device_pub_hash: payload["device_pub_hash"],
    scope: ACCESS_PASS_SCOPE,
    jti: payload["jti"],
    iat: payload["iat"],
    exp: payload["exp"],
  };
}
