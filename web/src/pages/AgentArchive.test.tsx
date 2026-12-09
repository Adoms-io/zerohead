import type { ReactElement } from "react";
import { act, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, Approval, BudgetIncident, Run, Task } from "../api/types";
import { ADA, NEVER_ANSWERED, renderInShell, type RpcHandlers } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { ApprovalDetailPage } from "./ApprovalDetailPage";
import { BudgetsPage } from "./BudgetsPage";
import { ConnectorDetailPage } from "./ConnectorDetailPage";
import { HomePage } from "./HomePage";
import { RunDetailPage } from "./RunDetailPage";
import { TasksPage } from "./TasksPage";

// Every screen that names an agent names a retired one too (plan/12): an archived agent by its
// name, a deleted one as "Bo, deleted". Pickers keep only the live team.

const NOW = Date.now();
const ARCHIVE_LEVEL = 9;
const CY: Agent = { ...ADA, id: "agent-3", name: "Cy", status: "paused", archived_at: NOW - 60_000 };
const BO: Agent = {
  ...ADA,
  id: "agent-2",
  name: "Bo",
  status: "paused",
  archived_at: NOW - 120_000,
  deleted_at: NOW - 60_000,
  adapter_config: {},
  instructions: "",
};

/** `agents.list` as the server answers it: the team, `{archived}` or `{deleted}`. */
const agentsList = (params: Record<string, unknown>) => ({
  agents: params.archived ? [CY] : params.deleted ? [BO] : [ADA],
});

function task(number: number, title: string, extra: Partial<Task> = {}): Task {
  return {
    id: `task-${number}`,
    number,
    title,
    description: "",
    status: "done",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: ADA.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    blocked_by: [],
    status_version: 1,
    created_at: NOW - 3_600_000,
    updated_at: NOW - 600_000 - number,
    ...extra,
  };
}

function run(id: string, agentId: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: agentId,
    task_id: null,
    status,
    started_at: NOW - 180_000,
    finished_at: status === "running" ? null : NOW - 60_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 180_000,
    updated_at: NOW - 60_000,
    ...extra,
  };
}

function incident(partial: Partial<BudgetIncident>): BudgetIncident {
  return {
    id: "inc-1",
    budget_id: "b-company",
    budget_scope: "company",
    budget_agent_id: null,
    agent_id: null,
    kind: "blocked",
    month: "2026-11",
    spend_e7: 8_000_000,
    limit_e7: 10_000_000,
    reservation_e7: 5_000_000,
    created_at: 1000,
    ...partial,
  };
}

function render(entry: string, routes: { path: string; element: ReactElement }[], handlers: RpcHandlers) {
  return renderInShell({
    entry,
    routes,
    handlers: { "agents.list": agentsList, ...handlers },
    serverApiLevel: ARCHIVE_LEVEL,
  });
}

const main = () => within(screen.getByRole("main"));

afterEach(() => window.localStorage.clear());

describe("a retired agent's name on past records", () => {
  it("Tasks: a finished task keeps its archived or deleted agent's name, never Nobody yet", async () => {
    await render("/tasks?show=finished", [{ path: "tasks", element: <TasksPage /> }], {
      "tasks.list": () => ({
        tasks: [
          task(20, "Ship the archive", { assignee_agent_id: CY.id }),
          task(21, "Write the old notes", { assignee_agent_id: BO.id }),
        ],
      }),
    });
    const ship = await main().findByRole("link", { name: /Ship the archive/ });
    const notes = main().getByRole("link", { name: /Write the old notes/ });
    // The names come with the archive's answers, after the first draw: each task sits under its
    // agent's heading, never under Unassigned.
    const sectionOf = (row: HTMLElement) => row.closest("section")!;
    await waitFor(() =>
      expect(within(sectionOf(ship)).getByRole("heading", { level: 2 })).toHaveTextContent("Cy"),
    );
    await waitFor(() =>
      expect(within(sectionOf(notes)).getByRole("heading", { level: 2 })).toHaveTextContent("Bo, deleted"),
    );
    expect(main().queryByRole("heading", { name: "Unassigned" })).toBeNull();
  });

  it("Budgets: an incident keeps the name of the agent it held", async () => {
    await render("/budgets", [{ path: "budgets", element: <BudgetsPage /> }], {
      "budgets.list": () => ({ budgets: [] }),
      "budgets.incidents": () => ({
        incidents: [incident({ id: "i1", agent_id: CY.id }), incident({ id: "i2", agent_id: BO.id })],
      }),
    });
    const section = await screen.findByRole("region", { name: "Budget incidents" });
    await waitFor(() => expect(section).toHaveTextContent("Cy held"));
    expect(section).toHaveTextContent("Bo, deleted held");
  });

  it("Connectors: an archived agent's inert grant keeps its name", async () => {
    await render("/connectors/conn-1", [{ path: "connectors/:connectorId", element: <ConnectorDetailPage /> }], {
      "connectors.list": () => ({
        connectors: [
          {
            id: "conn-1",
            slug: "stand",
            name: "Stand-in",
            url: "http://127.0.0.1:9/mcp",
            auth: { type: "bearer" },
            headers: {},
            enabled: true,
            approval: { type: "always" },
            preset: null,
            credential_set: true,
            created_at: 1,
            updated_at: 1,
          },
        ],
      }),
      "connectors.grants": () => ({
        grants: [{ agent_id: CY.id, connector_id: "conn-1", scope: { type: "connector" }, created_at: 1 }],
      }),
    });
    const access = (await screen.findByRole("heading", { name: "Who may use it" })).closest("div")!;
    expect(await within(access).findByText("Cy")).toBeInTheDocument();
    // The picker to grant offers the live team only.
    const picker = within(access).getByLabelText("Agent");
    expect(within(picker).queryByRole("option", { name: "Cy" })).toBeNull();
  });

  it("one run: a deleted agent's run says Bo, deleted", async () => {
    const shown = run("run-1", BO.id, "succeeded");
    await render("/runs/run-1", [{ path: "runs/:runId", element: <RunDetailPage /> }], {
      "runs.get": () => ({ run: shown }),
      "runs.log": () => ({ entries: [] }),
      "agents.get": () => ({ agent: BO }),
    });
    expect(await main().findByRole("heading", { level: 1, name: "Bo, deleted's run" })).toBeInTheDocument();
    // The run has no task: it lives under its agent, named in the crumb and the line of facts.
    for (const link of main().getAllByRole("link", { name: "Bo, deleted" })) {
      expect(link).toHaveAttribute("href", `/agents/${BO.id}`);
    }
  });

  it("one approval: a deleted agent's decided approval says Bo, deleted", async () => {
    const decided: Approval = {
      id: "ap-1",
      kind: "plan",
      title: "Ship the migration",
      details: "Run it.",
      agent_id: BO.id,
      run_id: "run-1",
      task_id: null,
      blocked_task: false,
      status: "rejected",
      decided_by: "system",
      decided_at: NOW - 100_000,
      reason: "Bo was archived.",
      created_at: NOW - 200_000,
      updated_at: NOW - 100_000,
    };
    await render("/approvals/ap-1", [{ path: "approvals/:approvalId", element: <ApprovalDetailPage /> }], {
      "approvals.get": () => ({ approval: decided }),
      "approvals.list": () => ({ approvals: [decided] }),
      "agents.get": () => ({ agent: BO }),
    });
    expect(await main().findByText("Bo, deleted")).toBeInTheDocument();
  });

  it("Home: an archived agent's failed run keeps its name", async () => {
    const failed = run("run-f", CY.id, "failed", { seen_at: null });
    await render("/", [{ path: "", element: <HomePage /> }], {
      "runs.list": () => ({ runs: [failed] }),
    });
    await waitFor(() => expect(main().getByText(/run failed/)).toBeInTheDocument());
    expect(main().getByText(/run failed/).closest("p,div,li")).toHaveTextContent("Cy's run failed.");
  });
});

describe("a retired agent's page", () => {
  const ROUTES = [{ path: "agents/:agentId", element: <AgentDetailPage /> }];

  it("offers nothing that acts on it: no Assign task and no hold to act on", async () => {
    const held: Agent = {
      ...CY,
      budget_blocked: true,
      hold_reason: "monthly budget reached",
      holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }],
    };
    await render(`/agents/${CY.id}`, ROUTES, {
      "agents.list": (p) => ({ agents: p.archived ? [held] : p.deleted ? [] : [ADA] }),
      "agents.get": () => ({ agent: held }),
    });
    expect(await screen.findByRole("status", { name: "Archived" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Why this agent is not running")).toBeNull();
    expect(screen.queryByRole("button", { name: /Assign task/ })).toBeNull();
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(0);
    // Restore and Delete now stay: the only things the archive offers.
    expect(screen.getByRole("button", { name: "Restore" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Delete now" })).toBeInTheDocument();
  });

  it("names its manager and the author of its instructions, even when they are retired", async () => {
    // Cy was archived under Bo, and Bo has been deleted since; Bo wrote Cy's instructions.
    const cy: Agent = {
      ...CY,
      reports_to: BO.id,
      instructions: "Answer refunds.",
      instructions_author: `agent:${BO.id}`,
      instructions_updated_at: NOW - 86_400_000,
    };
    await render(`/agents/${CY.id}`, ROUTES, {
      "agents.list": (p) => ({ agents: p.archived ? [cy] : p.deleted ? [BO] : [ADA] }),
      "agents.get": () => ({ agent: cy }),
    });
    expect(await main().findByText(/^Written by Bo, deleted on/)).toBeInTheDocument();
    // The run has no task: it lives under its agent, named in the crumb and the line of facts.
    for (const link of main().getAllByRole("link", { name: "Bo, deleted" })) {
      expect(link).toHaveAttribute("href", `/agents/${BO.id}`);
    }
  });

  it("sends Restore once, even pressed twice before the page draws again", async () => {
    const { calls } = await render(`/agents/${CY.id}`, ROUTES, {
      "agents.get": () => ({ agent: CY }),
      // Unanswered: the first press is still going when the second comes.
      "agents.restore": () => NEVER_ANSWERED,
    });
    const restore = await screen.findByRole("button", { name: "Restore" });
    // Two presses in one go, before React can draw the button disabled.
    await act(async () => {
      restore.click();
      restore.click();
    });
    await waitFor(() => expect(calls.some((c) => c.method === "agents.restore")).toBe(true));
    await new Promise((r) => setTimeout(r, 50));
    expect(calls.filter((c) => c.method === "agents.restore")).toHaveLength(1);
  });
});
