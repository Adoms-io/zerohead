import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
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

const NONE_CONNECTED = [
  harness("claude_code", "Claude Code", "not_connected"),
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

describe("NewAgentDialog and agent onboarding", () => {
  it("walks all three steps, defaults reports_to to the first root, and creates with introduce: true", async () => {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];
    const created: Agent = {
      ...ADA,
      id: "agent-3",
      name: "Cy",
      title: "Writes backend tests",
      reports_to: ADA.id,
      adapter: "codex",
    };

    const { router } = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": () => ({ agent: created }),
        "harness.list": () => ({ harnesses: TWO_CONNECTED }),
        "agents.create": (params) => {
          sent.push(params);
          return { agent: created };
        },
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveAttribute("data-fullscreen", "true");
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
    expect(within(dialog).getByText("1 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "1/3");
    expect(within(dialog).queryByRole("button", { name: "More settings" })).toBeNull();
    expect(within(dialog).getByLabelText("Name")).toHaveFocus();

    await user.type(within(dialog).getByLabelText("Name"), "Cy");
    await user.type(within(dialog).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    // Step 2: square icon cards in an accessible radiogroup (no radio inputs); a program and a
    // web service are cards by those names, never "HTTP" or "Process".
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    expect(within(dialog).getByText("2 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "2/3");
    const group = within(dialog).getByRole("radiogroup", { name: "Which tool runs it?" });
    expect(group.querySelector('input[type="radio"]')).toBeNull();
    const claudeCard = within(group).getByRole("radio", { name: "Claude Code" });
    const codexCard = within(group).getByRole("radio", { name: "Codex" });
    expect(claudeCard).toHaveAttribute("aria-checked", "true");
    expect(claudeCard).toHaveAttribute("data-selected", "true");
    expect(codexCard).toHaveAttribute("aria-checked", "false");
    expect(claudeCard.querySelector("svg[aria-hidden='true']")).not.toBeNull();
    expect(within(group).queryByText("Cursor")).toBeNull();
    expect(within(group).queryByText("HTTP")).toBeNull();
    expect(within(group).queryByText("Process")).toBeNull();
    // Below level 13 there is no OpenRouter card.
    expect(within(group).queryByText("OpenRouter")).toBeNull();
    // Description line sits below the grid for the selected tool only, not inside the card.
    expect(claudeCard.textContent).toBe("Claude Code");
    expect(within(dialog).getByTestId("onboard-tool-status")).toHaveTextContent(/Connected/);
    // The chosen tool's limit, in the words the agent's page uses.
    expect(within(dialog).getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);

    // Arrow keys move the selection and focus; Space and Enter pick a card.
    claudeCard.focus();
    await user.keyboard("{ArrowRight}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    expect(codexCard).toHaveAttribute("data-selected", "true");
    expect(codexCard).toHaveFocus();
    expect(within(dialog).getByTestId("limit-note")).toHaveTextContent(/Codex reports no price/);
    await user.keyboard("{ArrowLeft}");
    expect(claudeCard).toHaveAttribute("aria-checked", "true");
    expect(claudeCard).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    await user.keyboard(" ");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    await user.keyboard("{Enter}");
    expect(codexCard).toHaveAttribute("aria-checked", "true");
    // Pressing Enter on the card picks it and does not skip past step 2.
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    // Step 3: reports to, defaulting to the first root (Ada). You is the last choice.
    expect(within(dialog).getByRole("heading", { name: "Who does it report to?" })).toBeInTheDocument();
    expect(within(dialog).getByText("3 of 3")).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "3/3");
    expect(within(dialog).getByRole("radio", { name: /Ada/ })).toBeChecked();
    expect(within(dialog).getByRole("radio", { name: /Bo/ })).not.toBeChecked();
    expect(within(dialog).getByRole("radio", { name: /^You/ })).not.toBeChecked();
    // Below level 10 nothing works on its own.
    expect(within(dialog).queryByRole("switch")).toBeNull();
    expect(
      within(dialog).getByText(/reading your company's memory and writing its own instructions/i),
    ).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Cy",
      title: "Writes backend tests",
      reports_to: ADA.id,
      adapter: "codex",
      trust: "trusted",
      introduce: true,
    });
    expect("adapter_config" in sent[0]!).toBe(false);
    expect("heartbeat_interval_s" in sent[0]!).toBe(false);
    expect("instructions" in sent[0]!).toBe(false);

    // Meet screen after Create: working face, plain line, Open Cy and Done.
    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    expect(within(dialog).getByTestId("onboard-progress")).toHaveAttribute("data-progress", "done");
    expect(
      within(dialog).getByText("It starts by reading your company's memory and writing its own instructions."),
    ).toBeInTheDocument();
    expect(dialog.querySelector(".face[data-ring='working']")).not.toBeNull();
    expect(within(dialog).getByRole("button", { name: "Done" })).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Open Cy" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
  });

  it("always has the tool step, and skips the last one when there is nobody to report to", async () => {
    const user = userEvent.setup();
    const sent: Record<string, unknown>[] = [];

    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
        "agents.create": (params) => {
          sent.push(params);
          return { agent: { ...ADA, name: String(params.name), title: String(params.title) } };
        },
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
    expect(within(dialog).getByText("1 of 2")).toBeInTheDocument();
    // The tool is chosen on its own step, so this one says nothing of it.
    expect(within(dialog).queryByText("Runs on Claude Code")).toBeNull();
    expect(within(dialog).queryByTestId("limit-note")).toBeNull();

    await user.type(within(dialog).getByLabelText("Name"), "Ada");
    await user.type(within(dialog).getByLabelText("What it does"), "Builds the product");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    // The one connected tool is chosen already, with its limit.
    expect(within(dialog).getByText("2 of 2")).toBeInTheDocument();
    expect(within(dialog).getByRole("radio", { name: "Claude Code" })).toHaveAttribute("aria-checked", "true");
    expect(within(dialog).getByTestId("limit-note")).toHaveTextContent(/five-hour and seven-day/);
    expect(
      within(dialog).getByText(/reading your company's memory and writing its own instructions/i),
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Create" }));

    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Ada",
      title: "Builds the product",
      adapter: "claude_code",
      trust: "trusted",
      introduce: true,
    });
    expect(await within(dialog).findByRole("heading", { name: "Meet Ada" })).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("marks reduced motion on the flow and switches steps at once under prefers-reduced-motion", async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches: query === "(prefers-reduced-motion: reduce)",
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    })) as typeof window.matchMedia;
    try {
      const user = userEvent.setup();
      await renderInShell({
        entry: "/agents",
        routes: ROUTES,
        serverApiLevel: 6,
        handlers: {
          "agents.list": () => ({ agents: [ADA] }),
          "harness.list": () => ({ harnesses: TWO_CONNECTED }),
        },
      });

      await user.click(await screen.findByRole("button", { name: "New agent" }));
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveAttribute("data-reduced-motion", "true");

      await user.type(within(dialog).getByLabelText("Name"), "Cy");
      await user.type(within(dialog).getByLabelText("What it does"), "Writes tests");
      await user.click(within(dialog).getByRole("button", { name: "Next" }));

      expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
      // No outgoing transition layer when reduced motion is active.
      expect(dialog.querySelector("[data-step-phase='out']")).toBeNull();
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it("has all three steps when one tool is connected and agents already exist", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("1 of 3")).toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("Name"), "Bo");
    await user.type(within(dialog).getByLabelText("What it does"), "Designs screens");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    expect(within(dialog).getByRole("heading", { name: "Who does it report to?" })).toBeInTheDocument();
    expect(within(dialog).getByText("3 of 3")).toBeInTheDocument();
  });

  it("says when no tool is connected, links to Agent tools, and disables Create", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: NONE_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Name"), "Ada");
    await user.type(within(dialog).getByLabelText("What it does"), "Builds things");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));

    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    expect(within(dialog).getByText(/No agent tool is connected/i)).toBeInTheDocument();
    expect(within(dialog).queryByTestId("limit-note")).toBeNull();
    // Nothing is said of a first run that cannot start.
    expect(within(dialog).queryByText(/writing its own instructions/)).toBeNull();
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();

    const link = within(dialog).getByRole("link", { name: /Agent tools/i });
    expect(link).toHaveAttribute("href", "/settings/agent-tools");
    await user.click(link);
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/agent-tools"));
  });

  it("enforces required fields, supports Back, and asks before discarding typed text on Cancel", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 6,
      handlers: {
        "agents.list": () => ({ agents: [] }),
        "harness.list": () => ({ harnesses: TWO_CONNECTED }),
      },
    });

    await user.click(await screen.findByRole("button", { name: "New agent" }));
    const dialog = await screen.findByRole("dialog");

    // Empty submit stays on step 1 with a message.
    await user.click(within(dialog).getByRole("button", { name: "Next" }));
    expect(within(dialog).getByRole("alert")).toBeInTheDocument();
    expect(within(dialog).getByRole("heading", { name: "What should it do?" })).toBeInTheDocument();

    // Cancel with nothing typed closes freely.
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Open again, type Name only -> missing what-it-does refused.
    await user.click(screen.getByRole("button", { name: "New agent" }));
    const dialog2 = await screen.findByRole("dialog");
    await user.type(within(dialog2).getByLabelText("Name"), "Ada");
    await user.click(within(dialog2).getByRole("button", { name: "Next" }));
    expect(within(dialog2).getByRole("alert")).toBeInTheDocument();

    // Fill both -> go to step 2 -> Back keeps text.
    await user.type(within(dialog2).getByLabelText("What it does"), "Builds things");
    await user.click(within(dialog2).getByRole("button", { name: "Next" }));
    expect(within(dialog2).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    await user.click(within(dialog2).getByRole("button", { name: "Back" }));
    expect(within(dialog2).getByLabelText("Name")).toHaveValue("Ada");
    expect(within(dialog2).getByLabelText("What it does")).toHaveValue("Builds things");

    // Cancel with typed text asks to confirm.
    await user.click(within(dialog2).getByRole("button", { name: "Cancel" }));
    const confirm = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(confirm).getByRole("button", { name: "Keep editing" }));
    expect(within(dialog2).getByLabelText("Name")).toHaveValue("Ada");

    // Discard closes it.
    await user.click(within(dialog2).getByRole("button", { name: "Cancel" }));
    const confirm2 = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(confirm2).getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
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

    expect(await screen.findByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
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
    expect(await screen.findByRole("heading", { name: "What should it do?" })).toBeInTheDocument();
  });

  it("shows 'Written by <name> on <date>' on the agent page and removes it after the owner changes the instructions", async () => {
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

    // The instructions are a line: pressing them turns them into their field, on the page.
    const instrSection = writtenLine.closest("[data-testid='agent-instructions']") as HTMLElement;
    await user.click(within(instrSection).getByRole("button", { name: /^Instructions/ }));

    const field = await screen.findByLabelText("Instructions");
    expect(screen.queryByRole("dialog")).toBeNull();
    // Who wrote them stays in view while they are changed.
    expect(screen.getByText(/Written by Ada on 2 December 2026/)).toBeInTheDocument();
    await user.clear(field);
    await user.type(field, "Owner-written instructions.");
    await user.click(within(instrSection).getByRole("button", { name: "Save" }));

    expect(await screen.findByText("Owner-written instructions.")).toBeInTheDocument();
    expect(screen.queryByText(/Written by Ada/)).toBeNull();
  });
});

const CY: Agent = {
  ...ADA,
  id: "agent-3",
  name: "Cy",
  title: "Writes backend tests",
  reports_to: null,
  adapter: "claude_code",
  created_at: 40,
};

async function openSteps(options: {
  agents?: Agent[];
  harnesses?: HarnessInfo[];
  level?: number;
  create?: (params: Record<string, unknown>) => unknown;
  harnessList?: () => unknown;
  /** Whether the computer's OpenRouter key is set (asked at API level 13). */
  openRouterSet?: boolean;
}) {
  const user = userEvent.setup();
  const sent: Record<string, unknown>[] = [];
  let created: Agent = CY;
  let exists = false;
  const rendered = await renderInShell({
    entry: "/agents",
    routes: ROUTES,
    serverApiLevel: options.level ?? 10,
    handlers: {
      "agents.list": () => ({ agents: options.agents ?? [ADA, BO] }),
      "agents.get": () => ({ agent: created }),
      "tasks.list": () => ({ tasks: exists ? [introTask(created)] : [] }),
      "runs.list": () => ({
        runs: exists && created.status === "active" ? [introRun(created, "running")] : [],
      }),
      "harness.list":
        options.harnessList ?? (() => ({ harnesses: options.harnesses ?? ONE_CONNECTED })),
      "openrouter.status": () => ({ key: { set: options.openRouterSet ?? false } }),
      "agents.create": (params) => {
        sent.push(params);
        if (options.create) return options.create(params);
        created = {
          ...CY,
          independent: params.independent === true,
          status: params.paused === true ? "paused" : "active",
        };
        exists = true;
        return { agent: created };
      },
    },
  });
  await user.click(await screen.findByRole("button", { name: "New agent" }));
  const dialog = await screen.findByRole("dialog");
  await user.type(within(dialog).getByLabelText("Name"), "Cy");
  await user.type(within(dialog).getByLabelText("What it does"), "Writes backend tests");
  const next = () => user.click(within(dialog).getByRole("button", { name: "Next" }));
  return { user, sent, dialog, next, ...rendered };
}

describe("NewAgentDialog: what the steps keep from the small sheet", () => {

  it("lists the team and then You, never an archived agent or one on its own; the switch is only under You", async () => {
    const archived: Agent = { ...ADA, id: "agent-9", name: "Old", archived_at: 5 };
    const ownWay: Agent = { ...ADA, id: "agent-8", name: "Solo", independent: true };
    const { user, sent, dialog, next } = await openSteps({ agents: [ADA, BO, archived, ownWay] });
    await next();
    await next();

    expect(within(dialog).getByRole("heading", { name: "Who does it report to?" })).toBeInTheDocument();
    const names = within(dialog)
      .getAllByRole("radio")
      .map((radio) => radio.closest("label")?.querySelector(".onboard-choice-name")?.textContent);
    expect(names).toEqual(["Ada", "Bo", "You"]);
    // Ada is chosen: an agent with a manager cannot work on its own.
    expect(within(dialog).getByRole("radio", { name: /Ada/ })).toBeChecked();
    expect(within(dialog).queryByRole("switch")).toBeNull();

    await user.click(within(dialog).getByRole("radio", { name: /^You/ }));
    const toggle = within(dialog).getByRole("switch", { name: /Works on its own/ });
    expect(toggle).toHaveAttribute("aria-checked", "false");
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-checked", "true");
    expect(
      within(dialog).getByText("It starts by reading its own memory and writing its own instructions."),
    ).toBeInTheDocument();

    // Back to a manager: the switch goes, and nothing of it is sent.
    await user.click(within(dialog).getByRole("radio", { name: /Bo/ }));
    expect(within(dialog).queryByRole("switch")).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ reports_to: BO.id, introduce: true });
    expect(sent[0]).not.toHaveProperty("independent");
  });

  it("sends independent: true with introduce: true, and the agent's page says it reads its own memory", async () => {
    const { user, sent, dialog, next, router } = await openSteps({});
    await next();
    await next();
    await user.click(within(dialog).getByRole("radio", { name: /^You/ }));
    await user.click(within(dialog).getByRole("switch", { name: /Works on its own/ }));
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: COMPANY.id,
      name: "Cy",
      title: "Writes backend tests",
      adapter: "claude_code",
      trust: "trusted",
      independent: true,
      introduce: true,
    });

    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    expect(
      within(dialog).getByText("It starts by reading its own memory and writing its own instructions."),
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Open Cy" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
    expect(
      await screen.findByText("Cy is reading its own memory and writing its instructions."),
    ).toBeInTheDocument();
  });

  it("has the switch on the last step when there is nobody to report to", async () => {
    const { user, sent, dialog, next } = await openSteps({ agents: [] });
    expect(within(dialog).getByText("1 of 2")).toBeInTheDocument();
    await next();
    await user.click(within(dialog).getByRole("switch", { name: /Works on its own/ }));
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ independent: true, introduce: true });
    expect(sent[0]).not.toHaveProperty("reports_to");
  });

  it("hides the switch on a computer below INDEPENDENT_API_LEVEL", async () => {
    const { user, sent, dialog, next } = await openSteps({ level: 9 });
    await next();
    await next();
    await user.click(within(dialog).getByRole("radio", { name: /^You/ }));
    expect(within(dialog).queryByRole("switch")).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).not.toHaveProperty("independent");
    expect(sent[0]).not.toHaveProperty("reports_to");
  });

  it("offers OpenRouter at API level 13 when Pi or OpenCode is connected, with a model and the tool it runs through", async () => {
    const tools = [
      harness("claude_code", "Claude Code", "connected"),
      harness("pi", "Pi", "connected"),
      harness("opencode", "OpenCode", "connected"),
    ];
    const { user, sent, dialog, next } = await openSteps({ harnesses: tools, level: 13, agents: [] });
    await next();
    const group = within(dialog).getByRole("radiogroup", { name: "Which tool runs it?" });
    // Three tools, OpenRouter, then a program and a web service.
    expect(within(group).getAllByRole("radio")).toHaveLength(6);
    await user.click(within(group).getByRole("radio", { name: "OpenRouter" }));
    const create = within(dialog).getByRole("button", { name: "Create" });
    // The model is needed, and must look like vendor/model.
    expect(create).toBeDisabled();
    await user.type(within(dialog).getByLabelText("Model"), "claude");
    expect(within(dialog).getByText(/looks like vendor\/model/)).toBeInTheDocument();
    expect(create).toBeDisabled();
    await user.type(within(dialog).getByLabelText("Model"), "/x");
    expect(create).toBeEnabled();
    // The limit line, the way to the key, and what the first run waits for.
    expect(within(dialog).getByTestId("limit-note")).toHaveTextContent(
      "Counts toward your budgets when Pi reports a price. Usage with no price stays unpriced (never $0)",
    );
    expect(
      within(dialog).getByRole("link", { name: "Add your OpenRouter key in Settings" }),
    ).toHaveAttribute("href", "/settings#openrouter");
    expect(
      within(dialog).getByText(
        "It waits for your OpenRouter key. Then it reads your company's memory and writes its own instructions.",
      ),
    ).toBeInTheDocument();
    // Through Pi by default; OpenCode when chosen.
    await user.click(within(dialog).getByRole("button", { name: /Through Pi/ }));
    await user.click(await screen.findByRole("menuitemradio", { name: "OpenCode" }));
    expect(within(dialog).getByTestId("limit-note")).toHaveTextContent(/when OpenCode reports a price/);
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({
      adapter: "opencode",
      adapter_config: { model: "openrouter/claude/x" },
      introduce: true,
    });
    // No face at work: the run waits for the key.
    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    expect(dialog.querySelector(".face[data-ring='working']")).toBeNull();
    expect(within(dialog).getByText(/It waits for your OpenRouter key\./)).toBeInTheDocument();
  });

  it("sends Pi's provider and model, says nothing of the key when it is set, and has no card without Pi or OpenCode or below level 13", async () => {
    const pi = [harness("pi", "Pi", "connected")];
    const first = await openSteps({ harnesses: pi, level: 13, openRouterSet: true, agents: [] });
    // Pi alone still has a tool step: OpenRouter is a second choice.
    await first.next();
    await first.user.click(within(first.dialog).getByRole("radio", { name: "OpenRouter" }));
    expect(within(first.dialog).getByText("Through Pi")).toBeInTheDocument();
    expect(within(first.dialog).queryByRole("link", { name: /OpenRouter key/ })).toBeNull();
    await first.user.type(within(first.dialog).getByLabelText("Model"), "anthropic/claude-sonnet-4-5");
    expect(
      within(first.dialog).getByText(
        "It starts by reading your company's memory and writing its own instructions.",
      ),
    ).toBeInTheDocument();
    await first.user.click(within(first.dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(first.sent).toHaveLength(1));
    expect(first.sent[0]).toMatchObject({
      adapter: "pi",
      adapter_config: { provider: "openrouter", model: "anthropic/claude-sonnet-4-5" },
    });
    cleanup();

    const old = await openSteps({ harnesses: pi, level: 12, agents: [] });
    await old.next();
    expect(within(old.dialog).getAllByRole("radio").map((radio) => radio.textContent)).toEqual([
      "Pi",
      "A program",
      "A web service",
    ]);
    cleanup();

    const other = await openSteps({ harnesses: TWO_CONNECTED, level: 13, agents: [] });
    await other.next();
    expect(within(other.dialog).getAllByRole("radio")).toHaveLength(4);
    expect(within(other.dialog).queryByRole("radio", { name: "OpenRouter" })).toBeNull();
  });

  it("sends one agents.create per press, however often it is pressed", async () => {
    const { user, sent, dialog, next } = await openSteps({ agents: [], create: () => NEVER_ANSWERED });
    await next();
    const create = within(dialog).getByRole("button", { name: "Create" });
    await user.keyboard("{Enter}");
    await user.click(create);
    await user.click(create);
    await waitFor(() => expect(sent).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 50));
    expect(sent).toHaveLength(1);
  });

  it("keeps its own latch: one create although `submitting` never turns true", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    // `submitting` stays false, as it does for one render after a press: only the flow's own
    // latch stands between a second press and a second call.
    function NeverSubmitting() {
      return (
        <NewAgentDialog
          open
          onOpenChange={() => {}}
          companyId={COMPANY.id}
          agents={[]}
          harnesses={ONE_CONNECTED}
          submitting={false}
          onCreate={(params) => {
            sent.push(params);
            return new Promise<Agent>(() => {});
          }}
        />
      );
    }
    await renderInShell({
      entry: "/agents",
      routes: [{ element: <NeverSubmitting />, children: [{ path: "*", element: null }] }],
      handlers: {},
    });
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Name"), "Cy");
    await user.type(within(dialog).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));
    const create = within(dialog).getByRole("button", { name: "Create" });
    expect(create).toBeEnabled();
    await user.click(create);
    await user.click(create);
    await user.keyboard("{Enter}");
    await new Promise((r) => setTimeout(r, 50));
    expect(sent).toHaveLength(1);
  });

  it("does not start closing between a press of Create and `submitting` turning true", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    const changes: boolean[] = [];
    let fail: ((reason: Error) => void) | null = null;
    // `submitting` stays false, as it does for one render after a press: Esc or Cancel in that
    // moment must not close a flow whose create is already on its way.
    function NeverSubmitting() {
      return (
        <NewAgentDialog
          open
          onOpenChange={(open) => changes.push(open)}
          companyId={COMPANY.id}
          agents={[]}
          harnesses={ONE_CONNECTED}
          submitting={false}
          onCreate={(params) => {
            sent.push(params);
            return new Promise<Agent>((_, reject) => {
              fail = reject;
            });
          }}
        />
      );
    }
    await renderInShell({
      entry: "/agents",
      routes: [{ element: <NeverSubmitting />, children: [{ path: "*", element: null }] }],
      handlers: {},
    });
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Name"), "Cy");
    await user.type(within(dialog).getByLabelText("What it does"), "Writes backend tests");
    await user.click(within(dialog).getByRole("button", { name: "Next" }));
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(sent).toHaveLength(1);

    await user.keyboard("{Escape}");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByRole("dialog", { name: "Discard unsaved changes?" })).toBeNull();
    expect(changes).toEqual([]);

    // A create that failed is over: the flow can be closed again.
    await act(async () => {
      fail?.(new Error("Name taken."));
    });
    expect(await within(dialog).findByRole("alert")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(
      await screen.findByRole("dialog", { name: "Discard unsaved changes?" }),
    ).toBeInTheDocument();
  });

  it("shows a failed create as an alert and sends again on the next press", async () => {
    let tries = 0;
    const { user, sent, dialog, next } = await openSteps({
      agents: [],
      create: () => {
        tries += 1;
        if (tries === 1) throw new RpcFailure("conflict", "Name taken.");
        return { agent: CY };
      },
    });
    await next();
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Name taken.");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
  });

  it("says when it could not check the tools, lets the owner try again or create anyway", async () => {
    let asked = 0;
    const { user, sent, dialog, next } = await openSteps({
      agents: [],
      harnessList: () => {
        asked += 1;
        throw new RpcFailure("internal", "boom");
      },
    });
    await next();
    expect(await within(dialog).findByText(/Could not check your tools\./)).toBeInTheDocument();
    expect(within(dialog).queryByText("Checking connected agent tools…")).toBeNull();
    const before = asked;
    await user.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(asked).toBeGreaterThan(before));

    // Only what is true: the agent waits if the tool is not there.
    expect(
      await within(dialog).findByText(
        "It waits if Claude Code is not connected. Then it reads your company's memory and writes its own instructions.",
      ),
    ).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ adapter: "claude_code", introduce: true });
    expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    expect(dialog.querySelector(".face[data-ring='working']")).toBeNull();
  });

  it("says 'Checking connected agent tools…' and waits while the list has not come", async () => {
    const { dialog, next } = await openSteps({ agents: [], harnessList: () => NEVER_ANSWERED });
    await next();
    expect(within(dialog).getByText("Checking connected agent tools…")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();
  });

  it("gives the focus back to New agent after Cancel and after Discard", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 10,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });
    const opener = await screen.findByRole("button", { name: "New agent" });
    await user.click(opener);
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(opener).toHaveFocus());

    await user.click(opener);
    const again = await screen.findByRole("dialog");
    await user.type(within(again).getByLabelText("Name"), "Cy");
    await user.keyboard("{Escape}");
    const ask = await screen.findByRole("dialog", { name: "Discard unsaved changes?" });
    await user.click(within(ask).getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(opener).toHaveFocus());
  });
});

describe("NewAgentDialog: what the agent's page says of the introduction", () => {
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

  it("says to connect the tool, and never that the agent is reading memory, while no tool is connected", async () => {
    // A wake-up waits for the tool: no run is made.
    await pageWith({ run: null, harnesses: NONE_CONNECTED });
    expect(await screen.findByText(/Connect Claude Code first/)).toBeInTheDocument();
    expect(await screen.findByText(/No instructions yet/)).toBeInTheDocument();
    expect(screen.queryByText(/is reading/)).toBeNull();
  });
});

describe("NewAgentDialog: no full form (plan 16)", () => {
  const cards = (dialog: HTMLElement) =>
    within(dialog)
      .getAllByRole("radio")
      .map((card) => card.textContent);

  it("has no More settings, and always a tool step with A program and A web service", async () => {
    const { dialog, next } = await openSteps({ agents: [], harnesses: ONE_CONNECTED });
    expect(within(dialog).queryByRole("button", { name: "More settings" })).toBeNull();
    // One tool connected: there is still a tool step, and the first step names no tool.
    expect(within(dialog).getByText("1 of 2")).toBeInTheDocument();
    expect(within(dialog).queryByText("Runs on Claude Code")).toBeNull();
    await next();
    expect(within(dialog).getByRole("heading", { name: "Which tool runs it?" })).toBeInTheDocument();
    expect(cards(dialog)).toEqual(["Claude Code", "A program", "A web service"]);
    expect(within(dialog).getByRole("radio", { name: "Claude Code" })).toBeChecked();
    expect(within(dialog).queryByRole("button", { name: "More settings" })).toBeNull();
  });

  it("A program asks only for its Command and sends process with that line; no limit line", async () => {
    const { user, dialog, next, sent } = await openSteps({ agents: [], harnesses: ONE_CONNECTED });
    await next();
    await user.click(within(dialog).getByRole("radio", { name: "A program" }));
    expect(within(dialog).queryByTestId("limit-note")).toBeNull();
    const command = within(dialog).getByLabelText("Command");
    expect(within(dialog).getByText(/takes no arguments/)).toBeInTheDocument();
    expect(within(dialog).getByText(/not sandboxed/)).toBeInTheDocument();
    // Nothing else of the tool is asked here.
    expect(within(dialog).queryByLabelText("Model")).toBeNull();
    expect(within(dialog).queryByText("Environment")).toBeNull();
    // Create waits for the one line.
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();
    await user.type(command, "/opt/agents/run.sh");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Cy",
      title: "Writes backend tests",
      adapter: "process",
      adapter_config: { command: "/opt/agents/run.sh" },
      trust: "trusted",
      introduce: true,
    });
  });

  it("A web service asks only for its Address, says it is not a secret, and sends http", async () => {
    const { user, dialog, next, sent } = await openSteps({ agents: [], harnesses: ONE_CONNECTED });
    await next();
    await user.click(within(dialog).getByRole("radio", { name: "A web service" }));
    expect(within(dialog).queryByTestId("limit-note")).toBeNull();
    const address = within(dialog).getByLabelText("Address");
    expect(within(dialog).getByText(/is not a secret/)).toBeInTheDocument();
    expect(within(dialog).queryByText("Headers")).toBeNull();
    await user.type(address, "agent.example.com/run");
    // Not an http or https address yet.
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();
    await user.clear(address);
    await user.type(address, "https://agent.example.com/run");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toEqual({
      company_id: "comp-1",
      name: "Cy",
      title: "Writes backend tests",
      adapter: "http",
      adapter_config: { url: "https://agent.example.com/run" },
      trust: "trusted",
      introduce: true,
    });
  });

  it("with no tool connected it still asks to connect one, and A program still creates", async () => {
    const { user, dialog, next, sent } = await openSteps({ agents: [], harnesses: NONE_CONNECTED });
    await next();
    expect(within(dialog).getByText(/No agent tool is connected yet. Connect one first/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "Open Agent tools" })).toBeInTheDocument();
    expect(cards(dialog)).toEqual(["A program", "A web service"]);
    // Nothing is chosen for the owner.
    expect(within(dialog).getByRole("button", { name: "Create" })).toBeDisabled();
    await user.click(within(dialog).getByRole("radio", { name: "A program" }));
    await user.type(within(dialog).getByLabelText("Command"), "run-agent");
    await user.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ adapter: "process", adapter_config: { command: "run-agent" } });
  });

  it("shows no switch on the last step until a tool is chosen", async () => {
    // No agents yet, so the tool step is the last one; nothing is connected, so nothing is chosen.
    const none = await openSteps({ level: 14, agents: [], harnesses: NONE_CONNECTED });
    await none.next();
    expect(within(none.dialog).getByText(/Connect one first/)).toBeInTheDocument();
    expect(within(none.dialog).queryByRole("switch")).toBeNull();
    // Choosing a program is choosing a tool: the switches are there.
    await none.user.click(within(none.dialog).getByRole("radio", { name: "A program" }));
    expect(within(none.dialog).getByRole("switch", { name: /Works on its own/ })).toBeInTheDocument();
    expect(
      within(none.dialog).getByRole("switch", { name: /Wait before its first run/ }),
    ).toBeInTheDocument();
    cleanup();

    // The same while the tools are still being checked.
    const pending = await openSteps({ level: 14, agents: [], harnessList: () => NEVER_ANSWERED });
    await pending.next();
    expect(within(pending.dialog).getByText("Checking connected agent tools…")).toBeInTheDocument();
    expect(within(pending.dialog).queryByRole("switch")).toBeNull();
  });

  it("the two cards are there while the tools are checked and when they could not be", async () => {
    const pending = await openSteps({ agents: [], harnessList: () => NEVER_ANSWERED });
    await pending.next();
    expect(within(pending.dialog).getByText("Checking connected agent tools…")).toBeInTheDocument();
    expect(cards(pending.dialog)).toEqual(["A program", "A web service"]);
    cleanup();

    const failed = await openSteps({
      agents: [],
      harnessList: () => {
        throw new RpcFailure("internal", "boom");
      },
    });
    await failed.next();
    expect(await within(failed.dialog).findByText(/Could not check your tools/)).toBeInTheDocument();
    expect(cards(failed.dialog)).toEqual(["A program", "A web service"]);
  });

  it("the keyboard reaches A program and A web service while no card is chosen", async () => {
    // Nothing connected: the focus starts on the link above the cards, and Tab goes on to them.
    const none = await openSteps({ agents: [], harnesses: NONE_CONNECTED });
    await none.next();
    await waitFor(() =>
      expect(within(none.dialog).getByRole("link", { name: "Open Agent tools" })).toHaveFocus(),
    );
    await none.user.tab();
    const program = within(none.dialog).getByRole("radio", { name: "A program" });
    expect(program).toHaveFocus();
    // Reaching a card chooses nothing; Space does.
    expect(program).not.toBeChecked();
    await none.user.keyboard(" ");
    expect(program).toBeChecked();
    expect(within(none.dialog).getByLabelText("Command")).toBeInTheDocument();
    // An arrow key goes on to the other card and chooses it.
    await none.user.keyboard("{ArrowRight}");
    const service = within(none.dialog).getByRole("radio", { name: "A web service" });
    expect(service).toHaveFocus();
    expect(service).toBeChecked();
    expect(within(none.dialog).getByLabelText("Address")).toBeInTheDocument();
    cleanup();

    // The tools could not be checked: the agent would run on Claude Code, which is not a card.
    const failed = await openSteps({
      agents: [],
      harnessList: () => {
        throw new RpcFailure("internal", "boom");
      },
    });
    await failed.next();
    (await within(failed.dialog).findByRole("button", { name: "Try again" })).focus();
    await failed.user.tab();
    expect(within(failed.dialog).getByRole("radio", { name: "A program" })).toHaveFocus();
    cleanup();

    // The tools are still being checked: the cards are one stop, there and back.
    const pending = await openSteps({ agents: [], harnessList: () => NEVER_ANSWERED });
    await pending.next();
    const first = within(pending.dialog).getByRole("radio", { name: "A program" });
    await waitFor(() => expect(first).toHaveFocus());
    await pending.user.tab({ shift: true });
    expect(first).not.toHaveFocus();
    await pending.user.tab();
    expect(first).toHaveFocus();
    await pending.user.tab();
    expect(within(pending.dialog).getByRole("radio", { name: "A web service" })).not.toHaveFocus();
  });

  describe("Wait before its first run", () => {
    it("is a switch on the last step at level 14, off by default, with what it means under it", async () => {
      const { user, dialog, next } = await openSteps({ level: 14, harnesses: ONE_CONNECTED });
      expect(within(dialog).queryByRole("switch", { name: /Wait before its first run/ })).toBeNull();
      await next();
      expect(within(dialog).queryByRole("switch", { name: /Wait before its first run/ })).toBeNull();
      await next();
      const wait = within(dialog).getByRole("switch", { name: /Wait before its first run/ });
      expect(wait).toHaveAttribute("aria-checked", "false");
      expect(within(dialog).getByText(/It starts by reading your company's memory/)).toBeInTheDocument();
      await user.click(wait);
      expect(wait).toHaveAttribute("aria-checked", "true");
      expect(
        within(dialog).getByText("It is made paused. Its introduction starts when you resume it."),
      ).toBeInTheDocument();
      // The line about starting at once would not be true now.
      expect(within(dialog).queryByText(/It starts by reading/)).toBeNull();
    });

    it("on: sends paused with the introduction, once, and opens the agent's page, which says Resume starts it", async () => {
      const { user, dialog, next, sent, router } = await openSteps({
        level: 14,
        agents: [],
        harnesses: ONE_CONNECTED,
      });
      await next();
      await user.click(within(dialog).getByRole("switch", { name: /Wait before its first run/ }));
      await user.click(within(dialog).getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).toEqual({
        company_id: "comp-1",
        name: "Cy",
        title: "Writes backend tests",
        adapter: "claude_code",
        trust: "trusted",
        introduce: true,
        paused: true,
      });
      // No "Meet Cy": nothing is working. The agent's page opens instead.
      await waitFor(() => expect(router.state.location.pathname).toBe("/agents/agent-3"));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(
        await screen.findByText(
          "Cy is paused. Resume starts its introduction: it reads company memory and writes its instructions.",
        ),
      ).toBeInTheDocument();
      expect(screen.queryByText(/is reading/)).toBeNull();
      expect(sent).toHaveLength(1);
    });

    it("off: paused is not sent", async () => {
      const { user, dialog, next, sent } = await openSteps({ level: 14, agents: [], harnesses: ONE_CONNECTED });
      await next();
      await user.click(within(dialog).getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).not.toHaveProperty("paused");
      expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
    });

    it("is not offered below level 14", async () => {
      const { user, dialog, next, sent } = await openSteps({ level: 13, agents: [], harnesses: ONE_CONNECTED });
      await next();
      expect(within(dialog).queryByRole("switch", { name: /Wait before its first run/ })).toBeNull();
      await user.click(within(dialog).getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).not.toHaveProperty("paused");
    });
  });

  describe("an older computer", () => {
    it("below level 6 gets the steps, with no introduction and no switch", async () => {
      const { user, dialog, next, sent } = await openSteps({ level: 5, agents: [], harnesses: ONE_CONNECTED });
      expect(dialog).toHaveAttribute("data-fullscreen", "true");
      await next();
      expect(within(dialog).queryByRole("switch")).toBeNull();
      expect(within(dialog).queryByText(/writing its own instructions/)).toBeNull();
      await user.click(within(dialog).getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).toEqual({
        company_id: "comp-1",
        name: "Cy",
        title: "Writes backend tests",
        adapter: "claude_code",
        trust: "trusted",
      });
      expect(await within(dialog).findByRole("heading", { name: "Meet Cy" })).toBeInTheDocument();
      expect(within(dialog).queryByText(/writing its own instructions/)).toBeNull();
      expect(within(dialog).getByText("Give it a task when you are ready.")).toBeInTheDocument();
    });

    it("below level 4, where tools are not connected, offers every tool", async () => {
      const { user, dialog, next, sent } = await openSteps({ level: 3, agents: [] });
      await next();
      expect(cards(dialog)).toEqual([
        "Claude Code",
        "Codex",
        "Cursor",
        "OpenCode",
        "Pi",
        "A program",
        "A web service",
      ]);
      await user.click(within(dialog).getByRole("radio", { name: "Codex" }));
      await user.click(within(dialog).getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sent).toHaveLength(1));
      expect(sent[0]).toMatchObject({ adapter: "codex" });
      expect(sent[0]).not.toHaveProperty("introduce");
    });
  });
});

describe("the agent's page: an introduction that waits for Resume (plan 16)", () => {
  const CY_PAUSED: Agent = { ...CY, status: "paused" };

  function pageWith(options: { agent: Agent; tasks: Task[]; runs: Run[] }) {
    return renderInShell({
      entry: `/agents/${options.agent.id}`,
      routes: ROUTES,
      serverApiLevel: 14,
      handlers: {
        "agents.list": () => ({ agents: [options.agent] }),
        "agents.get": () => ({ agent: options.agent }),
        "tasks.list": () => ({ tasks: options.tasks }),
        "runs.list": () => ({ runs: options.runs }),
        "harness.list": () => ({ harnesses: ONE_CONNECTED }),
      },
    });
  }

  it("says so from the page's own queries, so a reload says the same", async () => {
    await pageWith({ agent: CY_PAUSED, tasks: [introTask(CY_PAUSED)], runs: [] });
    expect(await screen.findByText(/Cy is paused. Resume starts its introduction/)).toBeInTheDocument();
    expect(screen.queryByText(/is reading/)).toBeNull();
  });

  it("says nothing of it for a paused agent whose introduction already ran, or that has none", async () => {
    await pageWith({ agent: CY_PAUSED, tasks: [introTask(CY_PAUSED)], runs: [introRun(CY_PAUSED, "failed")] });
    expect(await screen.findByText(/No instructions yet/)).toBeInTheDocument();
    expect(screen.queryByText(/Resume starts its introduction/)).toBeNull();
    cleanup();
    await pageWith({ agent: CY_PAUSED, tasks: [], runs: [] });
    expect(await screen.findByText(/No instructions yet/)).toBeInTheDocument();
    expect(screen.queryByText(/Resume starts its introduction/)).toBeNull();
  });
});
