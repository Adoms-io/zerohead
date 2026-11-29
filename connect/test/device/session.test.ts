import { describe, expect, it } from "vitest";
import { base64UrlEncode, u64be, utf8Decode, utf8Encode } from "../../device/bytes.js";
import type { DeviceKeyPair } from "../../device/index.js";
import {
  MAX_FRAME_BYTES,
  MAX_PLAINTEXT_BYTES,
  MAX_SEND_SEQ,
  Session,
  startSession,
} from "../../device/session.js";
import deviceVector from "../../protocol/vectors/device-session.json";
import sessionVector from "../../protocol/vectors/session-roundtrip.json";
import { FakeComputer, hex, newComputerKey, suite, toHex } from "./helpers.js";

/** The vector's device key, imported the way a device holds it: non-extractable. */
async function vectorDeviceKey(): Promise<DeviceKeyPair> {
  const publicRaw = hex(deviceVector.device_public_key_hex);
  const algorithm = { name: "ECDH", namedCurve: "P-256" };
  const jwk = {
    kty: "EC",
    crv: "P-256",
    x: base64UrlEncode(publicRaw.slice(1, 33)),
    y: base64UrlEncode(publicRaw.slice(33)),
  };
  return {
    publicKey: await crypto.subtle.importKey("jwk", jwk, algorithm, true, []),
    privateKey: await crypto.subtle.importKey(
      "jwk",
      { ...jwk, d: base64UrlEncode(hex(deviceVector.device_private_key_hex)) },
      algorithm,
      false,
      ["deriveBits"],
    ),
  };
}

describe("committed vectors", () => {
  it("reproduces device-session.json byte for byte: handshake, then each device frame", async () => {
    const { handshake, session } = await startSession({
      deviceKey: await vectorDeviceKey(),
      computerPublicKey: hex(deviceVector.computer_public_key_hex),
      computerId: deviceVector.computer_id,
      accessPass: deviceVector.access_pass,
      ephemeralIkm: hex(deviceVector.ephemeral_ikm_hex),
    });
    expect(toHex(handshake)).toBe(deviceVector.handshake_wire_frame_hex);
    for (const message of deviceVector.device_to_computer_messages) {
      const frame = await session.seal(utf8Encode(message.plaintext_utf8));
      expect(toHex(frame)).toBe(message.wire_frame_hex);
    }
    for (const message of deviceVector.computer_to_device_messages) {
      expect(utf8Decode(await session.open(hex(message.wire_frame_hex)))).toBe(
        message.plaintext_utf8,
      );
    }
  });

  it("opens the computer frames of session-roundtrip.json with its exported key", async () => {
    const session = await Session.fromExporter(
      hex(sessionVector.exporter.c2d_key_hex),
      hex(sessionVector.exporter.c2d_base_nonce_hex),
    );
    for (const message of sessionVector.computer_to_device_messages) {
      expect(utf8Decode(await session.open(hex(message.wire_frame_hex)))).toBe(
        message.plaintext_utf8,
      );
    }
  });

  it("lays Message 0 out as version, enc, device key, ciphertext", async () => {
    const frame = hex(deviceVector.handshake_wire_frame_hex);
    expect(frame[0]).toBe(0x01);
    expect(frame[1]).toBe(0x04);
    expect(toHex(frame.slice(66, 131))).toBe(deviceVector.device_public_key_hex);
    expect(frame.byteLength).toBe(131 + utf8Encode(deviceVector.handshake_plaintext_utf8).length + 16);
    const computer = await suite.kem.deriveKeyPair(hex(deviceVector.computer_ikm_hex));
    const accepted = await FakeComputer.accept(computer.privateKey, deviceVector.computer_id, frame);
    expect(accepted.handshakePlaintext).toBe(deviceVector.handshake_plaintext_utf8);
  });
});

describe("session", () => {
  async function pair() {
    const computerKey = await newComputerKey();
    const deviceKey = (await crypto.subtle.generateKey(
      { name: "ECDH", namedCurve: "P-256" },
      false,
      ["deriveBits"],
    )) as DeviceKeyPair;
    const { handshake, session } = await startSession({
      deviceKey,
      computerPublicKey: computerKey.raw,
      computerId: "computer-1",
      accessPass: "pass",
    });
    const computer = await FakeComputer.accept(computerKey.pair.privateKey, "computer-1", handshake);
    return { session, computer };
  }

  it("uses a fresh ephemeral key for every handshake", async () => {
    const computerKey = await newComputerKey();
    const deviceKey = await vectorDeviceKey();
    const input = { deviceKey, computerPublicKey: computerKey.raw, computerId: "c", accessPass: "p" };
    const first = (await startSession(input)).handshake;
    const second = (await startSession(input)).handshake;
    expect(toHex(first.slice(1, 66))).not.toBe(toHex(second.slice(1, 66)));
    expect(toHex(first.slice(66, 131))).toBe(toHex(second.slice(66, 131)));
  });

  it("rejects a computer key that is not a point on the curve", async () => {
    const deviceKey = await vectorDeviceKey();
    const offCurve = new Uint8Array(65).fill(0x01);
    offCurve[0] = 0x04;
    for (const computerPublicKey of [offCurve, new Uint8Array(64), new Uint8Array(0)]) {
      await expect(
        startSession({ deviceKey, computerPublicKey, computerId: "c", accessPass: "p" }),
      ).rejects.toThrow();
    }
  });

  it("numbers device frames from 1 and keeps the order when sends overlap", async () => {
    const { session, computer } = await pair();
    const frames = await Promise.all(
      Array.from({ length: 20 }, (_, i) => session.seal(utf8Encode(`message ${i}`))),
    );
    for (const [i, frame] of frames.entries()) {
      expect(new DataView(frame.buffer).getBigUint64(0)).toBe(BigInt(i + 1));
      expect(await computer.open(frame)).toBe(`message ${i}`);
    }
  });

  it("opens computer frames that arrive faster than they can be decrypted", async () => {
    const { session, computer } = await pair();
    const frames = [];
    for (let i = 0; i < 20; i++) frames.push(await computer.seal(i, `reply ${i}`));
    const opened = await Promise.all(frames.map((frame) => session.open(frame)));
    expect(opened.map(utf8Decode)).toEqual(frames.map((_, i) => `reply ${i}`));
  });

  it("accepts the largest message and refuses one byte more without ending the session", async () => {
    const { session, computer } = await pair();
    await expect(session.seal(new Uint8Array(MAX_PLAINTEXT_BYTES + 1))).rejects.toThrow(RangeError);
    const frame = await session.seal(new Uint8Array(MAX_PLAINTEXT_BYTES));
    expect(frame.byteLength).toBe(MAX_FRAME_BYTES);
    expect((await computer.open(frame)).length).toBe(MAX_PLAINTEXT_BYTES);
  });

  it.each([
    ["a flipped ciphertext bit", async (c: FakeComputer) => flip(await c.seal(0, "x"), 9)],
    ["a flipped tag bit", async (c: FakeComputer) => flip(await c.seal(0, "x"), -1)],
    ["a sequence number ahead of the expected one", (c: FakeComputer) => c.seal(1, "x")],
    ["a frame sealed under another protocol version", (c: FakeComputer) => c.seal(0, "x", 0x02)],
    ["a frame sealed for the other direction", (c: FakeComputer) => c.seal(0, "x", 0x01, 0x00)],
    ["a frame too short to hold a tag", async () => new Uint8Array(23)],
    ["an empty frame", async () => new Uint8Array(0)],
  ])("refuses %s with 4400 and then refuses everything", async (_name, build) => {
    const { session, computer } = await pair();
    await expect(session.open(await build(computer))).rejects.toMatchObject({ code: 4400 });
    // The session is wiped: even the frame that would have been valid is refused.
    await expect(session.open(await computer.seal(0, "valid"))).rejects.toMatchObject({ code: 4400 });
    await expect(session.seal(utf8Encode("after"))).rejects.toMatchObject({ code: 4400 });
  });

  it("refuses a replayed frame and a reordered frame", async () => {
    const replay = await pair();
    const first = await replay.computer.seal(0, "first");
    expect(utf8Decode(await replay.session.open(first))).toBe("first");
    await expect(replay.session.open(first)).rejects.toMatchObject({ code: 4400 });

    const reorder = await pair();
    const zero = await reorder.computer.seal(0, "zero");
    const one = await reorder.computer.seal(1, "one");
    await expect(reorder.session.open(one)).rejects.toMatchObject({ code: 4400 });
    await expect(reorder.session.open(zero)).rejects.toMatchObject({ code: 4400 });
  });

  // PROTOCOL.md §7.6: a sequence number never wraps past 2^64 - 1.
  const MAX_SEQ = (1n << 64n) - 1n;
  const force = (session: Session, field: "sendSeq" | "receiveSeq", value: bigint) => {
    (session as unknown as Record<string, bigint>)[field] = value;
  };

  it("opens the frame numbered 2^64 - 1 and then refuses everything, including sequence 0", async () => {
    const { session, computer } = await pair();
    force(session, "receiveSeq", MAX_SEQ);
    expect(utf8Decode(await session.open(await computer.seal(MAX_SEQ, "the last one")))).toBe(
      "the last one",
    );
    // A wrapped counter would accept this frame, under a nonce that was already used.
    await expect(session.open(await computer.seal(0, "wrapped"))).rejects.toMatchObject({
      code: 4400,
    });
    await expect(session.seal(utf8Encode("after"))).rejects.toMatchObject({ code: 4400 });
  });

  it("seals the frame numbered 2^53 - 1, its last, and then refuses to seal another", async () => {
    const { session, computer } = await pair();
    expect(MAX_SEND_SEQ).toBe(2n ** 53n - 1n);
    force(session, "sendSeq", MAX_SEND_SEQ);
    const last = await session.seal(utf8Encode("the last one"));
    expect(toHex(last.slice(0, 8))).toBe("001fffffffffffff");
    await expect(session.seal(utf8Encode("one too many"))).rejects.toMatchObject({ code: 4400 });
    // The session is over in both directions.
    await expect(session.open(await computer.seal(0, "reply"))).rejects.toMatchObject({ code: 4400 });
  });

  it("ends the session when the HPKE library itself reaches its message limit", async () => {
    const { session, computer } = await pair();
    // The library's own counter, driven to the point where it refuses to go on.
    const hpke = (session as unknown as { sender: { _ctx: { seq: number } } }).sender;
    hpke._ctx.seq = Number.MAX_SAFE_INTEGER + 1;
    await expect(session.seal(utf8Encode("refused by the library"))).rejects.toMatchObject({
      code: 4400,
    });
    await expect(session.seal(utf8Encode("after"))).rejects.toMatchObject({ code: 4400 });
    await expect(session.open(await computer.seal(0, "reply"))).rejects.toMatchObject({ code: 4400 });
  });

  it("refuses to encode a number that does not fit in 64 bits", () => {
    expect(() => u64be(MAX_SEQ + 1n)).toThrow(RangeError);
    expect(() => u64be(-1n)).toThrow(RangeError);
    expect(toHex(u64be(MAX_SEQ))).toBe("ffffffffffffffff");
  });

  it("refuses a frame over 1 MiB with 1009", async () => {
    const { session } = await pair();
    await expect(session.open(new Uint8Array(MAX_FRAME_BYTES + 1))).rejects.toMatchObject({
      code: 1009,
      reason: "message_too_big",
    });
  });
});

function flip(frame: Uint8Array, index: number): Uint8Array {
  const out = frame.slice();
  const at = index < 0 ? out.length + index : index;
  out[at] = out[at]! ^ 0x01;
  return out;
}
