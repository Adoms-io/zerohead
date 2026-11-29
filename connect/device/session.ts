import {
  Aes256Gcm,
  CipherSuite,
  DhkemP256HkdfSha256,
  HkdfSha256,
  type SenderContext,
} from "@hpke/core";
import {
  bytesEqual,
  concat,
  sha256Base64Url,
  toArrayBuffer,
  u64be,
  utf8Encode,
  wipe,
} from "./bytes.js";
import { CloseCodes } from "./close.js";
import type { DeviceKeyPair } from "./keys.js";

export const E2EE_VERSION = 0x01;
export const MAX_RELAY_FRAME = 1_048_576;
export const HANDSHAKE_PREFIX = 131;
export const MIN_HANDSHAKE_FRAME = 147;
export const MAX_HANDSHAKE_PLAINTEXT = MAX_RELAY_FRAME - MIN_HANDSHAKE_FRAME;
export const MAX_APPLICATION_PLAINTEXT = MAX_RELAY_FRAME - 8 - 16;

const INFO_PREFIX = "zerohead-connect-e2ee-v1:";
const C2D_KEY_LABEL = "zerohead-connect-e2ee-v1-c2d-key";
const C2D_NONCE_LABEL = "zerohead-connect-e2ee-v1-c2d-nonce";

export class SessionError extends Error {
  readonly code: number;
  readonly reason: string;

  constructor(code: number, reason: string) {
    super(reason);
    this.name = "SessionError";
    this.code = code;
    this.reason = reason;
  }
}

function suite(): CipherSuite {
  return new CipherSuite({
    kem: new DhkemP256HkdfSha256(),
    kdf: new HkdfSha256(),
    aead: new Aes256Gcm(),
  });
}

function aad(direction: number, seq: bigint): Uint8Array {
  const out = new Uint8Array(10);
  out[0] = E2EE_VERSION;
  out[1] = direction;
  out.set(u64be(seq), 2);
  return out;
}

function xorNonce(base: Uint8Array, seq: bigint): Uint8Array {
  const out = new Uint8Array(base);
  const seqBytes = u64be(seq);
  for (let i = 0; i < 8; i++) out[4 + i] = out[4 + i]! ^ seqBytes[i]!;
  return out;
}

export interface HandshakeParts {
  version: number;
  enc: Uint8Array;
  senderPublicKey: Uint8Array;
  ciphertext: Uint8Array;
}

export function splitHandshake(frame: Uint8Array): HandshakeParts {
  if (frame.byteLength < MIN_HANDSHAKE_FRAME || frame.byteLength > MAX_RELAY_FRAME) {
    throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
  }
  const version = frame[0]!;
  if (version !== E2EE_VERSION) {
    throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
  }
  const enc = frame.subarray(1, 66);
  const senderPublicKey = frame.subarray(66, 131);
  if (enc[0] !== 0x04 || senderPublicKey[0] !== 0x04) {
    throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
  }
  return {
    version,
    enc: new Uint8Array(enc),
    senderPublicKey: new Uint8Array(senderPublicKey),
    ciphertext: new Uint8Array(frame.subarray(131)),
  };
}

/**
 * Device half of a Connect E2EE session.
 * Message 0 is HPKE Auth. Later device frames reuse that sender context.
 * Computer frames use the exported AES-256-GCM key.
 */
export class E2eeSession {
  private failed = false;
  private sender: SenderContext | null;
  private aesKey: CryptoKey | null = null;
  private baseNonce: Uint8Array | null = null;
  private nextDeviceSeq = 1n;
  private expectedComputerSeq = 0n;

  private constructor(sender: SenderContext | null) {
    this.sender = sender;
  }

  static async establish(
    deviceKey: DeviceKeyPair,
    computerPublicKey: Uint8Array,
    computerId: string,
  ): Promise<{ session: E2eeSession; handshake: (accessPass: string) => Promise<Uint8Array> }> {
    const hpke = suite();
    const recipientPublicKey = await hpke.kem.deserializePublicKey(
      toArrayBuffer(computerPublicKey),
    );
    const sender = await hpke.createSenderContext({
      recipientPublicKey,
      senderKey: deviceKey,
      info: toArrayBuffer(utf8Encode(`${INFO_PREFIX}${computerId}`)),
    });
    const session = new E2eeSession(sender);
    const senderPublic = new Uint8Array(await hpke.kem.serializePublicKey(deviceKey.publicKey));
    const enc = new Uint8Array(sender.enc);
    return {
      session,
      handshake: async (accessPass: string) => {
        const plaintext = utf8Encode(JSON.stringify({ access_pass: accessPass }));
        if (plaintext.byteLength > MAX_HANDSHAKE_PLAINTEXT) {
          session.wipe();
          throw new SessionError(CloseCodes.messageTooBig, "message_too_big");
        }
        const prefix = concat([new Uint8Array([E2EE_VERSION]), enc, senderPublic]);
        const ciphertext = new Uint8Array(
          await sender.seal(toArrayBuffer(plaintext), toArrayBuffer(prefix)),
        );
        const c2dKey = new Uint8Array(
          await sender.export(toArrayBuffer(utf8Encode(C2D_KEY_LABEL)), 32),
        );
        const c2dNonce = new Uint8Array(
          await sender.export(toArrayBuffer(utf8Encode(C2D_NONCE_LABEL)), 12),
        );
        await session.installReplyKey(c2dKey, c2dNonce);
        wipe(c2dKey);
        wipe(c2dNonce);
        return concat([prefix, ciphertext]);
      },
    };
  }

  /** Opens computer→device frames when the HPKE exporter secrets are already known. */
  static async fromExporter(c2dKey: Uint8Array, c2dNonce: Uint8Array): Promise<E2eeSession> {
    const session = new E2eeSession(null);
    await session.installReplyKey(c2dKey, c2dNonce);
    return session;
  }

  private async installReplyKey(c2dKey: Uint8Array, c2dNonce: Uint8Array): Promise<void> {
    this.aesKey = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(c2dKey),
      { name: "AES-GCM" },
      false,
      ["decrypt"],
    );
    this.baseNonce = new Uint8Array(c2dNonce);
  }

  async sealDevice(plaintext: Uint8Array): Promise<Uint8Array> {
    this.assertOpen();
    if (!this.sender) throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    if (plaintext.byteLength > MAX_APPLICATION_PLAINTEXT) {
      this.wipe();
      throw new SessionError(CloseCodes.messageTooBig, "message_too_big");
    }
    const seq = this.nextDeviceSeq;
    this.nextDeviceSeq += 1n;
    try {
      const ciphertext = new Uint8Array(
        await this.sender.seal(toArrayBuffer(plaintext), toArrayBuffer(aad(0x00, seq))),
      );
      return concat([u64be(seq), ciphertext]);
    } catch (err) {
      this.wipe();
      throw err;
    }
  }

  /**
   * Opens one computer frame. A gap, duplicate, reorder, or bad tag wipes the
   * session before another frame can be tried.
   */
  async openComputer(frame: Uint8Array): Promise<Uint8Array> {
    this.assertOpen();
    if (!this.aesKey || !this.baseNonce) {
      this.wipe();
      throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    }
    if (frame.byteLength > MAX_RELAY_FRAME) {
      this.wipe();
      throw new SessionError(CloseCodes.messageTooBig, "message_too_big");
    }
    if (frame.byteLength < 8 + 16) {
      this.wipe();
      throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    }
    let seq: bigint;
    try {
      seq = new DataView(frame.buffer, frame.byteOffset, 8).getBigUint64(0, false);
    } catch {
      this.wipe();
      throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    }
    if (seq !== this.expectedComputerSeq) {
      this.wipe();
      throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    }
    const nonce = xorNonce(this.baseNonce, seq);
    try {
      const plain = new Uint8Array(
        await crypto.subtle.decrypt(
          {
            name: "AES-GCM",
            iv: toArrayBuffer(nonce),
            additionalData: toArrayBuffer(aad(0x01, seq)),
            tagLength: 128,
          },
          this.aesKey,
          toArrayBuffer(frame.subarray(8)),
        ),
      );
      if (plain.byteLength > MAX_APPLICATION_PLAINTEXT) {
        wipe(plain);
        this.wipe();
        throw new SessionError(CloseCodes.messageTooBig, "message_too_big");
      }
      this.expectedComputerSeq += 1n;
      return plain;
    } catch (err) {
      if (err instanceof SessionError) throw err;
      this.wipe();
      throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
    }
  }

  get dead(): boolean {
    return this.failed;
  }

  wipe(): void {
    this.failed = true;
    this.sender = null;
    this.aesKey = null;
    if (this.baseNonce) wipe(this.baseNonce);
    this.baseNonce = null;
  }

  private assertOpen(): void {
    if (this.failed) throw new SessionError(CloseCodes.decryptionFailed, "decryption_failed");
  }
}

export async function publicKeyHash(raw: Uint8Array): Promise<string> {
  return sha256Base64Url(raw);
}

export function sameKey(a: Uint8Array, b: Uint8Array): boolean {
  return bytesEqual(a, b);
}
