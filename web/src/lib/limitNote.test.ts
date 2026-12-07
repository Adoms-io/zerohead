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

  it("says nothing for scripts and HTTP", () => {
    expect(limitNote("http")).toBeNull();
    expect(limitNote("process")).toBeNull();
  });
});
