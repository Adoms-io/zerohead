import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, Approval, Run, Task, Team } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { TaskDetailPage } from "./TaskDetailPage";

const ROUTES = [
  { path: "tasks/:taskId", element: <TaskDetailPage /> },
  { path: "tasks", element: <div>Tasks list</div> },
];

const NOW = Date.now();
const MIN = 60_000;

const BO: Agent = { ...ADA, id: "agent-bo", name: "Bo", title: "Designer", created_at: 2 };
const HELD: Agent = {
  ...ADA,
  id: "agent-held",
  name: "Cy",
  title: "SRE",
  budget_blocked: true,
  holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }],
  created_at: 3,
};
const DESIGN: Team = { id: "team-design", name: "Design", created_at: 2, updated_at: 2 };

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
    assignee_agent_id: ADA.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 1,
    blocked_by: [],
    created_at: NOW - 30 * MIN,
    updated_at: NOW - 5 * MIN,
    ...extra,
  };
}

function makeRun(id: string, taskId: string, agentId: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: agentId,
    task_id: taskId,
    status,
    started_at: NOW - 4 * MIN,
    finished_at: status === "running" || status === "queued" ? null : NOW - MIN,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 4 * MIN,
    updated_at: NOW - MIN,
    ...extra,
  };
}

const MAIN_TASK = makeTask("task-10", 10, "Ship onboarding");

afterEach(() => {
  window.localStorage.clear();
});

async function openTask(task: Task, handlers: RpcHandlers = {}) {
  return renderInShell({
    entry: `/tasks/${task.id}`,
    routes: ROUTES,
    serverApiLevel: 21,
    handlers: {
      "agents.list": () => ({ agents: [ADA, BO, HELD] }),
      "teams.list": () => ({ teams: [DESIGN] }),
      "tasks.get": (p) => ({ task: p.task_id === task.id ? task : task }),
      "tasks.list": () => ({ tasks: [task] }),
      "tasks.comments": () => ({ comments: [] }),
      "runs.list": () => ({ runs: [] }),
      "approvals.list": () => ({ approvals: [] }),
      ...handlers,
    },
  });
}

describe("TaskDetailPage quiet hairline relations section", () => {
  it("omits the relations section completely when a task has no parent, no subtasks, and no blockers", async () => {
    await openTask(MAIN_TASK);
    await screen.findByRole("heading", { level: 1, name: "Ship onboarding" });
    expect(screen.queryByRole("region", { name: "Related tasks" })).toBeNull();
  });

  it("shows parent, open & done subtasks with progress count, and open & resolved blockers with strict state tones", async () => {
    const parent = makeTask("task-1", 1, "Q4 launch", { status: "in_progress", assignee_agent_id: ADA.id });
    const openBlocker = makeTask("task-2", 2, "Fix OAuth callback", { status: "blocked", assignee_agent_id: BO.id });
    const resolvedBlocker = makeTask("task-3", 3, "Set up staging", { status: "done", assignee_agent_id: ADA.id });
    const current = makeTask("task-10", 10, "Ship onboarding", {
      parent_task_id: parent.id,
      blocked_by: [openBlocker.id, resolvedBlocker.id, "missing-blocker-id"],
    });
    const runningSub = makeTask("task-11", 11, "Implement signup form", {
      parent_task_id: current.id,
      status: "in_progress",
      assignee_agent_id: BO.id,
    });
    const approvalSub = makeTask("task-12", 12, "Run DB migration", {
      parent_task_id: current.id,
      status: "blocked",
      assignee_agent_id: ADA.id,
    });
    const doneSub = makeTask("task-13", 13, "Draft welcome copy", {
      parent_task_id: current.id,
      status: "done",
      assignee_agent_id: ADA.id,
    });
    const teamPickSub = makeTask("task-14", 14, "Review illustrations", {
      parent_task_id: current.id,
      status: "todo",
      assignee_agent_id: null,
      assignee_team_id: DESIGN.id,
    });
    const heldSub = makeTask("task-15", 15, "Verify alerts", {
      parent_task_id: current.id,
      status: "todo",
      assignee_agent_id: HELD.id,
    });

    const allTasks = [parent, openBlocker, resolvedBlocker, current, runningSub, approvalSub, doneSub, teamPickSub, heldSub];
    const pendingApproval: Approval = {
      id: "ap-sub",
      kind: "risky_step",
      title: "Run DB migration",
      details: "",
      agent_id: ADA.id,
      run_id: "r-ap",
      task_id: approvalSub.id,
      blocked_task: true,
      status: "pending",
      decided_by: null,
      decided_at: null,
      reason: null,
      created_at: NOW - 2 * MIN,
      updated_at: NOW - 2 * MIN,
    };
    const running = makeRun("run-sub", runningSub.id, BO.id, "running");
    const unseenFailed = makeRun("run-blk", openBlocker.id, BO.id, "failed", { seen_at: null });

    await openTask(current, {
      "tasks.get": (p) => ({ task: allTasks.find((t) => t.id === p.task_id) ?? current }),
      "tasks.list": () => ({ tasks: allTasks }),
      "runs.list": (p) => {
        if (p.unseen_failed) return { runs: [unseenFailed] };
        if (p.task_id === current.id) return { runs: [] };
        return { runs: [running, unseenFailed] };
      },
      "approvals.list": (p) => ({ approvals: p.status === "pending" ? [pendingApproval] : [pendingApproval] }),
    });

    const region = await screen.findByRole("region", { name: "Related tasks" });
    // Placed inside .task-centre and strictly above details.task-details
    expect(region.closest(".task-centre")).not.toBeNull();
    const details = screen.getByRole("main").querySelector("details.task-details")!;
    expect(region.compareDocumentPosition(details) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // No inline buttons inside hairline links
    expect(region.querySelectorAll("a button")).toHaveLength(0);

    // Parent section
    const parentList = within(region).getByRole("list", { name: "Parent" });
    const parentLink = within(parentList).getByRole("link", { name: /#1 Q4 launch/ });
    expect(parentLink).toHaveAttribute("href", "/tasks/task-1");
    expect(parentLink).toHaveTextContent("Ada");

    // Subtasks section with tabular progress count
    const subtasksList = within(region).getByRole("list", { name: "Subtasks · 1 of 5 done" });
    const subLinks = within(subtasksList).getAllByRole("link");
    expect(subLinks).toHaveLength(5);

    // Waiting on owner (amber dot + amber status text)
    const approvalLink = within(subtasksList).getByRole("link", { name: /#12 Run DB migration/ });
    expect(approvalLink).toHaveAttribute("href", "/tasks/task-12");
    expect(approvalLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(approvalLink.querySelector('.rel-state[data-tone="you"]')).toHaveTextContent("Waiting on you");

    const teamPickLink = within(subtasksList).getByRole("link", { name: /#14 Review illustrations/ });
    expect(teamPickLink).toHaveTextContent("Design");
    expect(teamPickLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(teamPickLink.querySelector('.rel-state[data-tone="you"]')).toHaveTextContent("Pick an agent");

    const heldLink = within(subtasksList).getByRole("link", { name: /#15 Verify alerts/ });
    expect(heldLink).toHaveTextContent("Cy");
    expect(heldLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(heldLink.querySelector('.rel-state[data-tone="you"]')).toHaveTextContent("Held, budget used up");

    // Actively running (water dot, plain text — never amber or water text)
    const runningLink = within(subtasksList).getByRole("link", { name: /#11 Implement signup form/ });
    expect(runningLink).toHaveAttribute("href", "/tasks/task-11");
    expect(runningLink).toHaveTextContent("Bo");
    expect(runningLink.querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(runningLink.querySelector('.rel-state[data-tone="you"]')).toBeNull();
    expect(runningLink.querySelector(".rel-state")).toHaveTextContent(/Running/);

    // Done subtask (plain ring dot data-tone="done" + muted row)
    const doneLink = within(subtasksList).getByRole("link", { name: /#13 Draft welcome copy/ });
    expect(doneLink).toHaveAttribute("data-done", "true");
    expect(doneLink.querySelector('.dot[data-tone="done"]')).not.toBeNull();

    // Blockers section (2 open: unseen failed + missing ID; 1 resolved)
    const blockersList = within(region).getByRole("list", { name: "Blocked by · 2 open" });
    const unseenLink = within(blockersList).getByRole("link", { name: /#2 Fix OAuth callback/ });
    expect(unseenLink).toHaveAttribute("href", "/tasks/task-2");
    expect(unseenLink.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    expect(unseenLink.querySelector('.rel-state[data-tone="you"]')).toHaveTextContent("Failed");

    const resolvedLink = within(blockersList).getByRole("link", { name: /#3 Set up staging/ });
    expect(resolvedLink).toHaveAttribute("data-done", "true");
    expect(resolvedLink.querySelector('.dot[data-tone="done"]')).not.toBeNull();

    // Missing blocker ID rendered gracefully without crashing
    expect(within(blockersList).getByText("missing-blocker-id")).toBeInTheDocument();
    expect(within(blockersList).getByText("Unavailable")).toBeInTheDocument();

    // Existing management cards stay preserved inside Details
    expect(within(details as HTMLElement).getByRole("button", { name: "Add subtask" })).toBeInTheDocument();
    expect(within(details as HTMLElement).getByRole("heading", { name: "Blockers" })).toBeInTheDocument();

    // Clicking a subtask link navigates to that subtask cleanly
    const user = userEvent.setup();
    await user.click(runningLink);
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Implement signup form" })).toBeInTheDocument(),
    );
  });

  it("shows Blocked by · All resolved when all blockers are closed", async () => {
    const doneBlocker = makeTask("task-2", 2, "Finished prerequisite", { status: "done" });
    const current = makeTask("task-10", 10, "Ship onboarding", { blocked_by: [doneBlocker.id] });
    await openTask(current, {
      "tasks.list": () => ({ tasks: [current, doneBlocker] }),
    });
    const region = await screen.findByRole("region", { name: "Related tasks" });
    const blockersList = within(region).getByRole("list", { name: "Blocked by · All resolved" });
    const link = within(blockersList).getByRole("link", { name: /#2 Finished prerequisite/ });
    expect(link).toHaveAttribute("data-done", "true");
    expect(link.querySelector('.dot[data-tone="done"]')).not.toBeNull();
  });

  it("renders the Unblocks list on an open task", async () => {
    const blocker = makeTask("task-2", 2, "Fix CI", { status: "in_progress", assignee_agent_id: ADA.id });
    const dependent = makeTask("task-10", 10, "Ship onboarding", {
      status: "blocked",
      assignee_agent_id: BO.id,
      blocked_by: [blocker.id],
    });
    await openTask(blocker, {
      "tasks.list": () => ({ tasks: [blocker, dependent] }),
    });
    const region = await screen.findByRole("region", { name: "Related tasks" });
    const unblocksList = within(region).getByRole("list", { name: "Unblocks 1 task" });
    const link = within(unblocksList).getByRole("link", { name: /#10 Ship onboarding/ });
    expect(link).toHaveAttribute("href", "/tasks/task-10");
    expect(link).toHaveTextContent("Bo");
  });

  it("omits the Unblocks list once the task is done, even if a dependent is still open", async () => {
    const doneBlocker = makeTask("task-2", 2, "Fix CI", { status: "done", assignee_agent_id: ADA.id });
    const openDependent = makeTask("task-10", 10, "Ship onboarding", {
      status: "todo",
      assignee_agent_id: BO.id,
      blocked_by: [doneBlocker.id],
    });
    await openTask(doneBlocker, {
      "tasks.list": () => ({ tasks: [doneBlocker, openDependent] }),
    });
    await screen.findByRole("heading", { level: 1, name: "Fix CI" });
    expect(screen.queryByRole("region", { name: "Related tasks" })).toBeNull();
  });
});
