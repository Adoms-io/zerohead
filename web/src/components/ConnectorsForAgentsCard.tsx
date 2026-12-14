import { useState } from "react";
import { Plug } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAllConnectors, hasConnectorToolControls } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: connector access policy for agents.
 * At API level >= 41 (`plan/41`): primary switch **Granular connector control** (off by default:
 * all agents can use every enabled connector and all its enabled tools). Turning it on reveals
 * **Every agent can use every connector** and per-agent/per-tool grants on connector pages.
 * Below API level 41 (levels 26..40): keeps the original **Every agent can use every connector**
 * switch directly.
 */
export function ConnectorsForAgentsCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasAllConnectors(connection.server)) return null;
  const supportsGranular = hasConnectorToolControls(connection.server);
  const granular = settings.data?.granular_connector_access;
  const on = settings.data?.agents_use_all_connectors;

  async function changeAll(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, agents_use_all_connectors: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  async function changeGranular(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, granular_connector_access: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="connectors" className="space-y-3 p-4" data-testid="connectors-for-agents-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Plug className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Connectors for agents
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      {supportsGranular ? (
        <>
          <label className="line-switch" htmlFor="granular-connector-access-switch">
            <input
              id="granular-connector-access-switch"
              type="checkbox"
              role="switch"
              aria-label="Granular connector control"
              checked={granular ?? false}
              disabled={granular === undefined || update.isPending}
              onChange={(e) => void changeGranular(e.target.checked)}
            />
            <span className="line-track" aria-hidden="true" />
            <span className="text-sm text-[var(--text)]">Granular connector control</span>
          </label>
          <p className="text-xs text-[var(--text-muted)]">
            {granular
              ? "On: choose per-connector or per-agent access below and on each connector's page."
              : "Off (default): all agents can use every enabled connector and all its enabled tools (per-call approvals still ask)."}
          </p>
          {granular ? (
            <div className="space-y-2 border-t border-[var(--border)] pt-3">
              <label className="line-switch" htmlFor="all-connectors-switch">
                <input
                  id="all-connectors-switch"
                  type="checkbox"
                  role="switch"
                  aria-label="Every agent can use every connector"
                  checked={on ?? false}
                  disabled={on === undefined || update.isPending}
                  onChange={(e) => void changeAll(e.target.checked)}
                />
                <span className="line-track" aria-hidden="true" />
                <span className="text-sm text-[var(--text)]">Every agent can use every connector</span>
              </label>
              <p className="text-xs text-[var(--text-muted)]">
                {on
                  ? "On: every agent can use every enabled connector without an explicit grant (an explicit grant narrows it, and per-call approvals still ask). An agent's own page can turn this off for that agent."
                  : "Off: an agent sees and can call only the connectors you explicitly grant it. An agent's own page can turn this on for that agent."}
              </p>
            </div>
          ) : null}
        </>
      ) : (
        <>
          <label className="line-switch" htmlFor="all-connectors-switch">
            <input
              id="all-connectors-switch"
              type="checkbox"
              role="switch"
              aria-label="Every agent can use every connector"
              checked={on ?? false}
              disabled={on === undefined || update.isPending}
              onChange={(e) => void changeAll(e.target.checked)}
            />
            <span className="line-track" aria-hidden="true" />
            <span className="text-sm text-[var(--text)]">Every agent can use every connector</span>
          </label>
          <p className="text-xs text-[var(--text-muted)]">
            {on
              ? "On: every agent can use every enabled connector without an explicit grant (an explicit grant narrows it, and per-call approvals still ask). An agent's own page can turn this off for that agent."
              : "Off: an agent sees and can call only the connectors you explicitly grant it. An agent's own page can turn this on for that agent."}
          </p>
        </>
      )}
    </Card>
  );
}
