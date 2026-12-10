import { useState } from "react";
import { Plug } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAllConnectors } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: whether every agent may use every enabled connector by default (API level 26).
 * An agent's own page can turn this off (or on) for that agent, and an explicit grant narrows
 * what tools it sees on that connector.
 */
export function ConnectorsForAgentsCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasAllConnectors(connection.server)) return null;
  const on = settings.data?.agents_use_all_connectors;

  async function change(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, agents_use_all_connectors: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card className="space-y-3 p-4" data-testid="connectors-for-agents-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Plug className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Connectors for agents
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="all-connectors-switch">
        <input
          id="all-connectors-switch"
          type="checkbox"
          role="switch"
          aria-label="Every agent can use every connector"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change(e.target.checked)}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">Every agent can use every connector</span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on
          ? "On: every agent can use every enabled connector without an explicit grant (an explicit grant narrows it, and per-call approvals still ask). An agent's own page can turn this off for that agent."
          : "Off: an agent sees and can call only the connectors you explicitly grant it. An agent's own page can turn this on for that agent."}
      </p>
    </Card>
  );
}
