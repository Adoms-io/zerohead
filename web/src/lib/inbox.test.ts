import { describe, expect, it } from "vitest";
import { cleanInboxText, inboxBodyPreview } from "./inbox";

const AGENT_ID = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
const TEAM_ID = "01a25e26-15df-73c0-8dac-3032b140c834";
const TASK_ID = "01a265a0-af07-72f1-bc17-20523ccb4713";

describe("cleanInboxText", () => {
  it("strips parenthetical UUIDs and resolves standalone known entity UUIDs", () => {
    const names = new Map<string, string>([
      [AGENT_ID, "Marketing Lead"],
      [TEAM_ID, "Zerohead Staff"],
      [TASK_ID, "#49"],
    ]);
    const raw = [
      `- **Agent:** Marketing Lead (\`${AGENT_ID}\`) in **Zerohead Staff** (\`${TEAM_ID}\`).`,
      `- **Task #49** (\`${TASK_ID}\`, parent \`#48\`) assigned to \`${AGENT_ID}\`.`,
      `- Keep URL: https://example.com/items/${AGENT_ID}`,
      "```json",
      `{"agent_id": "${AGENT_ID}"}`,
      "```",
    ].join("\n");

    expect(cleanInboxText(raw, names)).toBe(
      [
        "- **Agent:** Marketing Lead in **Zerohead Staff**.",
        "- **Task #49** (parent `#48`) assigned to Marketing Lead.",
        `- Keep URL: https://example.com/items/${AGENT_ID}`,
        "```json",
        `{"agent_id": "${AGENT_ID}"}`,
        "```",
      ].join("\n"),
    );
  });

  it("strips labeled parenthetical UUIDs even when not in the name map", () => {
    expect(cleanInboxText(`Done (team ${TEAM_ID}) and (id: \`${TASK_ID}\`).`)).toBe(
      "Done and.",
    );
  });
});

describe("inboxBodyPreview", () => {
  it("keeps short plain bodies expanded without truncation", () => {
    expect(inboxBodyPreview("Ready to publish.")).toEqual({
      preview: "Ready to publish.",
      truncated: false,
    });
  });

  it("collapses long reports and strips headings and raw diffs from the preview", () => {
    const longReport = [
      "**Updated Marketing Lead's mandate and assigned starter Task #49.**",
      "",
      "### 1. Mandate update",
      "- Expanded instructions.",
      "",
      "```diff",
      "diff --git a/README.md b/README.md",
      "+Antigravity",
    ].join("\n");

    const result = inboxBodyPreview(longReport);
    expect(result.truncated).toBe(true);
    expect(result.preview).toBe(
      "Updated Marketing Lead's mandate and assigned starter Task #49.",
    );
    expect(result.preview).not.toContain("diff --git");
    expect(result.preview).not.toContain("### 1.");
  });

  it("clips overly long lead paragraphs on a word boundary", () => {
    const longLead = "word ".repeat(80).trim();
    const result = inboxBodyPreview(longLead);
    expect(result.truncated).toBe(true);
    expect(result.preview.length).toBeLessThanOrEqual(221);
    expect(result.preview.endsWith("…")).toBe(true);
  });
});
