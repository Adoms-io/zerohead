import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { HostedContext, type HostedSession } from "../hosted/context";
import { FakeWebSocket, SAMPLE_DEVICE } from "./fakeSocket";

/** What a computer of today says about itself in its first answer. */
export const SERVER_INFO = { version: "0.1.0", api_level: 1, min_app_level: 1 };

export const OWN_CONNECT_ID = "connect-device-1";

export const CONNECT_STATUS = {
  linked: true,
  service_url: "https://connect.test",
  computer_id: "computer-1",
  account: { user_id: "u1", email: "owner@example.com", name: "Owner" },
  relay: "online" as const,
  detail: null,
  retry_at: null,
  devices: [
    {
      connect_device_id: OWN_CONNECT_ID,
      device_id: "dev-1",
      name: "Pixel 9",
      refused: false,
      sessions: 1,
      first_seen_at: 1_000,
      last_seen_at: Date.now(),
    },
    {
      connect_device_id: "connect-device-2",
      device_id: "dev-2",
      name: "Work laptop",
      refused: false,
      sessions: 0,
      first_seen_at: 1_000,
      last_seen_at: Date.now() - 3_600_000,
    },
  ],
};

export const HOSTED_DEVICE = {
  id: OWN_CONNECT_ID,
  user_id: "u1",
  name: "Pixel 9",
  public_key: "k",
  public_key_hash: "h",
  created_at: 1,
  updated_at: 1,
};

export function hostedSession(overrides: Partial<HostedSession> = {}): HostedSession {
  return {
    serviceUrl: "https://connect.test",
    account: {
      user: { id: "u1", email: "owner@example.com", name: "Owner" },
      plan: { id: "free", max_computers: 1, max_devices: 1 },
      usage: { computers: 1, devices: 1 },
    },
    device: HOSTED_DEVICE,
    computer: {
      id: "computer-1",
      user_id: "u1",
      name: "Studio Mac",
      public_key: "pk",
      created_at: 1,
      updated_at: 1,
      last_seen_at: null,
      online: true,
    },
    pushServer: {
      publicKey: async () => "BAEC_w",
      subscribe: async () => undefined,
      unsubscribe: async () => undefined,
      test: async () => undefined,
    },
    signOut: async () => undefined,
    switchComputer: () => undefined,
    forgetDevice: async () => undefined,
    refresh: () => undefined,
    ...overrides,
  };
}

export type Responder = (method: string, params: Record<string, unknown>) => unknown;

/**
 * Mounts `children` in the hosted app's providers over a fake relay socket. Every request the
 * app makes is answered by `respond` (a thrown `RpcFailure`-like `{code, message}` is an error
 * answer), and the first two requests the client makes to verify the session are answered by
 * default.
 */
export function mountHosted(
  children: ReactNode,
  options: {
    session?: Partial<HostedSession>;
    respond?: Responder;
    open?: boolean;
    autoAnswer?: boolean;
  } = {},
) {
  const sockets: FakeWebSocket[] = [];
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const client = new ZeroheadClient({
    url: "https://connect.test",
    relay: { deviceId: OWN_CONNECT_ID },
    baseReconnectMs: 200,
    jitterRatio: 0,
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        const params = (frame.params ?? {}) as Record<string, unknown>;
        calls.push({ method: frame.method, params });
        if (options.autoAnswer === false) return;
        if (frame.method === "events.subscribe" || frame.method === "events.unsubscribe") {
          return socket.replyOk(frame.id, {});
        }
        try {
          const custom = options.respond?.(frame.method, params);
          if (custom !== undefined) {
            // A test that answers `connect.status` is about the status; the computer's version is a given.
            const answer =
              frame.method === "connect.status" && custom && typeof custom === "object" && !("server" in custom)
                ? { ...custom, server: SERVER_INFO }
                : custom;
            return socket.replyOk(frame.id, answer);
          }
        } catch (error) {
          const failure = error as { code?: string; message?: string };
          if (failure.code) return socket.replyError(frame.id, failure.code, failure.message ?? "");
          throw error;
        }
        if (frame.method === "connect.status") return socket.replyOk(frame.id, { status: CONNECT_STATUS, server: SERVER_INFO });
        if (frame.method === "devices.list") {
          return socket.replyOk(frame.id, {
            devices: [
              { ...SAMPLE_DEVICE, id: "dev-1", name: "Pixel 9", connect_device_id: OWN_CONNECT_ID },
              { ...SAMPLE_DEVICE, id: "dev-2", name: "Work laptop", connect_device_id: "connect-device-2" },
            ],
          });
        }
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const session = hostedSession(options.session);
  const view = render(
    <QueryClientProvider client={queryClient}>
      <HostedContext.Provider value={session}>
        <ApiProvider client={client} hosted>
          <MemoryRouter>{children}</MemoryRouter>
        </ApiProvider>
      </HostedContext.Provider>
    </QueryClientProvider>,
  );
  const open = () =>
    act(async () => {
      sockets.at(-1)!.triggerOpen();
    });
  return {
    ...view,
    client,
    queryClient,
    sockets,
    calls,
    session,
    open,
    close: (code: number, reason = "") =>
      act(async () => {
        sockets.at(-1)!.triggerClose({ code, reason });
      }),
  };
}
