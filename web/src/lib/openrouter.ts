import type { AdapterKind, JsonValue } from "../api/types";

/**
 * Agents that run on OpenRouter models through Pi or OpenCode (`plan/15`). There is no field
 * for it: an agent uses OpenRouter when its settings say so. The rules are the engine's
 * (`crates/engine/src/openrouter.rs`) and the terminal UI's (`crates/tui/src/openrouter.rs`).
 */

/** The variable Pi and OpenCode read the key from; an agent's own value wins. */
export const KEY_VAR = "OPENROUTER_API_KEY";
const PREFIX = "openrouter/";

/** Where the owner adds the key. */
export const OPENROUTER_SETTINGS_PATH = "/settings/tools#openrouter";

/** The tools that can run on OpenRouter. */
export const OPENROUTER_ADAPTERS: readonly AdapterKind[] = ["pi", "opencode"];

/** An agent's `adapter_config`: any JSON, an object when it is set. */
type Config = unknown;

function field(config: Config, key: string): unknown {
  return typeof config === "object" && config !== null && !Array.isArray(config)
    ? (config as Record<string, unknown>)[key]
    : undefined;
}

function text(config: Config, key: string): string | null {
  const value = field(config, key);
  return typeof value === "string" ? value : null;
}

/** The OpenRouter model the agent runs, as saved, or null when it does not use OpenRouter. */
export function modelSlug(adapter: AdapterKind, config: Config): string | null {
  const model = text(config, "model");
  if (adapter === "pi") {
    const provider = text(config, "provider");
    if (provider === "openrouter") return model ?? "";
    if (provider !== null) return null;
    return model?.startsWith(PREFIX) ? model.slice(PREFIX.length) : null;
  }
  if (adapter === "opencode") {
    return model?.startsWith(PREFIX) ? model.slice(PREFIX.length) : null;
  }
  return null;
}

export function usesOpenRouter(adapter: AdapterKind, config: Config): boolean {
  return modelSlug(adapter, config) !== null;
}

/** Whether the agent's own `env` names the key (the value comes masked, as `{set: true}`). */
export function hasOwnKey(config: Config): boolean {
  const env = field(config, "env");
  return typeof env === "object" && env !== null && KEY_VAR in env;
}

/** Whether a run of this agent needs the computer's OpenRouter key. */
export function needsInstallKey(adapter: AdapterKind, config: Config): boolean {
  return usesOpenRouter(adapter, config) && !hasOwnKey(config);
}

/** Why a model name is not one OpenRouter takes, or null when it is. */
export function slugProblem(slug: string): string | null {
  if (slug === "") return "Name a model, such as anthropic/claude-sonnet-4-5.";
  if (/[\s\p{Cc}]/u.test(slug)) return "A model name has no spaces.";
  if (slug.startsWith("-")) return "A model name cannot start with -.";
  const at = slug.indexOf("/");
  if (at <= 0 || at === slug.length - 1) {
    return "A model name looks like vendor/model, such as anthropic/claude-sonnet-4-5.";
  }
  return null;
}

/** The settings that run this tool on an OpenRouter model, over the ones it has. */
export function configForOpenRouter(
  adapter: AdapterKind,
  slug: string,
  base: { [key: string]: JsonValue } = {},
): { [key: string]: JsonValue } {
  const model = slug.trim();
  if (adapter === "pi") return { ...base, provider: "openrouter", model };
  return { ...base, model: `${PREFIX}${model}` };
}

/** "Pi · OpenRouter · anthropic/claude-sonnet-4-5". */
export function openRouterLine(label: string, slug: string): string {
  return [label, "OpenRouter", slug].filter(Boolean).join(" · ");
}
