import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { SyntheticClose, classifyClose } from "./problems";
import type { ProblemKind } from "./problems";
import { ApiError } from "./types";
import { ZeroheadClient } from "./ws";

const REMOTE_ID = "rem-home-1";
const CONNECT_DEVICE_ID = "connect-dev-home-1";
const LOCAL_SERVER = { version: "0.1.0", api_level: 7, min_app_level: 1 };
const REMOTE_SERVER = { version: "0.1.0", api_level: 6, min_app_level: 1 };
const REMOTE_BINDING = { id: REMOTE_ID, name: "Home PC", connect_device_id: CONNECT_DEVICE_ID };
const REMOTE_STATUS = {
  status: { linked: true, relay: "online", devices: [] },
  server: REMOTE_SERVER,
};
const REMOTE_OWN_DEVICE = { ...SAMPLE_DEVICE, id: "remote-dev-9", connect_device_id: CONNECT_DEVICE_ID };

describe("ZeroheadClient bound to a remote computer (auth.login { remote_id })", () => {
  let sockets: FakeWebSocket[];

  beforeEach(() => {
    vi.useFakeTimers();
    sockets = [];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function createRemoteClient(
    overrides: Partial<ConstructorParameters<typeof ZeroheadClient>[0]> = {},
  ) {
    return new ZeroheadClient({
      url: "ws://127.0.0.1:4747/ws",
      remoteId: REMOTE_ID,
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

  async function handshake(
    ws: FakeWebSocket,
    ids: [string, string, string] = ["1", "2", "3"],
    remoteServer: unknown = REMOTE_SERVER,
  ) {
    ws.triggerOpen();
    ws.replyOk(ids[0], {
      device: SAMPLE_DEVICE,
      server: LOCAL_SERVER,
      remote: REMOTE_BINDING,
    });
    await vi.advanceTimersByTimeAsync(0);
    ws.replyOk(ids[1], {
      status: REMOTE_STATUS.status,
      ...(remoteServer === undefined ? {} : { server: remoteServer }),
    });
    ws.replyOk(ids[2], { devices: [REMOTE_OWN_DEVICE] });
    await vi.advanceTimersByTimeAsync(0);
  }

  it("sends auth.login with remote_id, then verifies the remote session and records the remote ServerInfo and device", async () => {
    const client = createRemoteClient();
    client.connect("tok-local");
    const ws = sockets[0]!;
    ws.triggerOpen();

    expect(ws.sent).toHaveLength(1);
    expect(ws.sent[0]!.method).toBe("auth.login");
    expect(ws.sent[0]!.params).toEqual({ token: "tok-local", remote_id: REMOTE_ID });
    expect(client.getSnapshot().state).toBe("authenticating");

    ws.replyOk("1", {
      device: SAMPLE_DEVICE,
      server: LOCAL_SERVER,
      remote: REMOTE_BINDING,
    });
    await vi.advanceTimersByTimeAsync(0);

    // Still authenticating until the remote answers connect.status + devices.list.
    expect(client.getSnapshot().state).toBe("authenticating");
    expect(ws.sent.slice(1).map((f) => f.method)).toEqual(["connect.status", "devices.list"]);

    ws.replyOk("2", REMOTE_STATUS);
    ws.replyOk("3", { devices: [REMOTE_OWN_DEVICE] });
    await vi.advanceTimersByTimeAsync(0);

    const snap = client.getSnapshot();
    expect(snap.state).toBe("connected");
    expect(snap.device).toEqual(REMOTE_OWN_DEVICE);
    expect(snap.server).toEqual({ version: "0.1.0", apiLevel: 6, minAppLevel: 1 });
    expect(snap.remote).toEqual(REMOTE_BINDING);
  });

  it("caps in-flight requests at 16 by default on a remote-bound client", async () => {
    const client = createRemoteClient({ requestTimeoutMs: 60_000 });
    client.connect("tok-local");
    const ws = sockets[0]!;
    await handshake(ws);

    const calls = Array.from({ length: 20 }, () => client.rpc("companies.list"));
    // 3 handshake frames + 16 in-flight
    expect(ws.sent.length - 3).toBe(16);

    for (let i = 0; i < 20; i++) {
      const frame = ws.sent[3 + i]!;
      ws.replyOk(frame.id, { companies: [] });
      await vi.advanceTimersByTimeAsync(0);
    }
    await Promise.all(calls);
    expect(ws.sent.length - 3).toBe(20);
  });

  it("distinguishes local token revocation on auth.login from remote refusal mid-session", async () => {
    // 1. auth.login itself returns unauthenticated -> local token revoked
    const c1 = createRemoteClient();
    c1.connect("tok-bad");
    const ws1 = sockets[0]!;
    ws1.triggerOpen();
    ws1.replyError("1", "unauthenticated", "unknown or revoked device token");
    await vi.advanceTimersByTimeAsync(0);
    expect(c1.getSnapshot().state).toBe("revoked");

    // 2. mid-session unauthenticated -> remote computer refused this device (NOT local revocation)
    const c2 = createRemoteClient();
    c2.connect("tok-local");
    const ws2 = sockets[1]!;
    await handshake(ws2);
    const call = c2.rpc("companies.list");
    const rejected = expect(call).rejects.toBeInstanceOf(ApiError);
    ws2.replyError("4", "unauthenticated", "device refused");
    await rejected;
    expect(c2.getSnapshot().state).toBe("blocked");
    expect(c2.getSnapshot().problem?.kind).toBe("refused");
  });

  it("stops cleanly if auth.login reports not_found for the remote", async () => {
    const client = createRemoteClient();
    client.connect("tok-local");
    const ws = sockets[0]!;
    ws.triggerOpen();
    ws.replyError("1", "not_found", "That computer is not in this list.");
    await vi.advanceTimersByTimeAsync(0);

    expect(client.getSnapshot().state).toBe("blocked");
    expect(client.getSnapshot().problem?.kind).toBe("device_removed");
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(sockets).toHaveLength(1);
  });

  it("checks the remote computer's version and stops on mismatch", async () => {
    const cOld = createRemoteClient();
    cOld.connect("tok-local");
    await handshake(sockets[0]!, ["1", "2", "3"], { version: "0.0.9", api_level: 0, min_app_level: 1 });
    expect(cOld.getSnapshot().state).toBe("blocked");
    expect(cOld.getSnapshot().problem?.kind).toBe("server_outdated");

    const cNew = createRemoteClient();
    cNew.connect("tok-local");
    await handshake(sockets[1]!, ["1", "2", "3"], { version: "9.0.0", api_level: 10, min_app_level: 2 });
    expect(cNew.getSnapshot().state).toBe("blocked");
    expect(cNew.getSnapshot().problem?.kind).toBe("app_outdated");
  });

  describe("classifies every proxy close code from plan/08 §4.3", () => {
    const cases: Array<{
      code: number;
      reason?: string;
      kind: ProblemKind;
      state: "blocked" | "reconnecting";
    }> = [
      { code: 4004, reason: "device_removed", kind: "device_removed", state: "blocked" },
      { code: SyntheticClose.deviceNotFound, reason: "device_not_found", kind: "device_removed", state: "blocked" },
      { code: 4003, reason: "computer_unlinked", kind: "computer_unlinked", state: "blocked" },
      { code: SyntheticClose.computerNotFound, reason: "computer_not_found", kind: "computer_unlinked", state: "blocked" },
      { code: 4401, reason: "device_refused", kind: "refused", state: "blocked" },
      { code: 4401, reason: "unauthorized", kind: "pass_rejected", state: "reconnecting" },
      { code: 4400, reason: "computer_key_mismatch", kind: "key_changed", state: "blocked" },
      { code: 4400, reason: "invalid_computer_key", kind: "key_changed", state: "blocked" },
      { code: 4002, reason: "computer_offline", kind: "computer_offline", state: "reconnecting" },
      { code: 4001, reason: "computer_reconnected", kind: "computer_replaced", state: "reconnecting" },
      { code: 4005, reason: "computer_reconnected", kind: "computer_replaced", state: "reconnecting" },
      { code: 4008, reason: "too_many_connections", kind: "limit", state: "reconnecting" },
      { code: 4009, reason: "rate_limited", kind: "limit", state: "reconnecting" },
      { code: 4010, reason: "conn_id_exhausted", kind: "limit", state: "reconnecting" },
      { code: 1000, reason: "events_lagged", kind: "lagged", state: "reconnecting" },
      { code: 1000, reason: "server_stopping", kind: "restarting", state: "reconnecting" },
      { code: 1011, reason: "internal_error", kind: "restarting", state: "reconnecting" },
      { code: 4400, reason: "decryption_failed", kind: "protocol", state: "reconnecting" },
      { code: 1002, reason: "protocol_error", kind: "protocol", state: "reconnecting" },
      { code: 1003, reason: "unsupported", kind: "protocol", state: "reconnecting" },
      { code: 1009, reason: "message_too_big", kind: "protocol", state: "reconnecting" },
      { code: SyntheticClose.network, reason: "network", kind: "network", state: "reconnecting" },
      { code: 1006, reason: "", kind: "network", state: "reconnecting" },
      { code: SyntheticClose.serviceError, reason: "service_error", kind: "service_error", state: "reconnecting" },
    ];

    it.each(cases)("$code $reason -> $kind ($state)", async ({ code, reason, kind, state }) => {
      const client = createRemoteClient();
      client.connect("tok-local");
      await handshake(sockets[0]!);
      sockets[0]!.triggerClose({ code, reason: reason ?? "" });

      const snap = client.getSnapshot();
      expect(snap.state).toBe(state);
      expect(snap.problem?.kind).toBe(kind);
      expect(classifyClose(code, reason ?? "").kind).toBe(kind);
      if (state === "blocked") {
        await vi.advanceTimersByTimeAsync(10 * 60_000);
        expect(sockets).toHaveLength(1);
        expect(snap.retryAt).toBeNull();
      } else {
        expect(snap.retryAt).toBeGreaterThan(0);
      }
    });

    it("stops with pass_not_accepted after two fast retries of 4401 unauthorized", async () => {
      const client = createRemoteClient();
      client.connect("tok-local");
      for (let i = 0; i < 3; i++) {
        const ws = sockets.at(-1)!;
        ws.triggerOpen();
        ws.triggerClose({ code: 4401, reason: "unauthorized" });
        if (i < 2) {
          expect(client.getSnapshot().problem?.kind).toBe("pass_rejected");
          await vi.advanceTimersByTimeAsync(1_000);
        }
      }
      expect(client.getSnapshot().state).toBe("blocked");
      expect(client.getSnapshot().problem?.kind).toBe("pass_not_accepted");
      expect(sockets).toHaveLength(3);
    });
  });

  it("never replays a mutating RPC when the proxied socket drops", async () => {
    const client = createRemoteClient();
    client.connect("tok-local");
    await handshake(sockets[0]!);

    const create = client.rpc("tasks.create", { company_id: "c1", title: "Do work" } as never);
    const rejected = expect(create).rejects.toThrow(/may have been saved/);
    sockets[0]!.triggerClose({ code: SyntheticClose.network, reason: "network" });
    await rejected;

    await vi.advanceTimersByTimeAsync(200);
    expect(sockets).toHaveLength(2);
    await handshake(sockets[1]!, ["5", "6", "7"]);
    const allMethods = sockets.flatMap((s) => s.sent.map((f) => f.method));
    expect(allMethods.filter((m) => m === "tasks.create")).toHaveLength(1);
  });
});
