import { describe, expect, it } from "vitest";
import type { Agent, Approval, Run, Task, Team } from "../api/types";
import { buildTaskRelations } from "./taskRelations";

const NOW = 1_700_000_000_000;
const MIN = 60_000;

function makeAgent(id: string, name: string, extra: Partial<Agent> = {}): Agent {
  return {
    id,
    name,
    title: "Engineer",
    reports_to: null,
    adapter: "claude_code",
    adapter_config: {},
    status: "active",
    trust: "trusted",
    heartbeat_interval_s: null,
    instructions: "",
    created_at: 1,
    updated_at: 1,
    ...extra,
  };
}

function makeTask(id: string, number: number, title: string, extra: Partial<Task> = {}): Task {
  return {
    id,
    number,
    title,
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: null,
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
    ...extra,
  };
}

function makeApproval(taskId: string, agentId: string): Approval {
  return {
    id: `ap-${taskId}`,
    kind: "risky_step",
    title: "Run migration",
    details: "",
    agent_id: agentId,
    run_id: "run-1",
    task_id: taskId,
    blocked_task: true,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: NOW - 2 * MIN,
    updated_at: NOW - 2 * MIN,
  };
}

const ADA = makeAgent("a-ada", "Ada");
const BO = makeAgent("a-bo", "Bo");
const HELD = makeAgent("a-held", "Cy", {
  budget_blocked: true,
  holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }],
});
const DESIGN: Team = { id: "t-design", name: "Design", created_at: 1, updated_at: 1 };

describe("buildTaskRelations", () => {
  it("omits the section when a task has no parent, no subtasks, and no blockers", () => {
    const task = makeTask("t-1", 1, "Standalone");
    const result = buildTaskRelations({
      task,
      parentTask: null,
      subtasks: [],
      tasksById: new Map([[task.id, task]]),
      agentsById: new Map([[ADA.id, ADA]]),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(result.hasRelations).toBe(false);
    expect(result.parent).toBeNull();
    expect(result.subtasks).toEqual([]);
    expect(result.blockers).toEqual([]);
  });

  it("summarizes open and done subtasks with strict state semantics and order", () => {
    const mainTask = makeTask("t-10", 10, "Ship auth");
    const doneChild = makeTask("t-11", 11, "Write schema", {
      parent_task_id: mainTask.id,
      status: "done",
      assignee_agent_id: ADA.id,
    });
    const runningChild = makeTask("t-12", 12, "Implement middleware", {
      parent_task_id: mainTask.id,
      status: "in_progress",
      assignee_agent_id: BO.id,
    });
    const waitingChild = makeTask("t-13", 13, "Deploy migration", {
      parent_task_id: mainTask.id,
      status: "blocked",
      assignee_agent_id: ADA.id,
    });
    const heldChild = makeTask("t-14", 14, "Verify budgets", {
      parent_task_id: mainTask.id,
      status: "todo",
      assignee_agent_id: HELD.id,
    });
    const teamChild = makeTask("t-15", 15, "Design login screen", {
      parent_task_id: mainTask.id,
      status: "todo",
      assignee_team_id: DESIGN.id,
    });
    const cancelledChild = makeTask("t-16", 16, "Old spike", {
      parent_task_id: mainTask.id,
      status: "cancelled",
    });

    const subtasks = [doneChild, runningChild, waitingChild, heldChild, teamChild, cancelledChild];
    const result = buildTaskRelations({
      task: mainTask,
      parentTask: null,
      subtasks,
      tasksById: new Map([mainTask, ...subtasks].map((t) => [t.id, t])),
      agentsById: new Map([ADA, BO, HELD].map((a) => [a.id, a])),
      teamsById: new Map([[DESIGN.id, DESIGN]]),
      runs: [makeRun("r-1", runningChild.id, BO.id, "running")],
      approvals: [makeApproval(waitingChild.id, ADA.id)],
      unseenFailed: [],
      teamTasks: [{ task: teamChild, team: DESIGN }],
      now: NOW,
    });

    expect(result.hasRelations).toBe(true);
    expect(result.subtasksSummary).toBe("Subtasks · 1 of 6 done");
    // Waiting on owner (you) first, then actively running (alive), then done/cancelled.
    expect(result.subtasks.map((r) => [r.number, r.tone, r.owner])).toEqual([
      [13, "you", "Ada"],
      [14, "you", "Cy"],
      [15, "you", "Design"],
      [12, "alive", "Bo"],
      [11, "done", "Ada"],
      [16, "done", null],
    ]);
    expect(result.subtasks[0]!.statusText).toBe("Waiting on you");
    expect(result.subtasks[1]!.statusText).toBe("Held, budget used up");
    expect(result.subtasks[2]!.statusText).toBe("Pick an agent");
    expect(result.subtasks[3]!.statusText).toMatch(/^Running/);
    expect(result.subtasks[4]!.done).toBe(true);
    expect(result.subtasks[5]!.statusText).toBe("Cancelled");
  });

  it("reports open-only subtasks summary and all-closed summary accurately", () => {
    const parent = makeTask("t-1", 1, "Epic");
    const openSub = makeTask("t-2", 2, "Step 1", { parent_task_id: parent.id, status: "todo" });
    const cancelledSub = makeTask("t-3", 3, "Dropped", { parent_task_id: parent.id, status: "cancelled" });

    const openOnly = buildTaskRelations({
      task: parent,
      parentTask: null,
      subtasks: [openSub],
      tasksById: new Map([[parent.id, parent], [openSub.id, openSub]]),
      agentsById: new Map(),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(openOnly.subtasksSummary).toBe("Subtasks · 1 open");

    const allCancelled = buildTaskRelations({
      task: parent,
      parentTask: null,
      subtasks: [cancelledSub],
      tasksById: new Map([[parent.id, parent], [cancelledSub.id, cancelledSub]]),
      agentsById: new Map(),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(allCancelled.subtasksSummary).toBe("Subtasks · All closed");
  });

  it("handles parent, open/resolved blockers, unseen vs seen failures, and missing blocker IDs", () => {
    const parent = makeTask("t-1", 1, "Release 1.0", { status: "in_progress", assignee_agent_id: ADA.id });
    const unseenBlocker = makeTask("t-2", 2, "Fix CI", { status: "in_progress", assignee_agent_id: BO.id });
    const seenFailedBlocker = makeTask("t-3", 3, "Lint docs", { status: "todo", assignee_agent_id: ADA.id });
    const resolvedBlocker = makeTask("t-4", 4, "Tag release", { status: "done", assignee_agent_id: ADA.id });
    const task = makeTask("t-5", 5, "Publish notes", {
      parent_task_id: parent.id,
      blocked_by: [resolvedBlocker.id, "missing-99", unseenBlocker.id, seenFailedBlocker.id, unseenBlocker.id],
    });

    const result = buildTaskRelations({
      task,
      parentTask: parent,
      subtasks: [],
      tasksById: new Map([parent, unseenBlocker, seenFailedBlocker, resolvedBlocker, task].map((t) => [t.id, t])),
      agentsById: new Map([ADA, BO].map((a) => [a.id, a])),
      teamsById: new Map(),
      runs: [
        makeRun("r-seen", seenFailedBlocker.id, ADA.id, "failed", { seen_at: NOW - MIN }),
        makeRun("r-unseen", unseenBlocker.id, BO.id, "failed", { seen_at: null }),
      ],
      approvals: [],
      unseenFailed: [makeRun("r-unseen", unseenBlocker.id, BO.id, "failed", { seen_at: null })],
      teamTasks: [],
      now: NOW,
    });

    expect(result.parent?.href).toBe("/tasks/t-1");
    expect(result.parent?.number).toBe(1);
    expect(result.parent?.owner).toBe("Ada");
    expect(result.blockersSummary).toBe("Blocked by · 3 open");
    expect(result.blockers).toHaveLength(4); // deduplicated
    expect(result.blockers[0]).toMatchObject({ id: unseenBlocker.id, tone: "you", statusText: "Failed", alert: false });
    expect(result.blockers[1]).toMatchObject({ id: "missing-99", href: null, missing: true, tone: "plain", statusText: "Unavailable" });
    expect(result.blockers[2]).toMatchObject({ id: seenFailedBlocker.id, tone: "plain", alert: true, statusText: "Last run failed" });
    expect(result.blockers[3]).toMatchObject({ id: resolvedBlocker.id, tone: "done", done: true });

    const allResolved = buildTaskRelations({
      task: makeTask("t-6", 6, "Done blockers", { blocked_by: [resolvedBlocker.id] }),
      parentTask: null,
      subtasks: [],
      tasksById: new Map([[resolvedBlocker.id, resolvedBlocker]]),
      agentsById: new Map([[ADA.id, ADA]]),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(allResolved.blockersSummary).toBe("Blocked by · All resolved");
  });

  it("lists the open tasks this task unblocks, and omits resolved dependents", () => {
    const blocker = makeTask("t-1", 1, "Fix CI", { status: "in_progress", assignee_agent_id: ADA.id });
    const waitingOpen = makeTask("t-2", 2, "Publish notes", {
      status: "blocked",
      assignee_agent_id: BO.id,
      blocked_by: [blocker.id],
    });
    const waitingResolved = makeTask("t-3", 3, "Tag release", {
      status: "todo",
      assignee_agent_id: ADA.id,
      blocked_by: [blocker.id],
    });
    const otherBlocker = makeTask("t-4", 4, "Write schema", { status: "todo", assignee_agent_id: ADA.id });
    const waitingBoth = makeTask("t-5", 5, "Ship", {
      status: "blocked",
      blocked_by: [blocker.id, otherBlocker.id],
    });

    const result = buildTaskRelations({
      task: blocker,
      parentTask: null,
      subtasks: [],
      unblockees: [waitingOpen, waitingResolved, waitingBoth],
      tasksById: new Map(
        [blocker, waitingOpen, waitingResolved, otherBlocker, waitingBoth].map((t) => [t.id, t]),
      ),
      agentsById: new Map([ADA, BO].map((a) => [a.id, a])),
      teamsById: new Map(),
      runs: [],
      approvals: [makeApproval(waitingOpen.id, BO.id)],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });

    // All three name the open blocker and still wait on it.
    expect(result.unblocksSummary).toBe("Unblocks 3 tasks");
    // Waiting on the owner first (a pending approval), then plain open.
    expect(result.unblocks.map((r) => [r.number, r.tone])).toEqual([
      [2, "you"],
      [3, "plain"],
      [5, "plain"],
    ]);

    // A done or cancelled blocker unblocks nothing even when a dependent is still open.
    const doneBlocker = makeTask("t-6", 6, "Old blocker", { status: "done" });
    const cancelledBlocker = makeTask("t-8", 8, "Dropped blocker", { status: "cancelled" });
    const openDependent = makeTask("t-7", 7, "Still open", {
      status: "todo",
      blocked_by: [doneBlocker.id, cancelledBlocker.id],
    });
    const resolvedDependent = makeTask("t-9", 9, "Resolved", {
      status: "done",
      blocked_by: [doneBlocker.id],
    });
    const afterDone = buildTaskRelations({
      task: doneBlocker,
      parentTask: null,
      subtasks: [],
      unblockees: [openDependent, resolvedDependent],
      tasksById: new Map(
        [doneBlocker, cancelledBlocker, openDependent, resolvedDependent].map((t) => [t.id, t]),
      ),
      agentsById: new Map(),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(afterDone.hasRelations).toBe(false);
    expect(afterDone.unblocks).toEqual([]);

    const afterCancelled = buildTaskRelations({
      task: cancelledBlocker,
      parentTask: null,
      subtasks: [],
      unblockees: [openDependent],
      tasksById: new Map([cancelledBlocker, openDependent].map((t) => [t.id, t])),
      agentsById: new Map(),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(afterCancelled.hasRelations).toBe(false);
    expect(afterCancelled.unblocks).toEqual([]);
  });

  it("shows one unblocked task with the singular summary and deduplicates unblockees", () => {
    const blocker = makeTask("t-1", 1, "Fix CI", { status: "in_progress" });
    const dependent = makeTask("t-2", 2, "Publish notes", { blocked_by: [blocker.id] });
    const result = buildTaskRelations({
      task: blocker,
      parentTask: null,
      subtasks: [],
      unblockees: [dependent, dependent],
      tasksById: new Map([[blocker.id, blocker], [dependent.id, dependent]]),
      agentsById: new Map(),
      teamsById: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });
    expect(result.unblocksSummary).toBe("Unblocks 1 task");
    expect(result.unblocks).toHaveLength(1);
    expect(result.hasRelations).toBe(true);
  });
});
