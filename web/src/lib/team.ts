import type { Agent, Budget, CostSummaryRow, Run, Task } from "../api/types";
import { agoWords, countWord, shortDuration, type AgentLine } from "./agentsState";
import { formatDuration } from "./format";
import type { StateTone } from "./tasks";
import { formatMoneyE7, sumE7 } from "./money";

/**
 * The Team screen and one agent's page (plan/07 §3): the org tree as an outline, the sentence
 * that titles it, what an agent has spent against its budget. Pure, so every rule has a test.
 */

// ---- The outline ------------------------------------------------------------

export interface TeamRow {
  agent: Agent;
  /** 0 for the top of the org, 1 for its reports, and so on. */
  depth: number;
  /** The agent it reports to, when that agent is in the company. */
  manager: Agent | null;
  /** The agents that report to this one, in outline order. */
  reports: Agent[];
}

/**
 * The org tree flattened in outline order: a manager, then each of its reports below it. At each
 * level the older agent comes first (then by name), so the order does not change while agents
 * work. An agent whose manager is missing, or whose chain of managers loops back on itself,
 * is shown at the top rather than lost. Agents that work on their own are not in it.
 */
const order = (a: Agent, b: Agent) =>
  a.created_at - b.created_at || a.name.localeCompare(b.name) || a.id.localeCompare(b.id);

/** Agents that work on their own (plan/14): outside the tree, in a group after it, oldest first. */
export function onTheirOwn(agents: readonly Agent[]): Agent[] {
  return agents.filter((a) => a.independent).sort(order);
}

export function teamRows(all: readonly Agent[]): TeamRow[] {
  const agents = all.filter((a) => !a.independent);
  const byId = new Map(agents.map((a) => [a.id, a]));
  const childrenOf = new Map<string, Agent[]>();
  const roots: Agent[] = [];
  for (const agent of [...agents].sort(order)) {
    const manager = agent.reports_to && agent.reports_to !== agent.id ? byId.get(agent.reports_to) : undefined;
    if (manager) {
      const list = childrenOf.get(manager.id);
      if (list) list.push(agent);
      else childrenOf.set(manager.id, [agent]);
    } else {
      roots.push(agent);
    }
  }

  const rows: TeamRow[] = [];
  const seen = new Set<string>();
  const visit = (agent: Agent, depth: number) => {
    if (seen.has(agent.id)) return;
    seen.add(agent.id);
    const reports = childrenOf.get(agent.id) ?? [];
    rows.push({
      agent,
      depth,
      manager: agent.reports_to ? (byId.get(agent.reports_to) ?? null) : null,
      reports,
    });
    for (const child of reports) visit(child, depth + 1);
  };
  for (const root of roots) visit(root, 0);
  // A loop (A reports to B, B to A) has no root: show what was not reached, at the top.
  for (const agent of [...agents].sort(order)) visit(agent, 0);
  return rows;
}

/** "Leads Bo and Cy.", "Leads Bo, Cy and Dee.", "Leads Bo, Cy and 3 more.". */
export function leadsWords(reports: readonly Pick<Agent, "name">[]): string | null {
  const names = reports.map((r) => r.name);
  if (names.length === 0) return null;
  if (names.length === 1) return `Leads ${names[0]}.`;
  if (names.length === 2) return `Leads ${names[0]} and ${names[1]}.`;
  if (names.length === 3) return `Leads ${names[0]}, ${names[1]} and ${names[2]}.`;
  return `Leads ${names[0]}, ${names[1]} and ${names.length - 2} more.`;
}

/**
 * A row's second line: the role, then who it reports to and who it leads, as sentences ("Engineer.
 * Leads Bo and Cy."). With nothing after it the role stands alone, as written.
 */
export function roleWords(title: string, ...more: (string | null)[]): string {
  const role = title.trim() || "Agent";
  const rest = more.filter(Boolean);
  if (rest.length === 0) return role;
  return [/[.!?]$/.test(role) ? role : `${role}.`, ...rest].join(" ");
}

/** "Reports to Ada", or "Reports to you" for the top of the org. */
export function reportsToWords(manager: Pick<Agent, "name"> | null): string {
  return manager ? `Reports to ${manager.name}` : "Reports to you";
}

// ---- The sentence that titles the screen ---------------------------------------

export interface TeamSentence {
  /** The title in three parts: `underlined` is the count that needs the owner (amber). */
  before: string;
  underlined: string;
  after: string;
  sub: string;
}

function cap(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

export interface TeamCounts {
  total: number;
  /** Agents held, waiting on the owner, or with a tool that is not connected (amber). */
  needsYou: number;
  working: number;
  paused: number;
}

/** Counts from each agent's own line, so the title and the rows say the same thing. */
export function teamCounts(rows: readonly { agent: Pick<Agent, "status">; line: Pick<AgentLine, "needsYou" | "ring"> }[]): TeamCounts {
  return {
    total: rows.length,
    needsYou: rows.filter((r) => r.line.needsYou).length,
    working: rows.filter((r) => r.line.ring === "working").length,
    paused: rows.filter((r) => r.agent.status === "paused").length,
  };
}

/**
 * The title says the state of the team; counts are words up to twelve, then digits. What needs
 * the owner comes first, then who is at work, then quiet.
 */
export function teamSentence(c: TeamCounts): TeamSentence {
  const agents = (n: number) => `${countWord(n)} ${n === 1 ? "agent" : "agents"}`;
  if (c.total === 0) {
    return {
      before: "No agents yet.",
      underlined: "",
      after: "",
      sub: "Add one, give it a role, and it picks up tasks.",
    };
  }
  const inAll = `${cap(agents(c.total))} in all`;
  const paused = c.paused > 0 ? `${countWord(c.paused)} paused` : null;
  const join = (...bits: (string | null)[]) => bits.filter(Boolean).join(", ");
  if (c.needsYou > 0) {
    const others = join(inAll, c.working > 0 ? `${countWord(c.working)} working` : null, paused);
    return {
      before: "",
      underlined: cap(agents(c.needsYou)),
      after: c.needsYou === 1 ? " needs you." : " need you.",
      sub: `${others}.`,
    };
  }
  if (c.working > 0) {
    return {
      before: `${cap(agents(c.working))} ${c.working === 1 ? "is" : "are"} at work.`,
      underlined: "",
      after: "",
      sub: `${join(inAll, paused)}. No agent needs you.`,
    };
  }
  return {
    before: `${cap(agents(c.total))} ${c.total === 1 ? "is" : "are"} quiet.`,
    underlined: "",
    after: "",
    sub: paused
      ? `Nobody is working, ${paused}. Each reports to you, directly or through its manager.`
      : "Nobody is working and no agent needs you.",
  };
}

// ---- Spend against a budget -----------------------------------------------------

/** This month's counted spend (priced plus estimated) of each agent, by ID. */
export function spentByAgent(rows: readonly CostSummaryRow[]): Map<string, number> {
  const byAgent = new Map<string, number[]>();
  for (const row of rows) {
    if (!row.agent_id) continue;
    const list = byAgent.get(row.agent_id) ?? [];
    list.push(row.cost_e7, row.estimated_cost_e7);
    byAgent.set(row.agent_id, list);
  }
  return new Map([...byAgent].map(([id, parts]) => [id, sumE7(parts)]));
}

/** The agent's own monthly budget, when it has one. */
export function agentBudget(agentId: string, budgets: readonly Budget[]): Budget | null {
  return budgets.find((b) => b.scope === "agent" && b.agent_id === agentId) ?? null;
}

/**
 * "$12.40 of $50.00", "$12.40 this month", or null when nothing was spent and no budget is set.
 * Money is exact (`formatMoneyE7`); an unknown price is never turned into $0 here (the spend is
 * only what the server counted).
 */
export function spendWords(spentE7: number | undefined, budget: Budget | null): string | null {
  const spent = spentE7 ?? 0;
  if (budget) return `${formatMoneyE7(spent)} of ${formatMoneyE7(budget.limit_e7)}`;
  return spent > 0 ? `${formatMoneyE7(spent)} this month` : null;
}

// ---- One agent's recent runs ---------------------------------------------------

export interface RunState {
  text: string;
  tone: StateTone;
  /** A failed run the owner has opened: plain words with an alert icon. */
  alert?: boolean;
}

/**
 * A run's state in words, as a task's row says it: running with how long, a failure (amber while
 * the owner has not opened it; a computer without the seen mark has none), how long ago it finished. An agent held at the moment is said by
 * its own line, not here.
 */
export function runStateWords(run: Run, now: number, seenMark = true): RunState {
  const ago = (run.finished_at ?? run.updated_at) ? agoWords(run.finished_at ?? run.updated_at, now) : "";
  switch (run.status) {
    case "running": {
      const since = shortDuration(run.started_at ?? run.created_at, now);
      return { text: `Running, ${since === "Just started" ? "just started" : since}`, tone: "alive" };
    }
    case "queued":
      return { text: "Starting", tone: "plain" };
    case "failed":
      return seenMark && run.seen_at == null
        ? { text: "Failed", tone: "you" }
        : { text: `Failed ${ago}`, tone: "plain", alert: true };
    case "timed_out":
      return { text: `Timed out ${ago}`, tone: "plain", alert: true };
    case "cancelled":
      return { text: `Stopped ${ago}`, tone: "plain" };
    case "succeeded":
      return { text: `Finished ${ago}`, tone: "plain" };
  }
}

/** How long a run took, for a row's second line; nothing when it took under a second. */
export function runDurationWords(run: Pick<Run, "started_at" | "finished_at">, now: number): string {
  if (!run.started_at) return "";
  const end = run.finished_at ?? now;
  return end - run.started_at < 1000 ? "" : formatDuration(run.started_at, run.finished_at, now);
}

/** The memory trust setting in words. */
export function trustWords(trust: Agent["trust"]): { main: string; note: string } {
  return trust === "trusted"
    ? { main: "Writes pages directly", note: "trusted" }
    : { main: "Pages wait for your review", note: "low trust" };
}

// ---- The archive (`plan/12`) ------------------------------------------------------

/** How long an archived agent is kept before it is deleted for good (the server's sweep). */
export const ARCHIVE_KEEP_MS = 30 * 24 * 60 * 60 * 1000;

/** The day an agent archived at `archivedAt` is deleted for good: "6 Jan". */
export function archivedDeletedOn(archivedAt: number): string {
  return new Date(archivedAt + ARCHIVE_KEEP_MS).toLocaleDateString("en-GB", {
    day: "numeric",
    month: "short",
  });
}

function namesWords(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/**
 * The confirmation before archiving, saying exactly what will happen: "Archive Bo? Bo stops
 * working. Its 3 open tasks become unassigned and Ada now manages Cy. Bo is deleted for good on
 * 6 Jan; until then you can restore it."
 */
export function archiveQuestion(
  agent: Pick<Agent, "name">,
  what: { openTasks: number; manager: Pick<Agent, "name"> | null; reports: readonly Pick<Agent, "name">[] },
  now: number,
): { title: string; body: string } {
  const changes: string[] = [];
  if (what.openTasks === 1) changes.push("Its open task becomes unassigned");
  else if (what.openTasks > 1) changes.push(`Its ${what.openTasks} open tasks become unassigned`);
  if (what.reports.length > 0) {
    const who = namesWords(what.reports.map((r) => r.name));
    if (what.manager) changes.push(`${what.manager.name} now manages ${who}`);
    else changes.push(`${who} now ${what.reports.length === 1 ? "reports" : "report"} to you`);
  }
  const first = changes.length > 0 ? ` ${changes.join(" and ")}.` : "";
  return {
    title: `Archive ${agent.name}?`,
    body: `${agent.name} stops working.${first} ${agent.name} is deleted for good on ${archivedDeletedOn(now)}; until then you can restore it.`,
  };
}

/** An agent's name as a record says it: "Bo, deleted" once it is deleted for good. */
export function agentDisplayName(agent: Pick<Agent, "name" | "deleted_at">): string {
  return agent.deleted_at != null ? `${agent.name}, deleted` : agent.name;
}

/**
 * Every agent a past record may name: the team, the archive, and deleted agents as "Bo, deleted".
 * `undefined` until the team itself is known.
 */
export function knownAgents(
  live: readonly Agent[] | undefined,
  archived: readonly Agent[] | undefined,
  deleted: readonly Agent[] | undefined,
): Agent[] | undefined {
  if (!live) return undefined;
  return [
    ...live,
    ...(archived ?? []),
    ...(deleted ?? []).map((agent) => ({ ...agent, name: agentDisplayName(agent) })),
  ];
}

/** The confirmation before deleting an archived agent at once. */
export function deleteQuestion(agent: Pick<Agent, "name">): { title: string; body: string } {
  return {
    title: `Delete ${agent.name} for good?`,
    body: "Its settings, instructions and own files are removed now. Past runs and costs keep its name.",
  };
}

// ---- The introduction -------------------------------------------------------

/**
 * Whether the agent's page may say the agent is reading memory and writing its instructions
 * (`plan/13`): only while it has none, it is active, not archived or deleted and nothing holds it
 * (`held`: its tool is not connected, or a hold stops its runs), its introduction task is open and
 * a run of it for that task is queued or running. Read from the page's own queries, so a reload
 * says the same. The introduction task is the one `agents.create {introduce}` made in the same
 * transaction as the agent, so it is assigned to it, by the owner, with the agent's `created_at`
 * (`create_agent_with_introduction`).
 */
export function introductionUnderway(
  agent: Agent,
  tasks: readonly Task[],
  runs: readonly Run[],
  held: boolean,
): boolean {
  if (held || agent.status !== "active") return false;
  const intro = openIntroduction(agent, tasks);
  if (!intro) return false;
  return runs.some(
    (r) => r.agent_id === agent.id && r.task_id === intro.id && (r.status === "queued" || r.status === "running"),
  );
}

/** The agent's introduction task while it is still to do, for an agent with no instructions. */
function openIntroduction(agent: Agent, tasks: readonly Task[]): Task | null {
  // A first draft another agent wrote (a hire, `plan/21`) does not end the introduction.
  const draft = agent.instructions_author?.startsWith("agent:") && agent.instructions_author !== `agent:${agent.id}`;
  if ((agent.instructions && !draft) || agent.archived_at != null || agent.deleted_at != null) return null;
  const intro = tasks.find(
    (t) => t.assignee_agent_id === agent.id && t.created_by === "user" && t.created_at === agent.created_at,
  );
  return intro && intro.status !== "done" && intro.status !== "cancelled" ? intro : null;
}

/**
 * Whether Resume starts the agent's introduction (`plan/16` §4): it was made paused ("Wait
 * before its first run"), is still paused, and its introduction task is open and has never had a
 * run. Read from the page's own queries, as `introductionUnderway` is.
 */
export function introductionWaits(agent: Agent, tasks: readonly Task[], runs: readonly Run[]): boolean {
  if (agent.status !== "paused") return false;
  const intro = openIntroduction(agent, tasks);
  return intro !== null && !runs.some((r) => r.agent_id === agent.id && r.task_id === intro.id);
}
