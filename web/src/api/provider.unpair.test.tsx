import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { queryKeys } from "./events";
import { ApiProvider, useApi } from "./provider";
import { ZeroheadClient } from "./ws";

vi.mock("./http", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./http")>()),
  pairDevice: vi.fn(async () => ({ token: "tok-2", device_id: "dev-2" })),
}));

const STATUS = { linked: true, relay: "online", devices: [], computer_id: "c1" };

function mount(loginError?: () => boolean) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        if (frame.method === "auth.login") {
          if (loginError?.()) return socket.replyError(frame.id, "unauthenticated", "revoked");
          return socket.replyOk(frame.id, { device: SAMPLE_DEVICE });
        }
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let api!: ReturnType<typeof useApi>;
  function Probe() {
    api = useApi();
    return null;
  }
  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <Probe />
      </ApiProvider>
    </QueryClientProvider>,
  );
  return { sockets, queryClient, api: () => api };
}

afterEach(() => window.localStorage.clear());

describe("the app keeps tracking the local computer after unpair or revoke, then pairing again", () => {
  it("unpair, pair again: connection state and events reach the app", async () => {
    const { sockets, queryClient, api } = mount();
    await act(async () => sockets[0]!.triggerOpen());
    await waitFor(() => expect(api().connection.state).toBe("connected"));

    act(() => api().unpairLocal());
    await waitFor(() => expect(api().connection.state).toBe("unpaired"));

    await act(async () => {
      await api().pairWithCode({ code: "ABCDE-FGHJK" } as never);
    });
    await waitFor(() => expect(sockets.length).toBe(2));
    await act(async () => sockets[1]!.triggerOpen());
    await waitFor(() => expect(api().connection.state).toBe("connected"));

    act(() => sockets[1]!.triggerMessage({ event: "connect.changed", seq: 1, data: { status: STATUS } }));
    expect(queryClient.getQueryData(queryKeys.connectStatus())).toEqual(STATUS);

    act(() => sockets[1]!.triggerClose({ code: 1006 }));
    await waitFor(() => expect(api().connection.state).toBe("reconnecting"));
  });

  it("revoked, pair again: the revoked state goes away and events reach the app", async () => {
    let revoke = false;
    const { sockets, queryClient, api } = mount(() => revoke);
    await act(async () => sockets[0]!.triggerOpen());
    await waitFor(() => expect(api().connection.state).toBe("connected"));

    revoke = true;
    act(() => sockets[0]!.triggerClose({ code: 1006 }));
    await waitFor(() => expect(sockets.length).toBeGreaterThan(1), { timeout: 5000 });
    await act(async () => sockets[sockets.length - 1]!.triggerOpen());
    await waitFor(() => expect(api().connection.state).toBe("revoked"));

    revoke = false;
    const before = sockets.length;
    await act(async () => {
      await api().pairWithCode({ code: "ABCDE-FGHJK" } as never);
    });
    await waitFor(() => expect(sockets.length).toBeGreaterThan(before));
    await act(async () => sockets[sockets.length - 1]!.triggerOpen());
    await waitFor(() => expect(api().connection.state).toBe("connected"));

    act(() =>
      sockets[sockets.length - 1]!.triggerMessage({ event: "connect.changed", seq: 1, data: { status: STATUS } }),
    );
    expect(queryClient.getQueryData(queryKeys.connectStatus())).toEqual(STATUS);
  });
});
