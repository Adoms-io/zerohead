import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { AddComputerSheet } from "./AddComputerSheet";

afterEach(() => window.localStorage.clear());

describe("AddComputerSheet", () => {
  it("a dismissed sheet does not call onAdded when the pending add finishes; the add still completes once", async () => {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    const sockets: FakeWebSocket[] = [];
    let held: SentFrame | null = null;
    const client = new ZeroheadClient({
      createSocket: () => {
        const ws = new FakeWebSocket();
        ws.onSend = (frame, socket) => {
          if (frame.method === "auth.login") return socket.replyOk(frame.id, { device: SAMPLE_DEVICE });
          if (frame.method === "remotes.add_by_code") {
            held = frame;
            return;
          }
          socket.replyOk(frame.id, {});
        };
        sockets.push(ws);
        return ws;
      },
    });
    const onAdded = vi.fn();
    function Host() {
      const [open, setOpen] = useState(true);
      return <AddComputerSheet open={open} onOpenChange={setOpen} onAdded={onAdded} />;
    }
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiProvider client={client}>
          <Host />
        </ApiProvider>
      </QueryClientProvider>,
    );
    await act(async () => sockets[0]!.triggerOpen());

    const user = userEvent.setup();
    const dialog = await screen.findByRole("dialog", { name: /Add a computer/i });
    await user.type(within(dialog).getByLabelText(/Pairing code/i), "ABCDE-FGHJK");
    await user.click(within(dialog).getByRole("button", { name: "Add computer" }));
    await waitFor(() => expect(held).not.toBeNull());

    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await act(async () => {
      sockets[0]!.replyOk(held!.id, {
        remote: { id: "rem-1", name: "Lab PC", computer_id: "c", device_id: "d", added_at: 1 },
      });
    });
    expect(sockets[0]!.sent.filter((f) => f.method === "remotes.add_by_code")).toHaveLength(1);
    expect(onAdded).not.toHaveBeenCalled();
  });

  it("an open sheet still calls onAdded when the add finishes", async () => {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    const sockets: FakeWebSocket[] = [];
    const client = new ZeroheadClient({
      createSocket: () => {
        const ws = new FakeWebSocket();
        ws.onSend = (frame, socket) => {
          if (frame.method === "auth.login") return socket.replyOk(frame.id, { device: SAMPLE_DEVICE });
          if (frame.method === "remotes.add_by_code")
            return socket.replyOk(frame.id, {
              remote: { id: "rem-1", name: "Lab PC", computer_id: "c", device_id: "d", added_at: 1 },
            });
          socket.replyOk(frame.id, {});
        };
        sockets.push(ws);
        return ws;
      },
    });
    const onAdded = vi.fn();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ApiProvider client={client}>
          <AddComputerSheet open onOpenChange={() => {}} onAdded={onAdded} />
        </ApiProvider>
      </QueryClientProvider>,
    );
    await act(async () => sockets[0]!.triggerOpen());
    const user = userEvent.setup();
    const dialog = await screen.findByRole("dialog", { name: /Add a computer/i });
    await user.type(within(dialog).getByLabelText(/Pairing code/i), "ABCDE-FGHJK");
    await user.click(within(dialog).getByRole("button", { name: "Add computer" }));
    await waitFor(() => expect(onAdded).toHaveBeenCalledTimes(1));
  });
});
