import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { AlertOctagon, Pencil, Plus, Wallet } from "lucide-react";
import {
  useAcknowledgeSpendFault,
  useAgents,
  useBudgetIncidents,
  useBudgets,
  useCostsSummary,
  useKnownAgents,
  useTeams,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasTeamBudgets } from "../api/serverInfo";
import { isApiError, type Agent, type SpendFault, type Team } from "../api/types";
import { BudgetBar } from "../components/governance/BudgetBar";
import { HoldNotice } from "../components/governance/HoldNotice";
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
  agentHolds,
  formatTokenCount,
  incidentAmountsSummary,
  incidentBudgetLabel,
  periodRange,
  totalCosts,
  utcMonthStart,
} from "../lib/governance";
import { formatMoneyE7, sumE7 } from "../lib/money";
import { teamPath, teamPeople, teamsInOrder } from "../lib/teams";

type Editing =
  | { scope: "company" }
  | { scope: "agent"; agent: Agent }
  | { scope: "team"; team: Team }
  | null;

function monthLabel(ms: number): string {
  return new Date(ms).toLocaleString("en-US", {
    month: "long",
    year: "numeric",
    timeZone: "UTC",
  });
}

function SpendFaultBanner({
  companyId,
  fault,
}: {
  companyId: string;
  fault: SpendFault;
}) {
  const acknowledge = useAcknowledgeSpendFault();
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setConfirming(false);
    setError(null);
  }, [companyId, fault.raised_at, fault.detail]);

  async function confirmAcknowledge() {
    setError(null);
    try {
      await acknowledge.mutateAsync({ company_id: companyId });
      setConfirming(false);
    } catch (err) {
      if (isApiError(err) && err.code === "conflict") {
        setError("This fault was already acknowledged.");
        setConfirming(false);
      } else {
        setError(formatErrorMessage(err, "Could not acknowledge the fault."));
      }
    }
  }

  return (
    <div
      role="alert"
      data-testid="spend-fault-banner"
      className="space-y-3 rounded-xl border border-[var(--warning)]/40 bg-[var(--warning-soft)] p-4 text-sm text-[var(--text)]"
    >
      <div className="flex items-start gap-2">
        <AlertOctagon
          className="mt-0.5 h-5 w-5 shrink-0 text-[var(--warning)]"
          aria-hidden="true"
        />
        <div className="min-w-0 space-y-1">
          <h2 className="font-semibold text-[var(--text)]">
            Spend could not be recorded
          </h2>
          <p className="text-xs text-[var(--text-secondary)]">
            No new run will start in this company until you acknowledge this fault.
            Missing spend is not reconstructed.
          </p>
          <p className="font-mono text-xs break-words text-[var(--text)]">
            {fault.detail}
          </p>
          <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-[var(--text-muted)] tabular-nums">
            <span>Raised {formatTimestamp(fault.raised_at)}</span>
            {fault.run_id ? (
              <Link
                to={`/runs/${fault.run_id}`}
                className="inline-flex min-h-11 items-center font-medium text-[var(--accent-text)] underline underline-offset-2 sm:min-h-0"
              >
                Open run
              </Link>
            ) : null}
          </p>
        </div>
      </div>

      {error ? <InlineAlert>{error}</InlineAlert> : null}

      {!confirming ? (
        <div>
          <Button
            size="sm"
            variant="danger"
            onClick={() => {
              setError(null);
              setConfirming(true);
            }}
          >
            Acknowledge
          </Button>
        </div>
      ) : (
        <div
          role="group"
          aria-label="Confirm acknowledging the spend fault"
          className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] p-3"
        >
          <p className="text-xs text-[var(--text)]">
            Acknowledge this fault and allow runs to start again? Missing spend from the failed
            record is not reconstructed and will stay missing from the month&apos;s total.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              variant="ghost"
              disabled={acknowledge.isPending}
              onClick={() => setConfirming(false)}
            >
              Cancel
            </Button>
            <Button
              size="sm"
              variant="danger"
              disabled={acknowledge.isPending}
              onClick={() => void confirmAcknowledge()}
            >
              {acknowledge.isPending ? "Acknowledging…" : "Confirm acknowledge"}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

export function BudgetsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const now = Date.now();
  const range = useMemo(() => periodRange("this_month", now), [now]);
  const budgetsQuery = useBudgets(activeCompanyId);
  const costsQuery = useCostsSummary(activeCompanyId, range, "agent");
  const agentsQuery = useAgents(activeCompanyId);
  // Incidents are records: they name an archived or deleted agent too.
  const knownQuery = useKnownAgents(activeCompanyId);
  const incidentsQuery = useBudgetIncidents(activeCompanyId, 25);
  const teamsQuery = useTeams(activeCompanyId);
  const teamBudgets = hasTeamBudgets(connection.server);
  const teams = teamBudgets ? (teamsQuery.data ?? []) : [];

  const [editing, setEditing] = useState<Editing>(null);

  const budgets = budgetsQuery.data?.budgets ?? [];
  const fault = budgetsQuery.data?.fault ?? null;
  const agents = agentsQuery.data ?? [];
  const rows = costsQuery.data ?? [];
  const companyBudget = budgets.find((b) => b.scope === "company");
  const agentBudgets = new Map(
    budgets.filter((b) => b.scope === "agent").map((b) => [b.agent_id ?? "", b]),
  );
  const teamBudgetsById = new Map(
    budgets.filter((b) => b.scope === "team").map((b) => [b.team_id ?? "", b]),
  );
  const teamsById = new Map(teams.map((t) => [t.id, t]));
  const spentByAgent = new Map(rows.map((r) => [r.agent_id ?? "", r]));
  const totals = totalCosts(rows);
  const agentsById = new Map((knownQuery.data ?? agents).map((a) => [a.id, a]));
  const incidents = useMemo(
    () => incidentsQuery.data?.pages.flatMap((p) => p.incidents) ?? [],
    [incidentsQuery.data],
  );

  const isOfflineUnloaded =
    budgetsQuery.data === undefined &&
    !budgetsQuery.isError &&
    connection.state !== "connected";

  const editingBudget =
    editing?.scope === "company"
      ? companyBudget
      : editing?.scope === "team"
        ? teamBudgetsById.get(editing.team.id)
        : editing
          ? agentBudgets.get(editing.agent.id)
          : undefined;
  const editingName =
    editing?.scope === "team" ? editing.team.name : editing?.scope === "agent" ? editing.agent.name : "";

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

  const companyOnlyUnpriced =
    totals.pricedE7 === 0 && !totals.hasEstimated && totals.hasUnpriced;

  return (
    <div className="space-y-5">
      <PageHeader
        title="Spending"
        subtitle={`${monthLabel(range.from)} (months run on UTC). New month starts ${new Date(utcMonthStart(now, 1)).toISOString().slice(0, 10)}.`}
      />

      {activeCompanyId && fault ? (
        <SpendFaultBanner companyId={activeCompanyId} fault={fault} />
      ) : null}

      {totals.hasUnpriced ? (
        <InlineAlert tone="warning" className="text-sm">
          Some usage has no price reported: {formatTokenCount(totals.unpricedInput)} input and{" "}
          {formatTokenCount(totals.unpricedOutput)} output tokens this month. It is shown as
          tokens, never as $0.00, and it is not counted in any dollar total or budget below.
        </InlineAlert>
      ) : null}

      {totals.hasEstimated ? (
        <InlineAlert
          tone="warning"
          className="text-sm"
          data-testid="estimates-notice"
        >
          Estimates ({formatMoneyE7(totals.estimatedE7)}) come from runs that ended without
          reporting usage. They are shown separately from priced spend and counted against budgets
          below.
        </InlineAlert>
      ) : null}

      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="min-w-0">
            <h2 className="text-sm font-semibold text-[var(--text)]">Company, this month</h2>
            <p
              data-testid="company-spent"
              className="mt-1 text-2xl font-semibold tracking-tight text-[var(--text)] tabular-nums"
            >
              {companyOnlyUnpriced ? (
                <span className="text-base font-medium text-[var(--text-muted)]">
                  no priced usage
                  {companyBudget ? ` (budget ${formatMoneyE7(companyBudget.limit_e7)})` : ""}
                </span>
              ) : (
                <>
                  {totals.pricedE7 === 0 && totals.hasUnpriced
                    ? "no priced usage"
                    : formatMoneyE7(totals.pricedE7)}
                  <span className="ml-2 text-sm font-normal text-[var(--text-muted)]">
                    {totals.pricedE7 === 0 && totals.hasUnpriced ? "" : "priced spend"}
                    {companyBudget ? ` of ${formatMoneyE7(companyBudget.limit_e7)}` : ""}
                  </span>
                </>
              )}
            </p>
            {totals.hasEstimated ? (
              <p
                data-testid="company-estimated"
                className="mt-0.5 text-xs text-[var(--text-secondary)] tabular-nums"
              >
                + {formatMoneyE7(totals.estimatedE7)} estimated (
                {formatMoneyE7(totals.countedE7)} counted against budget)
              </p>
            ) : null}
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
          <BudgetBar
            budget={companyBudget}
            spentE7={totals.countedE7}
            label="Company budget"
          />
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
              const priced = row?.cost_e7 ?? 0;
              const estimated = row?.estimated_cost_e7 ?? 0;
              const counted = sumE7([priced, estimated]);
              const unpricedTokens =
                (row?.unpriced_input_tokens ?? 0) + (row?.unpriced_output_tokens ?? 0);
              const spendingHolds = agentHolds(agent, now, 0).filter(
                (h) =>
                  h.rule === "spend_fault" ||
                  h.rule === "budget" ||
                  h.rule === "budget_reserved" ||
                  h.rule === "unknown",
              );
              const onlyUnpriced = priced === 0 && estimated === 0 && unpricedTokens > 0;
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
                        {onlyUnpriced ? (
                          <span className="text-xs text-[var(--text-muted)]">
                            no priced usage
                            {budget ? ` (budget ${formatMoneyE7(budget.limit_e7)})` : ""}
                          </span>
                        ) : (
                          <>
                            {priced === 0 && unpricedTokens > 0
                              ? "no priced usage"
                              : formatMoneyE7(priced)}{" "}
                            <span className="text-xs text-[var(--text-muted)]">
                              {priced === 0 && unpricedTokens > 0 ? "" : "priced"}
                              {budget ? ` of ${formatMoneyE7(budget.limit_e7)}` : ""}
                            </span>
                          </>
                        )}
                      </p>
                      {estimated > 0 ? (
                        <p className="text-xs text-[var(--text-secondary)] tabular-nums">
                          + {formatMoneyE7(estimated)} estimated
                        </p>
                      ) : null}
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
                      spentE7={counted}
                      label={`${agent.name}'s budget`}
                    />
                  ) : (
                    <p className="text-xs text-[var(--text-muted)]">
                      No budget of its own.
                      {companyBudget ? " The company budget still applies." : ""}
                    </p>
                  )}
                  {spendingHolds.length > 0 ? (
                    <HoldNotice holds={spendingHolds} compact omitLinkTo="/budgets" />
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {teams.length > 0 ? (
        <section aria-labelledby="teams-spend-heading" className="space-y-2.5">
          <h2 id="teams-spend-heading" className="text-sm font-semibold text-[var(--text)]">
            By team
          </h2>
          <ul className="space-y-2.5">
            {teamsInOrder(agents, teams).map(({ team }) => {
              const people = teamPeople(team.id, agents, teams);
              const budget = teamBudgetsById.get(team.id);
              const counted = sumE7(
                people.flatMap((a) => {
                  const r = spentByAgent.get(a.id);
                  return [r?.cost_e7 ?? 0, r?.estimated_cost_e7 ?? 0];
                }),
              );
              const name = teamPath(team, teams);
              return (
                <li
                  key={team.id}
                  className="space-y-2.5 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5"
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-sm font-semibold break-words text-[var(--text)]">{name}</p>
                      <p className="mt-0.5 text-sm text-[var(--text)] tabular-nums">
                        {formatMoneyE7(counted)}{" "}
                        <span className="text-xs text-[var(--text-muted)]">
                          counted{budget ? ` of ${formatMoneyE7(budget.limit_e7)}` : ""} ·{" "}
                          {people.length === 1 ? "1 agent" : `${people.length} agents`}, with its teams
                        </span>
                      </p>
                    </div>
                    <Button
                      size="sm"
                      variant="secondary"
                      aria-label={`${budget ? "Change" : "Set"} budget for ${team.name}`}
                      onClick={() => setEditing({ scope: "team", team })}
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
                    <BudgetBar budget={budget} spentE7={counted} label={`${team.name}'s budget`} />
                  ) : (
                    <p className="text-xs text-[var(--text-muted)]">
                      No team budget. Its people's own budgets and the company's still apply.
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}

      <section aria-labelledby="incidents-heading" className="space-y-2.5">
        <h2 id="incidents-heading" className="text-sm font-semibold text-[var(--text)]">
          Budget incidents
        </h2>
        {incidentsQuery.isLoading ? (
          <LoadingState label="Loading incidents…" />
        ) : incidentsQuery.isError ? (
          <ErrorState
            message={formatErrorMessage(
              incidentsQuery.error,
              "Could not load budget incidents.",
            )}
            onRetry={() => void incidentsQuery.refetch()}
          />
        ) : incidents.length === 0 ? (
          <p className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--surface)] px-4 py-6 text-center text-sm text-[var(--text-muted)]">
            No warnings or stops yet. One is recorded when spend reaches a warning point or a
            limit.
          </p>
        ) : (
          <>
            <ul className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
              {incidents.map((incident) => (
                <li key={incident.id} className="px-3.5 py-3 text-sm">
                  <p className="font-medium text-[var(--text)]">
                    {INCIDENT_LABELS[incident.kind]}
                  </p>
                  <p className="mt-0.5 text-xs text-[var(--text-secondary)] tabular-nums">
                    {incidentAmountsSummary(incident)}
                  </p>
                  <p className="mt-0.5 text-xs text-[var(--text-muted)] tabular-nums">
                    {incidentBudgetLabel(incident, agentsById, teamsById)} · {incident.month} ·{" "}
                    {formatTimestamp(incident.created_at)}
                    {incident.kind === "blocked" && incident.agent_id
                      ? ` · ${agentsById.get(incident.agent_id)?.name ?? "an agent"} held`
                      : ""}
                  </p>
                </li>
              ))}
            </ul>
            {incidentsQuery.hasNextPage ? (
              <div className="flex justify-center">
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={incidentsQuery.isFetchingNextPage}
                  onClick={() => void incidentsQuery.fetchNextPage()}
                >
                  {incidentsQuery.isFetchingNextPage ? "Loading…" : "Load older"}
                </Button>
              </div>
            ) : null}
          </>
        )}
      </section>

      {activeCompanyId && editing ? (
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) setEditing(null);
          }}
          title={`${editingBudget ? "Change" : "Set"} budget: ${
            editing.scope === "company" ? "company" : editingName
          }`}
        >
          <BudgetForm
            key={`${editing.scope}-${editing.scope === "agent" ? editing.agent.id : editing.scope === "team" ? editing.team.id : "company"}`}
            companyId={activeCompanyId}
            scope={editing.scope}
            {...(editing.scope === "agent" ? { agentId: editing.agent.id } : {})}
            {...(editing.scope === "team" ? { teamId: editing.team.id } : {})}
            subject={
              editing.scope === "company"
                ? "the whole company"
                : editing.scope === "team"
                  ? `the people of ${editing.team.name} and its teams`
                  : editing.agent.name
            }
            budget={editingBudget}
            onDone={() => setEditing(null)}
          />
        </Sheet>
      ) : null}
    </div>
  );
}
