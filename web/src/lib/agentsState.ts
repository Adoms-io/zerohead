import type {
  Agent,
  Approval,
  Budget,
  BudgetsListResult,
  Connector,
  HarnessInfo,
  HarnessWaiting,
  MemoryProposal,
  OpenRouterWaiting,
  Run,
  Trigger,
  SpendFault,
  Task,
  Team,
} from "../api/types";
import { unconnectedTools } from "./harness";
import { needsInstallKey } from "./openrouter";
import { NOTIFICATIONS_SETTINGS_PATH } from "./settings";
import { showsHold } from "./triggers";

/**
 * The agents' state of one company (plan/07 §2). When several apply, the first wins:
 * stopped, needs you, working, quiet. It sets `data-agents-state` on <html> (the page tint in
 * @zerohead/design/tokens.css), the sentence that titles Home, and the sidebar's running line.
 */
export type AgentsState = "stopped" | "needs" | "working" | "quiet";

/** One thing that needs the owner, in the order Home shows them. */
export type NeedItem =
  | { kind: "spend_fault"; key: string; fault: SpendFault }
  | { kind: "company_budget"; key: string; budget: Budget | null }
  /** An agent tool that active agents use is not connected: they start no run until it is. */
  | {
      kind: "tool_not_connected";
      key: string;
      tool: HarnessInfo;
      agents: Agent[];
      /** Wake-ups waiting, by agent ID. */
      runs: Record<string, number>;
    }
  /** Active agents run on OpenRouter with the install's key, and none is set (plan/15). */
  | {
      kind: "openrouter_key_missing";
      key: string;
      agents: Agent[];
      /** Wake-ups waiting, by agent ID. */
      runs: Record<string, number>;
    }
  | { kind: "approval"; key: string; approval: Approval }
  | { kind: "team_task"; key: string; task: Task; team: Team }
  | { kind: "composio_expired"; key: string; connector: Connector }
  | { kind: "trigger_held"; key: string; trigger: Trigger; appName: string }
  /** A team budget is used up: its people are held (plan/22). */
  | { kind: "held_team"; key: string; team: Team; budget: Budget }
  | { kind: "held_agent"; key: string; agent: Agent }
  | { kind: "proposal"; key: string; proposal: MemoryProposal }
  | { kind: "failed_run"; key: string; run: Run };

export interface AgentsStateInput {
  agents: readonly Agent[];
  /** Pending approvals of the company (every kind). */
  approvals: readonly Approval[];
  /** Memory proposals waiting for review. */
  proposals: readonly MemoryProposal[];
  budgets: BudgetsListResult;
  /** `runs.list {unseen_failed: true}`: failed runs the owner has not opened. */
  unseenFailed: readonly Run[];
  /** The company's latest runs (`runs.list`), kept current by the run events. */
  runs: readonly Run[];
  /** The agent tools of the computer; left out on a computer that has none. */
  harnesses?: readonly HarnessInfo[] | undefined;
  /** How many wake-ups wait for each agent whose tool is not connected. */
  harnessWaiting?: readonly HarnessWaiting[] | undefined;
  /** Whether the install has an OpenRouter key; left out on a computer below API level 13. */
  openRouterKeySet?: boolean | undefined;
  /** How many wake-ups wait for each agent that needs the OpenRouter key. */
  openRouterWaiting?: readonly OpenRouterWaiting[] | undefined;
  /** The company's connectors, used to surface expired Composio sign-ins. */
  connectors?: readonly Connector[] | undefined;
  /** The company's Composio triggers (API level 12), for the ones held at their cap. */
  triggers?: readonly Trigger[] | undefined;
  /** Tasks given to a team that wait for the owner to pick an agent (`teamTasksWaiting`, level 21). */
  teamTasks?: readonly { task: Task; team: Team }[] | undefined;
  /** The company's teams (level 20), to name a team held by its budget. */
  teams?: readonly Team[] | undefined;
}

export interface AgentsStateResult {
  state: AgentsState;
  /** Why the company is stopped, when it is. */
  stoppedBy: "spend_fault" | "company_budget" | null;
  /** What needs the owner, most urgent first. Its length is Home's count. */
  needs: NeedItem[];
  /** Runs going now, newest first. A run waiting for room in the budget is not one. */
  running: Run[];
  /** The agents with a run going, in the order of `running`. */
  runningAgentIds: string[];
}

function holdsOf(agent: Agent) {
  return agent.holds ?? [];
}

export function heldByCompanyBudget(agent: Agent): boolean {
  return holdsOf(agent).some((h) => h.type === "budget_reached" && h.scope === "company");
}

export function heldByOwnBudget(agent: Agent): boolean {
  return holdsOf(agent).some((h) => h.type === "budget_reached" && h.scope === "agent");
}

export function heldByTeamBudget(agent: Agent): boolean {
  return holdsOf(agent).some((h) => h.type === "budget_reached" && h.scope === "team");
}

export function heldBySpendFault(agent: Agent): boolean {
  return holdsOf(agent).some((h) => h.type === "spend_fault");
}

export function computeAgentsState(input: AgentsStateInput): AgentsStateResult {
  const { agents, budgets } = input;
  const fault = budgets.fault ?? null;
  const everyAgent = (test: (agent: Agent) => boolean) =>
    agents.length > 0 && agents.every(test);

  const stoppedBy: AgentsStateResult["stoppedBy"] =
    fault || everyAgent(heldBySpendFault)
      ? "spend_fault"
      : everyAgent(heldByCompanyBudget)
        ? "company_budget"
        : null;

  const needs: NeedItem[] = [];
  if (stoppedBy === "spend_fault") {
    needs.push({
      kind: "spend_fault",
      key: "spend_fault",
      // The agents can say so before budgets.list does; the fault's details follow.
      fault: fault ?? { raised_at: 0, detail: "" },
    });
  } else if (stoppedBy === "company_budget") {
    needs.push({
      kind: "company_budget",
      key: "company_budget",
      budget: budgets.budgets.find((b) => b.scope === "company") ?? null,
    });
  }
  for (const { harness, agents: waiting } of unconnectedTools(agents, input.harnesses)) {
    const runs: Record<string, number> = {};
    for (const row of input.harnessWaiting ?? []) runs[row.agent_id] = row.runs;
    needs.push({
      kind: "tool_not_connected",
      key: `tool:${harness.harness}`,
      tool: harness,
      agents: waiting,
      runs,
    });
  }
  const onOpenRouter =
    input.openRouterKeySet === false
      ? agents.filter((a) => a.status === "active" && needsInstallKey(a.adapter, a.adapter_config))
      : [];
  if (onOpenRouter.length > 0) {
    const runs: Record<string, number> = {};
    for (const row of input.openRouterWaiting ?? []) runs[row.agent_id] = row.runs;
    needs.push({ kind: "openrouter_key_missing", key: "openrouter", agents: onOpenRouter, runs });
  }
  const approvals = input.approvals
    .filter((a) => a.status === "pending")
    .sort((a, b) => a.created_at - b.created_at);
  for (const approval of approvals) {
    needs.push({ kind: "approval", key: `approval:${approval.id}`, approval });
  }
  for (const { task, team } of input.teamTasks ?? []) {
    needs.push({ kind: "team_task", key: `team_task:${task.id}`, task, team });
  }
  const expiredComposio = (input.connectors ?? [])
    .filter(
      (c) =>
        c.kind === "composio" &&
        c.enabled &&
        c.composio?.account_status === "expired",
    )
    .sort((a, b) => a.name.localeCompare(b.name));
  for (const connector of expiredComposio) {
    needs.push({ kind: "composio_expired", key: `composio:${connector.id}`, connector });
  }
  for (const trigger of input.triggers ?? []) {
    if (!showsHold(trigger)) continue;
    const appName =
      input.connectors?.find((c) => c.id === trigger.connector_id)?.name ?? trigger.toolkit;
    needs.push({ kind: "trigger_held", key: `trigger:${trigger.id}`, trigger, appName });
  }
  // One line per team budget that holds anyone, not one per held agent.
  for (const budget of budgets.budgets) {
    if (budget.scope !== "team") continue;
    const holds = agents.some((agent) =>
      holdsOf(agent).some((h) => h.type === "budget_reached" && h.budget_id === budget.id),
    );
    const team = input.teams?.find((t) => t.id === budget.team_id);
    if (holds && team) needs.push({ kind: "held_team", key: `held_team:${budget.id}`, team, budget });
  }
  for (const agent of agents) {
    if (heldByOwnBudget(agent)) needs.push({ kind: "held_agent", key: `held:${agent.id}`, agent });
  }
  const proposals = [...input.proposals].sort((a, b) => a.created_at - b.created_at);
  for (const proposal of proposals) {
    needs.push({ kind: "proposal", key: `proposal:${proposal.id}`, proposal });
  }
  for (const run of input.unseenFailed) {
    if (run.status === "failed" && run.seen_at == null) {
      needs.push({ kind: "failed_run", key: `run:${run.id}`, run });
    }
  }

  const running = input.runs.filter((run) => run.status === "running");
  const runningAgentIds: string[] = [];
  for (const run of running) {
    if (!runningAgentIds.includes(run.agent_id)) runningAgentIds.push(run.agent_id);
  }

  const state: AgentsState = stoppedBy
    ? "stopped"
    : needs.length > 0
      ? "needs"
      : running.length > 0
        ? "working"
        : "quiet";

  return { state, stoppedBy, needs, running, runningAgentIds };
}

// ---- Words ------------------------------------------------------------------

const NUMBER_WORDS = [
  "zero",
  "one",
  "two",
  "three",
  "four",
  "five",
  "six",
  "seven",
  "eight",
  "nine",
  "ten",
  "eleven",
  "twelve",
];

/** "three" up to twelve, then digits. */
export function countWord(n: number): string {
  return NUMBER_WORDS[n] ?? String(n);
}

function capitalize(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** "Bo", "Bo and Ada", "Three agents". */
function namesOf(names: readonly string[]): string {
  if (names.length === 1) return names[0]!;
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  return `${capitalize(countWord(names.length))} agents`;
}

export interface HomeSentence {
  /** The title, in three parts: `underlined` is the thing counted, amber when it needs the owner. */
  before: string;
  underlined: string;
  after: string;
  /** The line under it. */
  sub: string;
}

function monthName(ms: number): string {
  return new Date(ms).toLocaleString("en-US", { month: "long", timeZone: "UTC" });
}

export function homeSentence(
  result: AgentsStateResult,
  agentName: (id: string) => string,
  options: { now: number; formatMoney: (e7: number) => string },
): HomeSentence {
  const working = result.runningAgentIds.map(agentName);
  switch (result.state) {
    case "stopped": {
      const way = result.needs[0];
      let sub = "Spend could not be recorded, so no agent will start a run until you acknowledge it.";
      if (way?.kind === "company_budget") {
        sub = way.budget
          ? `${monthName(options.now)}'s ${options.formatMoney(way.budget.limit_e7)} budget is spent, so no agent will start a run.`
          : "The company's budget is spent, so no agent will start a run.";
      }
      return { before: "Everything is ", underlined: "stopped", after: ".", sub };
    }
    case "needs": {
      const n = result.needs.length;
      return {
        before: "",
        underlined: `${capitalize(countWord(n))} ${n === 1 ? "thing" : "things"}`,
        after: n === 1 ? " needs you." : " need you.",
        sub:
          working.length === 0
            ? "No agent is working right now."
            : `${namesOf(working)} ${working.length === 1 ? "keeps" : "keep"} working in the meantime.`,
      };
    }
    case "working": {
      const n = working.length;
      return {
        before: n === 1 ? "One agent is at work." : `${capitalize(countWord(n))} agents are at work.`,
        underlined: "",
        after: "",
        sub: "Nothing needs you right now.",
      };
    }
    case "quiet":
      return {
        before: "All quiet.",
        underlined: "",
        after: "",
        sub: "Nobody is working and nothing needs you.",
      };
  }
}

/**
 * The tab's title while the owner is in another tab: Home's sentence ("Two things need you"),
 * or just the name when all is quiet or nothing is known yet.
 */
export function tabTitle(result: AgentsStateResult | null): string {
  if (!result || result.state === "quiet") return "zerohead";
  const s = homeSentence(result, () => "", { now: 0, formatMoney: () => "" });
  return `${`${s.before}${s.underlined}${s.after}`.replace(/\.$/, "")} · zerohead`;
}

/** Home shows at most three things, then "Show all N". */
export const NEEDS_SHOWN = 3;

export function visibleNeeds(needs: readonly NeedItem[], showAll: boolean): NeedItem[] {
  return showAll ? [...needs] : needs.slice(0, NEEDS_SHOWN);
}

// ---- What each agent is doing now ------------------------------------------

export type FaceRing = "working" | "you" | null;

export interface AgentLine {
  text: string;
  /** Amber: the agent waits on the owner or is held by a budget. */
  needsYou: boolean;
  ring: FaceRing;
}

/** "15:20", with the day in front when it is not today. */
export function clockTime(ms: number, now: number): string {
  const date = new Date(ms);
  const time = date.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  return date.toDateString() === new Date(now).toDateString()
    ? time
    : `${date.toLocaleDateString("en-GB", { day: "numeric", month: "short" })} ${time}`;
}

/**
 * The agent's line in the sidebar, worded as plan/07 §3. Held and waiting on the owner win over
 * running (a run in progress finishes while its agent is held); then running, then the pauses
 * that end by themselves, then idle.
 */
export function agentLine(
  agent: Agent,
  context: {
    runningRun: Run | null;
    taskTitle: string | null;
    pendingApprovals: number;
    now: number;
    /** The agent's tool, when it is not connected. */
    waitingFor?: HarnessInfo | null;
  },
): AgentLine {
  const you = (text: string): AgentLine => ({ text, needsYou: true, ring: "you" });
  const plain = (text: string): AgentLine => ({ text, needsYou: false, ring: null });
  if (context.waitingFor) return you(`${context.waitingFor.label} is not connected`);
  if (heldBySpendFault(agent)) return you("Held until you acknowledge");
  if (heldByCompanyBudget(agent)) return you("Held, company budget used up");
  if (heldByTeamBudget(agent)) return you("Held, team budget used up");
  if (heldByOwnBudget(agent)) return you("Held, budget used up");
  if (context.pendingApprovals > 0) return you("Waiting on you");
  if (context.runningRun) {
    return { text: context.taskTitle ?? "Working", needsYou: false, ring: "working" };
  }
  const fallbackExhausted = holdsOf(agent).find(
    (h) => h.type === "fallback_exhausted" && h.earliest_retry_at > context.now,
  );
  if (fallbackExhausted?.type === "fallback_exhausted") {
    return plain(
      `Paused until ${clockTime(fallbackExhausted.earliest_retry_at, context.now)}, all models unavailable`,
    );
  }
  const usage = holdsOf(agent).find(
    (h) => h.type === "usage_exhausted" && h.resets_at > context.now,
  );
  const usageUntil =
    usage?.type === "usage_exhausted"
      ? usage.resets_at
      : agent.usage_limited_until && agent.usage_limited_until > context.now
        ? agent.usage_limited_until
        : null;
  if (usageUntil !== null) {
    return plain(`Paused until ${clockTime(usageUntil, context.now)}, usage window full`);
  }
  if (holdsOf(agent).some((h) => h.type === "budget_reserved")) {
    return plain("Waiting for room in the budget");
  }
  if (agent.limited_until && agent.limited_until > context.now) {
    return plain(`Paused until ${clockTime(agent.limited_until, context.now)}, hourly run limit`);
  }
  const role = agent.title.trim() || "Agent";
  return plain(`${role}, ${agent.status === "paused" ? "paused" : "idle"}`);
}

// ---- Runs on Home -----------------------------------------------------------

/** The runs that ended today (this device's day), newest first, at most five. */
export function finishedToday(runs: readonly Run[], now: number, max = 5): Run[] {
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  return runs
    .filter(
      (run) =>
        run.finished_at !== null &&
        run.finished_at >= start.getTime() &&
        run.status !== "running" &&
        run.status !== "queued",
    )
    .sort((a, b) => (b.finished_at ?? 0) - (a.finished_at ?? 0))
    .slice(0, max);
}

/** "3 min", "1 h 5 min": how long a run has gone on. */
export function shortDuration(fromMs: number, toMs: number): string {
  const min = Math.max(0, Math.floor((toMs - fromMs) / 60_000));
  if (min < 1) return "Just started";
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const rest = min % 60;
  return rest ? `${h} h ${rest} min` : `${h} h`;
}

/** "10 min ago", "1 hour ago". */
export function shortAgo(ms: number, now: number): string {
  const min = Math.max(0, Math.floor((now - ms) / 60_000));
  if (min < 1) return "Just now";
  if (min < 60) return `${min} min ago`;
  const h = Math.floor(min / 60);
  return h === 1 ? "1 hour ago" : `${h} hours ago`;
}

/** "4 minutes ago", "1 hour ago", "3 days ago", for sentences. */
export function agoWords(ms: number, now: number): string {
  const min = Math.max(0, Math.floor((now - ms) / 60_000));
  const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"} ago`;
  if (min < 1) return "just now";
  if (min < 60) return plural(min, "minute");
  const h = Math.floor(min / 60);
  if (h < 24) return plural(h, "hour");
  return plural(Math.floor(h / 24), "day");
}

/** A memory proposal's title: its first heading, else its file name. */
export function proposalTitle(proposal: { path: string; content: string }): string {
  const heading = proposal.content
    .split(/\r?\n/)
    .find((line) => line.startsWith("# ") && line.slice(2).trim());
  if (heading) return heading.slice(2).trim();
  return proposal.path.split("/").pop()?.replace(/\.md$/i, "") || proposal.path;
}

/** "Run the migration." with a full stop unless it already ends a sentence. */
export function asSentence(text: string): string {
  const trimmed = text.trim();
  return /[.!?…]$/.test(trimmed) ? trimmed : `${trimmed}.`;
}

/** A task's title by its ID, for the lines that name what an agent works on. */
export function taskTitleOf(tasks: readonly Task[], id: string | null): string | null {
  if (!id) return null;
  return tasks.find((t) => t.id === id)?.title ?? null;
}

// ---- Setup steps ------------------------------------------------------------

export interface SetupStep {
  key: "agent" | "task" | "memory" | "notifications";
  label: string;
  to: string;
  done: boolean;
}

/** The first steps, computed from what exists (no server change). */
export function setupSteps(facts: {
  agents: number;
  tasks: number;
  memoryPages: number;
  /** Notifications are on in this browser, or the owner dismissed that step here. */
  notificationsDone: boolean;
  /** Omit notifications where notifications are not offered (e.g. a remote computer). */
  includeNotifications?: boolean;
}): SetupStep[] {
  const steps: SetupStep[] = [
    { key: "agent", label: "Add an agent", to: "/agents", done: facts.agents > 0 },
    { key: "task", label: "Give an agent a task", to: "/tasks", done: facts.tasks > 0 },
    {
      key: "memory",
      label: "Write a memory page",
      to: "/memory/new",
      done: facts.memoryPages > 0,
    },
  ];
  if (facts.includeNotifications !== false) {
    steps.push({
      key: "notifications",
      label: "Turn on notifications in this browser",
      to: NOTIFICATIONS_SETTINGS_PATH,
      done: facts.notificationsDone,
    });
  }
  return steps;
}
