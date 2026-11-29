import {
  Aes256Gcm,
  CipherSuite,
  DhkemP256HkdfSha256,
  HkdfSha256,
} from "@hpke/core";
import { describe, expect, it } from "vitest";
import {
  CloseCodes,
  DeviceChannel,
  DeviceClient,
  DeviceClosed,
  DeviceRequestError,
  E2eeSession,
  IndexedDbKeyStore,
  MAX_APPLICATION_PLAINTEXT,
  MAX_RELAY_FRAME,
  MemoryKeyStore,
  MemoryPinStore,
  base64UrlEncode,
  createDeviceKeyPair,
  decryptWebPush,
  hexDecode,
  SessionError,
  sha256Base64Url,
  splitHandshake,
  utf8Decode,
  utf8Encode,
} from "../device/index.js";
import { toArrayBuffer as copyBuffer } from "../device/bytes.js";
import keyGen from "../protocol/vectors/key-generation.json";
import sessionVector from "../protocol/vectors/session-roundtrip.json";
import type { RelaySocket, SocketHandlers, SocketOpener } from "../device/socket.js";

function hpke(): CipherSuite {
  return new CipherSuite({
    kem: new DhkemP256HkdfSha256(),
    kdf: new HkdfSha256(),
    aead: new Aes256Gcm(),
  });
}

class FakeRelay {
  sent: Uint8Array[] = [];
  text: string[] = [];
  opens = 0;
  headers: Record<string, string> = {};
  handlers: SocketHandlers | null = null;
  readonly opener: SocketOpener = {
    open: (url, headers, handlers) => {
      this.opens += 1;
      this.headers = headers;
      expect(url).toContain("/v1/relay/device/");
      this.handlers = handlers;
      const socket: RelaySocket = {
        send: (data) => this.sent.push(new Uint8Array(data)),
        sendText: (value) => this.text.push(value),
        close: (code, reason) => handlers.onClose(code, reason),
      };
      queueMicrotask(() => handlers.onOpen());
      return socket;
    },
  };

  deliver(frame: Uint8Array): void {
    this.handlers?.onBinary(frame);
  }
}

async function computerKeyPair(ikm: Uint8Array) {
  const suite = hpke();
  const pair = await suite.kem.deriveKeyPair(copyBuffer(ikm));
  const raw = new Uint8Array(await suite.kem.serializePublicKey(pair.publicKey));
  return { suite, pair, raw };
}

function passFor(computerId: string, rawKey: Uint8Array, deviceId = "device-1") {
  return {
    token: "header.payload.sig",
    expires_at: Date.now() + 60_000,
    computer_id: computerId,
    computer_public_key: base64UrlEncode(rawKey),
    device_id: deviceId,
  };
}

async function openTestChannel(computerRaw: Uint8Array, computerId: string, relay: FakeRelay) {
  const client = new DeviceClient({
    baseUrl: "http://127.0.0.1:8787",
    keyStore: new MemoryKeyStore(),
    sessionToken: "session-token",
    socketOpener: relay.opener,
    pins: new MemoryPinStore(),
  });
  const channel = await client.openChannel({
    computerId,
    deviceId: "device-1",
    accessPass: passFor(computerId, computerRaw),
  });
  return { client, channel };
}

async function replyKey(suite: CipherSuite, computerPrivate: CryptoKey, handshake: Uint8Array, computerId: string) {
  const parts = splitHandshake(handshake);
  const recipient = await suite.createRecipientContext({
    recipientKey: computerPrivate,
    enc: copyBuffer(parts.enc),
    senderPublicKey: await suite.kem.deserializePublicKey(copyBuffer(parts.senderPublicKey)),
    info: copyBuffer(utf8Encode(`zerohead-connect-e2ee-v1:${computerId}`)),
  });
  const aad = handshake.subarray(0, 131);
  const opened = new Uint8Array(await recipient.open(copyBuffer(parts.ciphertext), copyBuffer(aad)));
  const c2dKey = new Uint8Array(
    await recipient.export(copyBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-key")), 32),
  );
  const c2dNonce = new Uint8Array(
    await recipient.export(copyBuffer(utf8Encode("zerohead-connect-e2ee-v1-c2d-nonce")), 12),
  );
  return { opened, c2dKey, c2dNonce };
}

async function sealComputer(key: Uint8Array, nonce: Uint8Array, seq: bigint, plaintext: Uint8Array, version = 0x01) {
  const seqBytes = new Uint8Array(8);
  new DataView(seqBytes.buffer).setBigUint64(0, seq, false);
  const iv = new Uint8Array(nonce);
  for (let i = 0; i < 8; i++) iv[4 + i] = iv[4 + i]! ^ seqBytes[i]!;
  const aad = new Uint8Array(10);
  aad[0] = version;
  aad[1] = 0x01;
  aad.set(seqBytes, 2);
  const aes = await crypto.subtle.importKey("raw", copyBuffer(key), { name: "AES-GCM" }, false, ["encrypt"]);
  const ct = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: copyBuffer(iv), additionalData: copyBuffer(aad), tagLength: 128 },
      aes,
      copyBuffer(plaintext),
    ),
  );
  const frame = new Uint8Array(8 + ct.byteLength);
  frame.set(seqBytes, 0);
  frame.set(ct, 8);
  return frame;
}

async function closed(channel: DeviceChannel): Promise<DeviceClosed> {
  return channel.closed;
}

async function answeredChannel(computerId: string) {
  const { suite, pair, raw } = await computerKeyPair(crypto.getRandomValues(new Uint8Array(32)));
  const relay = new FakeRelay();
  const { channel } = await openTestChannel(raw, computerId, relay);
  expect(relay.headers.Authorization).toBe("Bearer session-token");
  expect(relay.sent.length).toBe(1);
  const handshake = relay.sent[0]!;
  expect(handshake.byteLength).toBeGreaterThanOrEqual(147);
  const { opened, c2dKey, c2dNonce } = await replyKey(suite, pair.privateKey, handshake, computerId);
  relay.deliver(await sealComputer(c2dKey, c2dNonce, 0n, utf8Encode("answer-1")));
  return { relay, channel, c2dKey, c2dNonce, opened };
}

describe("device keys", () => {
  it("creates a non-extractable P-256 key and keeps it in the memory store", async () => {
    const pair = await createDeviceKeyPair();
    expect(pair.privateKey.extractable).toBe(false);
    expect(pair.privateKey.usages).toContain("deriveBits");
    await expect(crypto.subtle.exportKey("pkcs8", pair.privateKey)).rejects.toBeTruthy();
    const raw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    expect(raw.byteLength).toBe(65);
    expect(raw[0]).toBe(0x04);
    expect((await sha256Base64Url(raw)).length).toBe(43);

    const store = new MemoryKeyStore();
    expect(await store.load()).toBeNull();
    await store.save(pair);
    const loaded = await store.load();
    expect(loaded?.publicKey).toBe(pair.publicKey);
    expect(loaded?.privateKey.extractable).toBe(false);
  });

  it("matches the committed device public key hash", async () => {
    const raw = hexDecode(keyGen.device_key.public_key_hex);
    expect(await sha256Base64Url(raw)).toBe(keyGen.device_key.public_key_sha256_base64url);
    expect(base64UrlEncode(raw)).toBe(keyGen.device_key.public_key_base64url);
  });

  it("skips IndexedDB when the runtime has none", async () => {
    if (typeof indexedDB === "undefined") {
      await expect(new IndexedDbKeyStore().load()).rejects.toThrow(/IndexedDB/);
      return;
    }
    const store = new IndexedDbKeyStore(`zh-test-${crypto.randomUUID()}`);
    const pair = await createDeviceKeyPair();
    await store.save(pair);
    const loaded = await store.load();
    expect(loaded?.privateKey.extractable).toBe(false);
    const again = new Uint8Array(await crypto.subtle.exportKey("raw", loaded!.publicKey));
    const original = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    expect(Array.from(again)).toEqual(Array.from(original));
  });
});

describe("device session vectors", () => {
  it("parses the committed handshake and decrypts computer frames from the exporter", async () => {
    const wire = hexDecode(sessionVector.handshake_message_0.wire_frame_hex);
    const parts = splitHandshake(wire);
    expect(parts.version).toBe(1);
    expect(Array.from(parts.enc)).toEqual(Array.from(hexDecode(sessionVector.enc_hex)));
    expect(Array.from(parts.senderPublicKey)).toEqual(
      Array.from(hexDecode(sessionVector.device_public_key_hex)),
    );
    const session = await E2eeSession.fromExporter(
      hexDecode(sessionVector.exporter.c2d_key_hex),
      hexDecode(sessionVector.exporter.c2d_base_nonce_hex),
    );
    for (const message of sessionVector.computer_to_device_messages) {
      const plain = await session.openComputer(hexDecode(message.wire_frame_hex));
      expect(utf8Decode(plain)).toBe(message.plaintext_utf8);
    }
  });

  it("rejects a short handshake, a bad version, and a replayed computer frame", async () => {
    expect(() => splitHandshake(new Uint8Array(10))).toThrow(SessionError);
    const bad = hexDecode(sessionVector.handshake_message_0.wire_frame_hex);
    bad[0] = 0x02;
    expect(() => splitHandshake(bad)).toThrow(SessionError);
    const session = await E2eeSession.fromExporter(
      hexDecode(sessionVector.exporter.c2d_key_hex),
      hexDecode(sessionVector.exporter.c2d_base_nonce_hex),
    );
    const first = hexDecode(sessionVector.computer_to_device_messages[0]!.wire_frame_hex);
    await session.openComputer(first);
    await expect(session.openComputer(first)).rejects.toMatchObject({ code: CloseCodes.decryptionFailed });
    await expect(session.openComputer(first)).rejects.toMatchObject({ code: CloseCodes.decryptionFailed });
    expect(session.dead).toBe(true);
  });
});

describe("device channel", () => {
  it("handshakes with a non-extractable key and returns the computer's answer", async () => {
    const { channel, opened } = await answeredChannel("computer-1");
    expect(JSON.parse(utf8Decode(opened))).toMatchObject({ access_pass: "header.payload.sig" });
    expect(utf8Decode(await channel.receive())).toBe("answer-1");
  });

  it.each([
    ["tampered ciphertext", "tamper"],
    ["replayed sequence", "replay"],
    ["sequence gap", "gap"],
    ["wrong version", "version"],
    ["short frame", "short"],
  ] as const)("refuses a %s and stays closed", async (_label, kind) => {
    const { relay, channel, c2dKey, c2dNonce } = await answeredChannel(`computer-${kind}`);
    expect(utf8Decode(await channel.receive())).toBe("answer-1");
    const next = await sealComputer(c2dKey, c2dNonce, 1n, utf8Encode("next"));
    let frame: Uint8Array;
    if (kind === "tamper") {
      frame = new Uint8Array(next);
      frame[frame.length - 1] = frame[frame.length - 1]! ^ 0xff;
    } else if (kind === "replay") {
      frame = await sealComputer(c2dKey, c2dNonce, 0n, utf8Encode("again"));
    } else if (kind === "gap") {
      frame = await sealComputer(c2dKey, c2dNonce, 5n, utf8Encode("gap"));
    } else if (kind === "version") {
      frame = await sealComputer(c2dKey, c2dNonce, 1n, utf8Encode("version"), 0x02);
    } else {
      frame = new Uint8Array(20);
    }
    relay.deliver(frame);
    expect((await closed(channel)).code).toBe(CloseCodes.decryptionFailed);
    await expect(channel.send(utf8Encode("after"))).rejects.toBeInstanceOf(DeviceClosed);
  });

  it("closes an oversized frame with 1009 and answers ping text", async () => {
    const computerId = "computer-2";
    const { raw } = await computerKeyPair(crypto.getRandomValues(new Uint8Array(32)));
    const relay = new FakeRelay();
    const { channel } = await openTestChannel(raw, computerId, relay);
    relay.handlers?.onText("ping");
    expect(relay.text).toEqual(["pong"]);
    relay.deliver(new Uint8Array(MAX_RELAY_FRAME + 1));
    expect((await closed(channel)).code).toBe(CloseCodes.messageTooBig);
    await expect(channel.send(new Uint8Array(MAX_APPLICATION_PLAINTEXT + 1))).rejects.toMatchObject({
      code: CloseCodes.messageTooBig,
    });
  });

  it("surfaces each relay close code and refuses a text frame that is not ping", async () => {
    const codes = [
      CloseCodes.normal,
      CloseCodes.protocolError,
      CloseCodes.replaced,
      CloseCodes.computerOffline,
      CloseCodes.computerUnlinked,
      CloseCodes.deviceRemoved,
      CloseCodes.computerReconnected,
      CloseCodes.tooManyConnections,
      CloseCodes.unauthorized,
      CloseCodes.rateLimited,
      CloseCodes.connIdExhausted,
    ];
    for (const code of codes) {
      const { raw } = await computerKeyPair(crypto.getRandomValues(new Uint8Array(32)));
      const relay = new FakeRelay();
      const { channel } = await openTestChannel(raw, `computer-${code}`, relay);
      relay.handlers?.onClose(code, "because");
      await expect(channel.receive()).rejects.toMatchObject({ code, reason: "because" });
    }
    const { raw } = await computerKeyPair(crypto.getRandomValues(new Uint8Array(32)));
    const relay = new FakeRelay();
    const { channel } = await openTestChannel(raw, "computer-text", relay);
    relay.handlers?.onText("hello");
    expect((await closed(channel)).code).toBe(CloseCodes.unsupportedData);
  });

  it("refuses a changed computer key before opening a socket", async () => {
    const computerId = "computer-pin";
    const first = await computerKeyPair(new Uint8Array(32).fill(4));
    const second = await computerKeyPair(new Uint8Array(32).fill(5));
    const pins = new MemoryPinStore();
    pins.pin(computerId, first.raw);
    const relay = new FakeRelay();
    const client = new DeviceClient({
      baseUrl: "https://connect.example",
      keyStore: new MemoryKeyStore(),
      sessionToken: "t",
      socketOpener: relay.opener,
      pins,
    });
    await expect(
      client.openChannel({
        computerId,
        deviceId: "device-1",
        accessPass: passFor(computerId, second.raw),
      }),
    ).rejects.toMatchObject({ code: CloseCodes.decryptionFailed });
    expect(relay.opens).toBe(0);
  });

  it("maps service errors and sends the registered public key", async () => {
    const store = new MemoryKeyStore();
    let body = "";
    const fetchImpl = (async (_url: string, init?: RequestInit) => {
      body = String(init?.body ?? "");
      return new Response(JSON.stringify({ error: { code: "plan_limit_exceeded", message: "limit" } }), {
        status: 403,
      });
    }) as typeof fetch;
    const client = new DeviceClient({
      baseUrl: "http://127.0.0.1:9/",
      keyStore: store,
      sessionToken: "tok",
      fetch: fetchImpl,
    });
    await expect(client.register("phone")).rejects.toMatchObject({
      status: 403,
      code: "plan_limit_exceeded",
    } satisfies Partial<DeviceRequestError>);
    const key = await client.ensureKey();
    expect(JSON.parse(body)).toMatchObject({ name: "phone", public_key: key.publicKeyB64 });
  });
});

describe("web push decrypt", () => {
  it("round-trips one aes128gcm record with a non-extractable subscriber key", async () => {
    const subscriber = (await crypto.subtle.generateKey(
      { name: "ECDH", namedCurve: "P-256" },
      false,
      ["deriveBits"],
    )) as CryptoKeyPair;
    const asKey = (await crypto.subtle.generateKey(
      { name: "ECDH", namedCurve: "P-256" },
      true,
      ["deriveBits"],
    )) as CryptoKeyPair;
    const subscriberRaw = new Uint8Array(await crypto.subtle.exportKey("raw", subscriber.publicKey));
    const asRaw = new Uint8Array(await crypto.subtle.exportKey("raw", asKey.publicKey));
    const auth = crypto.getRandomValues(new Uint8Array(16));
    const salt = crypto.getRandomValues(new Uint8Array(16));
    const plaintext = utf8Encode("notice the service must not see");
    const body = await encryptOneRecord({
      subscriberRaw,
      asPrivate: asKey.privateKey,
      asRaw,
      auth,
      salt,
      plaintext,
    });
    const decrypted = await decryptWebPush(body, {
      privateKey: subscriber.privateKey,
      publicKey: subscriberRaw,
      auth,
    });
    expect(utf8Decode(decrypted)).toBe("notice the service must not see");
    expect(subscriber.privateKey.extractable).toBe(false);
  });
});

async function encryptOneRecord(input: {
  subscriberRaw: Uint8Array;
  asPrivate: CryptoKey;
  asRaw: Uint8Array;
  auth: Uint8Array;
  salt: Uint8Array;
  plaintext: Uint8Array;
}): Promise<Uint8Array> {
  const uaKey = await crypto.subtle.importKey(
    "raw",
    copyBuffer(input.subscriberRaw),
    { name: "ECDH", namedCurve: "P-256" },
    false,
    [],
  );
  const shared = new Uint8Array(
    await crypto.subtle.deriveBits({ name: "ECDH", public: uaKey }, input.asPrivate, 256),
  );
  const info = concatBytes([
    utf8Encode("WebPush: info"),
    new Uint8Array([0]),
    input.subscriberRaw,
    input.asRaw,
  ]);
  const ikmKey = await crypto.subtle.importKey("raw", copyBuffer(shared), "HKDF", false, ["deriveBits"]);
  const ikm = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt: copyBuffer(input.auth), info: copyBuffer(info) },
      ikmKey,
      256,
    ),
  );
  const keying = await crypto.subtle.importKey("raw", copyBuffer(ikm), "HKDF", false, ["deriveBits"]);
  const cek = new Uint8Array(
    await crypto.subtle.deriveBits(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: copyBuffer(input.salt),
        info: copyBuffer(utf8Encode("Content-Encoding: aes128gcm\0")),
      },
      keying,
      128,
    ),
  );
  const nonce = new Uint8Array(
    await crypto.subtle.deriveBits(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: copyBuffer(input.salt),
        info: copyBuffer(utf8Encode("Content-Encoding: nonce\0")),
      },
      keying,
      96,
    ),
  );
  const padded = new Uint8Array(input.plaintext.byteLength + 1);
  padded.set(input.plaintext);
  padded[padded.length - 1] = 2;
  const aes = await crypto.subtle.importKey("raw", copyBuffer(cek), { name: "AES-GCM" }, false, ["encrypt"]);
  const record = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: copyBuffer(nonce), tagLength: 128 },
      aes,
      copyBuffer(padded),
    ),
  );
  const header = new Uint8Array(21 + input.asRaw.byteLength);
  header.set(input.salt, 0);
  new DataView(header.buffer).setUint32(16, record.byteLength, false);
  header[20] = input.asRaw.byteLength;
  header.set(input.asRaw, 21);
  return concatBytes([header, record]);
}

function concatBytes(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.byteLength, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.byteLength;
  }
  return out;
}
