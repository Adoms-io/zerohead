import { useRef, useState } from "react";
import { ChevronDown, ChevronRight, Download } from "lucide-react";
import { useApplyUpdate, useCheckForUpdate, useSetUpdateMode, useUpdateStatus } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasUpdateNotes, hasUpdates } from "../api/serverInfo";
import { isApiError, type UpdateMode } from "../api/types";
import {
  MODE_WORDS,
  canApply,
  canChangeUpdates,
  updateInProgress,
  updateLine,
  whatsNewHeading,
} from "../lib/updates";
import { useNow } from "../lib/useNow";
import { ReleaseNotesView } from "./ReleaseNotesView";
import { Sheet } from "./Sheet";
import { Button, Card } from "./ui";

const MODES: UpdateMode[] = ["off", "notify", "auto"];

/** The computer's own words for a refused call; its message already says it. */
export function refusalWords(error: unknown): string {
  if (isApiError(error) && error.message.trim()) return error.message.trim();
  return "That did not work. Try again.";
}

/**
 * Settings → Updates (`plan/10` §6): one line of state, the three modes, Update now and Check
 * now. Plain text; an update never needs the owner, so there is no amber. Only a computer of
 * API level 8 has any of it, and a remote session (the hosted app, or a remembered computer)
 * sees the state and no control. Each press is sent once and the controls wait for the answer.
 */
export function UpdatesCard() {
  const { connection, hosted, isRemote } = useApi();
  const status = useUpdateStatus();
  const check = useCheckForUpdate();
  const apply = useApplyUpdate();
  const setMode = useSetUpdateMode();
  const now = useNow(true, 30_000);
  const lock = useRef(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [availableOpen, setAvailableOpen] = useState(false);
  const [installedOpen, setInstalledOpen] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);

  if (!hasUpdates(connection.server)) return null;
  const current = status.data;
  const mayChange = canChangeUpdates({ hosted, isRemote });
  const notesSupported = hasUpdateNotes(connection.server);
  const availableNotes = notesSupported ? (current?.available_notes ?? []) : [];
  const installedNotes = notesSupported ? (current?.installed_notes ?? []) : [];

  async function once(call: () => Promise<unknown>) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setProblem(null);
    try {
      await call();
    } catch (error) {
      setProblem(refusalWords(error));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  return (
    <Card id="updates" className="space-y-3 p-4" data-testid="updates-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Download className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Updates
      </h2>
      {current ? (
        <>
          <p className="text-sm text-[var(--text)]" data-testid="updates-line">
            {updateLine(current, now)}
          </p>
          {current.detail && current.phase.state !== "restarting" && current.phase.state !== "ready" ? (
            <p className="text-xs text-[var(--text-secondary)]">{current.detail}</p>
          ) : null}
          {!current.can_update && current.why_not ? (
            <p className="text-xs text-[var(--text-secondary)]">{current.why_not}</p>
          ) : null}
          {availableNotes.length > 0 && current.available ? (
            <div className="space-y-2">
              <button
                type="button"
                aria-expanded={availableOpen}
                onClick={() => setAvailableOpen((v) => !v)}
                className="inline-flex min-h-11 items-center gap-1.5 text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text)] cursor-pointer sm:min-h-7"
              >
                {availableOpen ? (
                  <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                {whatsNewHeading(availableNotes, current.available)}
              </button>
              {availableOpen ? (
                <div
                  data-testid="updates-available-notes"
                  className="max-h-64 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3"
                >
                  <ReleaseNotesView entries={availableNotes} />
                </div>
              ) : null}
            </div>
          ) : null}
          {installedNotes.length > 0 ? (
            <div className="space-y-2">
              <button
                type="button"
                aria-expanded={installedOpen}
                onClick={() => setInstalledOpen((v) => !v)}
                className="inline-flex min-h-11 items-center gap-1.5 text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text)] cursor-pointer sm:min-h-7"
              >
                {installedOpen ? (
                  <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                {whatsNewHeading(installedNotes, current.running)}
              </button>
              {installedOpen ? (
                <div
                  data-testid="updates-installed-notes"
                  className="max-h-64 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3"
                >
                  <ReleaseNotesView entries={installedNotes} />
                </div>
              ) : null}
            </div>
          ) : null}
          {mayChange ? (
            <>
              <div role="radiogroup" aria-label="How zerohead updates" className="grid gap-2 sm:grid-cols-3">
                {MODES.map((mode) => (
                  <button
                    key={mode}
                    type="button"
                    role="radio"
                    aria-checked={current.mode === mode}
                    disabled={busy}
                    onClick={() => {
                      if (current.mode !== mode) void once(() => setMode.mutateAsync(mode));
                    }}
                    className={`min-h-11 rounded-lg border px-3 py-2 text-left text-sm cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed sm:min-h-9 ${
                      current.mode === mode
                        ? "border-[var(--border-strong)] bg-[var(--surface-hover)] text-[var(--text)]"
                        : "border-[var(--border)] bg-[var(--surface)] text-[var(--text-secondary)] hover:bg-[var(--surface-hover)]"
                    }`}
                  >
                    <span className="block font-medium">{MODE_WORDS[mode].label}</span>
                    <span className="block text-xs text-[var(--text-secondary)]">{MODE_WORDS[mode].detail}</span>
                  </button>
                ))}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                {canApply(current) ? (
                  <Button
                    variant="primary"
                    size="sm"
                    disabled={busy}
                    onClick={() => {
                      if (availableNotes.length > 0 && current.available) {
                        setConfirmOpen(true);
                      } else {
                        void once(() => apply.mutateAsync());
                      }
                    }}
                  >
                    Update now
                  </Button>
                ) : null}
                <Button
                  size="sm"
                  disabled={busy || updateInProgress(current)}
                  onClick={() => void once(() => check.mutateAsync())}
                >
                  Check now
                </Button>
              </div>
            </>
          ) : (
            <>
              <p className="text-xs text-[var(--text-secondary)]">
                Mode: {MODE_WORDS[current.mode].label}. {MODE_WORDS[current.mode].detail}
              </p>
              <p className="text-xs text-[var(--text-secondary)]">
                Do this on the computer itself. You can see the state from here, and not change it.
              </p>
            </>
          )}
          {problem ? (
            <p role="alert" className="text-xs text-[var(--text)]" data-testid="updates-problem">
              {problem}
            </p>
          ) : null}
          {current.available && availableNotes.length > 0 ? (
            <Sheet
              open={confirmOpen}
              onOpenChange={(open) => {
                if (!open && !busy) setConfirmOpen(false);
              }}
              title={`Update zerohead to ${current.available}?`}
            >
              <div className="space-y-4">
                <p className="text-sm text-[var(--text-secondary)]">
                  zerohead downloads {current.available}, holds new runs until the runs going end
                  (none is cut short), and restarts.
                </p>
                <div
                  data-testid="updates-confirm-notes"
                  className="max-h-60 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3"
                >
                  <ReleaseNotesView entries={availableNotes} />
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="primary"
                    size="sm"
                    disabled={busy}
                    onClick={() => {
                      setConfirmOpen(false);
                      void once(() => apply.mutateAsync());
                    }}
                  >
                    Update now
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    autoFocus
                    disabled={busy}
                    onClick={() => setConfirmOpen(false)}
                  >
                    Go back
                  </Button>
                </div>
              </div>
            </Sheet>
          ) : null}
        </>
      ) : (
        <p className="text-xs text-[var(--text-secondary)]">
          {status.isError ? "Could not read the update state." : "Looking at the update state."}
        </p>
      )}
    </Card>
  );
}
