import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent } from "../api/types";
import { ADA, RpcFailure, renderInShell } from "../test/harness";
import { withoutAdapter } from "../test/noAdapter";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";

const ROUTES = [
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "tasks", element: <div>Tasks page</div> },
];

const WEB: Agent = {
  ...ADA,
  id: "agent-web",
  name: "Webby",
  adapter: "http",
  adapter_config: {
    url: "https://agent.test/run",
    headers: { Authorization: { set: true }, "X-Trace": { set: true } },
  },
};

function handlers(agents: Agent[], extra: Record<string, (p: Record<string, unknown>) => unknown> = {}) {
  return {
    "agents.list": () => ({ agents }),
    "agents.get": (p: Record<string, unknown>) => ({
      agent: agents.find((a) => a.id === p.agent_id),
    }),
    ...extra,
  };
}

describe("agent settings screens", () => {
  it("the agent screen shows its settings with every secret as set, never a value", async () => {
    await renderInShell({
      entry: "/agents/agent-web",
      routes: ROUTES,
      handlers: handlers([WEB]),
    });
    const settings = await screen.findByTestId("agent-settings");
    expect(within(settings).getByText("https://agent.test/run")).toBeInTheDocument();
    const headers = within(settings).getByRole("list", { name: "Headers" });
    expect(within(headers).getByText("Authorization")).toBeInTheDocument();
    expect(within(headers).getByText("X-Trace")).toBeInTheDocument();
    expect(within(headers).getAllByText("set")).toHaveLength(2);
    expect(settings.textContent).not.toMatch(/true/);
  });

  describe("a kind that has no adapter yet", () => {
    // Every kind has an adapter today: Cursor stands in for the next one.
    withoutAdapter("cursor");

    it("the agent screen says an agent of a kind with no adapter cannot run", async () => {
      const old: Agent = { ...ADA, id: "agent-old", name: "Oldie", adapter: "cursor", adapter_config: { command: "cursor-agent" } };
      await renderInShell({
        entry: "/agents/agent-old",
        routes: ROUTES,
        handlers: handlers([old]),
      });
      expect(await screen.findByText(/Cursor is not available yet, so this agent cannot run\./)).toBeInTheDocument();
      expect(screen.getByTestId("unavailable-settings")).toHaveTextContent("cursor-agent");
    });
  });

  it("leaving a new agent form with typed text asks first, and keeping it keeps everything", async () => {
    const user = userEvent.setup();
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: handlers([]) });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    await user.click(await screen.findByRole("button", { name: "More settings" }));
    await user.type(await screen.findByLabelText("Name"), "Half done");
    await user.click(await screen.findByTestId("agent-form-more"));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "API_KEY");

    // Cancel, the close button and the shell navigation are all guarded.
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    const dialog = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(dialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Name")).toHaveValue("Half done");
    expect(screen.getByLabelText("Variable name 1")).toHaveValue("API_KEY");

    await user.click(screen.getByRole("button", { name: "Close" }));
    await user.click(
      within(await screen.findByRole("dialog", { name: "Discard unsaved changes?" })).getByRole(
        "button",
        { name: "Discard changes" },
      ),
    );
    await waitFor(() => expect(screen.queryByLabelText("Name")).toBeNull());

    // A form with nothing typed closes freely.
    await user.click(screen.getByRole("button", { name: "New agent" }));
    await user.click(await screen.findByRole("button", { name: "More settings" }));
    await screen.findByLabelText("Name");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByLabelText("Name")).toBeNull());
    expect(screen.queryByRole("dialog", { name: "Discard unsaved changes?" })).toBeNull();
  });

  it("a change to a saved agent's secret list is unsaved, and navigating away asks first", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/agents/agent-web",
      routes: ROUTES,
      handlers: handlers([WEB]),
    });
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    await user.click(await screen.findByTestId("agent-form-more"));
    await user.click(await screen.findByRole("button", { name: "Remove X-Trace" }));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("dialog", { name: "Discard unsaved changes?" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(screen.queryByLabelText("Address")).toBeNull());
    expect(router.state.location.pathname).toBe("/agents/agent-web");
  });

  it("saves a changed agent through the form and never puts the typed value on the page afterwards", async () => {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    await renderInShell({
      entry: "/agents/agent-web",
      routes: ROUTES,
      handlers: handlers([WEB], {
        "agents.update": (params) => {
          sent.push(params);
          return { agent: WEB };
        },
      }),
    });
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    await user.click(await screen.findByTestId("agent-form-more"));
    await user.click(await screen.findByRole("button", { name: "Replace Authorization" }));
    await user.type(screen.getByLabelText("New value for Authorization"), "Bearer brand-new-secret");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]!.adapter_config).toEqual({
      url: "https://agent.test/run",
      headers: { Authorization: "Bearer brand-new-secret", "X-Trace": { set: true } },
    });
    await waitFor(() => expect(screen.queryByLabelText("Address")).toBeNull());
    expect(document.body.innerHTML).not.toContain("brand-new-secret");
  });

  it("a refused save leaves the form open with what was typed and the server's message", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      handlers: handlers([], {
        "agents.create": () => {
          throw new RpcFailure("invalid", "adapter_config.command: required for a process agent");
        },
      }),
    });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    await user.click(await screen.findByRole("button", { name: "More settings" }));
    await user.type(await screen.findByLabelText("Name"), "Proc");
    await user.type(screen.getByLabelText("What it does"), "Runner");
    await user.selectOptions(screen.getByLabelText("Runs on"), "process");
    await user.type(screen.getByLabelText("Command"), "/bin/agent");
    await user.click(screen.getByTestId("agent-form-more"));
    await user.click(screen.getByRole("button", { name: "Add variable" }));
    await user.type(screen.getByLabelText("Variable name 1"), "API_KEY");
    await user.type(screen.getByLabelText("Value 1"), "secret-typed-value");
    await user.click(screen.getByRole("button", { name: "Create agent" }));
    expect(await screen.findByText(/required for a process agent/)).toBeInTheDocument();
    expect(screen.getByLabelText("Value 1")).toHaveValue("secret-typed-value");
    expect(screen.getByLabelText("Command")).toHaveValue("/bin/agent");
  });
});
