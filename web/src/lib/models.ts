import type {
  AdapterKind,
  EffortLevel,
  HarnessModels,
  ModelOption,
  OpenRouterModelsResult,
} from "../api/types";

/** Canonical ascending order of reasoning effort levels (`plan/30` §3.1). */
export const EFFORT_LEVELS: readonly EffortLevel[] = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
  "ultra",
];

/** Human-readable label for each `EffortLevel` (`plan/30` §4.2). */
export const EFFORT_LABELS: Record<EffortLevel, string> = {
  off: "Off",
  minimal: "Minimal",
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "Extra high",
  max: "Max",
  ultra: "Ultra",
};

export function effortLabel(level: string): string {
  return EFFORT_LABELS[level as EffortLevel] ?? level;
}

export function defaultEffortLabel(model: ModelOption | null): string {
  return model?.default_effort ? `Default (${effortLabel(model.default_effort)})` : "Default";
}

function fallbackModel(
  id: string,
  label: string,
  effort_levels: EffortLevel[],
  default_effort: EffortLevel | null,
  is_default: boolean,
  secondary = false,
): ModelOption {
  return {
    id,
    label,
    resolved_id: null,
    description: null,
    context_window: null,
    effort_levels,
    default_effort,
    effort_model_ids: {},
    is_default,
    secondary,
    subscription_note: null,
    source: "fallback",
  };
}

const CLAUDE_EFFORTS: EffortLevel[] = ["low", "medium", "high", "xhigh", "max"];
const CODEX_EFFORTS: EffortLevel[] = ["low", "medium", "high", "xhigh", "max"];
const OPENCODE_EFFORTS: EffortLevel[] = ["low", "medium", "high"];
const PI_EFFORTS: EffortLevel[] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const ANTIGRAVITY_EFFORTS: EffortLevel[] = ["low", "medium", "high", "xhigh"];
const OPENROUTER_EFFORTS: EffortLevel[] = ["low", "medium", "high"];

/**
 * Built-in curated proper-name fallback catalog per harness, matching
 * `crates/runner/src/models.rs::fallback_catalog`. Used when the computer is below
 * `MODEL_CATALOG_API_LEVEL` or before `harness.models` responds.
 */
export function fallbackHarnessCatalog(harness: AdapterKind): HarnessModels {
  let models: ModelOption[] = [];
  switch (harness) {
    case "claude_code":
      models = [
        fallbackModel("opus", "Claude Opus", CLAUDE_EFFORTS, null, true),
        fallbackModel("sonnet", "Claude Sonnet", CLAUDE_EFFORTS, null, false),
        fallbackModel("fable", "Claude Fable", CLAUDE_EFFORTS, null, false),
        fallbackModel("haiku", "Claude Haiku", [], null, false),
      ];
      break;
    case "codex":
      models = [
        fallbackModel("gpt-6-luna", "GPT-6 Luna", CODEX_EFFORTS, "medium", true),
        fallbackModel("gpt-5.6-luna", "GPT-5.6 Luna", CODEX_EFFORTS, "medium", false),
      ];
      break;
    case "cursor":
      models = [
        fallbackModel("auto", "Auto", [], null, true),
        fallbackModel("gpt-5", "GPT-5", [], null, false),
        fallbackModel("sonnet-4-thinking", "Claude Sonnet 4 Thinking", [], null, false),
      ];
      break;
    case "opencode":
      models = [
        fallbackModel("anthropic/claude-sonnet-4-5", "Anthropic: Claude Sonnet 4.5", OPENCODE_EFFORTS, null, true),
        fallbackModel("openai/gpt-5", "OpenAI: GPT-5", OPENCODE_EFFORTS, null, false),
      ];
      break;
    case "pi":
      models = [
        fallbackModel("anthropic/claude-sonnet-4-5", "Anthropic: Claude Sonnet 4.5", PI_EFFORTS, null, true),
        fallbackModel("openai/gpt-5", "OpenAI: GPT-5", PI_EFFORTS, null, false),
      ];
      break;
    case "antigravity":
      models = [
        fallbackModel("gemini-4-neon", "Gemini 4 Neon", ANTIGRAVITY_EFFORTS, "medium", true),
        fallbackModel("gemini-4-carbon", "Gemini 4 Carbon", ["low", "medium", "high"], "medium", false),
        fallbackModel("gemini-4-hydrogen", "Gemini 4 Hydrogen", ANTIGRAVITY_EFFORTS, "medium", false),
        fallbackModel("gemini-pro-orchestrator-neon", "Orchestrator (Neon)", [], null, false),
        fallbackModel("claude-opus-5-5", "Claude Opus 5.5", ["low", "medium", "high"], "medium", false),
        fallbackModel("claude-sonnet-5-5", "Claude Sonnet 5.5", ["low", "medium", "high"], "medium", false),
      ];
      break;
    case "http":
    case "process":
      models = [];
      break;
  }
  return {
    harness,
    source: "fallback",
    account_note: null,
    fetched_at: null,
    models,
    problem: null,
  };
}

/** Curated fallback list for OpenRouter, matching `fallback_openrouter_models` in Rust. */
export function fallbackOpenRouterCatalog(): OpenRouterModelsResult {
  return {
    source: "fallback",
    fetched_at: null,
    models: [
      fallbackModel("anthropic/claude-sonnet-4-5", "Anthropic: Claude Sonnet 4.5", OPENROUTER_EFFORTS, null, true),
      fallbackModel("anthropic/claude-opus-4-5", "Anthropic: Claude Opus 4.5", OPENROUTER_EFFORTS, null, false),
      fallbackModel("openai/gpt-5", "OpenAI: GPT-5", OPENROUTER_EFFORTS, null, false),
      fallbackModel("google/gemini-2.5-pro", "Google: Gemini 2.5 Pro", OPENROUTER_EFFORTS, null, false),
    ],
    problem: null,
  };
}

/**
 * Curated alias-to-label map for legacy model strings saved before discovery existed
 * (`plan/30` §4.3, matching `legacy_model_label` in `crates/runner/src/models.rs`).
 */
const LEGACY_LABELS: Readonly<Record<string, string>> = {
  // Claude Code
  opus: "Claude Opus",
  sonnet: "Claude Sonnet",
  haiku: "Claude Haiku",
  fable: "Claude Fable",
  "sonnet[1m]": "Claude Sonnet (1M context)",
  "opus[1m]": "Claude Opus (1M context)",
  opusplan: "Claude Opus (Plan) + Sonnet",
  // Codex
  "gpt-6.2-sol": "GPT-6.2 Sol",
  "gpt-6.2-astra": "GPT-6.2 Astra",
  "gpt-6.1-sol": "GPT-6.1 Sol",
  "gpt-6.1-terra": "GPT-6.1 Terra",
  "gpt-6-astra": "GPT-6 Astra",
  "gpt-6-luna": "GPT-6 Luna",
  "gpt-5.6-luna": "GPT-5.6 Luna",
  // Cursor
  auto: "Auto",
  "gpt-5": "GPT-5",
  "sonnet-4-thinking": "Claude Sonnet 4 Thinking",
  // Antigravity
  "gemini-4-neon": "Gemini 4 Neon",
  "gemini-4-carbon": "Gemini 4 Carbon",
  "gemini-4-hydrogen": "Gemini 4 Hydrogen",
  "gemini-pro-orchestrator-neon": "Orchestrator (Neon)",
  "gemini-pro-orchestrator": "Orchestrator (Carbon)",
  "gemini-pro-orchestrator-argon": "Orchestrator (Argon)",
  "claude-opus-5-5": "Claude Opus 5.5",
  "claude-sonnet-5-5": "Claude Sonnet 5.5",
  // OpenCode / Pi / OpenRouter common IDs
  "anthropic/claude-sonnet-4-5": "Anthropic: Claude Sonnet 4.5",
  "anthropic/claude-sonnet-5-5": "Anthropic: Claude Sonnet 5.5",
  "anthropic/claude-opus-4-5": "Anthropic: Claude Opus 4.5",
  "openai/gpt-5": "OpenAI: GPT-5",
  "google/gemini-2.5-pro": "Google: Gemini 2.5 Pro",
};

export function legacyModelLabel(id: string): string | null {
  return LEGACY_LABELS[id] ?? null;
}

export interface ResolvedModelMatch {
  option: ModelOption;
  /** Set when `id` matched an entry in `option.effort_model_ids` (e.g. Cursor variant ID). */
  matchedEffort: EffortLevel | null;
}

/**
 * Finds the `ModelOption` matching a saved `model` ID:
 * 1. Exact `option.id`
 * 2. `option.resolved_id` or a value in `option.effort_model_ids`
 */
export function resolveModelOption(
  id: string,
  models: readonly ModelOption[],
): ResolvedModelMatch | null {
  if (!id) return null;
  const exact = models.find((m) => m.id === id);
  if (exact) return { option: exact, matchedEffort: null };

  for (const m of models) {
    if (m.resolved_id && m.resolved_id === id) {
      return { option: m, matchedEffort: null };
    }
    if (m.effort_model_ids) {
      for (const [level, variantId] of Object.entries(m.effort_model_ids)) {
        if (variantId === id) {
          return { option: m, matchedEffort: level as EffortLevel };
        }
      }
    }
  }
  return null;
}

/**
 * Resolves a human-readable label for any saved `model` string (`plan/30` §4.3):
 * 1. Catalog `id`
 * 2. Catalog `resolved_id` or `effort_model_ids` reverse lookup
 * 3. Built-in curated alias-to-label map
 * 4. Raw ID as-is
 */
export function modelLabel(id: string, models: readonly ModelOption[]): string {
  if (!id) return defaultModelLabel(models);
  const match = resolveModelOption(id, models);
  if (match) return match.option.label;
  return legacyModelLabel(id) ?? id;
}

/** Label for the blank/`Default` model option, including the resolved default model when known. */
export function defaultModelLabel(models: readonly ModelOption[]): string {
  const def = models.find((m) => m.is_default);
  return def ? `Default (${def.label})` : "Default";
}

/** Union of all effort levels supported by any model in `models`, in canonical order. */
export function unionEffortLevels(models: readonly ModelOption[]): EffortLevel[] {
  const set = new Set<EffortLevel>();
  for (const m of models) {
    for (const level of m.effort_levels ?? []) {
      set.add(level);
    }
  }
  return EFFORT_LEVELS.filter((level) => set.has(level));
}

/**
 * Valid effort levels for `modelId` (or the harness's `is_default` model when `modelId === ""`).
 * For a custom `"Other model…"` ID not in `models`, returns the harness's union of effort levels.
 */
export function validEffortLevels(
  modelId: string,
  models: readonly ModelOption[],
): EffortLevel[] {
  if (models.length === 0) return [];
  if (!modelId) {
    const def = models.find((m) => m.is_default);
    return def ? [...(def.effort_levels ?? [])] : unionEffortLevels(models);
  }
  const match = resolveModelOption(modelId, models);
  if (match) return [...(match.option.effort_levels ?? [])];
  return unionEffortLevels(models);
}

/** The `ModelOption` whose `default_effort` applies when `modelId` is selected. */
export function effectiveModelOption(
  modelId: string,
  models: readonly ModelOption[],
): ModelOption | null {
  if (!modelId) return models.find((m) => m.is_default) ?? null;
  return resolveModelOption(modelId, models)?.option ?? null;
}

/**
 * Reads the saved effort level from `adapter_config`, falling back to Pi's legacy `thinking`
 * key when `effort` is absent.
 */
export function savedEffortValue(
  adapter: AdapterKind,
  config: Record<string, unknown>,
): string {
  if (typeof config.effort === "string" && config.effort !== "") return config.effort;
  if (adapter === "pi" && typeof config.thinking === "string" && config.thinking !== "") {
    return config.thinking;
  }
  return "";
}

/** Whether a catalog is large enough to warrant a searchable combobox instead of a plain menu. */
export function isLargeCatalog(models: readonly ModelOption[]): boolean {
  const primaryCount = models.filter((m) => !m.secondary).length;
  return primaryCount > 12 || models.length > 20;
}

/** Filters models client-side by human label, ID, or description. */
export function filterModels(models: readonly ModelOption[], query: string): ModelOption[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...models];
  const terms = q.split(/\s+/).filter(Boolean);
  return models.filter((m) => {
    const haystack = `${m.label} ${m.id} ${m.resolved_id ?? ""} ${m.description ?? ""}`.toLowerCase();
    return terms.every((term) => haystack.includes(term));
  });
}

/** Quiet caption under a harness model picker (`plan/30` §4.1). */
export function catalogCaption(
  catalog: Pick<HarnessModels, "source" | "account_note" | "fetched_at">,
  nowMs = Date.now(),
): string {
  if (catalog.source === "discovered") {
    const who = catalog.account_note
      ? `From your ${catalog.account_note} plan`
      : "From your account";
    const when = catalog.fetched_at ? ` · Updated ${formatRelativeTime(catalog.fetched_at, nowMs)}` : "";
    return `${who}${when}`;
  }
  return "Using built-in list — Refresh to check your account";
}

/** Quiet caption under the OpenRouter model picker. */
export function openRouterCatalogCaption(
  catalog: Pick<OpenRouterModelsResult, "source" | "fetched_at">,
  nowMs = Date.now(),
): string {
  if (catalog.source === "discovered") {
    const when = catalog.fetched_at ? ` · Updated ${formatRelativeTime(catalog.fetched_at, nowMs)}` : "";
    return `From OpenRouter${when}`;
  }
  return "Using built-in list — Refresh to check OpenRouter";
}

function formatRelativeTime(timestampMs: number, nowMs: number): string {
  const diffSec = Math.max(0, Math.floor((nowMs - timestampMs) / 1000));
  if (diffSec < 60) return "just now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m ago`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr}h ago`;
  const diffDay = Math.floor(diffHr / 24);
  return `${diffDay}d ago`;
}
