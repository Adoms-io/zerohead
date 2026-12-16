import { useState } from "react";
import { Network } from "lucide-react";
import { useAgents, useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasSubagentControl } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: whether managing agents get full sub-agent control by default (API level 51,
 * `plan/49`). It is the company's, so it is the same on this computer and through Connect.
 * An agent's own line on its page wins over this default.
 */
export function SubAgentControlCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const agents = useAgents(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasSubagentControl(connection.server)) return null;
  const on = settings.data?.agents_full_subagent_control;
  const overrideCount = (agents.data ?? []).filter(
    (a) => a.full_subagent_control != null && !a.independent && a.trust !== "low",
  ).length;

  async function change(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, agents_full_subagent_control: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="subagent-control" className="space-y-3 p-4" data-testid="subagent-control-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Network className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Sub-agent control
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="full-subagent-control-switch">
        <input
          id="full-subagent-control-switch"
          type="checkbox"
          role="switch"
          aria-label="Managing agents have full control of the agents below them"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change(e.target.checked)}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">
          Managing agents have full control of the agents below them
        </span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on
          ? "On: trusted managing agents can inspect subordinates, reparent or move teams, adjust fallback and workspace settings, manage connector grants, set subordinate or team budgets, run or cancel runs, and list skills. Hiring and deleting still follow your Hiring settings. Agents on their own and low-trust agents never get them."
          : "Off: managing agents get the narrow tools only. Hiring and deleting still follow your Hiring settings. Turn an agent's own line on for an exception."}
      </p>
      {overrideCount > 0 ? (
        <p className="text-xs text-[var(--text-muted)]">
          {overrideCount === 1
            ? "1 agent overrides this setting on its own page."
            : `${overrideCount} agents override this setting on their own page.`}
        </p>
      ) : null}
    </Card>
  );
}