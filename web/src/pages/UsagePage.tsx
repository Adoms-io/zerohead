import { useMemo, useState } from "react";
import { Link } from "react-router";
import { AlertOctagon, CheckCircle2, Gauge } from "lucide-react";
import {
  useAgents,
  useClearFallbackCooldown,
  useClearUsageWindow,
  useFallbackCooldowns,
  useUsageWindows,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasFallbackModels } from "../api/serverInfo";
import { isApiError, type AdapterCooldown, type UsageWindow } from "../api/types";
import {
  Button,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatCooldownReason } from "../lib/fallback";
import { ADAPTER_LABELS, formatRelativeTime, formatTimestamp } from "../lib/format";
import {
  formatUtc,
  groupWindowsByAdapter,
  isWindowExhausted,
  isWindowHoldCapped,
  windowHoldEnd,
  windowLabel,
} from "../lib/governance";

function pct(value: number): string {
  return `${Number(value.toFixed(1))}%`;
}

function WindowRow({ window: w, now }: { window: UsageWindow; now: number }) {
  const clearWindow = useClearUsageWindow();
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const exhausted = isWindowExhausted(w, now);
  const fill = Math.max(0, Math.min(100, w.used_pct));
  const holdEnd = windowHoldEnd(w);
  const capped = isWindowHoldCapped(w);

  async function confirmClear() {
    setError(null);
    try {
      await clearWindow.mutateAsync({ adapter: w.adapter, label: w.label });
      setConfirming(false);
    } catch (err) {
      if (isApiError(err) && err.code === "not_found") {
        setError("This limit was already cleared.");
        setConfirming(false);
      } else {
        setError(formatErrorMessage(err, "Could not clear this limit."));
      }
    }
  }

  return (
    <li className="space-y-2 py-3 first:pt-0 last:pb-0">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
        <span className="text-sm font-medium text-[var(--text)] break-words">
          {windowLabel(w.label)}
        </span>
        <span
          className={`inline-flex items-center gap-1 text-sm font-semibold tabular-nums ${
            exhausted ? "text-[var(--danger)]" : "text-[var(--text)]"
          }`}
        >
          {exhausted ? <AlertOctagon className="h-3.5 w-3.5" aria-hidden="true" /> : null}
          {pct(w.used_pct)} used
        </span>
      </div>
      <div
        role="progressbar"
        aria-label={`${windowLabel(w.label)}: ${pct(w.used_pct)} used`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(fill)}
        className="h-3 w-full overflow-hidden rounded-full border border-[var(--border-strong)] bg-[var(--surface-subtle)]"
      >
        <div
          className={`h-full ${exhausted ? "bg-[var(--danger)]" : "bg-[var(--accent-solid)]"} ${
            exhausted
              ? "bg-[repeating-linear-gradient(135deg,transparent_0_5px,color-mix(in_srgb,var(--bg)_45%,transparent)_5px_9px)]"
              : ""
          }`}
          style={{ width: `${fill}%` }}
        />
      </div>
      <p className="text-xs text-[var(--text-muted)] tabular-nums">
        {w.resets_at
          ? `${w.resets_at > now ? "Resets" : "Reset time was"} ${formatTimestamp(w.resets_at)} (${formatUtc(w.resets_at)})`
          : "No reset time reported"}
        {" · "}last observed{" "}
        <time dateTime={new Date(w.observed_at).toISOString()} title={formatTimestamp(w.observed_at)}>
          {formatRelativeTime(w.observed_at)}
        </time>
      </p>
      {exhausted && holdEnd ? (
        <div
          role="status"
          className="space-y-2 rounded-lg border border-[var(--danger)]/35 bg-[var(--danger-soft)] px-3 py-2.5 text-xs text-[var(--text)]"
        >
          <p>
            This window is full. Agents of this type are held until it resets at{" "}
            <strong>{formatUtc(holdEnd)}</strong>
            {!w.resets_at
              ? " (no reset time was reported, so they are held for one hour from when it was seen)"
              : capped
                ? " (capped at 8 days from when it was seen)"
                : ""}
            .
          </p>
          {error ? <InlineAlert>{error}</InlineAlert> : null}
          {!confirming ? (
            <div>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setError(null);
                  setConfirming(true);
                }}
              >
                Clear this limit
              </Button>
            </div>
          ) : (
            <div
              role="group"
              aria-label={`Confirm clearing ${windowLabel(w.label)}`}
              className="space-y-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] p-2.5"
            >
              <p className="text-xs text-[var(--text)]">
                Clear the {windowLabel(w.label).toLowerCase()} limit for{" "}
                {ADAPTER_LABELS[w.adapter]}? Use this when the reported reset time was wrong. If a
                later run still sees this window full, the hold returns.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={clearWindow.isPending}
                  onClick={() => setConfirming(false)}
                >
                  Cancel
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={clearWindow.isPending}
                  onClick={() => void confirmClear()}
                >
                  {clearWindow.isPending ? "Clearing…" : "Confirm clear"}
                </Button>
              </div>
            </div>
          )}
        </div>
      ) : w.used_pct >= 100 ? (
        <p className="text-xs text-[var(--text-muted)]">
          It was full when last seen, but its reset time has passed, so nothing is held for it now.
        </p>
      ) : null}
    </li>
  );
}

function CooldownRow({
  cooldown,
  canClear,
}: {
  cooldown: AdapterCooldown;
  canClear: boolean;
}) {
  const clearCooldown = useClearFallbackCooldown();
  const [error, setError] = useState<string | null>(null);

  async function handleClear() {
    setError(null);
    try {
      await clearCooldown.mutateAsync({
        adapter: cooldown.adapter,
        ...(cooldown.model_key ? { model_key: cooldown.model_key } : {}),
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not clear this cooldown."));
    }
  }

  return (
    <li className="space-y-2 py-3 first:pt-0 last:pb-0">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <p className="text-sm font-medium text-[var(--text)]">
            {ADAPTER_LABELS[cooldown.adapter] ?? cooldown.adapter}
            {cooldown.model_key ? ` (${cooldown.model_key})` : ""}
            {" · "}
            <span className="font-normal text-[var(--text-secondary)]">
              {formatCooldownReason(cooldown.reason)}
            </span>
          </p>
          <p className="text-xs text-[var(--text-muted)] tabular-nums">
            On cooldown until {formatTimestamp(cooldown.until_at)} ({formatUtc(cooldown.until_at)})
          </p>
        </div>
        {canClear ? (
          <Button
            size="sm"
            variant="secondary"
            disabled={clearCooldown.isPending}
            onClick={() => void handleClear()}
          >
            {clearCooldown.isPending ? "Clearing…" : "Clear"}
          </Button>
        ) : null}
      </div>
      {error ? <InlineAlert>{error}</InlineAlert> : null}
    </li>
  );
}

export function UsagePage() {
  const { activeCompanyId, connection, isRemote, reconnectNow } = useApi();
  const windowsQuery = useUsageWindows();
  const cooldownsQuery = useFallbackCooldowns();
  const agentsQuery = useAgents(activeCompanyId);
  const now = Date.now();
  const showCooldowns = hasFallbackModels(connection.server);
  const activeCooldowns = (cooldownsQuery.data ?? []).filter((c) => c.until_at > now);

  const groups = useMemo(
    () => groupWindowsByAdapter(windowsQuery.data ?? []),
    [windowsQuery.data],
  );
  const isOfflineUnloaded =
    windowsQuery.data === undefined &&
    !windowsQuery.isError &&
    connection.state !== "connected";

  return (
    <div className="space-y-4">
      <PageHeader
        title="Subscription usage"
        subtitle="How full each agent type's subscription windows are, as last reported by a run."
      />
      {windowsQuery.isLoading ? (
        <LoadingState label="Loading usage…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="usage windows" onReconnect={reconnectNow} />
      ) : windowsQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(windowsQuery.error, "Could not load usage windows.")}
          onRetry={() => void windowsQuery.refetch()}
        />
      ) : groups.length === 0 ? (
        <EmptyState
          icon={<Gauge className="h-5 w-5" aria-hidden="true" />}
          title="No usage windows reported yet"
          description="Agent types that report subscription usage (for example Claude Code, with its five-hour and seven-day windows) appear here after one of their runs reports it."
          action={
            <Link
              to="/runs"
              className="inline-flex min-h-11 items-center text-sm font-medium text-[var(--accent-text)] underline underline-offset-2"
            >
              See recent runs
            </Link>
          }
        />
      ) : (
        groups.map(({ adapter, windows }) => {
          const exhausted = windows.some((w) => isWindowExhausted(w, now));
          const held = (agentsQuery.data ?? []).filter(
            (a) => a.adapter === adapter && a.usage_limited_until && a.usage_limited_until > now,
          );
          return (
            <section
              key={adapter}
              aria-label={ADAPTER_LABELS[adapter]}
              className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4"
            >
              <h2 className="mb-3 flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
                {exhausted ? (
                  <AlertOctagon className="h-4 w-4 text-[var(--danger)]" aria-hidden="true" />
                ) : (
                  <CheckCircle2 className="h-4 w-4 text-[var(--success)]" aria-hidden="true" />
                )}
                {ADAPTER_LABELS[adapter]}
                <span className="text-xs font-normal text-[var(--text-muted)]">
                  {exhausted ? "held" : "running normally"}
                </span>
              </h2>
              <ul className="divide-y divide-[var(--border)]">
                {windows.map((w) => (
                  <WindowRow key={w.label} window={w} now={now} />
                ))}
              </ul>
              {held.length > 0 ? (
                <p className="mt-3 text-xs text-[var(--text-secondary)]">
                  Held in this company:{" "}
                  {held.map((a, i) => (
                    <span key={a.id}>
                      {i > 0 ? ", " : ""}
                      <Link
                        to={`/agents/${a.id}`}
                        className="font-medium text-[var(--accent-text)] underline underline-offset-2"
                      >
                        {a.name}
                      </Link>
                    </span>
                  ))}
                  .
                </p>
              ) : null}
            </section>
          );
        })
      )}
      {showCooldowns && activeCooldowns.length > 0 ? (
        <section
          aria-label="Fallback cooldowns"
          className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-4"
        >
          <h2 className="mb-3 text-sm font-semibold text-[var(--text)]">
            Active fallback cooldowns
          </h2>
          <p className="mb-3 text-xs text-[var(--text-secondary)]">
            Tools on cooldown are skipped automatically while a fallback covers. Clear a cooldown
            to try the primary tool again right away.
          </p>
          <ul className="divide-y divide-[var(--border)]">
            {activeCooldowns.map((cd) => (
              <CooldownRow
                key={`${cd.adapter}:${cd.model_key}:${cd.reason}`}
                cooldown={cd}
                canClear={!isRemote}
              />
            ))}
          </ul>
        </section>
      ) : null}
    </div>
  );
}
