import { cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { tool } from "../test/harnessTools";
import { AgentDetailPage } from "./AgentDetailPage";
import { HomePage } from "./HomePage";
import { SettingsPage } from "./SettingsPage";

afterEach(() => window.localStorage.clear());

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "settings", element: <SettingsPage /> },
  { path: "settings/:section", element: <SettingsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
];

const ON_OPENROUTER: Agent = {
  ...ADA,
  adapter: "pi",
  adapter_config: { provider: "openrouter", model: "anthropic/claude-sonnet-4-5" },
};

/** A computer at API level 13 whose OpenRouter key changes as the app presses its buttons. */
function computer(keySet: boolean, agent: Agent = ON_OPENROUTER) {
  const sent: string[] = [];
  let set = keySet;
  const status = () => ({ key: { set }, ...(set ? { verified_at: 1 } : {}) });
  const handlers: RpcHandlers = {
    "agents.list": () => ({ agents: [agent] }),
    "agents.get": () => ({ agent }),
    "harness.list": () => ({ harnesses: [tool("pi", { state: "connected" }), tool("claude_code", { state: "connected" })] }),
    "openrouter.status": status,
    "openrouter.waiting": () => ({ agents: set ? [] : [{ agent_id: agent.id, runs: 3 }] }),
    "openrouter.set_key": (p) => {
      sent.push(`set ${typeof p["api_key"] === "string" ? "typed" : "?"}`);
      set = true;
      return { status: status() };
    },
    "openrouter.remove_key": () => {
      sent.push("remove");
      set = false;
      return status();
    },
  };
  return { handlers, sent };
}

const open = (entry: string, handlers: RpcHandlers, level = 13) =>
  renderInShell({ entry, routes: ROUTES, handlers, serverApiLevel: level });

describe("OpenRouter (plan/15)", () => {
  it("is on Home when an agent waits for the key, with its runs and the way to Settings", async () => {
    await open("/", computer(false).handlers);
    const main = await screen.findByRole("main");
    expect(await within(main).findByText("OpenRouter key is not set")).toBeInTheDocument();
    expect(
      await within(main).findByText(
        "Ada has 3 runs waiting for OpenRouter. They start when you add a key; runs older than 7 days are dropped then.",
      ),
    ).toBeInTheDocument();
    expect(within(main).getByRole("link", { name: "Add key" })).toHaveAttribute(
      "href",
      "/settings/tools#openrouter",
    );
  });

  it("is not on Home with a key, below level 13, or for an agent that does not use it", async () => {
    for (const [handlers, level] of [
      [computer(true).handlers, 13],
      [computer(false).handlers, 12],
      [computer(false, ADA).handlers, 13],
    ] as const) {
      const view = await open("/", handlers, level);
      const main = await screen.findByRole("main");
      await waitFor(() => expect(within(main).getByRole("heading", { level: 1 })).toHaveTextContent(/All quiet/));
      expect(within(main).queryByText("OpenRouter key is not set")).toBeNull();
      if (level < 13) expect(view.calls.some((c) => c.method.startsWith("openrouter."))).toBe(false);
      cleanup();
    }
  });

  it("saves a key in Settings with one call, and removes it only after the question", async () => {
    const user = userEvent.setup();
    const { handlers, sent } = computer(false);
    await open("/settings#openrouter", handlers);
    const card = await screen.findByTestId("openrouter-card");
    await waitFor(() => expect(within(card).getByTestId("openrouter-key-state")).toHaveTextContent("Not set"));
    await user.type(within(card).getByLabelText("OpenRouter key"), ["made", "up", "key"].join("-"));
    await user.click(within(card).getByRole("button", { name: "Save and test key" }));
    await waitFor(() => expect(within(card).getByTestId("openrouter-key-state")).toHaveTextContent("Set"));
    expect(sent).toEqual(["set typed"]);
    expect(within(card).queryByLabelText("OpenRouter key")).toBeNull();
    expect(within(card).getByText(/Last verified/)).toBeInTheDocument();

    await user.click(within(card).getByRole("button", { name: "Remove key" }));
    const question = await screen.findByRole("dialog", { name: "Remove the OpenRouter key?" });
    expect(sent).toEqual(["set typed"]);
    await user.click(within(question).getByRole("button", { name: "Remove key" }));
    await waitFor(() => expect(within(card).getByTestId("openrouter-key-state")).toHaveTextContent("Not set"));
    expect(sent).toEqual(["set typed", "remove"]);
  });

  it("says a refused key once when Test key fails", async () => {
    const user = userEvent.setup();
    const refused = "OpenRouter refused the saved key. Replace it in Settings.";
    const { handlers } = computer(true);
    handlers["openrouter.test_key"] = () => ({ ok: false, status: { key: { set: true }, error: refused } });
    await open("/settings#openrouter", handlers);
    const card = await screen.findByTestId("openrouter-card");
    await user.click(await within(card).findByRole("button", { name: "Test key" }));
    await waitFor(() => expect(within(card).getByText(refused)).toBeInTheDocument());
    expect(within(card).getAllByRole("alert")).toHaveLength(1);
  });

  it("names the model on the agent's page and says it waits for the key", async () => {
    await open(`/agents/${ADA.id}`, computer(false).handlers);
    expect((await screen.findAllByText("Pi · OpenRouter · anthropic/claude-sonnet-4-5")).length).toBeGreaterThan(0);
    expect(await screen.findByText("Waiting for an OpenRouter key.")).toBeInTheDocument();
  });
});
