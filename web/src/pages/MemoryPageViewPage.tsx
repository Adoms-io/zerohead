import { useEffect, useMemo, useRef, useState } from "react";
import type { FormEvent } from "react";
import { Link, useNavigate, useParams } from "react-router";
import {
  ArrowLeft,
  Eye,
  History,
  Info,
  Pencil,
  Save,
  Trash2,
} from "lucide-react";
import {
  useAgents,
  useDeleteMemoryPage,
  useMemoryChanges,
  useMemoryPage,
  useWriteMemoryPage,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { ConfirmDialog } from "../components/memory/ConfirmDialog";
import { useMemoryUnsavedGuard } from "../components/memory/MemoryLayout";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import {
  Button,
  Card,
  ErrorState,
  Field,
  InlineAlert,
  Input,
  LoadingState,
  OfflineState,
  Textarea,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import {
  buildLastChangeByPath,
  decodeMemoryPageSplat,
  formatMemoryAuthor,
  isHandoffPath,
} from "../lib/memory";

export function MemoryPageViewPage() {
  const params = useParams();
  const navigate = useNavigate();
  const pagePath = decodeMemoryPageSplat(params["*"]);
  const { activeCompanyId, client, connection, reconnectNow } = useApi();
  const { setUnsavedGuard, confirmLeave } = useMemoryUnsavedGuard();

  const pageQuery = useMemoryPage(activeCompanyId, pagePath);
  const changesQuery = useMemoryChanges(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  const writePage = useWriteMemoryPage();
  const deletePage = useDeleteMemoryPage();

  const [editing, setEditing] = useState(false);
  const [editorMode, setEditorMode] = useState<"write" | "preview">("write");
  const [draft, setDraft] = useState("");
  const [baseContent, setBaseContent] = useState("");
  const [note, setNote] = useState("");
  const [saveError, setSaveError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [externalConflict, setExternalConflict] = useState<
    "updated" | "deleted" | null
  >(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const savingSelfRef = useRef(false);

  const page = pageQuery.data;
  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );
  const allChanges = useMemo(
    () => (changesQuery.data?.pages ?? []).flatMap((p) => p.changes),
    [changesQuery.data],
  );
  const lastChange = useMemo(() => {
    if (!pagePath) return null;
    return buildLastChangeByPath(allChanges).get(pagePath) ?? null;
  }, [allChanges, pagePath]);

  const isDirty = editing && (draft !== baseContent || note.trim().length > 0);

  // Reset edit state when switching to a different page path
  useEffect(() => {
    setEditing(false);
    setEditorMode("write");
    setDraft("");
    setBaseContent("");
    setNote("");
    setSaveError(null);
    setNotice(null);
    setExternalConflict(null);
    setDeleteOpen(false);
    setDeleteError(null);
  }, [pagePath]);

  // Register unsaved-changes guard for MemoryTabs + browser tab close
  useEffect(() => {
    setUnsavedGuard(isDirty);
    if (!isDirty) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => {
      window.removeEventListener("beforeunload", onBeforeUnload);
      setUnsavedGuard(false);
    };
  }, [isDirty, setUnsavedGuard]);

  // Detect external updates to this page while editing (never overwrite user's draft)
  useEffect(() => {
    if (!editing || !page || savingSelfRef.current) return;
    if (page.content !== baseContent) {
      setExternalConflict("updated");
    }
  }, [editing, page, baseContent]);

  // Also listen to live memory.changed events so deletions or rapid external writes
  // show the conflict notice immediately while editing.
  useEffect(() => {
    if (!editing || !activeCompanyId || !pagePath) return;
    return client.onEvent((frame) => {
      if (
        frame.event !== "memory.changed" ||
        frame.company_id !== activeCompanyId ||
        savingSelfRef.current
      ) {
        return;
      }
      const touched = frame.data.change.paths.find((p) => p.path === pagePath);
      if (!touched) return;
      setExternalConflict(touched.action === "deleted" ? "deleted" : "updated");
    });
  }, [editing, activeCompanyId, pagePath, client]);

  function startEditing() {
    if (!page) return;
    setBaseContent(page.content);
    setDraft(page.content);
    setNote("");
    setSaveError(null);
    setNotice(null);
    setExternalConflict(null);
    setEditorMode("write");
    setEditing(true);
  }

  function handleCancelEdit() {
    confirmLeave(() => {
      setEditing(false);
      setSaveError(null);
      setExternalConflict(null);
    });
  }

  function handleBackToPages() {
    confirmLeave(() => {
      void navigate("/memory");
    });
  }

  async function handleSave(e: FormEvent) {
    e.preventDefault();
    if (!activeCompanyId || !pagePath) return;
    setSaveError(null);
    setNotice(null);
    savingSelfRef.current = true;
    try {
      const change = await writePage.mutateAsync({
        company_id: activeCompanyId,
        path: pagePath,
        content: draft,
        ...(note.trim() ? { message: note.trim() } : {}),
      });
      setBaseContent(draft);
      setEditing(false);
      setExternalConflict(null);
      setNote("");
      setNotice(
        change.changed ? "Page saved." : "No changes to save — content is unchanged.",
      );
    } catch (err) {
      setSaveError(formatErrorMessage(err, "Could not save page."));
    } finally {
      savingSelfRef.current = false;
    }
  }

  async function handleConfirmDelete() {
    if (!activeCompanyId || !pagePath) return;
    setDeleteError(null);
    try {
      await deletePage.mutateAsync({
        company_id: activeCompanyId,
        path: pagePath,
      });
      setUnsavedGuard(false);
      setDeleteOpen(false);
      void navigate("/memory");
    } catch (err) {
      setDeleteError(formatErrorMessage(err, "Could not delete page."));
    }
  }

  if (!pagePath) {
    return (
      <ErrorState
        title="No page specified"
        message="Choose a page from the Memory pages list."
      />
    );
  }

  if (pageQuery.isLoading) {
    return <LoadingState label="Loading page…" />;
  }

  if (!page && !pageQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        <Link
          to="/memory"
          className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to pages
        </Link>
        <OfflineState resource="this page" onReconnect={reconnectNow} />
      </div>
    );
  }

  if ((pageQuery.isError || !page) && !editing) {
    return (
      <div className="space-y-4">
        <Link
          to="/memory"
          className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to pages
        </Link>
        <ErrorState
          title="Could not load memory page"
          message={formatErrorMessage(
            pageQuery.error,
            "This page may have been deleted or moved.",
          )}
          onRetry={() => void pageQuery.refetch()}
        />
      </div>
    );
  }

  const isHandoff = isHandoffPath(pagePath);
  const lastAuthor = lastChange
    ? formatMemoryAuthor(lastChange.author_id, lastChange.author_name, agentsById)
    : null;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          onClick={handleBackToPages}
          className="inline-flex min-h-11 items-center gap-1.5 rounded-lg px-1 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)] cursor-pointer"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Pages
        </button>

        {!editing ? (
          <div className="flex flex-wrap items-center gap-2">
            <Link to={`/memory/changes?path=${encodeURIComponent(pagePath)}`}>
              <Button size="sm" variant="secondary">
                <History className="h-3.5 w-3.5" aria-hidden="true" />
                History
              </Button>
            </Link>
            <Button size="sm" variant="secondary" onClick={startEditing}>
              <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
              Edit
            </Button>
            <Button
              size="sm"
              variant="danger"
              onClick={() => {
                setDeleteError(null);
                setDeleteOpen(true);
              }}
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              Delete
            </Button>
          </div>
        ) : null}
      </div>

      <div className="space-y-1">
        <h1 className="text-lg font-semibold tracking-tight text-[var(--text)] break-words sm:text-xl">
          {page?.title ?? pagePath}
        </h1>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-[var(--text-muted)]">
          <span className="font-mono break-all">{pagePath}</span>
          {lastChange && lastAuthor ? (
            <span>
              Last changed by{" "}
              <strong className="font-medium text-[var(--text-secondary)]">
                {lastAuthor}
              </strong>{" "}
              ·{" "}
              <time
                dateTime={new Date(lastChange.changed_at).toISOString()}
                title={formatTimestamp(lastChange.changed_at)}
              >
                {formatRelativeTime(lastChange.changed_at)}
              </time>
            </span>
          ) : null}
        </div>
      </div>

      {isHandoff ? (
        <div
          role="note"
          className="flex items-start gap-2.5 rounded-xl border border-[var(--border-strong)] bg-[var(--surface-subtle)] px-3.5 py-2.5 text-xs text-[var(--text-secondary)]"
        >
          <Info className="mt-0.5 h-4 w-4 shrink-0 text-[var(--accent)]" aria-hidden="true" />
          <p>
            This handoff page is written automatically by zerohead and is replaced
            after each run on this task.
          </p>
        </div>
      ) : null}

      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}

      {editing ? (
        <Card className="p-4">
          <form onSubmit={handleSave} className="space-y-4">
            {externalConflict ? (
              <div
                role="alert"
                className="space-y-2.5 rounded-lg border border-[var(--warning)]/40 bg-[var(--warning-soft)] p-3 text-xs text-[var(--text)]"
              >
                <p className="font-medium text-[var(--warning)]">
                  {externalConflict === "deleted"
                    ? "This page was deleted while you were editing."
                    : "This page changed underneath you while you were editing."}
                </p>
                <p className="text-[var(--text-secondary)]">
                  {externalConflict === "deleted"
                    ? "Your draft is still here. Saving will recreate the page, or you can discard your edits."
                    : "Your draft has not been overwritten. Choose whether to keep editing your draft or load the latest version."}
                </p>
                <div className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      if (page) setBaseContent(page.content);
                      setExternalConflict(null);
                    }}
                  >
                    Keep editing
                  </Button>
                  {externalConflict === "updated" && page ? (
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => {
                        setDraft(page.content);
                        setBaseContent(page.content);
                        setExternalConflict(null);
                      }}
                    >
                      Load new version
                    </Button>
                  ) : null}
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
                disabled={writePage.isPending}
              >
                <Save className="h-4 w-4" aria-hidden="true" />
                {writePage.isPending ? "Saving…" : "Save page"}
              </Button>
            </div>
          </form>
        </Card>
      ) : (
        <Card className="p-4 sm:p-6">
          {page && page.content.trim() ? (
            <SafeMarkdown content={page.content} />
          ) : (
            <p className="text-sm text-[var(--text-muted)]">This page is empty.</p>
          )}
        </Card>
      )}

      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        title="Delete memory page?"
        description={`This deletes ${pagePath} from company memory. You can still restore it later by undoing the deletion in the Changes feed.`}
        confirmLabel={deletePage.isPending ? "Deleting…" : "Delete page"}
        confirmVariant="danger"
        busy={deletePage.isPending}
        error={deleteError}
        onConfirm={handleConfirmDelete}
      />
    </div>
  );
}
