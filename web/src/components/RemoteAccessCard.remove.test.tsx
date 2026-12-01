import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { CONNECT_STATUS } from "../test/hostedHarness";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { RemoteAccessCard } from "./RemoteAccessCard";

async function mountLocal(apiLevel: number, sent: SentFrame[]) {
  window.localStorage.setItem("zerohead.device_token", "tok-1");
  const sockets: FakeWebSocket[] = [];
  const server = { version: "0.1.0", api_level: apiLevel, min_app_level: 1 };
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        sent.push(frame);
        if (frame.method === "auth.login") return socket.replyOk(frame.id, { device: SAMPLE_DEVICE, server });
        if (frame.method === "connect.status") return socket.replyOk(frame.id, { status: CONNECT_STATUS, server });
        if (frame.method === "connect.remove_device") {
          return socket.replyOk(frame.id, {
            status: { ...CONNECT_STATUS, devices: CONNECT_STATUS.devices.filter((d) => d.connect_device_id !== frame.params?.["connect_device_id"]) },
          });
        }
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
}

afterEach(() => window.localStorage.clear());

describe("removing a device in Remote access", () => {
  it("asks first, says what it does, and then removes the device by its ID at the service", async () => {
    const sent: SentFrame[] = [];
    await mountLocal(5, sent);
    const user = userEvent.setup();
    expect(await screen.findByText("Work laptop")).toBeInTheDocument();
    const row = screen.getByText("Work laptop").closest("li")!;
    await user.click(within(row).getByRole("button", { name: /^Remove$/ }));
    expect(screen.getByText(/has to be paired again/)).toBeInTheDocument();
    expect(sent.some((f) => f.method === "connect.remove_device")).toBe(false);
    await user.click(screen.getByRole("button", { name: "Remove for good" }));
    await waitFor(() =>
      expect(sent.find((f) => f.method === "connect.remove_device")?.params).toEqual({ connect_device_id: "connect-device-2" }),
    );
    await waitFor(() => expect(screen.queryByText("Work laptop")).toBeNull());
  });

  it("offers no removal on a computer that cannot do it", async () => {
    await mountLocal(4, []);
    expect(await screen.findByText("Work laptop")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Remove/ })).toBeNull();
  });
});
