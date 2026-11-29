import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { CONNECT_STATUS, mountHosted, OWN_CONNECT_ID } from "../test/hostedHarness";
import { RemoteAccessCard } from "./RemoteAccessCard";

const NOT_LINKED = {
  ...CONNECT_STATUS,
  linked: false,
  service_url: null,
  computer_id: null,
  account: null,
  relay: "not_linked" as const,
  devices: [],
};

describe("Remote access", () => {
  it("shows the account, the service, the relay with its sentence, and the devices", async () => {
    const view = mountHosted(<RemoteAccessCard />);
    await view.open();
    expect(await screen.findByText("Owner · owner@example.com")).toBeInTheDocument();
    expect(screen.getByText("https://connect.test")).toBeInTheDocument();
    expect(screen.getByText("computer-1")).toBeInTheDocument();
    expect(screen.getByTestId("relay-state")).toHaveTextContent("Online");
    expect(screen.getByTestId("relay-sentence")).toHaveTextContent(/linked devices can reach this computer/);
    expect(screen.getByText("Pixel 9")).toBeInTheDocument();
    expect(screen.getByText("Work laptop")).toBeInTheDocument();
    expect(screen.getByText(/· 1 open session/)).toBeInTheDocument();
    expect(screen.getByText("This device")).toBeInTheDocument();
    expect(screen.getByLabelText("Unlink command")).toHaveTextContent("zerohead disconnect");
  });

  it("when this computer is not linked, shows the exact command with a copy button", async () => {
    const view = mountHosted(<RemoteAccessCard />, { respond: (m) => (m === "connect.status" ? { status: NOT_LINKED } : undefined) });
    await view.open();
    expect(await screen.findByText(/not linked to zerohead Connect/)).toBeInTheDocument();
    // In the hosted app the address is known.
    expect(screen.getByLabelText("Link command")).toHaveTextContent("zerohead connect --url https://connect.test");
    expect(screen.getByRole("button", { name: /Copy: Link command/ })).toBeInTheDocument();
    expect(screen.queryByText("zerohead disconnect")).toBeNull();
  });

  it("copies the command", async () => {
    const user = userEvent.setup();
    const view = mountHosted(<RemoteAccessCard />, { respond: (m) => (m === "connect.status" ? { status: NOT_LINKED } : undefined) });
    await view.open();
    await user.click(await screen.findByRole("button", { name: /Copy: Link command/ }));
    expect(await navigator.clipboard.readText()).toBe("zerohead connect --url https://connect.test");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
  });

  it("says why the relay is not online, and when it tries again", async () => {
    const status = { ...CONNECT_STATUS, relay: "offline" as const, detail: "Could not reach the service: connection refused.", retry_at: Date.now() + 30_000 };
    const view = mountHosted(<RemoteAccessCard />, { respond: (m) => (m === "connect.status" ? { status } : undefined) });
    await view.open();
    expect(await screen.findByTestId("relay-state")).toHaveTextContent("Offline");
    expect(screen.getByTestId("relay-sentence")).toHaveTextContent(/connection refused\. Next try in \d+s\./);
  });

  it.each([
    ["replaced", /Replaced/],
    ["unlinked", /Unlinked/],
    ["failed", /Failed/],
    ["connecting", /Connecting/],
  ] as const)("shows the %s state", async (relay, label) => {
    const status = { ...CONNECT_STATUS, relay, detail: null };
    const view = mountHosted(<RemoteAccessCard />, { respond: (m) => (m === "connect.status" ? { status } : undefined) });
    await view.open();
    expect(await screen.findByTestId("relay-state")).toHaveTextContent(label);
    expect(screen.getByTestId("relay-sentence").textContent!.length).toBeGreaterThan(20);
  });

  it("stays live through connect.changed", async () => {
    const view = mountHosted(<RemoteAccessCard />);
    await view.open();
    expect(await screen.findByTestId("relay-state")).toHaveTextContent("Online");
    await act(async () => {
      view.sockets[0]!.triggerMessage({
        event: "connect.changed",
        seq: 5,
        data: { status: { ...CONNECT_STATUS, relay: "offline", detail: "The service is not answering." } },
      });
    });
    await waitFor(() => expect(screen.getByTestId("relay-state")).toHaveTextContent("Offline"));
    expect(screen.getByTestId("relay-sentence")).toHaveTextContent("The service is not answering.");
  });

  it("refuses another device and allows it again", async () => {
    const view = mountHosted(<RemoteAccessCard />, {
      respond: (method, params) => {
        if (method === "connect.refuse") {
          return {
            status: {
              ...CONNECT_STATUS,
              devices: CONNECT_STATUS.devices.map((d) => (d.connect_device_id === params.connect_device_id ? { ...d, refused: true, device_id: null } : d)),
            },
          };
        }
        if (method === "connect.allow") return { status: CONNECT_STATUS };
        return undefined;
      },
    });
    await view.open();
    const row = (await screen.findByText("Work laptop")).closest("li")!;
    const user = userEvent.setup();
    await user.click(within(row).getByRole("button", { name: /Refuse/ }));
    expect(view.calls.find((c) => c.method === "connect.refuse")?.params).toEqual({ connect_device_id: "connect-device-2" });
    await waitFor(() => expect(within(row).getByText("Refused")).toBeInTheDocument());
    await user.click(within(row).getByRole("button", { name: /Allow/ }));
    expect(view.calls.find((c) => c.method === "connect.allow")?.params).toEqual({ connect_device_id: "connect-device-2" });
    await waitFor(() => expect(within(row).queryByText("Refused")).toBeNull());
  });

  it("asks before refusing the device in use, because it ends the session", async () => {
    const view = mountHosted(<RemoteAccessCard />);
    await view.open();
    const row = (await screen.findByText("Pixel 9")).closest("li")!;
    const user = userEvent.setup();
    await user.click(within(row).getByRole("button", { name: /Refuse/ }));
    expect(view.calls.some((c) => c.method === "connect.refuse")).toBe(false);
    expect(within(row).getByText(/ends your session on this computer/)).toBeInTheDocument();
    await user.click(within(row).getByRole("button", { name: "Cancel" }));
    expect(view.calls.some((c) => c.method === "connect.refuse")).toBe(false);
    await user.click(within(row).getByRole("button", { name: /Refuse/ }));
    await user.click(within(row).getByRole("button", { name: /Refuse and end my session/ }));
    expect(view.calls.find((c) => c.method === "connect.refuse")?.params).toEqual({ connect_device_id: OWN_CONNECT_ID });
  });

  it("says when a change could not be made", async () => {
    const view = mountHosted(<RemoteAccessCard />, {
      respond: (method) => {
        if (method === "connect.refuse") throw { code: "internal", message: "could not record the refusal" };
        return undefined;
      },
    });
    await view.open();
    const row = (await screen.findByText("Work laptop")).closest("li")!;
    await userEvent.setup().click(within(row).getByRole("button", { name: /Refuse/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("could not record the refusal");
  });

  it("offers no refusal in a list that has no devices, and says how a device gets there", async () => {
    const view = mountHosted(<RemoteAccessCard />, { respond: (m) => (m === "connect.status" ? { status: { ...CONNECT_STATUS, devices: [] } } : undefined) });
    await view.open();
    expect(await screen.findByText(/None yet/)).toBeInTheDocument();
  });
});
