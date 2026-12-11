import { describe, expect, it } from "vitest";
import { ANTIGRAVITY_API_LEVEL, hasAntigravity } from "../api/serverInfo";
import { ADAPTER_LABELS } from "./format";
import { HARNESS_ADAPTERS, isHarnessAdapter } from "./harness";
import { isSubscriptionAdapter } from "./fallback";
import { limitNote } from "./limitNote";
import { fallbackHarnessCatalog } from "./models";
import { KIND_SPECS, settingProblem } from "./agentSettings";
import { describeRun, stepText } from "./whatHappened";
import textEvents from "./fixtures/events/antigravity-text.json";
import toolEvents from "./fixtures/events/antigravity-tool.json";
import type { RunEvent, RunLogEntry } from "../api/types";

describe("Antigravity harness web integration", () => {
  it("gates cleanly at ANTIGRAVITY_API_LEVEL = 36", () => {
    expect(ANTIGRAVITY_API_LEVEL).toBe(36);
    expect(hasAntigravity({ version: "0.14.0", apiLevel: 35, minAppLevel: 1 })).toBe(false);
    expect(hasAntigravity({ version: "0.14.0", apiLevel: 36, minAppLevel: 1 })).toBe(true);
    expect(hasAntigravity(null)).toBe(false);
  });

  it("registers label, harness membership, subscription status, and limit note", () => {
    expect(ADAPTER_LABELS.antigravity).toBe("Antigravity");
    expect(HARNESS_ADAPTERS).toContain("antigravity");
    expect(isHarnessAdapter("antigravity")).toBe(true);
    expect(isSubscriptionAdapter("antigravity")).toBe(true);
    expect(limitNote("antigravity")).toContain("Google account quota");
  });

  it("provides curated fallback models and validates model names", () => {
    const catalog = fallbackHarnessCatalog("antigravity");
    expect(catalog.models.map((m) => m.id)).toContain("gemini-4-neon");
    expect(catalog.models[0]?.label).toBe("Gemini 4 Neon");
    const modelField = KIND_SPECS.antigravity.fields.find((f) => f.key === "model")!;
    expect(settingProblem("antigravity", modelField, "gemini-4-neon", {})).toBeNull();
    expect(settingProblem("antigravity", modelField, "-bad", {})).toBe(
      "A model name cannot start with - and is on one line.",
    );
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
