import { useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import {
  useArchivedAgents,
  useCostsSummary,
  useCreateAgent,
  useCreateTeam,
  useDeleteTeam,
  useHarnesses,
  useOpenRouterModels,
  useOpenRouterStatus,
  useProjects,
  useRefreshOpenRouterModels,
  useTeams,
  useUpdateTeam,
} from "../api/hooks";
import { useApi } from "../api/provider";
import {
  hasAgentOnboarding,
  hasAgentProjects,
  hasHarnesses,
  hasIndependentAgents,
  hasModelCatalog,
  hasOpenRouter,
  hasPausedCreate,
  hasTeamBudgets,
  hasTeams,
} from "../api/serverInfo";
import { AgentFace } from "../components/AgentFace";
import { NewAgentDialog } from "../components/NewAgentDialog";
import { TeamDelegationFlow } from "../components/team/TeamDelegationFlow";
import { TeamSheet } from "../components/TeamSheet";
import { ErrorState, OfflineState } from "../components/ui";
import { ADAPTER_LABELS } from "../lib/format";
import { buildOrgFlow, parseTeamView, type TeamView } from "../lib/orgFlow";
import {
  agentBudget,
  archivedDeletedOn,
  leadsWords,
  onTheirOwn,
  roleWords,
  spendWords,
  spentByAgent,
  teamCounts,
  teamSentence,
} from "../lib/team";
import { teamOutline, teamPeople, teamRowWords } from "../lib/teams";
import { formatMoneyE7, sumE7 } from "../lib/money";
import type { AgentLine } from "../lib/agentsState";
import type { Agent, Budget, Team } from "../api/types";
import { useAgentLines } from "../lib/useAgentRows";
import { useThisMonth } from "../lib/useNow";

/**
 * Team: one sentence that says the state of the team, then the org tree as an outline. Each row
 * is an agent: its face, name and role, what it does now (the sidebar's words), its tool and
 * what it has spent against its budget. A row opens the agent's page, where Run now, pause and
 * the settings are.
 */
export function AgentsPage() {
  const { activeCompanyId: companyId, connection, reconnectNow } = useApi();
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const view = parseTeamView(searchParams.get("view"));
  const outlineTabRef = useRef<HTMLButtonElement | null>(null);
  const flowTabRef = useRef<HTMLButtonElement | null>(null);
  const createAgent = useCreateAgent();
  const tools = useHarnesses();
  const projectsQuery = useProjects(
    hasAgentProjects(connection.server) ? companyId : null,
  );
  const openRouter = useOpenRouterStatus();
  const openRouterModels = useOpenRouterModels();
  const refreshOpenRouterModels = useRefreshOpenRouterModels();
  const { state, rows, now, tasks } = useAgentLines(companyId);
  const month = useThisMonth();
  const costs = useCostsSummary(companyId, month, "agent");
  const archived = useArchivedAgents(companyId).data ?? [];

  const teamsQuery = useTeams(companyId);
  const teams = useMemo(() => teamsQuery.data ?? [], [teamsQuery.data]);
  const createTeam = useCreateTeam();
  const updateTeam = useUpdateTeam();
  const deleteTeam = useDeleteTeam();
  const canTeam = hasTeams(connection.server);
  // The team sheet: `null` closed, `"new"` New team, or the team being changed.
  const [teamSheet, setTeamSheet] = useState<Team | "new" | null>(null);

  // New agent is always the steps (`plan/16`): there is no other way to make one.
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    const flag = location.state as { openNewAgent?: boolean } | null;
    if (flag?.openNewAgent || searchParams.get("new") === "1") {
      setCreating(true);
      void navigate("/agents", { replace: true, state: null });
    }
  }, [location.state, searchParams, navigate]);

  const agents = state.agents;
  // The first answer of the agents' state is what the title waits for.
  const loaded = state.result !== null;
  const offline = !loaded && !state.failed && connection.state !== "connected";
  const outline = useMemo(() => teamOutline(agents, teams), [agents, teams]);
  const own = useMemo(() => onTheirOwn(agents), [agents]);
  const lineOf = useMemo(() => new Map(rows.map((r) => [r.agent.id, r.line])), [rows]);
  const orgFlow = useMemo(
    () =>
      view === "flow"
        ? buildOrgFlow({
            agents,
            teams,
            tasks: tasks ?? [],
            linesByAgentId: lineOf,
            runs: state.runs,
            approvals: state.approvals,
            unseenFailed: state.unseenFailed,
            teamTasks: state.teamTasks,
            now,
          })
        : null,
    [view, agents, teams, tasks, lineOf, state.runs, state.approvals, state.unseenFailed, state.teamTasks, now],
  );
  const spent = useMemo(() => spentByAgent(costs.data ?? []), [costs.data]);
  const sentence = loaded ? teamSentence(teamCounts(rows)) : null;
  let sub: string | undefined = sentence?.sub;
  if (!loaded && !offline && !state.failed) sub = "Loading your team.";
  if (offline) sub = "Not connected to zerohead yet, so there is nothing to show.";

  function selectView(next: TeamView) {
    const updated = new URLSearchParams(searchParams);
    if (next === "flow") updated.set("view", "flow");
    else updated.delete("view");
    setSearchParams(updated, { replace: false });
  }

  function onViewKeyDown(e: KeyboardEvent<HTMLButtonElement>, current: TeamView) {
    let target: TeamView | null = null;
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      target = current === "outline" ? "flow" : "outline";
    } else if (e.key === "Home") {
      target = "outline";
    } else if (e.key === "End") {
      target = "flow";
    }
    if (!target) return;
    e.preventDefault();
    selectView(target);
    if (target === "flow") flowTabRef.current?.focus();
    else outlineTabRef.current?.focus();
  }

  const hasTeamContent = loaded && (outline.length > 0 || own.length > 0);

  if (!companyId) return null;

  return (
    <div className="home team-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              <h1 className="say">
                {sentence ? (
                  <>
                    {sentence.before}
                    {sentence.underlined ? <u>{sentence.underlined}</u> : null}
                    {sentence.after}
                  </>
                ) : state.failed ? (
                  "Team"
                ) : (
                  "One moment."
                )}
              </h1>
              {sub ? <p className="sub">{sub}</p> : null}
            </div>
            <div className="top-acts">
              {canTeam ? (
                <button type="button" className="btn btn-plain" onClick={() => setTeamSheet("new")}>
                  New team
                </button>
              ) : null}
              <button type="button" className="btn btn-main" onClick={() => setCreating(true)}>
                New agent
              </button>
            </div>
          </header>

          {hasTeamContent ? (
            <div className="team-views" role="tablist" aria-label="Team view">
              <button
                ref={outlineTabRef}
                id="team-tab-outline"
                type="button"
                role="tab"
                className="filter team-view-tab"
                aria-selected={view === "outline"}
                aria-controls="team-panel-outline"
                tabIndex={view === "outline" ? 0 : -1}
                onClick={() => selectView("outline")}
                onKeyDown={(e) => onViewKeyDown(e, "outline")}
              >
                Outline
              </button>
              <button
                ref={flowTabRef}
                id="team-tab-flow"
                type="button"
                role="tab"
                className="filter team-view-tab"
                aria-selected={view === "flow"}
                aria-controls="team-panel-flow"
                tabIndex={view === "flow" ? 0 : -1}
                onClick={() => selectView("flow")}
                onKeyDown={(e) => onViewKeyDown(e, "flow")}
              >
                Delegation flow
              </button>
            </div>
          ) : null}

          {offline ? (
            <OfflineState resource="agents" onReconnect={reconnectNow} />
          ) : state.failed && !loaded ? (
            <ErrorState message="Could not load your team." onRetry={state.retry} />
          ) : hasTeamContent && view === "flow" && orgFlow ? (
            <TeamDelegationFlow model={orgFlow} onSelectTeam={setTeamSheet} />
          ) : hasTeamContent ? (
            <div id="team-panel-outline" role="tabpanel" aria-labelledby="team-tab-outline">
              {outline.length > 0 ? (
                <ul className="tree" aria-label="Your team">
                  <li>
                    <div className="tree-row">
                      <span className="you-mark">You</span>
                      <span className="tree-note">The owner. Approvals and budgets end with you.</span>
                    </div>
                  </li>
                  {outline.map((row) =>
                    row.kind === "team" ? (
                      <li key={`team-${row.team.id}`}>
                        <button
                          type="button"
                          className="tree-row team-row"
                          data-depth={Math.min(row.depth + 1, 4)}
                          aria-label={`Team ${row.team.name}: ${teamRowWords(row.members, row.underAgent, row.insideTeam)}`}
                          onClick={() => setTeamSheet(row.team)}
                        >
                          <span className="team-mark" aria-hidden="true">
                            {row.team.name.charAt(0).toUpperCase()}
                          </span>
                          <span className="tree-main">
                            <b>{row.team.name}</b>
                            <span className="role">{teamRowWords(row.members, row.underAgent, row.insideTeam)}</span>
                          </span>
                        </button>
                      </li>
                    ) : (
                      <li key={row.agent.id}>
                        <AgentRow
                          agent={row.agent}
                          depth={row.depth + 1}
                          role={roleWords(
                            row.agent.title,
                            row.manager ? `Reports to ${row.manager.name}.` : null,
                            leadsWords(row.reports),
                          )}
                          line={lineOf.get(row.agent.id)}
                          spend={spendWords(spent.get(row.agent.id), agentBudget(row.agent.id, state.budgets.budgets))}
                        />
                      </li>
                    ),
                  )}
                </ul>
              ) : null}

              {own.length > 0 ? (
                <section aria-labelledby="own-title" data-testid="on-their-own">
                  <h2 className="label" id="own-title">
                    On their own
                  </h2>
                  <ul className="tree" aria-labelledby="own-title">
                    {own.map((agent) => (
                      <li key={agent.id}>
                        <AgentRow
                          agent={agent}
                          role={roleWords(agent.title, "Works for you, with its own memory.", null)}
                          line={lineOf.get(agent.id)}
                          spend={spendWords(spent.get(agent.id), agentBudget(agent.id, state.budgets.budgets))}
                        />
                      </li>
                    ))}
                  </ul>
                </section>
              ) : null}
            </div>
          ) : null}

          {archived.length > 0 ? (
            <details className="task-details archived-agents">
              <summary>Archived ({archived.length})</summary>
              <ul className="tree" aria-label="Archived agents">
                {archived.map((agent) => (
                  <li key={agent.id}>
                    <Link to={`/agents/${agent.id}`} className="tree-row">
                      <AgentFace name={agent.name} ring={null} />
                      <span className="tree-main">
                        <b>{agent.name}</b>
                        <span className="role">{roleWords(agent.title)}</span>
                      </span>
                      <span className="doing">
                        Deleted for good on {archivedDeletedOn(agent.archived_at ?? 0)}
                      </span>
                      <span className="tree-end">{ADAPTER_LABELS[agent.adapter]}</span>
                    </Link>
                  </li>
                ))}
              </ul>
            </details>
          ) : null}
        </div>
      </div>

      {canTeam ? (
        <TeamSheet
          open={teamSheet !== null}
          team={teamSheet === "new" ? null : teamSheet}
          agents={agents}
          teams={teams}
          onClose={() => setTeamSheet(null)}
          onCreate={(name, place) => createTeam.mutateAsync({ company_id: companyId, name, place })}
          onSave={(team, name, place) =>
            updateTeam.mutateAsync({ company_id: companyId, team_id: team.id, name, place })
          }
          onDelete={(team) => deleteTeam.mutateAsync({ company_id: companyId, team_id: team.id })}
          {...(hasTeamBudgets(connection.server) && teamSheet && teamSheet !== "new"
            ? { budget: teamBudgetWords(teamSheet, agents, teams, spent, state.budgets.budgets) }
            : {})}
        />
      ) : null}

      <NewAgentDialog
        open={creating}
        onOpenChange={setCreating}
        companyId={companyId}
        agents={agents}
        harnesses={tools.data}
        harnessesFailed={tools.isError}
        onRetryHarnesses={() => void tools.refetch()}
        submitting={createAgent.isPending}
        onCreate={(params) => createAgent.mutateAsync(params)}
        introduces={hasAgentOnboarding(connection.server)}
        canWait={hasPausedCreate(connection.server)}
        everyTool={!hasHarnesses(connection.server)}
        canWorkOnItsOwn={hasIndependentAgents(connection.server)}
        projects={projectsQuery.data}
        openRouter={hasOpenRouter(connection.server) ? { keySet: openRouter.data?.key.set } : undefined}
        openRouterCatalog={openRouterModels.data}
        onRefreshOpenRouterModels={
          hasModelCatalog(connection.server) ? () => refreshOpenRouterModels.mutate() : undefined
        }
        refreshingOpenRouterModels={refreshOpenRouterModels.isPending}
      />
    </div>
  );
}

/** One agent's row: face, name and role, what it does now, its tool and its spend. */
function AgentRow({
  agent,
  depth,
  role,
  line,
  spend,
}: {
  agent: Agent;
  depth?: number;
  role: string;
  line: AgentLine | undefined;
  spend: string | null;
}) {
  return (
    <Link
      to={`/agents/${agent.id}`}
      className="tree-row"
      data-depth={depth === undefined ? undefined : Math.min(depth, 4)}
    >
      <AgentFace name={agent.name} ring={line?.ring ?? null} />
      <span className="tree-main">
        <b>{agent.name}</b>
        <span className="role">{role}</span>
      </span>
      <span className="doing" data-you={line?.needsYou ? "true" : undefined}>
        {line?.text ?? ""}
      </span>
      <span className="tree-end">
        {ADAPTER_LABELS[agent.adapter]}
        {spend ? (
          <>
            <br />
            {spend}
          </>
        ) : null}
      </span>
    </Link>
  );
}

/** "Budget: $0.50 of $2.00 this month", or "No budget. $0.50 this month." for a team's sheet. */
function teamBudgetWords(
  team: Team,
  agents: readonly Agent[],
  teams: readonly Team[],
  spent: ReadonlyMap<string, number>,
  budgets: readonly Budget[],
): string {
  const counted = sumE7(teamPeople(team.id, agents, teams).map((a) => spent.get(a.id) ?? 0));
  const budget = budgets.find((b) => b.scope === "team" && b.team_id === team.id);
  return budget
    ? `Budget: ${formatMoneyE7(counted)} of ${formatMoneyE7(budget.limit_e7)} this month`
    : `No budget. ${formatMoneyE7(counted)} this month.`;
}
