import { useEffect, useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { useArchivedAgents, useCostsSummary, useCreateAgent, useHarnesses } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentOnboarding } from "../api/serverInfo";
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
  roleWords,
  spendWords,
  spentByAgent,
  teamCounts,
  teamRows,
  teamSentence,
} from "../lib/team";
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
              {outline.map(({ agent, depth, manager, reports }) => {
                const line = lineOf.get(agent.id);
                const spend = spendWords(spent.get(agent.id), agentBudget(agent.id, state.budgets.budgets));
                const leads = leadsWords(reports);
                return (
                  <li key={agent.id}>
                    <Link
                      to={`/agents/${agent.id}`}
                      className="tree-row"
                      data-depth={Math.min(depth + 1, 4)}
                    >
                      <AgentFace name={agent.name} ring={line?.ring ?? null} />
                      <span className="tree-main">
                        <b>{agent.name}</b>
                        <span className="role">
                          {roleWords(agent.title, manager ? `Reports to ${manager.name}.` : null, leads)}
                        </span>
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
                  </li>
                );
              })}
            </ul>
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
        submitting={createAgent.isPending}
        onCreate={(params) => createAgent.mutateAsync(params)}
        onMoreSettings={() => setCreateMode("sheet")}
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
        />
      </Sheet>
    </div>
  );
}
