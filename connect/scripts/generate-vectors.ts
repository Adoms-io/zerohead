import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import {
  Aes256Gcm,
  CipherSuite,
  DhkemP256HkdfSha256,
  HkdfSha256,
} from "@hpke/core";
import {
  base64UrlEncode,
  hexDecode,
  hexEncode,
  sha256Base64Url,
  toArrayBuffer,
  utf8Encode,
} from "../src/crypto/encoding.js";

const E2EE_VERSION = 0x01;
const DIR_DEVICE_TO_COMPUTER = 0x00;
const DIR_COMPUTER_TO_DEVICE = 0x01;
const INFO_PREFIX = "zerohead-connect-e2ee-v1:";
const EXPORTER_C2D_KEY_LABEL = "zerohead-connect-e2ee-v1-c2d-key";
const EXPORTER_C2D_NONCE_LABEL = "zerohead-connect-e2ee-v1-c2d-nonce";

function u64Be(seq: bigint): Uint8Array {
  const buf = new Uint8Array(8);
  new DataView(buf.buffer).setBigUint64(0, seq, false);
  return buf;
}

function makeMessageAad(direction: number, seq: bigint): Uint8Array {
  const out = new Uint8Array(10);
  out[0] = E2EE_VERSION;
  out[1] = direction;
  out.set(u64Be(seq), 2);
  return out;
}

function xorNonce(baseNonce: Uint8Array, seq: bigint): Uint8Array {
  const out = new Uint8Array(12);
  out.set(baseNonce);
  const seqBytes = u64Be(seq);
  for (let i = 0; i < 8; i++) {
    out[4 + i] = out[4 + i]! ^ seqBytes[i]!;
  }
  return out;
}

function concat(...arrays: Uint8Array[]): Uint8Array {
  const total = arrays.reduce((sum, a) => sum + a.byteLength, 0);
  const out = new Uint8Array(total);
  let offset = 0;
  for (const a of arrays) {
    out.set(a, offset);
    offset += a.byteLength;
  }
  return out;
}

async function sealC2d(
  keyBytes: Uint8Array,
  baseNonce: Uint8Array,
  seq: bigint,
  plaintext: Uint8Array,
): Promise<{
  seq: number;
  nonce_hex: string;
  aad_hex: string;
  plaintext_utf8: string;
  plaintext_hex: string;
  ciphertext_hex: string;
  wire_frame_hex: string;
}> {
  const nonce = xorNonce(baseNonce, seq);
  const aad = makeMessageAad(DIR_COMPUTER_TO_DEVICE, seq);
  const aesKey = await crypto.subtle.importKey(
    "raw",
    toArrayBuffer(keyBytes),
    { name: "AES-GCM" },
    false,
    ["encrypt"],
  );
  const ctBuf = await crypto.subtle.encrypt(
    {
      name: "AES-GCM",
      iv: toArrayBuffer(nonce),
      additionalData: toArrayBuffer(aad),
      tagLength: 128,
    },
    aesKey,
    toArrayBuffer(plaintext),
  );
  const ciphertext = new Uint8Array(ctBuf);
  const wireFrame = concat(u64Be(seq), ciphertext);

  return {
    seq: Number(seq),
    nonce_hex: hexEncode(nonce),
    aad_hex: hexEncode(aad),
    plaintext_utf8: new TextDecoder().decode(plaintext),
    plaintext_hex: hexEncode(plaintext),
    ciphertext_hex: hexEncode(ciphertext),
    wire_frame_hex: hexEncode(wireFrame),
  };
}

async function main() {
  const suite = new CipherSuite({
    kem: new DhkemP256HkdfSha256(),
    kdf: new HkdfSha256(),
    aead: new Aes256Gcm(),
  });

  const vectorsDir = resolve(process.cwd(), "protocol/vectors");
  await mkdir(vectorsDir, { recursive: true });

  // 1. Key generation vectors (RFC 9180 DeriveKeyPair for DHKEM(P-256, HKDF-SHA256))
  const computerIkmHex =
    "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
  const deviceIkmHex =
    "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f";

  const computerKp = await suite.kem.deriveKeyPair(toArrayBuffer(hexDecode(computerIkmHex)));
  const computerSkRaw = new Uint8Array(await suite.kem.serializePrivateKey(computerKp.privateKey));
  const computerPkRaw = new Uint8Array(await suite.kem.serializePublicKey(computerKp.publicKey));

  const deviceKp = await suite.kem.deriveKeyPair(toArrayBuffer(hexDecode(deviceIkmHex)));
  const deviceSkRaw = new Uint8Array(await suite.kem.serializePrivateKey(deviceKp.privateKey));
  const devicePkRaw = new Uint8Array(await suite.kem.serializePublicKey(deviceKp.publicKey));
  const devicePkHash = await sha256Base64Url(devicePkRaw);

  const keyGenVector = {
    description:
      "RFC 9180 DHKEM(P-256, HKDF-SHA256) DeriveKeyPair vectors and public key encodings for zerohead Connect (HPKE auth mode)",
    suite: {
      kem_id: "0x0010",
      kem_name: "DHKEM(P-256, HKDF-SHA256)",
      kdf_id: "0x0001",
      kdf_name: "HKDF-SHA256",
      aead_id: "0x0002",
      aead_name: "AES-256-GCM",
      mode: "0x02",
      mode_name: "mode_auth",
    },
    computer_key: {
      ikm_hex: computerIkmHex,
      private_key_hex: hexEncode(computerSkRaw),
      public_key_hex: hexEncode(computerPkRaw),
      public_key_base64url: base64UrlEncode(computerPkRaw),
      public_key_sha256_base64url: await sha256Base64Url(computerPkRaw),
    },
    device_key: {
      ikm_hex: deviceIkmHex,
      private_key_hex: hexEncode(deviceSkRaw),
      public_key_hex: hexEncode(devicePkRaw),
      public_key_base64url: base64UrlEncode(devicePkRaw),
      public_key_sha256_base64url: devicePkHash,
    },
  };

  await writeFile(
    resolve(vectorsDir, "key-generation.json"),
    JSON.stringify(keyGenVector, null, 2) + "\n",
    "utf8",
  );

  // 2. Full HPKE Auth Mode (mode_auth = 0x02) session setup & bidirectional round-trip vector
  const computerId = "01950000-0000-7000-8000-000000000001";
  const infoStr = `${INFO_PREFIX}${computerId}`;
  const infoBytes = utf8Encode(infoStr);

  const senderCtx = await suite.createSenderContext({
    recipientPublicKey: computerKp.publicKey,
    senderKey: deviceKp,
    info: toArrayBuffer(infoBytes),
  });
  const enc = new Uint8Array(senderCtx.enc);

  const recipientCtx = await suite.createRecipientContext({
    recipientKey: computerKp.privateKey,
    enc: toArrayBuffer(enc),
    senderPublicKey: deviceKp.publicKey,
    info: toArrayBuffer(infoBytes),
  });

  // Exported computer -> device key and base nonce
  const respKeySender = new Uint8Array(
    await senderCtx.export(toArrayBuffer(utf8Encode(EXPORTER_C2D_KEY_LABEL)), 32),
  );
  const respNonceSender = new Uint8Array(
    await senderCtx.export(toArrayBuffer(utf8Encode(EXPORTER_C2D_NONCE_LABEL)), 12),
  );
  const respKeyRecipient = new Uint8Array(
    await recipientCtx.export(toArrayBuffer(utf8Encode(EXPORTER_C2D_KEY_LABEL)), 32),
  );
  const respNonceRecipient = new Uint8Array(
    await recipientCtx.export(toArrayBuffer(utf8Encode(EXPORTER_C2D_NONCE_LABEL)), 12),
  );

  if (
    hexEncode(respKeySender) !== hexEncode(respKeyRecipient) ||
    hexEncode(respNonceSender) !== hexEncode(respNonceRecipient)
  ) {
    throw new Error("Sender and recipient exported secrets diverged");
  }

  // Message 0 (Device -> Computer handshake, HPKE seq = 0)
  // Wire frame: [version: 1B (0x01)][enc: 65B][pkS: 65B][ciphertext_0]
  // AAD:        [version: 1B (0x01)][enc: 65B][pkS: 65B] (131 bytes)
  const initPlaintextJson = JSON.stringify({
    access_pass:
      "eyJhbGciOiJFUzI1NiIsInR5cCI6Inplcm9oZWFkLWFjY2Vzcy1wYXNzK2p3dCIsImtpZCI6InZlY3Rvci1rZXkifQ.eyJpc3MiOiJodHRwczovL2Nvbm5lY3QuemVyb2hlYWQuZXhhbXBsZSIsImF1ZCI6IjAxOTUwMDAwLTAwMDAtNzAwMC04MDAwLTAwMDAwMDAwMDAwMSJ9.vector-placeholder-sig",
  });
  const initPlaintextBytes = utf8Encode(initPlaintextJson);
  const initAad = concat(new Uint8Array([E2EE_VERSION]), enc, devicePkRaw);
  const initCt = new Uint8Array(
    await senderCtx.seal(toArrayBuffer(initPlaintextBytes), toArrayBuffer(initAad)),
  );
  const initWireFrame = concat(new Uint8Array([E2EE_VERSION]), enc, devicePkRaw, initCt);

  // Verify recipient opens message 0
  const openedInit = new Uint8Array(
    await recipientCtx.open(toArrayBuffer(initCt), toArrayBuffer(initAad)),
  );
  if (hexEncode(openedInit) !== hexEncode(initPlaintextBytes)) {
    throw new Error("Message 0 round-trip mismatch");
  }

  // Sanity-check: a wrong sender public key MUST fail to open message 0
  const wrongRecipientCtx = await suite.createRecipientContext({
    recipientKey: computerKp.privateKey,
    enc: toArrayBuffer(enc),
    senderPublicKey: computerKp.publicKey,
    info: toArrayBuffer(infoBytes),
  });
  let wrongSenderRejected = false;
  try {
    await wrongRecipientCtx.open(toArrayBuffer(initCt), toArrayBuffer(initAad));
  } catch {
    wrongSenderRejected = true;
  }
  if (!wrongSenderRejected) {
    throw new Error("Expected auth-mode open with wrong senderPublicKey to fail");
  }

  // Device -> Computer message 1 & message 2 (HPKE seq = 1, 2)
  const d2cPayloads = [
    JSON.stringify({ id: "1", method: "companies.list", params: {} }),
    JSON.stringify({
      id: "2",
      method: "tasks.list",
      params: { company_id: "01950000-0000-7000-8000-0000000000aa" },
    }),
  ];

  const d2cMessages = [];
  for (let i = 0; i < d2cPayloads.length; i++) {
    const seq = BigInt(i + 1);
    const pt = utf8Encode(d2cPayloads[i]!);
    const aad = makeMessageAad(DIR_DEVICE_TO_COMPUTER, seq);
    const ct = new Uint8Array(
      await senderCtx.seal(toArrayBuffer(pt), toArrayBuffer(aad)),
    );
    const opened = new Uint8Array(
      await recipientCtx.open(toArrayBuffer(ct), toArrayBuffer(aad)),
    );
    if (hexEncode(opened) !== hexEncode(pt)) {
      throw new Error(`D2C message ${seq} round-trip mismatch`);
    }
    const wireFrame = concat(u64Be(seq), ct);
    d2cMessages.push({
      seq: Number(seq),
      aad_hex: hexEncode(aad),
      plaintext_utf8: d2cPayloads[i]!,
      plaintext_hex: hexEncode(pt),
      ciphertext_hex: hexEncode(ct),
      wire_frame_hex: hexEncode(wireFrame),
    });
  }

  // Computer -> Device message 0 & message 1 (exported key, seq = 0, 1)
  const c2dPayloads = [
    JSON.stringify({ id: "1", ok: true, result: { companies: [] } }),
    JSON.stringify({
      event: "task.updated",
      company_id: "01950000-0000-7000-8000-0000000000aa",
      seq: 1,
      data: { status: "in_progress" },
    }),
  ];

  const c2dMessages = [];
  for (let i = 0; i < c2dPayloads.length; i++) {
    const seq = BigInt(i);
    c2dMessages.push(
      await sealC2d(respKeyRecipient, respNonceRecipient, seq, utf8Encode(c2dPayloads[i]!)),
    );
  }

  const sessionVector = {
    description:
      "End-to-end HPKE Auth Mode (mode_auth = 0x02) session setup, handshake (seq 0), two device->computer messages (seq 1, 2), and two computer->device messages (seq 0, 1)",
    protocol_version: E2EE_VERSION,
    suite: {
      kem_id: "0x0010",
      kdf_id: "0x0001",
      aead_id: "0x0002",
      mode: "0x02",
      mode_name: "mode_auth",
    },
    computer_id: computerId,
    info_utf8: infoStr,
    info_hex: hexEncode(infoBytes),
    computer_private_key_hex: hexEncode(computerSkRaw),
    computer_public_key_hex: hexEncode(computerPkRaw),
    computer_public_key_base64url: base64UrlEncode(computerPkRaw),
    device_private_key_hex: hexEncode(deviceSkRaw),
    device_public_key_hex: hexEncode(devicePkRaw),
    device_public_key_base64url: base64UrlEncode(devicePkRaw),
    device_public_key_sha256_base64url: devicePkHash,
    enc_hex: hexEncode(enc),
    exporter: {
      c2d_key_label_utf8: EXPORTER_C2D_KEY_LABEL,
      c2d_key_length: 32,
      c2d_key_hex: hexEncode(respKeySender),
      c2d_nonce_label_utf8: EXPORTER_C2D_NONCE_LABEL,
      c2d_nonce_length: 12,
      c2d_base_nonce_hex: hexEncode(respNonceSender),
    },
    handshake_message_0: {
      seq: 0,
      version: E2EE_VERSION,
      aad_hex: hexEncode(initAad),
      plaintext_utf8: initPlaintextJson,
      plaintext_hex: hexEncode(initPlaintextBytes),
      ciphertext_hex: hexEncode(initCt),
      wire_frame_hex: hexEncode(initWireFrame),
    },
    device_to_computer_messages: d2cMessages,
    computer_to_device_messages: c2dMessages,
  };

  await writeFile(
    resolve(vectorsDir, "session-roundtrip.json"),
    JSON.stringify(sessionVector, null, 2) + "\n",
    "utf8",
  );

  console.log("Generated HPKE auth-mode vectors in protocol/vectors/");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
