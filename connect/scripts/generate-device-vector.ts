/**
 * Writes protocol/vectors/device-session.json.
 *
 * The handshake and the device → computer frames come from the device library
 * itself (`connect/device/session.ts`) with fixed keys and a fixed ephemeral
 * seed, so its tests can reproduce them byte for byte. `crates/link` opens
 * them and must seal the same computer → device frames.
 */
import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { Aes256Gcm, CipherSuite, DhkemP256HkdfSha256, HkdfSha256 } from "@hpke/core";
import { startSession } from "../device/session.js";
import keyGen from "../protocol/vectors/key-generation.json" with { type: "json" };
import { utf8Encode } from "../device/bytes.js";
import { hexDecode, hexEncode, sha256Base64Url } from "../src/crypto/encoding.js";

const COMPUTER_ID = "01950000-0000-7000-8000-000000000002";
const EPHEMERAL_IKM_HEX = "404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f";
const ACCESS_PASS = "device-vector.access-pass.placeholder";
const DEVICE_MESSAGES = [
  JSON.stringify({ id: "1", method: "ping", params: {} }),
  JSON.stringify({ id: "2", method: "echo", params: { text: "héllo ✓" } }),
];
const COMPUTER_MESSAGES = [
  JSON.stringify({ id: "1", ok: true, result: "pong" }),
  JSON.stringify({ event: "notice", text: "unsolicited" }),
  JSON.stringify({ id: "2", ok: true, result: { text: "héllo ✓" } }),
];

function u64be(seq: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(seq), false);
  return out;
}

const suite = new CipherSuite({
  kem: new DhkemP256HkdfSha256(),
  kdf: new HkdfSha256(),
  aead: new Aes256Gcm(),
});
const computer = await suite.kem.deriveKeyPair(hexDecode(keyGen.computer_key.ikm_hex));
const device = await suite.kem.deriveKeyPair(hexDecode(keyGen.device_key.ikm_hex));
const computerPublicKey = hexDecode(keyGen.computer_key.public_key_hex);
const devicePublicKey = hexDecode(keyGen.device_key.public_key_hex);

// The device's side: the library under test.
const { handshake, session } = await startSession({
  deviceKey: device,
  computerPublicKey,
  computerId: COMPUTER_ID,
  accessPass: ACCESS_PASS,
  ephemeralIkm: hexDecode(EPHEMERAL_IKM_HEX),
});
const deviceFrames = [];
for (const [index, text] of DEVICE_MESSAGES.entries()) {
  deviceFrames.push({
    seq: index + 1,
    plaintext_utf8: text,
    wire_frame_hex: hexEncode(await session.seal(utf8Encode(text))),
  });
}

// The computer's side, to derive the reply key and seal the reply frames.
const recipient = await suite.createRecipientContext({
  recipientKey: computer.privateKey,
  enc: handshake.slice(1, 66),
  senderPublicKey: await suite.kem.deserializePublicKey(devicePublicKey),
  info: utf8Encode(`zerohead-connect-e2ee-v1:${COMPUTER_ID}`),
});
await recipient.open(handshake.slice(131), handshake.slice(0, 131));
const replyKey = new Uint8Array(
  await recipient.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-key"), 32),
);
const replyNonce = new Uint8Array(
  await recipient.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce"), 12),
);
const aesKey = await crypto.subtle.importKey("raw", replyKey, { name: "AES-GCM" }, false, [
  "encrypt",
]);
const computerFrames = [];
for (const [seq, text] of COMPUTER_MESSAGES.entries()) {
  const seqBytes = u64be(seq);
  const iv = replyNonce.slice();
  for (let i = 0; i < 8; i++) iv[4 + i] = iv[4 + i]! ^ seqBytes[i]!;
  const additionalData = new Uint8Array([0x01, 0x01, ...seqBytes]);
  const ciphertext = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData, tagLength: 128 },
      aesKey,
      utf8Encode(text),
    ),
  );
  computerFrames.push({
    seq,
    plaintext_utf8: text,
    wire_frame_hex: hexEncode(new Uint8Array([...seqBytes, ...ciphertext])),
  });
}

const vector = {
  description:
    "A session whose handshake and device->computer frames were produced by the device library (connect/device/session.ts). The ephemeral seed is recorded so the library reproduces them exactly; crates/link opens them and seals the same computer->device frames.",
  protocol_version: 1,
  computer_id: COMPUTER_ID,
  computer_ikm_hex: keyGen.computer_key.ikm_hex,
  computer_private_key_hex: keyGen.computer_key.private_key_hex,
  computer_public_key_hex: keyGen.computer_key.public_key_hex,
  device_ikm_hex: keyGen.device_key.ikm_hex,
  device_private_key_hex: keyGen.device_key.private_key_hex,
  device_public_key_hex: keyGen.device_key.public_key_hex,
  device_public_key_sha256_base64url: await sha256Base64Url(devicePublicKey),
  ephemeral_ikm_hex: EPHEMERAL_IKM_HEX,
  access_pass: ACCESS_PASS,
  handshake_plaintext_utf8: JSON.stringify({ access_pass: ACCESS_PASS }),
  handshake_wire_frame_hex: hexEncode(handshake),
  exporter: {
    c2d_key_hex: hexEncode(replyKey),
    c2d_base_nonce_hex: hexEncode(replyNonce),
  },
  device_to_computer_messages: deviceFrames,
  computer_to_device_messages: computerFrames,
};

await writeFile(
  resolve(process.cwd(), "protocol/vectors/device-session.json"),
  JSON.stringify(vector, null, 2) + "\n",
  "utf8",
);
console.log("wrote protocol/vectors/device-session.json");
