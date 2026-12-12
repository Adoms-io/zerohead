import { useState } from "react";
import { Sparkles } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasSkills } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: whether trusted agents' edits to company-wide `skills/` require owner approval
 * (`plan/33`, API level 34). Off by default.
 */
export function CompanySkillsApprovalCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasSkills(connection.server)) return null;
  const on = settings.data?.company_skills_need_approval;

  async function change(next: boolean) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, company_skills_need_approval: next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="company-skills" className="space-y-3 p-4" data-testid="company-skills-approval-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Sparkles className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Company skills
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="company-skills-approval-switch">
        <input
          id="company-skills-approval-switch"
          type="checkbox"
          role="switch"
          aria-label="Require approval for company-wide skill edits"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change(e.target.checked)}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">
          Require approval for company-wide skill edits
        </span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on
          ? "On: edits that trusted agents make to company-wide skills/ wait in your Inbox for approval. Team skills still commit with one-click Undo."
          : "Off: trusted agents commit edits to company-wide skills/ directly, with git history and one-click Undo. Low-trust agents always propose changes."}
      </p>
    </Card>
  );
}
