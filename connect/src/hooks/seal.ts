/**
 * Sealing one hook delivery to its computer (PROTOCOL.md §12.3). The Worker never parses the
 * body: it seals the raw bytes, the three signature headers and the arrival time at once to the
 * computer's registered P-256 key with HPKE base mode, and keeps only the result.
 *
 *   sealed    = 0x01 || enc (65 bytes) || ct
 *   plaintext = header_len (u32, big-endian) || header (UTF-8 JSON) || raw body
 *   header    = {"received_at": ms, "webhook_id": s|null, "webhook_timestamp": s|null,
 *                "webhook_signature": s|null}
 *   info      = "zerohead-connect-hook-v1:" || computer_id, aad = 0x01
 */
import { Aes256Gcm, CipherSuite, DhkemP256HkdfSha256, HkdfSha256 } from "@hpke/core";
import { toArrayBuffer, utf8Encode } from "../crypto/encoding.js";

export const HOOK_SEAL_VERSION = 0x01;
/** Most body bytes a hook takes: room for the header and the seal inside one 1 MiB relay frame. */
export const HOOK_MAX_BODY_BYTES = 1_000_000;
/** Most bytes of each signature header. */
export const HOOK_MAX_HEADER_BYTES = 1024;

export interface HookHeaders {
  received_at: number;
  webhook_id: string | null;
  webhook_timestamp: string | null;
  webhook_signature: string | null;
}

const suite = new CipherSuite({
  kem: new DhkemP256HkdfSha256(),
  kdf: new HkdfSha256(),
  aead: new Aes256Gcm(),
});

export function hookInfo(computerId: string): Uint8Array {
  return utf8Encode(`zerohead-connect-hook-v1:${computerId}`);
}

export function hookPlaintext(headers: HookHeaders, body: Uint8Array): Uint8Array {
  const header = utf8Encode(JSON.stringify(headers));
  const out = new Uint8Array(4 + header.byteLength + body.byteLength);
  new DataView(out.buffer).setUint32(0, header.byteLength, false);
  out.set(header, 4);
  out.set(body, 4 + header.byteLength);
  return out;
}

/**
 * Seals one delivery. `ephemeralIkm` is for the committed test vector only: a fixed seed makes
 * the output reproducible. The service never passes it.
 */
export async function sealHook(
  computerPublicKey: Uint8Array,
  computerId: string,
  headers: HookHeaders,
  body: Uint8Array,
  ephemeralIkm?: Uint8Array,
): Promise<Uint8Array> {
  const recipientPublicKey = await suite.kem.deserializePublicKey(toArrayBuffer(computerPublicKey));
  const sender = await suite.createSenderContext({
    recipientPublicKey,
    info: toArrayBuffer(hookInfo(computerId)),
    ...(ephemeralIkm ? { ekm: toArrayBuffer(ephemeralIkm) } : {}),
  });
  const aad = new Uint8Array([HOOK_SEAL_VERSION]);
  const ct = new Uint8Array(
    await sender.seal(toArrayBuffer(hookPlaintext(headers, body)), toArrayBuffer(aad)),
  );
  const enc = new Uint8Array(sender.enc);
  const out = new Uint8Array(1 + enc.byteLength + ct.byteLength);
  out[0] = HOOK_SEAL_VERSION;
  out.set(enc, 1);
  out.set(ct, 1 + enc.byteLength);
  return out;
}

/** Opens a sealed delivery: what the computer does. The service's tests use it. */
export async function openHook(
  computerKey: CryptoKeyPair,
  computerId: string,
  sealed: Uint8Array,
): Promise<{ headers: HookHeaders; body: Uint8Array }> {
  if (sealed.byteLength < 1 + 65 + 16 || sealed[0] !== HOOK_SEAL_VERSION) {
    throw new Error("not a sealed hook");
  }
  const recipient = await suite.createRecipientContext({
    recipientKey: computerKey,
    enc: toArrayBuffer(sealed.slice(1, 66)),
    info: toArrayBuffer(hookInfo(computerId)),
  });
  const pt = new Uint8Array(
    await recipient.open(toArrayBuffer(sealed.slice(66)), toArrayBuffer(sealed.slice(0, 1))),
  );
  const len = new DataView(pt.buffer, pt.byteOffset, pt.byteLength).getUint32(0, false);
  const headers = JSON.parse(new TextDecoder().decode(pt.slice(4, 4 + len))) as HookHeaders;
  return { headers, body: pt.slice(4 + len) };
}
