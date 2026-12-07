import { useMemo, useState } from "react";
import { Coins } from "lucide-react";
import { useKnownAgents, useCostsSummary } from "../api/hooks";
import { useApi } from "../api/provider";
import type { CostSummaryRow } from "../api/types";
import {
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import {
  PERIOD_LABELS,
  PERIOD_ORDER,
  formatTokenCount,
  formatUtc,
  periodRange,
  totalCosts,
  type PeriodKey,
} from "../lib/governance";
import { formatMoneyE7 } from "../lib/money";

function PricedCell({ row }: { row: CostSummaryRow }) {
  const hasUnpriced = row.unpriced_input_tokens + row.unpriced_output_tokens > 0;
  // When a row has only unpriced usage or only an estimate, there is no priced spend: show a dash, not $0.00.
  if (row.cost_e7 === 0 && (hasUnpriced || row.estimated_cost_e7 > 0)) {
    return <span className="text-[var(--text-muted)]">—</span>;
  }
  return <>{formatMoneyE7(row.cost_e7)}</>;
}

function EstimatedCell({ row }: { row: CostSummaryRow }) {
  if (row.estimated_cost_e7 === 0) {
    return <span className="text-[var(--text-muted)]">—</span>;
  }
  return <>{formatMoneyE7(row.estimated_cost_e7)}</>;
}

function UnpricedCell({ row }: { row: CostSummaryRow }) {
  if (row.unpriced_input_tokens + row.unpriced_output_tokens === 0) {
    return <span className="text-[var(--text-muted)]">—</span>;
  }
  return (
    <>
      {formatTokenCount(row.unpriced_input_tokens)} in / {formatTokenCount(row.unpriced_output_tokens)} out
    </>
  );
}

function CostTable({
  caption,
  firstColumn,
  rows,
  label,
  nowrapFirst = false,
}: {
  caption: string;
  firstColumn: string;
  rows: Array<{ key: string; row: CostSummaryRow }>;
  label: (row: CostSummaryRow) => string;
  nowrapFirst?: boolean;
}) {
  return (
    <section aria-label={caption} className="space-y-2">
      <h2 className="text-sm font-semibold text-[var(--text)]">{caption}</h2>
      <div className="overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
        <table className="w-full table-fixed border-collapse text-left text-sm">
          <caption className="sr-only">{caption}</caption>
          <thead className="bg-[var(--surface-subtle)] text-xs text-[var(--text-secondary)]">
            <tr>
              <th scope="col" className="w-[35%] px-2.5 py-2 font-semibold sm:w-[34%] sm:px-3">
                {firstColumn}
              </th>
              <th scope="col" className="w-[20%] px-1.5 py-2 text-right font-semibold sm:px-2">
                Priced
              </th>
              <th scope="col" className="w-[20%] px-1.5 py-2 text-right font-semibold sm:px-2">
                Estimated
              </th>
              <th scope="col" className="w-[25%] px-2.5 py-2 text-right font-semibold sm:w-[26%] sm:px-3">
                No price reported
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[var(--border)]">
            {rows.map(({ key, row }) => (
              <tr key={key}>
                <th
                  scope="row"
                  className={`px-2.5 py-2.5 align-top font-medium text-[var(--text)] sm:px-3 ${
                    nowrapFirst ? "whitespace-nowrap tabular-nums" : "break-words"
                  }`}
                >
                  {label(row)}
                </th>
                <td className="px-1.5 py-2.5 text-right align-top tabular-nums break-words text-[var(--text)] sm:px-2">
                  <PricedCell row={row} />
                </td>
                <td className="px-1.5 py-2.5 text-right align-top tabular-nums break-words text-[var(--text-secondary)] sm:px-2">
                  <EstimatedCell row={row} />
                </td>
                <td className="px-2.5 py-2.5 text-right align-top text-xs tabular-nums break-words text-[var(--text-secondary)] sm:px-3">
                  <UnpricedCell row={row} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

export function CostsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [period, setPeriod] = useState<PeriodKey>("this_month");
  const now = Date.now();
  const range = useMemo(() => periodRange(period, now), [period, now]);

  const byAgent = useCostsSummary(activeCompanyId, range, "agent");
  const byDay = useCostsSummary(activeCompanyId, range, "day");
  const agentsQuery = useKnownAgents(activeCompanyId);
  const agentsById = new Map((agentsQuery.data ?? []).map((a) => [a.id, a]));

  const isOfflineUnloaded =
    byAgent.data === undefined && !byAgent.isError && connection.state !== "connected";
  const totals = totalCosts(byAgent.data ?? []);
  const noPricedUsage =
    totals.pricedE7 === 0 && (totals.hasUnpriced || totals.hasEstimated);

  return (
    <div className="space-y-4">
      <PageHeader
        title="Costs"
        subtitle="What agents spent, by agent and by day. Days and months are UTC."
      />

      <div
        role="group"
        aria-label="Period"
        className="flex gap-1 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1"
      >
        {PERIOD_ORDER.map((key) => (
          <button
            key={key}
            type="button"
            aria-pressed={period === key}
            onClick={() => setPeriod(key)}
            className={`min-h-11 flex-1 cursor-pointer rounded-lg px-2 text-sm font-medium transition-colors ${
              period === key
                ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
            }`}
          >
            {PERIOD_LABELS[key]}
          </button>
        ))}
      </div>
      <p className="text-xs text-[var(--text-muted)] tabular-nums">
        {formatUtc(range.from)} to {formatUtc(range.to)} (end not included)
      </p>

      {byAgent.isLoading || byDay.isLoading ? (
        <LoadingState label="Loading costs…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="costs" onReconnect={reconnectNow} />
      ) : byAgent.isError || byDay.isError ? (
        <ErrorState
          message={formatErrorMessage(byAgent.error ?? byDay.error, "Could not load costs.")}
          onRetry={() => {
            void byAgent.refetch();
            void byDay.refetch();
          }}
        />
      ) : (byAgent.data ?? []).length === 0 ? (
        <EmptyState
          icon={<Coins className="h-5 w-5" aria-hidden="true" />}
          title="No usage in this period"
          description="Costs appear here once agents run. Try another period if you expected to see something."
        />
      ) : (
        <>
          <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4">
            <div className="flex flex-wrap gap-6">
              <div>
                <p className="text-xs text-[var(--text-muted)]">Priced total</p>
                <p
                  data-testid="costs-total"
                  className="mt-0.5 text-2xl font-semibold tracking-tight text-[var(--text)] tabular-nums"
                >
                  {noPricedUsage ? (
                    <span className="inline-block text-base leading-8 font-medium text-[var(--text-muted)]">
                      no priced usage
                    </span>
                  ) : (
                    formatMoneyE7(totals.pricedE7)
                  )}
                </p>
              </div>
              {totals.hasEstimated ? (
                <div>
                  <p className="text-xs text-[var(--text-muted)]">Estimated total</p>
                  <p
                    data-testid="costs-estimated-total"
                    className="mt-0.5 text-2xl font-semibold tracking-tight text-[var(--text)] tabular-nums"
                  >
                    {formatMoneyE7(totals.estimatedE7)}
                  </p>
                </div>
              ) : null}
            </div>
            {totals.hasEstimated ? (
              <InlineAlert tone="warning" className="mt-3">
                Estimates come from runs that ended without reporting usage. They are counted
                against budgets and kept separate from priced spend.
              </InlineAlert>
            ) : null}
            {totals.hasUnpriced ? (
              <InlineAlert tone="warning" className="mt-3">
                Some usage has no price reported ({formatTokenCount(totals.unpricedInput)} input /{" "}
                {formatTokenCount(totals.unpricedOutput)} output tokens). It appears as tokens in
                its own column and is not part of the dollar total.
              </InlineAlert>
            ) : null}
          </div>

          <CostTable
            caption="By agent"
            firstColumn="Agent"
            rows={(byAgent.data ?? []).map((row) => ({
              key: row.agent_id ?? "none",
              row,
            }))}
            label={(row) =>
              row.agent_id
                ? (agentsById.get(row.agent_id)?.name ?? `Agent ${row.agent_id.slice(0, 8)}`)
                : "No agent"
            }
          />
          <CostTable
            caption="By day (UTC)"
            firstColumn="Day"
            nowrapFirst
            rows={[...(byDay.data ?? [])]
              .sort((a, b) => (b.day ?? "").localeCompare(a.day ?? ""))
              .map((row) => ({ key: row.day ?? "none", row }))}
            label={(row) => row.day ?? "Unknown day"}
          />
        </>
      )}
    </div>
  );
}
