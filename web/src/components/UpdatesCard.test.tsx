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

  it("a change of mode is sent once and the controls wait while the call goes", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "update.status": () => UPDATE_STATUS,
      "update.set_mode": () => NEVER_ANSWERED,
    });
    const auto = await screen.findByRole("radio", { name: /Automatic/ });
    await user.dblClick(auto);
    expect(callsOf(calls, "update.set_mode")).toBe(1);
    expect(calls.find((c) => c.method === "update.set_mode")!.params).toEqual({ mode: "auto" });
    await waitFor(() => expect(screen.getByRole("radio", { name: /Automatic/ })).toBeDisabled());
    expect(screen.getByRole("radio", { name: /Off/ })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Check now" })).toBeDisabled();
  });

  it("a change of mode shows the computer's answer", async () => {
    const user = userEvent.setup();
    await card({
      "update.status": () => UPDATE_STATUS,
      "update.set_mode": (p) => ({ ...UPDATE_STATUS, mode: p.mode }),
    });
    await user.click(await screen.findByRole("radio", { name: /Automatic/ }));
    await waitFor(() => expect(screen.getByRole("radio", { name: /Automatic/ })).toBeChecked());
  });

  it("says the computer's detail once in the ready phase, not twice", async () => {
    const detail = "zerohead 0.2.0 was downloaded and checked. Nothing was changed.";
    await card({
      "update.status": () => ({
        ...AVAILABLE,
        phase: { state: "ready", version: "0.2.0" },
        detail,
      }),
    });
    await screen.findByText(detail);
    expect(screen.getAllByText(detail)).toHaveLength(1);
  });

  it("after an update that did not finish, says so and offers Update now again", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "update.status": () => ({
        ...AVAILABLE,
        result: "The update to 0.2.0 did not finish.",
      }),
      "update.apply": () => NEVER_ANSWERED,
    });
    expect(await screen.findByText("The update to 0.2.0 did not finish.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Update now" }));
    expect(callsOf(calls, "update.apply")).toBe(1);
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

  it("shows pre-update and post-update What's new disclosures and confirmation preview at level 35", async () => {
    const user = userEvent.setup();
    const withNotes = {
      ...AVAILABLE,
      running: "0.14.0",
      available: "0.15.0",
      result: "0.15.0 is available.",
      available_notes: [
        {
          version: "0.15.0",
          date: "2026-12-11",
          notes: "### Added\n- Pre-update feature.\n\n[Click](javascript:alert(1)) ![Img](https://evil.example/a.png)",
        },
        {
          version: "0.14.0",
          date: "2026-12-10",
          notes: "### Fixed\n- Intermediate fix.",
        },
      ],
      installed_notes: [
        {
          version: "0.14.0",
          date: "2026-12-10",
          notes: "### Added\n- Current version summary.",
        },
      ],
      whats_new_unseen: false,
    };
    const { calls } = await card(
      {
        "update.status": () => withNotes,
        "update.apply": () => ({ ...withNotes, phase: { state: "checking" } }),
      },
      35,
    );

    // Pre-update disclosure
    const preToggle = await screen.findByRole("button", { name: "What's new in 0.14.0–0.15.0" });
    expect(preToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(preToggle);
    const prePanel = await screen.findByTestId("updates-available-notes");
    expect(prePanel).toHaveTextContent("Pre-update feature.");
    expect(prePanel).toHaveTextContent("Intermediate fix.");
    expect(prePanel.querySelector("img")).toBeNull();
    expect(prePanel.querySelector("a[href^='javascript:']")).toBeNull();

    // Post-update persistent disclosure
    const postToggle = screen.getByRole("button", { name: "What's new in 0.14.0" });
    await user.click(postToggle);
    expect(await screen.findByTestId("updates-installed-notes")).toHaveTextContent(
      "Current version summary.",
    );

    // Pressing Update now opens confirmation sheet with preview instead of applying immediately.
    await user.click(screen.getByRole("button", { name: "Update now" }));
    expect(callsOf(calls, "update.apply")).toBe(0);
    const dialog = await screen.findByRole("dialog", { name: "Update zerohead to 0.15.0?" });
    expect(within(dialog).getByTestId("updates-confirm-notes")).toHaveTextContent("Pre-update feature.");
    expect(within(dialog).getByRole("button", { name: "Go back" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Update now" }));
    expect(callsOf(calls, "update.apply")).toBe(1);
  });
});
