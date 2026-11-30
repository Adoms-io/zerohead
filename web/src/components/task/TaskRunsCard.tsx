import { Link } from "react-router";
import type { Agent, AgentId, Run } from "../../api/types";
import {
  formatCostE7,
  formatDuration,
  formatRelativeTime,
  formatTokens,
} from "../../lib/format";
import { useNow } from "../../lib/useNow";
import { RunStatusBadge } from "../Badges";
import { Card } from "../ui";

export interface TaskRunsCardProps {
  runs: Run[];
  agentsById: Map<AgentId, Agent>;
  loading: boolean;
}

export function TaskRunsCard({ runs, agentsById, loading }: TaskRunsCardProps) {
  const hasActiveRun = runs.some(
    (run) => run.status === "running" && run.finished_at === null,
  );
  const now = useNow(hasActiveRun);

  return (
    <Card className="space-y-3 p-4">
      <div className="flex items-center justify-between">
        <h2 className="text-sm font-semibold text-[var(--text)]">Runs</h2>
        <span className="text-xs text-[var(--text-muted)] tabular-nums">
          {runs.length}
        </span>
      </div>

      {loading ? (
        <p className="text-xs text-[var(--text-muted)]">Loading runs…</p>
      ) : runs.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">
          No runs have worked on this task yet.
        </p>
      ) : (
        <ul className="space-y-2">
          {runs.map((run) => {
            const runAgent = agentsById.get(run.agent_id);
            const cost = formatCostE7(run.cost_e7);
            const tokens = formatTokens(run.input_tokens, run.output_tokens);
            return (
              <li key={run.id}>
                <Link
                  to={`/runs/${run.id}`}
                  className="block rounded-lg border border-[var(--border)] bg-[var(--bg)] p-2.5 text-xs transition-colors hover:bg-[var(--surface-hover)]"
                >
                  <div className="flex items-center justify-between gap-2">
                    <RunStatusBadge status={run.status} />
                    <span className="text-[var(--text-muted)] tabular-nums">
                      {formatRelativeTime(run.started_at ?? run.created_at)}
                    </span>
                  </div>
                  <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[var(--text-secondary)]">
                    <span className="font-medium">
                      {runAgent ? runAgent.name : run.agent_id.slice(0, 8)}
                    </span>
                    <span className="tabular-nums">
                      {formatDuration(run.started_at, run.finished_at, now)}
                    </span>
                    {tokens ? <span className="tabular-nums">{tokens}</span> : null}
                    {cost ? <span className="tabular-nums">{cost}</span> : null}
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
