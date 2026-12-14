import { useState } from "react";
import { PenLine } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasOwnInstructions } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: whether agents may change their own instructions in any run (`plan/21`). It is the
 * company's, so it is the same on this computer and through Connect. An agent's own line wins.
 */
export function OwnInstructionsCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasOwnInstructions(connection.server)) return null;
  const on = settings.data?.agents_edit_own_instructions;

  async function change(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, agents_edit_own_instructions: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="instructions" className="space-y-3 p-4" data-testid="own-instructions-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <PenLine className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Instructions
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="own-instructions-switch">
        <input
          id="own-instructions-switch"
          type="checkbox"
          role="switch"
          aria-label="Agents can change their own instructions"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change(e.target.checked)}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">Agents can change their own instructions</span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on
          ? "On: an agent may rewrite its instructions in any run, also after you edited them. Each change says which agent wrote it and when."
          : "Off: an agent writes its instructions only during its introduction, and never over yours."}{" "}
        An agent's own page can set it differently for that agent.
      </p>
    </Card>
  );
}
