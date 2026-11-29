/**
 * The device's half of the end-to-end encryption in PROTOCOL.md §7.
 * Internal to the library: applications use `DeviceClient` and `DeviceChannel`.
 */
import {
  Aes256Gcm,
  CipherSuite,
  DhkemP256HkdfSha256,
  HkdfSha256,
  type SenderContext,
} from "@hpke/core";
import { concat, MAX_U64, u64be, utf8Encode } from "./bytes.js";
import { CloseCodes, CloseReasons } from "./close.js";
import { exportPublicKey, type DeviceKeyPair } from "./keys.js";

/** Largest relay frame, and so the largest E2EE frame (§6.3). */
export const MAX_FRAME_BYTES = 1_048_576;
/** Largest application message: a frame minus the sequence number and the tag (§7.4). */
export const MAX_PLAINTEXT_BYTES = MAX_FRAME_BYTES - 8 - 16;

/**
 * The last frame the device seals. The HPKE library counts its sequence
 * number in a JavaScript number, so the device stops here, long before the
 * protocol's own limit of 2^64 - 1 (§7.6).
 */
export const MAX_SEND_SEQ = BigInt(Number.MAX_SAFE_INTEGER);

const VERSION = 0x01;
const DEVICE_TO_COMPUTER = 0x00;
const COMPUTER_TO_DEVICE = 0x01;

/** A frame the device must refuse. `code` is the close code the document gives it. */
export class SessionError extends Error {
  readonly reason: string;

  constructor(readonly code: number) {
    const reason = CloseReasons[code] ?? "";
    super(reason);
    this.name = "SessionError";
    this.reason = reason;
  }
}

function messageAad(direction: number, seq: bigint): Uint8Array<ArrayBuffer> {
  return concat(new Uint8Array([VERSION, direction]), u64be(seq));
}

/**
 * One established session. Each direction is strictly ordered, so calls are
 * queued: a second `seal` or `open` waits for the one before it.
 */
export class Session {
  private sendSeq = 1n;
  private receiveSeq = 0n;
  private sealing: Promise<unknown> = Promise.resolve();
  private opening: Promise<unknown> = Promise.resolve();

  constructor(
    private sender: SenderContext | null,
    private replyKey: CryptoKey | null,
    private replyNonce: Uint8Array | null,
  ) {}

  /** Builds a session that can only open computer frames (vector tests). */
  static async fromExporter(key: Uint8Array<ArrayBuffer>, nonce: Uint8Array): Promise<Session> {
    return new Session(null, await importReplyKey(key), nonce.slice());
  }

  /** Device → computer frame (§7.4). */
  seal(plaintext: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
    const run = this.sealing.then(async () => {
      if (plaintext.byteLength > MAX_PLAINTEXT_BYTES) {
        throw new RangeError(`a message is at most ${MAX_PLAINTEXT_BYTES} bytes`);
      }
      if (!this.sender) throw new SessionError(CloseCodes.decryptionFailed);
      const seq = this.sendSeq;
      try {
        // §7.6: the sequence number never wraps. Past the last one, the session is over.
        if (seq > MAX_SEND_SEQ) throw new SessionError(CloseCodes.decryptionFailed);
        const ciphertext = await this.sender.seal(plaintext, messageAad(DEVICE_TO_COMPUTER, seq));
        this.sendSeq = seq + 1n;
        return concat(u64be(seq), new Uint8Array(ciphertext));
      } catch {
        this.wipe();
        throw new SessionError(CloseCodes.decryptionFailed);
      }
    });
    this.sealing = run.catch(() => undefined);
    return run;
  }

  /**
   * Computer → device frame (§7.5). Any failure wipes the session (§7.6): the
   * sequence number is checked before decryption and is never advanced on failure.
   */
  open(frame: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
    const run = this.opening.then(async () => {
      try {
        if (frame.byteLength > MAX_FRAME_BYTES) throw new SessionError(CloseCodes.messageTooBig);
        if (!this.replyKey || !this.replyNonce || frame.byteLength < 8 + 16) {
          throw new SessionError(CloseCodes.decryptionFailed);
        }
        const seq = this.receiveSeq;
        // §7.6: after the frame numbered 2^64 - 1 there is no next frame to accept.
        if (seq > MAX_U64) throw new SessionError(CloseCodes.decryptionFailed);
        const seqBytes = u64be(seq);
        for (let i = 0; i < 8; i++) {
          if (frame[i] !== seqBytes[i]) throw new SessionError(CloseCodes.decryptionFailed);
        }
        const iv = this.replyNonce.slice();
        for (let i = 0; i < 8; i++) iv[4 + i] = iv[4 + i]! ^ seqBytes[i]!;
        const plaintext = await crypto.subtle.decrypt(
          {
            name: "AES-GCM",
            iv,
            additionalData: messageAad(COMPUTER_TO_DEVICE, seq),
            tagLength: 128,
          },
          this.replyKey,
          frame.slice(8),
        );
        this.receiveSeq = seq + 1n;
        return new Uint8Array(plaintext);
      } catch (err) {
        this.wipe();
        throw err instanceof SessionError ? err : new SessionError(CloseCodes.decryptionFailed);
      }
    });
    this.opening = run.catch(() => undefined);
    return run;
  }

  /** Drops every key. The session refuses all later frames. */
  wipe(): void {
    this.sender = null;
    this.replyKey = null;
    this.replyNonce?.fill(0);
    this.replyNonce = null;
  }
}

function importReplyKey(raw: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", raw, { name: "AES-GCM" }, false, ["decrypt"]);
}

export interface StartSessionInput {
  deviceKey: DeviceKeyPair;
  /** The computer's 65-byte uncompressed public key. */
  computerPublicKey: Uint8Array;
  computerId: string;
  accessPass: string;
  /** Vector tests only: fixes the ephemeral key so the output is reproducible. */
  ephemeralIkm?: Uint8Array;
}

/**
 * Runs HPKE `SetupAuthS` and builds Message 0 (§7.2, §7.3).
 * Throws when `computerPublicKey` is not a point on P-256.
 */
export async function startSession(
  input: StartSessionInput,
): Promise<{ handshake: Uint8Array<ArrayBuffer>; session: Session }> {
  const suite = new CipherSuite({
    kem: new DhkemP256HkdfSha256(),
    kdf: new HkdfSha256(),
    aead: new Aes256Gcm(),
  });
  const sender = await suite.createSenderContext({
    recipientPublicKey: await suite.kem.deserializePublicKey(input.computerPublicKey),
    // The whole pair, not the private key: the library reads the public half
    // from it and never has to export a non-extractable key (§7.1).
    senderKey: input.deviceKey,
    info: utf8Encode(`zerohead-connect-e2ee-v1:${input.computerId}`),
    ...(input.ephemeralIkm ? { ekm: input.ephemeralIkm } : {}),
  });
  const header = concat(
    new Uint8Array([VERSION]),
    new Uint8Array(sender.enc),
    await exportPublicKey(input.deviceKey.publicKey),
  );
  const plaintext = utf8Encode(JSON.stringify({ access_pass: input.accessPass }));
  const handshake = concat(header, new Uint8Array(await sender.seal(plaintext, header)));
  if (handshake.byteLength > MAX_FRAME_BYTES) throw new SessionError(CloseCodes.messageTooBig);

  const replyKey = new Uint8Array(
    await sender.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-key"), 32),
  );
  const replyNonce = new Uint8Array(
    await sender.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce"), 12),
  );
  const session = new Session(sender, await importReplyKey(replyKey), replyNonce);
  replyKey.fill(0);
  return { handshake, session };
}
