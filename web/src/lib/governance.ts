import type {
  AdapterKind,
  Agent,
  AgentHold as WireAgentHold,
  Approval,
  Budget,
  BudgetIncident,
  BudgetIncidentKind,
  CostSummaryRow,
  UsageWindow,
} from "../api/types";
import { isApiError } from "../api/types";
import { formatErrorMessage } from "./errors";
import { ADAPTER_LABELS } from "./format";
import { formatMoneyE7, sumE7 } from "./money";

const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;
/** Matches the server's MAX_HOLD_MS (8 days): a wrong reset time cannot hold forever. */
const MAX_HOLD_MS = 8 * DAY_MS;

export const SPEND_FAULT_HOLD_REASON =
  "spend could not be recorded; the owner must acknowledge it";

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
  /** Sum of priced cost reported by agents only. */
  pricedE7: number;
  /** Sum of estimates charged to runs that ended without reporting usage. */
  estimatedE7: number;
  /** Counted toward budgets: pricedE7 + estimatedE7 (integer arithmetic). */
  countedE7: number;
  unpricedInput: number;
  unpricedOutput: number;
  hasUnpriced: boolean;
  hasEstimated: boolean;
}

export function totalCosts(rows: readonly CostSummaryRow[]): CostTotals {
  const pricedE7 = sumE7(rows.map((r) => r.cost_e7));
  const estimatedE7 = sumE7(rows.map((r) => r.estimated_cost_e7));
  const unpricedInput = rows.reduce((n, r) => n + r.unpriced_input_tokens, 0);
  const unpricedOutput = rows.reduce((n, r) => n + r.unpriced_output_tokens, 0);
  return {
    pricedE7,
    estimatedE7,
    countedE7: sumE7([pricedE7, estimatedE7]),
    unpricedInput,
    unpricedOutput,
    hasUnpriced: unpricedInput > 0 || unpricedOutput > 0,
    hasEstimated: estimatedE7 > 0,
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

export const INCIDENT_LABELS: Record<BudgetIncidentKind, string> = {
  warning: "Warning point reached",
  stop: "Limit reached: runs stopped",
  blocked: "Run blocked by the budget",
};

/** Names which budget raised the incident, using the incident's own scope and agent ID. */
export function incidentBudgetLabel(
  incident: BudgetIncident,
  agentsById: ReadonlyMap<string, { name: string }>,
  teamsById: ReadonlyMap<string, { name: string }> = new Map(),
): string {
  if (incident.budget_scope === "company") return "Company budget";
  if (incident.budget_scope === "team") {
    const teamName = incident.budget_team_id ? teamsById.get(incident.budget_team_id)?.name : null;
    return teamName ? `${teamName}'s budget` : "A team budget";
  }
  const agentName = incident.budget_agent_id
    ? agentsById.get(incident.budget_agent_id)?.name
    : null;
  return agentName ? `${agentName}'s budget` : "An agent budget";
}

/** Summarises the exact dollar amounts captured when the incident happened. */
export function incidentAmountsSummary(incident: BudgetIncident): string {
  const base = `${formatMoneyE7(incident.spend_e7)} of ${formatMoneyE7(incident.limit_e7)} limit`;
  if (incident.kind === "blocked" && incident.reservation_e7 > 0) {
    return `${base} (${formatMoneyE7(incident.reservation_e7)} held back per run)`;
  }
  return base;
}

// ---- Subscription usage ---------------------------------------------------

/**
 * When a full window stops holding agents. A window with no reset time holds an hour, and no
 * hold lasts longer than 8 days after the observation, whatever reset time was reported.
 */
export function windowHoldEnd(w: UsageWindow): number | null {
  if (w.used_pct < 100) return null;
  const reported = w.resets_at ?? w.observed_at + HOUR_MS;
  return Math.min(reported, w.observed_at + MAX_HOLD_MS);
}

export function isWindowHoldCapped(w: UsageWindow): boolean {
  if (w.used_pct < 100 || w.resets_at === null) return false;
  return w.resets_at > w.observed_at + MAX_HOLD_MS;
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

export type HoldRule =
  | "spend_fault"
  | "budget"
  | "budget_reserved"
  | "usage"
  | "hourly_limit"
  | "approval"
  | "sandbox_required"
  | "unknown";

export type HoldTone = "warning" | "danger" | "info";

export interface HoldNoticeItem {
  /** Stable key for React lists (an agent may be held by both company and agent budgets). */
  key: string;
  rule: HoldRule;
  tone: HoldTone;
  /** What holds the agent. */
  title: string;
  /** What ends it. */
  ends: string;
  /** Where to go to change or inspect it, when applicable. */
  to?: string;
  toLabel?: string;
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

function spendFaultHoldItem(key = "spend_fault"): HoldNoticeItem {
  return {
    key,
    rule: "spend_fault",
    tone: "danger",
    title: "Held: spend could not be recorded for this company.",
    ends: "No run starts in this company until you acknowledge the fault on Spending > Budgets. Missing spend is not reconstructed.",
    to: "/budgets",
    toLabel: "Open budgets to acknowledge",
  };
}

function unknownHoldItem(reason: string, key: string): HoldNoticeItem {
  return {
    key,
    rule: "unknown",
    tone: "warning",
    title: `Held: ${reason}`,
    ends: "This hold reason is not recognized by this screen. No new run will start until the server clears it.",
  };
}

function typedHoldToItem(
  hold: WireAgentHold,
  nowMs: number,
  index: number,
): HoldNoticeItem | null {
  switch (hold.type) {
    case "spend_fault":
      return spendFaultHoldItem(`typed:spend_fault:${index}`);
    case "budget_reached": {
      const which =
        hold.scope === "company"
          ? "the company monthly budget"
          : hold.scope === "team"
            ? "its team's monthly budget"
            : "this agent's monthly budget";
      return {
        key: `typed:budget_reached:${hold.budget_id}`,
        rule: "budget",
        tone: "warning",
        title: `Held by ${which}. No new run starts for this agent.`,
        ends: `This ends when the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or when you raise or remove ${which}, or lower the amount held back per run.`,
        to: "/budgets",
        toLabel: "Open budgets",
      };
    }
    case "budget_reserved": {
      const which =
        hold.scope === "company"
          ? "the company budget"
          : hold.scope === "team"
            ? "its team's budget"
            : "this agent's budget";
      return {
        key: `typed:budget_reserved:${hold.budget_id}`,
        rule: "budget_reserved",
        tone: "info",
        title: `Waiting for a running run to finish under ${which}.`,
        ends: "No action needed. This agent starts once a run in progress records its cost or finishes, if the limit still allows it.",
        to: "/runs",
        toLabel: "See running runs",
      };
    }
    case "usage_exhausted": {
      if (hold.resets_at <= nowMs) return null;
      const adapterName = ADAPTER_LABELS[hold.adapter] ?? hold.adapter;
      return {
        key: `typed:usage_exhausted:${hold.adapter}:${hold.label}`,
        rule: "usage",
        tone: "info",
        title: `Held: the ${adapterName} ${windowLabel(hold.label).toLowerCase()} is full.`,
        ends: `Agents of this type run again when the window resets at ${formatUtc(hold.resets_at)}, or earlier if you clear the limit.`,
        to: "/usage",
        toLabel: "Open usage",
      };
    }
    case "fallback_exhausted": {
      if (hold.earliest_retry_at <= nowMs) return null;
      const detail =
        hold.reasons.length > 0 ? ` (${hold.reasons.join("; ")})` : "";
      return {
        key: `typed:fallback_exhausted:${hold.earliest_retry_at}`,
        rule: "usage",
        tone: "info",
        title: `Held: primary and fallback models are unavailable${detail}.`,
        ends: `Runs resume automatically at ${formatUtc(hold.earliest_retry_at)}, or earlier if you clear a cooldown or usage limit.`,
        to: "/usage",
        toLabel: "Open usage",
      };
    }
    case "sandbox_required":
      return {
        key: `typed:sandbox_required:${index}`,
        rule: "sandbox_required",
        tone: "warning",
        title: "Held: low-trust agents require a Docker or SSH sandbox.",
        ends: "Assign this agent's work to a project using Docker or SSH, or turn off the low-trust sandbox rule in Settings.",
        to: "/projects",
        toLabel: "Open projects",
      };
    default: {
      const raw = hold as { type?: unknown };
      const label = typeof raw.type === "string" ? raw.type : "unknown hold";
      return unknownHoldItem(label, `typed:unknown:${index}`);
    }
  }
}

export function agentHolds(
  agent: Agent,
  nowMs: number,
  pendingApprovals: number,
): HoldNoticeItem[] {
  const items: HoldNoticeItem[] = [];
  const typedHolds = agent.holds ?? [];

  let hasFault = false;
  let hasBudget = false;
  let hasReserved = false;
  let hasUsage = false;
  let hasSandbox = false;
  let hasUnknown = false;

  for (let i = 0; i < typedHolds.length; i += 1) {
    const item = typedHoldToItem(typedHolds[i]!, nowMs, i);
    if (!item) continue;
    items.push(item);
    if (item.rule === "spend_fault") hasFault = true;
    else if (item.rule === "budget") hasBudget = true;
    else if (item.rule === "budget_reserved") hasReserved = true;
    else if (item.rule === "usage") hasUsage = true;
    else if (item.rule === "sandbox_required") hasSandbox = true;
    else if (item.rule === "unknown") hasUnknown = true;
  }

  // Inspect `hold_reason` as well so spend-fault reasons or unknown server reasons are never
  // hidden or mislabelled as a monthly budget when `holds` is absent or incomplete.
  const rawReason = agent.hold_reason?.trim() ?? "";
  if (rawReason.length > 0) {
    const parts: string[] = [];
    let rest = rawReason;
    if (rest.includes(SPEND_FAULT_HOLD_REASON)) {
      parts.push(SPEND_FAULT_HOLD_REASON);
      rest = rest
        .replace(SPEND_FAULT_HOLD_REASON, "")
        .replace(/^[\s;]+|[\s;]+$/g, "");
    }
    if (rest.length > 0) {
      for (const piece of rest.split(";")) {
        const trimmed = piece.trim();
        if (trimmed) parts.push(trimmed);
      }
    }

    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i]!;
      if (part === SPEND_FAULT_HOLD_REASON) {
        if (!hasFault) {
          items.push(spendFaultHoldItem(`reason:spend_fault:${i}`));
          hasFault = true;
        }
      } else if (part === "monthly budget reached") {
        if (!hasBudget && !hasFault) {
          items.push({
            key: `reason:budget:${i}`,
            rule: "budget",
            tone: "warning",
            title: "Held by a monthly budget. No new run starts for this agent.",
            ends: `This ends when the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or when you raise or remove the budget, or lower the amount held back per run.`,
            to: "/budgets",
            toLabel: "Open budgets",
          });
          hasBudget = true;
        }
      } else if (part === "waiting for a running run to finish") {
        if (!hasReserved && !hasBudget && !hasFault) {
          items.push({
            key: `reason:budget_reserved:${i}`,
            rule: "budget_reserved",
            tone: "info",
            title: "Waiting for a running run to finish under the budget.",
            ends: "No action needed. This agent starts once a run in progress records its cost or finishes, if the limit still allows it.",
            to: "/runs",
            toLabel: "See running runs",
          });
          hasReserved = true;
        }
      } else if (part === "subscription usage is full") {
        // Covered by typed `usage_exhausted` or `usage_limited_until` below.
        if (!hasUsage && !(agent.usage_limited_until && agent.usage_limited_until > nowMs)) {
          items.push({
            key: `reason:usage:${i}`,
            rule: "usage",
            tone: "info",
            title: `Held: the ${ADAPTER_LABELS[agent.adapter]} subscription usage window is full.`,
            ends: "Agents of this type run again once the window resets or you clear the limit.",
            to: "/usage",
            toLabel: "Open usage",
          });
          hasUsage = true;
        }
      } else if (part === "sandbox required for low-trust agent") {
        if (!hasSandbox) {
          items.push({
            key: `reason:sandbox_required:${i}`,
            rule: "sandbox_required",
            tone: "warning",
            title: "Held: low-trust agents require a Docker or SSH sandbox.",
            ends: "Assign this agent's work to a project using Docker or SSH, or turn off the low-trust sandbox rule in Settings.",
            to: "/projects",
            toLabel: "Open projects",
          });
          hasSandbox = true;
        }
      } else {
        items.push(unknownHoldItem(part, `reason:unknown:${i}`));
        hasUnknown = true;
      }
    }
  }

  // Fallback when only the boolean `budget_blocked` flag is set with no reason or typed hold.
  if (agent.budget_blocked && !hasFault && !hasBudget && !hasUnknown) {
    items.push({
      key: "flag:budget",
      rule: "budget",
      tone: "warning",
      title: "Held by a monthly budget. No new run starts for this agent.",
      ends: `This ends when the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or when you raise or remove the budget, or lower the amount held back per run.`,
      to: "/budgets",
      toLabel: "Open budgets",
    });
  }

  if (!hasUsage && agent.usage_limited_until && agent.usage_limited_until > nowMs) {
    items.push({
      key: "flag:usage",
      rule: "usage",
      tone: "info",
      title: `Held: the ${ADAPTER_LABELS[agent.adapter]} subscription usage window is full.`,
      ends: `Agents of this type run again when the window resets at ${formatUtc(agent.usage_limited_until)}, or earlier if you clear the limit.`,
      to: "/usage",
      toLabel: "Open usage",
    });
  }

  if (agent.limited_until && agent.limited_until > nowMs) {
    items.push({
      key: "flag:hourly_limit",
      rule: "hourly_limit",
      // It lifts by itself; the owner has nothing to decide (plan/07 §2), so it is not amber.
      tone: "info",
      title: "Held by the hourly run limit. It started too many runs in the last hour.",
      ends: `Runs can start again at ${formatUtc(agent.limited_until)}. To allow more, raise ZEROHEAD_RUNS_PER_HOUR and restart the server.`,
      to: "/runs",
      toLabel: "See recent runs",
    });
  }

  if (pendingApprovals > 0) {
    items.push({
      key: "flag:approval",
      rule: "approval",
      tone: "warning",
      title: `Waiting for you: ${pendingApprovals} pending approval${pendingApprovals === 1 ? "" : "s"}.`,
      ends: "The agent runs again, once, after you decide.",
      to: "/approvals",
      toLabel: "Open approvals",
    });
  }

  return items;
}

/** True when the server itself refuses to start runs for the agent. */
export function isHeld(agent: Agent, nowMs: number): boolean {
  const hasActiveTyped = (agent.holds ?? []).some((h) =>
    h.type === "usage_exhausted"
      ? h.resets_at > nowMs
      : h.type === "fallback_exhausted"
        ? h.earliest_retry_at > nowMs
        : true,
  );
  return (
    hasActiveTyped ||
    Boolean(agent.budget_blocked) ||
    Boolean(agent.usage_limited_until && agent.usage_limited_until > nowMs) ||
    Boolean(agent.limited_until && agent.limited_until > nowMs) ||
    Boolean(agent.hold_reason && agent.hold_reason.trim().length > 0)
  );
}

/** What `agents.run_now` says when a budget refuses it, plus what ends the hold. */
export function budgetRefusalMessage(serverMessage: string, nowMs: number): string {
  const reason = serverMessage.trim() || "A monthly budget holds this agent.";
  return `${reason} It stays held until the month rolls over (${formatUtc(utcMonthStart(nowMs, 1))}) or you raise or remove the budget, or lower the amount held back per run (Spending > Budgets).`;
}

/** What `agents.run_now` says while the company has a spend-recording fault. */
export function spendFaultRefusalMessage(): string {
  return "Spend could not be recorded for this company, so no run can start. Open Spending > Budgets to review the fault and acknowledge it (missing spend is not reconstructed).";
}

/** The message for a failed "Run now": budget and spend-fault refusals say what ends the hold. */
export function runNowErrorMessage(error: unknown, fallback: string): string {
  if (isApiError(error)) {
    if (error.code === "budget_fault") {
      return spendFaultRefusalMessage();
    }
    if (error.code === "budget_exceeded") {
      return budgetRefusalMessage(error.message, Date.now());
    }
  }
  return formatErrorMessage(error, fallback);
}
