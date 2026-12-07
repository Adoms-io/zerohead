import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { Activity as ActivityIcon, Bot, Terminal, User } from "lucide-react";
import {
  useActivity,
  useKnownAgents,
  useProjects,
  useTasks,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Activity } from "../api/types";
import {
  Button,
  EmptyState,
  ErrorState,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import {
  formatActor,
  formatRelativeTime,
  formatTimestamp,
} from "../lib/format";
import { memoryPageHref } from "../lib/memory";

function formatDetails(details: Activity["details"]): string | null {
  if (!details || typeof details !== "object" || Array.isArray(details)) {
    return null;
  }
  const entries = Object.entries(details).filter(
    ([, v]) => v !== null && v !== undefined && v !== "",
  );
  if (entries.length === 0) return null;
  return entries
    .map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`)
    .join(" · ");
}

export function ActivityPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [limit, setLimit] = useState(50);

  useEffect(() => {
    setLimit(50);
  }, [activeCompanyId]);

  const activityQuery = useActivity(activeCompanyId, limit);
  const agentsQuery = useKnownAgents(activeCompanyId);
  const tasksQuery = useTasks(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);

  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );
  const tasksById = useMemo(
    () => new Map((tasksQuery.data ?? []).map((t) => [t.id, t])),
    [tasksQuery.data],
  );
  const projectsById = useMemo(
    () => new Map((projectsQuery.data ?? []).map((p) => [p.id, p])),
    [projectsQuery.data],
  );

  const items = activityQuery.data ?? [];
  const isOfflineUnloaded =
    activityQuery.data === undefined &&
    !activityQuery.isError &&
    connection.state !== "connected";

  function renderEntityLink(entry: Activity) {
    if (entry.entity_type === "task") {
      const task = tasksById.get(entry.entity_id);
      return (
        <Link
          to={`/tasks/${entry.entity_id}`}
          className="font-medium text-[var(--accent-text)] hover:underline"
        >
          {task ? `#${task.number} ${task.title}` : `Task ${entry.entity_id.slice(0, 8)}`}
        </Link>
      );
    }
    if (entry.entity_type === "agent") {
      const agent = agentsById.get(entry.entity_id);
      return (
        <Link
          to={`/agents/${entry.entity_id}`}
          className="font-medium text-[var(--accent-text)] hover:underline"
        >
          {agent ? agent.name : `Agent ${entry.entity_id.slice(0, 8)}`}
        </Link>
      );
    }
    if (entry.entity_type === "run") {
      return (
        <Link
          to={`/runs/${entry.entity_id}`}
          className="font-mono text-xs font-medium text-[var(--accent-text)] hover:underline"
        >
          Run {entry.entity_id.slice(0, 8)}
        </Link>
      );
    }
    if (entry.entity_type === "project") {
      const project = projectsById.get(entry.entity_id);
      return (
        <Link
          to="/projects"
          className="font-medium text-[var(--accent-text)] hover:underline"
        >
          {project ? project.name : `Project ${entry.entity_id.slice(0, 8)}`}
        </Link>
      );
    }
    if (entry.entity_type === "memory") {
      if (entry.entity_id.includes("/") && entry.action !== "memory.deleted") {
        return (
          <Link
            to={memoryPageHref(entry.entity_id)}
            className="font-mono text-xs font-medium text-[var(--accent-text)] hover:underline"
          >
            {entry.entity_id}
          </Link>
        );
      }
      return (
        <Link
          to="/memory/changes"
          className="font-mono text-xs font-medium text-[var(--accent-text)] hover:underline"
        >
          {entry.entity_id}
        </Link>
      );
    }
    return (
      <span className="font-mono text-xs text-[var(--text-muted)]">
        {entry.entity_type} {entry.entity_id.slice(0, 8)}
      </span>
    );
  }

  return (
    <div>
      <PageHeader
        title="Activity"
        subtitle="Audit feed of user actions, scheduler events and agent tool calls."
      />

      {activityQuery.isLoading ? (
        <LoadingState label="Loading activity…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="activity" onReconnect={reconnectNow} />
      ) : activityQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(
            activityQuery.error,
            "Could not load activity.",
          )}
          onRetry={() => void activityQuery.refetch()}
        />
      ) : items.length === 0 ? (
        <EmptyState
          icon={<ActivityIcon className="h-5 w-5" aria-hidden="true" />}
          title="No activity yet"
          description="Actions taken by you, zerohead and your agents will show up here in real time."
          action={
            <Link to="/tasks">
              <Button variant="primary">Go to tasks</Button>
            </Link>
          }
        />
      ) : (
        <div className="space-y-4">
          <ol className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
            {items.map((entry) => {
              const actorLabel = formatActor(entry.actor, agentsById);
              const details = formatDetails(entry.details);
              const isAgent = entry.actor.startsWith("agent:");
              const isSystem = entry.actor === "system";

              return (
                <li
                  key={entry.id}
                  className="flex flex-col gap-1 px-4 py-3 text-sm sm:flex-row sm:items-start sm:justify-between sm:gap-4"
                >
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
                      <span className="inline-flex items-center gap-1 font-medium text-[var(--text)]">
                        {isSystem ? (
                          <Terminal
                            className="h-3.5 w-3.5 text-[var(--text-muted)]"
                            aria-hidden="true"
                          />
                        ) : isAgent ? (
                          <Bot
                            className="h-3.5 w-3.5 text-[var(--accent)]"
                            aria-hidden="true"
                          />
                        ) : (
                          <User
                            className="h-3.5 w-3.5 text-[var(--text-muted)]"
                            aria-hidden="true"
                          />
                        )}
                        {actorLabel}
                      </span>
                      <code className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-xs text-[var(--text-secondary)]">
                        {entry.action}
                      </code>
                      <span className="min-w-0 break-words">
                        {renderEntityLink(entry)}
                      </span>
                    </div>

                    {details ? (
                      <p className="break-all font-mono text-xs text-[var(--text-muted)]">
                        {details}
                      </p>
                    ) : null}
                  </div>

                  <time
                    dateTime={new Date(entry.created_at).toISOString()}
                    title={formatTimestamp(entry.created_at)}
                    className="shrink-0 text-xs text-[var(--text-muted)] tabular-nums"
                  >
                    {formatRelativeTime(entry.created_at)}
                  </time>
                </li>
              );
            })}
          </ol>

          {activityQuery.isPlaceholderData ||
          (items.length >= limit && limit < 500) ? (
            <div className="flex justify-center">
              <Button
                variant="secondary"
                size="sm"
                disabled={
                  activityQuery.isPlaceholderData ||
                  connection.state !== "connected"
                }
                onClick={() => setLimit((prev) => Math.min(500, prev + 100))}
              >
                {activityQuery.isPlaceholderData ? "Loading more…" : "Load more"}
              </Button>
            </div>
          ) : null}
        </div>
      )}
    </div>
  );
}
