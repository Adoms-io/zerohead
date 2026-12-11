import { useRef, useState } from "react";
import type { DragEvent, FormEvent } from "react";
import { ArrowRight, Check, FileArchive, Layers, Sparkles, Upload } from "lucide-react";
import {
  useCreateCompany,
  useImportCompany,
  useImportPreview,
  useTemplates,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasTemplates } from "../api/serverInfo";
import type {
  AdapterKind,
  AgentImportOverride,
  BundleSource,
  CompaniesImportPreviewResult,
  CompanyId,
  ImportMapping,
  TemplateSummary,
} from "../api/types";
import {
  MAX_ARCHIVE_UPLOAD_BYTES,
  adapterDisplayName,
  bytesToBase64,
} from "../lib/bundleArchive";
import { formatErrorMessage } from "../lib/errors";
import { Button, Field, InlineAlert, Input, LoadingState, Select } from "./ui";

type TabMode = "blank" | "template" | "import";

const EMPTY_MAPPING: ImportMapping = {
  adapter_map: [],
  agent_overrides: [],
};

const HARNESS_ADAPTERS: ReadonlySet<AdapterKind> = new Set([
  "claude_code",
  "codex",
  "cursor",
  "opencode",
  "pi",
  "antigravity",
]);

export interface NewCompanyFlowProps {
  onCreated: (companyId: CompanyId) => void;
  onCancel?: () => void;
  submitLabel?: string;
}

export function NewCompanyFlow({
  onCreated,
  onCancel,
  submitLabel = "Create company",
}: NewCompanyFlowProps) {
  const { connection } = useApi();
  const templatesEnabled = hasTemplates(connection.server);
  const templatesQuery = useTemplates();
  const createCompany = useCreateCompany();
  const importPreview = useImportPreview();
  const importCompany = useImportCompany();

  const [tab, setTab] = useState<TabMode>("blank");
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);

  const [selectedTemplateId, setSelectedTemplateId] = useState<string | null>(null);
  const [bundleFileName, setBundleFileName] = useState<string | null>(null);
  const [source, setSource] = useState<BundleSource | null>(null);
  const [previewResult, setPreviewResult] = useState<CompaniesImportPreviewResult | null>(null);
  const [mapping, setMapping] = useState<ImportMapping>(EMPTY_MAPPING);
  const [introduceOnResume, setIntroduceOnResume] = useState(false);
  const [dragOver, setDragOver] = useState(false);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const previewSeqRef = useRef(0);

  async function requestPreview(
    nextSource: BundleSource,
    nextMapping: ImportMapping,
    options?: { preserveOnError?: boolean },
  ) {
    const seq = ++previewSeqRef.current;
    setError(null);
    setSource(nextSource);
    setMapping(nextMapping);
    try {
      const res = await importPreview.mutateAsync({
        source: nextSource,
        mapping: nextMapping,
      });
      if (seq !== previewSeqRef.current) return;
      setPreviewResult(res);
      setName((prev) => (prev.trim() ? prev : res.preview.company_name));
    } catch (err) {
      if (seq !== previewSeqRef.current) return;
      if (!options?.preserveOnError) {
        setPreviewResult(null);
      }
      setError(formatErrorMessage(err, "Could not read that company bundle."));
    }
  }

  function handleSelectTemplate(tpl: TemplateSummary) {
    setSelectedTemplateId(tpl.id);
    setName(tpl.name);
    const nextMapping: ImportMapping = EMPTY_MAPPING;
    void requestPreview({ kind: "template", template_id: tpl.id }, nextMapping);
  }

  async function handleArchiveFile(file: File) {
    setError(null);
    if (file.size > MAX_ARCHIVE_UPLOAD_BYTES) {
      setError(
        `Archive is ${(file.size / 1_000_000).toFixed(2)} MB, above the 1.4 MB browser upload cap. Run zerohead company import locally for bundles up to 16 MB.`,
      );
      return;
    }
    try {
      const buf = new Uint8Array(await file.arrayBuffer());
      const data = bytesToBase64(buf);
      setBundleFileName(file.name);
      setName("");
      await requestPreview({ kind: "archive_base64", data }, EMPTY_MAPPING);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not read archive file."));
    }
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    setDragOver(false);
    const file = e.dataTransfer.files?.[0];
    if (file) {
      void handleArchiveFile(file);
    }
  }

  function setAgentAdapter(agentSlug: string, adapter: AdapterKind) {
    if (!source) return;
    const overrides: AgentImportOverride[] = [
      ...(mapping.agent_overrides ?? []).filter((o) => o.agent_slug !== agentSlug),
      { agent_slug: agentSlug, adapter },
    ];
    const nextMapping: ImportMapping = { ...mapping, agent_overrides: overrides };
    void requestPreview(source, nextMapping, { preserveOnError: true });
  }

  function applyAdapterForAll(adapter: AdapterKind) {
    if (!source) return;
    const nextMapping: ImportMapping = {
      default_adapter: adapter,
      adapter_map: [],
      agent_overrides: [],
    };
    void requestPreview(source, nextMapping, { preserveOnError: true });
  }

  async function handleSubmitBlank(e: FormEvent) {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Enter a name for your company.");
      return;
    }
    setError(null);
    try {
      const company = await createCompany.mutateAsync({ name: trimmed });
      onCreated(company.id);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create the company."));
    }
  }

  async function handleSubmitImport(e: FormEvent) {
    e.preventDefault();
    if (!source) {
      setError(
        tab === "template"
          ? "Pick a starter template first."
          : "Choose a .zerohead.tar.gz bundle first.",
      );
      return;
    }
    const trimmed = name.trim();
    setError(null);
    try {
      const result = await importCompany.mutateAsync({
        source,
        name: trimmed || undefined,
        mapping,
        introduce_on_resume: introduceOnResume,
      });
      onCreated(result.company.id);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not import company bundle."));
    }
  }

  function switchTab(next: TabMode) {
    setTab(next);
    setError(null);
    if (next === "blank") {
      setSource(null);
      setPreviewResult(null);
      setSelectedTemplateId(null);
      setBundleFileName(null);
    } else if (next === "template") {
      setBundleFileName(null);
      if (!selectedTemplateId) {
        setSource(null);
        setPreviewResult(null);
      }
    } else {
      setSelectedTemplateId(null);
      if (!bundleFileName) {
        setSource(null);
        setPreviewResult(null);
      }
    }
  }

  if (!templatesEnabled) {
    return (
      <form onSubmit={handleSubmitBlank} className="space-y-4">
        <Field label="Company name" htmlFor="new-company-name" error={error}>
          <Input
            id="new-company-name"
            placeholder="Acme Labs"
            value={name}
            onChange={(e) => setName(e.target.value)}
            autoFocus
            disabled={createCompany.isPending}
          />
        </Field>
        <div className="flex justify-end gap-2">
          {onCancel ? (
            <Button variant="ghost" onClick={onCancel}>
              Cancel
            </Button>
          ) : null}
          <Button
            type="submit"
            variant="primary"
            className={onCancel ? "" : "w-full"}
            disabled={createCompany.isPending}
          >
            <span>{createCompany.isPending ? "Creating…" : submitLabel}</span>
            <ArrowRight className="h-4 w-4" aria-hidden="true" />
          </Button>
        </div>
      </form>
    );
  }

  const busy = createCompany.isPending || importCompany.isPending;

  return (
    <div className="space-y-4" data-testid="new-company-flow">
      <div
        role="tablist"
        aria-label="Company starting point"
        className="grid grid-cols-3 gap-1 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-1"
      >
        {(
          [
            { id: "blank", label: "Blank", icon: Layers },
            { id: "template", label: "Template", icon: Sparkles },
            { id: "import", label: "Import", icon: Upload },
          ] as const
        ).map(({ id, label, icon: Icon }) => {
          const active = tab === id;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => switchTab(id)}
              className={`inline-flex min-h-9 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors cursor-pointer ${
                active
                  ? "bg-[var(--surface)] text-[var(--text)] border border-[var(--border-strong)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text)] border border-transparent"
              }`}
            >
              <Icon className="h-3.5 w-3.5" aria-hidden="true" />
              {label}
            </button>
          );
        })}
      </div>

      {tab === "blank" ? (
        <form onSubmit={handleSubmitBlank} className="space-y-4">
          <Field label="Company name" htmlFor="new-company-name" error={error}>
            <Input
              id="new-company-name"
              placeholder="Acme Labs"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoFocus
              disabled={busy}
            />
          </Field>
          <div className="flex justify-end gap-2">
            {onCancel ? (
              <Button variant="ghost" onClick={onCancel}>
                Cancel
              </Button>
            ) : null}
            <Button
              type="submit"
              variant="primary"
              className={onCancel ? "" : "w-full"}
              disabled={busy}
            >
              <span>{createCompany.isPending ? "Creating…" : submitLabel}</span>
              <ArrowRight className="h-4 w-4" aria-hidden="true" />
            </Button>
          </div>
        </form>
      ) : (
        <form onSubmit={handleSubmitImport} className="space-y-4">
          {tab === "template" ? (
            <div className="space-y-2">
              <p className="text-xs font-medium text-[var(--text-secondary)]">
                Starter templates
              </p>
              {templatesQuery.isLoading ? (
                <LoadingState label="Loading starter templates…" />
              ) : (templatesQuery.data ?? []).length === 0 ? (
                <p className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text-muted)]">
                  No starter templates available on this computer.
                </p>
              ) : (
                <div className="space-y-2">
                  {(templatesQuery.data ?? []).map((tpl) => {
                    const selected = selectedTemplateId === tpl.id;
                    return (
                      <button
                        key={tpl.id}
                        type="button"
                        onClick={() => handleSelectTemplate(tpl)}
                        data-testid={`template-option-${tpl.id}`}
                        className={`w-full rounded-lg border p-3 text-left transition-colors cursor-pointer ${
                          selected
                            ? "border-[var(--accent)] bg-[var(--accent-soft)]"
                            : "border-[var(--border)] bg-[var(--surface)] hover:bg-[var(--surface-hover)]"
                        }`}
                      >
                        <div className="flex items-start justify-between gap-2">
                          <span className="text-sm font-semibold text-[var(--text)]">
                            {tpl.name}
                          </span>
                          {selected ? (
                            <Check
                              className="h-4 w-4 shrink-0 text-[var(--accent-text)]"
                              aria-hidden="true"
                            />
                          ) : null}
                        </div>
                        <p className="mt-0.5 text-xs text-[var(--text-secondary)]">
                          {tpl.description}
                        </p>
                        <p className="mt-1.5 text-xs text-[var(--text-muted)] tabular-nums">
                          {tpl.agent_count} {tpl.agent_count === 1 ? "agent" : "agents"} ·{" "}
                          {tpl.team_count} {tpl.team_count === 1 ? "team" : "teams"} ·{" "}
                          {tpl.routine_count} {tpl.routine_count === 1 ? "routine" : "routines"} ·{" "}
                          {tpl.memory_page_count} memory pages
                        </p>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          ) : (
            <div className="space-y-2">
              <input
                ref={fileInputRef}
                type="file"
                accept=".tar.gz,.tgz,.zerohead.tar.gz,application/gzip"
                className="sr-only"
                aria-label="Choose bundle archive"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (file) void handleArchiveFile(file);
                }}
              />
              <div
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragOver(true);
                }}
                onDragLeave={() => setDragOver(false)}
                onDrop={handleDrop}
                className={`flex flex-col items-center justify-center rounded-xl border border-dashed px-4 py-5 text-center transition-colors ${
                  dragOver
                    ? "border-[var(--accent)] bg-[var(--accent-soft)]"
                    : "border-[var(--border-strong)] bg-[var(--surface-subtle)]"
                }`}
              >
                <FileArchive className="mb-2 h-6 w-6 text-[var(--text-muted)]" aria-hidden="true" />
                <p className="text-sm font-medium text-[var(--text)]">
                  {bundleFileName ? bundleFileName : "Drop a .zerohead.tar.gz bundle"}
                </p>
                <p className="mt-0.5 text-xs text-[var(--text-muted)]">
                  Up to 1.4 MB in browser (or use CLI locally up to 16 MB).
                </p>
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  className="mt-3"
                  onClick={() => fileInputRef.current?.click()}
                >
                  Choose file…
                </Button>
              </div>
            </div>
          )}

          {importPreview.isPending ? <LoadingState label="Inspecting bundle…" /> : null}

          {error ? <InlineAlert className="text-xs">{error}</InlineAlert> : null}

          {previewResult ? (
            <div
              className="space-y-3 rounded-xl border border-[var(--border)] bg-[var(--surface-subtle)] p-3.5"
              data-testid="bundle-preview-panel"
            >
              <Field label="Company name" htmlFor="import-company-name">
                <Input
                  id="import-company-name"
                  placeholder={previewResult.preview.company_name}
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  disabled={busy}
                />
              </Field>

              <p className="text-xs text-[var(--text-secondary)]">
                All imported agents and routines start paused so you can review instructions,
                budgets, and project paths before any work runs.
              </p>

              <p className="text-xs text-[var(--text-muted)] tabular-nums">
                {previewResult.preview.teams.length} teams ·{" "}
                {previewResult.preview.agents.length} agents ·{" "}
                {previewResult.preview.routines.length} routines ·{" "}
                {previewResult.preview.budgets.length} budgets ·{" "}
                {previewResult.preview.memory_page_count} memory pages
              </p>

              {previewResult.agents.length > 0 ? (
                <div className="space-y-2 border-t border-[var(--border)] pt-2.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-xs font-medium text-[var(--text)]">
                      Agent harness mapping
                    </span>
                    {previewResult.connected_harnesses.length > 0 ? (
                      <div className="flex flex-wrap items-center gap-1">
                        {previewResult.connected_harnesses.slice(0, 3).map((h) => (
                          <Button
                            key={h}
                            size="sm"
                            variant="ghost"
                            onClick={() => applyAdapterForAll(h)}
                          >
                            Use {adapterDisplayName(h)} for all
                          </Button>
                        ))}
                      </div>
                    ) : null}
                  </div>

                  <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)] bg-[var(--surface)]">
                    {previewResult.agents.map((agent) => {
                      const options: AdapterKind[] = Array.from(
                        new Set<AdapterKind>([
                          ...previewResult.connected_harnesses,
                          agent.recommended_adapter,
                          agent.target_adapter,
                        ]),
                      ).filter((opt) => HARNESS_ADAPTERS.has(opt));
                      return (
                        <li
                          key={agent.agent_slug}
                          className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
                        >
                          <div className="min-w-0">
                            <p className="font-medium text-[var(--text)]">{agent.agent_name}</p>
                            <p className="text-[var(--text-muted)]">
                              Recommended: {adapterDisplayName(agent.recommended_adapter)}
                              {agent.remapped
                                ? ` · remapped to ${adapterDisplayName(agent.target_adapter)}`
                                : ""}
                              {!agent.connected ? " · not connected yet" : ""}
                            </p>
                          </div>
                          <Select
                            aria-label={`Harness for ${agent.agent_name}`}
                            value={agent.target_adapter}
                            className="w-auto min-h-9 py-1 text-xs"
                            onChange={(e) =>
                              setAgentAdapter(agent.agent_slug, e.target.value as AdapterKind)
                            }
                          >
                            {options.map((opt) => (
                              <option key={opt} value={opt}>
                                {adapterDisplayName(opt)}
                              </option>
                            ))}
                          </Select>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ) : null}

              {previewResult.warnings.length > 0 ? (
                <ul className="space-y-1 text-xs text-[var(--text-secondary)]">
                  {previewResult.warnings.map((w, idx) => (
                    <li key={idx}>• {w}</li>
                  ))}
                </ul>
              ) : null}

              <label className="line-switch" htmlFor="import-introduce-switch">
                <input
                  id="import-introduce-switch"
                  type="checkbox"
                  checked={introduceOnResume}
                  onChange={(e) => setIntroduceOnResume(e.target.checked)}
                />
                <span className="line-track" aria-hidden="true" />
                <span className="text-xs text-[var(--text)]">
                  Queue an introduction run when each agent is resumed
                </span>
              </label>
            </div>
          ) : null}

          <div className="flex justify-end gap-2">
            {onCancel ? (
              <Button variant="ghost" onClick={onCancel}>
                Cancel
              </Button>
            ) : null}
            <Button
              type="submit"
              variant="primary"
              className={onCancel ? "" : "w-full"}
              disabled={busy || !source || importPreview.isPending}
            >
              <span>
                {importCompany.isPending
                  ? "Importing…"
                  : tab === "template"
                    ? "Create from template"
                    : "Import company"}
              </span>
              <ArrowRight className="h-4 w-4" aria-hidden="true" />
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}
