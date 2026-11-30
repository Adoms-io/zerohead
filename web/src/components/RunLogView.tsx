import { memo, useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDown,
  CheckCircle2,
  Coins,
  Cpu,
  Gauge,
  Terminal,
  Wrench,
  XCircle,
} from "lucide-react";
import type { RunLogEntry } from "../api/types";
import { formatCostE7, formatTimestamp, formatTokens } from "../lib/format";
import { Button } from "./ui";

export const DEFAULT_VISIBLE_LOG_ENTRIES = 300;
export const LOG_PAGE_STEP = 300;

export interface RunLogViewProps {
  entries: RunLogEntry[];
  isRunning: boolean;
  loading?: boolean;
  initialVisibleCount?: number;
}

function formatToolName(name: string): string {
  return name.startsWith("mcp__zerohead__")
    ? name.slice("mcp__zerohead__".length)
    : name;
}

export function summarizeEntry(entry: RunLogEntry): string {
  const { event } = entry;
  switch (event.type) {
    case "started":
      return `Process started (pid ${event.pid})`;
    case "session":
      return `Session ${event.id}`;
    case "text":
      return event.text.slice(0, 120);
    case "tool_call":
      return `Tool call: ${formatToolName(event.name)}`;
    case "tool_result":
      return `Tool result: ${formatToolName(event.name)} (${event.ok ? "ok" : "error"})`;
    case "usage":
      return `Usage updated`;
    case "usage_window":
      return `${event.label}: ${Math.round(event.used_pct)}% used`;
    case "stderr":
      return `Stderr: ${event.line.slice(0, 100)}`;
    case "finished":
      return `Run finished: ${event.outcome.replace("_", " ")}`;
  }
}

/** The kinds of log line that say what the agent itself is doing (not pid, session or usage). */
const STEP_TYPES = new Set(["text", "tool_call", "tool_result"]);

/**
 * The run's latest step as one line of text, the way the log summarises it, for Home. Lines
 * that are raw process data (pid, session, usage, stderr) are skipped; with nothing left it
 * reads "Working".
 */
export function latestStep(entries: readonly RunLogEntry[] | undefined): string {
  for (let i = (entries?.length ?? 0) - 1; i >= 0; i -= 1) {
    const entry = entries![i]!;
    if (!STEP_TYPES.has(entry.event.type)) continue;
    const line = summarizeEntry(entry).replace(/\s+/g, " ").trim();
    if (line) return line;
  }
  return "Working";
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function isNearViewportBottom(thresholdPx = 120): boolean {
  if (typeof window === "undefined") return true;
  const doc = document.documentElement;
  const remaining = doc.scrollHeight - (window.scrollY + window.innerHeight);
  return remaining <= thresholdPx;
}

const RunLogRow = memo(function RunLogRow({ entry }: { entry: RunLogEntry }) {
  const { at, event } = entry;
  const timeStr = formatTimestamp(at);

  switch (event.type) {
    case "started":
      return (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-muted)]">
          <span className="inline-flex items-center gap-1.5 font-mono">
            <Cpu className="h-3.5 w-3.5" aria-hidden="true" />
            Process started (pid {event.pid})
          </span>
          <time className="tabular-nums">{timeStr}</time>
        </div>
      );

    case "session":
      return (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-muted)]">
          <span className="truncate font-mono">
            Session <span className="text-[var(--text-secondary)]">{event.id}</span>
          </span>
          <time className="tabular-nums">{timeStr}</time>
        </div>
      );

    case "text":
      return (
        <div className="rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2.5 text-sm leading-relaxed text-[var(--text)]">
          <p className="whitespace-pre-wrap break-words">{event.text}</p>
        </div>
      );

    case "tool_call":
      return (
        <div className="rounded-lg border border-[var(--accent)]/25 bg-[var(--accent-soft)] px-3 py-2 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 font-mono font-semibold text-[var(--accent-text)]">
              <Wrench className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              {formatToolName(event.name)}
            </span>
            <time className="text-[var(--text-muted)] tabular-nums">{timeStr}</time>
          </div>
          {event.summary ? (
            <p className="mt-1 whitespace-pre-wrap break-words font-mono text-[var(--text-secondary)]">
              {event.summary}
            </p>
          ) : null}
        </div>
      );

    case "tool_result":
      return (
        <div
          className={`rounded-lg border px-3 py-2 text-xs ${
            event.ok
              ? "border-[var(--success)]/30 bg-[var(--success-soft)]"
              : "border-[var(--danger)]/35 bg-[var(--danger-soft)]"
          }`}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span
              className={`inline-flex items-center gap-1.5 font-mono font-semibold ${
                event.ok ? "text-[var(--success)]" : "text-[var(--danger)]"
              }`}
            >
              {event.ok ? (
                <CheckCircle2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              ) : (
                <XCircle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              )}
              {formatToolName(event.name)} — {event.ok ? "ok" : "error"}
            </span>
            <time className="text-[var(--text-muted)] tabular-nums">{timeStr}</time>
          </div>
          {event.summary ? (
            <p className="mt-1 whitespace-pre-wrap break-words font-mono text-[var(--text-secondary)]">
              {event.summary}
            </p>
          ) : null}
        </div>
      );

    case "usage": {
      const tokens = formatTokens(event.input_tokens, event.output_tokens);
      const cost = formatCostE7(event.cost_e7);
      return (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-secondary)] tabular-nums">
          <span className="inline-flex items-center gap-1.5">
            <Coins className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
            Usage: {tokens}
            {cost ? ` · ${cost}` : ""}
          </span>
          <time className="text-[var(--text-muted)]">{timeStr}</time>
        </div>
      );
    }

    case "usage_window":
      return (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-secondary)] tabular-nums">
          <span className="inline-flex items-center gap-1.5">
            <Gauge className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
            {event.label}: {Math.round(event.used_pct)}% used
            {event.resets_at ? ` (resets ${formatTimestamp(event.resets_at)})` : ""}
          </span>
        </div>
      );

    case "stderr":
      return (
        <div className="flex items-start gap-2 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-1.5 font-mono text-xs text-[var(--text-secondary)]">
          <Terminal
            className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
            aria-hidden="true"
          />
          <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">
            {event.line}
          </span>
        </div>
      );

    case "finished": {
      const ok = event.outcome === "succeeded";
      return (
        <div
          className={`rounded-lg border px-3 py-2.5 text-xs ${
            ok
              ? "border-[var(--success)]/35 bg-[var(--success-soft)]"
              : "border-[var(--danger)]/35 bg-[var(--danger-soft)]"
          }`}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span
              className={`inline-flex items-center gap-1.5 font-semibold ${
                ok ? "text-[var(--success)]" : "text-[var(--danger)]"
              }`}
            >
              {ok ? (
                <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <AlertTriangle className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              Run finished: {event.outcome.replace("_", " ")}
              {event.exit_code !== null ? ` (exit ${event.exit_code})` : ""}
            </span>
            <time className="text-[var(--text-muted)] tabular-nums">{timeStr}</time>
          </div>
          {event.result_text ? (
            <p className="mt-1 whitespace-pre-wrap break-words text-[var(--text)]">
              {event.result_text}
            </p>
          ) : null}
          {event.error ? (
            <p className="mt-1 whitespace-pre-wrap break-words font-mono text-[var(--danger)]">
              {event.error}
            </p>
          ) : null}
        </div>
      );
    }
  }
});

export function RunLogView({
  entries,
  isRunning,
  loading = false,
  initialVisibleCount = DEFAULT_VISIBLE_LOG_ENTRIES,
}: RunLogViewProps) {
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const [followTail, setFollowTail] = useState(true);
  const [visibleCount, setVisibleCount] = useState(initialVisibleCount);

  useEffect(() => {
    setVisibleCount(initialVisibleCount);
  }, [initialVisibleCount]);

  useEffect(() => {
    const onScroll = () => {
      setFollowTail(isNearViewportBottom());
    };
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);

  useEffect(() => {
    if (
      isRunning &&
      followTail &&
      bottomRef.current &&
      typeof bottomRef.current.scrollIntoView === "function"
    ) {
      bottomRef.current.scrollIntoView({
        behavior: prefersReducedMotion() ? "auto" : "smooth",
        block: "nearest",
      });
    }
  }, [entries.length, isRunning, followTail]);

  if (loading && entries.length === 0) {
    return (
      <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] px-4 py-8 text-center text-sm text-[var(--text-muted)]">
        Loading run log…
      </div>
    );
  }

  if (entries.length === 0) {
    return (
      <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--surface)] px-4 py-8 text-center text-sm text-[var(--text-muted)]">
        {isRunning
          ? "Waiting for agent output…"
          : "No log entries were recorded for this run."}
      </div>
    );
  }

  const effectiveVisibleCount = Math.max(1, visibleCount);
  const startIndex = Math.max(0, entries.length - effectiveVisibleCount);
  const visibleEntries =
    startIndex > 0 ? entries.slice(startIndex) : entries;
  const hiddenCount = startIndex;
  const isExpanded = effectiveVisibleCount > initialVisibleCount && entries.length > initialVisibleCount;
  const latest = entries[entries.length - 1];

  return (
    <div className="space-y-2">
      <div
        role="log"
        aria-label="Run live log"
        className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3 sm:p-4"
      >
        {hiddenCount > 0 || isExpanded ? (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-2 text-xs text-[var(--text-secondary)]">
            <span className="tabular-nums">
              Showing latest {visibleEntries.length} of {entries.length} events
            </span>
            <div className="flex flex-wrap items-center gap-2">
              {hiddenCount > 0 ? (
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() =>
                    setVisibleCount((prev) =>
                      Math.min(entries.length, prev + LOG_PAGE_STEP),
                    )
                  }
                >
                  Show {Math.min(hiddenCount, LOG_PAGE_STEP)} earlier
                </Button>
              ) : null}
              {isExpanded ? (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => setVisibleCount(initialVisibleCount)}
                >
                  Show latest {initialVisibleCount}
                </Button>
              ) : null}
            </div>
          </div>
        ) : null}

        {visibleEntries.map((entry) => (
          <RunLogRow key={entry.seq} entry={entry} />
        ))}

        {isRunning ? (
          <div className="flex flex-wrap items-center justify-between gap-2 px-1 pt-1 text-xs text-[var(--accent-text)]">
            <span className="inline-flex items-center gap-2">
              <span className="h-2 w-2 rounded-full bg-[var(--water)] animate-pulse-dot" />
              <span>Streaming live…</span>
            </span>
            {!followTail ? (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setFollowTail(true);
                  bottomRef.current?.scrollIntoView({
                    behavior: prefersReducedMotion() ? "auto" : "smooth",
                    block: "nearest",
                  });
                }}
              >
                <ArrowDown className="h-3.5 w-3.5" aria-hidden="true" />
                Jump to latest
              </Button>
            ) : null}
          </div>
        ) : null}
        <div ref={bottomRef} />
      </div>

      {/* Announce only the latest event to screen readers instead of re-reading the entire log */}
      {isRunning && latest ? (
        <div className="sr-only" aria-live="polite" aria-atomic="true">
          {summarizeEntry(latest)}
        </div>
      ) : null}
    </div>
  );
}
