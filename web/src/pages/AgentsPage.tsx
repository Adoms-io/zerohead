import { useEffect, useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { useArchivedAgents, useCostsSummary, useCreateAgent, useHarnesses, useOpenRouterStatus } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentOnboarding, hasIndependentAgents, hasOpenRouter } from "../api/serverInfo";
import { AgentFace } from "../components/AgentFace";
import { AgentForm } from "../components/AgentForm";
import { NewAgentDialog } from "../components/NewAgentDialog";
import { Sheet } from "../components/Sheet";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { ErrorState, OfflineState } from "../components/ui";
import { ADAPTER_LABELS } from "../lib/format";
import {
  agentBudget,
  archivedDeletedOn,
  leadsWords,
  onTheirOwn,
  roleWords,
  spendWords,
  spentByAgent,
  teamCounts,
  teamRows,
  teamSentence,
} from "../lib/team";
import type { AgentLine } from "../lib/agentsState";
import type { Agent } from "../api/types";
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
  const [searchParams] = useSearchParams();
  const { confirmLeave } = useUnsavedGuard();
  const createAgent = useCreateAgent();
  const tools = useHarnesses();
  const openRouter = useOpenRouterStatus();
  const { state, rows } = useAgentLines(companyId);
  const month = useThisMonth();
  const costs = useCostsSummary(companyId, month, "agent");
  const archived = useArchivedAgents(companyId).data ?? [];

  const useOnboardDialog = hasAgentOnboarding(connection.server);
  const [createMode, setCreateMode] = useState<"closed" | "dialog" | "sheet">("closed");
  const openNewAgent = () => setCreateMode(useOnboardDialog ? "dialog" : "sheet");

  useEffect(() => {
    const flag = location.state as { openNewAgent?: boolean } | null;
    if (flag?.openNewAgent || searchParams.get("new") === "1") {
      setCreateMode(useOnboardDialog ? "dialog" : "sheet");
      void navigate("/agents", { replace: true, state: null });
    }
  }, [location.state, searchParams, navigate, useOnboardDialog]);

  const agents = state.agents;
  // The first answer of the agents' state is what the title waits for.
  const loaded = state.result !== null;
  const offline = !loaded && !state.failed && connection.state !== "connected";
  const outline = useMemo(() => teamRows(agents), [agents]);
  const own = useMemo(() => onTheirOwn(agents), [agents]);
  const lineOf = useMemo(() => new Map(rows.map((r) => [r.agent.id, r.line])), [rows]);
  const spent = useMemo(() => spentByAgent(costs.data ?? []), [costs.data]);
  const sentence = loaded ? teamSentence(teamCounts(rows)) : null;
  let sub: string | undefined = sentence?.sub;
  if (!loaded && !offline && !state.failed) sub = "Loading your team.";
  if (offline) sub = "Not connected to zerohead yet, so there is nothing to show.";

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
              <button type="button" className="btn btn-main" onClick={openNewAgent}>
                New agent
              </button>
            </div>
          </header>

          {offline ? (
            <OfflineState resource="agents" onReconnect={reconnectNow} />
          ) : state.failed && !loaded ? (
            <ErrorState message="Could not load your team." onRetry={state.retry} />
          ) : loaded && outline.length > 0 ? (
            <ul className="tree" aria-label="Your team">
              <li>
                <div className="tree-row">
                  <span className="you-mark">You</span>
                  <span className="tree-note">The owner. Approvals and budgets end with you.</span>
                </div>
              </li>
              {outline.map(({ agent, depth, manager, reports }) => (
                <li key={agent.id}>
                  <AgentRow
                    agent={agent}
                    depth={depth + 1}
                    role={roleWords(agent.title, manager ? `Reports to ${manager.name}.` : null, leadsWords(reports))}
                    line={lineOf.get(agent.id)}
                    spend={spendWords(spent.get(agent.id), agentBudget(agent.id, state.budgets.budgets))}
                  />
                </li>
              ))}
            </ul>
          ) : null}

          {loaded && own.length > 0 ? (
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

      <NewAgentDialog
        open={createMode === "dialog"}
        onOpenChange={(open) => setCreateMode(open ? "dialog" : "closed")}
        companyId={companyId}
        agents={agents}
        harnesses={tools.data}
        harnessesFailed={tools.isError}
        onRetryHarnesses={() => void tools.refetch()}
        submitting={createAgent.isPending}
        onCreate={(params) => createAgent.mutateAsync(params)}
        onMoreSettings={() => setCreateMode("sheet")}
        canWorkOnItsOwn={hasIndependentAgents(connection.server)}
        openRouter={hasOpenRouter(connection.server) ? { keySet: openRouter.data?.key.set } : undefined}
      />
      <Sheet
        open={createMode === "sheet"}
        onOpenChange={(open) =>
          open ? setCreateMode("sheet") : confirmLeave(() => setCreateMode("closed"))
        }
        title="New agent"
        description="Configure the agent's role, adapter and reporting line."
      >
        <AgentForm
          companyId={companyId}
          agents={agents}
          submitting={createAgent.isPending}
          onCreate={async (params) => {
            await createAgent.mutateAsync(params);
            setCreateMode("closed");
          }}
          onCancel={() => setCreateMode("closed")}
          canWorkOnItsOwn={hasIndependentAgents(connection.server)}
          openRouter={hasOpenRouter(connection.server) ? { keySet: openRouter.data?.key.set } : undefined}
        />
      </Sheet>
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
