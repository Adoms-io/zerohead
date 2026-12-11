import { useMemo, useState } from "react";
import { Link } from "react-router";
import { ArrowDown, ArrowUp, Plus, Trash2 } from "lucide-react";
import { useHarnessModels, useOpenRouterModels } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasAntigravity } from "../../api/serverInfo";
import type {
  AdapterKind,
  Budget,
  FallbackMode,
  FallbackTarget,
  HarnessInfo,
} from "../../api/types";
import { Button, InlineAlert } from "../ui";
import { ModelPicker, type ModelPickerValue } from "./ModelPicker";
import { OTHER_CHOICE } from "../../lib/agentSettings";
import {
  HARNESS_ADAPTERS,
  MAX_FALLBACK_CHAIN,
  fallbackTargetLabel,
  isPaidFallbackTarget,
  isSubscriptionAdapter,
} from "../../lib/fallback";
import { ADAPTER_LABELS } from "../../lib/format";
import { resolveModelOption } from "../../lib/models";
import { formatErrorMessage } from "../../lib/errors";

export interface FallbackChainEditorProps {
  /** Current saved fallback chain. */
  chain: readonly FallbackTarget[];
  /** Optional mode selector (shown for agents; omitted for company default). */
  mode?: FallbackMode;
  onSave: (nextChain: FallbackTarget[], nextMode?: FallbackMode) => Promise<void>;
  onCancel?: () => void;
  /** Connected harnesses available for selection. */
  harnesses: readonly HarnessInfo[];
  /** Primary adapter (for agent editor; used to decide subscription→paid warning). */
  primaryAdapter?: AdapterKind;
  /** Budgets in the company (used to warn when no hard-stop monthly budget exists). */
  budgets?: readonly Budget[];
  /** Agent ID when editing an agent (to check agent-scoped hard-stop budget). */
  agentId?: string;
  /** Team ID when editing an agent in a team (to check team-scoped hard-stop budget). */
  teamId?: string | null;
  saving?: boolean;
}

export function FallbackChainEditor({
  chain,
  mode,
  onSave,
  onCancel,
  harnesses,
  primaryAdapter,
  budgets,
  agentId,
  teamId,
  saving = false,
}: FallbackChainEditorProps) {
  const { connection } = useApi();
  const antigravitySupported = hasAntigravity(connection.server);
  const [draftMode, setDraftMode] = useState<FallbackMode>(mode ?? "inherit");
  const [draftChain, setDraftChain] = useState<FallbackTarget[]>([...chain]);
  const [adding, setAdding] = useState(false);

  const connectedHarnesses = useMemo(
    () =>
      harnesses.filter(
        (h) =>
          h.state === "connected" &&
          HARNESS_ADAPTERS.includes(h.harness) &&
          (h.harness !== "antigravity" || antigravitySupported),
      ),
    [harnesses, antigravitySupported],
  );

  const [newAdapter, setNewAdapter] = useState<AdapterKind>(
    () => connectedHarnesses[0]?.harness ?? "codex",
  );
  const [useOpenRouter, setUseOpenRouter] = useState(false);
  const [modelDraft, setModelDraft] = useState<ModelPickerValue>({ value: "", other: null });
  const [newEffort, setNewEffort] = useState<string>("");
  const [pendingPaidTarget, setPendingPaidTarget] = useState<FallbackTarget | null>(null);
  const [error, setError] = useState<string | null>(null);

  const harnessModelsQuery = useHarnessModels(adding && !useOpenRouter ? newAdapter : undefined);
  const openRouterModelsQuery = useOpenRouterModels();

  const activeModels = useMemo(() => {
    if (useOpenRouter) return openRouterModelsQuery.data?.models ?? [];
    const catalog = harnessModelsQuery.data?.find((c) => c.harness === newAdapter);
    return catalog?.models ?? [];
  }, [useOpenRouter, openRouterModelsQuery.data, harnessModelsQuery.data, newAdapter]);

  const chosenModelId =
    modelDraft.value === OTHER_CHOICE ? (modelDraft.other ?? "").trim() : modelDraft.value.trim();

  const resolvedModel = useMemo(
    () => resolveModelOption(chosenModelId, activeModels),
    [activeModels, chosenModelId],
  );
  const supportedEfforts = resolvedModel?.option?.effort_levels ?? [];

  const hasHardStopBudget = useMemo(() => {
    if (!budgets) return false;
    return budgets.some(
      (b) =>
        b.hard_stop &&
        (b.scope === "company" ||
          (agentId && b.scope === "agent" && b.agent_id === agentId) ||
          (teamId && b.scope === "team" && b.team_id === teamId)),
    );
  }, [budgets, agentId, teamId]);

  const canUseOpenRouterForAdapter = newAdapter === "pi" || newAdapter === "opencode";

  function buildCandidate(): FallbackTarget {
    let model = chosenModelId || undefined;
    let provider: string | undefined;
    if (useOpenRouter && canUseOpenRouterForAdapter) {
      if (newAdapter === "pi") {
        provider = "openrouter";
        model = model?.replace(/^openrouter\//, "");
      } else if (newAdapter === "opencode" && model && !model.startsWith("openrouter/")) {
        model = `openrouter/${model}`;
      }
    }
    return {
      adapter: newAdapter,
      ...(model ? { model } : {}),
      ...(provider ? { provider } : {}),
      ...(newEffort ? { effort: newEffort } : {}),
    };
  }

  function handleAddClick() {
    setError(null);
    const candidate = buildCandidate();
    const needsPaidWarning =
      isPaidFallbackTarget(candidate) &&
      (!primaryAdapter || isSubscriptionAdapter(primaryAdapter));
    if (needsPaidWarning && !pendingPaidTarget) {
      setPendingPaidTarget(candidate);
      return;
    }
    commitAdd(candidate);
  }

  function commitAdd(target: FallbackTarget) {
    setDraftChain((prev) => [...prev, target]);
    setPendingPaidTarget(null);
    setAdding(false);
    setModelDraft({ value: "", other: null });
    setNewEffort("");
    setUseOpenRouter(false);
  }

  function move(index: number, delta: -1 | 1) {
    const next = index + delta;
    if (next < 0 || next >= draftChain.length) return;
    const copy = [...draftChain];
    const [item] = copy.splice(index, 1);
    copy.splice(next, 0, item!);
    setDraftChain(copy);
  }

  function remove(index: number) {
    setDraftChain((prev) => prev.filter((_, i) => i !== index));
  }

  async function handleSave() {
    setError(null);
    try {
      await onSave(draftChain, mode !== undefined ? draftMode : undefined);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save fallback models."));
    }
  }

  const showChainControls = mode === undefined || draftMode !== "off";

  return (
    <div className="space-y-3 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3">
      {mode !== undefined ? (
        <div className="space-y-1">
          <label
            htmlFor="fallback-mode-select"
            className="block text-xs font-medium text-[var(--text-secondary)]"
          >
            Fallback behavior
          </label>
          <select
            id="fallback-mode-select"
            value={draftMode}
            disabled={saving}
            onChange={(e) => setDraftMode(e.target.value as FallbackMode)}
            className="w-full rounded-md border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1.5 text-sm text-[var(--text)]"
          >
            <option value="inherit">Follow company default</option>
            <option value="custom">Custom list for this agent</option>
            <option value="off">Off (never fall back)</option>
          </select>
        </div>
      ) : null}

      {showChainControls ? (
        <div className="space-y-2">
          {draftChain.length > 0 ? (
            <ol className="space-y-1.5">
              {draftChain.map((target, idx) => (
                <li
                  key={`${target.adapter}-${target.provider ?? ""}-${target.model ?? ""}-${idx}`}
                  className="flex items-center justify-between gap-2 rounded-md border border-[var(--border)] bg-[var(--surface)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                >
                  <span className="min-w-0 truncate">
                    <span className="mr-1.5 text-xs text-[var(--text-muted)] tabular-nums">
                      {idx + 1}.
                    </span>
                    {fallbackTargetLabel(target)}
                  </span>
                  <span className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      aria-label={`Move ${fallbackTargetLabel(target)} up`}
                      disabled={saving || idx === 0}
                      onClick={() => move(idx, -1)}
                      className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--surface-subtle)] hover:text-[var(--text)] disabled:opacity-40"
                    >
                      <ArrowUp className="h-3.5 w-3.5" aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      aria-label={`Move ${fallbackTargetLabel(target)} down`}
                      disabled={saving || idx === draftChain.length - 1}
                      onClick={() => move(idx, 1)}
                      className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--surface-subtle)] hover:text-[var(--text)] disabled:opacity-40"
                    >
                      <ArrowDown className="h-3.5 w-3.5" aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      aria-label={`Remove ${fallbackTargetLabel(target)}`}
                      disabled={saving}
                      onClick={() => remove(idx)}
                      className="rounded p-1 text-[var(--text-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] disabled:opacity-40"
                    >
                      <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                    </button>
                  </span>
                </li>
              ))}
            </ol>
          ) : (
            <p className="text-xs text-[var(--text-muted)]">
              {mode === undefined
                ? "No default fallback models set."
                : draftMode === "inherit"
                  ? "Empty here — will use the company default list."
                  : "No fallback models added yet."}
            </p>
          )}

          {adding ? (
            <div className="space-y-2.5 rounded-md border border-[var(--border-strong)] bg-[var(--surface)] p-3">
              <div className="space-y-1">
                <label
                  htmlFor="fallback-adapter-select"
                  className="block text-xs font-medium text-[var(--text-secondary)]"
                >
                  Tool
                </label>
                <select
                  id="fallback-adapter-select"
                  value={newAdapter}
                  onChange={(e) => {
                    const next = e.target.value as AdapterKind;
                    setNewAdapter(next);
                    setModelDraft({ value: "", other: null });
                    setNewEffort("");
                    setPendingPaidTarget(null);
                    if (next !== "pi" && next !== "opencode") {
                      setUseOpenRouter(false);
                    }
                  }}
                  className="w-full rounded-md border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                >
                  {(connectedHarnesses.length > 0
                    ? connectedHarnesses.map((h) => h.harness)
                    : HARNESS_ADAPTERS.filter(
                        (a) =>
                          a !== "antigravity" ||
                          (antigravitySupported &&
                            (harnesses.length === 0 ||
                              harnesses.some((h) => h.harness === "antigravity"))),
                      )
                  ).map((adapter) => (
                    <option key={adapter} value={adapter}>
                      {ADAPTER_LABELS[adapter] ?? adapter}
                    </option>
                  ))}
                </select>
              </div>

              {canUseOpenRouterForAdapter ? (
                <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)]">
                  <input
                    type="checkbox"
                    checked={useOpenRouter}
                    onChange={(e) => {
                      setUseOpenRouter(e.target.checked);
                      setModelDraft({ value: "", other: null });
                      setNewEffort("");
                      setPendingPaidTarget(null);
                    }}
                  />
                  Use OpenRouter model (metered per token)
                </label>
              ) : null}

              <div className="space-y-1">
                <label
                  htmlFor="fallback-model-picker"
                  className="block text-xs font-medium text-[var(--text-secondary)]"
                >
                  Model
                </label>
                <ModelPicker
                  id="fallback-model-picker"
                  label="Model"
                  models={activeModels}
                  draft={modelDraft}
                  onChange={(next) => {
                    setModelDraft(next);
                    setPendingPaidTarget(null);
                  }}
                  allowDefault={!useOpenRouter}
                  placeholder={
                    useOpenRouter ? "anthropic/claude-sonnet-4-5" : "Default for this tool"
                  }
                />
              </div>

              {supportedEfforts.length > 0 ? (
                <div className="space-y-1">
                  <label
                    htmlFor="fallback-effort-select"
                    className="block text-xs font-medium text-[var(--text-secondary)]"
                  >
                    Effort
                  </label>
                  <select
                    id="fallback-effort-select"
                    value={newEffort}
                    onChange={(e) => setNewEffort(e.target.value)}
                    className="w-full rounded-md border border-[var(--border-strong)] bg-[var(--surface)] px-2.5 py-1.5 text-sm text-[var(--text)]"
                  >
                    <option value="">Default</option>
                    {supportedEfforts.map((level) => (
                      <option key={level} value={level}>
                        {level}
                      </option>
                    ))}
                  </select>
                </div>
              ) : null}

              {pendingPaidTarget ? (
                <div
                  role="alert"
                  className="space-y-2 rounded-md border border-[var(--warning)] bg-[var(--warning-soft)] p-2.5 text-xs text-[var(--text)]"
                >
                  <p>
                    If {primaryAdapter ? ADAPTER_LABELS[primaryAdapter] : "the primary tool"} hits
                    its limit or signs out, runs will use{" "}
                    <strong>{fallbackTargetLabel(pendingPaidTarget)}</strong>, which charges your
                    OpenRouter balance. Your monthly budgets in zerohead still apply.
                  </p>
                  {!hasHardStopBudget ? (
                    <p>
                      No hard-stop monthly budget is set yet.{" "}
                      <Link
                        to="/budgets"
                        className="font-medium text-[var(--accent-text)] underline underline-offset-2"
                      >
                        Set a monthly budget
                      </Link>
                      .
                    </p>
                  ) : null}
                  <div className="flex flex-wrap gap-2">
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => commitAdd(pendingPaidTarget)}
                    >
                      Add paid fallback
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => setPendingPaidTarget(null)}
                    >
                      Cancel
                    </Button>
                  </div>
                </div>
              ) : (
                <div className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={useOpenRouter && !chosenModelId}
                    onClick={handleAddClick}
                  >
                    Add to list
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setAdding(false);
                      setPendingPaidTarget(null);
                    }}
                  >
                    Cancel
                  </Button>
                </div>
              )}
            </div>
          ) : draftChain.length < MAX_FALLBACK_CHAIN ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={saving || connectedHarnesses.length === 0}
              onClick={() => {
                setError(null);
                setNewAdapter(connectedHarnesses[0]?.harness ?? "codex");
                setAdding(true);
              }}
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              Add fallback model
            </Button>
          ) : null}

          {primaryAdapter === "claude_code" &&
          draftChain.some((t) => t.adapter !== "claude_code") ? (
            <p className="text-xs text-[var(--text-muted)]">
              Claude Code settings such as blocked tools do not carry over when running on another
              tool.
            </p>
          ) : null}
        </div>
      ) : null}

      {error ? <InlineAlert>{error}</InlineAlert> : null}

      <div className="flex flex-wrap gap-2 pt-1">
        <Button size="sm" variant="primary" disabled={saving} onClick={() => void handleSave()}>
          {saving ? "Saving…" : "Save"}
        </Button>
        {onCancel ? (
          <Button size="sm" variant="ghost" disabled={saving} onClick={onCancel}>
            Cancel
          </Button>
        ) : null}
      </div>
    </div>
  );
}
