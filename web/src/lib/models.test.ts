import { describe, expect, it } from "vitest";
import type { ModelOption } from "../api/types";
import {
  catalogCaption,
  defaultEffortLabel,
  defaultModelLabel,
  effortLabel,
  fallbackHarnessCatalog,
  filterModels,
  isLargeCatalog,
  modelLabel,
  openRouterCatalogCaption,
  resolveModelOption,
  savedEffortValue,
  validEffortLevels,
} from "./models";

const CLAUDE_MODELS: ModelOption[] = [
  {
    id: "opus",
    label: "Claude Opus 5.5",
    resolved_id: "claude-opus-5-5",
    effort_levels: ["low", "medium", "high", "xhigh", "max"],
    default_effort: null,
    effort_model_ids: {},
    is_default: true,
    secondary: false,
    source: "discovered",
  },
  {
    id: "claude-opus-4-6",
    label: "Claude Opus 4.6",
    effort_levels: ["low", "medium", "high", "max"],
    default_effort: null,
    effort_model_ids: {},
    is_default: false,
    secondary: true,
    source: "discovered",
  },
  {
    id: "claude-haiku-4-5-20251001",
    label: "Claude Haiku 4.5",
    effort_levels: [],
    default_effort: null,
    effort_model_ids: {},
    is_default: false,
    secondary: true,
    source: "discovered",
  },
];

const CURSOR_MODELS: ModelOption[] = [
  {
    id: "claude-opus-5-5",
    label: "Claude Opus 5.5 1M",
    effort_levels: ["low", "medium", "high", "xhigh", "max"],
    default_effort: "medium",
    effort_model_ids: {
      low: "claude-opus-5-5-low",
      medium: "claude-opus-5-5-medium",
      high: "claude-opus-5-5-high",
      xhigh: "claude-opus-5-5-xhigh",
      max: "claude-opus-5-5-max",
    },
    is_default: false,
    secondary: false,
    source: "discovered",
  },
];

describe("models helpers", () => {
  it("resolves human names from catalog id, resolved_id, effort_model_ids, legacy map, or raw id", () => {
    expect(modelLabel("", CLAUDE_MODELS)).toBe("Default (Claude Opus 5.5)");
    expect(modelLabel("opus", CLAUDE_MODELS)).toBe("Claude Opus 5.5");
    expect(modelLabel("claude-opus-5-5", CLAUDE_MODELS)).toBe("Claude Opus 5.5");
    expect(modelLabel("claude-opus-5-5-high", CURSOR_MODELS)).toBe("Claude Opus 5.5 1M");
    expect(resolveModelOption("claude-opus-5-5-high", CURSOR_MODELS)?.matchedEffort).toBe("high");
    expect(modelLabel("sonnet[1m]", CLAUDE_MODELS)).toBe("Claude Sonnet (1M context)");
    expect(modelLabel("opusplan", CLAUDE_MODELS)).toBe("Claude Opus (Plan) + Sonnet");
    expect(modelLabel("gpt-6.2-sol", [])).toBe("GPT-6.2 Sol");
    expect(modelLabel("my-custom-finetune", CLAUDE_MODELS)).toBe("my-custom-finetune");
  });

  it("formats effort labels and default effort labels", () => {
    expect(effortLabel("off")).toBe("Off");
    expect(effortLabel("minimal")).toBe("Minimal");
    expect(effortLabel("low")).toBe("Low");
    expect(effortLabel("medium")).toBe("Medium");
    expect(effortLabel("high")).toBe("High");
    expect(effortLabel("xhigh")).toBe("Extra high");
    expect(effortLabel("max")).toBe("Max");
    expect(effortLabel("ultra")).toBe("Ultra");
    expect(defaultEffortLabel(CURSOR_MODELS[0]!)).toBe("Default (Medium)");
    expect(defaultEffortLabel(CLAUDE_MODELS[0]!)).toBe("Default");
  });

  it("computes valid effort levels per model, default model, and custom Other model", () => {
    expect(validEffortLevels("", CLAUDE_MODELS)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    expect(validEffortLevels("claude-opus-4-6", CLAUDE_MODELS)).toEqual(["low", "medium", "high", "max"]);
    expect(validEffortLevels("claude-haiku-4-5-20251001", CLAUDE_MODELS)).toEqual([]);
    // Unknown custom model gets the harness union.
    expect(validEffortLevels("my-custom-model", CLAUDE_MODELS)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    expect(defaultModelLabel(fallbackHarnessCatalog("codex").models)).toBe("Default (GPT-6 Luna)");
  });

  it("reads Pi legacy thinking when effort is absent", () => {
    expect(savedEffortValue("pi", { thinking: "high" })).toBe("high");
    expect(savedEffortValue("pi", { effort: "medium", thinking: "high" })).toBe("medium");
    expect(savedEffortValue("claude_code", { thinking: "high" })).toBe("");
  });

  it("detects large catalogs and filters by label or id", () => {
    expect(isLargeCatalog(CLAUDE_MODELS)).toBe(false);
    const many: ModelOption[] = Array.from({ length: 15 }, (_, i) => ({
      id: `vendor/model-${i}`,
      label: `Vendor: Model ${i}`,
      effort_levels: [],
      default_effort: null,
      effort_model_ids: {},
      is_default: i === 0,
      secondary: false,
      source: "discovered",
    }));
    expect(isLargeCatalog(many)).toBe(true);
    expect(filterModels(many, "model 12").map((m) => m.id)).toEqual(["vendor/model-12"]);
  });

  it("formats catalog captions for discovered and fallback catalogs", () => {
    expect(
      catalogCaption(
        { source: "discovered", account_note: "Claude Max", fetched_at: 100_000 },
        100_000 + 2 * 3600 * 1000,
      ),
    ).toBe("From your Claude Max plan · Updated 2h ago");
    expect(
      catalogCaption({ source: "fallback", account_note: null, fetched_at: null }),
    ).toBe("Using built-in list — Refresh to check your account");
    expect(
      openRouterCatalogCaption({ source: "discovered", fetched_at: 100_000 }, 100_000 + 30_000),
    ).toBe("From OpenRouter · Updated just now");
  });
});
