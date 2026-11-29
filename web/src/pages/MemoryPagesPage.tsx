import { useMemo } from "react";
import { Link } from "react-router";
import { BookOpen, ChevronRight, FileText, Folder, Plus } from "lucide-react";
import { useAgents, useMemoryPages } from "../api/hooks";
import { useApi } from "../api/provider";
import {
  Button,
  EmptyState,
  ErrorState,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import {
  MEMORY_FOLDERS,
  formatMemoryAuthor,
  groupMemoryPagesByFolder,
  memoryPageHref,
} from "../lib/memory";

const FOLDER_META = new Map<string, { title: string; description: string }>(
  MEMORY_FOLDERS.map((f) => [f.id, { title: f.title, description: f.description }]),
);

export function MemoryPagesPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const pagesQuery = useMemoryPages(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);

  const pages = pagesQuery.data ?? [];
  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );
  const groups = useMemo(() => groupMemoryPagesByFolder(pages), [pages]);

  const isOfflineUnloaded =
    pagesQuery.data === undefined &&
    !pagesQuery.isError &&
    connection.state !== "connected";

  return (
    <div>
      <PageHeader
        title="Memory"
        subtitle={
          pagesQuery.data
            ? `${pages.length} page${pages.length === 1 ? "" : "s"} in company memory`
            : "Living Markdown knowledge shared with your agents."
        }
        actions={
          <Link to="/memory/new">
            <Button variant="primary" size="sm">
              <Plus className="h-4 w-4" aria-hidden="true" />
              New page
            </Button>
          </Link>
        }
      />

      {pagesQuery.isLoading ? (
        <LoadingState label="Loading memory pages…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="memory pages" onReconnect={reconnectNow} />
      ) : pagesQuery.isError ? (
        <ErrorState
          title="Could not load memory pages"
          message={formatErrorMessage(
            pagesQuery.error,
            "Could not load company memory.",
          )}
          onRetry={() => void pagesQuery.refetch()}
        />
      ) : pages.length === 0 ? (
        <EmptyState
          icon={<BookOpen className="h-5 w-5" aria-hidden="true" />}
          title="Company memory is empty"
          description="Memory holds decisions, skills, codebase knowledge and automatic task handoffs in git. Agents read it before each run and add to it as they work."
          action={
            <Link to="/memory/new">
              <Button variant="primary">
                <Plus className="h-4 w-4" aria-hidden="true" />
                Write the first page
              </Button>
            </Link>
          }
        />
      ) : (
        <div className="space-y-5">
          {groups.map((group) => {
            const meta = FOLDER_META.get(group.folder);
            return (
              <section
                key={group.folder}
                aria-label={group.label}
                className="space-y-2"
              >
                <div className="flex flex-wrap items-baseline justify-between gap-2 px-0.5">
                  <div className="flex items-center gap-2">
                    <Folder
                      className="h-4 w-4 shrink-0 text-[var(--accent)]"
                      aria-hidden="true"
                    />
                    <h2 className="font-mono text-sm font-semibold text-[var(--text)]">
                      {group.label}
                    </h2>
                    <span className="rounded-full bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-muted)] tabular-nums">
                      {group.pages.length}
                    </span>
                  </div>
                  {group.folder === "handoffs" ? (
                    <span className="text-xs text-[var(--text-muted)]">
                      Written by zerohead; replaced after each run
                    </span>
                  ) : meta ? (
                    <span className="hidden text-xs text-[var(--text-muted)] sm:inline">
                      {meta.description}
                    </span>
                  ) : null}
                </div>

                <ul className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
                  {group.pages.map((page) => {
                    const author = page.changed_by
                      ? formatMemoryAuthor(
                          page.changed_by.id,
                          page.changed_by.name,
                          agentsById,
                        )
                      : null;
                    const changedAt = page.changed_at ?? null;
                    return (
                      <li key={page.path}>
                        <Link
                          to={memoryPageHref(page.path)}
                          className="flex min-h-14 items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-[var(--surface-hover)]"
                        >
                          <div className="min-w-0 flex-1 space-y-0.5">
                            <div className="flex items-center gap-2">
                              <FileText
                                className="h-4 w-4 shrink-0 text-[var(--text-muted)]"
                                aria-hidden="true"
                              />
                              <span className="truncate text-sm font-medium text-[var(--text)]">
                                {page.title}
                              </span>
                            </div>
                            <p className="truncate pl-6 font-mono text-xs text-[var(--text-muted)]">
                              {page.path}
                            </p>
                          </div>

                          <div className="flex shrink-0 items-center gap-2">
                            {changedAt !== null ? (
                              <span className="flex items-center gap-1.5 text-xs text-[var(--text-muted)]">
                                {author ? (
                                  <span className="hidden max-w-[120px] truncate sm:inline">
                                    {author} ·
                                  </span>
                                ) : null}
                                <time
                                  dateTime={new Date(changedAt).toISOString()}
                                  title={
                                    author
                                      ? `${author} · ${formatTimestamp(changedAt)}`
                                      : formatTimestamp(changedAt)
                                  }
                                  className="tabular-nums"
                                >
                                  {formatRelativeTime(changedAt)}
                                </time>
                              </span>
                            ) : null}
                            <ChevronRight
                              className="h-4 w-4 text-[var(--text-muted)]"
                              aria-hidden="true"
                            />
                          </div>
                        </Link>
                      </li>
                    );
                  })}
                </ul>
              </section>
            );
          })}
        </div>
      )}
    </div>
  );
}
