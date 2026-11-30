import { Link } from "react-router";
import { AlertOctagon, Clock, PauseOctagon } from "lucide-react";
import type { HoldNoticeItem, HoldTone } from "../../lib/governance";

const CARD_STYLE: Record<HoldTone, string> = {
  warning: "border-[var(--warning)]/35 bg-[var(--warning-soft)]",
  // A spend fault needs the owner too: amber, like every other hold.
  danger: "border-[var(--warning)]/35 bg-[var(--warning-soft)]",
  info: "border-[var(--border-strong)] bg-[var(--surface-subtle)]",
};

function HoldIcon({ tone }: { tone: HoldTone }) {
  const cls = "mt-0.5 h-3.5 w-3.5 shrink-0";
  if (tone === "danger") {
    return <AlertOctagon className={`${cls} text-[var(--warning)]`} aria-hidden="true" />;
  }
  if (tone === "info") {
    return <Clock className={`${cls} text-[var(--text-secondary)]`} aria-hidden="true" />;
  }
  return <PauseOctagon className={`${cls} text-[var(--warning)]`} aria-hidden="true" />;
}

/** Says what holds an agent and what ends it. Shown on the agents list and an agent's page. */
export function HoldNotice({
  holds,
  compact = false,
  omitLinkTo,
}: {
  holds: HoldNoticeItem[];
  compact?: boolean;
  omitLinkTo?: string;
}) {
  if (holds.length === 0) return null;
  return (
    <ul
      aria-label="Why this agent is not running"
      className={`space-y-1.5 ${compact ? "" : "mt-1"}`}
    >
      {holds.map((hold) => (
        <li
          key={hold.key}
          data-hold-rule={hold.rule}
          className={`rounded-lg border px-3 py-2 text-xs text-[var(--text)] ${CARD_STYLE[hold.tone]}`}
        >
          <p className="flex items-start gap-1.5 font-medium">
            <HoldIcon tone={hold.tone} />
            <span className="break-words">{hold.title}</span>
          </p>
          <p className="mt-1 break-words text-[var(--text-secondary)]">{hold.ends}</p>
          {hold.to && hold.toLabel && hold.to !== omitLinkTo ? (
            <Link
              to={hold.to}
              className="mt-1 inline-flex min-h-11 items-center font-medium text-[var(--accent-text)] underline underline-offset-2 sm:min-h-0"
            >
              {hold.toLabel}
            </Link>
          ) : null}
        </li>
      ))}
    </ul>
  );
}
