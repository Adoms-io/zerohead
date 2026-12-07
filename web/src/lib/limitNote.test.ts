import { describe, expect, it } from "vitest";
import { limitNote } from "./limitNote";

describe("limitNote", () => {
  it("names the limit that applies to each tool, as the budgets docs and the parsers say", () => {
    expect(limitNote("claude_code")).toBe(
      "Its price counts toward your budgets. Claude Code's five-hour and seven-day windows also apply.",
    );
    expect(limitNote("codex")).toBe(
      "Codex reports no price, so its usage never counts toward a dollar budget. A run that reports no usage is charged an estimate.",
    );
    expect(limitNote("cursor")).toBe(
      "Cursor reports no usage, so each run is charged an estimate against your budgets.",
    );
    expect(limitNote("pi")).toBe("Counts toward your budgets when Pi reports a price.");
    expect(limitNote("opencode")).toBe("Counts toward your budgets when OpenCode reports a price.");
  });

  it("says how a run on OpenRouter is counted (plan/15 §3)", () => {
    expect(limitNote("pi", { openrouter: true })).toBe(
      "Counts toward your budgets when Pi reports a price. Usage with no price stays unpriced (never $0), and a run with no usage report is charged an estimate.",
    );
    expect(limitNote("opencode", { openrouter: true })).toBe(
      "Counts toward your budgets when OpenCode reports a price. Usage with no price stays unpriced (never $0), and a run with no usage report is charged an estimate.",
    );
    expect(limitNote("claude_code", { openrouter: true })).toBe(limitNote("claude_code"));
  });

  it("says nothing for scripts and HTTP", () => {
    expect(limitNote("http")).toBeNull();
    expect(limitNote("process")).toBeNull();
  });
});
