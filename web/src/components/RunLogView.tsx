import { useEffect, useRef } from "react";
import {
  AlertTriangle,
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

export interface RunLogViewProps {
  entries: RunLogEntry[];
  isRunning: boolean;
  loading?: boolean;
}

function formatToolName(name: string): string {
  return name.startsWith("mcp__zerohead__")
    ? name.slice("mcp__zerohead__".length)
    : name;
}

export function RunLogView({
  entries,
  isRunning,
  loading = false,
}: RunLogViewProps) {
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (isRunning && bottomRef.current && typeof bottomRef.current.scrollIntoView === "function") {
      bottomRef.current.scrollIntoView({ behavior: "smooth", block: "nearest" });
    }
  }, [entries.length, isRunning]);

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

  return (
    <div
      role="log"
      aria-label="Run live log"
      aria-live={isRunning ? "polite" : "off"}
      className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3 sm:p-4"
    >
      {entries.map((entry) => {
        const { seq, at, event } = entry;
        const timeStr = formatTimestamp(at);

        switch (event.type) {
          case "started":
            return (
              <div
                key={seq}
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-muted)]"
              >
                <span className="inline-flex items-center gap-1.5 font-mono">
                  <Cpu className="h-3.5 w-3.5" aria-hidden="true" />
                  Process started (pid {event.pid})
                </span>
                <time className="tabular-nums">{timeStr}</time>
              </div>
            );

          case "session":
            return (
              <div
                key={seq}
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-muted)]"
              >
                <span className="truncate font-mono">
                  Session <span className="text-[var(--text-secondary)]">{event.id}</span>
                </span>
                <time className="tabular-nums">{timeStr}</time>
              </div>
            );

          case "text":
            return (
              <div
                key={seq}
                className="rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2.5 text-sm leading-relaxed text-[var(--text)]"
              >
                <p className="whitespace-pre-wrap break-words">{event.text}</p>
              </div>
            );

          case "tool_call":
            return (
              <div
                key={seq}
                className="rounded-lg border border-[var(--accent)]/25 bg-[var(--accent-soft)] px-3 py-2 text-xs"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-1.5 font-mono font-semibold text-[var(--accent-text)]">
                    <Wrench className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                    {formatToolName(event.name)}
                  </span>
                  <time className="text-[var(--text-muted)] tabular-nums">
                    {timeStr}
                  </time>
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
                key={seq}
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
                  <time className="text-[var(--text-muted)] tabular-nums">
                    {timeStr}
                  </time>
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
              <div
                key={seq}
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-secondary)] tabular-nums"
              >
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
              <div
                key={seq}
                className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-[var(--surface-subtle)] px-3 py-1.5 text-xs text-[var(--text-secondary)] tabular-nums"
              >
                <span className="inline-flex items-center gap-1.5">
                  <Gauge className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
                  {event.label}: {Math.round(event.used_pct)}% used
                  {event.resets_at
                    ? ` (resets ${formatTimestamp(event.resets_at)})`
                    : ""}
                </span>
              </div>
            );

          case "stderr":
            return (
              <div
                key={seq}
                className="flex items-start gap-2 rounded-lg border border-[var(--warning)]/30 bg-[var(--warning-soft)] px-3 py-1.5 font-mono text-xs text-[var(--text-secondary)]"
              >
                <Terminal
                  className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--warning)]"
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
                key={seq}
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
                  <time className="text-[var(--text-muted)] tabular-nums">
                    {timeStr}
                  </time>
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
      })}

      {isRunning ? (
        <div className="flex items-center gap-2 px-1 pt-1 text-xs text-[var(--accent-text)]">
          <span className="h-2 w-2 rounded-full bg-[var(--accent)] animate-pulse-dot" />
          <span>Streaming live…</span>
        </div>
      ) : null}
      <div ref={bottomRef} />
    </div>
  );
}
