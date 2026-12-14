import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Agent, Approval, Run, Task } from "../api/types";
import { ADA, NEVER_ANSWERED, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";

const ROUTES = [
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
];
const main = () => within(screen.getByRole("main"));

const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer", reports_to: ADA.id, created_at: 2 };
const CY: Agent = { ...ADA, id: "agent-3", name: "Cy", title: "Researcher", reports_to: ADA.id, created_at: 3 };

const RUNNING: Run = {
  id: "run-1",
  agent_id: ADA.id,
  task_id: null,
  status: "running",
  started_at: Date.now() - 180_000,
  finished_at: null,
  exit_code: null,
  error: null,
  session_id: null,
  result_text: null,
  input_tokens: null,
  output_tokens: null,
  cost_e7: null,
  created_at: Date.now() - 180_000,
  updated_at: Date.now() - 1000,
};

describe("Team", () => {
  it("is empty: says there are no agents and how to add one", async () => {
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: {} });
    expect(await screen.findByRole("heading", { level: 1, name: "No agents yet." })).toBeInTheDocument();
    expect(main().getByText("Add one, give it a role, and it picks up tasks.")).toBeInTheDocument();
    expect(main().getByRole("button", { name: "New agent" })).toBeInTheDocument();
    expect(main().queryByRole("list", { name: "Your team" })).toBeNull();
  });

  it("says it is loading until the first answer, and names no state", async () => {
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: { "agents.list": () => NEVER_ANSWERED } });
    expect(await screen.findByRole("heading", { level: 1, name: "One moment." })).toBeInTheDocument();
    expect(main().getByText("Loading your team.")).toBeInTheDocument();
  });

  it("draws the org as an outline: each agent under its manager, with who it leads", async () => {
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [CY, BO, ADA] }), "runs.list": () => ({ runs: [RUNNING] }) },
    });
    const tree = within(await screen.findByRole("list", { name: "Your team" }));
    const rows = tree.getAllByRole("link");
    expect(rows.map((r) => r.getAttribute("data-depth"))).toEqual(["1", "2", "2"]);
    expect(rows[0]).toHaveTextContent("Ada");
    expect(rows[0]).toHaveTextContent("Staff Engineer. Leads Bo and Cy.");
    expect(rows[1]).toHaveTextContent("Designer. Reports to Ada.");
    expect(rows[0]).toHaveAttribute("href", "/agents/agent-1");
    // The title says the state of the team: one agent is at work.
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("One agent is at work.");
    expect(main().getByText(/Three agents in all\. No agent needs you\./)).toBeInTheDocument();
  });

  it("puts what needs the owner first in the title, in a count", async () => {
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [{ ...ADA, budget_blocked: true, hold_reason: "monthly budget reached", holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }] }, BO] }) },
    });
    expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent("One agent needs you.");
  });
});

function task(number: number, extra: Partial<Task> = {}): Task {
  return {
    id: `task-${number}`,
    number,
    title: `Task about ${number}`,
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: ADA.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    blocked_by: [],
    status_version: 1,
    created_at: 1,
    updated_at: 1000 + number,
    ...extra,
  };
}

describe("One agent", () => {
  it("shows its tasks above its runs: what waits on you, then what runs, then the rest, then a few done", async () => {
    const asked: Approval = {
      id: "ap-1",
      kind: "risky_step",
      title: "Run the migration",
      details: "",
      agent_id: ADA.id,
      run_id: "run-0",
      task_id: "task-3",
      blocked_task: false,
      status: "pending",
      decided_by: null,
      decided_at: null,
      reason: null,
      created_at: 1,
      updated_at: 1,
    };
    const tasks = [
      ...Array.from({ length: 6 }, (_, i) => task(i + 1)),
      task(20, { status: "done", updated_at: 5000 }),
      task(21, { status: "done", updated_at: 6000 }),
      task(22, { status: "done", updated_at: 100 }),
      task(23, { status: "done", updated_at: 50 }),
    ];
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": () => ({ agent: ADA }),
        "tasks.list": () => ({ tasks }),
        "approvals.list": (p) => ({ approvals: p.status === "pending" ? [asked] : [] }),
        "runs.list": () => ({ runs: [{ ...RUNNING, task_id: "task-1" }] }),
      },
    });
    const list = await screen.findByRole("list", { name: "Its tasks" });
    const titles = () => within(list).getAllByRole("link").map((l) => l.textContent ?? "");
    // Six open, then two of the four done (the newest), eight in all; the rest under All its tasks.
    await vi.waitFor(() => expect(titles()[0]).toContain("Task about 3"));
    expect(titles()[1]).toContain("Task about 1");
    expect(titles()).toHaveLength(8);
    expect(titles()[6]).toContain("Task about 21");
    expect(titles()[7]).toContain("Task about 20");
    // Each row opens its task, and does not name the agent whose page this is.
    expect(within(list).getAllByRole("link")[0]).toHaveAttribute("href", "/tasks/task-3");
    expect(within(list).getAllByRole("link")[2]).not.toHaveTextContent("Ada.");
    expect(main().getByRole("link", { name: "All its tasks" })).toHaveAttribute(
      "href",
      "/tasks?show=all&agent=agent-1",
    );
    const runs = main().getByRole("list", { name: "Recent runs" });
    expect(list.compareDocumentPosition(runs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("says when it has no tasks, with no link to more", async () => {
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "tasks.list": () => ({ tasks: [] }),
      },
    });
    expect(await main().findByText("Ada has no tasks.")).toBeInTheDocument();
    expect(main().queryByRole("link", { name: "All its tasks" })).toBeNull();
  });

  it("dispatches a task to the agent directly on Enter, ignores empty submit, preserves draft on error, and opens Add details", async () => {
    const user = userEvent.setup();
    let shouldFail = false;
    const { calls } = await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "tasks.list": () => ({ tasks: [] }),
        "tasks.create": (p) => {
          if (shouldFail) throw new Error("Network lost");
          return {
            task: task(42, {
              title: String(p.title ?? ""),
              assignee_agent_id: (p.assignee_agent_id as string | undefined) ?? null,
            }),
          };
        },
      },
    });

    const input = await screen.findByLabelText("Give Ada a task");
    // Empty Enter does nothing.
    await user.type(input, "   {Enter}");
    expect(calls.some((c) => c.method === "tasks.create")).toBe(false);

    // Direct dispatch on Enter.
    await user.type(input, "Audit the logs{Enter}");
    await vi.waitFor(() => expect(calls.some((c) => c.method === "tasks.create")).toBe(true));
    expect(calls.find((c) => c.method === "tasks.create")?.params).toMatchObject({
      title: "Audit the logs",
      description: "",
      status: "todo",
      priority: "medium",
      assignee_agent_id: ADA.id,
    });
    expect(input).toHaveValue("");
    expect(await screen.findByRole("status")).toHaveTextContent("Task #42 given to Ada.");

    // RPC error preserves draft.
    shouldFail = true;
    await user.type(input, "Retry this{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("Network lost");
    expect(input).toHaveValue("Retry this");

    // Add details opens the full form with Title and Assignee pre-filled.
    await user.click(screen.getByRole("button", { name: "Add details" }));
    const dialog = await screen.findByRole("dialog", { name: "New task for Ada" });
    expect(within(dialog).getByLabelText("Title")).toHaveValue("Retry this");
    expect(within(dialog).getByLabelText("Assignee")).toHaveValue(ADA.id);
  });

  it("submits and cancels the New task for Ada sheet, and clears dock state when switching agents", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": (p) => ({ agent: p.agent_id === BO.id ? BO : ADA }),
        "tasks.list": () => ({ tasks: [] }),
        "tasks.create": (p) => ({
          task: task(77, {
            id: "task-77",
            title: String(p.title ?? ""),
            assignee_agent_id: (p.assignee_agent_id as string | undefined) ?? null,
          }),
        }),
      },
    });

    const input = await screen.findByLabelText("Give Ada a task");
    await user.type(input, "Hand off design");
    await user.click(screen.getByRole("button", { name: "Add details" }));

    // Cancelling closes the sheet and keeps the draft.
    const firstDialog = await screen.findByRole("dialog", { name: "New task for Ada" });
    await user.click(within(firstDialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog", { name: "New task for Ada" })).toBeNull();
    expect(input).toHaveValue("Hand off design");

    // Re-opening, reassigning to Bo, and submitting shows "Task #77 given to Bo." and clears draft.
    await user.click(screen.getByRole("button", { name: "Add details" }));
    const secondDialog = await screen.findByRole("dialog", { name: "New task for Ada" });
    await user.selectOptions(within(secondDialog).getByLabelText("Assignee"), BO.id);
    await user.click(within(secondDialog).getByRole("button", { name: "Create task" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Task #77 given to Bo.");
    expect(input).toHaveValue("");

    // Typing a draft, then switching to Bo's page clears both draft and notice.
    await user.type(input, "Stale draft");
    await router.navigate("/agents/agent-2");
    const boInput = await screen.findByLabelText("Give Bo a task");
    expect(boInput).toHaveValue("");
    expect(document.querySelector(".home-dock [role='status']")).toBeNull();
  });

  it("puts its runs first, above its settings, the newest five with a link to the rest", async () => {
    const many = Array.from({ length: 7 }, (_, i) => ({ ...RUNNING, id: `run-${i}` }));
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": () => ({ agent: ADA }),
        "runs.list": () => ({ runs: many }),
      },
    });
    const list = await screen.findByRole("list", { name: "Recent runs" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(5);
    expect(main().getByRole("link", { name: "All its runs" })).toHaveAttribute("href", "/runs?agent=agent-1");
    const name = main().getByRole("button", { name: /^Name/ });
    expect(list.compareDocumentPosition(name) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("keeps its instructions and settings under one toggle, closed until opened, and remembers it", async () => {
    localStorage.removeItem("zerohead.agent_settings_open");
    const user = userEvent.setup();
    const shell = { entry: "/agents/agent-1", routes: ROUTES, handlers: {
      "agents.list": () => ({ agents: [ADA, BO] }),
      "agents.get": () => ({ agent: ADA }),
      "runs.list": () => ({ runs: [] }),
    } };
    await renderInShell(shell);
    const fold = (await screen.findByText("Instructions and settings")).closest("details")!;
    expect(fold).not.toHaveAttribute("open");
    await user.click(screen.getByText("Instructions and settings"));
    expect(fold).toHaveAttribute("open");
    expect(localStorage.getItem("zerohead.agent_settings_open")).toBe("1");
    await user.click(screen.getByText("Instructions and settings"));
    expect(fold).not.toHaveAttribute("open");
    expect(localStorage.getItem("zerohead.agent_settings_open")).toBe("0");
    localStorage.removeItem("zerohead.agent_settings_open");
  });

  it("opens the toggle when it was left open", async () => {
    localStorage.setItem("zerohead.agent_settings_open", "1");
    await renderInShell({ entry: "/agents/agent-1", routes: ROUTES, handlers: {
      "agents.list": () => ({ agents: [ADA, BO] }),
      "agents.get": () => ({ agent: ADA }),
      "runs.list": () => ({ runs: [] }),
    } });
    expect((await screen.findByText("Instructions and settings")).closest("details")).toHaveAttribute("open");
    localStorage.removeItem("zerohead.agent_settings_open");
  });

  it("running: says what it does, its recent run, and keeps Run now and Pause; there is no Edit", async () => {
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO] }),
        "agents.get": () => ({ agent: ADA }),
        "runs.list": () => ({ runs: [RUNNING] }),
      },
    });
    expect(await screen.findByRole("heading", { level: 1, name: "Ada" })).toBeInTheDocument();
    const runs = within(await screen.findByRole("list", { name: "Recent runs" }));
    expect(runs.getByText(/Running, 3 min/)).toBeInTheDocument();
    for (const name of ["Run now", "Pause"]) {
      expect(main().getByRole("button", { name })).toBeInTheDocument();
    }
    // Each line is changed in place (`plan/16`): no Edit button.
    expect(main().queryByRole("button", { name: "Edit" })).toBeNull();
    expect(main().getByText("Reports to you")).toBeInTheDocument();
    expect(main().queryByRole("list", { name: "Why this agent is not running" })).toBeNull();
  });

  it("says who wrote its instructions, and shows a secret only as a name that is set", async () => {
    const agent: Agent = {
      ...ADA,
      instructions: "Keep changes small.",
      instructions_author: `agent:${ADA.id}`,
      instructions_updated_at: Date.UTC(2026, 11, 2),
      adapter_config: { env: { MADE_UP_TOKEN: { set: true } } },
    };
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [agent] }), "agents.get": () => ({ agent }) },
    });
    const instructions = within(await screen.findByTestId("agent-instructions"));
    expect(instructions.getByText("Keep changes small.")).toBeInTheDocument();
    expect(instructions.getByText(/Written by Ada on /)).toBeInTheDocument();
    const settings = within(screen.getByTestId("agent-settings"));
    // The name is there, with the word "set" and no value: the server never sends one.
    const name = settings.getByText("MADE_UP_TOKEN");
    expect(name.parentElement).toHaveTextContent(/^MADE_UP_TOKEN\s*set$/);
  });

  it("says a hold that needs nothing from the owner as a plain note, with no card and no Main button", async () => {
    const held: Agent = { ...ADA, limited_until: Date.now() + 600_000 };
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [held] }), "agents.get": () => ({ agent: held }) },
    });
    const holds = within(await screen.findByLabelText("Why this agent is not running"));
    expect(holds.getByText(/Held by the hourly run limit/)).toBeInTheDocument();
    expect(main().queryByRole("listitem", { name: /hourly/ })).toBeNull();
    expect(document.querySelectorAll("main .slip")).toHaveLength(0);
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(0);
  });

  it("says a hold that needs the owner as a slip, and the page has one Main button even with two such holds", async () => {
    const held: Agent = {
      ...ADA,
      budget_blocked: true,
      hold_reason: "monthly budget reached",
      holds: [
        { type: "budget_reached", budget_id: "b-1", scope: "agent" },
        { type: "budget_reached", budget_id: "b-2", scope: "company" },
      ],
    };
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [held] }), "agents.get": () => ({ agent: held }) },
    });
    await screen.findByLabelText("Why this agent is not running");
    expect(document.querySelectorAll("main .slip")).toHaveLength(2);
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(1);
  });

  it("loading says one moment", async () => {
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: { "agents.get": () => NEVER_ANSWERED, "agents.list": () => NEVER_ANSWERED },
    });
    expect(await screen.findByRole("heading", { level: 1, name: "One moment." })).toBeInTheDocument();
  });
});
