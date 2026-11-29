import { Link } from "react-router";
import { PauseOctagon } from "lucide-react";
import type { AgentHold } from "../../lib/governance";

/** Says what holds an agent and what ends it. Shown on the agents list and an agent's page. */
export function HoldNotice({
  holds,
  compact = false,
}: {
  holds: AgentHold[];
  compact?: boolean;
}) {
  if (holds.length === 0) return null;
  return (
    <ul
      aria-label="Why this agent is not running"
      className={`space-y-1.5 ${compact ? "" : "mt-1"}`}
    >
      {holds.map((hold) => (
        <li
          key={hold.rule}
          data-hold-rule={hold.rule}
          className="rounded-lg border border-[var(--warning)]/35 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--text)]"
        >
          <p className="flex items-start gap-1.5 font-medium">
            <PauseOctagon
              className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--warning)]"
              aria-hidden="true"
            />
            <span className="break-words">{hold.title}</span>
          </p>
          <p className="mt-1 break-words text-[var(--text-secondary)]">{hold.ends}</p>
          <Link
            to={hold.to}
            className="mt-1 inline-flex min-h-11 items-center font-medium text-[var(--accent-text)] underline underline-offset-2 sm:min-h-0"
          >
            {hold.toLabel}
          </Link>
        </li>
      ))}
    </ul>
  );
}
