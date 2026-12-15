import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { COMPOSIO_API_LEVEL, COMPOSIO_CLI_API_LEVEL, TRIGGERS_API_LEVEL } from "../api/serverInfo";
import type { ComposioStatus } from "../api/types";
import { mountHosted } from "../test/hostedHarness";
import { renderInShell, type RpcHandlers } from "../test/harness";
import { ComposioCard } from "./ComposioCard";

const ROUTES = [{ index: true, element: <ComposioCard /> }];

async function renderCard(handlers: RpcHandlers = {}, serverApiLevel = COMPOSIO_API_LEVEL) {
  return renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel });
}

afterEach(() => window.localStorage.clear());

describe("Settings → Composio", () => {
  it("renders nothing on a computer below COMPOSIO_API_LEVEL", async () => {
    const { calls } = await renderCard({}, COMPOSIO_API_LEVEL - 1);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.queryByTestId("composio-card")).toBeNull();
    expect(calls.filter((c) => c.method === "composio.status")).toHaveLength(0);
  });

  it("saves a Composio API key once, clears the field, and never shows the key", async () => {
    const user = userEvent.setup();
    const key = ["made", "up", "composio", "ui", "key"].join("-");
    let current: ComposioStatus = { key: { set: false }, triggers: { on: false, linked: false } };

    const { calls } = await renderCard({
      "composio.status": () => current,
      "composio.set_key": (params) => {
        expect(params.api_key).toBe(key);
        current = { key: { set: true }, verified_at: 1_700_000_000_000, triggers: { on: false, linked: false } };
        return { status: current };
      },
      "composio.test_key": () => ({ ok: true, status: current }),
      "composio.remove_key": () => {
        current = { key: { set: false }, triggers: { on: false, linked: false } };
        return current;
      },
    });

    const input = await screen.findByLabelText("Composio API key");
    await user.type(input, key);
    await user.click(screen.getByRole("button", { name: "Save and test key" }));

    await waitFor(() => {
      expect(screen.getByTestId("composio-key-state")).toHaveTextContent("Set");
    });
    expect(document.body.textContent).not.toContain(key);
    expect(calls.filter((c) => c.method === "composio.set_key")).toHaveLength(1);

    await user.click(screen.getByRole("button", { name: "Test key" }));
    await waitFor(() => {
      expect(screen.getByText(/Key is working/i)).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: "Remove key" }));
    await user.click(screen.getByRole("button", { name: "Confirm remove" }));
    await waitFor(() => {
      expect(screen.getByTestId("composio-key-state")).toHaveTextContent("Not set");
    });
  });

  it("turns triggers on once, and only on a computer linked to Connect", async () => {
    const user = userEvent.setup();
    let current: ComposioStatus = { key: { set: true }, triggers: { on: false, linked: true } };
    const { calls } = await renderCard(
      {
        "composio.status": () => current,
        "composio.set_triggers": (params) => {
          current = { ...current, triggers: { on: Boolean(params.on), linked: true, since: 1 } };
          return current;
        },
      },
      TRIGGERS_API_LEVEL,
    );
    await user.dblClick(await screen.findByRole("button", { name: "Turn on triggers" }));
    await waitFor(() => {
      expect(screen.getByTestId("composio-triggers")).toHaveTextContent(/Triggers are on/);
    });
    expect(calls.filter((c) => c.method === "composio.set_triggers")).toHaveLength(1);
    expect(calls.find((c) => c.method === "composio.set_triggers")?.params).toEqual({ on: true });
  });

  it("says triggers need Connect when the computer is not linked", async () => {
    await renderCard(
      { "composio.status": () => ({ key: { set: true }, triggers: { on: false, linked: false } }) },
      TRIGGERS_API_LEVEL,
    );
    expect(await screen.findByText(/need this computer linked to zerohead Connect/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Turn on triggers" })).toBeNull();
  });

  it("shows read-only state and no key controls in a remote (hosted) session", async () => {
    const view = mountHosted(<ComposioCard />, {
      respond: (method) => {
        if (method === "connect.status") {
          return {
            status: {},
            server: { version: "0.2.0", api_level: COMPOSIO_API_LEVEL, min_app_level: 1 },
          };
        }
        if (method === "composio.status") {
          return { key: { set: true }, verified_at: 1_700_000_000_000 };
        }
        return undefined;
      },
    });
    await view.open();

    await waitFor(() => {
      expect(screen.getByTestId("composio-key-state")).toHaveTextContent("Set");
    });
    expect(screen.getByText(/Do this on the computer itself/i)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Save|Remove|Test key/i })).toBeNull();
  });

  it("signs in through the CLI and keeps the project key as an alternative", async () => {
    const user = userEvent.setup();
    let phase = "signed_out";
    const { calls } = await renderCard(
      {
        "composio.status": () => ({ key: { set: false }, triggers: { on: false, linked: false } }),
        "composio.cli_status": () => ({
          platform: "linux",
          offered: true,
          found: true,
          version: "0.6.6",
          version_ok: true,
          needed_version: "0.6.6",
          phase,
          calls: phase === "signed_in" ? "cli" : "none",
          key: { set: false },
          email: phase === "signed_in" ? "ada@example.com" : undefined,
          install: {},
        }),
        "composio.cli_login": () => {
          phase = "waiting";
          return {
            platform: "linux",
            offered: true,
            found: true,
            version_ok: true,
            needed_version: "0.6.6",
            phase: "waiting",
            calls: "none",
            key: { set: false },
            login_url: "https://dashboard.composio.dev/?cliKey=sess_test",
            install: {},
          };
        },
      },
      COMPOSIO_CLI_API_LEVEL,
    );
    await user.click(await screen.findByRole("button", { name: "Sign in" }));
    expect(calls.some((call) => call.method === "composio.cli_login")).toBe(true);
    expect(await screen.findByText("Waiting for you to sign in…")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open the sign-in page" })).toHaveAttribute(
      "href",
      "https://dashboard.composio.dev/?cliKey=sess_test",
    );
    expect(
      screen.getByText(
        "CLI sign-in connects one account per app for tools, not triggers. Triggers and multiple accounts for the same app need a Composio project API key.",
      ),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Use a project key instead" }));
    expect(screen.getByLabelText("Composio API key")).toBeInTheDocument();
  });
});
