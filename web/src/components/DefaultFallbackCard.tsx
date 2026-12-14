import { useState } from "react";
import { Repeat } from "lucide-react";
import {
  useBudgets,
  useCompanySettings,
  useHarnesses,
  useUpdateCompanySettings,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasFallbackModels } from "../api/serverInfo";
import type { CompanyId, FallbackTarget } from "../api/types";
import { Button, Card } from "./ui";
import { FallbackChainEditor } from "./agent/FallbackChainEditor";
import { fallbackTargetLabel } from "../lib/fallback";

/**
 * Company-wide default fallback chain (`plan/32` §6), shown on Settings when the computer
 * supports API level 33+.
 */
export function DefaultFallbackCard() {
  const { activeCompanyId, connection } = useApi();
  if (!hasFallbackModels(connection.server) || !activeCompanyId) return null;
  return <DefaultFallbackCardInner companyId={activeCompanyId} />;
}

function DefaultFallbackCardInner({ companyId }: { companyId: CompanyId }) {
  const settingsQuery = useCompanySettings(companyId);
  const harnessesQuery = useHarnesses();
  const budgetsQuery = useBudgets(companyId);
  const updateSettings = useUpdateCompanySettings();
  const [editing, setEditing] = useState(false);

  const chain = settingsQuery.data?.default_fallback_chain ?? [];

  async function handleSave(nextChain: FallbackTarget[]) {
    await updateSettings.mutateAsync({
      company_id: companyId,
      default_fallback_chain: nextChain,
    });
    setEditing(false);
  }

  return (
    <Card id="fallback-models" className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <Repeat className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Default fallback models
        </h2>
        {!editing ? (
          <Button size="sm" variant="secondary" onClick={() => setEditing(true)}>
            {chain.length > 0 ? "Edit" : "Set up"}
          </Button>
        ) : null}
      </div>
      <p className="text-xs text-[var(--text-secondary)]">
        Used automatically when an agent&apos;s primary tool hits a usage window, signs out, or is
        rate-limited. Agents return to their primary as soon as it recovers.
      </p>
      {editing ? (
        <FallbackChainEditor
          chain={chain}
          harnesses={harnessesQuery.data ?? []}
          budgets={budgetsQuery.data?.budgets}
          saving={updateSettings.isPending}
          onSave={handleSave}
          onCancel={() => setEditing(false)}
        />
      ) : (
        <p className="text-sm text-[var(--text)]">
          {chain.length > 0
            ? chain.map(fallbackTargetLabel).join(" → ")
            : "None — agents wait when their primary tool is unavailable."}
        </p>
      )}
    </Card>
  );
}
