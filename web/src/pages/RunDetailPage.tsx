import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import { ArrowLeft, Bot, CheckSquare, StopCircle } from "lucide-react";
import {
  useAgent,
  useCancelRun,
  useMarkFailedRunsSeen,
  useRun,
  useRunLog,
  useTask,
} from "../api/hooks";
import { agentDisplayName } from "../lib/team";
import { useApi } from "../api/provider";
import { RunStatusBadge } from "../components/Badges";
import { RunLogView } from "../components/RunLogView";
import {
  Button,
  Card,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import {
  formatCostE7,
  formatDuration,
  formatTimestamp,
  formatTokens,
} from "../lib/format";
import { useNow } from "../lib/useNow";

export function RunDetailPage() {
  const { runId } = useParams<{ runId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();

  const runQuery = useRun(activeCompanyId, runId ?? null);
  const logQuery = useRunLog(activeCompanyId, runId ?? null);
  const cancelRun = useCancelRun();
  const [cancelError, setCancelError] = useState<string | null>(null);

  const run = runQuery.data;
  const shownRuns = useMemo(() => (run ? [run] : undefined), [run]);
  useMarkFailedRunsSeen(activeCompanyId, shownRuns);
  const agentQuery = useAgent(activeCompanyId, run?.agent_id ?? null);
  const taskQuery = useTask(activeCompanyId, run?.task_id ?? null);

  const isActive =
    run?.status === "running" || run?.status === "queued";
  const now = useNow(Boolean(run && isActive && run.finished_at === null));

  if (runQuery.isLoading) {
    return <LoadingState label="Loading run…" />;
  }

  if (!run && !runQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        <Link
          to="/runs"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to runs
        </Link>
        <OfflineState resource="this run" onReconnect={reconnectNow} />
      </div>
    );
  }

  if (runQuery.isError || !run || !activeCompanyId) {
    return (
      <div className="space-y-4">
        <Link
          to="/runs"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to runs
        </Link>
        <ErrorState
          title="Could not load run"
          message={formatErrorMessage(runQuery.error, "This run may not exist.")}
          onRetry={() => void runQuery.refetch()}
        />
      </div>
    );
  }

  // The server only cancels actively running runs (not queued runs)
  const canCancel = run.status === "running";
  const isStreaming = run.status === "running" || run.status === "queued";
  const tokens = formatTokens(run.input_tokens, run.output_tokens);
  const cost = formatCostE7(run.cost_e7);
  const estimatedCost = formatCostE7(run.estimated_cost_e7 ?? null);
  const agent = agentQuery.data;
  const task = taskQuery.data;

  async function handleCancel() {
    if (!activeCompanyId || !run) return;
    setCancelError(null);
    try {
      await cancelRun.mutateAsync({
        company_id: activeCompanyId,
        run_id: run.id,
      });
    } catch (err) {
      setCancelError(formatErrorMessage(err, "Could not cancel the run."));
    }
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to="/runs"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Runs
        </Link>

        <div className="flex items-center gap-2">
          <RunStatusBadge status={run.status} />
          {canCancel ? (
            <Button
              size="sm"
              variant="danger"
              disabled={cancelRun.isPending}
              onClick={() => void handleCancel()}
            >
              <StopCircle className="h-3.5 w-3.5" aria-hidden="true" />
              {cancelRun.isPending ? "Cancelling…" : "Cancel run"}
            </Button>
          ) : null}
        </div>
      </div>

      {cancelError ? <InlineAlert>{cancelError}</InlineAlert> : null}

      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center gap-3 text-sm">
          <Link
            to={`/agents/${run.agent_id}`}
            className="inline-flex items-center gap-1.5 font-semibold text-[var(--text)] hover:text-[var(--accent-text)]"
          >
            <Bot className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
            {agent ? agentDisplayName(agent) : run.agent_id.slice(0, 8)}
          </Link>

          {run.task_id ? (
            <Link
              to={`/tasks/${run.task_id}`}
              className="inline-flex min-w-0 items-center gap-1.5 text-[var(--accent-text)] hover:underline break-words"
            >
              <CheckSquare className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="break-words">
                {task ? `#${task.number} ${task.title}` : `Task ${run.task_id.slice(0, 8)}`}
              </span>
            </Link>
          ) : (
            <span className="text-xs text-[var(--text-muted)]">
              General wakeup (no specific task)
            </span>
          )}
        </div>

        <dl className="grid grid-cols-2 gap-3 text-xs sm:grid-cols-4">
          <div>
            <dt className="text-[var(--text-muted)]">Started</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)] tabular-nums">
              {formatTimestamp(run.started_at ?? run.created_at)}
            </dd>
          </div>
          <div>
            <dt className="text-[var(--text-muted)]">Duration</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)] tabular-nums">
              {formatDuration(run.started_at, run.finished_at, now)}
            </dd>
          </div>
          <div>
            <dt className="text-[var(--text-muted)]">Tokens</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)] tabular-nums">
              {tokens ?? "—"}
            </dd>
          </div>
          <div>
            <dt className="text-[var(--text-muted)]">Cost</dt>
            <dd className="mt-0.5 font-medium text-[var(--text)] tabular-nums">
              {cost ??
                (estimatedCost ? (
                  <>
                    <span>{estimatedCost} (estimate)</span>
                    <span className="mt-0.5 block font-normal text-[var(--text-muted)]">
                      Run ended without reporting usage.
                    </span>
                  </>
                ) : tokens ? (
                  "No price reported"
                ) : (
                  "—"
                ))}
            </dd>
          </div>
        </dl>

        {run.exit_code !== null || run.session_id ? (
          <div className="flex flex-wrap gap-3 border-t border-[var(--border)] pt-2.5 font-mono text-xs text-[var(--text-muted)]">
            <span>Run {run.id.slice(0, 8)}</span>
            {run.exit_code !== null ? <span>exit {run.exit_code}</span> : null}
            {run.session_id ? (
              <span className="break-all">session {run.session_id}</span>
            ) : null}
          </div>
        ) : null}

        {run.result_text ? (
          <div className="rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2 text-sm text-[var(--text)]">
            <span className="text-xs font-medium text-[var(--text-muted)]">
              Result:{" "}
            </span>
            <span className="whitespace-pre-wrap break-words">
              {run.result_text}
            </span>
          </div>
        ) : null}

        {run.error ? (
          <div
            role="alert"
            className="rounded-lg border border-[var(--danger)]/35 bg-[var(--danger-soft)] px-3 py-2 font-mono text-xs text-[var(--danger)] break-words"
          >
            {run.error}
          </div>
        ) : null}
      </Card>

      <section aria-label="Live log" className="space-y-2">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-semibold text-[var(--text)]">Live log</h2>
          <span className="text-xs text-[var(--text-muted)] tabular-nums">
            {(logQuery.data ?? []).length} event
            {(logQuery.data ?? []).length === 1 ? "" : "s"}
          </span>
        </div>

        {logQuery.isError ? (
          <ErrorState
            message={formatErrorMessage(logQuery.error, "Could not load run log.")}
            onRetry={() => void logQuery.refetch()}
          />
        ) : (
          <RunLogView
            entries={logQuery.data ?? []}
            isRunning={isStreaming}
            loading={logQuery.isLoading}
          />
        )}
      </section>
    </div>
  );
}
