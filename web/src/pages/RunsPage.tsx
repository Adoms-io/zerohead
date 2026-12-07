import { useMemo, useState } from "react";
import { Link } from "react-router";
import { Bot, Play, X } from "lucide-react";
import { useKnownAgents, useRuns, useTasks } from "../api/hooks";
import { useApi } from "../api/provider";
import { RunStatusBadge } from "../components/Badges";
import {
  Button,
  EmptyState,
  ErrorState,
  LoadingState,
  OfflineState,
  PageHeader,
  Select,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import {
  formatCostE7,
  formatDuration,
  formatRelativeTime,
  formatTokens,
} from "../lib/format";
import { useNow } from "../lib/useNow";

export function RunsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [agentFilter, setAgentFilter] = useState<string>("");
  const [taskFilter, setTaskFilter] = useState<string>("");

  const filter = useMemo(
    () => ({
      ...(agentFilter ? { agent_id: agentFilter } : {}),
      ...(taskFilter ? { task_id: taskFilter } : {}),
      limit: 100,
    }),
    [agentFilter, taskFilter],
  );

  const runsQuery = useRuns(activeCompanyId, filter);
  const agentsQuery = useKnownAgents(activeCompanyId);
  const tasksQuery = useTasks(activeCompanyId);

  const agents = agentsQuery.data ?? [];
  const tasks = tasksQuery.data ?? [];
  const runs = runsQuery.data ?? [];

  const hasActiveRun = runs.some(
    (run) => run.status === "running" && run.finished_at === null,
  );
  const now = useNow(hasActiveRun);

  const agentsById = useMemo(
    () => new Map(agents.map((a) => [a.id, a])),
    [agents],
  );
  const tasksById = useMemo(
    () => new Map(tasks.map((t) => [t.id, t])),
    [tasks],
  );

  const hasFilters = Boolean(agentFilter || taskFilter);
  const isOfflineUnloaded =
    runsQuery.data === undefined &&
    !runsQuery.isError &&
    connection.state !== "connected";

  return (
    <div>
      <PageHeader
        title="Runs"
        subtitle={
          runsQuery.data
            ? `${runs.length} recent run${runs.length === 1 ? "" : "s"}`
            : undefined
        }
      />

      <div className="mb-4 grid grid-cols-1 gap-2 sm:grid-cols-2">
        <div>
          <label htmlFor="runs-filter-agent" className="sr-only">
            Filter by agent
          </label>
          <Select
            id="runs-filter-agent"
            aria-label="Filter by agent"
            value={agentFilter}
            onChange={(e) => setAgentFilter(e.target.value)}
          >
            <option value="">All agents</option>
            {agents.map((agent) => (
              <option key={agent.id} value={agent.id}>
                {agent.name} — {agent.title}
              </option>
            ))}
          </Select>
        </div>

        <div>
          <label htmlFor="runs-filter-task" className="sr-only">
            Filter by task
          </label>
          <Select
            id="runs-filter-task"
            aria-label="Filter by task"
            value={taskFilter}
            onChange={(e) => setTaskFilter(e.target.value)}
          >
            <option value="">All tasks</option>
            {tasks.map((task) => (
              <option key={task.id} value={task.id}>
                #{task.number} {task.title}
              </option>
            ))}
          </Select>
        </div>
      </div>

      {hasFilters ? (
        <div className="mb-3 flex justify-end">
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setAgentFilter("");
              setTaskFilter("");
            }}
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
            Clear filters
          </Button>
        </div>
      ) : null}

      {runsQuery.isLoading ? (
        <LoadingState label="Loading runs…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="runs" onReconnect={reconnectNow} />
      ) : runsQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(runsQuery.error, "Could not load runs.")}
          onRetry={() => void runsQuery.refetch()}
        />
      ) : runs.length === 0 ? (
        <EmptyState
          icon={<Play className="h-5 w-5" aria-hidden="true" />}
          title={hasFilters ? "No matching runs" : "No runs yet"}
          description={
            hasFilters
              ? "No runs match the selected agent or task filter."
              : "Assign a task to an active agent or click Run now on an agent to start a run."
          }
          action={
            hasFilters ? (
              <Button
                variant="secondary"
                onClick={() => {
                  setAgentFilter("");
                  setTaskFilter("");
                }}
              >
                Clear filters
              </Button>
            ) : (
              <Link to="/agents">
                <Button variant="primary">Go to agents</Button>
              </Link>
            )
          }
        />
      ) : (
        <div className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
          {runs.map((run) => {
            const agent = agentsById.get(run.agent_id);
            const task = run.task_id ? tasksById.get(run.task_id) : null;
            const tokens = formatTokens(run.input_tokens, run.output_tokens);
            const cost = formatCostE7(run.cost_e7);
            const estimatedCost =
              cost === null ? formatCostE7(run.estimated_cost_e7) : null;

            return (
              <Link
                key={run.id}
                to={`/runs/${run.id}`}
                className="flex flex-col gap-2 px-3.5 py-3 transition-colors hover:bg-[var(--surface-hover)] sm:flex-row sm:items-center sm:justify-between"
              >
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <RunStatusBadge status={run.status} />
                    <span className="inline-flex items-center gap-1 text-sm font-medium text-[var(--text)]">
                      <Bot
                        className="h-3.5 w-3.5 text-[var(--accent)]"
                        aria-hidden="true"
                      />
                      {agent ? agent.name : run.agent_id.slice(0, 8)}
                    </span>
                    <span className="truncate text-sm text-[var(--text-secondary)]">
                      {task
                        ? `#${task.number} ${task.title}`
                        : run.task_id
                          ? `Task ${run.task_id.slice(0, 8)}`
                          : "General wakeup"}
                    </span>
                  </div>
                  {run.error ? (
                    <p className="truncate font-mono text-xs text-[var(--danger)]">
                      {run.error}
                    </p>
                  ) : run.result_text ? (
                    <p className="truncate text-xs text-[var(--text-muted)]">
                      {run.result_text}
                    </p>
                  ) : null}
                </div>

                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-[var(--text-muted)] tabular-nums sm:shrink-0">
                  <span>{formatDuration(run.started_at, run.finished_at, now)}</span>
                  {tokens ? <span>{tokens}</span> : null}
                  {cost ? (
                    <span className="font-medium text-[var(--text-secondary)]">
                      {cost}
                    </span>
                  ) : estimatedCost ? (
                    <span className="font-medium text-[var(--text-secondary)]">
                      {estimatedCost} (estimate)
                    </span>
                  ) : null}
                  <span>{formatRelativeTime(run.started_at ?? run.created_at)}</span>
                </div>
              </Link>
            );
          })}
        </div>
      )}
    </div>
  );
}
