import {
  Aes256Gcm,
  CipherSuite,
  DhkemP256HkdfSha256,
  HkdfSha256,
} from "@hpke/core";
import { describe, expect, it } from "vitest";
import keyGenVector from "../protocol/vectors/key-generation.json";
import sessionVector from "../protocol/vectors/session-roundtrip.json";
import {
  base64UrlEncode,
  hexDecode,
  hexEncode,
  sha256Base64Url,
  toArrayBuffer,
  utf8Encode,
} from "../src/crypto/encoding.js";

function u64Be(seq: bigint): Uint8Array {
  const buf = new Uint8Array(8);
  new DataView(buf.buffer).setBigUint64(0, seq, false);
  return buf;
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

function makeAad(direction: number, seq: bigint): Uint8Array {
  const out = new Uint8Array(10);
  out[0] = 0x01;
  out[1] = direction;
  out.set(u64Be(seq), 2);
  return out;
}

describe("HPKE RFC 9180 E2EE Test Vectors", () => {
  const suite = new CipherSuite({
    kem: new DhkemP256HkdfSha256(),
    kdf: new HkdfSha256(),
    aead: new Aes256Gcm(),
  });

  it("reproduces deterministic key-generation.json vectors byte-for-byte", async () => {
    for (const entry of [keyGenVector.computer_key, keyGenVector.device_key]) {
      const kp = await suite.kem.deriveKeyPair(toArrayBuffer(hexDecode(entry.ikm_hex)));
      const skRaw = new Uint8Array(await suite.kem.serializePrivateKey(kp.privateKey));
      const pkRaw = new Uint8Array(await suite.kem.serializePublicKey(kp.publicKey));

      expect(hexEncode(skRaw)).toBe(entry.private_key_hex);
      expect(hexEncode(pkRaw)).toBe(entry.public_key_hex);
      expect(base64UrlEncode(pkRaw)).toBe(entry.public_key_base64url);
      expect(await sha256Base64Url(pkRaw)).toBe(entry.public_key_sha256_base64url);
    }
  });

  it("round-trips session-roundtrip.json vectors in both directions and rejects tampering", async () => {
    const skR = await suite.kem.deserializePrivateKey(
      toArrayBuffer(hexDecode(sessionVector.computer_private_key_hex)),
    );
    const enc = hexDecode(sessionVector.enc_hex);
    const info = utf8Encode(sessionVector.info_utf8);
    expect(hexEncode(info)).toBe(sessionVector.info_hex);

    const recipientCtx = await suite.createRecipientContext({
      recipientKey: skR,
      enc: toArrayBuffer(enc),
      info: toArrayBuffer(info),
    });

    // 1. Open handshake message 0 (wire frame: [0x01][enc: 65B][ct_0])
    const hsWire = hexDecode(sessionVector.handshake_message_0.wire_frame_hex);
    expect(hsWire[0]).toBe(0x01);
    expect(hexEncode(hsWire.subarray(1, 66))).toBe(sessionVector.enc_hex);
    const hsAad = hsWire.subarray(0, 66);
    expect(hexEncode(hsAad)).toBe(sessionVector.handshake_message_0.aad_hex);

    const hsPlaintext = new Uint8Array(
      await recipientCtx.open(
        toArrayBuffer(hsWire.subarray(66)),
        toArrayBuffer(hsAad),
      ),
    );
    expect(new TextDecoder().decode(hsPlaintext)).toBe(
      sessionVector.handshake_message_0.plaintext_utf8,
    );
    const parsedHs = JSON.parse(new TextDecoder().decode(hsPlaintext)) as {
      access_pass: string;
      device_public_key: string;
    };
    expect(parsedHs.device_public_key).toBe(keyGenVector.device_key.public_key_base64url);

    // 2. Open two device -> computer messages (seq 1, 2)
    for (const msg of sessionVector.device_to_computer_messages) {
      const wire = hexDecode(msg.wire_frame_hex);
      const wireSeq = new DataView(wire.buffer, wire.byteOffset, 8).getBigUint64(0, false);
      expect(Number(wireSeq)).toBe(msg.seq);
      const aad = makeAad(0x00, wireSeq);
      expect(hexEncode(aad)).toBe(msg.aad_hex);

      const opened = new Uint8Array(
        await recipientCtx.open(toArrayBuffer(wire.subarray(8)), toArrayBuffer(aad)),
      );
      expect(new TextDecoder().decode(opened)).toBe(msg.plaintext_utf8);
    }

    // 3. Export computer -> device key and base nonce
    const c2dKey = new Uint8Array(
      await recipientCtx.export(
        toArrayBuffer(utf8Encode(sessionVector.exporter.c2d_key_label_utf8)),
        sessionVector.exporter.c2d_key_length,
      ),
    );
    const c2dBaseNonce = new Uint8Array(
      await recipientCtx.export(
        toArrayBuffer(utf8Encode(sessionVector.exporter.c2d_nonce_label_utf8)),
        sessionVector.exporter.c2d_nonce_length,
      ),
    );
    expect(hexEncode(c2dKey)).toBe(sessionVector.exporter.c2d_key_hex);
    expect(hexEncode(c2dBaseNonce)).toBe(sessionVector.exporter.c2d_base_nonce_hex);

    const aesKey = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(c2dKey),
      { name: "AES-GCM" },
      false,
      ["encrypt", "decrypt"],
    );

    // 4. Decrypt AND deterministically re-encrypt two computer -> device messages (seq 0, 1)
    for (const msg of sessionVector.computer_to_device_messages) {
      const wire = hexDecode(msg.wire_frame_hex);
      const seq = new DataView(wire.buffer, wire.byteOffset, 8).getBigUint64(0, false);
      expect(Number(seq)).toBe(msg.seq);
      const nonce = xorNonce(c2dBaseNonce, seq);
      const aad = makeAad(0x01, seq);
      expect(hexEncode(nonce)).toBe(msg.nonce_hex);
      expect(hexEncode(aad)).toBe(msg.aad_hex);

      const decrypted = new Uint8Array(
        await crypto.subtle.decrypt(
          {
            name: "AES-GCM",
            iv: toArrayBuffer(nonce),
            additionalData: toArrayBuffer(aad),
            tagLength: 128,
          },
          aesKey,
          toArrayBuffer(wire.subarray(8)),
        ),
      );
      expect(new TextDecoder().decode(decrypted)).toBe(msg.plaintext_utf8);

      const reEncrypted = new Uint8Array(
        await crypto.subtle.encrypt(
          {
            name: "AES-GCM",
            iv: toArrayBuffer(nonce),
            additionalData: toArrayBuffer(aad),
            tagLength: 128,
          },
          aesKey,
          toArrayBuffer(decrypted),
        ),
      );
      expect(hexEncode(reEncrypted)).toBe(msg.ciphertext_hex);

      // Tampering with AAD (e.g., wrong direction byte) fails decryption
      const wrongDirectionAad = makeAad(0x00, seq);
      await expect(
        crypto.subtle.decrypt(
          {
            name: "AES-GCM",
            iv: toArrayBuffer(nonce),
            additionalData: toArrayBuffer(wrongDirectionAad),
            tagLength: 128,
          },
          aesKey,
          toArrayBuffer(wire.subarray(8)),
        ),
      ).rejects.toThrow();
    }
  });

  it("completes a fresh live HPKE session with two messages in each direction", async () => {
    const computerKp = await suite.kem.generateKeyPair();
    const info = utf8Encode("zerohead-connect-e2ee-v1:live-test-computer");

    const sender = await suite.createSenderContext({
      recipientPublicKey: computerKp.publicKey,
      info: toArrayBuffer(info),
    });
    const recipient = await suite.createRecipientContext({
      recipientKey: computerKp.privateKey,
      enc: sender.enc,
      info: toArrayBuffer(info),
    });

    // Two D->C messages
    for (const [idx, text] of ["hello-1", "hello-2"].entries()) {
      const aad = makeAad(0x00, BigInt(idx));
      const ct = await sender.seal(toArrayBuffer(utf8Encode(text)), toArrayBuffer(aad));
      const pt = await recipient.open(ct, toArrayBuffer(aad));
      expect(new TextDecoder().decode(pt)).toBe(text);
    }

    // Two C->D messages via exported secrets
    const keyS = new Uint8Array(
      await sender.export(toArrayBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-key")), 32),
    );
    const keyR = new Uint8Array(
      await recipient.export(toArrayBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-key")), 32),
    );
    const nonceS = new Uint8Array(
      await sender.export(toArrayBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce")), 12),
    );
    const nonceR = new Uint8Array(
      await recipient.export(toArrayBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce")), 12),
    );
    expect(hexEncode(keyS)).toBe(hexEncode(keyR));
    expect(hexEncode(nonceS)).toBe(hexEncode(nonceR));

    const aesKey = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(keyR),
      { name: "AES-GCM" },
      false,
      ["encrypt", "decrypt"],
    );

    for (const [idx, text] of ["reply-0", "reply-1"].entries()) {
      const seq = BigInt(idx);
      const nonce = xorNonce(nonceR, seq);
      const aad = makeAad(0x01, seq);
      const ct = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(aad) },
        aesKey,
        toArrayBuffer(utf8Encode(text)),
      );
      const pt = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: toArrayBuffer(nonce), additionalData: toArrayBuffer(aad) },
        aesKey,
        ct,
      );
      expect(new TextDecoder().decode(pt)).toBe(text);
    }
  });
});
