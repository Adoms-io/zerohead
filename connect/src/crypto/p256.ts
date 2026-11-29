import { ConnectError } from "../errors.js";
import {
  base64UrlDecode,
  base64UrlEncode,
  sha256Base64Url,
  toArrayBuffer,
} from "./encoding.js";

export const P256_UNCOMPRESSED_LENGTH = 65;
export const P256_UNCOMPRESSED_PREFIX = 0x04;

export interface ValidatedP256PublicKey {
  raw: Uint8Array;
  normalized: string;
  hash: string;
}

/**
 * Validates that a base64url string encodes a valid 65-byte uncompressed
 * NIST P-256 (SEC1: 0x04 || X || Y) public key on the curve.
 */
export async function validateP256PublicKey(
  base64UrlKey: string,
): Promise<ValidatedP256PublicKey> {
  let raw: Uint8Array;
  try {
    raw = base64UrlDecode(base64UrlKey);
  } catch {
    throw new ConnectError(
      400,
      "invalid_public_key",
      "public_key must be a valid base64url-encoded 65-byte uncompressed P-256 public key",
    );
  }

  if (
    raw.byteLength !== P256_UNCOMPRESSED_LENGTH ||
    raw[0] !== P256_UNCOMPRESSED_PREFIX
  ) {
    throw new ConnectError(
      400,
      "invalid_public_key",
      "public_key must be a 65-byte uncompressed P-256 point starting with 0x04",
    );
  }

  try {
    await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(raw),
      { name: "ECDH", namedCurve: "P-256" },
      true,
      [],
    );
  } catch {
    throw new ConnectError(
      400,
      "invalid_public_key",
      "public_key is not a valid point on the NIST P-256 curve",
    );
  }

  return {
    raw,
    normalized: base64UrlEncode(raw),
    hash: await sha256Base64Url(raw),
  };
}

/**
 * Converts a P-256 JWK (public or private) into its 65-byte uncompressed SEC1 form.
 */
export function jwkToRawUncompressedP256(jwk: JsonWebKey): Uint8Array {
  if (jwk.kty !== "EC" || jwk.crv !== "P-256" || !jwk.x || !jwk.y) {
    throw new Error("Expected a P-256 EC JWK with x and y coordinates");
  }
  const x = base64UrlDecode(jwk.x);
  const y = base64UrlDecode(jwk.y);
  if (x.byteLength !== 32 || y.byteLength !== 32) {
    throw new Error("P-256 JWK coordinates must each be 32 bytes");
  }
  const out = new Uint8Array(P256_UNCOMPRESSED_LENGTH);
  out[0] = P256_UNCOMPRESSED_PREFIX;
  out.set(x, 1);
  out.set(y, 33);
  return out;
}
