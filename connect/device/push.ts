import { concat, toArrayBuffer, utf8Encode, wipe } from "./bytes.js";

const WEBPUSH_INFO_PREFIX = utf8Encode("WebPush: info");
const CEK_INFO = utf8Encode("Content-Encoding: aes128gcm\0");
const NONCE_INFO = utf8Encode("Content-Encoding: nonce\0");

export interface PushDecryptKey {
  /** Subscriber ECDH private key. Production keys are non-extractable. */
  privateKey: CryptoKey;
  /** Subscriber uncompressed P-256 public key (65 bytes). */
  publicKey: Uint8Array;
  /** 16-byte `auth` secret. */
  auth: Uint8Array;
}

/**
 * Decrypts an RFC 8291 aes128gcm Web Push body with WebCrypto (ECDH, HKDF, AES-128-GCM).
 * The application-server public key is the record keyid. The push service never sees this.
 */
export async function decryptWebPush(
  body: Uint8Array,
  keys: PushDecryptKey,
): Promise<Uint8Array> {
  if (keys.auth.byteLength !== 16) throw new Error("push auth secret must be 16 bytes");
  if (body.byteLength < 21 + 65 + 16) throw new Error("push body is too short");
  const salt = body.subarray(0, 16);
  const recordSize = new DataView(body.buffer, body.byteOffset + 16, 4).getUint32(0, false);
  const idLen = body[20]!;
  if (idLen !== 65 || body.byteLength < 21 + idLen) throw new Error("push keyid is invalid");
  const asPublic = body.subarray(21, 21 + idLen);
  if (asPublic[0] !== 0x04) throw new Error("push keyid is not an uncompressed P-256 key");
  const records = body.subarray(21 + idLen);
  if (recordSize < 18 || records.byteLength === 0) throw new Error("push record is invalid");

  const ikm = await deriveWebPushIkm(keys, asPublic);
  try {
    const keying = await crypto.subtle.importKey("raw", toArrayBuffer(ikm), "HKDF", false, [
      "deriveBits",
    ]);
    const cekBits = new Uint8Array(
      await crypto.subtle.deriveBits(
        { name: "HKDF", hash: "SHA-256", salt: toArrayBuffer(salt), info: toArrayBuffer(CEK_INFO) },
        keying,
        128,
      ),
    );
    const nonceBits = new Uint8Array(
      await crypto.subtle.deriveBits(
        {
          name: "HKDF",
          hash: "SHA-256",
          salt: toArrayBuffer(salt),
          info: toArrayBuffer(NONCE_INFO),
        },
        keying,
        96,
      ),
    );
    const aesKey = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(cekBits),
      { name: "AES-GCM" },
      false,
      ["decrypt"],
    );
    wipe(cekBits);
    try {
      return await decryptRecords(records, recordSize, aesKey, nonceBits);
    } finally {
      wipe(nonceBits);
    }
  } finally {
    wipe(ikm);
  }
}

async function deriveWebPushIkm(keys: PushDecryptKey, asPublic: Uint8Array): Promise<Uint8Array> {
  const asKey = await crypto.subtle.importKey(
    "raw",
    toArrayBuffer(asPublic),
    { name: "ECDH", namedCurve: "P-256" },
    false,
    [],
  );
  const shared = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "ECDH", public: asKey },
      keys.privateKey,
      256,
    ),
  );
  try {
    const info = concat([WEBPUSH_INFO_PREFIX, new Uint8Array([0]), keys.publicKey, asPublic]);
    const hkdfKey = await crypto.subtle.importKey("raw", toArrayBuffer(shared), "HKDF", false, [
      "deriveBits",
    ]);
    return new Uint8Array(
      await crypto.subtle.deriveBits(
        {
          name: "HKDF",
          hash: "SHA-256",
          salt: toArrayBuffer(keys.auth),
          info: toArrayBuffer(info),
        },
        hkdfKey,
        256,
      ),
    );
  } finally {
    wipe(shared);
  }
}

async function decryptRecords(
  records: Uint8Array,
  recordSize: number,
  aesKey: CryptoKey,
  nonceBase: Uint8Array,
): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  let offset = 0;
  let index = 0;
  while (offset < records.byteLength) {
    const remaining = records.byteLength - offset;
    const size = Math.min(recordSize, remaining);
    const isLast = offset + size === records.byteLength;
    if (!isLast && size !== recordSize) throw new Error("push record is truncated");
    if (size < 16) throw new Error("push record is too short");
    const nonce = new Uint8Array(nonceBase);
    const seq = u64be12(BigInt(index));
    for (let i = 0; i < 12; i++) nonce[i] = nonce[i]! ^ seq[i]!;
    const plain = new Uint8Array(
      await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: toArrayBuffer(nonce), tagLength: 128 },
        aesKey,
        toArrayBuffer(records.subarray(offset, offset + size)),
      ),
    );
    parts.push(unpad(plain, isLast));
    offset += size;
    index += 1;
  }
  return concat(parts);
}

function unpad(plain: Uint8Array, isLast: boolean): Uint8Array {
  let i = plain.byteLength - 1;
  while (i >= 0 && plain[i] === 0) i -= 1;
  if (i < 0) throw new Error("push padding is invalid");
  const delimiter = plain[i]!;
  if (isLast ? delimiter !== 2 : delimiter !== 1) throw new Error("push padding is invalid");
  return plain.subarray(0, i);
}

function u64be12(value: bigint): Uint8Array {
  const out = new Uint8Array(12);
  new DataView(out.buffer).setBigUint64(4, value, false);
  return out;
}
