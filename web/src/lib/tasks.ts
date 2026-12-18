import type { Agent, Approval, Run, Task, TaskCostRow, TaskStatus, Team } from "../api/types";
import {
  agoWords,
  countWord,
  heldByCompanyBudget,
  heldByOwnBudget,
  heldByTeamBudget,
  heldBySpendFault,
  shortDuration,
  type FaceRing,
} from "./agentsState";
import { getSubtreeIds } from "./format";
import { formatMoneyE7 } from "./money";

/**
 * The Tasks list and one task's header (plan/07 §3): which tasks wait on the owner, what state
 * each is in, what it has cost, and the sentence that titles the list. Pure, so every rule has a
 * test; the screens only draw what this says.
 */

// ---- Filters -----------------------------------------------------------------

export type TaskFilter = "open" | "waiting" | "finished" | "all";

export const TASK_FILTERS: readonly { key: TaskFilter; label: string }[] = [
  { key: "open", label: "Open" },
  { key: "waiting", label: "Waiting on you" },
  { key: "finished", label: "Finished" },
  { key: "all", label: "All" },
];

/** The filter in the address (`?show=`); anything else is Open. */
export function parseTaskFilter(value: string | null | undefined): TaskFilter {
  return TASK_FILTERS.find((f) => f.key === value)?.key ?? "open";
}

/** Open: not done and not cancelled. */
export function isOpenTask(task: Pick<Task, "status">): boolean {
  return task.status !== "done" && task.status !== "cancelled";
}

/** Closed parents can still have open descendants. Traverse before counting. */
export function taskSubtree(tasks: readonly Task[], rootId: string) {
  const descendants = getSubtreeIds(tasks, rootId, (t) => t.kind === "chat" ? null : t.parent_task_id);
  const openSubtasks = tasks.filter((t) => t.id !== rootId && descendants.has(t.id) && isOpenTask(t));
  return { descendants, openSubtasks, openSubtaskCount: openSubtasks.length };
}

export interface WaitingFacts {
  /** The company's pending approvals (every kind). */
  approvals: readonly Pick<Approval, "task_id" | "status">[];
  /** The failed runs the owner has not opened (`runs.list {unseen_failed}`). Empty on a computer without the seen mark. */
  unseenFailed: readonly Pick<Run, "task_id" | "status" | "seen_at">[];
  /** Tasks given to a team that wait for the owner to pick an agent (plan/22 milestone 3). */
  teamTasks?: readonly { task: Pick<Task, "id"> }[];
}

/**
 * "Waiting on you": what plan/07 §2 counts as needing the owner that belongs to a task. A task
 * waits on the owner when it has a pending approval, or a failed run that the owner has not yet
 * opened (a computer without the seen mark has none of the second kind). A hold on its agent
 * does not count here: it belongs to the agent, and Home shows it.
 */
export function waitingTaskIds(facts: WaitingFacts): Set<string> {
  const ids = new Set<string>();
  for (const approval of facts.approvals) {
    if (approval.status === "pending" && approval.task_id) ids.add(approval.task_id);
  }
  for (const run of facts.unseenFailed) {
    if (run.status === "failed" && run.seen_at == null && run.task_id) ids.add(run.task_id);
  }
  for (const { task } of facts.teamTasks ?? []) ids.add(task.id);
  return ids;
}

export function filterTasks(
  tasks: readonly Task[],
  filter: TaskFilter,
  waiting: ReadonlySet<string>,
): Task[] {
  switch (filter) {
    case "open":
      return tasks.filter(isOpenTask);
    case "waiting":
      return tasks.filter((t) => waiting.has(t.id));
    case "finished":
      return tasks.filter((t) => !isOpenTask(t));
    case "all":
      return [...tasks];
  }
}

export interface ExtraFilters {
  status: TaskStatus | "";
  /** An agent's ID, "__unassigned__", or "". */
  agent: string;
  /** A project's ID, "__none__", or "". */
  project: string;
}

export const UNASSIGNED = "__unassigned__";
export const NO_PROJECT = "__none__";

export function applyExtraFilters(tasks: readonly Task[], extra: ExtraFilters): Task[] {
  return tasks.filter((task) => {
    if (extra.status && task.status !== extra.status) return false;
    if (extra.agent) {
      if (extra.agent === UNASSIGNED ? task.assignee_agent_id !== null : task.assignee_agent_id !== extra.agent) {
        return false;
      }
    }
    if (extra.project) {
      if (extra.project === NO_PROJECT ? task.project_id !== null : task.project_id !== extra.project) {
        return false;
      }
    }
    return true;
  });
}

// ---- State -------------------------------------------------------------------

export type StateTone = "you" | "alive" | "plain";

export interface TaskState {
  /** The state in words. */
  text: string;
  /** Amber for what needs the owner, water for what runs. */
  tone: StateTone;
  /** A failed run the owner has opened: plain words with an alert icon. */
  alert?: boolean;
  /** The ring on the agent's face. */
  ring: FaceRing;
}

export interface TaskStateFacts {
  agent: Agent | null;
  /** The task has a pending approval. */
  approval: boolean;
  /** The task has a failed run the owner has not opened. */
  failedUnseen: boolean;
  /** The task's runs from the company's latest, newest first. */
  runs: readonly Run[];
  now: number;
  /** Given to a team, it waits for the owner to pick an agent (`teamTasksWaiting`). */
  pickAgent?: boolean;
}

/** The newest run of each task among `runs` (the company's latest, newest first). */
export function latestRunsByTask(runs: readonly Run[]): Map<string, Run[]> {
  const byTask = new Map<string, Run[]>();
  for (const run of runs) {
    if (!run.task_id) continue;
    const list = byTask.get(run.task_id);
    if (list) list.push(run);
    else byTask.set(run.task_id, [run]);
  }
  return byTask;
}

/**
 * What a task is doing, in words, first match wins: waiting on the owner (an approval), a failed
 * run not yet opened, a run going, its agent held, then its own status. A task that is done or
 * cancelled says so and nothing else.
 */
export function taskState(task: Task, facts: TaskStateFacts): TaskState {
  const you = (text: string): TaskState => ({ text, tone: "you", ring: "you" });
  const plain = (text: string): TaskState => ({ text, tone: "plain", ring: null });
  if (facts.approval) return you("Waiting on you");
  if (facts.failedUnseen) return you("Failed");
  if (facts.pickAgent && isOpenTask(task)) return you("Pick an agent");
  if (!isOpenTask(task)) {
    return plain(
      task.status === "cancelled" ? "Cancelled" : `Finished ${agoWords(task.updated_at, facts.now)}`,
    );
  }
  const running = facts.runs.find((run) => run.status === "running");
  if (running) {
    const since = shortDuration(running.started_at ?? running.created_at, facts.now);
    return {
      text: `Running, ${since === "Just started" ? "just started" : since}`,
      tone: "alive",
      ring: "working",
    };
  }
  if (facts.runs.some((run) => run.status === "queued")) return plain("Starting");
  const { agent } = facts;
  if (agent) {
    if (heldBySpendFault(agent)) return you("Held until you acknowledge");
    if (heldByCompanyBudget(agent)) return you("Held, company budget used up");
    if (heldByTeamBudget(agent)) return you("Held, team budget used up");
    if (heldByOwnBudget(agent)) return you("Held, budget used up");
  }
  if (facts.runs[0]?.status === "failed") {
    return { text: "Last run failed", tone: "plain", alert: true, ring: null };
  }
  switch (task.status) {
    case "blocked":
      return plain("Blocked");
    case "in_review":
      return plain("In review");
    case "in_progress":
      return plain("In progress");
    case "backlog":
      return plain(task.assignee_agent_id ? "Backlog" : task.assignee_team_id ? "With its team" : "Needs an agent");
    default:
      return plain(task.assignee_agent_id ? "Next up" : task.assignee_team_id ? "With its team" : "Needs an agent");
  }
}

/** Waiting first, then running, then the rest, each newest first. */
export function sortTasks(
  tasks: readonly Task[],
  waiting: ReadonlySet<string>,
  runningIds: ReadonlySet<string>,
): Task[] {
  const rank = (task: Task) => (waiting.has(task.id) ? 0 : runningIds.has(task.id) ? 1 : 2);
  return [...tasks].sort((a, b) => rank(a) - rank(b) || b.updated_at - a.updated_at || b.number - a.number);
}

// ---- Cost --------------------------------------------------------------------

export interface TaskCostWords {
  /** For the list: "$0.38", "$0.38+" (some usage has no price), "No price". */
  short: string;
  /** For the task's page, as a sentence part: "$0.38", and what is missing. */
  long: string;
  /** For a task that is done: the same without "so far". */
  total: string;
}

/**
 * What a task has cost, from `costs.by_task`: the priced spend of its runs. An unknown price is
 * never $0: nothing is said when no usage was reported, and a task whose usage has no price
 * says so.
 */
export function taskCostWords(row: TaskCostRow | undefined): TaskCostWords | null {
  if (!row) return null;
  if (row.cost_e7 === null) {
    return row.unpriced
      ? (() => {
          const long = "The cost is not known: its usage has no price";
          return { short: "No price", long, total: long };
        })()
      : null;
  }
  const money = formatMoneyE7(row.cost_e7);
  return row.unpriced
    ? { short: `${money}+`, long: `${money} so far, and some usage has no price`, total: `${money}, and some usage has no price` }
    : { short: money, long: `${money} so far`, total: money };
}

// ---- The sentence that titles the list --------------------------------------------

export interface TaskCounts {
  total: number;
  open: number;
  waiting: number;
  running: number;
  finishedToday: number;
}

function cap(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export interface TasksSentence {
  /** The title in three parts: `underlined` is the count that needs the owner (amber). */
  before: string;
  underlined: string;
  after: string;
  sub: string;
}

/** The title says the state of the list; counts are words up to twelve, then digits. */
export function tasksSentence(c: TaskCounts): TasksSentence {
  const tasks = (n: number) => `${countWord(n)} ${n === 1 ? "task" : "tasks"}`;
  if (c.total === 0) {
    return {
      before: "No tasks yet.",
      underlined: "",
      after: "",
      sub: "Write one below and give it to an agent.",
    };
  }
  const bits: string[] = [];
  if (c.waiting > 0) bits.push(`${countWord(c.open)} open`);
  if (c.running > 0) bits.push(`${countWord(c.running)} running`);
  if (c.finishedToday > 0) bits.push(`${countWord(c.finishedToday)} finished today`);
  const rest = bits.length > 0 ? `${cap(bits.join(", "))}.` : c.waiting > 0 ? "" : "Nothing waits on you.";
  if (c.waiting > 0) {
    return {
      before: "",
      underlined: cap(tasks(c.waiting)),
      after: c.waiting === 1 ? " waits on you." : " wait on you.",
      sub: rest,
    };
  }
  if (c.open > 0) {
    return {
      before: `${cap(tasks(c.open))} ${c.open === 1 ? "is" : "are"} open.`,
      underlined: "",
      after: "",
      sub: rest,
    };
  }
  return {
    before: "Nothing is open.",
    underlined: "",
    after: "",
    sub:
      c.total === 1
        ? "The one task is finished."
        : `All ${countWord(c.total)} tasks are finished.`,
  };
}

/** Tasks that were finished (status done) today, by this device's day. */
export function finishedTodayCount(tasks: readonly Task[], now: number): number {
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  return tasks.filter((t) => t.status === "done" && t.updated_at >= start.getTime()).length;
}

// ---- Grouped by agent ----------------------------------------------------------

/** One section of the Tasks list: the tasks that wait on the owner, one agent's, or nobody's. */
export type TaskGroup =
  | { kind: "waiting"; tasks: Task[] }
  | { kind: "agent"; agentId: string; tasks: Task[]; team?: Team | null }
  | { kind: "unassigned"; tasks: Task[] };

/**
 * The Tasks list in sections: what waits on the owner first, across agents; then each agent's
 * tasks in the Team order (`agentOrder`; an agent not in it, archived or deleted, after those);
 * then the tasks nobody has. `tasks` is already sorted; each section keeps that order. Empty
 * sections are left out. With `oneSection` (the agent filter is on) nothing is split off.
 * `teamOf` (plan/22) names each agent's team on its section, so the list can head each team's
 * agents with its name; `agentOrder` then lists agents in no team first, then team by team.
 */
export function groupTasks(
  tasks: readonly Task[],
  waiting: ReadonlySet<string>,
  agentOrder: readonly string[],
  oneSection = false,
  teamOf?: ReadonlyMap<string, Team>,
): TaskGroup[] {
  const waits = oneSection ? [] : tasks.filter((t) => waiting.has(t.id));
  const rest = oneSection ? tasks : tasks.filter((t) => !waiting.has(t.id));
  const byAgent = new Map<string, Task[]>();
  const nobody: Task[] = [];
  for (const task of rest) {
    // A team's task the agent above is asked about sits with that agent until it picks.
    const owner = task.assignee_agent_id ?? task.asked_agent_id ?? null;
    if (!owner) nobody.push(task);
    else byAgent.set(owner, [...(byAgent.get(owner) ?? []), task]);
  }
  const order = [
    ...agentOrder.filter((id) => byAgent.has(id)),
    ...[...byAgent.keys()].filter((id) => !agentOrder.includes(id)),
  ];
  const groups: TaskGroup[] = [];
  if (waits.length > 0) groups.push({ kind: "waiting", tasks: waits });
  for (const agentId of order) {
    const team = teamOf?.get(agentId) ?? null;
    groups.push({ kind: "agent", agentId, tasks: byAgent.get(agentId)!, ...(teamOf ? { team } : {}) });
  }
  if (nobody.length > 0) groups.push({ kind: "unassigned", tasks: nobody });
  return groups;
}

/** How many of an agent's tasks its page shows, and how many of those may be done. */
export const AGENT_TASKS_SHOWN = 8;
export const AGENT_DONE_SHOWN = 3;

/**
 * An agent's tasks on its page: the open ones in the list's order (waiting on the owner, then
 * running, then the rest), then a few done most recently; `more` when some are not shown.
 */
export function agentTaskList(
  tasks: readonly Task[],
  waiting: ReadonlySet<string>,
  runningIds: ReadonlySet<string>,
): { shown: Task[]; more: boolean } {
  const open = sortTasks(tasks.filter(isOpenTask), waiting, runningIds);
  const done = tasks.filter((t) => !isOpenTask(t)).sort((a, b) => b.updated_at - a.updated_at);
  const shown = [...open, ...done.slice(0, AGENT_DONE_SHOWN)].slice(0, AGENT_TASKS_SHOWN);
  return { shown, more: shown.length < tasks.length };
}

/** How the Tasks list is drawn: in sections by agent, or all together as one list. */
export type TaskGrouping = "agent" | "flat";
export const TASK_GROUPING_KEY = "zerohead.tasks_grouping";

/** The choice kept on this device; By agent when nothing (or nothing readable) is kept. */
export function readTaskGrouping(): TaskGrouping {
  try {
    return localStorage.getItem(TASK_GROUPING_KEY) === "flat" ? "flat" : "agent";
  } catch {
    return "agent";
  }
}

export function keepTaskGrouping(value: TaskGrouping): void {
  try {
    localStorage.setItem(TASK_GROUPING_KEY, value);
  } catch {
    // A browser that keeps nothing starts By agent next time.
  }
}
