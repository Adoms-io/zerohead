import { useState } from "react";
import { UserPlus } from "lucide-react";
import { useCompanySettings, useUpdateCompanySettings } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasDeleteWithoutApproval, hasHireWithoutApproval } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { Card, InlineAlert } from "./ui";

/**
 * Settings: whether agents hire without the owner's approval (API level 25). It is the
 * company's, so it is the same on this computer and through Connect.
 */
export function HiringCard() {
  const { activeCompanyId, connection } = useApi();
  const settings = useCompanySettings(activeCompanyId);
  const update = useUpdateCompanySettings();
  const [error, setError] = useState<string | null>(null);
  if (!activeCompanyId || !hasHireWithoutApproval(connection.server)) return null;
  const on = settings.data?.agents_hire_without_approval;
  const deleting = hasDeleteWithoutApproval(connection.server);
  const deleteOn = settings.data?.agents_delete_without_approval;

  async function change(
    next: Partial<{ agents_hire_without_approval: boolean; agents_delete_without_approval: boolean }>,
  ) {
    if (!activeCompanyId || update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({ company_id: activeCompanyId, ...next });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save the setting."));
    }
  }

  return (
    <Card id="hiring" className="space-y-3 p-4" data-testid="hiring-card">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <UserPlus className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Hiring
      </h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <label className="line-switch" htmlFor="hire-without-approval-switch">
        <input
          id="hire-without-approval-switch"
          type="checkbox"
          role="switch"
          aria-label="Agents hire without asking you"
          checked={on ?? false}
          disabled={on === undefined || update.isPending}
          onChange={(e) => void change({ agents_hire_without_approval: e.target.checked })}
        />
        <span className="line-track" aria-hidden="true" />
        <span className="text-sm text-[var(--text)]">Agents hire without asking you</span>
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        {on
          ? "On: an agent that hires makes the new agent at once, and its introduction starts. Budgets still apply to every run."
          : "Off: each hire waits for your approval on Home, and the new agent starts paused."}
      </p>
      {deleting ? (
        <>
          <label className="line-switch" htmlFor="delete-without-approval-switch">
            <input
              id="delete-without-approval-switch"
              type="checkbox"
              role="switch"
              aria-label="Managers delete agents below them without asking you"
              checked={deleteOn ?? false}
              disabled={deleteOn === undefined || update.isPending}
              onChange={(e) => void change({ agents_delete_without_approval: e.target.checked })}
            />
            <span className="line-track" aria-hidden="true" />
            <span className="text-sm text-[var(--text)]">
              Managers delete agents below them without asking you
            </span>
          </label>
          <p className="text-xs text-[var(--text-muted)]">
            {deleteOn
              ? "On: a manager that deletes an agent below it deletes it at once, for good."
              : "Off: each delete waits for your approval on Home."}
          </p>
        </>
      ) : null}
    </Card>
  );
}
