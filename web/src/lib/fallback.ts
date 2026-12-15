import type {
  AdapterCooldown,
  AdapterKind,
  Agent,
  FallbackMode,
  FallbackReason,
  FallbackTarget,
  Run,
} from "../api/types";
import { ADAPTER_LABELS } from "./format";

export const MAX_FALLBACK_CHAIN = 5;

export const HARNESS_ADAPTERS: readonly AdapterKind[] = [
  "claude_code",
  "codex",
  "opencode",
  "cursor",
  "pi",
  "antigravity",
];

export function isHarnessAdapter(adapter: AdapterKind): boolean {
  return HARNESS_ADAPTERS.includes(adapter);
}

export function isSubscriptionAdapter(adapter: AdapterKind): boolean {
  return (
    adapter === "claude_code" ||
    adapter === "codex" ||
    adapter === "cursor" ||
    adapter === "antigravity"
  );
}

/** Whether a fallback target routes through OpenRouter (metered per-token API billing). */
export function isPaidFallbackTarget(target: FallbackTarget): boolean {
  const model = target.model?.trim() ?? "";
  if (target.adapter === "pi") {
    return target.provider === "openrouter" || model.startsWith("openrouter/");
  }
  if (target.adapter === "opencode") {
    return model.startsWith("openrouter/");
  }
  return false;
}

export function fallbackTargetLabel(target: FallbackTarget): string {
  const model = target.model?.trim();
  const effort = target.effort?.trim();
  if (isPaidFallbackTarget(target)) {
    const slug = model?.replace(/^openrouter\//, "") || "default";
    const suffix = effort ? ` · ${effort}` : "";
    return `OpenRouter (${slug}${suffix})`;
  }
  const base = ADAPTER_LABELS[target.adapter] ?? target.adapter;
  if (!model && !effort) return base;
  const parts = [model, effort].filter(Boolean).join(" · ");
  return `${base} (${parts})`;
}

export function effectiveFallbackChain(
  agent: Pick<Agent, "fallback_chain" | "fallback_mode">,
  companyDefault: readonly FallbackTarget[],
): FallbackTarget[] {
  const mode: FallbackMode = agent.fallback_mode ?? "inherit";
  if (mode === "off") return [];
  if (mode === "custom") return [...(agent.fallback_chain ?? [])];
  if (agent.fallback_chain && agent.fallback_chain.length > 0) {
    return [...agent.fallback_chain];
  }
  return [...companyDefault];
}

export function summarizeAgentFallback(
  agent: Pick<Agent, "fallback_chain" | "fallback_mode">,
  companyDefault: readonly FallbackTarget[],
): string {
  const mode: FallbackMode = agent.fallback_mode ?? "inherit";
  if (mode === "off") return "Off";
  const own = agent.fallback_chain ?? [];
  if (mode === "custom" || own.length > 0) {
    if (own.length === 0) return "None";
    return own.map(fallbackTargetLabel).join(" → ");
  }
  if (companyDefault.length === 0) return "Follows company default (none)";
  return `Follows company default (${companyDefault.map(fallbackTargetLabel).join(" → ")})`;
}

export function formatCooldownReason(reason: FallbackReason): string {
  switch (reason) {
    case "auth_expired":
      return "Signed out";
    case "quota_overloaded":
      return "Rate-limited";
    case "usage_window":
      return "Usage window full";
  }
}

/**
 * Plain-language sentence shown at the top of a fallback run's "What happened" and Run detail
 * (`plan/32` §6). Returns `null` for primary runs. A run whose model source is known is a fallback
 * only when the source says `fallback` (`plan/49`); with no source (an older computer) the
 * `fallback_reason` still decides.
 */
export function formatFallbackRunSentence(
  run: Pick<
    Run,
    "effective_adapter" | "effective_model" | "effective_effort" | "fallback_reason" | "model_source"
  >,
  primaryAdapter?: AdapterKind | null,
): string | null {
  if (run.model_source && run.model_source !== "fallback") return null;
  if (!run.effective_adapter || !run.fallback_reason) return null;
  const effTarget: FallbackTarget = {
    adapter: run.effective_adapter,
    model: run.effective_model ?? undefined,
    effort: run.effective_effort ?? undefined,
  };
  const effectiveLabel = fallbackTargetLabel(effTarget);
  const primaryLabel = primaryAdapter
    ? (ADAPTER_LABELS[primaryAdapter] ?? primaryAdapter)
    : "its primary tool";
  switch (run.fallback_reason) {
    case "usage_window":
      return `Ran on ${effectiveLabel} instead of ${primaryLabel} because ${primaryLabel}'s usage window was full.`;
    case "auth_expired":
      return `Ran on ${effectiveLabel} instead of ${primaryLabel} because ${primaryLabel} was signed out.`;
    case "quota_overloaded":
      return `Ran on ${effectiveLabel} instead of ${primaryLabel} because ${primaryLabel} was rate-limited.`;
  }
}

/**
 * Plain-language sentence for a run that ran a task's model or effort override (`plan/49`, API
 * level 49). Returns `null` for runs that did not come from a task override, or when nothing ran
 * differently from the agent.
 */
export function formatTaskOverrideRunSentence(
  run: Pick<
    Run,
    "effective_adapter" | "effective_model" | "effective_effort" | "model_source"
  >,
  primaryAdapter?: AdapterKind | null,
): string | null {
  if (run.model_source !== "task_override") return null;
  const target: FallbackTarget = {
    adapter: run.effective_adapter ?? primaryAdapter ?? "claude_code",
    model: run.effective_model ?? undefined,
    effort: run.effective_effort ?? undefined,
  };
  const label = fallbackTargetLabel(target);
  const primaryLabel = primaryAdapter
    ? (ADAPTER_LABELS[primaryAdapter] ?? primaryAdapter)
    : "its primary tool";
  return `Ran on ${label} from the task's override instead of ${primaryLabel}.`;
}

/** Finds an active cooldown covering `adapter` (optionally matching `model`). */
export function activeCooldownFor(
  cooldowns: readonly AdapterCooldown[],
  adapter: AdapterKind,
  model?: string | null,
  now = Date.now(),
): AdapterCooldown | null {
  const mk = (model ?? "").trim().toLowerCase();
  const matching = cooldowns.filter(
    (c) =>
      c.adapter === adapter &&
      c.until_at > now &&
      (c.model_key === "" || c.model_key === mk),
  );
  if (matching.length === 0) return null;
  return matching.reduce((a, b) => (b.until_at > a.until_at ? b : a));
}
