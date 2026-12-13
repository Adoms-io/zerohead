import type { Agent, Approval, Run, Task, TaskId, Team } from "../api/types";
import { isOpenTask, latestRunsByTask, taskState, waitingTaskIds } from "./tasks";

/**
 * Quiet hairline relations (parent, subtasks, blockers) for one task's page.
 * Pure, so state semantics and counts are tested directly.
 */

export type RelationTone = "alive" | "you" | "done" | "plain";

export interface TaskRelationRow {
  id: TaskId;
  number: number | null;
  title: string;
  href: string | null;
  owner: string | null;
  statusText: string;
  tone: RelationTone;
  alert: boolean;
  done: boolean;
  missing?: boolean;
}

export interface TaskRelationsModel {
  hasRelations: boolean;
  parent: TaskRelationRow | null;
  subtasks: TaskRelationRow[];
  subtasksSummary: string | null;
  blockers: TaskRelationRow[];
  blockersSummary: string | null;
  /** Tasks that wait on this one (it lists them: what unblocks when this task closes). */
  unblocks: TaskRelationRow[];
  unblocksSummary: string | null;
}

export interface TaskRelationsInput {
  task: Pick<Task, "id" | "status" | "blocked_by">;
  parentTask: Task | null;
  subtasks: readonly Task[];
  /** The tasks that name this task in their `blocked_by`, closed ones included. */
  unblockees?: readonly Task[];
  tasksById: ReadonlyMap<TaskId, Task>;
  agentsById: ReadonlyMap<string, Agent>;
  teamsById: ReadonlyMap<string, Team>;
  runs: readonly Run[];
  approvals: readonly Approval[];
  unseenFailed: readonly Run[];
  teamTasks: readonly { task: Task; team: Team }[];
  now: number;
}

function relationRank(row: Pick<TaskRelationRow, "tone" | "done">): number {
  if (row.tone === "you") return 0;
  if (row.tone === "alive") return 1;
  if (!row.done) return 2;
  return 3;
}

export function buildTaskRelations(input: TaskRelationsInput): TaskRelationsModel {
  const {
    task,
    parentTask,
    subtasks,
    unblockees = [],
    tasksById,
    agentsById,
    teamsById,
    runs,
    approvals,
    unseenFailed,
    teamTasks,
    now,
  } = input;

  const uniqueBlockerIds = [...new Set(task.blocked_by)];
  // Only an open task can still unblock anything; closed tasks have already finished blocking
  // their dependents, and closed dependents have nothing left to unblock.
  const waitingUnblockees: Task[] = [];
  if (isOpenTask(task)) {
    const seenUnblockees = new Set<TaskId>();
    for (const other of unblockees) {
      if (
        other.id === task.id ||
        seenUnblockees.has(other.id) ||
        !isOpenTask(other) ||
        !other.blocked_by.includes(task.id)
      ) {
        continue;
      }
      seenUnblockees.add(other.id);
      waitingUnblockees.push(other);
    }
  }
  if (
    !parentTask &&
    subtasks.length === 0 &&
    uniqueBlockerIds.length === 0 &&
    waitingUnblockees.length === 0
  ) {
    return {
      hasRelations: false,
      parent: null,
      subtasks: [],
      subtasksSummary: null,
      blockers: [],
      blockersSummary: null,
      unblocks: [],
      unblocksSummary: null,
    };
  }

  const runsByTask = latestRunsByTask(runs);
  const waitingIds = waitingTaskIds({ approvals, unseenFailed, teamTasks });
  const approvalTaskIds = new Set<string>();
  for (const approval of approvals) {
    if (approval.status === "pending" && approval.task_id) approvalTaskIds.add(approval.task_id);
  }
  const unseenFailedTaskIds = new Set<string>();
  for (const run of unseenFailed) {
    if (run.status === "failed" && run.seen_at == null && run.task_id) unseenFailedTaskIds.add(run.task_id);
  }
  const teamWaitingByTask = new Map<string, Team>();
  for (const item of teamTasks) {
    teamWaitingByTask.set(item.task.id, item.team);
  }

  const toRow = (related: Task): TaskRelationRow => {
    const agent = related.assignee_agent_id ? (agentsById.get(related.assignee_agent_id) ?? null) : null;
    const team =
      !agent && related.assignee_team_id
        ? (teamWaitingByTask.get(related.id) ?? teamsById.get(related.assignee_team_id) ?? null)
        : null;
    const owner = agent ? agent.name : team ? team.name : null;
    const taskRuns = runsByTask.get(related.id) ?? [];
    const pickAgent = teamWaitingByTask.has(related.id);
    const state = taskState(related, {
      agent,
      approval: approvalTaskIds.has(related.id),
      failedUnseen: unseenFailedTaskIds.has(related.id),
      runs: taskRuns,
      now,
      pickAgent,
    });
    const done = !isOpenTask(related);
    const tone: RelationTone =
      state.tone === "you" || (waitingIds.has(related.id) && state.tone !== "alive")
        ? "you"
        : state.tone === "alive"
          ? "alive"
          : done
            ? "done"
            : "plain";

    return {
      id: related.id,
      number: related.number,
      title: related.title,
      href: `/tasks/${related.id}`,
      owner,
      statusText: state.text,
      tone,
      alert: Boolean(state.alert),
      done,
    };
  };

  const parent = parentTask ? toRow(parentTask) : null;

  const subtaskRows = subtasks
    .map(toRow)
    .sort((a, b) => relationRank(a) - relationRank(b) || (a.number ?? 0) - (b.number ?? 0));

  let subtasksSummary: string | null = null;
  if (subtasks.length > 0) {
    const doneCount = subtasks.filter((t) => t.status === "done").length;
    const openCount = subtasks.filter(isOpenTask).length;
    if (doneCount > 0) {
      subtasksSummary = `Subtasks · ${doneCount} of ${subtasks.length} done`;
    } else if (openCount > 0) {
      subtasksSummary = `Subtasks · ${openCount} open`;
    } else {
      subtasksSummary = "Subtasks · All closed";
    }
  }

  const blockerRows: TaskRelationRow[] = uniqueBlockerIds
    .map((blockerId, index) => {
      const blocker = tasksById.get(blockerId);
      if (blocker) {
        return { row: toRow(blocker), index };
      }
      return {
        row: {
          id: blockerId,
          number: null,
          title: blockerId,
          href: null,
          owner: null,
          statusText: "Unavailable",
          tone: "plain" as RelationTone,
          alert: false,
          done: false,
          missing: true,
        },
        index,
      };
    })
    .sort((a, b) => relationRank(a.row) - relationRank(b.row) || a.index - b.index)
    .map((entry) => entry.row);

  let blockersSummary: string | null = null;
  if (blockerRows.length > 0) {
    const openBlockers = blockerRows.filter((b) => !b.done).length;
    blockersSummary =
      openBlockers > 0 ? `Blocked by · ${openBlockers} open` : "Blocked by · All resolved";
  }

  const unblockRows: TaskRelationRow[] = waitingUnblockees
    .map(toRow)
    .sort((a, b) => relationRank(a) - relationRank(b) || (a.number ?? 0) - (b.number ?? 0));

  let unblocksSummary: string | null = null;
  if (unblockRows.length > 0) {
    unblocksSummary =
      unblockRows.length === 1 ? "Unblocks 1 task" : `Unblocks ${unblockRows.length} tasks`;
  }

  return {
    hasRelations: true,
    parent,
    subtasks: subtaskRows,
    subtasksSummary,
    blockers: blockerRows,
    blockersSummary,
    unblocks: unblockRows,
    unblocksSummary,
  };
}
