import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, Approval, Run, Task, Team } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { AgentsPage } from "./AgentsPage";

const ROUTES = [
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <div>Agent detail</div> },
  { path: "tasks/:taskId", element: <div>Task detail</div> },
];

const NOW = Date.now();
const MIN = 60_000;

const CORA: Agent = { ...ADA, id: "agent-cora", name: "Cora", title: "CTO", created_at: 1 };
const DESIGN: Team = { id: "team-design", name: "Design", parent_agent_id: CORA.id, created_at: 2, updated_at: 2 };
const OPS: Team = { id: "team-ops", name: "Ops", created_at: 3, updated_at: 3 };
const DEE: Agent = {
  ...ADA,
  id: "agent-dee",
  name: "Dee",
  title: "Designer",
  reports_to: CORA.id,
  team_id: DESIGN.id,
  created_at: 4,
};
const HELD_BO: Agent = {
  ...ADA,
  id: "agent-bo",
  name: "Bo",
  title: "Backend",
  reports_to: CORA.id,
  budget_blocked: true,
  holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }],
  created_at: 5,
};
const SOLO: Agent = {
  ...ADA,
  id: "agent-solo",
  name: "Solo",
  title: "Analyst",
  independent: true,
  created_at: 6,
};

function makeTask(id: string, number: number, title: string, extra: Partial<Task> = {}): Task {
  return {
    id,
    number,
    title,
    description: "",
    status: "in_progress",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: null,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 1,
    blocked_by: [],
    created_at: NOW - 20 * MIN,
    updated_at: NOW - 5 * MIN,
    ...extra,
  };
}

function makeRun(id: string, taskId: string, agentId: string, status: Run["status"]): Run {
  return {
    id,
    agent_id: agentId,
    task_id: taskId,
    status,
    started_at: NOW - 3 * MIN,
    finished_at: status === "running" || status === "queued" ? null : NOW - MIN,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 3 * MIN,
    updated_at: NOW - MIN,
  };
}

const main = () => within(screen.getByRole("main"));

afterEach(() => {
  window.localStorage.clear();
});

async function openTeam(entry = "/agents", handlers: RpcHandlers = {}) {
  return renderInShell({
    entry,
    routes: ROUTES,
    serverApiLevel: 21,
    handlers: {
      "agents.list": () => ({ agents: [CORA, DEE, HELD_BO, SOLO] }),
      "teams.list": () => ({ teams: [DESIGN, OPS] }),
      "tasks.list": () => ({ tasks: [] }),
      "runs.list": () => ({ runs: [] }),
      "approvals.list": () => ({ approvals: [] }),
      ...handlers,
    },
  });
}

describe("Team org-delegation flow view", () => {
  it("defaults to Outline, keeps at most one Main button, and switches to Delegation flow via click, keyboard, and ?view=flow", async () => {
    const user = userEvent.setup();
    const { router } = await openTeam("/agents");

    const outlineTab = await main().findByRole("tab", { name: "Outline" });
    const flowTab = main().getByRole("tab", { name: "Delegation flow" });
    expect(outlineTab).toHaveAttribute("aria-selected", "true");
    expect(flowTab).toHaveAttribute("aria-selected", "false");
    expect(main().getByRole("list", { name: "Your team" })).toBeInTheDocument();
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(1);

    // Click toggle -> updates URL to ?view=flow
    await user.click(flowTab);
    expect(flowTab).toHaveAttribute("aria-selected", "true");
    expect(outlineTab).toHaveAttribute("aria-selected", "false");
    expect(router.state.location.search).toBe("?view=flow");
    expect(main().getByRole("list", { name: "Delegation flow" })).toBeInTheDocument();
    expect(document.querySelectorAll("main .btn-main")).toHaveLength(1);

    // Keyboard ArrowLeft switches back to Outline and moves focus
    flowTab.focus();
    await user.keyboard("{ArrowLeft}");
    expect(outlineTab).toHaveAttribute("aria-selected", "true");
    expect(outlineTab).toHaveFocus();
    expect(router.state.location.search).toBe("");

    // Keyboard ArrowRight switches forward to Delegation flow and moves focus
    await user.keyboard("{ArrowRight}");
    expect(flowTab).toHaveAttribute("aria-selected", "true");
    expect(flowTab).toHaveFocus();
    expect(router.state.location.search).toBe("?view=flow");
  });

  it("opens directly in Delegation flow when ?view=flow is in the URL and shows a calm quiet state with no active delegations", async () => {
    const user = userEvent.setup();
    await openTeam("/agents?view=flow");

    const flowTab = await main().findByRole("tab", { name: "Delegation flow" });
    expect(flowTab).toHaveAttribute("aria-selected", "true");
    expect(main().getByRole("status")).toHaveTextContent("No active delegations right now.");

    // Org hierarchy & teams stay visible and interactive
    const tree = within(main().getByRole("list", { name: "Delegation flow" }));
    expect(tree.getByRole("link", { name: /^Cora\b/ })).toHaveAttribute("href", "/agents/agent-cora");
    await user.click(tree.getByRole("button", { name: /^Team Design/ }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
  });

  it("renders reporting hierarchy, team handoffs, parent-child subtasks, water running dots, and amber escalations", async () => {
    const user = userEvent.setup();
    const parentTask = makeTask("t-10", 10, "Launch v2", {
      created_by: "user",
      assignee_agent_id: CORA.id,
    });
    const runningSub = makeTask("t-11", 11, "Build hero layout", {
      created_by: `agent:${CORA.id}`,
      assignee_agent_id: DEE.id,
      parent_task_id: parentTask.id,
    });
    const routingTeamTask = makeTask("t-12", 12, "Polish illustrations", {
      created_by: `agent:${CORA.id}`,
      assignee_team_id: DESIGN.id,
      asked_agent_id: CORA.id,
      parent_task_id: parentTask.id,
      status: "todo",
    });
    const ownerPickTeamTask = makeTask("t-13", 13, "Rotate prod keys", {
      created_by: "user",
      assignee_team_id: OPS.id,
      status: "todo",
    });
    const heldAgentTask = makeTask("t-14", 14, "Migrate billing table", {
      created_by: `agent:${CORA.id}`,
      assignee_agent_id: HELD_BO.id,
      status: "todo",
    });
    const approvalTask = makeTask("t-15", 15, "Publish release notes", {
      created_by: "user",
      assignee_agent_id: SOLO.id,
      status: "blocked",
    });
    const pendingApproval: Approval = {
      id: "ap-solo",
      kind: "risky_step",
      title: "Publish release notes",
      details: "",
      agent_id: SOLO.id,
      run_id: "r-solo",
      task_id: approvalTask.id,
      blocked_task: true,
      status: "pending",
      decided_by: null,
      decided_at: null,
      reason: null,
      created_at: NOW - 2 * MIN,
      updated_at: NOW - 2 * MIN,
    };

    await openTeam("/agents?view=flow", {
      "tasks.list": () => ({
        tasks: [parentTask, runningSub, routingTeamTask, ownerPickTeamTask, heldAgentTask, approvalTask],
      }),
      "runs.list": () => ({
        runs: [makeRun("r-dee", runningSub.id, DEE.id, "running")],
      }),
      "approvals.list": (p) => ({
        approvals: p.status === "pending" ? [pendingApproval] : [pendingApproval],
      }),
    });

    const panel = await main().findByRole("tabpanel", { name: "Delegation flow" });
    expect(within(panel).getByText("6 active handoffs · 1 running")).toBeInTheDocument();
    expect(within(panel).getByText("3 needs you")).toHaveClass("you-text");

    // Parent task under Cora with open subtasks count
    const coraTasks = within(panel).getByRole("list", { name: "Delegated tasks for Cora" });
    const parentLink = within(coraTasks).getByRole("link", { name: /#10 Launch v2/ });
    expect(parentLink).toHaveAttribute("href", "/tasks/t-10");
    expect(parentLink).toHaveTextContent("From You · 2 open subtasks");

    // Team routing handoff under Design
    const designHandoffs = within(panel).getByRole("list", { name: "Active handoffs for Design" });
    const routingLink = within(designHandoffs).getByRole("link", { name: /#12 Polish illustrations/ });
    expect(routingLink).toHaveAttribute("href", "/tasks/t-12");
    expect(routingLink).toHaveTextContent("From Cora · Subtask of #10");
    expect(routingLink).toHaveTextContent("Routing via Cora");
    expect(routingLink.querySelector('.flow-handoff-state[data-tone="you"]')).toBeNull();

    // Active running subtask under Dee -> water dot, never amber text
    const deeTasks = within(panel).getByRole("list", { name: "Delegated tasks for Dee" });
    const runningLink = within(deeTasks).getByRole("link", { name: /#11 Build hero layout/ });
    expect(runningLink).toHaveAttribute("href", "/tasks/t-11");
    expect(runningLink).toHaveTextContent("From Cora · Subtask of #10");
    expect(runningLink.querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(runningLink.querySelector('.flow-handoff-state[data-tone="you"]')).toBeNull();

    // Owner-pick team escalation under Ops -> amber dot & amber text
    const opsHandoffs = within(panel).getByRole("list", { name: "Active handoffs for Ops" });
    const opsLink = within(opsHandoffs).getByRole("link", { name: /#13 Rotate prod keys/ });
    expect(opsLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(opsLink.querySelector('.flow-handoff-state[data-tone="you"]')).toHaveTextContent("Pick an agent");

    // Budget-held agent escalation under Bo -> amber dot & amber text
    const boTasks = within(panel).getByRole("list", { name: "Delegated tasks for Bo" });
    const boLink = within(boTasks).getByRole("link", { name: /#14 Migrate billing table/ });
    expect(boLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(boLink.querySelector('.flow-handoff-state[data-tone="you"]')).toHaveTextContent("Held, budget used up");

    // Independent agent section + pending approval escalation
    const ownSection = within(panel).getByTestId("flow-on-their-own");
    const soloTasks = within(ownSection).getByRole("list", { name: "Delegated tasks for Solo" });
    const soloLink = within(soloTasks).getByRole("link", { name: /#15 Publish release notes/ });
    expect(soloLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(soloLink.querySelector('.flow-handoff-state[data-tone="you"]')).toHaveTextContent("Waiting on you");

    // Clicking a team button opens TeamSheet
    await user.click(within(panel).getByRole("button", { name: /^Team Design/ }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Clicking a task handoff link navigates to the task
    await user.click(runningLink);
    expect(await screen.findByText("Task detail")).toBeInTheDocument();
  });
});
