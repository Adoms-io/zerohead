import { describe, expect, it } from "vitest";
import {
  OPENROUTER_SETTINGS_PATH,
  configForOpenRouter,
  hasOwnKey,
  modelSlug,
  needsInstallKey,
  slugProblem,
  usesOpenRouter,
} from "./openrouter";

describe("which agents use OpenRouter (the engine's rules, crates/engine/src/openrouter.rs)", () => {
  it("reads Pi's provider and model and OpenCode's model, and nothing else", () => {
    const cases: [Parameters<typeof modelSlug>[0], Record<string, unknown>, string | null][] = [
      ["pi", { provider: "openrouter", model: "a/b" }, "a/b"],
      ["pi", { provider: "openrouter" }, ""],
      ["pi", { model: "openrouter/a/b" }, "a/b"],
      ["pi", { provider: "openai", model: "openrouter/a/b" }, null],
      ["pi", { model: "a/b" }, null],
      ["opencode", { model: "openrouter/a/b" }, "a/b"],
      ["opencode", { model: "anthropic/x" }, null],
      ["opencode", {}, null],
      ["claude_code", { model: "openrouter/a/b" }, null],
      ["codex", { model: "openrouter/a/b" }, null],
    ];
    for (const [adapter, config, slug] of cases) {
      expect(modelSlug(adapter, config), `${adapter} ${JSON.stringify(config)}`).toBe(slug);
      expect(usesOpenRouter(adapter, config)).toBe(slug !== null);
    }
  });

  it("an agent's own key wins, and it is seen masked", () => {
    const mine = { model: "openrouter/a/b", env: { OPENROUTER_API_KEY: { set: true } } };
    expect(hasOwnKey(mine)).toBe(true);
    expect(needsInstallKey("opencode", mine)).toBe(false);
    expect(needsInstallKey("opencode", { model: "openrouter/a/b", env: { OTHER: { set: true } } })).toBe(true);
    expect(needsInstallKey("opencode", { model: "a/b" })).toBe(false);
  });

  it("checks a model name as the server does", () => {
    for (const good of ["anthropic/claude-sonnet-4-5", "openrouter/auto", "@preset/mine", "deepseek/deepseek-r1:free"]) {
      expect(slugProblem(good), good).toBeNull();
    }
    for (const bad of ["", "a b/c", "a/b\n", "-x/y", "noslash", "/b", "a/"]) {
      expect(slugProblem(bad), JSON.stringify(bad)).not.toBeNull();
    }
  });

  it("writes the settings each tool reads, and leaves the others as they were", () => {
    expect(configForOpenRouter("pi", " anthropic/x ", { thinking: "high" })).toEqual({
      thinking: "high",
      provider: "openrouter",
      model: "anthropic/x",
    });
    expect(configForOpenRouter("opencode", "anthropic/x", { agent: "build" })).toEqual({
      agent: "build",
      model: "openrouter/anthropic/x",
    });
    expect(OPENROUTER_SETTINGS_PATH).toBe("/settings/tools#openrouter");
  });
});
