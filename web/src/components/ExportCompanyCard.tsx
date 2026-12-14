import { useEffect, useState } from "react";
import { Download, PackageOpen, ShieldAlert } from "lucide-react";
import { useCompanies, useExportCompany } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasTemplates } from "../api/serverInfo";
import type { CompaniesExportResult } from "../api/types";
import { base64ToBytes } from "../lib/bundleArchive";
import { formatErrorMessage } from "../lib/errors";
import { Sheet } from "./Sheet";
import { Button, Card, InlineAlert, LoadingState } from "./ui";

export function ExportCompanyCard() {
  const { activeCompanyId, connection } = useApi();
  const companiesQuery = useCompanies();
  const exportCompany = useExportCompany();

  const [open, setOpen] = useState(false);
  const [includeHandoffs, setIncludeHandoffs] = useState(false);
  const [includeTaskTemplates, setIncludeTaskTemplates] = useState(false);
  const [strict, setStrict] = useState(false);
  const [preview, setPreview] = useState<CompaniesExportResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [downloadedName, setDownloadedName] = useState<string | null>(null);

  const enabled = Boolean(activeCompanyId) && hasTemplates(connection.server);
  const strictBlocked = Boolean(strict && preview && preview.warnings.length > 0);
  const activeCompany =
    (companiesQuery.data ?? []).find((c) => c.id === activeCompanyId) ?? null;

  useEffect(() => {
    if (!open || !activeCompanyId || !hasTemplates(connection.server)) return;
    let cancelled = false;
    setError(null);
    void exportCompany
      .mutateAsync({
        company_id: activeCompanyId,
        include_handoffs: includeHandoffs,
        include_task_templates: includeTaskTemplates,
        strict,
        dry_run: true,
      })
      .then((res) => {
        if (!cancelled) setPreview(res);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setPreview(null);
          setError(formatErrorMessage(err, "Could not prepare export preview."));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, activeCompanyId, includeHandoffs, includeTaskTemplates, strict, connection.server]);

  if (!enabled) return null;

  async function handleDownload() {
    if (!activeCompanyId) return;
    setError(null);
    try {
      const res = await exportCompany.mutateAsync({
        company_id: activeCompanyId,
        include_handoffs: includeHandoffs,
        include_task_templates: includeTaskTemplates,
        strict,
        dry_run: false,
      });
      if (res.archive_base64) {
        const bytes = base64ToBytes(res.archive_base64);
        const blob = new Blob([bytes.buffer as ArrayBuffer], { type: "application/gzip" });
        const url = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = url;
        link.download = res.filename;
        document.body.appendChild(link);
        link.click();
        link.remove();
        URL.revokeObjectURL(url);
      }
      setDownloadedName(res.filename);
      setOpen(false);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not export company bundle."));
    }
  }

  return (
    <Card id="company-bundle" className="space-y-3 p-4" data-testid="export-company-card">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <PackageOpen className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Company bundle
        </h2>
        <Button
          size="sm"
          variant="secondary"
          onClick={() => {
            setDownloadedName(null);
            setOpen(true);
          }}
        >
          <Download className="h-3.5 w-3.5" aria-hidden="true" />
          Export company…
        </Button>
      </div>
      <p className="text-xs text-[var(--text-secondary)]">
        Download {activeCompany ? activeCompany.name : "this company"} as a portable{" "}
        <code className="rounded bg-[var(--surface-hover)] px-1 font-mono text-[0.95em]">
          .zerohead.tar.gz
        </code>{" "}
        template bundle (teams, agents, instructions, routines, budgets, skills, and memory). All
        secrets, connectors, local paths, and run history are stripped.
      </p>
      {downloadedName ? (
        <p className="text-xs text-[var(--text-muted)]" data-testid="export-downloaded-note">
          Downloaded {downloadedName}.
        </p>
      ) : null}

      <Sheet
        open={open}
        onOpenChange={setOpen}
        title="Export company bundle"
        description="Secrets, API keys, connectors, project paths, and run history stay out."
      >
        <div className="space-y-4">
          {error ? <InlineAlert className="text-xs">{error}</InlineAlert> : null}

          {exportCompany.isPending && !preview ? (
            <LoadingState label="Scanning bundle…" />
          ) : preview ? (
            <div className="space-y-3 rounded-xl border border-[var(--border)] bg-[var(--surface-subtle)] p-3.5 text-xs">
              <div className="space-y-1">
                <p className="font-semibold text-[var(--text)]">
                  {preview.preview.company_name} ({preview.filename})
                </p>
                <p className="text-[var(--text-secondary)] tabular-nums">
                  Includes {preview.preview.agents.length} agents ·{" "}
                  {preview.preview.teams.length} teams · {preview.preview.routines.length} routines
                  · {preview.preview.budgets.length} budgets · {preview.preview.memory_page_count}{" "}
                  memory pages
                </p>
                <p className="text-[var(--text-muted)] tabular-nums">
                  Stripped {preview.stripped_counts.secrets_stripped} secret keys ·{" "}
                  {preview.stripped_counts.connectors_stripped} connectors ·{" "}
                  {preview.stripped_counts.archived_agents_stripped} archived agents ·{" "}
                  {preview.stripped_counts.runtime_rows_stripped} runtime rows
                </p>
              </div>

              {preview.warnings.length > 0 ? (
                <div
                  className="space-y-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] p-2.5"
                  data-testid="export-secret-warnings"
                >
                  <p className="flex items-center gap-1.5 font-medium text-[var(--text)]">
                    <ShieldAlert className="h-3.5 w-3.5 text-[var(--danger)]" aria-hidden="true" />
                    {preview.warnings.length} potential secret pattern(s) detected
                  </p>
                  <ul className="space-y-0.5 text-[var(--text-muted)]">
                    {preview.warnings.slice(0, 6).map((w, idx) => (
                      <li key={idx}>
                        {w.path}:{w.line} ({w.kind})
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}
            </div>
          ) : null}

          <div className="flex flex-col gap-2">
            <label className="line-switch" htmlFor="export-task-templates-switch">
              <input
                id="export-task-templates-switch"
                type="checkbox"
                checked={includeTaskTemplates}
                onChange={(e) => setIncludeTaskTemplates(e.target.checked)}
              />
              <span className="line-track" aria-hidden="true" />
              <span className="text-xs text-[var(--text)]">Include starter task templates</span>
            </label>

            <label className="line-switch" htmlFor="export-handoffs-switch">
              <input
                id="export-handoffs-switch"
                type="checkbox"
                checked={includeHandoffs}
                onChange={(e) => setIncludeHandoffs(e.target.checked)}
              />
              <span className="line-track" aria-hidden="true" />
              <span className="text-xs text-[var(--text)]">Include handoff memory pages</span>
            </label>

            <label className="line-switch" htmlFor="export-strict-switch">
              <input
                id="export-strict-switch"
                type="checkbox"
                checked={strict}
                onChange={(e) => setStrict(e.target.checked)}
              />
              <span className="line-track" aria-hidden="true" />
              <span className="text-xs text-[var(--text)]">
                Block export if anything looks like a secret
              </span>
            </label>
          </div>

          {strictBlocked ? (
            <p className="text-xs text-[var(--danger)]" data-testid="export-strict-blocked-note">
              Strict mode blocks download until the secret warnings above are resolved or strict
              mode is turned off.
            </p>
          ) : null}

          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setOpen(false)}>
              Cancel
            </Button>
            <Button
              variant="primary"
              disabled={exportCompany.isPending || strictBlocked}
              onClick={() => void handleDownload()}
            >
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              {exportCompany.isPending ? "Preparing…" : "Download .zerohead.tar.gz"}
            </Button>
          </div>
        </div>
      </Sheet>
    </Card>
  );
}
