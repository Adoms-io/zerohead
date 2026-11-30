import { AlertOctagon, AlertTriangle, CheckCircle2, PauseOctagon } from "lucide-react";
import type { Budget } from "../../api/types";
import {
  BUDGET_LEVEL_LABELS,
  budgetStatus,
  type BudgetLevel,
} from "../../lib/governance";
import { formatMoneyE7 } from "../../lib/money";

const FILL: Record<BudgetLevel, string> = {
  ok: "bg-[var(--text-muted)]",
  warning: "bg-[var(--text)]",
  over: "bg-[var(--text)]",
};

const TEXT: Record<BudgetLevel, string> = {
  ok: "text-[var(--text-secondary)]",
  warning: "text-[var(--text)]",
  over: "text-[var(--text)]",
};

function LevelIcon({ level }: { level: BudgetLevel }) {
  const cls = "h-3.5 w-3.5 shrink-0";
  if (level === "over") return <AlertOctagon className={cls} aria-hidden="true" />;
  if (level === "warning") return <AlertTriangle className={cls} aria-hidden="true" />;
  return <CheckCircle2 className={cls} aria-hidden="true" />;
}

/**
 * Month's priced spend against a budget. The state is written out ("Over the limit"), never
 * only coloured, and the warning point is a tick on the bar.
 */
export function BudgetBar({
  budget,
  spentE7,
  label,
}: {
  budget: Budget;
  spentE7: number;
  label: string;
}) {
  const status = budgetStatus(budget, spentE7);
  const fill = status.level === "over" ? 100 : Math.min(100, status.percent);
  // Amber only when the budget holds agents (over the limit with a hard stop): then it waits on
  // the owner. Over a budget that never stops runs is plain text.
  const holds = status.level === "over" && budget.hard_stop;
  const fillClass = holds ? "bg-[var(--warning)]" : FILL[status.level];
  const textClass = holds ? "text-[var(--warning)]" : TEXT[status.level];
  return (
    <div className="space-y-1.5">
      <div
        role="progressbar"
        aria-label={`${label}: ${formatMoneyE7(spentE7)} of ${formatMoneyE7(budget.limit_e7)}`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={fill}
        aria-valuetext={`${status.percent}% of the monthly limit. ${BUDGET_LEVEL_LABELS[status.level]}.`}
        className="relative h-3 w-full overflow-hidden rounded-full border border-[var(--border-strong)] bg-[var(--surface-subtle)]"
      >
        <div
          className={`h-full ${fillClass} ${
            status.level === "over"
              ? "bg-[repeating-linear-gradient(135deg,transparent_0_5px,color-mix(in_srgb,var(--bg)_45%,transparent)_5px_9px)]"
              : ""
          }`}
          style={{ width: `${fill}%` }}
        />
        <div
          data-testid="budget-warn-mark"
          // Two tones (a dark core with a surface-coloured edge) so it shows on the empty track
          // and on every fill colour.
          className="absolute top-0 bottom-0 w-[3px] -translate-x-px bg-[var(--text)] shadow-[0_0_0_1.5px_var(--surface)]"
          style={{ left: `${status.warnMark}%` }}
          title={`Warning point: ${budget.warn_percent}%`}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-0.5 text-xs">
        <span className={`inline-flex items-center gap-1 font-medium ${textClass}`}>
          <LevelIcon level={status.level} />
          {BUDGET_LEVEL_LABELS[status.level]} · {status.percent}%
        </span>
        <span className="text-[var(--text-muted)] tabular-nums">
          warns at {budget.warn_percent}%
          {budget.hard_stop ? " · stops runs at the limit" : " · never stops runs"}
        </span>
      </div>
      {status.blocksNewRuns ? (
        <p
          data-testid="budget-blocks-runs"
          className="flex items-start gap-1.5 text-xs text-[var(--text)]"
        >
          <PauseOctagon
            className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--warning)]"
            aria-hidden="true"
          />
          <span>
            {formatMoneyE7(status.remainingE7)} is left, which is less than the{" "}
            {formatMoneyE7(budget.reservation_e7)} held back per run, so no new run starts. Raise
            the limit or lower the amount held back.
          </span>
        </p>
      ) : null}
    </div>
  );
}
