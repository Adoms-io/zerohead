import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./types";
import type { EventFrame } from "./types";
import { ZeroheadClient } from "./ws";
import type { WebSocketLike } from "./ws";

class FakeWebSocket implements WebSocketLike {
  readyState = 0; // CONNECTING
  onopen: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  sent: Array<{ id: string; method: string; params?: Record<string, unknown> }> = [];
  closed = false;

  send(data: string): void {
    this.sent.push(
      JSON.parse(data) as {
        id: string;
        method: string;
        params?: Record<string, unknown>;
      },
    );
  }

  close(): void {
    this.closed = true;
    this.readyState = 3; // CLOSED
  }

  triggerOpen(): void {
    this.readyState = 1; // OPEN
    this.onopen?.({});
  }

  triggerMessage(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  triggerClose(): void {
    this.readyState = 3;
    this.onclose?.({});
  }
}

const SAMPLE_DEVICE = {
  id: "dev-1",
  name: "Phone",
  created_at: 1000,
  last_seen_at: 2000,
};

describe("ZeroheadClient", () => {
  let sockets: FakeWebSocket[];

  beforeEach(() => {
    vi.useFakeTimers();
    sockets = [];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function createClient() {
    return new ZeroheadClient({
      url: "ws://localhost:4747/ws",
      baseReconnectMs: 100,
      maxReconnectMs: 800,
      createSocket: () => {
        const ws = new FakeWebSocket();
        sockets.push(ws);
        return ws;
      },
    });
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

    // Acknowledge login
    ws.triggerMessage({
      id: "1",
      ok: true,
      result: { device: SAMPLE_DEVICE },
    });
    await Promise.resolve();
    await Promise.resolve();

    expect(client.getSnapshot().state).toBe("connected");
    expect(client.getSnapshot().device).toEqual(SAMPLE_DEVICE);
    expect(ws.sent).toHaveLength(2);
    expect(ws.sent[1]).toEqual({ id: "2", method: "companies.list" });

    ws.triggerMessage({
      id: "2",
      ok: true,
      result: { companies: [] },
    });
    await expect(listPromise).resolves.toEqual({ companies: [] });
  });

  it("matches out-of-order responses to requests by id and surfaces RpcError", async () => {
    const client = createClient();
    client.connect("tok-123");
    const ws = sockets[0]!;
    ws.triggerOpen();
    ws.triggerMessage({ id: "1", ok: true, result: { device: SAMPLE_DEVICE } });
    await Promise.resolve();

    const first = client.rpc("companies.list");
    const second = client.rpc("companies.get", { company_id: "missing" });

    expect(ws.sent[1]?.id).toBe("2");
    expect(ws.sent[2]?.id).toBe("3");

    // Respond to second first with an error
    ws.triggerMessage({
      id: "3",
      ok: false,
      error: { code: "not_found", message: "company missing not found" },
    });
    // Then respond to first with success
    ws.triggerMessage({
      id: "2",
      ok: true,
      result: {
        companies: [{ id: "c1", name: "Acme", created_at: 1, updated_at: 1 }],
      },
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

  it("delivers EventFrame notifications to listeners", async () => {
    const client = createClient();
    const received: EventFrame[] = [];
    client.onEvent((frame) => received.push(frame));

    client.connect("tok-123");
    const ws = sockets[0]!;
    ws.triggerOpen();
    ws.triggerMessage({ id: "1", ok: true, result: { device: SAMPLE_DEVICE } });
    await Promise.resolve();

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
    ws1.triggerOpen();
    ws1.triggerMessage({ id: "1", ok: true, result: { device: SAMPLE_DEVICE } });
    await Promise.resolve();

    // Subscribed right after auth
    expect(ws1.sent[1]).toEqual({
      id: "2",
      method: "events.subscribe",
      params: { company_id: "comp-1" },
    });
    ws1.triggerMessage({ id: "2", ok: true, result: {} });

    // Subscribe to a second company, then unsubscribe from the first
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

    // Drop the socket
    ws1.triggerClose();
    expect(client.getSnapshot().state).toBe("reconnecting");
    expect(client.getSnapshot().reconnectAttempt).toBe(1);

    // Advance past first backoff delay (100ms)
    vi.advanceTimersByTime(100);
    expect(sockets).toHaveLength(2);

    const ws2 = sockets[1]!;
    ws2.triggerOpen();
    expect(ws2.sent[0]).toMatchObject({
      method: "auth.login",
      params: { token: "tok-123" },
    });

    ws2.triggerMessage({
      id: ws2.sent[0]!.id,
      ok: true,
      result: { device: SAMPLE_DEVICE },
    });
    await Promise.resolve();

    expect(client.getSnapshot().state).toBe("connected");
    expect(reconnectSpy).toHaveBeenCalledTimes(1);
    // Only comp-2 should be re-subscribed
    const subFrames = ws2.sent.filter((f) => f.method === "events.subscribe");
    expect(subFrames).toHaveLength(1);
    expect(subFrames[0]?.params).toEqual({ company_id: "comp-2" });
  });

  it("stops reconnecting and transitions to revoked on unauthenticated login", async () => {
    const client = createClient();
    client.connect("bad-token");

    const ws = sockets[0]!;
    ws.triggerOpen();
    ws.triggerMessage({
      id: "1",
      ok: false,
      error: { code: "unauthenticated", message: "unknown or revoked device token" },
    });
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
