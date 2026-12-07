import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { UpdateNotice } from "./UpdateNotice";
import { NOTICE_DISMISSED_KEY } from "../lib/updates";
import { mountHosted } from "../test/hostedHarness";
import { renderInShell, UPDATE_STATUS, type RpcHandlers } from "../test/harness";

const AVAILABLE = { ...UPDATE_STATUS, available: "0.2.0", result: "0.2.0 is available." };
const ROUTES = [{ index: true, element: <p>Page</p> }];

async function shell(handlers: RpcHandlers, serverApiLevel = 8) {
  return renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel });
}

afterEach(() => window.localStorage.clear());

describe("the update notice", () => {
  it("shows one calm line in notify mode", async () => {
    await shell({ "update.status": () => AVAILABLE });
    const notice = await screen.findByTestId("update-notice");
    expect(notice).toHaveTextContent("zerohead 0.2.0 is available.");
    expect(notice).toHaveAttribute("role", "status");
    expect(screen.getByRole("button", { name: "Update" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Dismiss update notice for 0.2.0" })).toBeInTheDocument();
  });

  it("is not shown in off or automatic mode", async () => {
    await shell({ "update.status": () => ({ ...AVAILABLE, mode: "auto" }) });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(screen.queryByTestId("update-notice")).toBeNull();
  });

  it("is not shown on a computer older than level 8, and asks nothing", async () => {
    const { calls } = await shell({ "update.status": () => AVAILABLE }, 7);
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(screen.queryByTestId("update-notice")).toBeNull();
    expect(calls.some((c) => c.method === "update.status")).toBe(false);
  });

  it("is dismissed for that version only, and kept across a reload", async () => {
    const user = userEvent.setup();
    const { emitInstall } = await shell({ "update.status": () => AVAILABLE });
    await user.click(await screen.findByRole("button", { name: "Dismiss update notice for 0.2.0" }));
    expect(screen.queryByTestId("update-notice")).toBeNull();
    expect(window.localStorage.getItem(NOTICE_DISMISSED_KEY)).toBe("0.2.0");
    // The same version again: still quiet. A newer one: shown.
    await emitInstall("update.changed", { status: AVAILABLE });
    expect(screen.queryByTestId("update-notice")).toBeNull();
    await emitInstall("update.changed", { status: { ...AVAILABLE, available: "0.2.1" } });
    expect(await screen.findByTestId("update-notice")).toHaveTextContent("zerohead 0.2.1 is available.");
  });

  it("stays dismissed from an earlier visit", async () => {
    window.localStorage.setItem(NOTICE_DISMISSED_KEY, "0.2.0");
    await shell({ "update.status": () => AVAILABLE });
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(screen.queryByTestId("update-notice")).toBeNull();
  });

  it("Update sends one update.apply and leaves when the update goes on", async () => {
    const user = userEvent.setup();
    const { calls, emitInstall } = await shell({
      "update.status": () => AVAILABLE,
      "update.apply": () => ({ ...AVAILABLE, phase: { state: "checking" } }),
    });
    await user.dblClick(await screen.findByRole("button", { name: "Update" }));
    expect(calls.filter((c) => c.method === "update.apply")).toHaveLength(1);
    await emitInstall("update.changed", {
      status: { ...AVAILABLE, phase: { state: "waiting", version: "0.2.0" }, runs_going: 1 },
    });
    await waitFor(() => expect(screen.queryByTestId("update-notice")).toBeNull());
  });

  it("appears live from update.changed", async () => {
    const { emitInstall } = await shell({ "update.status": () => UPDATE_STATUS });
    await screen.findByText("Page");
    expect(screen.queryByTestId("update-notice")).toBeNull();
    await emitInstall("update.changed", { status: AVAILABLE });
    expect(await screen.findByTestId("update-notice")).toBeInTheDocument();
  });

  it("has no Update button through Connect, only the line", async () => {
    const view = mountHosted(<UpdateNotice />, {
      respond: (method) => {
        if (method === "connect.status") {
          return { status: {}, server: { version: "0.1.4", api_level: 8, min_app_level: 1 } };
        }
        return method === "update.status" ? AVAILABLE : undefined;
      },
    });
    await view.open();
    expect(await screen.findByTestId("update-notice")).toHaveTextContent("zerohead 0.2.0 is available.");
    expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
    expect(screen.getByRole("button", { name: "Dismiss update notice for 0.2.0" })).toBeInTheDocument();
  });
});
