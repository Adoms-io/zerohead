import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { POST_UPDATE_DISMISSED_KEY } from "../lib/updates";
import { mountHosted } from "../test/hostedHarness";
import { ADA, COMPANY, renderInShell, UPDATE_STATUS } from "../test/harness";
import { HomePage } from "./HomePage";

const ROUTES = [{ index: true, element: <HomePage /> }];

const INSTALLED_STATUS = {
  ...UPDATE_STATUS,
  running: "0.15.0",
  phase: { state: "done", version: "0.15.0" },
  result: "Updated to 0.15.0.",
  installed_notes: [
    {
      version: "0.15.0",
      date: "2026-12-11",
      notes: "### Added\n- Post-update highlights.\n\n[Xss](javascript:alert(1)) ![Img](https://evil.example/i.png)",
    },
  ],
  whats_new_unseen: true,
};

afterEach(() => window.localStorage.clear());

describe("Home post-update What's new banner (plan/37)", () => {
  it("shows on Home after updating, expands SafeMarkdown, and dismisses via update.dismiss_notes", async () => {
    const user = userEvent.setup();
    let status = { ...INSTALLED_STATUS };
    const { calls } = await renderInShell({
      entry: "/",
      routes: ROUTES,
      serverApiLevel: 36,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "update.status": () => status,
        "update.dismiss_notes": (p) => {
          status = { ...status, whats_new_unseen: false };
          expect(p).toEqual({ version: "0.15.0" });
          return status;
        },
      },
    });

    const banner = await screen.findByTestId("home-whats-new");
    expect(banner).toHaveTextContent("Updated to 0.15.0 —");
    expect(screen.queryByTestId("home-whats-new-body")).toBeNull();

    await user.click(within(banner).getByRole("button", { name: "What's new" }));
    const body = await screen.findByTestId("home-whats-new-body");
    expect(body).toHaveTextContent("Post-update highlights.");
    expect(body.querySelector("img")).toBeNull();
    expect(body.querySelector("a[href^='javascript:']")).toBeNull();

    await user.click(within(banner).getByRole("button", { name: "Dismiss what's new for 0.15.0" }));
    await waitFor(() => expect(screen.queryByTestId("home-whats-new")).toBeNull());
    expect(calls.filter((c) => c.method === "update.dismiss_notes")).toHaveLength(1);
  });

  it("falls back to localStorage dismissal in hosted/remote sessions without calling update.dismiss_notes", async () => {
    const user = userEvent.setup();
    window.localStorage.setItem("zerohead.active_company_id", COMPANY.id);
    const view = mountHosted(<HomePage />, {
      respond: (method) => {
        if (method === "connect.status") {
          return { status: {}, server: { version: "0.15.0", api_level: 36, min_app_level: 1 } };
        }
        if (method === "companies.list") return { companies: [COMPANY] };
        if (method === "agents.list") return { agents: [ADA] };
        if (method === "tasks.list") return { tasks: [] };
        if (method === "runs.list") return { runs: [] };
        if (method === "projects.list") return { projects: [] };
        if (method === "memory.proposals") return { proposals: [] };
        if (method === "approvals.list") return { approvals: [] };
        if (method === "budgets.list") return { budgets: [] };
        if (method === "budgets.incidents") return { incidents: [] };
        if (method === "costs.summary") return { rows: [] };
        if (method === "assistants.list_threads") return { threads: [] };
        if (method === "openrouter.status") return { key: { set: false } };
        if (method === "openrouter.waiting") return { agents: [] };
        if (method === "openrouter.models") return { source: "fallback", models: [] };
        if (method === "harness.list") return { harnesses: [] };
        if (method === "harness.models") return { catalogs: [] };
        if (method === "composio.status") return { key: { set: false } };
        if (method === "inbox.list") return { items: [], unread_count: 0, needs_count: 0 };
        if (method === "fallback.cooldowns") return { cooldowns: [] };
        if (method === "update.status") return INSTALLED_STATUS;
        return undefined;
      },
    });
    await view.open();
    const banner = await screen.findByTestId("home-whats-new");
    await user.click(within(banner).getByRole("button", { name: "Dismiss what's new for 0.15.0" }));
    await waitFor(() => expect(screen.queryByTestId("home-whats-new")).toBeNull());
    expect(window.localStorage.getItem(POST_UPDATE_DISMISSED_KEY)).toBe("0.15.0");
    expect(view.calls.filter((c) => c.method === "update.dismiss_notes")).toHaveLength(0);
  });
});
