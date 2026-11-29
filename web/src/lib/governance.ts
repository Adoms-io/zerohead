import type {
  Activity,
  AdapterKind,
  Agent,
  Approval,
  Budget,
  BudgetIncidentKind,
  CostSummaryRow,
  UsageWindow,
} from "../api/types";
import { isApiError } from "../api/types";
import { formatErrorMessage } from "./errors";
import { ADAPTER_LABELS } from "./format";
import { sumE7 } from "./money";

const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;

// ---- UTC time -------------------------------------------------------------

/** "2026-12-01 00:00 UTC". Months, days and budget resets are all UTC. */
export function formatUtc(ms: number): string {
  return `${new Date(ms).toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

export function utcMonthStart(ms: number, monthOffset = 0): number {
  const d = new Date(ms);
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth() + monthOffset, 1);
}

// ---- Periods --------------------------------------------------------------

export type PeriodKey = "this_month" | "last_month" | "last_7_days";

export const PERIOD_LABELS: Record<PeriodKey, string> = {
  this_month: "This month",
  last_month: "Last month",
  last_7_days: "Last 7 days",
};

export const PERIOD_ORDER: PeriodKey[] = ["this_month", "last_month", "last_7_days"];

/** `from` inclusive, `to` exclusive, both Unix ms on UTC boundaries. */
export function periodRange(
  key: PeriodKey,
  nowMs: number,
): { from: number; to: number } {
  switch (key) {
    case "this_month":
      return { from: utcMonthStart(nowMs), to: utcMonthStart(nowMs, 1) };
    case "last_month":
      return { from: utcMonthStart(nowMs, -1), to: utcMonthStart(nowMs) };
    case "last_7_days": {
      const today = Math.floor(nowMs / DAY_MS) * DAY_MS;
      return { from: today - 6 * DAY_MS, to: today + DAY_MS };
    }
  }
}

// ---- Costs ----------------------------------------------------------------

export interface CostTotals {
  /** Sum of priced cost only. */
  pricedE7: number;
  unpricedInput: number;
  unpricedOutput: number;
  hasUnpriced: boolean;
}

export function totalCosts(rows: readonly CostSummaryRow[]): CostTotals {
  const unpricedInput = rows.reduce((n, r) => n + r.unpriced_input_tokens, 0);
  const unpricedOutput = rows.reduce((n, r) => n + r.unpriced_output_tokens, 0);
  return {
    pricedE7: sumE7(rows.map((r) => r.cost_e7)),
    unpricedInput,
    unpricedOutput,
    hasUnpriced: unpricedInput > 0 || unpricedOutput > 0,
  };
}

export function formatTokenCount(n: number): string {
  return n.toLocaleString("en-US");
}

// ---- Budgets --------------------------------------------------------------

export type BudgetLevel = "ok" | "warning" | "over";

export interface BudgetStatus {
  /** Rounded down, may be above 100. */
  percent: number;
  /** Where the bar's warning mark sits, 0 to 100. */
  warnMark: number;
  level: BudgetLevel;
  /**
   * Under the limit, but spend plus the amount held back per run would pass it, so (with hard
   * stop on) no new run starts. This is why a budget can look fine and still hold agents.
   */
  blocksNewRuns: boolean;
  /** What is left under the limit, never below zero. */
  remainingE7: number;
}

/** All integer arithmetic: `spent` and `limit` are whole units of $0.0000001. */
export function budgetStatus(budget: Budget, spentE7: number): BudgetStatus {
  const spent = BigInt(Math.max(0, Math.trunc(spentE7)));
  const limit = BigInt(Math.max(0, Math.trunc(budget.limit_e7)));
  const percent = limit === 0n ? (spent > 0n ? 100 : 0) : Number((spent * 100n) / limit);
  const over = spent >= limit;
  const warned = spent * 100n >= limit * BigInt(budget.warn_percent);
  const reservation = BigInt(Math.max(0, Math.trunc(budget.reservation_e7)));
  return {
    percent,
    warnMark: Math.min(100, Math.max(0, budget.warn_percent)),
    level: over ? "over" : warned ? "warning" : "ok",
    blocksNewRuns: budget.hard_stop && !over && spent + reservation > limit,
    remainingE7: over ? 0 : Number(limit - spent),
  };
}

export const BUDGET_LEVEL_LABELS: Record<BudgetLevel, string> = {
  ok: "Within budget",
  warning: "Warning point reached",
  over: "Over the limit",
};

export interface BudgetIncidentView {
  id: string;
  budgetId: string;
  agentId: string | null;
  kind: BudgetIncidentKind;
  month: string;
  at: number;
}

export const INCIDENT_LABELS: Record<BudgetIncidentKind, string> = {
  warning: "Warning point reached",
  stop: "Limit reached: runs stopped",
  blocked: "Run blocked by the budget",
};

function isIncidentKind(value: unknown): value is BudgetIncidentKind {
  return value === "warning" || value === "stop" || value === "blocked";
}

/** The incident log comes from the activity feed (`budget.incident` rows). */
export function incidentsFromActivity(
  activity: readonly Activity[],
): BudgetIncidentView[] {
  const out: BudgetIncidentView[] = [];
  for (const row of activity) {
    if (row.action !== "budget.incident") continue;
    const d = row.details;
    if (!d || typeof d !== "object" || Array.isArray(d)) continue;
    const kind = d.kind;
    const month = d.month;
    if (!isIncidentKind(kind) || typeof month !== "string") continue;
    out.push({
      id: typeof d.incident_id === "string" ? d.incident_id : row.id,
      budgetId: row.entity_id,
      agentId: typeof d.agent_id === "string" ? d.agent_id : null,
      kind,
      month,
      at: row.created_at,
    });
  }
  return out.sort((a, b) => b.at - a.at);
}

// ---- Subscription usage ---------------------------------------------------

/** When a full window stops holding agents. A window with no reset time holds an hour. */
export function windowHoldEnd(w: UsageWindow): number | null {
  if (w.used_pct < 100) return null;
  return w.resets_at ?? w.observed_at + HOUR_MS;
}

const WINDOW_LABELS: Record<string, string> = {
  five_hour: "Five-hour window",
  seven_day: "Seven-day window",
};

/** "five_hour" becomes "Five-hour window"; a label the app does not know is shown readably. */
export function windowLabel(label: string): string {
  return WINDOW_LABELS[label] ?? label.replace(/_/g, " ");
}

export function isWindowExhausted(w: UsageWindow, nowMs: number): boolean {
  const end = windowHoldEnd(w);
  return end !== null && end > nowMs;
}

export function groupWindowsByAdapter(
  windows: readonly UsageWindow[],
): Array<{ adapter: AdapterKind; windows: UsageWindow[] }> {
  const map = new Map<AdapterKind, UsageWindow[]>();
  for (const w of windows) {
    const list = map.get(w.adapter) ?? [];
    list.push(w);
    map.set(w.adapter, list);
  }
  return [...map.entries()]
    .map(([adapter, list]) => ({
      adapter,
      windows: list.sort((a, b) => a.label.localeCompare(b.label)),
    }))
    .sort((a, b) => a.adapter.localeCompare(b.adapter));
}

// ---- Why an agent is held -------------------------------------------------

export type HoldRule = "budget" | "usage" | "hourly_limit" | "approval";

export interface AgentHold {
  rule: HoldRule;
  /** What holds the agent. */
  title: string;
  /** What ends it. */
  ends: string;
  /** Where to go to change it. */
  to: string;
  toLabel: string;
}

/** Counts the pending approvals each agent is waiting on. */
export function pendingByAgent(
  approvals: readonly Approval[] | undefined,
): Map<string, number> {
  const out = new Map<string, number>();
  for (const a of approvals ?? []) {
    if (a.status === "pending") out.set(a.agent_id, (out.get(a.agent_id) ?? 0) + 1);
  }
  return out;
}

export function agentHolds(
  agent: Agent,
  nowMs: number,
  pendingApprovals: number,
): AgentHold[] {
  const holds: AgentHold[] = [];
  if (agent.budget_blocked) {
    holds.push({
      rule: "budget",
      title: "Held by a monthly budget. No new run starts for this agent.",
      ends: `This ends when the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or when you raise or remove the budget, or lower the amount held back per run.`,
      to: "/budgets",
      toLabel: "Open budgets",
    });
  }
  if (agent.usage_limited_until && agent.usage_limited_until > nowMs) {
    holds.push({
      rule: "usage",
      title: `Held: the ${ADAPTER_LABELS[agent.adapter]} subscription usage window is full.`,
      ends: `Agents of this type run again when the window resets at ${formatUtc(agent.usage_limited_until)}.`,
      to: "/usage",
      toLabel: "Open usage",
    });
  }
  if (agent.limited_until && agent.limited_until > nowMs) {
    holds.push({
      rule: "hourly_limit",
      title: "Held by the hourly run limit. It started too many runs in the last hour.",
      ends: `Runs can start again at ${formatUtc(agent.limited_until)}. To allow more, raise ZEROHEAD_RUNS_PER_HOUR and restart the server.`,
      to: "/runs",
      toLabel: "See recent runs",
    });
  }
  if (pendingApprovals > 0) {
    holds.push({
      rule: "approval",
      title: `Waiting for you: ${pendingApprovals} pending approval${pendingApprovals === 1 ? "" : "s"}.`,
      ends: "The agent runs again, once, after you decide.",
      to: "/approvals",
      toLabel: "Open approvals",
    });
  }
  return holds;
}

/** True when the server itself refuses to start runs for the agent. */
export function isHeld(agent: Agent, nowMs: number): boolean {
  return (
    Boolean(agent.budget_blocked) ||
    Boolean(agent.usage_limited_until && agent.usage_limited_until > nowMs) ||
    Boolean(agent.limited_until && agent.limited_until > nowMs)
  );
}

/** What `agents.run_now` says when a budget refuses it, plus what ends the hold. */
export function budgetRefusalMessage(serverMessage: string, nowMs: number): string {
  const reason = serverMessage.trim() || "A monthly budget holds this agent.";
  return `${reason} It stays held until the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or you raise or remove the budget, or lower the amount held back per run (Spending > Budgets).`;
}

/** The message for a failed "Run now": a budget refusal says what ends the hold. */
export function runNowErrorMessage(error: unknown, fallback: string): string {
  if (isApiError(error) && error.code === "budget_exceeded") {
    return budgetRefusalMessage(error.message, Date.now());
  }
  return formatErrorMessage(error, fallback);
}
