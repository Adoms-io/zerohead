import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { CONNECT_STATUS } from "../test/hostedHarness";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { RemoteAccessCard } from "./RemoteAccessCard";

/** The app served by the computer itself (paired with a token, over /ws). */
async function mountLocal(status: unknown) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        if (frame.method === "auth.login") return socket.replyOk(frame.id, { device: SAMPLE_DEVICE });
        if (frame.method === "connect.status") return socket.replyOk(frame.id, { status });
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ApiProvider client={client}>
        <RemoteAccessCard />
      </ApiProvider>
    </QueryClientProvider>,
  );
  await act(async () => {
    sockets[0]!.triggerOpen();
  });
  return sockets;
}

afterEach(() => window.localStorage.clear());

describe("Remote access in the app the computer serves", () => {
  it("not linked: explains that linking starts on the command line, with the exact command", async () => {
    await mountLocal({ ...CONNECT_STATUS, linked: false, account: null, service_url: null, computer_id: null, relay: "not_linked", devices: [] });
    expect(await screen.findByText(/not linked to zerohead Connect/)).toBeInTheDocument();
    expect(screen.getByLabelText("Link command")).toHaveTextContent("zerohead connect --url <address>");
    expect(screen.getByRole("button", { name: /Copy: Link command/ })).toBeInTheDocument();
    expect(screen.getByText(/Replace <address> with the address of your Connect service/)).toBeInTheDocument();
  });

  it("linked: shows how to unlink, and who connects", async () => {
    await mountLocal(CONNECT_STATUS);
    expect(await screen.findByTestId("relay-state")).toHaveTextContent("Online");
    expect(screen.getByLabelText("Unlink command")).toHaveTextContent("zerohead disconnect");
    expect(screen.getByText("Work laptop")).toBeInTheDocument();
    // No device here is "this device": the app is served by the computer itself.
    expect(screen.queryByText("This device")).toBeNull();
  });
});
