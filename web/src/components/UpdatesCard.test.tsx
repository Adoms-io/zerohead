import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { mountHosted } from "../test/hostedHarness";
import { NEVER_ANSWERED, renderInShell, RpcFailure, UPDATE_STATUS, type RpcHandlers } from "../test/harness";
import { UpdatesCard } from "./UpdatesCard";

const ROUTES = [{ index: true, element: <UpdatesCard /> }];
const AVAILABLE = { ...UPDATE_STATUS, available: "0.2.0", result: "0.2.0 is available." };

async function card(handlers: RpcHandlers = {}, serverApiLevel = 8) {
  return renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel });
}
const callsOf = (calls: Array<{ method: string }>, method: string) =>
  calls.filter((c) => c.method === method).length;

afterEach(() => window.localStorage.clear());

describe("Settings → Updates", () => {
  it("says nothing about updates on a computer older than level 8, and asks nothing", async () => {
    const { calls } = await card({}, 7);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.queryByTestId("updates-card")).toBeNull();
    expect(screen.queryByText(/Check now/)).toBeNull();
    expect(callsOf(calls, "update.status")).toBe(0);
  });

  it("shows the line, the three modes and Check now", async () => {
    await card({ "update.status": () => UPDATE_STATUS });
    const view = await screen.findByTestId("updates-card");
    expect(await within(view).findByText(/zerohead 0\.1\.4\. Up to date, checked/)).toBeInTheDocument();
    const modes = within(view).getByRole("radiogroup", { name: "How zerohead updates" });
    expect(within(modes).getAllByRole("radio").map((r) => r.getAttribute("aria-label") ?? r.textContent)).toEqual([
      expect.stringContaining("Off"),
      expect.stringContaining("Notify"),
      expect.stringContaining("Automatic"),
    ]);
    expect(within(modes).getByRole("radio", { name: /Notify/ })).toBeChecked();
    expect(within(view).getByRole("button", { name: "Check now" })).toBeEnabled();
    expect(within(view).queryByRole("button", { name: "Update now" })).toBeNull();
  });

  it("Update now sends one update.apply per press and is disabled while the call goes", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "update.status": () => AVAILABLE,
      "update.apply": () => NEVER_ANSWERED,
    });
    const button = await screen.findByRole("button", { name: "Update now" });
    await user.dblClick(button);
    expect(callsOf(calls, "update.apply")).toBe(1);
    await waitFor(() => expect(screen.getByRole("button", { name: "Update now" })).toBeDisabled());
    expect(screen.getByRole("button", { name: "Check now" })).toBeDisabled();
    expect(screen.getByRole("radio", { name: /Automatic/ })).toBeDisabled();
  });

  it("a change of mode is sent once and the answer is shown", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "update.status": () => UPDATE_STATUS,
      "update.set_mode": (p) => ({ ...UPDATE_STATUS, mode: p.mode }),
    });
    const auto = await screen.findByRole("radio", { name: /Automatic/ });
    await user.dblClick(auto);
    await waitFor(() => expect(screen.getByRole("radio", { name: /Automatic/ })).toBeChecked());
    const sent = calls.filter((c) => c.method === "update.set_mode");
    expect(sent).toHaveLength(1);
    expect(sent[0]!.params).toEqual({ mode: "auto" });
  });

  it("Check now asks once and shows the answer", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "update.status": () => UPDATE_STATUS,
      "update.check": () => AVAILABLE,
    });
    await user.click(await screen.findByRole("button", { name: "Check now" }));
    expect(await screen.findByText("0.2.0 is available.")).toBeInTheDocument();
    expect(callsOf(calls, "update.check")).toBe(1);
  });

  it("follows update.changed without a reload, through waiting and restarting", async () => {
    const { emitInstall } = await card({ "update.status": () => AVAILABLE });
    await screen.findByText("0.2.0 is available.");
    await emitInstall("update.changed", {
      status: { ...AVAILABLE, phase: { state: "waiting", version: "0.2.0" }, runs_going: 1 },
    });
    expect(await screen.findByText("Updating to 0.2.0: waiting for 1 run to end.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Update now" })).toBeNull();
    await emitInstall("update.changed", {
      status: {
        ...AVAILABLE,
        phase: { state: "restarting", version: "0.2.0" },
        detail: "Restarting to finish the update to 0.2.0.",
      },
    });
    expect(await screen.findByText("Restarting to finish the update to 0.2.0.")).toBeInTheDocument();
  });

  it("says why this computer cannot update, and offers no Update now", async () => {
    await card({
      "update.status": () => ({
        ...AVAILABLE,
        can_update: false,
        why_not: "This zerohead was built from source. Update it with git pull and cargo build.",
      }),
    });
    expect(await screen.findByText(/built from source/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Update now" })).toBeNull();
  });

  it("shows the computer's words when a call is refused", async () => {
    const user = userEvent.setup();
    await card({
      "update.status": () => AVAILABLE,
      "update.apply": () => {
        throw new RpcFailure("conflict", "An update is going already.");
      },
    });
    await user.click(await screen.findByRole("button", { name: "Update now" }));
    expect(await screen.findByText("An update is going already.")).toBeInTheDocument();
    // The button is back once the call ended.
    expect(screen.getByRole("button", { name: "Update now" })).toBeEnabled();
  });

  it("through Connect shows the state and none of the controls", async () => {
    const view = mountHosted(<UpdatesCard />, {
      respond: (method) => {
        if (method === "connect.status") {
          return { status: {}, server: { version: "0.1.4", api_level: 8, min_app_level: 1 } };
        }
        if (method === "update.status") return AVAILABLE;
        return undefined;
      },
    });
    await view.open();
    expect(await screen.findByText("0.2.0 is available.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Update now" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Check now" })).toBeNull();
    expect(screen.queryByRole("radiogroup")).toBeNull();
    expect(screen.getByText(/Notify/)).toBeInTheDocument();
    expect(screen.getByText(/Do this on the computer itself/)).toBeInTheDocument();
  });
});
