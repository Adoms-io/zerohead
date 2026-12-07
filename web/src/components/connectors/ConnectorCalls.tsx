import { useMemo } from "react";
import { Link } from "react-router";
import { useKnownAgents, useConnectorCalls, type ConnectorFilter } from "../../api/hooks";
import { useApi } from "../../api/provider";
import type { AgentId, ConnectorCall } from "../../api/types";
import { CALL_STATUS_LABEL, callTone, capOutsideText } from "../../lib/connectors";
import { formatErrorMessage } from "../../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../../lib/format";
import { Button, ErrorState, LoadingState } from "../ui";

const TONE_CLASS = {
  good: "text-[var(--success)]",
  warn: "text-[var(--warning)]",
  bad: "text-[var(--danger)]",
  neutral: "text-[var(--text-secondary)]",
} as const;

function formatDuration(ms: number): string {
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
}

/**
 * The record of calls to outside tools, newest first: what was called, by whom, when, how
 * long it took and how it ended. The summaries are the agent's arguments and the outside
 * server's answer, so they are shown as plain text and cut.
 */
export function ConnectorCalls({
  filter,
  showAgent = true,
}: {
  filter: ConnectorFilter;
  showAgent?: boolean;
}) {
  const { activeCompanyId } = useApi();
  const query = useConnectorCalls(activeCompanyId, filter);
  const agentsQuery = useKnownAgents(activeCompanyId);
  const names = useMemo(
    () => new Map<AgentId, string>((agentsQuery.data ?? []).map((a) => [a.id, a.name])),
    [agentsQuery.data],
  );
  const calls: ConnectorCall[] = query.data?.pages.flatMap((page) => page.calls) ?? [];

  if (query.isLoading) return <LoadingState label="Loading calls…" />;
  if (query.isError) {
    return (
      <ErrorState
        message={formatErrorMessage(query.error, "Could not load the calls.")}
        onRetry={() => void query.refetch()}
      />
    );
  }
  if (calls.length === 0) {
    return (
      <p className="rounded-xl border border-dashed border-[var(--border-strong)] px-4 py-6 text-center text-sm text-[var(--text-muted)]">
        No calls yet. Every call an agent makes to an outside tool, allowed or not, is listed
        here.
      </p>
    );
  }
  return (
    <div className="space-y-2.5">
      <ul
        aria-label="Calls to outside tools"
        className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]"
      >
        {calls.map((call) => (
          <li key={call.id} className="space-y-1 px-3.5 py-3" data-testid="connector-call">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
              <span className={`font-semibold ${TONE_CLASS[callTone(call.status)]}`}>
                {CALL_STATUS_LABEL[call.status]}
              </span>
              {call.approved ? (
                <span className="rounded bg-[var(--success-soft)] px-1.5 py-0.5 font-medium text-[var(--success)]">
                  ran on your approval
                </span>
              ) : null}
              <time
                className="text-[var(--text-muted)]"
                dateTime={new Date(call.started_at).toISOString()}
                title={formatTimestamp(call.started_at)}
              >
                {formatRelativeTime(call.started_at)}
              </time>
              <span className="text-[var(--text-muted)] tabular-nums">
                {formatDuration(call.duration_ms)}
              </span>
            </div>
            <p className="text-sm font-medium break-all text-[var(--text)]">
              <span className="font-mono">{call.exposed_name}</span>
              {showAgent ? (
                <>
                  {" "}
                  <span className="font-normal text-[var(--text-muted)]">by</span>{" "}
                  <Link
                    to={`/agents/${call.agent_id}`}
                    className="font-medium text-[var(--accent-text)] hover:underline"
                  >
                    {names.get(call.agent_id) ?? `Agent ${call.agent_id.slice(0, 8)}`}
                  </Link>
                </>
              ) : null}
            </p>
            {call.arguments_summary ? (
              <p className="text-xs break-words text-[var(--text-secondary)]">
                <span className="text-[var(--text-muted)]">Arguments: </span>
                {capOutsideText(call.arguments_summary)}
              </p>
            ) : null}
            {call.result_summary ? (
              <p className="text-xs break-words text-[var(--text-secondary)]">
                <span className="text-[var(--text-muted)]">Result: </span>
                {capOutsideText(call.result_summary)}
              </p>
            ) : null}
            {call.detail ? (
              <p className="text-xs break-words text-[var(--text-muted)]">
                {capOutsideText(call.detail)}
              </p>
            ) : null}
            {call.approval_id ? (
              <Link
                to={`/approvals/${call.approval_id}`}
                className="inline-flex min-h-11 items-center text-xs font-medium text-[var(--accent-text)] underline underline-offset-2 sm:min-h-0"
              >
                See the approval
              </Link>
            ) : null}
          </li>
        ))}
      </ul>
      {query.hasNextPage ? (
        <Button
          variant="secondary"
          disabled={query.isFetchingNextPage}
          onClick={() => void query.fetchNextPage()}
        >
          {query.isFetchingNextPage ? "Loading…" : "Show older calls"}
        </Button>
      ) : null}
    </div>
  );
}
