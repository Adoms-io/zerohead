import { Aes256Gcm, CipherSuite, DhkemP256HkdfSha256, HkdfSha256 } from "@hpke/core";
import { base64UrlEncode, concat, u64be, utf8Encode } from "../../device/bytes.js";
import {
  DeviceClient,
  MemoryKeyStore,
  type AccessPass,
  type ComputerPinStore,
  type DeviceChannel,
  type DeviceClientOptions,
  type WebSocketLike,
} from "../../device/index.js";

export const suite = new CipherSuite({
  kem: new DhkemP256HkdfSha256(),
  kdf: new HkdfSha256(),
  aead: new Aes256Gcm(),
});

export function hex(value: string): Uint8Array<ArrayBuffer> {
  return new Uint8Array(Buffer.from(value, "hex"));
}

export function toHex(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("hex");
}

/** A socket the test drives by hand. It refuses close codes exactly as a browser does. */
export class FakeSocket implements WebSocketLike {
  binaryType = "blob";
  readonly sent: Array<string | Uint8Array> = [];
  readonly closes: Array<{ code: number | undefined; reason: string | undefined }> = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();

  constructor(readonly url: string) {}

  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  /** Set to make `send` throw, as a socket does once its connection is gone. */
  failSend = false;

  send(data: string | Uint8Array): void {
    if (this.failSend) throw new DOMException("the socket is not open", "InvalidStateError");
    this.sent.push(typeof data === "string" ? data : data.slice());
  }

  close(code?: number, reason?: string): void {
    if (code !== undefined && code !== 1000 && (code < 3000 || code > 4999)) {
      throw new DOMException("close code not allowed", "InvalidAccessError");
    }
    this.closes.push({ code, reason });
  }

  emit(type: string, event: unknown = {}): void {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }

  binary(frame: Uint8Array): void {
    this.emit("message", { data: frame.slice().buffer });
  }

  text(value: string): void {
    this.emit("message", { data: value });
  }

  remoteClose(code: number, reason = ""): void {
    this.emit("close", { code, reason });
  }
}

/** The computer's half of a session, built with the HPKE library directly. */
export class FakeComputer {
  private constructor(
    readonly handshakePlaintext: string,
    private readonly recipient: Awaited<ReturnType<typeof suite.createRecipientContext>>,
    private readonly replyKey: CryptoKey,
    private readonly replyNonce: Uint8Array,
  ) {}

  static async accept(
    privateKey: CryptoKey,
    computerId: string,
    handshake: Uint8Array,
  ): Promise<FakeComputer> {
    const recipient = await suite.createRecipientContext({
      recipientKey: privateKey,
      enc: handshake.slice(1, 66),
      senderPublicKey: await suite.kem.deserializePublicKey(handshake.slice(66, 131)),
      info: utf8Encode(`zerohead-connect-e2ee-v1:${computerId}`),
    });
    const plaintext = await recipient.open(handshake.slice(131), handshake.slice(0, 131));
    const key = await recipient.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-key"), 32);
    const nonce = await recipient.export(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce"), 12);
    return new FakeComputer(
      new TextDecoder().decode(plaintext),
      recipient,
      await crypto.subtle.importKey("raw", key, { name: "AES-GCM" }, false, ["encrypt"]),
      new Uint8Array(nonce),
    );
  }

  /** Opens the next device frame; the HPKE context enforces the order. */
  async open(frame: Uint8Array): Promise<string> {
    const aad = concat(new Uint8Array([0x01, 0x00]), frame.slice(0, 8));
    return new TextDecoder().decode(await this.recipient.open(frame.slice(8), aad));
  }

  /** Seals a reply. `version` and `direction` let a test build a frame the device must refuse. */
  async seal(
    seq: number | bigint,
    text: string,
    version = 0x01,
    direction = 0x01,
  ): Promise<Uint8Array> {
    const seqBytes = new Uint8Array(8);
    new DataView(seqBytes.buffer).setBigUint64(0, BigInt(seq), false);
    const iv = this.replyNonce.slice();
    for (let i = 0; i < 8; i++) iv[4 + i] = iv[4 + i]! ^ seqBytes[i]!;
    const ciphertext = await crypto.subtle.encrypt(
      {
        name: "AES-GCM",
        iv,
        additionalData: concat(new Uint8Array([version, direction]), seqBytes),
        tagLength: 128,
      },
      this.replyKey,
      utf8Encode(text),
    );
    return concat(seqBytes, new Uint8Array(ciphertext));
  }
}

export interface Connected {
  client: DeviceClient;
  channel: DeviceChannel;
  socket: FakeSocket;
  computer: FakeComputer;
  pass: AccessPass;
}

export async function newComputerKey(): Promise<{ pair: CryptoKeyPair; raw: Uint8Array }> {
  const pair = await suite.kem.generateKeyPair();
  return { pair, raw: new Uint8Array(await suite.kem.serializePublicKey(pair.publicKey)) };
}

export function passFor(computerId: string, computerKey: Uint8Array): AccessPass {
  return {
    token: "header.payload.signature",
    expires_at: Date.now() + 60_000,
    computer_id: computerId,
    computer_public_key: base64UrlEncode(computerKey),
    device_id: "device-1",
  };
}

/** A client whose sockets are `FakeSocket`s that open on the next microtask. */
export function fakeClient(
  sockets: FakeSocket[],
  options: Partial<DeviceClientOptions> & { pins?: ComputerPinStore; autoOpen?: boolean } = {},
): DeviceClient {
  const { autoOpen = true, ...rest } = options;
  return new DeviceClient({
    baseUrl: "https://connect.example/",
    keyStore: new MemoryKeyStore(),
    sessionToken: "session-token",
    webSocket: (url) => {
      const socket = new FakeSocket(url);
      sockets.push(socket);
      if (autoOpen) queueMicrotask(() => socket.emit("open"));
      return socket;
    },
    ...rest,
  });
}

/** Opens a channel to a fresh fake computer and completes the handshake on its side. */
export async function connect(computerId = "computer-1"): Promise<Connected> {
  const key = await newComputerKey();
  const sockets: FakeSocket[] = [];
  const client = fakeClient(sockets);
  const pass = passFor(computerId, key.raw);
  const channel = await client.connect({ computerId, deviceId: "device-1", accessPass: pass });
  const socket = sockets[0]!;
  const computer = await FakeComputer.accept(
    key.pair.privateKey,
    computerId,
    socket.sent[0] as Uint8Array,
  );
  return { client, channel, socket, computer, pass };
}
