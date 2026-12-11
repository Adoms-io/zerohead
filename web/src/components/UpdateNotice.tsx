import { useRef, useState } from "react";
import { ChevronDown, ChevronRight, Download, X } from "lucide-react";
import { useApplyUpdate, useUpdateStatus } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasUpdateNotes, hasUpdates } from "../api/serverInfo";
import { canChangeUpdates, dismissedVersion, dismissVersion, noticeFor } from "../lib/updates";
import { ReleaseNotesView } from "./ReleaseNotesView";
import { refusalWords } from "./UpdatesCard";
import { Button } from "./ui";

/**
 * In notify mode, when a version is available: one calm line at the top, in the style of the
 * reconnect line (`plan/10` §6). Dismissed per version; a newer version shows it again. It is
 * not the PWA's "A new version of zerohead is ready" (that one is about this app's own files).
 * A remote session sees the line and no Update button.
 */
export function UpdateNotice() {
  const { connection, hosted, isRemote } = useApi();
  const status = useUpdateStatus();
  const apply = useApplyUpdate();
  const lock = useRef(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState(dismissedVersion);
  const [notesOpen, setNotesOpen] = useState(false);

  if (!hasUpdates(connection.server)) return null;
  const notice = noticeFor(status.data, dismissed);
  if (!notice) return null;

  const availableNotes = hasUpdateNotes(connection.server)
    ? (status.data?.available_notes ?? [])
    : [];

  async function update() {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setProblem(null);
    try {
      await apply.mutateAsync();
    } catch (error) {
      setProblem(refusalWords(error));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  return (
    <div
      role="status"
      aria-live="polite"
      data-testid="update-notice"
      className="border-b border-[var(--border)] bg-[var(--surface-subtle)] text-xs text-[var(--text)]"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 px-4 py-2">
        <div className="flex items-center gap-2">
          <Download className="h-4 w-4 shrink-0 text-[var(--text-secondary)]" aria-hidden="true" />
          <span>{problem ?? notice.text}</span>
        </div>
        <div className="flex items-center gap-1.5">
          {availableNotes.length > 0 ? (
            <Button
              size="sm"
              variant="ghost"
              aria-expanded={notesOpen}
              onClick={() => setNotesOpen((v) => !v)}
            >
              {notesOpen ? (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              What&apos;s new
            </Button>
          ) : null}
          {canChangeUpdates({ hosted, isRemote }) ? (
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void update()}>
              Update
            </Button>
          ) : null}
          <button
            type="button"
            aria-label={`Dismiss update notice for ${notice.version}`}
            onClick={() => {
              dismissVersion(notice.version);
              setDismissed(notice.version);
              setNotesOpen(false);
            }}
            className="flex h-11 w-11 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] cursor-pointer sm:h-9 sm:w-9"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>
      </div>
      {notesOpen && availableNotes.length > 0 ? (
        <div
          data-testid="update-notice-notes"
          className="max-h-60 overflow-y-auto border-t border-[var(--border)] px-4 py-3"
        >
          <ReleaseNotesView entries={availableNotes} />
        </div>
      ) : null}
    </div>
  );
}
