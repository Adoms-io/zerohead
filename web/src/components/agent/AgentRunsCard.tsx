import { Link } from "react-router";
import type { Run, Task, TaskId } from "../../api/types";
import {
  formatCostE7,
  formatDuration,
  formatRelativeTime,
  formatTokens,
} from "../../lib/format";
import { useNow } from "../../lib/useNow";
import { RunStatusBadge } from "../Badges";
import { Card } from "../ui";

export interface AgentRunsCardProps {
  agentName: string;
  runs: Run[];
  tasksById: Map<TaskId, Task>;
  loading: boolean;
}

export function AgentRunsCard({
  agentName,
  runs,
  tasksById,
  loading,
}: AgentRunsCardProps) {
  const hasActiveRun = runs.some(
    (run) => run.status === "running" && run.finished_at === null,
  );
  const now = useNow(hasActiveRun);

  return (
    <Card className="space-y-3 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">
        Recent runs ({runs.length})
      </h2>

      {loading ? (
        <p className="text-xs text-[var(--text-muted)]">Loading runs…</p>
      ) : runs.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">
          {agentName} has not run yet.
        </p>
      ) : (
        <ul className="space-y-2">
          {runs.map((run) => {
            const task = run.task_id ? tasksById.get(run.task_id) : null;
            const cost = formatCostE7(run.cost_e7);
            const estimatedCost =
              cost === null ? formatCostE7(run.estimated_cost_e7) : null;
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
                    <span>{formatDuration(run.started_at, run.finished_at, now)}</span>
                    {tokens ? <span>{tokens}</span> : null}
                    {cost ? (
                      <span>{cost}</span>
                    ) : estimatedCost ? (
                      <span>{estimatedCost} (estimate)</span>
                    ) : null}
                  </div>
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </Card>
  );
}
