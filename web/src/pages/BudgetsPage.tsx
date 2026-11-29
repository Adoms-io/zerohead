import { useMemo, useState } from "react";
import { Link } from "react-router";
import { PauseOctagon, Pencil, Plus, Wallet } from "lucide-react";
import {
  useActivity,
  useAgents,
  useBudgets,
  useCostsSummary,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Agent, Budget } from "../api/types";
import { BudgetBar } from "../components/governance/BudgetBar";
import { BudgetForm } from "../components/spending/BudgetForm";
import { Sheet } from "../components/Sheet";
import {
  Button,
  Card,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatTimestamp } from "../lib/format";
import {
  INCIDENT_LABELS,
  formatTokenCount,
  incidentsFromActivity,
  periodRange,
  totalCosts,
  utcMonthStart,
} from "../lib/governance";
import { formatMoneyE7 } from "../lib/money";

type Editing =
  | { scope: "company" }
  | { scope: "agent"; agent: Agent }
  | null;

function monthLabel(ms: number): string {
  return new Date(ms).toLocaleString("en-US", {
    month: "long",
    year: "numeric",
    timeZone: "UTC",
  });
}

export function BudgetsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const now = Date.now();
  const range = useMemo(() => periodRange("this_month", now), [now]);
  const budgetsQuery = useBudgets(activeCompanyId);
  const costsQuery = useCostsSummary(activeCompanyId, range, "agent");
  const agentsQuery = useAgents(activeCompanyId);
  const activityQuery = useActivity(activeCompanyId, 500);

  const [editing, setEditing] = useState<Editing>(null);

  const budgets = budgetsQuery.data ?? [];
  const agents = agentsQuery.data ?? [];
  const rows = costsQuery.data ?? [];
  const companyBudget = budgets.find((b) => b.scope === "company");
  const agentBudgets = new Map(
    budgets.filter((b) => b.scope === "agent").map((b) => [b.agent_id ?? "", b]),
  );
  const spentByAgent = new Map(rows.map((r) => [r.agent_id ?? "", r]));
  const totals = totalCosts(rows);
  const budgetsById = new Map<string, Budget>(budgets.map((b) => [b.id, b]));
  const agentsById = new Map(agents.map((a) => [a.id, a]));
  const incidents = incidentsFromActivity(activityQuery.data ?? []).slice(0, 25);

  const isOfflineUnloaded =
    budgetsQuery.data === undefined &&
    !budgetsQuery.isError &&
    connection.state !== "connected";

  const editingBudget =
    editing?.scope === "company"
      ? companyBudget
      : editing
        ? agentBudgets.get(editing.agent.id)
        : undefined;

  function incidentSubject(budgetId: string, agentId: string | null): string {
    const budget = budgetsById.get(budgetId);
    if (budget?.scope === "company") return "Company budget";
    if (budget?.scope === "agent") {
      const name = budget.agent_id ? agentsById.get(budget.agent_id)?.name : null;
      return name ? `${name}'s budget` : "An agent budget";
    }
    if (agentId) {
      const name = agentsById.get(agentId)?.name;
      return name ? `A removed budget (${name})` : "A removed budget";
    }
    return "A removed budget";
  }

  if (budgetsQuery.isLoading || costsQuery.isLoading) {
    return <LoadingState label="Loading budgets…" />;
  }
  if (isOfflineUnloaded) {
    return <OfflineState resource="budgets" onReconnect={reconnectNow} />;
  }
  if (budgetsQuery.isError || costsQuery.isError) {
    return (
      <ErrorState
        message={formatErrorMessage(
          budgetsQuery.error ?? costsQuery.error,
          "Could not load budgets.",
        )}
        onRetry={() => {
          void budgetsQuery.refetch();
          void costsQuery.refetch();
        }}
      />
    );
  }

  return (
    <div className="space-y-5">
      <PageHeader
        title="Spending"
        subtitle={`${monthLabel(range.from)} (months run on UTC). New month starts ${new Date(utcMonthStart(now, 1)).toISOString().slice(0, 10)}.`}
      />

      {totals.hasUnpriced ? (
        <InlineAlert tone="warning" className="text-sm">
          Some usage has no price reported: {formatTokenCount(totals.unpricedInput)} input and{" "}
          {formatTokenCount(totals.unpricedOutput)} output tokens this month. It is shown as
          tokens, never as $0.00, and it is not counted in any dollar total or budget below.
        </InlineAlert>
      ) : null}

      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold text-[var(--text)]">Company, this month</h2>
            <p
              data-testid="company-spent"
              className="mt-1 text-2xl font-semibold tracking-tight text-[var(--text)] tabular-nums"
            >
              {formatMoneyE7(totals.pricedE7)}
              <span className="ml-2 text-sm font-normal text-[var(--text-muted)]">
                priced spend
                {companyBudget ? ` of ${formatMoneyE7(companyBudget.limit_e7)}` : ""}
              </span>
            </p>
          </div>
          <Button
            size="sm"
            variant={companyBudget ? "secondary" : "primary"}
            onClick={() => setEditing({ scope: "company" })}
          >
            {companyBudget ? (
              <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            )}
            {companyBudget ? "Change budget" : "Set a budget"}
          </Button>
        </div>
        {companyBudget ? (
          <BudgetBar budget={companyBudget} spentE7={totals.pricedE7} label="Company budget" />
        ) : (
          <p className="text-xs text-[var(--text-muted)]">
            No company budget: nothing stops runs on total spend. Set one to get a warning and a stop.
          </p>
        )}
      </Card>

      <section aria-labelledby="agents-spend-heading" className="space-y-2.5">
        <h2 id="agents-spend-heading" className="text-sm font-semibold text-[var(--text)]">
          By agent
        </h2>
        {agents.length === 0 ? (
          <EmptyState
            icon={<Wallet className="h-5 w-5" aria-hidden="true" />}
            title="No agents yet"
            description="Hire an agent first. Each agent can have its own monthly budget."
            action={
              <Link
                to="/agents"
                className="inline-flex min-h-11 items-center text-sm font-medium text-[var(--accent-text)] underline underline-offset-2"
              >
                Go to agents
              </Link>
            }
          />
        ) : (
          <ul className="space-y-2.5">
            {agents.map((agent) => {
              const row = spentByAgent.get(agent.id);
              const budget = agentBudgets.get(agent.id);
              const spent = row?.cost_e7 ?? 0;
              const unpricedTokens =
                (row?.unpriced_input_tokens ?? 0) + (row?.unpriced_output_tokens ?? 0);
              return (
                <li
                  key={agent.id}
                  className="space-y-2.5 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5"
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0">
                      <Link
                        to={`/agents/${agent.id}`}
                        className="text-sm font-semibold break-words text-[var(--text)] hover:text-[var(--accent-text)]"
                      >
                        {agent.name}
                      </Link>
                      <p className="mt-0.5 text-sm text-[var(--text)] tabular-nums">
                        {spent === 0 && unpricedTokens > 0 ? (
                          <span className="text-xs text-[var(--text-muted)]">
                            no priced usage
                            {budget ? ` (budget ${formatMoneyE7(budget.limit_e7)})` : ""}
                          </span>
                        ) : (
                          <>
                            {formatMoneyE7(spent)}{" "}
                            <span className="text-xs text-[var(--text-muted)]">
                              priced
                              {budget ? ` of ${formatMoneyE7(budget.limit_e7)}` : ""}
                            </span>
                          </>
                        )}
                      </p>
                      {unpricedTokens > 0 ? (
                        <p className="text-xs text-[var(--text-muted)] tabular-nums">
                          no price reported: {formatTokenCount(row?.unpriced_input_tokens ?? 0)}{" "}
                          in / {formatTokenCount(row?.unpriced_output_tokens ?? 0)} out tokens
                        </p>
                      ) : null}
                    </div>
                    <Button
                      size="sm"
                      variant="secondary"
                      aria-label={`${budget ? "Change" : "Set"} budget for ${agent.name}`}
                      onClick={() => setEditing({ scope: "agent", agent })}
                    >
                      {budget ? (
                        <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                      ) : (
                        <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                      )}
                      {budget ? "Change budget" : "Set a budget"}
                    </Button>
                  </div>
                  {budget ? (
                    <BudgetBar
                      budget={budget}
                      spentE7={spent}
                      label={`${agent.name}'s budget`}
                    />
                  ) : (
                    <p className="text-xs text-[var(--text-muted)]">
                      No budget of its own.
                      {companyBudget ? " The company budget still applies." : ""}
                    </p>
                  )}
                  {agent.budget_blocked ? (
                    <p className="flex items-start gap-1.5 rounded-lg border border-[var(--warning)]/35 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--text)]">
                      <PauseOctagon
                        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--warning)]"
                        aria-hidden="true"
                      />
                      <span>
                        Held by a budget. Runs resume when the month rolls over, or when you raise
                        or remove the budget, or lower the amount held back per run.
                      </span>
                    </p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section aria-labelledby="incidents-heading" className="space-y-2.5">
        <h2 id="incidents-heading" className="text-sm font-semibold text-[var(--text)]">
          Budget incidents
        </h2>
        {incidents.length === 0 ? (
          <p className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--surface)] px-4 py-6 text-center text-sm text-[var(--text-muted)]">
            No warnings or stops yet. One is recorded when spend reaches a warning point or a
            limit.
          </p>
        ) : (
          <ul className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
            {incidents.map((incident) => (
              <li key={incident.id} className="px-3.5 py-3 text-sm">
                <p className="font-medium text-[var(--text)]">{INCIDENT_LABELS[incident.kind]}</p>
                <p className="mt-0.5 text-xs text-[var(--text-muted)] tabular-nums">
                  {incidentSubject(incident.budgetId, incident.agentId)} · {incident.month} ·{" "}
                  {formatTimestamp(incident.at)}
                  {incident.kind === "blocked" && incident.agentId
                    ? ` · ${agentsById.get(incident.agentId)?.name ?? "an agent"} held`
                    : ""}
                </p>
              </li>
            ))}
          </ul>
        )}
      </section>

      {activeCompanyId && editing ? (
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) setEditing(null);
          }}
          title={`${editingBudget ? "Change" : "Set"} budget: ${
            editing.scope === "company" ? "company" : editing.agent.name
          }`}
        >
          <BudgetForm
            key={`${editing.scope}-${editing.scope === "agent" ? editing.agent.id : "company"}`}
            companyId={activeCompanyId}
            scope={editing.scope}
            {...(editing.scope === "agent" ? { agentId: editing.agent.id } : {})}
            subject={editing.scope === "company" ? "the whole company" : editing.agent.name}
            budget={editingBudget}
            onDone={() => setEditing(null)}
          />
        </Sheet>
      ) : null}
    </div>
  );
}
