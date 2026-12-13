import type { Agent, Approval, Run, Task, Team } from "../api/types";
import type { AgentLine } from "./agentsState";
import { isOpenTask, latestRunsByTask, taskState, waitingTaskIds } from "./tasks";
import { onTheirOwn } from "./team";
import { teamOutline, teamTasksWaiting } from "./teams";

/**
 * Structured hairline org-delegation flow for the Team screen.
 * Pure, so hierarchy placement, handoff detection, and tone rules are tested directly.
 */

export type TeamView = "outline" | "flow";

export function parseTeamView(value: string | null | undefined): TeamView {
  return value === "flow" ? "flow" : "outline";
}

export type FlowTone = "alive" | "you" | "plain";
export type FlowHandoffKind = "delegation" | "subtask" | "team_handoff";

export interface FlowHandoff {
  task: Task;
  kind: FlowHandoffKind;
  fromLabel: string | null;
  parentNumber: number | null;
  openSubtaskCount: number;
  routingAgentName: string | null;
  detail: string;
  statusText: string;
  tone: FlowTone;
  alert: boolean;
}

export type OrgFlowRow =
  | {
      kind: "team";
      team: Team;
      depth: number;
      members: Agent[];
      underAgent: Agent | null;
      insideTeam: Team | null;
      handoffs: FlowHandoff[];
      waitingCount: number;
      runningCount: number;
    }
  | {
      kind: "agent";
      agent: Agent;
      depth: number;
      manager: Agent | null;
      reports: Agent[];
      team: Team | null;
      line: AgentLine | undefined;
      handoffs: FlowHandoff[];
      waitingCount: number;
      runningCount: number;
    };

export interface IndependentFlowNode {
  agent: Agent;
  line: AgentLine | undefined;
  handoffs: FlowHandoff[];
  waitingCount: number;
  runningCount: number;
}

export interface OrgFlowModel {
  rows: OrgFlowRow[];
  independent: IndependentFlowNode[];
  totalHandoffs: number;
  runningHandoffs: number;
  waitingHandoffs: number;
}

export interface OrgFlowInput {
  agents: readonly Agent[];
  teams: readonly Team[];
  tasks: readonly Task[];
  linesByAgentId: ReadonlyMap<string, AgentLine>;
  runs: readonly Run[];
  approvals: readonly Approval[];
  unseenFailed: readonly Run[];
  teamTasks?: readonly { task: Task; team: Team }[];
  now: number;
}

function handoffRank(item: FlowHandoff): number {
  if (item.tone === "you") return 0;
  if (item.tone === "alive") return 1;
  return 2;
}

function sortHandoffs(items: FlowHandoff[]): FlowHandoff[] {
  return [...items].sort(
    (a, b) =>
      handoffRank(a) - handoffRank(b) ||
      b.task.updated_at - a.task.updated_at ||
      a.task.number - b.task.number,
  );
}

function actorAgentId(actor: Task["created_by"]): string | null {
  return actor.startsWith("agent:") ? actor.slice("agent:".length) : null;
}

export function buildOrgFlow(input: OrgFlowInput): OrgFlowModel {
  const { agents, teams, tasks, linesByAgentId, runs, approvals, unseenFailed, now } = input;

  const outline = teamOutline(agents, teams);
  const independentAgents = onTheirOwn(agents);
  const agentsById = new Map(agents.map((a) => [a.id, a]));
  const teamsById = new Map(teams.map((t) => [t.id, t]));
  const tasksById = new Map(tasks.map((t) => [t.id, t]));

  const resolvedTeamTasks = input.teamTasks ?? teamTasksWaiting(tasks, agents, teams);
  const waitingIds = waitingTaskIds({ approvals, unseenFailed, teamTasks: resolvedTeamTasks });
  const runsByTask = latestRunsByTask(runs);

  const approvalTaskIds = new Set<string>();
  for (const approval of approvals) {
    if (approval.status === "pending" && approval.task_id) approvalTaskIds.add(approval.task_id);
  }
  const unseenFailedTaskIds = new Set<string>();
  for (const run of unseenFailed) {
    if (run.status === "failed" && run.seen_at == null && run.task_id) unseenFailedTaskIds.add(run.task_id);
  }
  const teamWaitingIds = new Set(resolvedTeamTasks.map((w) => w.task.id));

  const openSubtaskCountByParent = new Map<string, number>();
  for (const task of tasks) {
    if (task.parent_task_id && isOpenTask(task) && task.kind !== "chat") {
      openSubtaskCountByParent.set(
        task.parent_task_id,
        (openSubtaskCountByParent.get(task.parent_task_id) ?? 0) + 1,
      );
    }
  }

  const handoffsByAgent = new Map<string, FlowHandoff[]>();
  const handoffsByTeam = new Map<string, FlowHandoff[]>();

  const nameOfAgent = (id: string) => agentsById.get(id)?.name ?? "An agent";

  for (const task of tasks) {
    if (!isOpenTask(task) || task.kind === "chat") continue;

    const parentTask = task.parent_task_id ? (tasksById.get(task.parent_task_id) ?? null) : null;
    const creatorId = actorAgentId(task.created_by);
    const openSubtaskCount = openSubtaskCountByParent.get(task.id) ?? 0;

    // Team handoff (assigned to a team, either routing via a manager or waiting for owner pick).
    if (task.assignee_team_id && teamsById.has(task.assignee_team_id)) {
      const pickAgent = teamWaitingIds.has(task.id);
      const askedAgent =
        !pickAgent && task.asked_agent_id ? (agentsById.get(task.asked_agent_id) ?? null) : null;
      const taskRuns = runsByTask.get(task.id) ?? [];
      const state = taskState(task, {
        agent: askedAgent,
        approval: approvalTaskIds.has(task.id),
        failedUnseen: unseenFailedTaskIds.has(task.id),
        runs: taskRuns,
        now,
        pickAgent,
      });

      let fromLabel: string | null = null;
      if (creatorId) fromLabel = nameOfAgent(creatorId);
      else if (task.created_by === "user") fromLabel = "You";
      else if (parentTask?.assignee_agent_id) fromLabel = nameOfAgent(parentTask.assignee_agent_id);

      const tone: FlowTone =
        state.tone === "you" || (waitingIds.has(task.id) && state.tone !== "alive")
          ? "you"
          : state.tone === "alive"
            ? "alive"
            : "plain";

      const routingAgentName = askedAgent ? askedAgent.name : null;
      const statusText =
        tone === "plain" && !state.alert && routingAgentName
          ? `Routing via ${routingAgentName}`
          : state.text;

      const detailParts: string[] = [];
      if (fromLabel) detailParts.push(`From ${fromLabel}`);
      if (parentTask) detailParts.push(`Subtask of #${parentTask.number}`);
      if (openSubtaskCount > 0) {
        detailParts.push(`${openSubtaskCount} open ${openSubtaskCount === 1 ? "subtask" : "subtasks"}`);
      }
      if (routingAgentName && tone === "alive") {
        detailParts.push(`Routing via ${routingAgentName}`);
      }

      const handoff: FlowHandoff = {
        task,
        kind: "team_handoff",
        fromLabel,
        parentNumber: parentTask ? parentTask.number : null,
        openSubtaskCount,
        routingAgentName,
        detail: detailParts.join(" · "),
        statusText,
        tone,
        alert: Boolean(state.alert),
      };
      const list = handoffsByTeam.get(task.assignee_team_id);
      if (list) list.push(handoff);
      else handoffsByTeam.set(task.assignee_team_id, [handoff]);
      continue;
    }

    // Agent delegation or parent -> child subtask delegation.
    if (!task.assignee_agent_id) continue;
    const assignee = agentsById.get(task.assignee_agent_id);
    if (!assignee) continue;

    const delegatedByOwner = task.created_by === "user";
    const delegatedByOtherAgent = creatorId !== null && creatorId !== assignee.id;
    const hasParent = task.parent_task_id !== null;
    const delegatesSubtasks = openSubtaskCount > 0;

    if (!delegatedByOwner && !delegatedByOtherAgent && !hasParent && !delegatesSubtasks) {
      continue;
    }

    let fromLabel: string | null = null;
    if (delegatedByOtherAgent && creatorId) {
      fromLabel = nameOfAgent(creatorId);
    } else if (parentTask?.assignee_agent_id && parentTask.assignee_agent_id !== assignee.id) {
      fromLabel = nameOfAgent(parentTask.assignee_agent_id);
    } else if (parentTask?.assignee_team_id && teamsById.has(parentTask.assignee_team_id)) {
      fromLabel = teamsById.get(parentTask.assignee_team_id)!.name;
    } else if (delegatedByOwner) {
      fromLabel = "You";
    }

    const taskRuns = runsByTask.get(task.id) ?? [];
    const state = taskState(task, {
      agent: assignee,
      approval: approvalTaskIds.has(task.id),
      failedUnseen: unseenFailedTaskIds.has(task.id),
      runs: taskRuns,
      now,
      pickAgent: false,
    });
    const tone: FlowTone =
      state.tone === "you" || (waitingIds.has(task.id) && state.tone !== "alive")
        ? "you"
        : state.tone === "alive"
          ? "alive"
          : "plain";

    const detailParts: string[] = [];
    if (fromLabel) detailParts.push(`From ${fromLabel}`);
    if (parentTask) detailParts.push(`Subtask of #${parentTask.number}`);
    if (openSubtaskCount > 0) {
      detailParts.push(`${openSubtaskCount} open ${openSubtaskCount === 1 ? "subtask" : "subtasks"}`);
    }

    const handoff: FlowHandoff = {
      task,
      kind: hasParent ? "subtask" : "delegation",
      fromLabel,
      parentNumber: parentTask ? parentTask.number : null,
      openSubtaskCount,
      routingAgentName: null,
      detail: detailParts.join(" · "),
      statusText: state.text,
      tone,
      alert: Boolean(state.alert),
    };
    const list = handoffsByAgent.get(assignee.id);
    if (list) list.push(handoff);
    else handoffsByAgent.set(assignee.id, [handoff]);
  }

  let totalHandoffs = 0;
  let runningHandoffs = 0;
  let waitingHandoffs = 0;

  const countHandoffs = (items: FlowHandoff[]) => {
    const sorted = sortHandoffs(items);
    const waitingCount = sorted.filter((h) => h.tone === "you").length;
    const runningCount = sorted.filter((h) => h.tone === "alive").length;
    totalHandoffs += sorted.length;
    runningHandoffs += runningCount;
    waitingHandoffs += waitingCount;
    return { sorted, waitingCount, runningCount };
  };

  const rows: OrgFlowRow[] = outline.map((row) => {
    if (row.kind === "team") {
      const { sorted, waitingCount, runningCount } = countHandoffs(handoffsByTeam.get(row.team.id) ?? []);
      return {
        ...row,
        handoffs: sorted,
        waitingCount,
        runningCount,
      };
    }
    const { sorted, waitingCount, runningCount } = countHandoffs(handoffsByAgent.get(row.agent.id) ?? []);
    return {
      ...row,
      line: linesByAgentId.get(row.agent.id),
      handoffs: sorted,
      waitingCount,
      runningCount,
    };
  });

  const independent: IndependentFlowNode[] = independentAgents.map((agent) => {
    const { sorted, waitingCount, runningCount } = countHandoffs(handoffsByAgent.get(agent.id) ?? []);
    return {
      agent,
      line: linesByAgentId.get(agent.id),
      handoffs: sorted,
      waitingCount,
      runningCount,
    };
  });

  return {
    rows,
    independent,
    totalHandoffs,
    runningHandoffs,
    waitingHandoffs,
  };
}

export function flowSummaryParts(
  model: Pick<OrgFlowModel, "totalHandoffs" | "runningHandoffs" | "waitingHandoffs">,
): { plain: string; needsYou: string | null } {
  const parts = [`${model.totalHandoffs} active ${model.totalHandoffs === 1 ? "handoff" : "handoffs"}`];
  if (model.runningHandoffs > 0) parts.push(`${model.runningHandoffs} running`);
  const needsYou = model.waitingHandoffs > 0 ? `${model.waitingHandoffs} needs you` : null;
  return { plain: parts.join(" · "), needsYou };
}
