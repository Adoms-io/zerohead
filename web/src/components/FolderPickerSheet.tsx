import { useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, MutableRefObject } from "react";
import {
  ArrowUp,
  ChevronRight,
  CornerDownLeft,
  Eye,
  EyeOff,
  Folder,
  FolderGit2,
  FolderPlus,
  Home,
  Pencil,
  Search,
} from "lucide-react";
import { useCreateDir, useListDirs } from "../api/hooks";
import type { FsListDirsResult } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { looksAbsolutePath, pathBasename, pathParent, splitBreadcrumbs } from "../lib/paths";
import { Sheet } from "./Sheet";
import { Button, InlineAlert, LoadingState } from "./ui";

export interface FolderPickerSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initialPath?: string;
  title?: string;
  description?: string;
  recentPaths?: string[];
  recentLabels?: Record<string, string>;
  onSelect: (path: string) => void;
}

function normalizeInitialPath(initialPath?: string): string | undefined {
  const trimmed = initialPath?.trim() ?? "";
  return trimmed.length > 0 && looksAbsolutePath(trimmed) ? trimmed : undefined;
}

export function FolderPickerSheet({
  open,
  onOpenChange,
  initialPath,
  title = "Choose a folder",
  description,
  recentPaths = [],
  recentLabels,
  onSelect,
}: FolderPickerSheetProps) {
  const escapeHandlerRef = useRef<((event: globalThis.KeyboardEvent) => void) | null>(null);
  const resolvedInitial = normalizeInitialPath(initialPath);

  return (
    <Sheet
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      description={description ?? "Browse folders on this computer and pick one."}
      size="lg"
      onEscapeKeyDown={(event) => escapeHandlerRef.current?.(event)}
    >
      {open ? (
        <FolderPickerBody
          key={resolvedInitial ?? "__home__"}
          initialPath={resolvedInitial}
          recentPaths={recentPaths}
          recentLabels={recentLabels}
          onOpenChange={onOpenChange}
          onSelect={onSelect}
          escapeHandlerRef={escapeHandlerRef}
        />
      ) : null}
    </Sheet>
  );
}

interface FolderPickerBodyProps {
  initialPath: string | undefined;
  recentPaths: string[];
  recentLabels?: Record<string, string>;
  onOpenChange: (open: boolean) => void;
  onSelect: (path: string) => void;
  escapeHandlerRef: MutableRefObject<((event: globalThis.KeyboardEvent) => void) | null>;
}

function FolderPickerBody({
  initialPath,
  recentPaths,
  recentLabels,
  onOpenChange,
  onSelect,
  escapeHandlerRef,
}: FolderPickerBodyProps) {
  const [browsingPath, setBrowsingPath] = useState<string | undefined>(initialPath);
  const [usingInitialPath, setUsingInitialPath] = useState(Boolean(initialPath));
  const [fallbackNotice, setFallbackNotice] = useState<string | null>(null);
  const [pathError, setPathError] = useState<string | null>(null);
  const [lastMeta, setLastMeta] = useState<FsListDirsResult | null>(null);

  const [filter, setFilter] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState<string | undefined>(undefined);
  const [dirWasTruncated, setDirWasTruncated] = useState(false);
  const [showHidden, setShowHidden] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  const [goToOpen, setGoToOpen] = useState(false);
  const [goToValue, setGoToValue] = useState("");

  const [newFolderOpen, setNewFolderOpen] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [newFolderError, setNewFolderError] = useState<string | null>(null);

  const listRef = useRef<HTMLDivElement | null>(null);
  const optionRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const scrollPendingRef = useRef(false);
  const goToInputRef = useRef<HTMLInputElement | null>(null);
  const newFolderInputRef = useRef<HTMLInputElement | null>(null);

  // Register Radix Dialog Escape handler so Escape closes inline panels before closing the sheet.
  useEffect(() => {
    escapeHandlerRef.current = (event) => {
      if (goToOpen) {
        event.preventDefault();
        setGoToOpen(false);
        setPathError(null);
        return;
      }
      if (newFolderOpen) {
        event.preventDefault();
        setNewFolderOpen(false);
        setNewFolderError(null);
      }
    };
    return () => {
      escapeHandlerRef.current = null;
    };
  }, [escapeHandlerRef, goToOpen, newFolderOpen]);

  // Debounce server-side query only when the directory exceeded 500 entries.
  useEffect(() => {
    if (!dirWasTruncated) {
      setDebouncedQuery(undefined);
      return;
    }
    const trimmed = filter.trim();
    const timer = setTimeout(() => {
      setDebouncedQuery(trimmed.length > 0 ? trimmed : undefined);
    }, 200);
    return () => clearTimeout(timer);
  }, [dirWasTruncated, filter]);

  const listQuery = useListDirs(
    {
      ...(browsingPath ? { path: browsingPath } : {}),
      show_hidden: showHidden,
      ...(dirWasTruncated && debouncedQuery ? { query: debouncedQuery } : {}),
    },
    true,
  );
  const createDir = useCreateDir();

  // Retain the last successful metadata so chrome (Quick places, Breadcrumbs, Up, footer)
  // stays visible and clickable if a subsequent folder open fails.
  useEffect(() => {
    if (listQuery.data && !listQuery.isPlaceholderData) {
      setLastMeta(listQuery.data);
    }
  }, [listQuery.data, listQuery.isPlaceholderData]);

  // Track whether the untruncated view of the current folder hit the 500-entry cap.
  useEffect(() => {
    if (listQuery.data && !debouncedQuery && listQuery.data.truncated) {
      setDirWasTruncated(true);
    }
  }, [listQuery.data, debouncedQuery]);

  // Fall back to Home when initialPath is missing or unreadable.
  useEffect(() => {
    if (!usingInitialPath || !listQuery.isError) return;
    setUsingInitialPath(false);
    setBrowsingPath(undefined);
    setDirWasTruncated(false);
    setPathError(null);
    setFallbackNotice("Could not open that folder — showing Home instead.");
  }, [usingInitialPath, listQuery.isError]);

  // Focus inline inputs when toggled open.
  useEffect(() => {
    if (goToOpen) {
      goToInputRef.current?.focus();
    }
  }, [goToOpen]);

  useEffect(() => {
    if (newFolderOpen) {
      newFolderInputRef.current?.focus();
    }
  }, [newFolderOpen]);

  const data = listQuery.data;
  const meta = data ?? lastMeta;
  const displayPath = data?.current ?? browsingPath ?? lastMeta?.current;
  const upTarget = listQuery.isError
    ? browsingPath && lastMeta?.current && browsingPath !== lastMeta.current
      ? lastMeta.current
      : browsingPath
        ? pathParent(browsingPath)
        : (lastMeta?.parent ?? null)
    : (data?.parent ?? null);

  const visibleEntries = useMemo(() => {
    const entries = data?.entries ?? [];
    const q = filter.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((entry) => entry.name.toLowerCase().includes(q));
  }, [data?.entries, filter]);

  optionRefs.current.length = visibleEntries.length;

  useEffect(() => {
    setActiveIndex(0);
  }, [visibleEntries.length, data?.current]);

  useEffect(() => {
    if (!scrollPendingRef.current) return;
    scrollPendingRef.current = false;
    optionRefs.current[activeIndex]?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex]);

  const breadcrumbs = useMemo(
    () => (displayPath ? splitBreadcrumbs(displayPath) : []),
    [displayPath],
  );

  const uniqueRecents = useMemo(() => {
    const seen = new Set<string>();
    if (meta?.home) seen.add(meta.home);
    for (const r of meta?.roots ?? []) {
      seen.add(r);
    }
    const out: string[] = [];
    for (const raw of recentPaths) {
      const trimmed = raw.trim();
      if (!trimmed || seen.has(trimmed) || !looksAbsolutePath(trimmed)) continue;
      seen.add(trimmed);
      out.push(trimmed);
      if (out.length >= 4) break;
    }
    return out;
  }, [recentPaths, meta?.home, meta?.roots]);

  function navigateTo(nextPath: string | undefined) {
    setUsingInitialPath(false);
    setFallbackNotice(null);
    setPathError(null);
    setFilter("");
    setDebouncedQuery(undefined);
    setDirWasTruncated(false);
    setActiveIndex(0);
    setNewFolderOpen(false);
    setNewFolderError(null);
    setBrowsingPath(nextPath);
  }

  function handleConfirmSelection() {
    if (!data?.current || listQuery.isError) return;
    onSelect(data.current);
    onOpenChange(false);
  }

  function handleGoToSubmit() {
    const trimmed = goToValue.trim();
    if (!trimmed) {
      setGoToOpen(false);
      setPathError(null);
      return;
    }
    if (!looksAbsolutePath(trimmed)) {
      setPathError("Enter an absolute folder path.");
      return;
    }
    setGoToOpen(false);
    setGoToValue("");
    navigateTo(trimmed);
  }

  async function handleCreateFolder() {
    if (!data?.current || listQuery.isError || createDir.isPending) return;
    const trimmed = newFolderName.trim();
    if (!trimmed) {
      setNewFolderError("Folder name is required.");
      return;
    }
    setNewFolderError(null);
    try {
      const res = await createDir.mutateAsync({
        parent: data.current,
        name: trimmed,
      });
      setNewFolderName("");
      setNewFolderOpen(false);
      navigateTo(res.entry.path);
    } catch (err) {
      setNewFolderError(formatErrorMessage(err, "Could not create folder."));
    }
  }

  function handleContainerKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    // Cmd/Ctrl+Enter always confirms the current folder when valid.
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
      if (data?.current && !listQuery.isError) {
        e.preventDefault();
        handleConfirmSelection();
      }
      return;
    }

    const target = e.target as HTMLElement | null;
    const tag = target?.tagName;
    const isTextInput = tag === "INPUT" || tag === "TEXTAREA";
    const isSearchInput =
      isTextInput && (target as HTMLInputElement).type === "search";
    const isButton = Boolean(target?.closest("button"));
    const isListbox = target === listRef.current;
    const isOptionButton = Boolean(target?.closest('[role="option"]'));

    if (e.key === "Escape") {
      if (goToOpen) {
        e.preventDefault();
        e.stopPropagation();
        setGoToOpen(false);
        setPathError(null);
        return;
      }
      if (newFolderOpen) {
        e.preventDefault();
        e.stopPropagation();
        setNewFolderOpen(false);
        setNewFolderError(null);
        return;
      }
      return;
    }

    // Inline Go-to-path / New-folder inputs handle their own keys.
    if (isTextInput && !isSearchInput) {
      return;
    }

    if (e.key === "ArrowDown" && (isSearchInput || isListbox || isOptionButton)) {
      if (visibleEntries.length > 0) {
        e.preventDefault();
        const nextIdx = Math.min(activeIndex + 1, visibleEntries.length - 1);
        scrollPendingRef.current = true;
        setActiveIndex(nextIdx);
        if (isOptionButton) {
          optionRefs.current[nextIdx]?.focus();
        }
      }
      return;
    }

    if (e.key === "ArrowUp" && (isSearchInput || isListbox || isOptionButton)) {
      if (visibleEntries.length > 0) {
        e.preventDefault();
        const nextIdx = Math.max(activeIndex - 1, 0);
        scrollPendingRef.current = true;
        setActiveIndex(nextIdx);
        if (isOptionButton) {
          optionRefs.current[nextIdx]?.focus();
        }
      }
      return;
    }

    // Never intercept Enter on focused <button> elements (let their native onClick run).
    if (isButton) {
      return;
    }

    if (
      (e.key === "Enter" && (isSearchInput || isListbox)) ||
      (e.key === "ArrowRight" && isListbox)
    ) {
      const active = visibleEntries[activeIndex];
      if (active) {
        e.preventDefault();
        navigateTo(active.path);
      }
      return;
    }

    if (
      (e.key === "Backspace" || e.key === "ArrowLeft") &&
      isListbox &&
      filter.length === 0 &&
      upTarget
    ) {
      e.preventDefault();
      navigateTo(upTarget);
    }
  }

  return (
    <div className="space-y-3" onKeyDown={handleContainerKeyDown}>
      {fallbackNotice ? (
        <InlineAlert tone="warning">{fallbackNotice}</InlineAlert>
      ) : null}
      {pathError ? <InlineAlert>{pathError}</InlineAlert> : null}

      {/* Quick places strip */}
      {meta ? (
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => navigateTo(meta.home)}
            title={meta.home}
            className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs font-medium transition-colors cursor-pointer ${
              displayPath === meta.home && !listQuery.isError
                ? "border-[var(--border-strong)] bg-[var(--current)] text-[var(--text)]"
                : "border-[var(--border)] bg-[var(--bg)] text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
            }`}
          >
            <Home className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Home</span>
          </button>
          {meta.roots.map((root) => (
            <button
              key={root}
              type="button"
              onClick={() => navigateTo(root)}
              title={root}
              className={`inline-flex min-h-11 sm:min-h-9 items-center rounded-lg border px-2.5 py-1 font-mono text-xs transition-colors cursor-pointer ${
                displayPath === root && !listQuery.isError
                  ? "border-[var(--border-strong)] bg-[var(--current)] text-[var(--text)]"
                  : "border-[var(--border)] bg-[var(--bg)] text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`}
            >
              {root}
            </button>
          ))}
          {uniqueRecents.map((recent) => (
            <button
              key={recent}
              type="button"
              onClick={() => navigateTo(recent)}
              title={recent}
              className={`inline-flex min-h-11 sm:min-h-9 max-w-44 items-center truncate rounded-lg border px-2.5 py-1 text-xs transition-colors cursor-pointer ${
                displayPath === recent && !listQuery.isError
                  ? "border-[var(--border-strong)] bg-[var(--current)] text-[var(--text)]"
                  : "border-[var(--border)] bg-[var(--bg)] text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`}
            >
              <span className="truncate">{recentLabels?.[recent] || pathBasename(recent) || recent}</span>
            </button>
          ))}
        </div>
      ) : null}

      {/* Breadcrumb & Go-to-path bar */}
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          type="button"
          variant="secondary"
          size="sm"
          aria-label="Up"
          disabled={!upTarget || listQuery.isFetching}
          onClick={() => {
            if (upTarget) navigateTo(upTarget);
          }}
        >
          <ArrowUp className="h-4 w-4" aria-hidden="true" />
        </Button>

        <nav
          aria-label="Current folder path"
          className="flex min-h-11 sm:min-h-9 min-w-0 flex-1 flex-wrap items-center gap-0.5 rounded-lg border border-[var(--border)] bg-[var(--bg)] px-2 py-1"
        >
          {breadcrumbs.map((seg, idx) => (
            <span key={seg.path} className="inline-flex min-w-0 items-center">
              {idx > 0 ? (
                <ChevronRight
                  className="mx-0.5 h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
                  aria-hidden="true"
                />
              ) : null}
              <button
                type="button"
                onClick={() => navigateTo(seg.path)}
                className={`inline-flex min-h-11 sm:min-h-7 max-w-[10rem] sm:max-w-[14rem] items-center truncate rounded px-2 sm:px-1.5 py-0.5 font-mono text-xs transition-colors cursor-pointer ${
                  idx === breadcrumbs.length - 1
                    ? "font-semibold text-[var(--text)]"
                    : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                }`}
              >
                <span className="truncate">{seg.label}</span>
              </button>
            </span>
          ))}
        </nav>

        <Button
          type="button"
          variant="ghost"
          size="sm"
          aria-label="Go to path"
          aria-expanded={goToOpen}
          onClick={() => {
            setGoToOpen((prev) => {
              const next = !prev;
              if (next && displayPath) setGoToValue(displayPath);
              return next;
            });
            setPathError(null);
          }}
        >
          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
          <span className="hidden sm:inline">Go to path</span>
        </Button>
      </div>

      {goToOpen ? (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg)] p-2">
          <input
            ref={goToInputRef}
            type="text"
            value={goToValue}
            onChange={(e) => setGoToValue(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                handleGoToSubmit();
              }
            }}
            placeholder="/srv/repos"
            aria-label="Go to folder path"
            className="min-h-11 sm:min-h-9 min-w-0 flex-1 rounded-md border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1 font-mono text-base sm:text-xs text-[var(--text)] placeholder:text-[var(--text-muted)]"
          />
          <Button type="button" size="sm" variant="primary" onClick={handleGoToSubmit}>
            <CornerDownLeft className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Open</span>
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              setGoToOpen(false);
              setPathError(null);
            }}
          >
            Cancel
          </Button>
        </div>
      ) : null}

      {/* Toolbar: filter, hidden toggle, new folder */}
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-44 flex-1">
          <Search
            className="pointer-events-none absolute top-1/2 left-2.5 h-4 w-4 -translate-y-1/2 text-[var(--text-muted)]"
            aria-hidden="true"
          />
          <input
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter folders…"
            aria-label="Filter folders"
            className="min-h-11 sm:min-h-9 w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] py-1.5 pr-3 pl-8 text-base sm:text-sm text-[var(--text)] placeholder:text-[var(--text-muted)]"
          />
        </div>

        <Button
          type="button"
          variant="secondary"
          size="sm"
          aria-pressed={showHidden}
          onClick={() => {
            setShowHidden((prev) => !prev);
            setDirWasTruncated(false);
            setDebouncedQuery(undefined);
          }}
        >
          {showHidden ? (
            <Eye className="h-4 w-4" aria-hidden="true" />
          ) : (
            <EyeOff className="h-4 w-4" aria-hidden="true" />
          )}
          <span>Hidden</span>
        </Button>

        <Button
          type="button"
          variant="secondary"
          size="sm"
          aria-expanded={newFolderOpen}
          disabled={!data?.current || listQuery.isError}
          onClick={() => {
            setNewFolderOpen((prev) => !prev);
            setNewFolderError(null);
          }}
        >
          <FolderPlus className="h-4 w-4" aria-hidden="true" />
          <span>New folder</span>
        </Button>
      </div>

      {newFolderOpen ? (
        <div className="space-y-2 rounded-lg border border-[var(--border)] bg-[var(--bg)] p-2.5">
          <div className="flex flex-wrap items-center gap-2">
            <input
              ref={newFolderInputRef}
              type="text"
              value={newFolderName}
              onChange={(e) => setNewFolderName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleCreateFolder();
                }
              }}
              placeholder="New folder name"
              aria-label="New folder name"
              disabled={createDir.isPending}
              className="min-h-11 sm:min-h-9 min-w-0 flex-1 rounded-md border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1 text-base sm:text-sm text-[var(--text)] placeholder:text-[var(--text-muted)]"
            />
            <Button
              type="button"
              size="sm"
              variant="primary"
              disabled={createDir.isPending || !newFolderName.trim()}
              onClick={() => void handleCreateFolder()}
            >
              {createDir.isPending ? "Creating…" : "Create"}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={createDir.isPending}
              onClick={() => {
                setNewFolderOpen(false);
                setNewFolderError(null);
              }}
            >
              Cancel
            </Button>
          </div>
          {newFolderError ? <InlineAlert>{newFolderError}</InlineAlert> : null}
        </div>
      ) : null}

      {/* Directory list */}
      <div
        ref={listRef}
        role="listbox"
        aria-label="Folders"
        className="max-h-72 min-h-48 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg)]"
      >
        {listQuery.isLoading && !data ? (
          <LoadingState label="Loading folders…" />
        ) : listQuery.isError && !usingInitialPath ? (
          <div className="p-4">
            <InlineAlert>
              {formatErrorMessage(listQuery.error, "Could not list folders.")}
            </InlineAlert>
          </div>
        ) : visibleEntries.length === 0 ? (
          <p className="px-4 py-10 text-center text-sm text-[var(--text-muted)]">
            {filter.trim() ? `No folders match “${filter.trim()}”.` : "No subfolders here."}
          </p>
        ) : (
          <div className="divide-y divide-[var(--border)]">
            {visibleEntries.map((entry, idx) => {
              const isActive = idx === activeIndex;
              return (
                <button
                  key={entry.path}
                  ref={(el) => {
                    optionRefs.current[idx] = el;
                  }}
                  type="button"
                  role="option"
                  aria-selected={isActive}
                  onClick={() => navigateTo(entry.path)}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onFocus={() => setActiveIndex(idx)}
                  className={`flex min-h-11 w-full items-center justify-between gap-2 px-3 py-2 text-left text-sm transition-colors cursor-pointer ${
                    isActive
                      ? "bg-[var(--current)] text-[var(--text)]"
                      : "text-[var(--text)] hover:bg-[var(--surface-hover)]"
                  }`}
                >
                  <span className="flex min-w-0 items-center gap-2.5">
                    {entry.is_git_repo ? (
                      <FolderGit2
                        className="h-4 w-4 shrink-0 text-[var(--text-secondary)]"
                        aria-hidden="true"
                      />
                    ) : (
                      <Folder
                        className="h-4 w-4 shrink-0 text-[var(--text-muted)]"
                        aria-hidden="true"
                      />
                    )}
                    <span className="truncate">{entry.name}</span>
                    {entry.is_git_repo ? (
                      <span className="shrink-0 rounded border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]">
                        Git
                      </span>
                    ) : null}
                  </span>
                  {entry.has_children ? (
                    <ChevronRight
                      className="h-4 w-4 shrink-0 text-[var(--text-muted)]"
                      aria-hidden="true"
                    />
                  ) : null}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {data?.truncated ? (
        <p className="text-xs text-[var(--text-muted)]">
          Showing the first 500 folders. Filter to narrow results.
        </p>
      ) : null}

      {/* Footer */}
      <div className="flex flex-col gap-3 border-t border-[var(--border)] pt-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex min-w-0 items-center gap-2">
          <span
            className="truncate font-mono text-xs text-[var(--text-secondary)]"
            title={displayPath}
          >
            {displayPath ?? "…"}
          </span>
          {data?.current_is_git_repo ? (
            <span className="shrink-0 rounded border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]">
              Git repository
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 justify-end gap-2">
          <Button type="button" variant="ghost" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button
            type="button"
            variant="primary"
            disabled={!data?.current || listQuery.isError}
            onClick={handleConfirmSelection}
          >
            Select this folder
          </Button>
        </div>
      </div>
    </div>
  );
}
