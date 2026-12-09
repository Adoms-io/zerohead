import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import {
  Bot,
  ChevronDown,
  ChevronRight,
  History,
  RotateCcw,
  Terminal,
  User,
  X,
} from "lucide-react";
import {
  useKnownAgents,
  useMemoryChangeDiff,
  useMemoryChanges,
  useUndoMemoryChange,
} from "../api/hooks";
import { useApi } from "../api/provider";
import {
  isApiError,
  type Agent,
  type AgentId,
  type CompanyId,
  type MemoryChange,
  type MemoryPathAction,
} from "../api/types";
import { ConfirmDialog } from "../components/memory/ConfirmDialog";
import { DiffView } from "../components/memory/DiffView";
import {
  Button,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import { formatMemoryAuthor, memoryPageHref } from "../lib/memory";
import { memoryName, scopeParams, useMemoryScope } from "../lib/memoryScope";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

const ACTION_BADGE: Record<
  MemoryPathAction,
  { label: string; classes: string }
> = {
  added: {
    label: "Added",
    classes: "border-[var(--success)]/30 bg-[var(--success-soft)] text-[var(--success)]",
  },
  modified: {
    label: "Changed",
    classes: "border-[var(--border)] bg-[var(--surface-subtle)] text-[var(--text-secondary)]",
  },
  deleted: {
    label: "Deleted",
    classes: "border-[var(--danger)]/35 bg-[var(--danger-soft)] text-[var(--danger)]",
  },
};

function ChangeDiffPanel({
  companyId,
  change,
  onRequestUndo,
}: {
  companyId: CompanyId;
  change: MemoryChange;
  onRequestUndo: (change: MemoryChange) => void;
}) {
  const { agentId, readOnly } = useMemoryScope();
  const diffQuery = useMemoryChangeDiff(companyId, change.id, agentId);

  return (
    <div className="space-y-3 border-t border-[var(--border)] bg-[var(--bg)] px-4 py-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="font-mono text-xs text-[var(--text-muted)]">
          Commit {change.id.slice(0, 8)}
        </span>
        {readOnly ? null : (
          <Button
            size="sm"
            variant="secondary"
            onClick={() => onRequestUndo(change)}
          >
            <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
            Undo change
          </Button>
        )}
      </div>

      {diffQuery.isLoading ? (
        <LoadingState label="Loading diff…" />
      ) : diffQuery.isError ? (
        <ErrorState
          title="Could not load diff"
          message={formatErrorMessage(diffQuery.error, "Could not load this change's diff.")}
          onRetry={() => void diffQuery.refetch()}
        />
      ) : (
        <DiffView diff={diffQuery.data?.diff ?? ""} />
      )}
    </div>
  );
}

function ChangeRow({
  companyId,
  change,
  agentsById,
  expanded,
  onToggle,
  onRequestUndo,
}: {
  companyId: CompanyId;
  change: MemoryChange;
  agentsById: Map<AgentId, Agent>;
  expanded: boolean;
  onToggle: () => void;
  onRequestUndo: (change: MemoryChange) => void;
}) {
  const pathWords = useMemoryPathWords();
  const authorLabel = formatMemoryAuthor(
    change.author_id,
    change.author_name,
    agentsById,
  );
  const isAgent = change.author_id.startsWith("agent:");
  const isSystem = change.author_id === "system";
  const { base } = useMemoryScope();

  return (
    <li className="overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
      <div className="px-4 py-3.5">
        <div className="flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
          <div className="min-w-0 flex-1 space-y-1.5">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
              <span className="inline-flex items-center gap-1 font-semibold text-[var(--text)]">
                {isSystem ? (
                  <Terminal className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
                ) : isAgent ? (
                  <Bot className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
                ) : (
                  <User className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
                )}
                {authorLabel}
              </span>
              <time
                dateTime={new Date(change.changed_at).toISOString()}
                title={formatTimestamp(change.changed_at)}
                className="text-[var(--text-muted)] tabular-nums"
              >
                {formatRelativeTime(change.changed_at)}
              </time>
            </div>

            <p className="text-sm font-medium text-[var(--text)] break-words">
              {change.message}
            </p>

            {change.paths.length > 0 ? (
              <ul className="flex flex-wrap gap-1.5 pt-0.5">
                {change.paths.map((item) => {
                  const badge = ACTION_BADGE[item.action];
                  return (
                    <li
                      key={`${item.action}:${item.path}`}
                      className="inline-flex max-w-full items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--bg)] px-2 py-0.5 text-xs"
                    >
                      <span
                        className={`rounded border px-1 py-0.5 text-[11px] leading-none font-medium ${badge.classes}`}
                      >
                        {badge.label}
                      </span>
                      {item.action === "deleted" ? (
                        <span className="truncate font-mono text-[var(--text-muted)] line-through">
                          {pathWords(item.path)}
                        </span>
                      ) : (
                        <Link
                          to={memoryPageHref(item.path, base)}
                          className="truncate font-mono text-[var(--accent-text)] hover:underline"
                        >
                          {pathWords(item.path)}
                        </Link>
                      )}
                    </li>
                  );
                })}
              </ul>
            ) : null}
          </div>

          <div className="flex shrink-0 items-center gap-2 pt-1 sm:pt-0">
            <Button
              size="sm"
              variant="secondary"
              aria-expanded={expanded}
              onClick={onToggle}
            >
              {expanded ? (
                <ChevronDown className="h-4 w-4" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-4 w-4" aria-hidden="true" />
              )}
              {expanded ? "Hide diff" : "View diff"}
            </Button>
          </div>
        </div>
      </div>

      {expanded ? (
        <ChangeDiffPanel
          companyId={companyId}
          change={change}
          onRequestUndo={onRequestUndo}
        />
      ) : null}
    </li>
  );
}

export function MemoryChangesPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [searchParams, setSearchParams] = useSearchParams();
  const pathFilter = searchParams.get("path")?.trim() || null;

  const scope = useMemoryScope();
  const changesQuery = useMemoryChanges(activeCompanyId, { path: pathFilter, agentId: scope.agentId });
  const agentsQuery = useKnownAgents(activeCompanyId);
  const undoChange = useUndoMemoryChange();

  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [undoTarget, setUndoTarget] = useState<MemoryChange | null>(null);
  const [undoError, setUndoError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );

  const visibleChanges = useMemo(() => {
    const pages = changesQuery.data?.pages ?? [];
    const seen = new Set<string>();
    const list: MemoryChange[] = [];
    for (const page of pages) {
      for (const change of page.changes) {
        if (!seen.has(change.id)) {
          seen.add(change.id);
          list.push(change);
        }
      }
    }
    return list;
  }, [changesQuery.data]);

  const isOfflineUnloaded =
    changesQuery.data === undefined &&
    !changesQuery.isError &&
    connection.state !== "connected";

  async function handleConfirmUndo() {
    if (!activeCompanyId || !undoTarget) return;
    setUndoError(null);
    setNotice(null);
    try {
      await undoChange.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(scope.agentId),
        change_id: undoTarget.id,
      });
      setUndoTarget(null);
      setNotice("Change undone. A new undo entry has been added to the feed.");
    } catch (err) {
      if (isApiError(err) && err.code === "conflict") {
        setUndoError(
          "This change cannot be undone because later changes conflict with it. Everything was left as it was.",
        );
      } else {
        setUndoError(formatErrorMessage(err, "Could not undo this change."));
      }
    }
  }

  return (
    <div className="space-y-4">
      <PageHeader
        title="Changes"
        subtitle={`Every commit to ${memoryName(scope)}, newest first.`}
      />

      {pathFilter ? (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] px-3.5 py-2.5 text-xs">
          <div className="min-w-0 text-[var(--text-secondary)]">
            Showing changes touching{" "}
            <Link
              to={memoryPageHref(pathFilter)}
              className="font-mono font-medium text-[var(--accent-text)] hover:underline break-all"
            >
              {pathFilter}
            </Link>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              const next = new URLSearchParams(searchParams);
              next.delete("path");
              setSearchParams(next);
            }}
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
            Show all changes
          </Button>
        </div>
      ) : null}

      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}

      {changesQuery.isLoading ? (
        <LoadingState label="Loading change feed…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="memory changes" onReconnect={reconnectNow} />
      ) : changesQuery.isError ? (
        <ErrorState
          title="Could not load changes"
          message={formatErrorMessage(
            changesQuery.error,
            "Could not load the memory change feed.",
          )}
          onRetry={() => void changesQuery.refetch()}
        />
      ) : visibleChanges.length === 0 ? (
        <EmptyState
          icon={<History className="h-5 w-5" aria-hidden="true" />}
          title={pathFilter ? "No changes for this page" : "No changes yet"}
          description={
            pathFilter
              ? "No changes touching this page were found in history."
              : "Every page edit, agent note and automatic handoff will appear here."
          }
          action={
            pathFilter ? (
              <Button
                variant="secondary"
                onClick={() => {
                  const next = new URLSearchParams(searchParams);
                  next.delete("path");
                  setSearchParams(next);
                }}
              >
                Show all changes
              </Button>
            ) : scope.readOnly ? undefined : (
              <Link to={`${scope.base}/new`}>
                <Button variant="primary">Write a page</Button>
              </Link>
            )
          }
        />
      ) : (
        <div className="space-y-3">
          <ol aria-label="Memory change feed" className="space-y-3">
            {visibleChanges.map((change) => (
              <ChangeRow
                key={change.id}
                companyId={activeCompanyId!}
                change={change}
                agentsById={agentsById}
                expanded={expandedId === change.id}
                onToggle={() =>
                  setExpandedId((prev) => (prev === change.id ? null : change.id))
                }
                onRequestUndo={(target) => {
                  setUndoError(null);
                  setUndoTarget(target);
                }}
              />
            ))}
          </ol>

          {changesQuery.hasNextPage ? (
            <div className="flex justify-center pt-1">
              <Button
                variant="secondary"
                size="sm"
                disabled={
                  changesQuery.isFetchingNextPage ||
                  connection.state !== "connected"
                }
                onClick={() => void changesQuery.fetchNextPage()}
              >
                {changesQuery.isFetchingNextPage ? "Loading older…" : "Load older"}
              </Button>
            </div>
          ) : null}
        </div>
      )}

      <ConfirmDialog
        open={Boolean(undoTarget)}
        onOpenChange={(open) => {
          if (!open) {
            setUndoTarget(null);
            setUndoError(null);
          }
        }}
        title="Undo this change?"
        description={
          undoTarget
            ? `This will revert "${undoTarget.message}" and record a new undo commit in the change feed.`
            : ""
        }
        confirmLabel={undoChange.isPending ? "Undoing…" : "Undo change"}
        confirmVariant="danger"
        busy={undoChange.isPending}
        error={undoError}
        onConfirm={handleConfirmUndo}
      />
    </div>
  );
}
