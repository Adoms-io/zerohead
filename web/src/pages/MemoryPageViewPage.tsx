import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useParams } from "react-router";
import { AlertTriangle, Eye, Pencil, RefreshCw, Save } from "lucide-react";
import { queryKeys } from "../api/events";
import {
  useKnownAgents,
  useDeleteMemoryPage,
  useMemoryChanges,
  useMemoryPage,
  useMemoryProposals,
  useWriteMemoryPage,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { isApiError, type MemoryChange, type MemoryPage } from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { ConfirmDialog } from "../components/memory/ConfirmDialog";
import { PageHistory } from "../components/memory/PageHistory";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import {
  Button,
  Card,
  ErrorState,
  Field,
  InlineAlert,
  Input,
  OfflineState,
  Textarea,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { agoWords } from "../lib/agentsState";
import { formatTimestamp } from "../lib/format";
import { useNow } from "../lib/useNow";
import { memoryName, readOnlyNote, scopeParams, useMemoryScope } from "../lib/memoryScope";
import {
  crumbPath,
  decodeMemoryPageSplat,
  formatMemoryAuthor,
  formatProposalAuthor,
  isHandoffPath,
  withoutTitleHeading,
} from "../lib/memory";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

interface EditConflict {
  kind: "updated" | "deleted";
  status: "loading" | "ready" | "error";
  latestPage: MemoryPage | null;
  fetchError: string | null;
}

export function MemoryPageViewPage() {
  const pathWords = useMemoryPathWords();
  const params = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const pagePath = decodeMemoryPageSplat(params["*"]);
  const { activeCompanyId, client, connection, reconnectNow } = useApi();
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();
  const scope = useMemoryScope();
  const agentId = scope.agentId;

  const pageQuery = useMemoryPage(activeCompanyId, pagePath, agentId);
  // Set when the owner undoes the change that wrote this page: the undo removes it.
  const [undoneAway, setUndoneAway] = useState(false);
  const agentsQuery = useKnownAgents(activeCompanyId);
  const proposalsQuery = useMemoryProposals(activeCompanyId, agentId);
  const historyQuery = useMemoryChanges(activeCompanyId, { path: pagePath, agentId });
  const now = useNow(true, 30_000);
  const writePage = useWriteMemoryPage();
  const deletePage = useDeleteMemoryPage();

  const [editing, setEditing] = useState(false);
  const [editorMode, setEditorMode] = useState<"write" | "preview">("write");
  const [draft, setDraft] = useState("");
  const [baseContent, setBaseContent] = useState("");
  const [baseRevision, setBaseRevision] = useState("");
  const [note, setNote] = useState("");
  const [saveError, setSaveError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [conflict, setConflict] = useState<EditConflict | null>(null);
  const [confirmLoadOpen, setConfirmLoadOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const saveInFlightRef = useRef(false);
  const inFlightChangesRef = useRef<MemoryChange[]>([]);
  const fetchSeqRef = useRef(0);
  const fetchInFlightRef = useRef(false);
  const editingRef = useRef(false);
  const dismissedRevisionRef = useRef<string | null>(null);

  useEffect(() => {
    editingRef.current = editing;
  }, [editing]);

  const page = pageQuery.data;
  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );

  const isDirty = editing && (draft !== baseContent || note.trim().length > 0);

  // Reset edit state when switching to a different page path
  useEffect(() => {
    fetchSeqRef.current += 1;
    fetchInFlightRef.current = false;
    dismissedRevisionRef.current = null;
    setEditing(false);
    setEditorMode("write");
    setDraft("");
    setBaseContent("");
    setBaseRevision("");
    setNote("");
    setSaveError(null);
    setNotice(null);
    setConflict(null);
    setConfirmLoadOpen(false);
    setDeleteOpen(false);
    setDeleteError(null);
  }, [pagePath]);

  // Register unsaved-changes guard at the router level
  useEffect(() => {
    setUnsavedGuard(isDirty);
    return () => {
      setUnsavedGuard(false);
    };
  }, [isDirty, setUnsavedGuard]);

  const fetchLatestVersion = useCallback(
    async (kindHint: "updated" | "deleted") => {
      if (!activeCompanyId || !pagePath) return;
      dismissedRevisionRef.current = null;
      const seq = ++fetchSeqRef.current;
      const alreadyFetching = fetchInFlightRef.current;
      fetchInFlightRef.current = true;
      setConflict({
        kind: kindHint,
        status: "loading",
        latestPage: null,
        fetchError: null,
      });

      const pageKey = queryKeys.memoryPage(activeCompanyId, pagePath, agentId);
      try {
        const latest = alreadyFetching
          ? (
              await client.rpc("memory.read", {
                company_id: activeCompanyId,
                ...scopeParams(agentId),
                path: pagePath,
              })
            ).page
          : await queryClient.fetchQuery<MemoryPage>({
              queryKey: pageKey,
              queryFn: async () =>
                (
                  await client.rpc("memory.read", {
                    company_id: activeCompanyId,
                    ...scopeParams(agentId),
                    path: pagePath,
                  })
                ).page,
              staleTime: 0,
            });
        if (seq !== fetchSeqRef.current || !editingRef.current) return;
        queryClient.setQueryData<MemoryPage>(pageKey, latest);
        setConflict({
          kind: "updated",
          status: "ready",
          latestPage: latest,
          fetchError: null,
        });
      } catch (err) {
        if (seq !== fetchSeqRef.current || !editingRef.current) return;
        if (isApiError(err) && err.code === "not_found") {
          setConflict({
            kind: "deleted",
            status: "ready",
            latestPage: null,
            fetchError: null,
          });
        } else {
          setConflict({
            kind: kindHint,
            status: "error",
            latestPage: null,
            fetchError: formatErrorMessage(
              err,
              "Could not load the latest version of this page.",
            ),
          });
        }
      } finally {
        if (seq === fetchSeqRef.current) {
          fetchInFlightRef.current = false;
        }
      }
    },
    [activeCompanyId, agentId, pagePath, client, queryClient],
  );

  // Detect external updates that arrive via cache refetch (e.g. after reconnect)
  // without ever treating the stale base revision as a new version.
  useEffect(() => {
    if (!editing || !page || !baseRevision || saveInFlightRef.current) return;
    if (
      page.revision !== baseRevision &&
      page.revision !== dismissedRevisionRef.current
    ) {
      setConflict((prev) => {
        if (
          prev &&
          prev.status === "ready" &&
          prev.latestPage?.revision === page.revision
        ) {
          return prev;
        }
        return {
          kind: "updated",
          status: "ready",
          latestPage: page,
          fetchError: null,
        };
      });
    }
  }, [editing, page, baseRevision]);

  // Listen to live memory.changed events at all times while editing (including
  // while a save is in flight — nothing swallows them).
  useEffect(() => {
    if (!editing || !activeCompanyId || !pagePath) return;
    return client.onEvent((frame) => {
      if (
        frame.event !== "memory.changed" ||
        frame.company_id !== activeCompanyId ||
        // Another memory's change, even to a page of the same path, is not this page's.
        (frame.data.agent_id ?? null) !== agentId
      ) {
        return;
      }
      const touched = frame.data.change.paths.find((p) => p.path === pagePath);
      if (!touched) return;
      if (saveInFlightRef.current) {
        inFlightChangesRef.current.push(frame.data.change);
      }
      const kind = touched.action === "deleted" ? "deleted" : "updated";
      void fetchLatestVersion(kind);
    });
  }, [editing, activeCompanyId, agentId, pagePath, client, fetchLatestVersion]);

  function startEditing() {
    if (!page) return;
    fetchSeqRef.current += 1;
    fetchInFlightRef.current = false;
    dismissedRevisionRef.current = null;
    setBaseContent(page.content);
    setBaseRevision(page.revision);
    setDraft(page.content);
    setNote("");
    setSaveError(null);
    setNotice(null);
    setConflict(null);
    setConfirmLoadOpen(false);
    setEditorMode("write");
    setEditing(true);
  }

  function handleCancelEdit() {
    confirmLeave(() => {
      fetchSeqRef.current += 1;
      fetchInFlightRef.current = false;
      setEditing(false);
      setSaveError(null);
      setConflict(null);
      setConfirmLoadOpen(false);
    });
  }

  async function saveWithRevision(expectedBaseRevision: string) {
    if (!activeCompanyId || !pagePath) return;
    setSaveError(null);
    setNotice(null);
    saveInFlightRef.current = true;
    inFlightChangesRef.current = [];
    try {
      const result = await writePage.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(agentId),
        path: pagePath,
        content: draft,
        base_revision: expectedBaseRevision,
        ...(note.trim() ? { message: note.trim() } : {}),
      });
      const externalChanges = inFlightChangesRef.current.filter(
        (c) => c.id !== result.change.id,
      );
      if (externalChanges.length > 0) {
        // Another writer also changed this page while our save was in flight.
        // Keep the editor open and show the latest state instead of swallowing it.
        const latestExternal = externalChanges[externalChanges.length - 1]!;
        const touched = latestExternal.paths.find((p) => p.path === pagePath);
        setBaseRevision(result.revision);
        void fetchLatestVersion(
          touched?.action === "deleted" ? "deleted" : "updated",
        );
        return;
      }

      fetchSeqRef.current += 1;
      fetchInFlightRef.current = false;
      setBaseContent(draft);
      setBaseRevision(result.revision);
      setUnsavedGuard(false);
      setEditing(false);
      setConflict(null);
      setConfirmLoadOpen(false);
      setNote("");
      setNotice(
        result.change.changed
          ? "Page saved."
          : "No changes to save — content is unchanged.",
      );
    } catch (err) {
      if (isApiError(err) && err.code === "conflict") {
        void fetchLatestVersion("updated");
      } else {
        setSaveError(formatErrorMessage(err, "Could not save page."));
      }
    } finally {
      saveInFlightRef.current = false;
      inFlightChangesRef.current = [];
    }
  }

  function handleSave(e: FormEvent) {
    e.preventDefault();
    if (conflict) return;
    void saveWithRevision(baseRevision);
  }

  function handleSaveAnyway() {
    if (!conflict || conflict.status !== "ready") return;
    const targetRevision =
      conflict.kind === "deleted"
        ? "absent"
        : (conflict.latestPage?.revision ?? null);
    if (!targetRevision) return;
    void saveWithRevision(targetRevision);
  }

  function handleConfirmLoadNewVersion() {
    if (!conflict || conflict.status !== "ready" || !conflict.latestPage) {
      setConfirmLoadOpen(false);
      return;
    }
    const nextPage = conflict.latestPage;
    setDraft(nextPage.content);
    setBaseContent(nextPage.content);
    setBaseRevision(nextPage.revision);
    setConflict(null);
    setSaveError(null);
    setConfirmLoadOpen(false);
  }

  async function handleConfirmDelete() {
    if (!activeCompanyId || !pagePath) return;
    setDeleteError(null);
    try {
      await deletePage.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(agentId),
        path: pagePath,
        ...(page?.revision ? { base_revision: page.revision } : {}),
      });
      setUnsavedGuard(false);
      setDeleteOpen(false);
      void navigate(scope.base);
    } catch (err) {
      if (isApiError(err) && err.code === "conflict") {
        setDeleteError(
          "This page changed since you opened it. Reload the page before deleting.",
        );
        void pageQuery.refetch();
      } else {
        setDeleteError(formatErrorMessage(err, "Could not delete page."));
      }
    }
  }

  const shell = (children: React.ReactNode) => (
    <div className="home memory-page">
      <div className="home-body">
        <div className="col">{children}</div>
      </div>
    </div>
  );
  const crumbOf = (leaf: string) => (
    <p className="crumb">
      {scope.agentId ? (
        <>
          <Link to={`/agents/${encodeURIComponent(scope.agentId)}`}>{scope.agentName ?? "Agent"}</Link> /{" "}
        </>
      ) : null}
      <Link to={scope.base}>Memory</Link> / {leaf}
    </p>
  );

  if (!pagePath) {
    return shell(
      <ErrorState title="No page specified" message="Choose a page from the Memory pages list." />,
    );
  }

  if (undoneAway) {
    return shell(
      <>
        {crumbOf(crumbPath(pathWords(pagePath)))}
        <h1 className="say">That page is gone.</h1>
        <p className="sub">
          You undid the change that wrote it, so the undo removed this page. The change is in the{" "}
          <Link to={`${scope.base}/changes?path=${encodeURIComponent(pagePath)}`}>Changes feed</Link>, and
          undoing the undo brings the page back.
        </p>
      </>,
    );
  }

  if (pageQuery.isLoading) {
    return shell(
      <>
        {crumbOf(crumbPath(pathWords(pagePath)))}
        <h1 className="say">One moment.</h1>
        <p className="sub">Loading this page.</p>
      </>,
    );
  }

  if (!page && !pageQuery.isError && connection.state !== "connected") {
    return shell(
      <>
        {crumbOf(crumbPath(pathWords(pagePath)))}
        <OfflineState resource="this page" onReconnect={reconnectNow} />
      </>,
    );
  }

  if ((pageQuery.isError || !page) && !editing) {
    return shell(
      <>
        {crumbOf(crumbPath(pathWords(pagePath)))}
        <ErrorState
          title="Could not load memory page"
          message={formatErrorMessage(pageQuery.error, "This page may have been deleted or moved.")}
          onRetry={() => void pageQuery.refetch()}
        />
      </>,
    );
  }

  const isHandoff = isHandoffPath(pagePath);
  const changedAt = page?.changed_at ?? null;
  const lastAuthor = page?.changed_by
    ? formatMemoryAuthor(page.changed_by.id, page.changed_by.name, agentsById)
    : null;
  const waiting = (proposalsQuery.data ?? []).filter((p) => p.path === pagePath);
  const changeCount = (historyQuery.data?.pages ?? []).reduce((n, p) => n + p.changes.length, 0);
  const canLoadNewVersion =
    conflict?.kind === "updated" && conflict.status === "ready" && conflict.latestPage !== null;
  const canSaveAnyway =
    conflict !== null &&
    conflict.status === "ready" &&
    (conflict.kind === "deleted" || conflict.latestPage !== null) &&
    !writePage.isPending;

  return (
    <div className="home memory-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              {crumbOf(crumbPath(pathWords(pagePath)))}
              <h1 className="say say-name">{page?.title ?? pagePath}</h1>
              <p className="meta-row">
                {lastAuthor ? (
                  <span className="who">
                    <AgentFace name={lastAuthor} small />
                    {lastAuthor}
                  </span>
                ) : null}
                {changedAt !== null ? (
                  <time dateTime={new Date(changedAt).toISOString()} title={formatTimestamp(changedAt)}>
                    Changed {agoWords(changedAt, now)}
                  </time>
                ) : null}
                {historyQuery.data ? (
                  <span>
                    {changeCount}
                    {historyQuery.hasNextPage ? "+" : ""} {changeCount === 1 && !historyQuery.hasNextPage ? "change" : "changes"}
                  </span>
                ) : null}
              </p>
            </div>
            {!editing && !scope.readOnly ? (
              <div className="top-acts">
                <button type="button" className="btn" onClick={startEditing}>
                  Edit
                </button>
                <button
                  type="button"
                  className="btn btn-plain"
                  onClick={() => {
                    setDeleteError(null);
                    setDeleteOpen(true);
                  }}
                >
                  Delete
                </button>
              </div>
            ) : null}
          </header>

          {readOnlyNote(scope) ? (
            <p className="home-note" role="note">
              {readOnlyNote(scope)}
            </p>
          ) : null}
          {isHandoff ? (
            <p className="home-note" role="note">
              This handoff page was written by an older zerohead after a run on this task. zerohead
              no longer writes these pages.
            </p>
          ) : null}

          {notice ? (
            <InlineAlert tone="success" className="mt-4">
              {notice}
            </InlineAlert>
          ) : null}

          {waiting.length > 0 && !editing ? (
            <ul className="slips" aria-label="Changes waiting for your review">
              {waiting.map((proposal) => (
                <li key={proposal.id} className="slip">
                  <div className="slip-body">
                    <p className="slip-say">
                      <b>{formatProposalAuthor(proposal.author, agentsById)}</b> proposes a change to this page.
                    </p>
                    <p className="slip-meta">
                      {scope.agentName ?? "Agents"} read{scope.agentName ? "s" : ""} this version until you approve the change.
                    </p>
                  </div>
                  <div className="slip-acts">
                    <Link to={`${scope.base}/proposals`} className="btn btn-main">
                      Read it
                    </Link>
                  </div>
                </li>
              ))}
            </ul>
          ) : null}

              {editing ? (
                <Card className="page-edit p-4">
                  <form onSubmit={handleSave} className="space-y-4">
                    {conflict ? (
                      <div
                        role="alert"
                        data-testid="memory-edit-conflict"
                        className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text)]"
                      >
                        <p className="flex items-center gap-1.5 font-medium text-[var(--text)]">
                          <AlertTriangle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                          {conflict.kind === "deleted"
                            ? "This page was deleted while you were editing."
                            : "This page changed while you were editing."}
                        </p>
                        <p className="text-[var(--text-secondary)]">
                          {conflict.kind === "deleted"
                            ? "Your text has not been changed. You can keep editing or save anyway to recreate the page."
                            : conflict.status === "loading"
                              ? "Your text has not been changed. Fetching the new version…"
                              : conflict.status === "error"
                                ? "Your text has not been changed, but the new version could not be loaded."
                                : "Your text has not been changed. Load the new version, keep editing your draft, or save anyway on top of the latest version."}
                        </p>
                        {conflict.status === "error" && conflict.fetchError ? (
                          <p className="font-medium text-[var(--danger)]">
                            {conflict.fetchError}
                          </p>
                        ) : null}
                        <div className="flex flex-wrap gap-2">
                          {conflict.kind === "updated" ? (
                            <Button
                              size="sm"
                              variant="primary"
                              disabled={!canLoadNewVersion || writePage.isPending}
                              onClick={() => setConfirmLoadOpen(true)}
                            >
                              {conflict.status === "loading"
                                ? "Loading new version…"
                                : "Load the new version"}
                            </Button>
                          ) : null}
                          {conflict.status === "error" ? (
                            <Button
                              size="sm"
                              variant="secondary"
                              disabled={writePage.isPending}
                              onClick={() => void fetchLatestVersion(conflict.kind)}
                            >
                              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                              Retry fetch
                            </Button>
                          ) : null}
                          <Button
                            size="sm"
                            variant="secondary"
                            disabled={writePage.isPending}
                            onClick={() => {
                              dismissedRevisionRef.current =
                                conflict.latestPage?.revision ?? null;
                              setConflict(null);
                            }}
                          >
                            Keep editing
                          </Button>
                          <Button
                            size="sm"
                            variant="danger"
                            disabled={!canSaveAnyway}
                            onClick={handleSaveAnyway}
                          >
                            {writePage.isPending ? "Saving…" : "Save anyway"}
                          </Button>
                        </div>
                      </div>
                    ) : null}

                    <div className="flex items-center justify-between gap-2">
                      <span className="text-sm font-medium text-[var(--text)]">Content</span>
                      <div
                        role="group"
                        aria-label="Editor view"
                        className="inline-flex rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-0.5"
                      >
                        <button
                          type="button"
                          aria-pressed={editorMode === "write"}
                          onClick={() => setEditorMode("write")}
                          className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1.5 rounded-md px-3 text-xs font-medium cursor-pointer ${
                            editorMode === "write"
                              ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                              : "text-[var(--text-secondary)] hover:text-[var(--text)]"
                          }`}
                        >
                          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                          Write
                        </button>
                        <button
                          type="button"
                          aria-pressed={editorMode === "preview"}
                          onClick={() => setEditorMode("preview")}
                          className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1.5 rounded-md px-3 text-xs font-medium cursor-pointer ${
                            editorMode === "preview"
                              ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                              : "text-[var(--text-secondary)] hover:text-[var(--text)]"
                          }`}
                        >
                          <Eye className="h-3.5 w-3.5" aria-hidden="true" />
                          Preview
                        </button>
                      </div>
                    </div>

                    {editorMode === "write" ? (
                      <Field label="Markdown content" htmlFor="memory-edit-content">
                        <Textarea
                          id="memory-edit-content"
                          rows={14}
                          className="font-mono text-base leading-relaxed"
                          value={draft}
                          onChange={(e) => setDraft(e.target.value)}
                          disabled={writePage.isPending}
                        />
                      </Field>
                    ) : (
                      <div
                        aria-label="Markdown preview"
                        className="min-h-[240px] rounded-lg border border-[var(--border)] bg-[var(--bg)] p-4"
                      >
                        {draft.trim() ? (
                          <SafeMarkdown content={draft} />
                        ) : (
                          <p className="text-sm text-[var(--text-muted)]">Nothing to preview yet.</p>
                        )}
                      </div>
                    )}

                    <Field
                      label="Change note (optional)"
                      htmlFor="memory-edit-note"
                      hint="Recorded in the memory change feed."
                    >
                      <Input
                        id="memory-edit-note"
                        placeholder={`Update ${pagePath}`}
                        value={note}
                        onChange={(e) => setNote(e.target.value)}
                        disabled={writePage.isPending}
                      />
                    </Field>

                    {saveError ? <InlineAlert>{saveError}</InlineAlert> : null}

                    <div className="flex flex-wrap justify-end gap-2 pt-1">
                      <Button
                        variant="ghost"
                        disabled={writePage.isPending}
                        onClick={handleCancelEdit}
                      >
                        Cancel
                      </Button>
                      <Button
                        type="submit"
                        variant="primary"
                        disabled={writePage.isPending || conflict !== null}
                      >
                        <Save className="h-4 w-4" aria-hidden="true" />
                        {writePage.isPending ? "Saving…" : "Save page"}
                      </Button>
                    </div>
                  </form>
                </Card>
          ) : (
            <article className="page-body" aria-label="Page content">
              {page && page.content.trim() ? (
                <SafeMarkdown content={withoutTitleHeading(page.content, page.title)} />
              ) : (
                <p className="home-note">This page is empty.</p>
              )}
            </article>
          )}

          {!editing && activeCompanyId ? (
            <PageHistory
              companyId={activeCompanyId}
              agentId={agentId}
              path={pagePath}
              now={now}
              onPageRemoved={() => setUndoneAway(true)}
            />
          ) : null}
        </div>
      </div>

      <ConfirmDialog
        open={confirmLoadOpen}
        onOpenChange={setConfirmLoadOpen}
        title="Load the new version?"
        description="This will replace your unsaved edits in the editor with the newest version of the page."
        confirmLabel="Load the new version"
        cancelLabel="Keep editing"
        confirmVariant="primary"
        onConfirm={handleConfirmLoadNewVersion}
      />

      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        title="Delete memory page?"
        description={`This deletes ${pagePath} from ${memoryName(scope)}. You can still restore it later by undoing the deletion in the Changes feed.`}
        confirmLabel={deletePage.isPending ? "Deleting…" : "Delete page"}
        confirmVariant="danger"
        busy={deletePage.isPending}
        error={deleteError}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
