import { PlugZap } from "lucide-react";
import type { Approval } from "../../api/types";
import { EXTERNAL_STATE_TEXT, externalState } from "../../lib/connectors";
import { formatTimestamp } from "../../lib/format";
import { useNow } from "../../lib/useNow";
import { Card } from "../ui";

/**
 * What an approval of kind `external_action` will run, so the owner knows exactly: the
 * connector, the tool and the arguments (redacted, cut). All of it is plain text. The
 * approval is good for these arguments only, once.
 */
export function ExternalActionCard({ approval }: { approval: Approval }) {
  const now = useNow(true, 30_000);
  const external = approval.external;
  if (!external) return null;
  const state = externalState(approval, now);
  return (
    <div data-testid="external-action">
    <Card className="space-y-3 border-[var(--accent)]/40 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <PlugZap className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
        This will call an outside tool
      </h2>
      <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Connector</dt>
          <dd className="mt-0.5 font-medium break-words text-[var(--text)]">
            {external.connector_name}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Tool</dt>
          <dd className="mt-0.5 font-mono font-medium break-all text-[var(--text)]">
            {external.tool}
          </dd>
        </div>
      </dl>
      <div>
        <h3 className="mb-1 text-xs text-[var(--text-muted)]">
          Arguments, as the agent gave them (secrets removed, long values cut)
        </h3>
        <pre
          data-testid="external-arguments"
          className="max-h-60 overflow-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-2.5 text-xs break-words whitespace-pre-wrap text-[var(--text)]"
        >
          {external.arguments_summary || "(no arguments)"}
        </pre>
      </div>
      <p className="text-xs text-[var(--text-secondary)]">
        {state ? EXTERNAL_STATE_TEXT[state] : null}
        {state === "ready" && external.expires_at != null
          ? ` Good until ${formatTimestamp(external.expires_at)}.`
          : null}
      </p>
      <p className="text-xs text-[var(--text-muted)]">
        Approving lets this one call run, once, with exactly these arguments. A call with
        any other arguments needs a new approval.
      </p>
    </Card>
    </div>
  );
}
