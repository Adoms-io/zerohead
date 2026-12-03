import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import {
  ArrowLeft,
  Clock,
  PauseCircle,
  Pencil,
  Play,
  PlayCircle,
} from "lucide-react";
import {
  useAgent,
  useAgents,
  useApprovals,
  useCreateTask,
  useProjects,
  useRunAgentNow,
  useRuns,
  useTasks,
  useUpdateAgent,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { AgentForm } from "../components/AgentForm";
import { AgentSettingsView } from "../components/agent/AgentSettingsView";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { AgentStatusBadge, AgentTrustBadge } from "../components/Badges";
import { HoldNotice } from "../components/governance/HoldNotice";
import { Sheet } from "../components/Sheet";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { AgentRunsCard } from "../components/agent/AgentRunsCard";
import { AgentConnectorsCard } from "../components/connectors/AgentConnectorsCard";
import { AgentTasksCard } from "../components/agent/AgentTasksCard";
import {
  Button,
  Card,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
} from "../components/ui";
import { ToolNotice, useToolWaiting } from "../components/ToolNotice";
import { formatErrorMessage } from "../lib/errors";
import { agentHolds, pendingByAgent, runNowErrorMessage } from "../lib/governance";
import {
  ADAPTER_LABELS,
  formatHeartbeat,
  getAdapterConfigRecord,
} from "../lib/format";

export function AgentDetailPage() {
  const { agentId } = useParams<{ agentId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();

  const agentQuery = useAgent(activeCompanyId, agentId ?? null);
  const agentsQuery = useAgents(activeCompanyId);
  const tasksQuery = useTasks(
    activeCompanyId,
    agentId ? { assignee_agent_id: agentId } : undefined,
  );
  const allTasksQuery = useTasks(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);
  const runsQuery = useRuns(
    activeCompanyId,
    agentId ? { agent_id: agentId } : undefined,
  );

  const pendingApprovalsQuery = useApprovals(activeCompanyId, "pending");
  const updateAgent = useUpdateAgent();
  const { confirmLeave } = useUnsavedGuard();
  const runAgentNow = useRunAgentNow();
  const toolWaiting = useToolWaiting(agentQuery.data?.adapter);
  const createTask = useCreateTask();

  const [editOpen, setEditOpen] = useState(false);
  const [taskOpen, setTaskOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const agents = agentsQuery.data ?? [];
  const allTasks = allTasksQuery.data ?? [];
  const projects = projectsQuery.data ?? [];
  const tasksById = useMemo(
    () => new Map(allTasks.map((t) => [t.id, t])),
    [allTasks],
  );

  if (agentQuery.isLoading) {
    return <LoadingState label="Loading agent…" />;
  }

  const agent = agentQuery.data;

  if (!agent && !agentQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        <Link
          to="/agents"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to agents
        </Link>
        <OfflineState resource="this agent" onReconnect={reconnectNow} />
      </div>
    );
  }

  if (agentQuery.isError || !agent || !activeCompanyId) {
    return (
      <div className="space-y-4">
        <Link
          to="/agents"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to agents
        </Link>
        <ErrorState
          title="Could not load agent"
          message={formatErrorMessage(agentQuery.error, "This agent may not exist.")}
          onRetry={() => void agentQuery.refetch()}
        />
      </div>
    );
  }

  const manager = agent.reports_to
    ? agents.find((a) => a.id === agent.reports_to) ?? null
    : null;
  const directReports = agents.filter((a) => a.reports_to === agent.id);
  const cfg = getAdapterConfigRecord(agent.adapter_config);
  const model = typeof cfg.model === "string" ? cfg.model : null;
  const assignedTasks = tasksQuery.data ?? [];
  const runs = runsQuery.data ?? [];

  const writtenByAgent = (() => {
    const author = agent.instructions_author;
    if (!agent.instructions || !author?.startsWith("agent:")) return null;
    const authorId = author.slice("agent:".length);
    const authorName =
      authorId === agent.id
        ? agent.name
        : (agents.find((a) => a.id === authorId)?.name ?? agent.name);
    const at = agent.instructions_updated_at ?? agent.updated_at;
    const date = new Date(at).toLocaleDateString("en-GB", {
      day: "numeric",
      month: "long",
      year: "numeric",
    });
    return { name: authorName, date };
  })();

  async function toggleStatus() {
    if (!activeCompanyId || !agent) return;
    setActionError(null);
    setNotice(null);
    const next = agent.status === "active" ? "paused" : "active";
    try {
      await updateAgent.mutateAsync({
        company_id: activeCompanyId,
        agent_id: agent.id,
        status: next,
      });
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not update agent status."));
    }
  }

  async function handleRunNow() {
    if (!activeCompanyId || !agent) return;
    setActionError(null);
    setNotice(null);
    try {
      await runAgentNow.mutateAsync({
        company_id: activeCompanyId,
        agent_id: agent.id,
      });
      setNotice(`Wakeup queued for ${agent.name}.`);
    } catch (err) {
      setActionError(runNowErrorMessage(err, "Could not run agent."));
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to="/agents"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Agents
        </Link>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            variant="secondary"
            disabled={updateAgent.isPending}
            onClick={() => void toggleStatus()}
          >
            {agent.status === "active" ? (
              <>
                <PauseCircle className="h-3.5 w-3.5" aria-hidden="true" />
                Pause
              </>
            ) : (
              <>
                <PlayCircle className="h-3.5 w-3.5" aria-hidden="true" />
                Resume
              </>
            )}
          </Button>

          <Button
            size="sm"
            variant="secondary"
            onClick={() => setEditOpen(true)}
          >
            <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
            Edit
          </Button>

          <Button
            size="sm"
            variant="primary"
            disabled={agent.status === "paused" || runAgentNow.isPending || Boolean(toolWaiting)}
            onClick={() => void handleRunNow()}
          >
            <Play className="h-3.5 w-3.5" aria-hidden="true" />
            Run now
          </Button>
        </div>
      </div>

      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}
      <ToolNotice adapter={agent.adapter} who={agent.name} />
      {actionError ? <InlineAlert>{actionError}</InlineAlert> : null}

      <HoldNotice
        holds={agentHolds(
          agent,
          Date.now(),
          pendingByAgent(pendingApprovalsQuery.data).get(agent.id) ?? 0,
        )}
      />

      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center gap-2">
          <h1 className="text-lg font-semibold text-[var(--text)] break-words">
            {agent.name}
          </h1>
          <span className="text-sm text-[var(--text-muted)] break-words">
            {agent.title}
          </span>
          <AgentStatusBadge status={agent.status} />
          <AgentTrustBadge trust={agent.trust} />
        </div>

        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2 lg:grid-cols-4">
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Adapter</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)]">
              {ADAPTER_LABELS[agent.adapter]}
              {model ? ` (${model})` : ""}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Memory trust</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)]">
              {agent.trust === "trusted"
                ? "Trusted (writes directly)"
                : "Low (waits for approval)"}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Heartbeat</dt>
            <dd className="mt-0.5 inline-flex items-center gap-1 font-medium text-[var(--text)]">
              <Clock className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
              {formatHeartbeat(agent.heartbeat_interval_s)}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Reports to</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)]">
              {manager ? (
                <Link
                  to={`/agents/${manager.id}`}
                  className="text-[var(--accent-text)] hover:underline"
                >
                  {manager.name}
                </Link>
              ) : (
                "Top of org"
              )}
            </dd>
          </div>
        </dl>

        <div className="border-t border-[var(--border)] pt-3">
          <h2 className="mb-1.5 text-xs font-medium text-[var(--text-muted)]">
            Adapter settings
          </h2>
          <AgentSettingsView agent={agent} />
        </div>

        {agent.instructions ? (
          <div className="border-t border-[var(--border)] pt-3" data-testid="agent-instructions">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-xs font-medium text-[var(--text-muted)]">
                Instructions
              </h2>
              {writtenByAgent ? (
                <div className="flex flex-wrap items-center gap-2 text-xs text-[var(--text-muted)]">
                  <span>
                    Written by {writtenByAgent.name} on {writtenByAgent.date}
                  </span>
                  <button
                    type="button"
                    onClick={() => setEditOpen(true)}
                    className="inline-flex min-h-11 min-w-11 items-center justify-center rounded-lg px-2 text-xs font-medium text-[var(--text)] underline underline-offset-2 hover:bg-[var(--surface-hover)] sm:min-h-8 sm:min-w-0 cursor-pointer"
                  >
                    Edit
                  </button>
                </div>
              ) : null}
            </div>
            <p className="mt-1 whitespace-pre-wrap break-words text-sm text-[var(--text-secondary)]">
              {agent.instructions}
            </p>
          </div>
        ) : null}

        {directReports.length > 0 ? (
          <div className="border-t border-[var(--border)] pt-3">
            <h2 className="text-xs font-medium text-[var(--text-muted)]">
              Direct reports
            </h2>
            <div className="mt-1.5 flex flex-wrap gap-1.5">
              {directReports.map((child) => (
                <Link
                  key={child.id}
                  to={`/agents/${child.id}`}
                  className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--surface-hover)]"
                >
                  {child.name}
                  <span className="text-[var(--text-muted)]">{child.title}</span>
                </Link>
              ))}
            </div>
          </div>
        ) : null}
      </Card>

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
        <AgentTasksCard
          agentName={agent.name}
          tasks={assignedTasks}
          loading={tasksQuery.isLoading}
          onAssignTask={() => setTaskOpen(true)}
        />

        <AgentRunsCard
          agentName={agent.name}
          runs={runs}
          tasksById={tasksById}
          loading={runsQuery.isLoading}
        />
      </div>

      <AgentConnectorsCard agentId={agent.id} />

      <Sheet
        open={editOpen}
        onOpenChange={(open) =>
          open ? setEditOpen(true) : confirmLeave(() => setEditOpen(false))
        }
        title={`Edit ${agent.name}`}
      >
        <AgentForm
          companyId={activeCompanyId}
          agents={agents}
          agent={agent}
          submitting={updateAgent.isPending}
          onUpdate={async (params) => {
            await updateAgent.mutateAsync(params);
            setEditOpen(false);
          }}
          onCancel={() => setEditOpen(false)}
          onReload={async () => (await agentQuery.refetch()).data}
        />
      </Sheet>

      <Sheet
        open={taskOpen}
        onOpenChange={setTaskOpen}
        title={`New task for ${agent.name}`}
      >
        <TaskCreateForm
          companyId={activeCompanyId}
          agents={agents}
          projects={projects}
          tasks={allTasks}
          defaultAssigneeId={agent.id}
          submitting={createTask.isPending}
          onSubmit={async (params) => {
            await createTask.mutateAsync(params);
            setTaskOpen(false);
          }}
          onCancel={() => setTaskOpen(false)}
        />
      </Sheet>
    </div>
  );
}
