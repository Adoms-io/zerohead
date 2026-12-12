import { useState } from "react";
import { ShieldCheck } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasComposioDirect } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings -> Outside tools (API level 27): whether connector tools marked as needing approval
 * ask the owner first or run immediately.
 */
export function OutsideToolsCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasComposioDirect(connection.server)) return null;
  const on = settings.data?.outside_calls_need_approval;

  async function change(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, outside_calls_need_approval: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="outside-tools" className="space-y-3 p-4" data-testid="outside-tools-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <ShieldCheck className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Outside tools
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="outside-calls-approval-switch">
        <input
          id="outside-calls-approval-switch"
          type="checkbox"
          role="switch"
          aria-label="Ask me before outside tool calls"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change(e.target.checked)}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">Ask me before outside tool calls</span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on === false
          ? "Off: every granted connector tool runs at once without asking you for approval. Calls are still logged with their redaction and time limit, and pending approvals made before stay decidable."
          : "On: connector tools marked as needing approval ask you before running."}
      </p>
    </Card>
  );
}
