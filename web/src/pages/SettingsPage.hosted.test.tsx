import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CONNECT_STATUS, mountHosted, OWN_CONNECT_ID } from "../test/hostedHarness";

// The build flag: this file tests the hosted build, which is the one with News by email.
vi.hoisted(() => {
  (globalThis as { __ZEROHEAD_HOSTED__?: boolean }).__ZEROHEAD_HOSTED__ = true;
});

import { SettingsPage } from "./SettingsPage";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("Settings through Connect", () => {
  it("shows the hosted session, the Remote access screen, and no local pairing or HTTP health call", async () => {
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockImplementation(async () => Response.json({ marketing: { status: "off", changed_at: null, can_send: true } }));
    const view = mountHosted(<SettingsPage section="devices" />);
    await view.open();
    expect(await screen.findByText("Studio Mac through https://connect.test")).toBeInTheDocument();
    expect(screen.getByText("v0.1.0")).toBeInTheDocument();
    expect(screen.getByTestId("remote-access")).toBeInTheDocument();
    expect(await screen.findByTestId("relay-state")).toHaveTextContent("Online");
    expect(screen.queryByText(/zerohead pair/)).toBeNull();
    expect(screen.queryByRole("button", { name: /Sign out locally/ })).toBeNull();
    // `/api/health` is plain HTTP: nothing about the computer may be asked that way.
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("shows News by email to a signed-in account, with the choice the service holds", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      Response.json({ marketing: { status: "pending", changed_at: 5, can_send: true } }),
    );
    const view = mountHosted(<SettingsPage section="general" />);
    await view.open();
    const card = await screen.findByTestId("news-by-email");
    expect(await within(card).findByRole("checkbox", { name: "Email me news about zerohead" })).toBeChecked();
    expect(within(card).getByText("Check your email to confirm.")).toBeInTheDocument();
    expect(fetchSpy.mock.calls.map(([url]) => url)).toEqual(["/v1/me/marketing"]);
  });

  it("shows no News by email to a device paired with a code, and asks the service nothing", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    const view = mountHosted(<SettingsPage section="general" />, { session: { account: null } });
    await view.open();
    // Long enough for a card that is loaded apart to have come.
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(screen.queryByTestId("news-by-email")).toBeNull();
    expect(screen.queryByRole("checkbox", { name: "Email me news about zerohead" })).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("shows code-paired device notice in Devices & remote without account actions", async () => {
    const view = mountHosted(<SettingsPage section="devices" />, { session: { account: null } });
    await view.open();
    expect(await screen.findByText(/Paired with a code/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
  });

  it("explains that revoking a Connect device also refuses it, and that only Allow brings it back", async () => {
    const view = mountHosted(<SettingsPage section="devices" />);
    await view.open();
    const note = await screen.findByTestId("connect-revoke-note");
    expect(note).toHaveTextContent(/also refused when you revoke it/);
    expect(note).toHaveTextContent(/Only Allow/);
    const list = (await screen.findByText("Paired devices")).closest("div")!.parentElement!;
    const row = within(list).getByText("Work laptop").closest("li")!;
    expect(within(row).getByText("Connect")).toBeInTheDocument();
    await userEvent.setup().click(within(row).getByRole("button", { name: /Revoke/ }));
    expect(within(row).getByText(/also refuses this device on the computer/)).toBeInTheDocument();
    expect(within(row).getByText(/Only Allow brings it back/)).toBeInTheDocument();
  });

  it("revoking the device in use warns that it ends the session, and does not pretend to pair again", async () => {
    const view = mountHosted(<SettingsPage section="devices" />, {
      respond: (method) => (method === "devices.revoke" ? {} : undefined),
    });
    await view.open();
    const list = (await screen.findByText("Paired devices")).closest("div")!.parentElement!;
    const row = (await within(list).findByText("Pixel 9")).closest("li")!;
    const user = userEvent.setup();
    await user.click(within(row).getByRole("button", { name: /Revoke/ }));
    expect(within(row).getByText(/ends your own session/)).toBeInTheDocument();
    await user.click(within(row).getByRole("button", { name: /Confirm revoke/ }));
    await waitFor(() => expect(view.calls.some((c) => c.method === "devices.revoke")).toBe(true));
    expect(view.client.getSnapshot().state).not.toBe("unpaired");
  });

  it("signs out, switches computer and forgets the device, the last one after asking", async () => {
    const signOut = vi.fn(async () => undefined);
    const switchComputer = vi.fn();
    const forgetDevice = vi.fn(async () => undefined);
    const view = mountHosted(<SettingsPage section="devices" />, { session: { signOut, switchComputer, forgetDevice } });
    await view.open();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: "Sign out" }));
    expect(signOut).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Choose another computer" }));
    expect(switchComputer).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: /Forget this device…/ }));
    expect(forgetDevice).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Forget this device" }));
    expect(forgetDevice).toHaveBeenCalledTimes(1);
  });

  it("says when signing out failed", async () => {
    const view = mountHosted(<SettingsPage section="devices" />, {
      session: { signOut: async () => Promise.reject(new Error("The service did not answer.")) },
    });
    await view.open();
    await userEvent.setup().click(await screen.findByRole("button", { name: "Sign out" }));
    expect(await screen.findByText("The service did not answer.")).toBeInTheDocument();
  });

  it("stays usable while the relay is replaced: the Remote access state follows the event", async () => {
    const view = mountHosted(<SettingsPage section="devices" />);
    await view.open();
    expect(await screen.findByTestId("relay-state")).toHaveTextContent("Online");
    await act(async () => {
      view.sockets[0]!.triggerMessage({
        event: "connect.changed",
        seq: 9,
        data: { status: { ...CONNECT_STATUS, relay: "replaced", detail: null, devices: CONNECT_STATUS.devices.filter((d) => d.connect_device_id === OWN_CONNECT_ID) } },
      });
    });
    await waitFor(() => expect(screen.getByTestId("relay-state")).toHaveTextContent("Replaced"));
  });
});
