import { describe, expect, it } from "vitest";
import type { Agent, Approval, Run, Task, Team } from "../api/types";
import type { AgentLine } from "./agentsState";
import { buildOrgFlow, flowSummaryParts, parseTeamView } from "./orgFlow";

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
    created_at: NOW - 20 * MIN,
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

const CORA = makeAgent("a-cora", "Cora", { title: "CTO", created_at: 1 });
const DESIGN: Team = { id: "t-design", name: "Design", parent_agent_id: CORA.id, created_at: 2, updated_at: 2 };
const OPS: Team = { id: "t-ops", name: "Ops", created_at: 3, updated_at: 3 };
const DEE = makeAgent("a-dee", "Dee", { title: "Designer", reports_to: CORA.id, team_id: DESIGN.id, created_at: 4 });
const SOLO = makeAgent("a-solo", "Solo", { title: "Researcher", independent: true, created_at: 5 });

describe("orgFlow", () => {
  it("parses view search param cleanly and defaults to outline", () => {
    expect(parseTeamView(null)).toBe("outline");
    expect(parseTeamView(undefined)).toBe("outline");
    expect(parseTeamView("outline")).toBe("outline");
    expect(parseTeamView("unknown")).toBe("outline");
    expect(parseTeamView("flow")).toBe("flow");
  });

  it("maps owner, manager, parent-child, team routing, and owner-pick handoffs in outline order", () => {
    const parentTask = makeTask("t-10", 10, "Ship onboarding", {
      created_by: "user",
      assignee_agent_id: CORA.id,
      status: "in_progress",
    });
    const subtaskToDee = makeTask("t-11", 11, "Draw empty states", {
      created_by: `agent:${CORA.id}`,
      assignee_agent_id: DEE.id,
      parent_task_id: parentTask.id,
      status: "in_progress",
    });
    const teamRouting = makeTask("t-12", 12, "Audit icons", {
      created_by: `agent:${CORA.id}`,
      assignee_team_id: DESIGN.id,
      asked_agent_id: CORA.id,
      parent_task_id: parentTask.id,
      status: "todo",
    });
    const teamPickOwner = makeTask("t-13", 13, "Rotate staging keys", {
      created_by: "user",
      assignee_team_id: OPS.id,
      status: "todo",
    });
    const soloDelegated = makeTask("t-14", 14, "Read competitor report", {
      created_by: "user",
      assignee_agent_id: SOLO.id,
      status: "todo",
    });
    // Should be ignored: closed task, chat task, and self-created solo task with no subtasks
    const doneTask = makeTask("t-15", 15, "Old task", {
      created_by: "user",
      assignee_agent_id: CORA.id,
      status: "done",
    });
    const chatTask = makeTask("t-16", 16, "Chat thread", {
      created_by: "user",
      assignee_agent_id: CORA.id,
      kind: "chat",
    });
    const selfTask = makeTask("t-17", 17, "Self scratchpad", {
      created_by: `agent:${DEE.id}`,
      assignee_agent_id: DEE.id,
    });

    const linesByAgentId = new Map<string, AgentLine>([
      [CORA.id, { text: "Idle", ring: null, needsYou: false }],
      [DEE.id, { text: "Working on Draw empty states", ring: "working", needsYou: false }],
      [SOLO.id, { text: "Idle", ring: null, needsYou: false }],
    ]);

    const model = buildOrgFlow({
      agents: [CORA, DEE, SOLO],
      teams: [DESIGN, OPS],
      tasks: [parentTask, subtaskToDee, teamRouting, teamPickOwner, soloDelegated, doneTask, chatTask, selfTask],
      linesByAgentId,
      runs: [makeRun("r-1", subtaskToDee.id, DEE.id, "running")],
      approvals: [],
      unseenFailed: [],
      now: NOW,
    });

    // Follows teamOutline order: Cora -> Design -> Dee -> Ops
    expect(model.rows.map((r) => (r.kind === "team" ? `team:${r.team.name}` : `agent:${r.agent.name}`))).toEqual([
      "agent:Cora",
      "team:Design",
      "agent:Dee",
      "team:Ops",
    ]);

    const coraRow = model.rows[0]!;
    expect(coraRow.handoffs).toHaveLength(1);
    expect(coraRow.handoffs[0]).toMatchObject({
      kind: "delegation",
      fromLabel: "You",
      openSubtaskCount: 2,
      detail: "From You · 2 open subtasks",
      tone: "plain",
    });

    const designRow = model.rows[1]!;
    expect(designRow.handoffs).toHaveLength(1);
    expect(designRow.handoffs[0]).toMatchObject({
      kind: "team_handoff",
      fromLabel: "Cora",
      parentNumber: 10,
      routingAgentName: "Cora",
      statusText: "Routing via Cora",
      tone: "plain",
    });

    const deeRow = model.rows[2]!;
    expect(deeRow.handoffs).toHaveLength(1);
    expect(deeRow.handoffs[0]).toMatchObject({
      kind: "subtask",
      fromLabel: "Cora",
      parentNumber: 10,
      detail: "From Cora · Subtask of #10",
      tone: "alive",
    });
    expect(deeRow.runningCount).toBe(1);

    const opsRow = model.rows[3]!;
    expect(opsRow.handoffs).toHaveLength(1);
    expect(opsRow.handoffs[0]).toMatchObject({
      kind: "team_handoff",
      fromLabel: "You",
      statusText: "Pick an agent",
      tone: "you",
    });
    expect(opsRow.waitingCount).toBe(1);

    expect(model.independent).toHaveLength(1);
    expect(model.independent[0]!.handoffs).toHaveLength(1);
    expect(model.independent[0]!.handoffs[0]!.detail).toBe("From You");

    expect(model.totalHandoffs).toBe(5);
    expect(model.runningHandoffs).toBe(1);
    expect(model.waitingHandoffs).toBe(1);
    expect(flowSummaryParts(model)).toEqual({
      plain: "5 active handoffs · 1 running",
      needsYou: "1 needs you",
    });
  });

  it("marks owner-blocked escalations amber and keeps seen failures plain with alert icon", () => {
    const heldAgent = makeAgent("a-held", "Bo", {
      reports_to: CORA.id,
      budget_blocked: true,
      holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }],
      created_at: 2,
    });
    const approvalTask = makeTask("t-1", 1, "Run prod SQL", {
      created_by: "user",
      assignee_agent_id: CORA.id,
    });
    const seenFailedTask = makeTask("t-2", 2, "Build bundle", {
      created_by: "user",
      assignee_agent_id: CORA.id,
    });
    const heldTask = makeTask("t-3", 3, "Analyze spend", {
      created_by: `agent:${CORA.id}`,
      assignee_agent_id: heldAgent.id,
    });
    const pendingApproval: Approval = {
      id: "ap-1",
      kind: "risky_step",
      title: "Run prod SQL",
      details: "",
      agent_id: CORA.id,
      run_id: "r-1",
      task_id: approvalTask.id,
      blocked_task: true,
      status: "pending",
      decided_by: null,
      decided_at: null,
      reason: null,
      created_at: NOW - 2 * MIN,
      updated_at: NOW - 2 * MIN,
    };

    const model = buildOrgFlow({
      agents: [CORA, heldAgent],
      teams: [],
      tasks: [approvalTask, seenFailedTask, heldTask],
      linesByAgentId: new Map(),
      runs: [makeRun("r-seen", seenFailedTask.id, CORA.id, "failed", { seen_at: NOW - MIN })],
      approvals: [pendingApproval],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });

    const coraHandoffs = model.rows[0]!.handoffs;
    expect(coraHandoffs[0]).toMatchObject({ task: approvalTask, tone: "you", statusText: "Waiting on you" });
    expect(coraHandoffs[1]).toMatchObject({ task: seenFailedTask, tone: "plain", alert: true, statusText: "Last run failed" });

    const heldHandoffs = model.rows[1]!.handoffs;
    expect(heldHandoffs[0]).toMatchObject({ task: heldTask, tone: "you", statusText: "Held, budget used up" });
    expect(model.waitingHandoffs).toBe(2);
  });

  it("produces a quiet state when the team exists but has no active delegations", () => {
    const model = buildOrgFlow({
      agents: [CORA, DEE],
      teams: [DESIGN],
      tasks: [],
      linesByAgentId: new Map(),
      runs: [],
      approvals: [],
      unseenFailed: [],
      teamTasks: [],
      now: NOW,
    });

    expect(model.rows).toHaveLength(3);
    expect(model.totalHandoffs).toBe(0);
    expect(model.runningHandoffs).toBe(0);
    expect(model.waitingHandoffs).toBe(0);
  });
});
