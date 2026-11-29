import { describe, expect, it, vi } from "vitest";
import { base64UrlDecode, utf8Decode, utf8Encode } from "../../device/bytes.js";
import {
  CloseCodes,
  CloseReasons,
  DeviceClient,
  DeviceClosed,
  DeviceRequestError,
  MAX_PLAINTEXT_BYTES,
  MemoryKeyStore,
  MemoryPinStore,
} from "../../device/index.js";
import {
  connect,
  fakeClient,
  FakeComputer,
  FakeSocket,
  newComputerKey,
  passFor,
} from "./helpers.js";

describe("opening a channel", () => {
  it("connects to the relay route and sends Message 0 first", async () => {
    const { socket, computer, pass } = await connect("computer-1");
    expect(socket.url).toBe("wss://connect.example/v1/relay/device/computer-1?device_id=device-1");
    expect(socket.binaryType).toBe("arraybuffer");
    expect(socket.sent).toHaveLength(1);
    expect(JSON.parse(computer.handshakePlaintext)).toEqual({ access_pass: pass.token });
  });

  it("uses ws: for an http: service and fetches a pass when none is given", async () => {
    const key = await newComputerKey();
    const sockets: FakeSocket[] = [];
    const requests: Array<{ url: string; body: unknown }> = [];
    const client = fakeClient(sockets, {
      baseUrl: "http://127.0.0.1:8787",
      fetch: (async (url: string, init: RequestInit) => {
        requests.push({ url, body: JSON.parse(String(init.body)) });
        return Response.json(passFor("c 1", key.raw));
      }) as unknown as typeof fetch,
    });
    await client.connect({ computerId: "c 1", deviceId: "d/1" });
    expect(requests).toEqual([
      { url: "http://127.0.0.1:8787/v1/computers/c%201/access-pass", body: { device_id: "d/1" } },
    ]);
    expect(sockets[0]!.url).toBe("ws://127.0.0.1:8787/v1/relay/device/c%201?device_id=d%2F1");
  });

  it("rejects with the close code when the relay closes before the socket opens", async () => {
    const key = await newComputerKey();
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { autoOpen: false });
    const opening = client.connect({
      computerId: "c",
      deviceId: "d",
      accessPass: passFor("c", key.raw),
    });
    await vi.waitFor(() => expect(sockets).toHaveLength(1));
    sockets[0]!.remoteClose(1006);
    await expect(opening).rejects.toMatchObject({ name: "DeviceClosed", code: 1006 });
    expect(sockets[0]!.sent).toHaveLength(0);
  });

  it("treats a connect that timed out as over: a late open sends and pins nothing", async () => {
    const key = await newComputerKey();
    const pins = new MemoryPinStore();
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { autoOpen: false, connectTimeoutMs: 20, pins });
    await expect(
      client.connect({ computerId: "c", deviceId: "d", accessPass: passFor("c", key.raw) }),
    ).rejects.toMatchObject({ code: 1006, reason: "connect_timeout" });
    const socket = sockets[0]!;
    const closesAfterTimeout = socket.closes.length;
    socket.emit("open");
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(socket.sent).toHaveLength(0);
    expect(await pins.get("c")).toBeNull();
    expect(socket.closes.length).toBeGreaterThan(closesAfterTimeout);
  });

  it("rejects, and does not hang, when the handshake cannot be sent", async () => {
    const key = await newComputerKey();
    const pins = new MemoryPinStore();
    const sockets: FakeSocket[] = [];
    const client = new DeviceClient({
      baseUrl: "https://connect.example",
      keyStore: new MemoryKeyStore(),
      pins,
      connectTimeoutMs: 200,
      webSocket: (url) => {
        const socket = new FakeSocket(url);
        socket.failSend = true;
        sockets.push(socket);
        queueMicrotask(() => socket.emit("open"));
        return socket;
      },
    });
    await expect(
      client.connect({ computerId: "c", deviceId: "d", accessPass: passFor("c", key.raw) }),
    ).rejects.toMatchObject({ name: "DeviceClosed", code: 1006, reason: "send_failed" });
    expect(await pins.get("c")).toBeNull();
    expect(sockets[0]!.closes).toHaveLength(1);
  });

  it("gives up when the socket does not open in time", async () => {
    const key = await newComputerKey();
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { autoOpen: false, connectTimeoutMs: 20 });
    await expect(
      client.connect({ computerId: "c", deviceId: "d", accessPass: passFor("c", key.raw) }),
    ).rejects.toMatchObject({ code: 1006, reason: "connect_timeout" });
    expect(sockets[0]!.closes).toEqual([{ code: undefined, reason: undefined }]);
  });
});

describe("the computer's public key", () => {
  it("is pinned on first use and accepted again", async () => {
    const key = await newComputerKey();
    const pins = new MemoryPinStore();
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { pins });
    const pass = passFor("computer-1", key.raw);
    await client.connect({ computerId: "computer-1", deviceId: "d", accessPass: pass });
    expect(Array.from((await pins.get("computer-1"))!)).toEqual(Array.from(key.raw));
    await client.connect({ computerId: "computer-1", deviceId: "d", accessPass: pass });
    expect(sockets).toHaveLength(2);
  });

  it("is refused with 4400 when it differs from the pin, before any socket is opened", async () => {
    const pinned = await newComputerKey();
    const other = await newComputerKey();
    const pins = new MemoryPinStore();
    await pins.pin("computer-1", pinned.raw);
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { pins });
    await expect(
      client.connect({
        computerId: "computer-1",
        deviceId: "d",
        accessPass: passFor("computer-1", other.raw),
      }),
    ).rejects.toMatchObject({ code: 4400, reason: "computer_key_mismatch" });
    expect(sockets).toHaveLength(0);
    expect(Array.from((await pins.get("computer-1"))!)).toEqual(Array.from(pinned.raw));
  });

  it.each([
    ["not base64url", "not base64url!"],
    ["too short", "BAAA"],
    ["not on the curve", `BA${"E".repeat(85)}`],
  ])("is refused with 4400 when it is %s, and nothing is pinned", async (_name, encoded) => {
    const pins = new MemoryPinStore();
    const sockets: FakeSocket[] = [];
    const client = fakeClient(sockets, { pins });
    const pass = { ...passFor("c", new Uint8Array(65)), computer_public_key: encoded };
    await expect(
      client.connect({ computerId: "c", deviceId: "d", accessPass: pass }),
    ).rejects.toMatchObject({ code: 4400, reason: "invalid_computer_key" });
    expect(sockets).toHaveLength(0);
    expect(await pins.get("c")).toBeNull();
  });
});

describe("messages", () => {
  it("sends a request and receives the answer and an unsolicited message, in order", async () => {
    const { channel, socket, computer } = await connect();
    await channel.send(utf8Encode("request"));
    expect(await computer.open(socket.sent[1] as Uint8Array)).toBe("request");
    socket.binary(await computer.seal(0, "answer"));
    socket.binary(await computer.seal(1, "notice"));
    expect(utf8Decode(await channel.receive())).toBe("answer");
    expect(utf8Decode(await channel.receive())).toBe("notice");
  });

  it("keeps a burst of replies in order and stays open", async () => {
    const { channel, socket, computer } = await connect();
    const waiting = channel.receive();
    for (let i = 0; i < 25; i++) socket.binary(await computer.seal(i, `reply ${i}`));
    expect(utf8Decode(await waiting)).toBe("reply 0");
    for (let i = 1; i < 25; i++) expect(utf8Decode(await channel.receive())).toBe(`reply ${i}`);
    expect(socket.closes).toEqual([]);
  });

  it("puts overlapping sends on the wire in call order", async () => {
    const { channel, socket, computer } = await connect();
    await Promise.all(Array.from({ length: 25 }, (_, i) => channel.send(utf8Encode(`m${i}`))));
    for (let i = 0; i < 25; i++) {
      expect(await computer.open(socket.sent[i + 1] as Uint8Array)).toBe(`m${i}`);
    }
  });

  it("rejects a message that is too large and leaves the channel usable", async () => {
    const { channel, socket, computer } = await connect();
    await expect(channel.send(new Uint8Array(MAX_PLAINTEXT_BYTES + 1))).rejects.toThrow(RangeError);
    await channel.send(utf8Encode("still here"));
    expect(await computer.open(socket.sent[1] as Uint8Array)).toBe("still here");
  });

  it("ends the channel when a frame cannot be put on the socket", async () => {
    const { channel, socket } = await connect();
    socket.failSend = true;
    const failed = await channel.send(utf8Encode("lost")).catch((err: unknown) => err);
    expect(failed).toMatchObject({ name: "DeviceClosed", code: 1006, reason: "send_failed" });
    expect(await channel.closed).toBe(failed);
    // The channel is over: no later frame can go out under a sequence number that skipped one.
    socket.failSend = false;
    await expect(channel.send(utf8Encode("after"))).rejects.toBe(failed);
    expect(socket.sent).toHaveLength(1);
    expect(socket.closes).toHaveLength(1);
  });

  it("ends the channel when the keepalive answer cannot be sent", async () => {
    const { channel, socket } = await connect();
    socket.failSend = true;
    socket.text("ping");
    expect(await channel.closed).toMatchObject({ code: 1006, reason: "send_failed" });
  });

  it("answers the keepalive ping, ignores pong, and delivers nothing for either", async () => {
    const { channel, socket, computer } = await connect();
    socket.text("ping");
    socket.text("pong");
    expect(socket.sent.slice(1)).toEqual(["pong"]);
    socket.binary(await computer.seal(0, "after"));
    expect(utf8Decode(await channel.receive())).toBe("after");
  });
});

describe("refusals", () => {
  async function refused(deliver: (socket: FakeSocket, computer: FakeComputer) => Promise<void>) {
    const { channel, socket, computer } = await connect();
    const pending = channel.receive();
    await deliver(socket, computer);
    const end = await channel.closed;
    await expect(pending).rejects.toBe(end);
    await expect(channel.receive()).rejects.toBe(end);
    await expect(channel.send(utf8Encode("after"))).rejects.toBe(end);
    // Nothing is sent after the refusal, and a valid frame is no longer opened.
    const sentBefore = socket.sent.length;
    socket.binary(await computer.seal(0, "late"));
    expect(socket.sent.length).toBe(sentBefore);
    return { end, socket };
  }

  it.each([
    ["a tampered frame", async (c: FakeComputer) => tamper(await c.seal(0, "x"))],
    ["a frame with a sequence gap", (c: FakeComputer) => c.seal(3, "x")],
    ["a frame under the wrong version", (c: FakeComputer) => c.seal(0, "x", 0x02)],
    ["a truncated frame", async () => new Uint8Array(12)],
  ])("closes with 4400 on %s", async (_name, build) => {
    const { end, socket } = await refused(async (s, c) => s.binary(await build(c)));
    expect(end).toMatchObject({ code: 4400, reason: "decryption_failed" });
    expect(socket.closes).toEqual([{ code: 4400, reason: "decryption_failed" }]);
  });

  it("closes with 4400 on a replayed frame after delivering it once", async () => {
    const { channel, socket, computer } = await connect();
    const frame = await computer.seal(0, "once");
    socket.binary(frame);
    socket.binary(frame);
    expect(utf8Decode(await channel.receive())).toBe("once");
    expect(await channel.closed).toMatchObject({ code: 4400 });
    await expect(channel.receive()).rejects.toMatchObject({ code: 4400 });
  });

  it("reports 1009 for an oversized frame and closes the socket with a code a browser may send", async () => {
    const { end, socket } = await refused(async (s) => s.binary(new Uint8Array(1_048_577)));
    expect(end).toMatchObject({ code: 1009, reason: "message_too_big" });
    expect(socket.closes).toEqual([{ code: 4400, reason: "message_too_big" }]);
  });

  it("reports 1003 for a text frame that is not a keepalive", async () => {
    const { end, socket } = await refused(async (s) => s.text("hello"));
    expect(end).toMatchObject({ code: 1003, reason: "unsupported_data" });
    expect(socket.closes).toEqual([{ code: 4400, reason: "unsupported_data" }]);
  });

  it("reports 1003 for a binary frame that is not an ArrayBuffer", async () => {
    const { end } = await refused(async (s) => s.emit("message", { data: new Blob(["x"]) }));
    expect(end.code).toBe(1003);
  });
});

describe("close codes", () => {
  it.each(Object.entries(CloseCodes))("surfaces %s (%i) from the relay", async (_name, code) => {
    const { channel, socket } = await connect();
    const pending = channel.receive();
    socket.remoteClose(code, "from the relay");
    const end = await channel.closed;
    expect(end).toBeInstanceOf(DeviceClosed);
    expect(end).toMatchObject({ code, reason: "from the relay" });
    await expect(pending).rejects.toBe(end);
    await expect(channel.send(utf8Encode("x"))).rejects.toBe(end);
    // The peer closed; the device does not send a close of its own.
    expect(socket.closes).toEqual([]);
  });

  it("fills in the documented reason when the close frame carries none", async () => {
    for (const [code, reason] of Object.entries(CloseReasons)) {
      const { channel, socket } = await connect();
      socket.remoteClose(Number(code));
      expect(await channel.closed).toMatchObject({ code: Number(code), reason });
    }
  });

  it("reports 1006 when the socket drops without a close frame", async () => {
    const { channel, socket } = await connect();
    socket.remoteClose(1006);
    expect(await channel.closed).toMatchObject({ code: 1006 });
  });

  it("delivers every message that arrived before the close, then reports the close", async () => {
    const { channel, socket, computer } = await connect();
    const first = await computer.seal(0, "next to last");
    const second = await computer.seal(1, "last words");
    // All three events arrive back to back: neither frame is decrypted yet when the close lands.
    socket.binary(first);
    socket.binary(second);
    socket.remoteClose(4002, "bye");
    await expect(channel.send(utf8Encode("too late"))).rejects.toMatchObject({ code: 4002 });
    expect(utf8Decode(await channel.receive())).toBe("next to last");
    expect(utf8Decode(await channel.receive())).toBe("last words");
    await expect(channel.receive()).rejects.toMatchObject({ code: 4002, reason: "bye" });
    expect(await channel.closed).toMatchObject({ code: 4002, reason: "bye" });
    expect(socket.sent).toHaveLength(1);
  });

  it("hands a message that arrived before the close to a reader that was already waiting", async () => {
    const { channel, socket, computer } = await connect();
    const waiting = channel.receive();
    socket.binary(await computer.seal(0, "last words"));
    socket.remoteClose(1000, "bye");
    expect(utf8Decode(await waiting)).toBe("last words");
    expect(await channel.closed).toMatchObject({ code: 1000, reason: "bye" });
  });

  it("still fails closed when a frame that arrived before the close does not decrypt", async () => {
    const { channel, socket, computer } = await connect();
    socket.binary(await computer.seal(0, "good"));
    socket.binary(tamper(await computer.seal(1, "bad")));
    socket.remoteClose(1000, "bye");
    expect(utf8Decode(await channel.receive())).toBe("good");
    await expect(channel.receive()).rejects.toMatchObject({ code: 4400 });
    expect(await channel.closed).toMatchObject({ code: 4400, reason: "decryption_failed" });
  });

  it("closes normally when the application asks, and only once", async () => {
    const { channel, socket } = await connect();
    channel.close();
    channel.close();
    socket.remoteClose(1000);
    expect(await channel.closed).toMatchObject({ code: 1000, reason: "normal_closure" });
    expect(socket.closes).toEqual([{ code: 1000, reason: "normal_closure" }]);
  });
});

describe("account calls", () => {
  function recordingClient(respond: () => Response, sessionToken?: string) {
    const calls: Array<{ url: string; init: RequestInit & { credentials?: string } }> = [];
    const client = new DeviceClient({
      baseUrl: "https://connect.example/",
      keyStore: new MemoryKeyStore(),
      ...(sessionToken ? { sessionToken } : {}),
      fetch: (async (url: string, init: RequestInit) => {
        calls.push({ url, init });
        return respond();
      }) as unknown as typeof fetch,
    });
    return { client, calls };
  }

  it("registers the device's own public key with a bearer token", async () => {
    const device = { id: "device-1", name: "phone" };
    const { client, calls } = recordingClient(() => Response.json({ device }, { status: 201 }), "tok");
    expect(await client.register("phone")).toEqual(device);
    expect(calls[0]!.url).toBe("https://connect.example/v1/devices");
    expect(calls[0]!.init.method).toBe("POST");
    expect(calls[0]!.init.headers).toEqual({
      authorization: "Bearer tok",
      "content-type": "application/json",
    });
    expect(calls[0]!.init.credentials).toBeUndefined();
    const body = JSON.parse(String(calls[0]!.init.body));
    expect(body.name).toBe("phone");
    expect(body.public_key).toHaveLength(87);
    expect(Array.from(base64UrlDecode(body.public_key))).toEqual(Array.from(await client.publicKey()));
  });

  it("relies on the session cookie when no token is given", async () => {
    const { client, calls } = recordingClient(() => Response.json({ computers: [] }));
    expect(await client.listComputers()).toEqual([]);
    expect(calls[0]!.url).toBe("https://connect.example/v1/computers");
    expect(calls[0]!.init.credentials).toBe("include");
    expect(calls[0]!.init.headers).toEqual({});
  });

  it("registers only the endpoint URL of a push subscription", async () => {
    const { client, calls } = recordingClient(() => Response.json({}), "tok");
    await client.setPushSubscription("device-1", "https://fcm.googleapis.com/fcm/send/abc");
    expect(calls[0]!.url).toBe("https://connect.example/v1/devices/device-1/push-subscription");
    expect(calls[0]!.init.method).toBe("PUT");
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({
      endpoint: "https://fcm.googleapis.com/fcm/send/abc",
    });
  });

  it("turns the service's error envelope into DeviceRequestError", async () => {
    const { client } = recordingClient(
      () =>
        Response.json(
          { error: { code: "plan_limit_exceeded", message: "Your free plan allows at most 1 device(s)" } },
          { status: 403 },
        ),
      "tok",
    );
    const error = await client.register("phone").catch((err: unknown) => err);
    expect(error).toBeInstanceOf(DeviceRequestError);
    expect(error).toMatchObject({
      status: 403,
      code: "plan_limit_exceeded",
      message: "Your free plan allows at most 1 device(s)",
    });
  });

  it("reports a failure that has no JSON body, and a malformed access pass", async () => {
    const plain = recordingClient(() => new Response("bad gateway", { status: 502 }), "tok");
    await expect(plain.client.listComputers()).rejects.toMatchObject({
      status: 502,
      code: "request_failed",
    });
    const malformed = recordingClient(() => Response.json({ token: 7 }), "tok");
    await expect(malformed.client.fetchAccessPass("c", "d")).rejects.toMatchObject({
      code: "invalid_response",
    });
  });
});

function tamper(frame: Uint8Array): Uint8Array {
  const out = frame.slice();
  out[out.length - 1] = out[out.length - 1]! ^ 0x80;
  return out;
}
