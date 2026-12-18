import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { Layers } from "lucide-react";
import { useInstanceSettings, useUpdateInstanceSettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasInstanceSettings } from "../api/serverInfo";
import type { MaxRunsSource } from "../api/types";
import { refusalWords } from "./UpdatesCard";
import { Button, Card, Input } from "./ui";

const pluralRuns = (count: number) => `${count} ${count === 1 ? "run" : "runs"}`;

function overrideNote(source: MaxRunsSource): string | null {
  if (source === "flag") {
    return "Overridden by the --max-runs flag for this server process. The saved setting cannot be changed while this override is active.";
  }
  if (source === "env") {
    return "Overridden by the ZEROHEAD_MAX_RUNS environment variable for this server process. The saved setting cannot be changed while this override is active.";
  }
  return null;
}

/**
 * Settings → General → Runs at once (API level 53): shows and edits the install-wide concurrent
 * agent run limit (`max_runs`). Lowering never stops active runs; raising lets queued work start
 * immediately. Remote sessions (hosted Connect or a remembered computer) and servers started with
 * `--max-runs` / `ZEROHEAD_MAX_RUNS` see the current limit read-only.
 */
export function ConcurrencyCard() {
  const { connection, hosted, isRemote } = useApi();
  const settings = useInstanceSettings();
  const update = useUpdateInstanceSettings();
  const inputId = useId();
  const hintId = useId();
  const errorId = useId();
  const lock = useRef(false);
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  const current = settings.data;
  useEffect(() => {
    setDraft(null);
    setProblem(null);
  }, [current?.max_runs, current?.max_runs_source]);

  if (!hasInstanceSettings(connection.server)) return null;

  const mayChange = !hosted && !isRemote;
  const override = current ? overrideNote(current.max_runs_source) : null;
  const readOnly = !mayChange || override !== null;
  const value = draft ?? (current ? String(current.max_runs) : "");
  const isUnchanged = current !== undefined && value.trim() === String(current.max_runs);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!current || readOnly || lock.current) return;

    const trimmed = value.trim();
    if (!/^\d+$/.test(trimmed)) {
      setProblem(
        `Enter a whole number from ${current.min_max_runs} to ${current.max_max_runs}.`,
      );
      return;
    }
    const parsed = Number(trimmed);
    if (
      !Number.isSafeInteger(parsed) ||
      parsed < current.min_max_runs ||
      parsed > current.max_max_runs
    ) {
      setProblem(
        `Enter a whole number from ${current.min_max_runs} to ${current.max_max_runs}.`,
      );
      return;
    }
    if (parsed === current.max_runs) return;

    lock.current = true;
    setBusy(true);
    setProblem(null);
    try {
      await update.mutateAsync({ max_runs: parsed });
      setDraft(null);
    } catch (error) {
      setProblem(refusalWords(error));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  return (
    <Card id="concurrency" className="space-y-3 p-4" data-testid="concurrency-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Layers className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Runs at once
      </h2>
      {current ? (
        readOnly ? (
          <>
            <p className="text-sm text-[var(--text)]" data-testid="concurrency-value">
              {pluralRuns(current.max_runs)} at once
              {current.max_runs_source === "default" ? " (default)" : ""}
              {current.max_runs_source === "setting" ? " (saved)" : ""}
            </p>
            <p className="text-xs text-[var(--text-secondary)]">
              Default is {current.default_max_runs} (allowed range: {current.min_max_runs}–
              {current.max_max_runs}). Lowering this does not stop running agents.
            </p>
            {override ? (
              <p
                className="text-xs text-[var(--text-secondary)]"
                data-testid="concurrency-override"
              >
                {override}
              </p>
            ) : null}
            {!mayChange ? (
              <p className="text-xs text-[var(--text-secondary)]" data-testid="concurrency-remote">
                Change this on the computer itself.
              </p>
            ) : null}
          </>
        ) : (
          <form onSubmit={(event) => void handleSubmit(event)} className="space-y-2.5" noValidate>
            <div className="space-y-1.5">
              <label htmlFor={inputId} className="block text-sm text-[var(--text)]">
                Maximum concurrent runs
              </label>
              <div className="flex flex-wrap items-center gap-2">
                <Input
                  id={inputId}
                  type="number"
                  inputMode="numeric"
                  min={current.min_max_runs}
                  max={current.max_max_runs}
                  step={1}
                  value={value}
                  disabled={busy}
                  aria-invalid={problem ? true : undefined}
                  aria-describedby={problem ? `${hintId} ${errorId}` : hintId}
                  onChange={(event) => {
                    setDraft(event.target.value);
                    if (problem) setProblem(null);
                  }}
                  className="w-28"
                />
                <Button type="submit" variant="primary" size="sm" disabled={busy || isUnchanged}>
                  {busy ? "Saving…" : "Save"}
                </Button>
              </div>
            </div>
            <p id={hintId} className="text-xs text-[var(--text-secondary)]">
              Default is {current.default_max_runs} ({current.min_max_runs}–{current.max_max_runs}).
              Lowering this does not stop running agents.
            </p>
            {problem ? (
              <p
                id={errorId}
                role="alert"
                className="text-xs text-[var(--text)]"
                data-testid="concurrency-problem"
              >
                {problem}
              </p>
            ) : null}
          </form>
        )
      ) : (
        <p className="text-xs text-[var(--text-secondary)]">
          {settings.isError ? "Could not read the concurrency setting." : "Loading concurrency setting."}
        </p>
      )}
    </Card>
  );
}
