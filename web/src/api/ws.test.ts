import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { ApiError } from "./types";
import type { EventFrame } from "./types";
import { ZeroheadClient } from "./ws";

describe("ZeroheadClient", () => {
  let sockets: FakeWebSocket[];

  beforeEach(() => {
    vi.useFakeTimers();
    sockets = [];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function createClient(
    overrides: Partial<ConstructorParameters<typeof ZeroheadClient>[0]> = {},
  ) {
    return new ZeroheadClient({
      url: "ws://localhost:4747/ws",
      baseReconnectMs: 100,
      maxReconnectMs: 800,
      requestTimeoutMs: 1_000,
      stableConnectionMs: 5_000,
      jitterRatio: 0,
      createSocket: () => {
        const ws = new FakeWebSocket();
        sockets.push(ws);
        return ws;
      },
      ...overrides,
    });
  }

  async function openAndAuth(ws: FakeWebSocket, authId = "1") {
    ws.triggerOpen();
    ws.replyOk(authId, { device: SAMPLE_DEVICE });
    await Promise.resolve();
    await Promise.resolve();
  }

  it("sends auth.login first before flushing queued RPC requests", async () => {
    const client = createClient();
    client.connect("tok-123");

    const listPromise = client.rpc("companies.list");
    expect(sockets).toHaveLength(1);
    const ws = sockets[0]!;
    expect(ws.sent).toHaveLength(0);

    ws.triggerOpen();
    expect(ws.sent).toHaveLength(1);
    expect(ws.sent[0]).toEqual({
      id: "1",
      method: "auth.login",
      params: { token: "tok-123" },
    });

    ws.replyOk("1", { device: SAMPLE_DEVICE });
    await Promise.resolve();
    await Promise.resolve();

    expect(client.getSnapshot().state).toBe("connected");
    expect(client.getSnapshot().device).toEqual(SAMPLE_DEVICE);
    expect(ws.sent).toHaveLength(2);
    expect(ws.sent[1]).toEqual({ id: "2", method: "companies.list" });

    ws.replyOk("2", { companies: [] });
    await expect(listPromise).resolves.toEqual({ companies: [] });
  });

  it("allows local transcription to finish within its two-minute deadline", async () => {
    const client = createClient();
    client.connect("tok-123");
    const ws = sockets[0]!;
    await openAndAuth(ws);
    const finish = client.rpc("capture.audio_finish", { upload_id: "u" });
    vi.advanceTimersByTime(120_000);
    ws.replyOk("2", { transcript: "Done", people_matches: [] });
    await expect(finish).resolves.toMatchObject({ transcript: "Done" });
  });

  it("times out an unanswered capture.audio_finish at 130 seconds", async () => {
    const client = createClient();
    client.connect("tok-123");
    await openAndAuth(sockets[0]!);
    const rejected = vi.fn();
    const finish = client.rpc("capture.audio_finish", { upload_id: "u" }).catch(rejected);
    await vi.advanceTimersByTimeAsync(129_999);
    expect(rejected).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    await finish;
    expect(rejected).toHaveBeenCalledWith(expect.objectContaining({
      message: expect.stringContaining("capture.audio_finish timed out"),
    }));
  });

  it("matches out-of-order responses to requests by id and surfaces RpcError", async () => {
    const client = createClient();
    client.connect("tok-123");
    const ws = sockets[0]!;
    await openAndAuth(ws);

    const first = client.rpc("companies.list");
    const second = client.rpc("companies.get", { company_id: "missing" });

    expect(ws.sent[1]?.id).toBe("2");
    expect(ws.sent[2]?.id).toBe("3");

    ws.replyError("3", "not_found", "company missing not found");
    ws.replyOk("2", {
      companies: [{ id: "c1", name: "Acme", created_at: 1, updated_at: 1 }],
    });

    await expect(first).resolves.toEqual({
      companies: [{ id: "c1", name: "Acme", created_at: 1, updated_at: 1 }],
    });
    await expect(second).rejects.toThrowError(ApiError);
    await expect(second).rejects.toMatchObject({
      code: "not_found",
      message: "company missing not found",
    });
  });

  it("delivers EventFrame notifications and ignores malformed frames", async () => {
    const client = createClient();
    const received: EventFrame[] = [];
    client.onEvent((frame) => received.push(frame));

    client.connect("tok-123");
    const ws = sockets[0]!;
    await openAndAuth(ws);

    // Malformed / unknown frames must not throw
    ws.triggerRawMessage("not-json{{{");
    ws.triggerRawMessage("null");
    ws.triggerMessage({ hello: "world" });
    ws.triggerMessage({ id: "999", ok: true, result: {} });

    const event: EventFrame = {
      company_id: "c1",
      seq: 1,
      event: "company.created",
      data: {
        company: { id: "c1", name: "Acme", created_at: 10, updated_at: 10 },
      },
    };
    ws.triggerMessage(event);

    expect(received).toEqual([event]);
  });

  it("reconnects with backoff, re-authenticates, and re-subscribes active companies", async () => {
    const client = createClient();
    const reconnectSpy = vi.fn();
    client.onReconnect(reconnectSpy);

    client.subscribeCompany("comp-1");
    client.connect("tok-123");

    const ws1 = sockets[0]!;
    await openAndAuth(ws1);

    expect(ws1.sent[1]).toEqual({
      id: "2",
      method: "events.subscribe",
      params: { company_id: "comp-1" },
    });
    ws1.replyOk("2", {});

    client.subscribeCompany("comp-2");
    client.unsubscribeCompany("comp-1");
    expect(ws1.sent[2]).toMatchObject({
      method: "events.subscribe",
      params: { company_id: "comp-2" },
    });
    expect(ws1.sent[3]).toMatchObject({
      method: "events.unsubscribe",
      params: { company_id: "comp-1" },
    });

    ws1.triggerClose();
    expect(client.getSnapshot().state).toBe("reconnecting");
    expect(client.getSnapshot().reconnectAttempt).toBe(1);

    // Queue a request while reconnecting — must be flushed only after auth.login
    const queuedPromise = client.rpc("companies.list");

    vi.advanceTimersByTime(100);
    expect(sockets).toHaveLength(2);

    const ws2 = sockets[1]!;
    ws2.triggerOpen();
    expect(ws2.sent).toHaveLength(1);
    expect(ws2.sent[0]).toMatchObject({
      method: "auth.login",
      params: { token: "tok-123" },
    });

    ws2.replyOk(ws2.sent[0]!.id, { device: SAMPLE_DEVICE });
    await Promise.resolve();
    await Promise.resolve();

    expect(client.getSnapshot().state).toBe("connected");
    expect(reconnectSpy).toHaveBeenCalledTimes(1);

    // Re-subscribe precedes flushed queued requests
    expect(ws2.sent[1]).toMatchObject({
      method: "events.subscribe",
      params: { company_id: "comp-2" },
    });
    expect(ws2.sent[2]).toMatchObject({
      method: "companies.list",
    });

    ws2.replyOk(ws2.sent[2]!.id, { companies: [] });
    await expect(queuedPromise).resolves.toEqual({ companies: [] });
  });

  it("rejects in-flight requests on socket drop without re-sending them and warns on mutations", async () => {
    const client = createClient();
    client.connect("tok-123");
    const ws1 = sockets[0]!;
    await openAndAuth(ws1);

    const readCall = client.rpc("companies.list");
    const mutateCall = client.rpc("tasks.create", {
      company_id: "c1",
      title: "Do not duplicate",
    });

    ws1.triggerClose();

    await expect(readCall).rejects.toThrow(/Connection lost/i);
    await expect(mutateCall).rejects.toThrow(/may have been saved/i);

    // Reconnect and verify neither dropped request is re-sent
    vi.advanceTimersByTime(100);
    const ws2 = sockets[1]!;
    await openAndAuth(ws2, ws2.sent[0]?.id ?? "4");
    expect(ws2.sent.map((f) => f.method)).toEqual(["auth.login"]);
  });

  it("rejects timed-out in-flight and queued requests with appropriate messages", async () => {
    const client = createClient({ requestTimeoutMs: 500 });
    client.connect("tok-123");

    // Queued while still connecting (never sent over the wire)
    const queued = client.rpc("tasks.create", {
      company_id: "c1",
      title: "Queued task",
    });
    vi.advanceTimersByTime(500);
    await expect(queued).rejects.toThrow(/was not sent/i);

    // In-flight after connected
    const ws = sockets[0]!;
    await openAndAuth(ws);
    const inFlightMutate = client.rpc("tasks.comment", {
      company_id: "c1",
      task_id: "t1",
      body: "Hello",
    });
    const inFlightRead = client.rpc("companies.list");

    vi.advanceTimersByTime(500);
    await expect(inFlightMutate).rejects.toThrow(/may have been saved/i);
    await expect(inFlightRead).rejects.toThrow(/timed out/i);
  });

  it("grows backoff to cap, applies jitter, and does not reset backoff on immediate drop after login", async () => {
    const client = createClient({
      baseReconnectMs: 100,
      maxReconnectMs: 400,
      stableConnectionMs: 5_000,
      jitterRatio: 0.2,
      random: () => 0.5, // subtracts 10% jitter
    });
    client.connect("tok-123");

    // Attempt 1: 100 * 0.9 = 90ms
    sockets[0]!.triggerClose();
    expect(client.getSnapshot().reconnectAttempt).toBe(1);
    vi.advanceTimersByTime(89);
    expect(sockets).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(2);

    // Server accepts login then immediately closes (flapping / slow-client kick)
    const ws2 = sockets[1]!;
    ws2.triggerOpen();
    ws2.replyOk(ws2.sent[0]!.id, { device: SAMPLE_DEVICE });
    await Promise.resolve();
    await Promise.resolve();
    expect(client.getSnapshot().state).toBe("connected");

    // Close before stableConnectionMs elapses -> backoff must continue growing!
    ws2.triggerClose();
    expect(client.getSnapshot().reconnectAttempt).toBe(2);
    // Attempt 2: 200 * 0.9 = 180ms
    vi.advanceTimersByTime(179);
    expect(sockets).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(3);

    // Attempt 3: 400 * 0.9 = 360ms (capped at 400)
    sockets[2]!.triggerClose();
    expect(client.getSnapshot().reconnectAttempt).toBe(3);
    vi.advanceTimersByTime(359);
    expect(sockets).toHaveLength(3);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(4);

    // Attempt 4 stays capped at 400 * 0.9 = 360ms
    sockets[3]!.triggerClose();
    expect(client.getSnapshot().reconnectAttempt).toBe(4);
    vi.advanceTimersByTime(360);
    expect(sockets).toHaveLength(5);

    // Once connection remains healthy for stableConnectionMs, counter resets to 0
    const ws5 = sockets[4]!;
    ws5.triggerOpen();
    ws5.replyOk(ws5.sent[0]!.id, { device: SAMPLE_DEVICE });
    await Promise.resolve();
    await Promise.resolve();
    vi.advanceTimersByTime(5_000);
    expect(client.getSnapshot().reconnectAttempt).toBe(0);
  });

  it("detects a dead socket via checkLiveness and reconnects immediately", async () => {
    const client = createClient();
    client.connect("tok-123");
    const ws1 = sockets[0]!;
    await openAndAuth(ws1);

    // Healthy liveness check
    const okCheck = client.checkLiveness(300);
    const probeFrame = ws1.sent[ws1.sent.length - 1]!;
    expect(probeFrame.method).toBe("devices.list");
    ws1.replyOk(probeFrame.id, { devices: [SAMPLE_DEVICE] });
    await expect(okCheck).resolves.toBe(true);
    expect(client.getSnapshot().state).toBe("connected");

    // Unresponsive socket: probe times out -> leaves connected and opens a new socket
    const deadCheck = client.checkLiveness(300);
    vi.advanceTimersByTime(300);
    await expect(deadCheck).resolves.toBe(false);
    expect(ws1.closed).toBe(true);
    expect(sockets).toHaveLength(2);
    expect(client.getSnapshot().state).toBe("connecting");
  });

  it("stops reconnecting and transitions to revoked on unauthenticated login", async () => {
    const client = createClient();
    client.connect("bad-token");

    const ws = sockets[0]!;
    ws.triggerOpen();
    ws.replyError("1", "unauthenticated", "unknown or revoked device token");
    await Promise.resolve();
    await Promise.resolve();

    expect(client.getSnapshot().state).toBe("revoked");
    vi.advanceTimersByTime(10_000);
    expect(sockets).toHaveLength(1);
    await expect(client.rpc("companies.list")).rejects.toMatchObject({
      code: "unauthenticated",
    });
  });
});
