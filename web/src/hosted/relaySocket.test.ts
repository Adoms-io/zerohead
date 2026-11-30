import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SyntheticClose } from "../api/problems";
import { DeviceClosed, DeviceRequestError } from "./device";
import { FakeChannel } from "../test/fakeChannel";
import { FramePacer, RelaySocket, closeOf } from "./relaySocket";

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("RelaySocket", () => {
  it("opens when the channel is open, and only then", async () => {
    const channel = new FakeChannel();
    let release!: (c: FakeChannel) => void;
    const socket = new RelaySocket(() => new Promise((resolve) => (release = resolve)));
    const opened = vi.fn();
    socket.onopen = opened;
    await tick();
    expect(socket.readyState).toBe(0);
    expect(opened).not.toHaveBeenCalled();
    release(channel);
    await tick();
    expect(socket.readyState).toBe(1);
    expect(opened).toHaveBeenCalledTimes(1);
  });

  it("sends a message as the pieces of the framing, and a large one in several, in order", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    await tick();
    const big = JSON.stringify({ id: "1", method: "memory.write", params: { body: "z".repeat(2_097_152 - 60) } });
    socket.send('{"id":"0","method":"connect.status"}');
    socket.send(big);
    socket.send('{"id":"2","method":"devices.list"}');
    await tick();
    await tick();
    expect(channel.sent.map((m) => [m[0], m.length])).toEqual([
      [0x00, 37],
      [0x01, 1_048_552],
      [0x01, 1_048_552],
      [0x00, expect.any(Number)],
      [0x00, 35],
    ]);
  });

  it("receives a message larger than one frame, joined, and every small one separately", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    const received: unknown[] = [];
    socket.onmessage = (event) => received.push(event.data);
    await tick();
    const big = JSON.stringify({ id: "1", ok: true, result: { text: "é".repeat(1_500_000) } });
    channel.deliver('{"id":"0","ok":true,"result":{}}');
    channel.deliver(big);
    channel.deliver('{"id":"2","ok":true,"result":{}}');
    await tick();
    await tick();
    expect(received).toEqual(['{"id":"0","ok":true,"result":{}}', big, '{"id":"2","ok":true,"result":{}}']);
  });

  it("delivers what arrived before a close, then closes with the channel's code", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    const received: unknown[] = [];
    const closed = vi.fn();
    socket.onmessage = (event) => received.push(event.data);
    socket.onclose = closed;
    await tick();
    channel.deliver('{"id":"1","ok":true,"result":{}}');
    channel.finish(4401, "unauthorized");
    await tick();
    expect(received).toHaveLength(1);
    expect(closed).toHaveBeenCalledWith({ code: 4401, reason: "unauthorized" });
    expect(socket.readyState).toBe(3);
  });

  it("closes with a protocol error on a malformed message, and closes the channel", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    const closed = vi.fn();
    socket.onclose = closed;
    await tick();
    channel.deliverRaw(new Uint8Array([0x07, 0x41]));
    await tick();
    expect(closed).toHaveBeenCalledWith({ code: 1003, reason: "unsupported_data" });
    expect(channel.closedByApp).toBe(true);
  });

  it("reports why a channel could not be opened, as a close", async () => {
    const closes: unknown[] = [];
    for (const failure of [
      new DeviceClosed(4002, "computer_offline"),
      new DeviceRequestError(401, "unauthenticated", "x"),
      new DeviceRequestError(404, "device_not_found", "x"),
      new DeviceRequestError(403, "device_not_registered", "x"),
      new DeviceRequestError(404, "computer_not_found", "x"),
      new DeviceRequestError(500, "internal_error", "x"),
      new TypeError("Failed to fetch"),
    ]) {
      const socket = new RelaySocket(async () => {
        throw failure;
      });
      socket.onclose = (event) => closes.push(event);
      await tick();
    }
    expect(closes).toEqual([
      { code: 4002, reason: "computer_offline" },
      { code: SyntheticClose.signedOut, reason: "unauthenticated" },
      { code: SyntheticClose.deviceNotFound, reason: "device_not_found" },
      { code: SyntheticClose.deviceNotFound, reason: "device_not_registered" },
      { code: SyntheticClose.computerNotFound, reason: "computer_not_found" },
      { code: SyntheticClose.serviceError, reason: "internal_error" },
      { code: SyntheticClose.network, reason: "network" },
    ]);
    expect(closeOf(new Error("x"))).toEqual({ code: SyntheticClose.network, reason: "network" });
  });

  it("closes a channel that opens after the socket was closed, and says nothing", async () => {
    const channel = new FakeChannel();
    let release!: (c: FakeChannel) => void;
    const socket = new RelaySocket(() => new Promise((resolve) => (release = resolve)));
    const opened = vi.fn();
    socket.onopen = opened;
    socket.close();
    release(channel);
    await tick();
    expect(channel.closedByApp).toBe(true);
    expect(opened).not.toHaveBeenCalled();
  });

  it("refuses to send before it is open and after it ended", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    expect(() => socket.send("{}")).toThrow();
    await tick();
    socket.close();
    expect(() => socket.send("{}")).toThrow();
  });

  it("refuses a request larger than the computer accepts, without sending any of it", async () => {
    const channel = new FakeChannel();
    const socket = new RelaySocket(async () => channel);
    await tick();
    expect(() => socket.send("a".repeat(2 * 1024 * 1024 + 1))).toThrow(RangeError);
    await tick();
    expect(channel.sent).toHaveLength(0);
  });
});

describe("FramePacer", () => {
  let now: number;
  beforeEach(() => {
    vi.useFakeTimers();
    now = 0;
  });
  afterEach(() => vi.useRealTimers());

  it("lets a burst through up to the limit, then holds the rest until the window moves on", async () => {
    const pacer = new FramePacer({ maxFrames: 3, windowMs: 1_000, now: () => now, sleep: (ms) => new Promise((r) => setTimeout(() => { now += ms; r(); }, ms)) });
    const done: number[] = [];
    const run = (n: number) => pacer.take().then(() => done.push(n));
    for (let n = 1; n <= 5; n++) void run(n);
    await vi.advanceTimersByTimeAsync(0);
    expect(done).toEqual([1, 2, 3]);
    await vi.advanceTimersByTimeAsync(999);
    expect(done).toEqual([1, 2, 3]);
    await vi.advanceTimersByTimeAsync(2);
    expect(done).toEqual([1, 2, 3, 4, 5]);
  });

  it("counts the handshake frame, which the library sends itself", async () => {
    const channel = new FakeChannel();
    const pacer = new FramePacer({ maxFrames: 3, windowMs: 1_000, now: () => now, sleep: (ms) => new Promise((r) => setTimeout(() => { now += ms; r(); }, ms)) });
    new RelaySocket(async () => channel, pacer);
    await vi.advanceTimersByTimeAsync(0);
    const done: number[] = [];
    for (let n = 1; n <= 4; n++) void pacer.take().then(() => done.push(n));
    await vi.advanceTimersByTimeAsync(0);
    // Room for three in the window: the handshake and two more.
    expect(done).toEqual([1, 2]);
  });

  it("stays under 60 frames per 10 seconds, so that frames bunched up for up to 10 seconds still stay under the relay's 120", async () => {
    const stamps: number[] = [0]; // the handshake
    const pacer = new FramePacer({ now: () => now, sleep: (ms) => new Promise((r) => setTimeout(() => { now += ms; r(); }, ms)) });
    pacer.record();
    for (let n = 0; n < 700; n++) void pacer.take().then(() => stamps.push(now));
    await vi.advanceTimersByTimeAsync(300_000);
    expect(stamps).toHaveLength(701);
    for (let i = 0; i < stamps.length; i++) {
      const inTenSeconds = stamps.filter((t) => t >= stamps[i]! && t < stamps[i]! + 10_000).length;
      expect(inTenSeconds).toBeLessThan(60);
      // Two windows delayed into one: still under what the relay allows.
      expect(stamps.filter((t) => t >= stamps[i]! && t < stamps[i]! + 20_000).length).toBeLessThan(120);
    }
  });

  it("never lets more than the limit go out in any window of the relay's 10 seconds", async () => {
    const stamps: number[] = [];
    const pacer = new FramePacer({ now: () => now, sleep: (ms) => new Promise((r) => setTimeout(() => { now += ms; r(); }, ms)) });
    for (let n = 0; n < 400; n++) void pacer.take().then(() => stamps.push(now));
    await vi.advanceTimersByTimeAsync(200_000);
    expect(stamps).toHaveLength(400);
    for (let i = 0; i + 119 < stamps.length; i++) {
      // Any 120 consecutive frames take longer than 10 seconds: the relay's limit is never hit.
      expect(stamps[i + 119]! - stamps[i]!).toBeGreaterThan(10_000);
    }
  });

  it("keeps a burst of frames from one big message from being sent in a rush", async () => {
    const channel = new FakeChannel();
    const pacer = new FramePacer({ maxFrames: 3, windowMs: 1_000, now: () => now, sleep: (ms) => new Promise((r) => setTimeout(() => { now += ms; r(); }, ms)) });
    const socket = new RelaySocket(async () => channel, pacer);
    await vi.advanceTimersByTimeAsync(0);
    for (let n = 0; n < 5; n++) socket.send(`{"id":"${n}"}`);
    await vi.advanceTimersByTimeAsync(0);
    expect(channel.sent).toHaveLength(2); // the handshake took the third place
    await vi.advanceTimersByTimeAsync(1_000);
    expect(channel.sent).toHaveLength(5);
  });
});
