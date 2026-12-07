import { cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, HarnessInfo, Run, Task } from "../api/types";
import { AgentDetailPage } from "../pages/AgentDetailPage";
import { AgentsPage } from "../pages/AgentsPage";
import { HomePage } from "../pages/HomePage";
import { ADA, COMPANY, NEVER_ANSWERED, RpcFailure, renderInShell } from "../test/harness";
import { NewAgentDialog } from "./NewAgentDialog";

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "settings/agent-tools", element: <div>Agent tools screen</div> },
];

const BO: Agent = {
  ...ADA,
  id: "agent-2",
  name: "Bo",
  title: "Product Designer",
  reports_to: ADA.id,
};

function harness(
  name: HarnessInfo["harness"],
  label: string,
  state: HarnessInfo["state"],
  extra: Partial<HarnessInfo> = {},
): HarnessInfo {
  return {
    harness: name,
    label,
    program: name === "claude_code" ? "claude" : name,
    state,
    version: state === "connected" ? "1.2.3" : null,
    check: state === "connected" ? { version: "1.2.3", sign_in: "signed_in", checked_at: 1 } : null,
    install: { command: "curl ...", vendor_url: "https://example.test", supported: true, run: null },
    ...extra,
  };
}

const TWO_CONNECTED = [
  harness("claude_code", "Claude Code", "connected"),
  harness("codex", "Codex", "connected"),
  harness("cursor", "Cursor", "not_connected"),
  harness("opencode", "OpenCode", "not_installed"),
  harness("pi", "Pi", "not_installed"),
];

const ONE_CONNECTED = [
  harness("claude_code", "Claude Code", "connected"),
  harness("codex", "Codex", "not_installed"),
];

/** The introduction task the server makes with the agent: same `created_at` as the agent. */
function introTask(agent: Agent, extra: Partial<Task> = {}): Task {
  return {
    id: "task-intro",
    number: 1,
    title: "Get to know the company and write your instructions",
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: agent.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 0,
    blocked_by: [],
    created_at: agent.created_at,
    updated_at: agent.created_at,
    ...extra,
  };
}

function introRun(agent: Agent, status: Run["status"]): Run {
  const ended = status !== "queued" && status !== "running";
  return {
    id: "run-intro",
    agent_id: agent.id,
    task_id: "task-intro",
    status,
    started_at: 2,
    finished_at: ended ? 3 : null,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: 2,
    updated_at: 2,
  };
}

const NONE_CONNECTED = [
  harness("claude_code", "Claude Code", "not_connected"),
  harness("codex", "Codex", "not_installed"),
];

describe("NewAgentDialog: the New agent sheet", () => {
  const CREATED: Agent = {
    ...ADA,
    id: "agent-3",
    name: "Cy",
    title: "Writes backend tests",
    reports_to: null,
    adapter: "codex",
  };

  async function openSheet(options: {
    agents?: Agent[];
    harnesses?: HarnessInfo[];
    level?: number;
    create?: (params: Record<string, unknown>) => unknown;
    /** The introduction's run once the agent exists: running unless a test says otherwise. */
    run?: Run["status"] | null;
    harnessList?: () => unknown;
    /** Whether the computer's OpenRouter key is set (asked at API level 13). */
    openRouterSet?: boolean;
  }) {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    let created: Agent = CREATED;
    let exists = false;
    const run = options.run === undefined ? "running" : options.run;
    const rendered = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: options.level ?? 10,
      handlers: {
        "agents.list": () => ({ agents: options.agents ?? [ADA, BO] }),
        "agents.get": () => ({ agent: created }),
        "tasks.list": () => ({ tasks: exists ? [introTask(created)] : [] }),
        "runs.list": () => ({ runs: exists && run ? [introRun(created, run)] : [] }),
        "harness.list":
          options.harnessList ?? (() => ({ harnesses: options.harnesses ?? TWO_CONNECTED })),
        "openrouter.status": () => ({ key: { set: options.openRouterSet ?? false } }),
        "agents.create": (params) => {
          sent.push(params);
          if (options.create) return options.create(params);
          created = { ...CREATED, independent: params.independent === true };
          exists = true;
          return { agent: created };
        },
      },
    });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const sheet = await screen.findByRole("dialog", { name: "New agent" });
    return { user, sent, sheet, ...rendered };
  }

  it("is one small sheet: name, a line, the tool chips, Reports to You, More settings and Create", async () => {
    const { user, sheet } = await openSheet({});
    expect(sheet).not.toHaveAttribute("data-fullscreen");
    expect(within(sheet).getByLabelText("Name")).toHaveFocus();
    expect(within(sheet).getByLabelText("Name")).toHaveAttribute("placeholder", "Name");
    expect(within(sheet).getByLabelText("What it does")).toHaveAttribute(
      "placeholder",
      "What it does, in a few words",
    );
    // No step bars, no Cancel, Back or Next.
    for (const gone of ["Cancel", "Back", "Next", "Done"]) {
      expect(within(sheet).queryByRole("button", { name: gone })).toBeNull();
    }
    expect(within(sheet).queryByText(/of 3/)).toBeNull();
    expect(within(sheet).getByRole("button", { name: "More settings" })).toBeInTheDocument();
    const create = within(sheet).getByRole("button", { name: "Create" });
    expect(create).toBeDisabled();

    // The face follows the name.
    await user.type(within(sheet).getByLabelText("Name"), "cy");
    expect(sheet.querySelector(".face")).toHaveTextContent("C");
    expect(create).toBeDisabled();
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    expect(create).toBeEnabled();

    // The tool chips: connected tools only, the first chosen, with its limit under them.
    const chips = within(sheet).getByRole("radiogroup", { name: "Runs on" });
    expect(within(chips).getAllByRole("radio")).toHaveLength(2);
    const claude = within(chips).getByRole("radio", { name: "Claude Code" });
    const codex = within(chips).getByRole("radio", { name: "Codex" });
    expect(claude).toHaveAttribute("aria-checked", "true");
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);
    await user.click(codex);
    expect(codex).toHaveAttribute("aria-checked", "true");
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(/Codex reports no price/);
    // Arrow keys move the choice.
    codex.focus();
    await user.keyboard("{ArrowLeft}");
    expect(claude).toHaveAttribute("aria-checked", "true");
    expect(claude).toHaveFocus();

    // Reports to You by default, and the switch under it, off.
    expect(within(sheet).getByRole("button", { name: /Reports to You/ })).toBeInTheDocument();
    expect(within(sheet).getByRole("switch", { name: /Works on its own/ })).toHaveAttribute(
      "aria-checked",
      "false",
    );
  });

  it("creates with one agents.create {introduce: true}, closes and opens the new agent's page", async () => {
    const { user, sent, sheet, router } = await openSheet({});
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("radio", { name: "Codex" }));
    await user.click(within(sheet).getByRole("button", { name: "Create" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
    expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull();
    expect(screen.queryByRole("dialog", { name: /Discard/ })).toBeNull();
    expect(sent).toEqual([
      {
        company_id: COMPANY.id,
        name: "Cy",
        title: "Writes backend tests",
        adapter: "codex",
        trust: "trusted",
        introduce: true,
      },
    ]);
    expect(
      await screen.findByText("Cy is reading company memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("lists You, then the team in Reports to, never an archived agent or one on its own; the switch is only for You", async () => {
    const archived: Agent = { ...ADA, id: "agent-9", name: "Old", archived_at: 5 };
    const ownWay: Agent = { ...ADA, id: "agent-8", name: "Solo", independent: true };
    const { user, sent, sheet } = await openSheet({ agents: [ADA, BO, archived, ownWay] });

    await user.click(within(sheet).getByRole("button", { name: /Reports to You/ }));
    const menu = await screen.findByRole("menu");
    const items = within(menu).getAllByRole("menuitemradio");
    expect(items.map((i) => i.textContent?.trim())).toEqual(["You", "Ada", "Bo"]);
    expect(items[0]).toHaveAttribute("aria-checked", "true");
    await user.click(within(menu).getByRole("menuitemradio", { name: "Ada" }));

    expect(within(sheet).getByRole("button", { name: /Reports to Ada/ })).toBeInTheDocument();
    expect(within(sheet).queryByRole("switch")).toBeNull();

    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ reports_to: ADA.id, introduce: true });
    expect(sent[0]).not.toHaveProperty("independent");
  });

  it("sends independent: true with introduce: true when Works on its own is on", async () => {
    const { user, sent, sheet } = await openSheet({});
    const toggle = within(sheet).getByRole("switch", { name: /Works on its own/ });
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-checked", "true");
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Keeps my week in order");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ independent: true, introduce: true });
    expect(sent[0]).not.toHaveProperty("reports_to");
    expect(
      await screen.findByText("Cy is reading its own memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("hides the switch on a computer below INDEPENDENT_API_LEVEL", async () => {
    const { user, sent, sheet } = await openSheet({ level: 9 });
    expect(within(sheet).queryByRole("switch")).toBeNull();
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).not.toHaveProperty("independent");
  });

  it("says 'Runs on Claude Code' with one tool, and 'Connect a tool first' with none while Create still works", async () => {
    const one = await openSheet({ harnesses: ONE_CONNECTED });
    expect(within(one.sheet).queryByRole("radiogroup")).toBeNull();
    expect(within(one.sheet).getByText("Runs on Claude Code")).toBeInTheDocument();
    expect(within(one.sheet).getByTestId("limit-note")).toHaveTextContent(/five-hour/);
    cleanup();

    const none = await openSheet({ harnesses: NONE_CONNECTED });
    const link = within(none.sheet).getByRole("link", { name: "Connect a tool first" });
    expect(link).toHaveAttribute("href", "/settings/agent-tools");
    expect(within(none.sheet).queryByTestId("limit-note")).toBeNull();
    await none.user.type(within(none.sheet).getByLabelText("Name"), "Cy");
    await none.user.type(within(none.sheet).getByLabelText("What it does"), "Writes backend tests");
    await none.user.click(within(none.sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(none.sent).toHaveLength(1));
    expect(none.sent[0]).toMatchObject({ adapter: "claude_code", introduce: true });
  });

  it("offers OpenRouter at API level 13 when Pi or OpenCode is connected, with a model and the tool it runs through", async () => {
    const tools = [
      harness("claude_code", "Claude Code", "connected"),
      harness("pi", "Pi", "connected"),
      harness("opencode", "OpenCode", "connected"),
    ];
    const { user, sent, sheet } = await openSheet({ harnesses: tools, level: 13 });
    const chips = within(sheet).getByRole("radiogroup", { name: "Runs on" });
    await user.click(within(chips).getByRole("radio", { name: "OpenRouter" }));
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    const create = within(sheet).getByRole("button", { name: "Create" });
    // The model is needed, and must look like vendor/model.
    expect(create).toBeDisabled();
    await user.type(within(sheet).getByLabelText("Model"), "claude");
    expect(within(sheet).getByText(/looks like vendor\/model/)).toBeInTheDocument();
    expect(create).toBeDisabled();
    await user.type(within(sheet).getByLabelText("Model"), "/x");
    expect(create).toBeEnabled();
    // The quiet limit line, and the way to the key: Create still works without it.
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(
      "Counts toward your budgets when Pi reports a price. Usage with no price stays unpriced (never $0)",
    );
    expect(
      within(sheet).getByRole("link", { name: "Add your OpenRouter key in Settings" }),
    ).toHaveAttribute("href", "/settings#openrouter");
    // Through Pi by default; OpenCode when chosen.
    await user.click(within(sheet).getByRole("button", { name: /Through Pi/ }));
    await user.click(await screen.findByRole("menuitemradio", { name: "OpenCode" }));
    expect(within(sheet).getByTestId("limit-note")).toHaveTextContent(/when OpenCode reports a price/);
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({
      adapter: "opencode",
      adapter_config: { model: "openrouter/claude/x" },
      introduce: true,
    });
  });

  it("sends Pi's provider and model, says nothing of the key when it is set, and has no chip without Pi or OpenCode or below level 13", async () => {
    const pi = [harness("pi", "Pi", "connected")];
    const first = await openSheet({ harnesses: pi, level: 13, openRouterSet: true });
    await first.user.click(within(first.sheet).getByRole("radio", { name: "OpenRouter" }));
    expect(within(first.sheet).getByText("Through Pi")).toBeInTheDocument();
    expect(within(first.sheet).queryByRole("link", { name: /OpenRouter key/ })).toBeNull();
    await first.user.type(within(first.sheet).getByLabelText("Name"), "Cy");
    await first.user.type(within(first.sheet).getByLabelText("What it does"), "Writes tests");
    await first.user.type(within(first.sheet).getByLabelText("Model"), "anthropic/claude-sonnet-4-5");
    await first.user.click(within(first.sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(first.sent).toHaveLength(1));
    expect(first.sent[0]).toMatchObject({
      adapter: "pi",
      adapter_config: { provider: "openrouter", model: "anthropic/claude-sonnet-4-5" },
    });
    cleanup();

    const old = await openSheet({ harnesses: pi, level: 12 });
    expect(within(old.sheet).queryByRole("radio", { name: "OpenRouter" })).toBeNull();
    expect(within(old.sheet).getByText("Runs on Pi")).toBeInTheDocument();
    cleanup();

    const other = await openSheet({ harnesses: ONE_CONNECTED, level: 13 });
    expect(within(other.sheet).queryByRole("radio", { name: "OpenRouter" })).toBeNull();
  });

  it("creates on Enter only when both fields are filled", async () => {
    const { user, sent, sheet } = await openSheet({});
    await user.type(within(sheet).getByLabelText("Name"), "Cy{Enter}");
    expect(sent).toHaveLength(0);
    expect(screen.getByRole("dialog", { name: "New agent" })).toBeInTheDocument();
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests{Enter}");
    await waitFor(() => expect(sent).toHaveLength(1));
  });

  it("sends one agents.create per press, however often it is pressed", async () => {
    const { user, sent, sheet } = await openSheet({ create: () => NEVER_ANSWERED });
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    const create = within(sheet).getByRole("button", { name: "Create" });
    await user.keyboard("{Enter}");
    await user.click(create);
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 50));
    expect(sent).toHaveLength(1);
  });

  it("closes at once when nothing was typed, and asks 'Discard Cy?' when something was", async () => {
    const { user, sheet } = await openSheet({});
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    expect(screen.queryByRole("dialog", { name: /Discard/ })).toBeNull();

    await user.click(screen.getByRole("button", { name: "New agent" }));
    const again = await screen.findByRole("dialog", { name: "New agent" });
    await user.type(within(again).getByLabelText("Name"), "Cy");
    await user.click(within(again).getByRole("button", { name: "Close" }));
    const ask = await screen.findByRole("dialog", { name: "Discard Cy?" });
    await user.click(within(ask).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByRole("dialog", { name: "New agent" })).toBeInTheDocument();
    expect(within(again).getByLabelText("Name")).toHaveValue("Cy");

    await user.keyboard("{Escape}");
    const ask2 = await screen.findByRole("dialog", { name: "Discard Cy?" });
    await user.click(within(ask2).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    void sheet;
  });

  it("asks 'Discard this agent?' when only the line was typed", async () => {
    const { user, sheet } = await openSheet({});
    await user.type(within(sheet).getByLabelText("What it does"), "Writes tests");
    await user.keyboard("{Escape}");
    expect(await screen.findByRole("dialog", { name: "Discard this agent?" })).toBeInTheDocument();
  });

  it("More settings opens the full AgentForm sheet", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    await user.click(await screen.findByRole("button", { name: "More settings" }));
    expect(await screen.findByLabelText("Adapter")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create agent" })).toBeInTheDocument();
    // The focus stays in the full form: the small sheet does not hand it back behind it.
    const form = screen.getByRole("dialog", { name: "New agent" });
    await new Promise((r) => setTimeout(r, 50));
    expect(form.contains(document.activeElement)).toBe(true);
  });

  it("gates the dialog on API level 6 and keeps the sheet on an older computer", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 5,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    expect(await screen.findByLabelText("Adapter")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create agent" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: "New agent" })).toHaveTextContent(/Configure/);
  });

  it("opens the dialog from the Setup sheet 'Add an agent' step", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    const left = await screen.findByRole("button", { name: "4 setup steps left" });
    await user.click(left);
    const setup = await screen.findByRole("dialog", { name: "Setup" });
    const agentStep = within(setup).getByText("Add an agent").closest("li")!;
    await user.click(within(agentStep).getByRole("link", { name: "Go" }));

    expect(await screen.findByLabelText("What it does")).toBeInTheDocument();
  });

  it("opens the dialog from Home when there are no agents yet", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    const main = screen.getByRole("main");
    await user.click(await within(main).findByRole("link", { name: "Team" }));
    expect(await screen.findByLabelText("What it does")).toBeInTheDocument();
  });

  it("shows 'Written by <name> on <date>' with Edit on the agent page and removes it after owner edit", async () => {
    const user = userEvent.setup();
    let currentAgent: Agent = {
      ...ADA,
      instructions: "Read memory first and keep PRs small.",
      instructions_author: `agent:${ADA.id}`,
      instructions_updated_at: Date.UTC(2026, 11, 2, 10, 0, 0),
    };

    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [currentAgent] }),
        "agents.get": () => ({ agent: currentAgent }),
        "agents.update": (params) => {
          currentAgent = {
            ...currentAgent,
            instructions: String(params.instructions ?? currentAgent.instructions),
            instructions_author: "user",
            instructions_updated_at: Date.UTC(2026, 11, 2, 11, 0, 0),
          };
          return { agent: currentAgent };
        },
      },
    });

    const writtenLine = await screen.findByText(/Written by Ada on 2 December 2026/);
    expect(writtenLine).toBeInTheDocument();

    // Click Edit instructions under the Written by line to open the existing form.
    const instrSection = writtenLine.closest("[data-testid='agent-instructions']")!;
    await user.click(within(instrSection as HTMLElement).getByRole("button", { name: "Edit instructions" }));

    const field = await screen.findByLabelText("Instructions");
    await user.clear(field);
    await user.type(field, "Owner-written instructions.");
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Owner-written instructions.")).toBeInTheDocument();
    expect(screen.queryByText(/Written by Ada/)).toBeNull();
  });
});

describe("NewAgentDialog: what the sheet and the page say", () => {
  const CY: Agent = { ...ADA, id: "agent-3", name: "Cy", title: "Writes backend tests", created_at: 40 };

  function pageWith(options: { agent?: Agent; run: Run["status"] | null; harnesses?: HarnessInfo[] }) {
    const agent = options.agent ?? CY;
    return renderInShell({
      entry: `/agents/${agent.id}`,
      routes: ROUTES,
      serverApiLevel: 10,
      handlers: {
        "agents.list": () => ({ agents: [ADA, agent] }),
        "agents.get": () => ({ agent }),
        "tasks.list": () => ({ tasks: [introTask(agent)] }),
        "runs.list": () => ({ runs: options.run ? [introRun(agent, options.run)] : [] }),
        "harness.list": () => ({ harnesses: options.harnesses ?? ONE_CONNECTED }),
      },
    });
  }

  it("says the agent is reading memory while its introduction runs, opened straight from the address", async () => {
    await pageWith({ run: "running" });
    expect(
      await screen.findByText("Cy is reading company memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("says nothing of an introduction that ended without instructions", async () => {
    await pageWith({ run: "failed" });
    expect(
      await screen.findByText("No instructions yet. Cy works from the task and from company memory alone."),
    ).toBeInTheDocument();
    expect(screen.queryByText(/is reading/)).toBeNull();
  });

  it("says nothing of it while a hold stops the agent", async () => {
    const held: Agent = { ...CY, holds: [{ type: "spend_fault" }] };
    await pageWith({ agent: held, run: "queued" });
    expect(await screen.findByText(/No instructions yet/)).toBeInTheDocument();
    expect(screen.queryByText(/is reading/)).toBeNull();
  });

  it("after Create with no tool connected, says to connect it and never that the agent is reading memory", async () => {
    const user = userEvent.setup();
    let exists = false;
    const created: Agent = { ...CY, adapter: "claude_code" };
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 10,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: created }),
        "agents.create": () => {
          exists = true;
          return { agent: created };
        },
        "tasks.list": () => ({ tasks: exists ? [introTask(created)] : [] }),
        // A wake-up waits for the tool: no run is made.
        "runs.list": () => ({ runs: [] }),
        "harness.list": () => ({ harnesses: NONE_CONNECTED }),
      },
    });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const sheet = await screen.findByRole("dialog", { name: "New agent" });
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    expect(await screen.findByText(/Connect Claude Code first/)).toBeInTheDocument();
    expect(await screen.findByText(/No instructions yet/)).toBeInTheDocument();
    expect(screen.queryByText(/is reading/)).toBeNull();
  });

  it("keeps its send latch closed after a create that worked", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    // The sheet stays mounted whatever it asks, so a second press reaches it.
    function StaysOpen() {
      return (
        <NewAgentDialog
          open
          onOpenChange={() => {}}
          companyId={COMPANY.id}
          agents={[]}
          harnesses={ONE_CONNECTED}
          submitting={false}
          onCreate={async (params) => {
            sent.push(params);
            return CY;
          }}
          onMoreSettings={() => {}}
        />
      );
    }
    // A layout route under a screen the shell draws itself: the sheet stays mounted when Create
    // moves to the agent's address.
    await renderInShell({
      entry: "/agents",
      routes: [{ element: <StaysOpen />, children: [{ path: "*", element: null }] }],
      handlers: {},
    });
    const sheet = await screen.findByRole("dialog", { name: "New agent" });
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    const create = within(sheet).getByRole("button", { name: "Create" });
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    // Still the same sheet, still filled in: only the latch stands between it and a second call.
    const still = screen.getByRole("dialog", { name: "New agent" });
    expect(within(still).getByLabelText("Name")).toHaveValue("Cy");
    await user.click(within(still).getByRole("button", { name: "Create" }));
    await user.click(within(still).getByRole("button", { name: "Create" }));
    await new Promise((r) => setTimeout(r, 50));
    expect(sent).toHaveLength(1);
  });

  it("says when it could not check the tools, lets the owner create anyway or try again", async () => {
    let asked = 0;
    const { user, sent, sheet } = await openSheetFor({
      harnessList: () => {
        asked += 1;
        throw new RpcFailure("internal", "boom");
      },
    });
    expect(await within(sheet).findByText(/Could not check your tools\./)).toBeInTheDocument();
    expect(within(sheet).queryByText("Checking your tools…")).toBeNull();
    const before = asked;
    await user.click(within(sheet).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(asked).toBe(before + 1));

    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ adapter: "claude_code", introduce: true });
  });

  it("says 'Checking your tools…' and waits while the list has not come", async () => {
    const { user, sheet } = await openSheetFor({ harnessList: () => NEVER_ANSWERED });
    expect(within(sheet).getByText("Checking your tools…")).toBeInTheDocument();
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    expect(within(sheet).getByRole("button", { name: "Create" })).toBeDisabled();
  });

  it("shows a failed create as an alert and sends again on the next press", async () => {
    let tries = 0;
    const { user, sent, sheet } = await openSheetFor({
      create: () => {
        tries += 1;
        if (tries === 1) throw new RpcFailure("conflict", "Name taken.");
        return { agent: CY };
      },
    });
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.type(within(sheet).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    expect(await within(sheet).findByRole("alert")).toHaveTextContent("Name taken.");
    await user.click(within(sheet).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(2));
  });

  it("closes on a click outside when nothing was typed, and gives the focus back to New agent", async () => {
    const { user } = await openSheetFor({});
    const overlay = document.querySelector(".new-agent-overlay")!;
    await user.pointer({ target: overlay, keys: "[MouseLeft]" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    await waitFor(() => expect(screen.getByRole("button", { name: "New agent" })).toHaveFocus());
  });

  it("gives the focus back to New agent after Discard", async () => {
    const { user, sheet } = await openSheetFor({});
    await user.type(within(sheet).getByLabelText("Name"), "Cy");
    await user.keyboard("{Escape}");
    const ask = await screen.findByRole("dialog", { name: "Discard Cy?" });
    await user.click(within(ask).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
    await waitFor(() => expect(screen.getByRole("button", { name: "New agent" })).toHaveFocus());
  });

  async function openSheetFor(options: {
    harnessList?: () => unknown;
    create?: () => unknown;
  }) {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 10,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: CY }),
        "harness.list": options.harnessList ?? (() => ({ harnesses: ONE_CONNECTED })),
        "agents.create": (params) => {
          sent.push(params);
          return options.create ? options.create() : { agent: CY };
        },
      },
    });
    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const sheet = await screen.findByRole("dialog", { name: "New agent" });
    return { user, sent, sheet };
  }
});
