import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { SyntheticClose, classifyClose } from "./problems";
import type { ProblemKind } from "./problems";
import { ApiError } from "./types";
import type { EventFrame, InstallEventFrame } from "./types";
import { ZeroheadClient } from "./ws";

const OWN = "connect-device-1";
const STATUS = { status: { linked: true, relay: "online", devices: [] } };
const OWN_DEVICE = { ...SAMPLE_DEVICE, connect_device_id: OWN };

describe("ZeroheadClient through the relay", () => {
  let sockets: FakeWebSocket[];

  beforeEach(() => {
    vi.useFakeTimers();
    sockets = [];
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  function createClient(overrides: Partial<ConstructorParameters<typeof ZeroheadClient>[0]> = {}) {
    return new ZeroheadClient({
      url: "https://connect.test",
      relay: { deviceId: OWN, maxInFlight: 4 },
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

  /** The two requests that show the computer is serving this session. */
  async function verify(ws: FakeWebSocket, ids: [string, string] = ["1", "2"]) {
    ws.triggerOpen();
    ws.replyOk(ids[0], STATUS);
    ws.replyOk(ids[1], { devices: [OWN_DEVICE] });
    await vi.advanceTimersByTimeAsync(0);
  }

  it("sends no login: the first requests are connect.status and devices.list, and the session is open once they are answered", async () => {
    const client = createClient();
    client.connectRelay();
    const ws = sockets[0]!;
    ws.triggerOpen();
    expect(ws.sent.map((f) => f.method)).toEqual(["connect.status", "devices.list"]);
    expect(ws.sent.some((f) => f.method === "auth.login")).toBe(false);
    expect(client.getSnapshot().state).toBe("authenticating");
    ws.replyOk("1", STATUS);
    await vi.advanceTimersByTimeAsync(0);
    expect(client.getSnapshot().state).toBe("authenticating");
    ws.replyOk("2", { devices: [OWN_DEVICE] });
    await vi.advanceTimersByTimeAsync(0);
    expect(client.getSnapshot().state).toBe("connected");
    expect(client.getSnapshot().device).toEqual(OWN_DEVICE);
  });

  it("holds requests until then, and sends them in the order they were made", async () => {
    const client = createClient();
    client.connectRelay();
    const first = client.rpc("companies.list");
    const second = client.rpc("projects.list", { company_id: "c1" });
    const ws = sockets[0]!;
    await verify(ws);
    expect(ws.sent.slice(2).map((f) => f.method)).toEqual(["companies.list", "projects.list"]);
    ws.replyOk("3", { companies: [] });
    ws.replyOk("4", { projects: [] });
    await expect(first).resolves.toEqual({ companies: [] });
    await expect(second).resolves.toEqual({ projects: [] });
  });

  it("never has more requests waiting at the computer than the cap, and sends the rest as answers come", async () => {
    const client = createClient({ relay: { deviceId: OWN, maxInFlight: 4 }, requestTimeoutMs: 60_000 });
    client.connectRelay();
    const ws = sockets[0]!;
    await verify(ws);
    const waiting = () => ws.sent.length - 2 - answered;
    let answered = 0;
    const calls = Array.from({ length: 12 }, () => client.rpc("companies.list"));
    expect(waiting()).toBe(4);
    for (let round = 0; round < 12; round++) {
      expect(waiting()).toBeLessThanOrEqual(4);
      const id = ws.sent[2 + answered]!.id;
      ws.replyOk(id, { companies: [] });
      answered += 1;
      await vi.advanceTimersByTimeAsync(0);
      expect(waiting()).toBeLessThanOrEqual(4);
    }
    await Promise.all(calls);
    expect(ws.sent.length - 2).toBe(12);
  });

  it("counts a request that timed out until the computer answers it", async () => {
    const client = createClient({ relay: { deviceId: OWN, maxInFlight: 1 }, requestTimeoutMs: 1_000 });
    client.connectRelay();
    const ws = sockets[0]!;
    await verify(ws);
    const slow = client.rpc("companies.list");
    const slowRejected = expect(slow).rejects.toThrow(/timed out/);
    await vi.advanceTimersByTimeAsync(900);
    const next = client.rpc("agents.list", { company_id: "c" });
    await vi.advanceTimersByTimeAsync(100);
    await slowRejected;
    // The computer may still be working on the first: the second is not sent yet.
    expect(ws.sent.map((f) => f.method)).toEqual(["connect.status", "devices.list", "companies.list"]);
    ws.replyOk("3", { companies: [] });
    await vi.advanceTimersByTimeAsync(0);
    expect(ws.sent.map((f) => f.method).at(-1)).toBe("agents.list");
    ws.replyOk("4", { agents: [] });
    await expect(next).resolves.toEqual({ agents: [] });
  });

  it("gives up on a request that waited for a place for too long, unsent", async () => {
    const client = createClient({ relay: { deviceId: OWN, maxInFlight: 1 }, requestTimeoutMs: 5_000 });
    client.connectRelay();
    const ws = sockets[0]!;
    await verify(ws);
    void client.rpc("companies.list").catch(() => undefined);
    const waiting = client.rpc("agents.list", { company_id: "c" });
    const rejected = expect(waiting).rejects.toThrow(/was not sent/);
    await vi.advanceTimersByTimeAsync(5_000);
    await rejected;
    expect(ws.sent.some((f) => f.method === "agents.list")).toBe(false);
  });

  describe("a request that changes something", () => {
    it("is never sent again when the connection drops before its answer, and the app is told to reload", async () => {
      const client = createClient();
      const reconnected = vi.fn();
      client.onReconnect(reconnected);
      client.connectRelay();
      await verify(sockets[0]!);
      const create = client.rpc("tasks.create", { company_id: "c", title: "T" } as never);
      const rejected = expect(create).rejects.toThrow(/may have been saved/);
      sockets[0]!.triggerClose({ code: 1006, reason: "" });
      await rejected;
      await vi.advanceTimersByTimeAsync(150);
      expect(sockets).toHaveLength(2);
      await verify(sockets[1]!, ["4", "5"]);
      expect(reconnected).toHaveBeenCalledTimes(1);
      const everySent = sockets.flatMap((s) => s.sent.map((f) => f.method));
      expect(everySent.filter((m) => m === "tasks.create")).toHaveLength(1);
    });

    it("is never sent again when its answer is lost on a connection that stays up, and the app is told to reload", async () => {
      const client = createClient();
      const unknown = vi.fn();
      client.onOutcomeUnknown(unknown);
      client.connectRelay();
      const ws = sockets[0]!;
      await verify(ws);
      const decide = client.rpc("approvals.decide", { company_id: "c", approval_id: "a", decision: "approved" } as never);
      const rejected = expect(decide).rejects.toThrow(/may have been saved/);
      await vi.advanceTimersByTimeAsync(1_000);
      await rejected;
      expect(unknown).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(ws.sent.filter((f) => f.method === "approvals.decide")).toHaveLength(1);
    });

    it("a reading request that timed out does not ask for a reload", async () => {
      const client = createClient();
      const unknown = vi.fn();
      client.onOutcomeUnknown(unknown);
      client.connectRelay();
      await verify(sockets[0]!);
      const read = client.rpc("companies.list");
      const rejected = expect(read).rejects.toThrow(/timed out/);
      await vi.advanceTimersByTimeAsync(1_000);
      await rejected;
      expect(unknown).not.toHaveBeenCalled();
    });

    it("one that had not been sent yet is sent once, after the reconnect", async () => {
      const client = createClient({ relay: { deviceId: OWN, maxInFlight: 1 }, requestTimeoutMs: 60_000 });
      client.connectRelay();
      await verify(sockets[0]!);
      void client.rpc("companies.list").catch(() => undefined);
      const create = client.rpc("tasks.create", { company_id: "c", title: "T" } as never);
      sockets[0]!.triggerClose({ code: 1006 });
      await vi.advanceTimersByTimeAsync(150);
      await verify(sockets[1]!, ["4", "5"]);
      expect(sockets[1]!.sent.filter((f) => f.method === "tasks.create")).toHaveLength(1);
      sockets[1]!.replyOk(sockets[1]!.sent.find((f) => f.method === "tasks.create")!.id, { task: {} });
      await expect(create).resolves.toEqual({ task: {} });
      expect(sockets[0]!.sent.some((f) => f.method === "tasks.create")).toBe(false);
    });
  });

  describe("every way a connection ends is a state", () => {
    const cases: Array<{ code: number; reason?: string; kind: ProblemKind; state: "blocked" | "reconnecting" }> = [
      { code: 4401, reason: "unauthorized", kind: "refused", state: "blocked" },
      { code: 4003, reason: "computer_unlinked", kind: "computer_unlinked", state: "blocked" },
      { code: 4004, reason: "device_removed", kind: "device_removed", state: "blocked" },
      { code: SyntheticClose.signedOut, kind: "signed_out", state: "blocked" },
      { code: SyntheticClose.deviceNotFound, kind: "device_removed", state: "blocked" },
      { code: SyntheticClose.computerNotFound, kind: "computer_unlinked", state: "blocked" },
      { code: 4400, reason: "computer_key_mismatch", kind: "key_changed", state: "blocked" },
      { code: 4002, reason: "computer_offline", kind: "computer_offline", state: "reconnecting" },
      { code: 4005, reason: "computer_reconnected", kind: "computer_replaced", state: "reconnecting" },
      { code: 4008, kind: "limit", state: "reconnecting" },
      { code: 4009, kind: "limit", state: "reconnecting" },
      { code: 4010, kind: "limit", state: "reconnecting" },
      { code: 4400, reason: "decryption_failed", kind: "protocol", state: "reconnecting" },
      { code: 1003, kind: "protocol", state: "reconnecting" },
      { code: 1009, kind: "protocol", state: "reconnecting" },
      { code: 1000, reason: "events_lagged", kind: "lagged", state: "reconnecting" },
      { code: 1000, reason: "server_stopping", kind: "restarting", state: "reconnecting" },
      { code: 1006, kind: "network", state: "reconnecting" },
      { code: SyntheticClose.network, kind: "network", state: "reconnecting" },
      { code: SyntheticClose.serviceError, kind: "service_error", state: "reconnecting" },
    ];

    it.each(cases)("$code $reason is $kind ($state)", async ({ code, reason, kind, state }) => {
      const client = createClient();
      client.connectRelay();
      await verify(sockets[0]!);
      sockets[0]!.triggerClose({ code, reason: reason ?? "" });
      const snapshot = client.getSnapshot();
      expect(snapshot.state).toBe(state);
      expect(snapshot.problem?.kind).toBe(kind);
      expect(snapshot.problem?.title).toBeTruthy();
      expect(snapshot.problem?.message).toBeTruthy();
      expect(classifyClose(code, reason ?? "").kind).toBe(kind);
      if (state === "blocked") {
        await vi.advanceTimersByTimeAsync(10 * 60_000);
        expect(sockets).toHaveLength(1);
        expect(snapshot.retryAt).toBeNull();
      } else {
        expect(snapshot.retryAt).toBeGreaterThan(0);
      }
    });

    it("a refusal that arrives before the computer answered stops everything, with no reconnect storm", async () => {
      const client = createClient();
      client.connectRelay();
      const queued = client.rpc("companies.list");
      const rejected = expect(queued).rejects.toThrow(/refused/i);
      sockets[0]!.triggerOpen();
      sockets[0]!.triggerClose({ code: 4401, reason: "unauthorized" });
      await rejected;
      await vi.advanceTimersByTimeAsync(60 * 60_000);
      expect(sockets).toHaveLength(1);
      expect(client.getSnapshot().state).toBe("blocked");
      // Asking for more while stopped fails at once, and neither the page becoming visible nor
      // a liveness probe starts a connection.
      await expect(client.rpc("companies.list")).rejects.toThrow(/refused/i);
      await client.checkLiveness();
      expect(sockets).toHaveLength(1);
    });

    it("the owner's retry lifts a stop, and connects once", async () => {
      const client = createClient();
      client.connectRelay();
      await verify(sockets[0]!);
      sockets[0]!.triggerClose({ code: 4401, reason: "unauthorized" });
      client.reconnectNow();
      expect(sockets).toHaveLength(2);
      expect(client.getSnapshot().state).toBe("connecting");
      expect(client.getSnapshot().problem).toBeNull();
    });
  });

  describe("reconnecting", () => {
    it("backs off, and slowly for a computer that is offline", async () => {
      const client = createClient();
      client.connectRelay();
      const delays: number[] = [];
      for (let attempt = 0; attempt < 6; attempt++) {
        const ws = sockets.at(-1)!;
        ws.triggerOpen();
        ws.triggerClose({ code: 4002, reason: "computer_offline" });
        const before = sockets.length;
        const at = Date.now();
        while (sockets.length === before) await vi.advanceTimersByTimeAsync(50);
        delays.push(Math.round((Date.now() - at) / 50) * 50);
      }
      // The offline class starts at ten times the first wait of an ordinary drop and caps at four times its cap.
      expect(delays).toEqual([1000, 2000, 4000, 8000, 12000, 12000]);
    });

    it("backs off for an ordinary drop as the local app does, and resets once the connection has been stable", async () => {
      const client = createClient();
      client.connectRelay();
      await verify(sockets[0]!);
      const delays: number[] = [];
      for (let attempt = 0; attempt < 4; attempt++) {
        sockets.at(-1)!.triggerClose({ code: 1006 });
        const before = sockets.length;
        const at = Date.now();
        while (sockets.length === before) await vi.advanceTimersByTimeAsync(10);
        delays.push(Math.round((Date.now() - at) / 10) * 10);
        sockets.at(-1)!.triggerOpen();
      }
      expect(delays).toEqual([100, 200, 400, 800]);
      sockets.at(-1)!.replyOk(sockets.at(-1)!.sent.at(-2)!.id, STATUS);
      sockets.at(-1)!.replyOk(sockets.at(-1)!.sent.at(-1)!.id, { devices: [OWN_DEVICE] });
      await vi.advanceTimersByTimeAsync(5_000);
      expect(client.getSnapshot().reconnectAttempt).toBe(0);
    });

    it("never opens a second socket while one is being opened", async () => {
      const client = createClient();
      client.connectRelay();
      sockets[0]!.triggerClose({ code: 1006 });
      for (let n = 0; n < 6; n++) await client.checkLiveness();
      await vi.advanceTimersByTimeAsync(10_000);
      // One for the first try, one for the retry (the page asking to retry now replaces the wait).
      expect(sockets).toHaveLength(2);
    });

    it("does not cut a slow retry short when the page becomes visible", async () => {
      const client = createClient();
      client.connectRelay();
      sockets[0]!.triggerOpen();
      sockets[0]!.triggerClose({ code: 4002, reason: "computer_offline" });
      await client.checkLiveness();
      await client.checkLiveness();
      expect(sockets).toHaveLength(1);
    });

    it("after events were lost, reconnects and tells the app to reload", async () => {
      const client = createClient();
      const reconnected = vi.fn();
      client.onReconnect(reconnected);
      client.connectRelay();
      await verify(sockets[0]!);
      sockets[0]!.triggerClose({ code: 1000, reason: "events_lagged" });
      expect(client.getSnapshot().problem?.kind).toBe("lagged");
      await vi.advanceTimersByTimeAsync(150);
      await verify(sockets[1]!, ["3", "4"]);
      expect(reconnected).toHaveBeenCalledTimes(1);
      expect(client.getSnapshot().state).toBe("connected");
    });

    it("subscribes to the companies again on the new connection", async () => {
      const client = createClient();
      client.connectRelay();
      await verify(sockets[0]!);
      client.subscribeCompany("c1");
      sockets[0]!.triggerClose({ code: 1006 });
      await vi.advanceTimersByTimeAsync(150);
      await verify(sockets[1]!, ["4", "5"]);
      expect(sockets[1]!.sent.some((f) => f.method === "events.subscribe")).toBe(true);
    });
  });

  describe("versions", () => {
    it("a computer that does not know a method the app needs is too old: it stops, and says which side to update", async () => {
      const client = createClient();
      client.connectRelay();
      const ws = sockets[0]!;
      ws.triggerOpen();
      ws.replyError("1", "invalid", "unknown method `connect.status`");
      ws.replyOk("2", { devices: [] });
      await vi.advanceTimersByTimeAsync(0);
      const snapshot = client.getSnapshot();
      expect(snapshot.state).toBe("blocked");
      expect(snapshot.problem?.kind).toBe("server_outdated");
      expect(snapshot.problem?.message).toMatch(/update zerohead on the computer/i);
      await vi.advanceTimersByTimeAsync(10 * 60_000);
      expect(sockets).toHaveLength(1);
    });
  });

  describe("events", () => {
    it("tells install events (no company) apart from company events", async () => {
      const client = createClient();
      const company: EventFrame[] = [];
      const install: InstallEventFrame[] = [];
      client.onEvent((frame) => company.push(frame));
      client.onInstallEvent((frame) => install.push(frame));
      client.connectRelay();
      const ws = sockets[0]!;
      await verify(ws);
      ws.triggerMessage({ event: "connect.changed", seq: 1, data: { status: STATUS.status } });
      ws.triggerMessage({ event: "company.updated", company_id: "c1", seq: 2, data: {} });
      expect(install.map((f) => f.event)).toEqual(["connect.changed"]);
      expect(company.map((f) => f.event)).toEqual(["company.updated"]);
    });
  });

  describe("a computer that no longer knows this device", () => {
    it("answering `unauthenticated` (the device was refused or revoked while the session was open) is a refusal, never a pairing problem", async () => {
      const client = createClient();
      client.connectRelay();
      const ws = sockets[0]!;
      await verify(ws);
      const call = client.rpc("companies.list");
      const rejected = expect(call).rejects.toBeInstanceOf(ApiError);
      ws.replyError("3", "unauthenticated", "this device was revoked");
      await rejected;
      const snapshot = client.getSnapshot();
      expect(snapshot.state).toBe("blocked");
      expect(snapshot.state).not.toBe("revoked");
      expect(snapshot.problem?.kind).toBe("refused");
      await vi.advanceTimersByTimeAsync(10 * 60_000);
      expect(sockets).toHaveLength(1);
    });

    it("the same while the session is being checked", async () => {
      const client = createClient();
      client.connectRelay();
      const ws = sockets[0]!;
      ws.triggerOpen();
      ws.replyError("1", "unauthenticated", "unknown or revoked device token");
      ws.replyOk("2", { devices: [] });
      await vi.advanceTimersByTimeAsync(0);
      expect(client.getSnapshot().state).toBe("blocked");
      expect(client.getSnapshot().problem?.kind).toBe("refused");
    });

    it("an ordinary refusal of a request is just an error", async () => {
      const client = createClient();
      client.connectRelay();
      const ws = sockets[0]!;
      await verify(ws);
      const call = client.rpc("companies.list");
      ws.replyError("3", "forbidden", "no");
      await expect(call).rejects.toBeInstanceOf(ApiError);
      expect(client.getSnapshot().state).toBe("connected");
    });
  });
});
