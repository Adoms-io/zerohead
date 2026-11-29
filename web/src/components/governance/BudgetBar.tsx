import { AlertOctagon, AlertTriangle, CheckCircle2 } from "lucide-react";
import type { Budget } from "../../api/types";
import {
  BUDGET_LEVEL_LABELS,
  budgetStatus,
  type BudgetLevel,
} from "../../lib/governance";
import { formatMoneyE7 } from "../../lib/money";

const FILL: Record<BudgetLevel, string> = {
  ok: "bg-[var(--accent-solid)]",
  warning: "bg-[var(--warning)]",
  over: "bg-[var(--danger)]",
};

const TEXT: Record<BudgetLevel, string> = {
  ok: "text-[var(--text-secondary)]",
  warning: "text-[var(--warning)]",
  over: "text-[var(--danger)]",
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
  const fill = Math.min(100, status.percent);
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
          className={`h-full ${FILL[status.level]} ${
            status.level === "over"
              ? "bg-[repeating-linear-gradient(135deg,transparent_0_5px,rgba(255,255,255,0.35)_5px_9px)]"
              : ""
          }`}
          style={{ width: `${fill}%` }}
        />
        <div
          data-testid="budget-warn-mark"
          className="absolute top-0 bottom-0 w-0.5 bg-[var(--text)]"
          style={{ left: `${status.warnMark}%` }}
          title={`Warning point: ${budget.warn_percent}%`}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-0.5 text-xs">
        <span className={`inline-flex items-center gap-1 font-medium ${TEXT[status.level]}`}>
          <LevelIcon level={status.level} />
          {BUDGET_LEVEL_LABELS[status.level]} · {status.percent}%
        </span>
        <span className="text-[var(--text-muted)] tabular-nums">
          warns at {budget.warn_percent}%
          {budget.hard_stop ? " · stops runs at the limit" : " · never stops runs"}
        </span>
      </div>
    </div>
  );
}
