import { useEffect, useState } from "react";
import { Link } from "react-router";
import { ChevronRight, FileText, Search, X } from "lucide-react";
import { useMemorySearch } from "../api/hooks";
import { useApi } from "../api/provider";
import { SearchSnippet } from "../components/memory/SearchSnippet";
import {
  EmptyState,
  ErrorState,
  Input,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { memoryPageHref } from "../lib/memory";
import { memoryName, useMemoryScope } from "../lib/memoryScope";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

const DEBOUNCE_MS = 250;

export function MemorySearchPage() {
  const pathWords = useMemoryPathWords();
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [input, setInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");

  useEffect(() => {
    const trimmed = input.trim();
    if (!trimmed) {
      setDebouncedQuery("");
      return;
    }
    const timer = window.setTimeout(() => {
      setDebouncedQuery(trimmed);
    }, DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [input]);

  const scope = useMemoryScope();
  const searchQuery = useMemorySearch(activeCompanyId, debouncedQuery, { agentId: scope.agentId });
  const hits = searchQuery.data ?? [];
  const hasQuery = debouncedQuery.length > 0;
  const isOffline = hasQuery && searchQuery.data === undefined && !searchQuery.isError && connection.state !== "connected";

  return (
    <div className="space-y-4">
      <PageHeader
        title="Search memory"
        subtitle={`Full-text search across every page in ${memoryName(scope)}.`}
      />

      <div className="relative">
        <Search
          className="pointer-events-none absolute top-1/2 left-3.5 h-4 w-4 -translate-y-1/2 text-[var(--text-muted)]"
          aria-hidden="true"
        />
        <Input
          id="memory-search-input"
          type="text"
          inputMode="search"
          role="searchbox"
          aria-label="Search memory pages"
          placeholder="Search decisions, skills, knowledge…"
          className="pl-10 pr-12"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          autoFocus
        />
        {input ? (
          <button
            type="button"
            aria-label="Clear search"
            onClick={() => {
              setInput("");
              setDebouncedQuery("");
            }}
            className="absolute top-1/2 right-0.5 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)] cursor-pointer"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        ) : null}
      </div>

      {!hasQuery ? null : searchQuery.isLoading ? (
        <LoadingState label="Searching memory…" />
      ) : isOffline ? (
        <OfflineState resource="search results" onReconnect={reconnectNow} />
      ) : searchQuery.isError ? (
        <ErrorState
          title="Search failed"
          message={formatErrorMessage(searchQuery.error, "Could not search memory.")}
          onRetry={() => void searchQuery.refetch()}
        />
      ) : hits.length === 0 ? (
        <EmptyState
          icon={<Search className="h-5 w-5" aria-hidden="true" />}
          title="No matching pages"
          description={`No pages matched "${debouncedQuery}". Try a different keyword or browse your pages.`}
          action={
            <Link
              to={scope.base}
              className="inline-flex min-h-11 items-center rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] px-3.5 py-2 text-sm font-medium text-[var(--text)] hover:bg-[var(--surface-hover)]"
            >
              Browse pages
            </Link>
          }
        />
      ) : (
        <div className="space-y-2">
          <p className="text-xs text-[var(--text-muted)]">
            {hits.length} result{hits.length === 1 ? "" : "s"} for &ldquo;{debouncedQuery}&rdquo;
          </p>
          <ul className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
            {hits.map((hit) => (
              <li key={hit.path}>
                <Link
                  to={memoryPageHref(hit.path, scope.base)}
                  className="flex items-start justify-between gap-3 px-4 py-3.5 transition-colors hover:bg-[var(--surface-hover)]"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex items-center gap-2">
                      <FileText
                        className="h-4 w-4 shrink-0 text-[var(--accent)]"
                        aria-hidden="true"
                      />
                      <span className="truncate text-sm font-semibold text-[var(--text)]">
                        {hit.title}
                      </span>
                    </div>
                    <p className="truncate pl-6 font-mono text-xs text-[var(--text-muted)]">
                      {pathWords(hit.path)}
                    </p>
                    {hit.snippet.length > 0 ? (
                      <div className="pl-6 pt-0.5">
                        <SearchSnippet parts={hit.snippet} />
                      </div>
                    ) : null}
                  </div>
                  <ChevronRight
                    className="mt-0.5 h-4 w-4 shrink-0 text-[var(--text-muted)]"
                    aria-hidden="true"
                  />
                </Link>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
