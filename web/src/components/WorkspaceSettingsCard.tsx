import { useState } from "react";
import { GitBranch } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasWorktrees } from "../api/serverInfo";
import type { WorkspaceMode } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: company defaults for per-task git worktrees and low-trust sandboxing (`plan/34`).
 */
export function WorkspaceSettingsCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);

  if (!activeCompanyId || !hasWorktrees(connection.server)) return null;

  const defaultMode: WorkspaceMode = settings.data?.default_workspace_mode ?? "worktree";
  const lowTrustSandbox = settings.data?.low_trust_requires_sandbox ?? false;

  async function save(patch: {
    default_workspace_mode?: WorkspaceMode;
    low_trust_requires_sandbox?: boolean;
  }) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, ...patch });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save workspace settings."));
    }
  }

  return (
    <Card id="worktrees" className="space-y-3 p-4" data-testid="workspace-settings-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <GitBranch className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Worktrees and sandboxes
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}

      <div className="space-y-1">
        <label className="block text-xs text-[var(--text-secondary)]" htmlFor="default-workspace-mode">
          Default workspace mode for new git projects
        </label>
        <select
          id="default-workspace-mode"
          value={defaultMode}
          disabled={settings.data === undefined || update.isPending}
          onChange={(e) => void save({ default_workspace_mode: e.target.value as WorkspaceMode })}
          className="rounded-lg border border-[var(--field-line)] bg-[var(--bg)] px-2.5 py-1.5 text-sm text-[var(--text)]"
        >
          <option value="worktree">Worktree (isolated per task)</option>
          <option value="in_place">In place (shared folder)</option>
        </select>
      </div>

      <label className="line-switch" htmlFor="low-trust-sandbox-switch">
        <input
          id="low-trust-sandbox-switch"
          type="checkbox"
          role="switch"
          aria-label="Require a Docker or SSH sandbox for low-trust agents"
          checked={lowTrustSandbox}
          disabled={settings.data === undefined || update.isPending}
          onChange={(e) => void save({ low_trust_requires_sandbox: e.target.checked })}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">
          Require a Docker or SSH sandbox for low-trust agents
        </span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {lowTrustSandbox
          ? "On: low-trust agents stay held on local projects until moved to a Docker or SSH project."
          : "Off: low-trust agents can run on local projects without a container or SSH host."}
      </p>
    </Card>
  );
}
