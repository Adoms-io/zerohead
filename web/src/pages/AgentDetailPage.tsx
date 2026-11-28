import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import {
  ArrowLeft,
  Clock,
  PauseCircle,
  Pencil,
  Play,
  PlayCircle,
  Plus,
} from "lucide-react";
import {
  useAgent,
  useAgents,
  useCreateTask,
  useProjects,
  useRunAgentNow,
  useRuns,
  useTasks,
  useUpdateAgent,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { AgentForm } from "../components/AgentForm";
import {
  AgentStatusBadge,
  PriorityBadge,
  RunStatusBadge,
  TaskStatusIcon,
} from "../components/Badges";
import { Sheet } from "../components/Sheet";
import { TaskCreateForm } from "../components/TaskCreateForm";
import {
  Button,
  Card,
  ErrorState,
  LoadingState,
} from "../components/ui";
import {
  ADAPTER_LABELS,
  formatCostE7,
  formatDuration,
  formatHeartbeat,
  formatRelativeTime,
  formatTokens,
  getAdapterConfigRecord,
} from "../lib/format";

export function AgentDetailPage() {
  const { agentId } = useParams<{ agentId: string }>();
  const { activeCompanyId } = useApi();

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

  const updateAgent = useUpdateAgent();
  const runAgentNow = useRunAgentNow();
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
  if (agentQuery.isError || !agent || !activeCompanyId) {
    return (
      <div className="space-y-4">
        <Link
          to="/agents"
          className="inline-flex items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to agents
        </Link>
        <ErrorState
          title="Could not load agent"
          message={
            agentQuery.error instanceof Error
              ? agentQuery.error.message
              : "This agent may not exist."
          }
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
  const command = typeof cfg.command === "string" ? cfg.command : null;
  const assignedTasks = tasksQuery.data ?? [];
  const runs = runsQuery.data ?? [];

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
      setActionError(
        err instanceof Error ? err.message : "Could not update agent status.",
      );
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
      setActionError(
        err instanceof Error ? err.message : "Could not run agent.",
      );
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to="/agents"
          className="inline-flex items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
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
            disabled={agent.status === "paused" || runAgentNow.isPending}
            onClick={() => void handleRunNow()}
          >
            <Play className="h-3.5 w-3.5" aria-hidden="true" />
            Run now
          </Button>
        </div>
      </div>

      {notice ? (
        <div
          role="status"
          className="rounded-lg border border-[var(--success)]/30 bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]"
        >
          {notice}
        </div>
      ) : null}

      {actionError ? (
        <div
          role="alert"
          className="rounded-lg border border-[var(--danger)]/35 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
        >
          {actionError}
        </div>
      ) : null}

      <Card className="p-4 space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          <h1 className="text-lg font-semibold text-[var(--text)]">
            {agent.name}
          </h1>
          <span className="text-sm text-[var(--text-muted)]">{agent.title}</span>
          <AgentStatusBadge status={agent.status} />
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
          {command ? (
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Command</dt>
              <dd className="mt-0.5 break-all font-mono text-xs text-[var(--text-secondary)]">
                {command}
              </dd>
            </div>
          ) : null}
        </dl>

        {agent.instructions ? (
          <div className="border-t border-[var(--border)] pt-3">
            <h2 className="text-xs font-medium text-[var(--text-muted)]">
              Instructions
            </h2>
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
                  className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--surface-hover)]"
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
        {/* Agent's tasks */}
        <Card className="p-4 space-y-3">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-semibold text-[var(--text)]">
              Assigned tasks ({assignedTasks.length})
            </h2>
            <Button
              size="sm"
              variant="secondary"
              onClick={() => setTaskOpen(true)}
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              Assign task
            </Button>
          </div>

          {tasksQuery.isLoading ? (
            <p className="text-xs text-[var(--text-muted)]">Loading tasks…</p>
          ) : assignedTasks.length === 0 ? (
            <p className="text-xs text-[var(--text-muted)]">
              No tasks are currently assigned to {agent.name}.
            </p>
          ) : (
            <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
              {assignedTasks.map((task) => (
                <li key={task.id}>
                  <Link
                    to={`/tasks/${task.id}`}
                    className="flex items-center justify-between gap-2 px-3 py-2.5 text-sm hover:bg-[var(--surface-hover)]"
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <TaskStatusIcon status={task.status} className="h-4 w-4 shrink-0" />
                      <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                        #{task.number}
                      </span>
                      <span className="truncate text-[var(--text)]">
                        {task.title}
                      </span>
                    </span>
                    <PriorityBadge priority={task.priority} />
                  </Link>
                </li>
              ))}
            </ul>
          )}
        </Card>

        {/* Agent's runs */}
        <Card className="p-4 space-y-3">
          <h2 className="text-sm font-semibold text-[var(--text)]">
            Recent runs ({runs.length})
          </h2>

          {runsQuery.isLoading ? (
            <p className="text-xs text-[var(--text-muted)]">Loading runs…</p>
          ) : runs.length === 0 ? (
            <p className="text-xs text-[var(--text-muted)]">
              {agent.name} has not run yet.
            </p>
          ) : (
            <ul className="space-y-2">
              {runs.map((run) => {
                const task = run.task_id ? tasksById.get(run.task_id) : null;
                const cost = formatCostE7(run.cost_e7);
                const tokens = formatTokens(run.input_tokens, run.output_tokens);
                return (
                  <li key={run.id}>
                    <Link
                      to={`/runs/${run.id}`}
                      className="block rounded-lg border border-[var(--border)] bg-[var(--bg)] p-3 text-xs transition-colors hover:bg-[var(--surface-hover)]"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <RunStatusBadge status={run.status} />
                        <span className="text-[var(--text-muted)] tabular-nums">
                          {formatRelativeTime(run.started_at ?? run.created_at)}
                        </span>
                      </div>
                      <p className="mt-1.5 truncate text-sm font-medium text-[var(--text)]">
                        {task
                          ? `#${task.number} ${task.title}`
                          : run.task_id
                            ? `Task ${run.task_id.slice(0, 8)}`
                            : "General wakeup"}
                      </p>
                      <div className="mt-1 flex flex-wrap gap-x-2.5 gap-y-0.5 text-[var(--text-muted)] tabular-nums">
                        <span>{formatDuration(run.started_at, run.finished_at)}</span>
                        {tokens ? <span>{tokens}</span> : null}
                        {cost ? <span>{cost}</span> : null}
                      </div>
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </Card>
      </div>

      <Sheet
        open={editOpen}
        onOpenChange={setEditOpen}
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
