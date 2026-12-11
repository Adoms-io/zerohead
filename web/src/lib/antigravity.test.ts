import { describe, expect, it } from "vitest";
import { ANTIGRAVITY_API_LEVEL, hasAntigravity } from "../api/serverInfo";
import { ADAPTER_LABELS } from "./format";
import { HARNESS_ADAPTERS, isHarnessAdapter } from "./harness";
import { isSubscriptionAdapter } from "./fallback";
import { limitNote } from "./limitNote";
import { fallbackHarnessCatalog, legacyModelLabel } from "./models";
import { KIND_SPECS, settingProblem } from "./agentSettings";
import { describeRun, stepText } from "./whatHappened";
import textEvents from "./fixtures/events/antigravity-text.json";
import toolEvents from "./fixtures/events/antigravity-tool.json";
import type { RunEvent, RunLogEntry } from "../api/types";

describe("Antigravity harness web integration", () => {
  it("gates cleanly at ANTIGRAVITY_API_LEVEL = 37", () => {
    expect(ANTIGRAVITY_API_LEVEL).toBe(37);
    expect(hasAntigravity({ version: "0.14.0", apiLevel: 36, minAppLevel: 1 })).toBe(false);
    expect(hasAntigravity({ version: "0.14.0", apiLevel: 37, minAppLevel: 1 })).toBe(true);
    expect(hasAntigravity(null)).toBe(false);
  });

  it("registers label, harness membership, subscription status, and limit note", () => {
    expect(ADAPTER_LABELS.antigravity).toBe("Antigravity");
    expect(HARNESS_ADAPTERS).toContain("antigravity");
    expect(isHarnessAdapter("antigravity")).toBe(true);
    expect(isSubscriptionAdapter("antigravity")).toBe(true);
    expect(limitNote("antigravity")).toContain("Google account quota");
  });

  it("provides curated fallback models, valid efforts, and validates model names", () => {
    const catalog = fallbackHarnessCatalog("antigravity");
    expect(catalog.models.map((m) => m.id)).toContain("gemini-4-neon");
    expect(catalog.models[0]?.label).toBe("Gemini 4 Neon");
    expect(catalog.models.find((m) => m.id === "gemini-4-neon")?.effort_levels).toEqual([
      "low",
      "medium",
      "high",
      "xhigh",
    ]);
    expect(catalog.models.find((m) => m.id === "gemini-4-carbon")?.effort_levels).toEqual([
      "low",
      "medium",
      "high",
    ]);
    expect(catalog.models.find((m) => m.id === "gemini-4-hydrogen")?.effort_levels).toEqual([
      "low",
      "medium",
      "high",
      "xhigh",
    ]);
    expect(legacyModelLabel("claude-opus-5-5")).toBe("Claude Opus 5.5");
    expect(legacyModelLabel("claude-sonnet-5-5")).toBe("Claude Sonnet 5.5");
    const effortField = KIND_SPECS.antigravity.fields.find((f) => f.key === "effort");
    expect(effortField && "options" in effortField ? effortField.options : []).toEqual([
      "off",
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]);
    const modelField = KIND_SPECS.antigravity.fields.find((f) => f.key === "model")!;
    expect(settingProblem("antigravity", modelField, "gemini-4-neon", {})).toBeNull();
    expect(settingProblem("antigravity", modelField, "-bad", {})).toBe(
      "A model name cannot start with - and is on one line.",
    );
  });

  it("merges streaming Antigravity text_delta chunks without extra spaces", () => {
    const chunkEntries: RunLogEntry[] = [
      { seq: 1, at: 1000, event: { type: "text", text: "Hello, " } },
      { seq: 2, at: 1100, event: { type: "text", text: "world!" } },
    ];
    const run = describeRun(chunkEntries, { adapter: "antigravity" });
    expect(run.steps.map(stepText)).toEqual(["Hello, world!"]);
  });

  it("turns captured Antigravity tool and text fixtures into plain sentences", () => {
    const textEntries: RunLogEntry[] = (textEvents as RunEvent[]).map((event, i) => ({
      seq: i + 1,
      at: 1000 + i * 100,
      event,
    }));
    const textSteps = describeRun(textEntries, { adapter: "antigravity" });
    expect(textSteps.steps.map(stepText).join(" ")).toContain("I checked the repository");

    const toolEntries: RunLogEntry[] = (toolEvents as RunEvent[]).map((event, i) => ({
      seq: i + 1,
      at: 1000 + i * 100,
      event,
    }));
    const toolSteps = describeRun(toolEntries, { adapter: "antigravity" });
    const joined = toolSteps.steps.map(stepText).join(" ");
    expect(joined).toBe("Read src/lib.rs. Ran the tests. All tests pass.");
  });
});
