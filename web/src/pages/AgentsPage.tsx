import { useEffect, useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { Bot, Clock, Play, Plus } from "lucide-react";
import {
  useAgents,
  useApprovals,
  useCreateAgent,
  useHarnesses,
  useRunAgentNow,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentOnboarding } from "../api/serverInfo";
import type { Agent, AgentId } from "../api/types";
import { AgentForm } from "../components/AgentForm";
import { NewAgentDialog } from "../components/NewAgentDialog";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { AgentStatusBadge } from "../components/Badges";
import { HoldNotice } from "../components/governance/HoldNotice";
import { Sheet } from "../components/Sheet";
import {
  Button,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { ToolNotice } from "../components/ToolNotice";
import { formatErrorMessage } from "../lib/errors";
import { waitingFor } from "../lib/harness";
import { agentHolds, pendingByAgent, runNowErrorMessage } from "../lib/governance";
import {
  ADAPTER_LABELS,
  formatHeartbeat,
  getAdapterConfigRecord,
} from "../lib/format";

interface OrgNode {
  agent: Agent;
  children: OrgNode[];
}

function buildOrgTree(agents: Agent[]): OrgNode[] {
  const byId = new Map<AgentId, OrgNode>(
    agents.map((agent) => [agent.id, { agent, children: [] }]),
  );
  const roots: OrgNode[] = [];
  for (const agent of agents) {
    const node = byId.get(agent.id)!;
    if (agent.reports_to && byId.has(agent.reports_to)) {
      byId.get(agent.reports_to)!.children.push(node);
    } else {
      roots.push(node);
    }
  }
  return roots;
}

export function AgentsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const location = useLocation();
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const agentsQuery = useAgents(activeCompanyId);
  const pendingApprovalsQuery = useApprovals(activeCompanyId, "pending");
  const createAgent = useCreateAgent();
  const { confirmLeave } = useUnsavedGuard();
  const runAgentNow = useRunAgentNow();
  const tools = useHarnesses();

  const useOnboardDialog = hasAgentOnboarding(connection.server);
  const [createMode, setCreateMode] = useState<"closed" | "dialog" | "sheet">("closed");
  const [notice, setNotice] = useState<string | null>(null);
  const [runError, setRunError] = useState<string | null>(null);

  const openNewAgent = () => setCreateMode(useOnboardDialog ? "dialog" : "sheet");

  useEffect(() => {
    const state = location.state as { openNewAgent?: boolean } | null;
    if (state?.openNewAgent || searchParams.get("new") === "1") {
      setCreateMode(useOnboardDialog ? "dialog" : "sheet");
      void navigate("/agents", { replace: true, state: null });
    }
  }, [location.state, searchParams, navigate, useOnboardDialog]);

  const agents = agentsQuery.data ?? [];
  const tree = useMemo(() => buildOrgTree(agents), [agents]);

  const isOfflineUnloaded =
    agentsQuery.data === undefined &&
    !agentsQuery.isError &&
    connection.state !== "connected";

  async function handleRunNow(agent: Agent) {
    if (!activeCompanyId) return;
    setRunError(null);
    setNotice(null);
    try {
      await runAgentNow.mutateAsync({
        company_id: activeCompanyId,
        agent_id: agent.id,
      });
      setNotice(`Wakeup queued for ${agent.name}.`);
    } catch (err) {
      setRunError(runNowErrorMessage(err, `Could not start ${agent.name}.`));
    }
  }

  function renderNode(node: OrgNode, depth: number) {
    const { agent, children } = node;
    const cfg = getAdapterConfigRecord(agent.adapter_config);
    const model = typeof cfg.model === "string" ? cfg.model : null;
    const toolWaiting = waitingFor(agent, tools.data);
    const holds = agentHolds(
      agent,
      Date.now(),
      pendingByAgent(pendingApprovalsQuery.data).get(agent.id) ?? 0,
    );

    return (
      <li key={agent.id} className="space-y-2">
        <div
          style={depth > 0 ? { marginLeft: `${Math.min(depth, 4) * 16}px` } : undefined}
          className={`flex flex-col gap-3 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5 sm:flex-row sm:items-center sm:justify-between ${
            depth > 0 ? "border-l-2 border-l-[var(--accent)]/40" : ""
          }`}
        >
          <Link
            to={`/agents/${agent.id}`}
            className="min-w-0 flex-1 space-y-1 hover:opacity-90"
          >
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-[var(--text)] break-words">
                {agent.name}
              </span>
              <span className="text-xs text-[var(--text-muted)] break-words">
                {agent.title}
              </span>
              <AgentStatusBadge status={agent.status} />
            </div>

            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-[var(--text-muted)]">
              <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-medium text-[var(--text-secondary)]">
                {ADAPTER_LABELS[agent.adapter]}
                {model ? ` · ${model}` : ""}
              </span>
              <span className="inline-flex items-center gap-1">
                <Clock className="h-3 w-3" aria-hidden="true" />
                {formatHeartbeat(agent.heartbeat_interval_s)}
              </span>
              {children.length > 0 ? (
                <span>
                  {children.length} direct report
                  {children.length === 1 ? "" : "s"}
                </span>
              ) : null}
            </div>
          </Link>

          <div className="flex shrink-0 items-center gap-2">
            <Button
              size="sm"
              variant="secondary"
              disabled={agent.status === "paused" || runAgentNow.isPending || Boolean(toolWaiting)}
              onClick={() => void handleRunNow(agent)}
              aria-label={`Run ${agent.name} now`}
            >
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              Run now
            </Button>
          </div>
        </div>

        <ToolNotice adapter={agent.adapter} who={agent.name} className="mt-2" />

        {holds.length > 0 ? (
          <div
            style={depth > 0 ? { marginLeft: `${Math.min(depth, 4) * 16}px` } : undefined}
          >
            <HoldNotice holds={holds} compact />
          </div>
        ) : null}

        {children.length > 0 ? (
          <ul className="space-y-2">
            {children.map((child) => renderNode(child, depth + 1))}
          </ul>
        ) : null}
      </li>
    );
  }

  return (
    <div>
      <PageHeader
        title="Team"
        subtitle={
          agentsQuery.data
            ? `${agents.length} agent${agents.length === 1 ? "" : "s"} in the org tree`
            : undefined
        }
        actions={
          <Button
            variant="primary"
            size="sm"
            onClick={openNewAgent}
          >
            <Plus className="h-4 w-4" aria-hidden="true" />
            New agent
          </Button>
        }
      />

      {notice ? (
        <InlineAlert tone="success" className="mb-3">
          {notice}
        </InlineAlert>
      ) : null}

      {runError ? <InlineAlert className="mb-3">{runError}</InlineAlert> : null}

      {agentsQuery.isLoading ? (
        <LoadingState label="Loading agents…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="agents" onReconnect={reconnectNow} />
      ) : agentsQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(agentsQuery.error, "Could not load agents.")}
          onRetry={() => void agentsQuery.refetch()}
        />
      ) : tree.length === 0 ? (
        <EmptyState
          icon={<Bot className="h-5 w-5" aria-hidden="true" />}
          title="No agents yet"
          description="Hire your first AI agent to pick up tasks and run heartbeat sessions."
          action={
            <Button variant="primary" onClick={openNewAgent}>
              <Plus className="h-4 w-4" aria-hidden="true" />
              Create agent
            </Button>
          }
        />
      ) : (
        <ul aria-label="Agent organization tree" className="space-y-2.5">
          {tree.map((root) => renderNode(root, 0))}
        </ul>
      )}

      {activeCompanyId ? (
        <>
          <NewAgentDialog
            open={createMode === "dialog"}
            onOpenChange={(open) => setCreateMode(open ? "dialog" : "closed")}
            companyId={activeCompanyId}
            agents={agents}
            harnesses={tools.data}
            submitting={createAgent.isPending}
            onCreate={async (params) => {
              await createAgent.mutateAsync(params);
            }}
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
              companyId={activeCompanyId}
              agents={agents}
              submitting={createAgent.isPending}
              onCreate={async (params) => {
                await createAgent.mutateAsync(params);
                setCreateMode("closed");
              }}
              onCancel={() => setCreateMode("closed")}
            />
          </Sheet>
        </>
      ) : null}
    </div>
  );
}
