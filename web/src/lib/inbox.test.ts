import { describe, expect, it } from "vitest";
import type { InboxItem } from "../api/types";
import {
  INBOX_KIND_LABEL,
  cleanInboxText,
  inboxBodyPreview,
  inboxSubtitle,
  inboxTargetLink,
  needsAnswer,
  partitionInbox,
} from "./inbox";

const AGENT_ID = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
const TEAM_ID = "01a25e26-15df-73c0-8dac-3032b140c834";
const TASK_ID = "01a265a0-af07-72f1-bc17-20523ccb4713";

describe("action_needed inbox helpers", () => {
  it("treats action_needed as Needs you with the Action needed label", () => {
    expect(needsAnswer("action_needed")).toBe(true);
    expect(needsAnswer("question")).toBe(true);
    expect(needsAnswer("note")).toBe(false);
    expect(INBOX_KIND_LABEL.action_needed).toBe("Action needed");
    expect(INBOX_KIND_LABEL.question).toBe("Question");

    const actionItem: InboxItem = {
      id: "act-1",
      kind: "action_needed",
      source: "system",
      title: "Start local Postgres",
      body: "Postgres is stopped on port 5432.",
      options: [],
      created_at: 1,
      updated_at: 2,
    };
    const readActionItem: InboxItem = {
      ...actionItem,
      id: "act-2",
      read_at: 3,
    };
    const noteItem: InboxItem = {
      ...actionItem,
      id: "note-1",
      kind: "note",
    };

    const { needsYou, toRead, earlier } = partitionInbox([actionItem, readActionItem, noteItem]);
    expect(needsYou.map((i) => i.id)).toEqual(["act-1", "act-2"]);
    expect(toRead.map((i) => i.id)).toEqual(["note-1"]);
    expect(earlier).toEqual([]);
  });

  it("treats spend_anomaly as To read with the Spend spike label", () => {
    expect(needsAnswer("spend_anomaly")).toBe(false);
    expect(INBOX_KIND_LABEL.spend_anomaly).toBe("Spend spike");

    const spikeItem: InboxItem = {
      id: "spend-1",
      kind: "spend_anomaly",
      source: "system",
      title: "Ada spent $10.00 today",
      body: "Ada usually spends about $0.10 a day and has spent $10.00 today.",
      options: [],
      created_at: 1,
      updated_at: 2,
    };
    const { needsYou, toRead, earlier } = partitionInbox([spikeItem]);
    expect(needsYou).toEqual([]);
    expect(toRead.map((i) => i.id)).toEqual(["spend-1"]);
    expect(earlier).toEqual([]);
    expect(inboxTargetLink(spikeItem)).toEqual({ to: "/budgets/costs", label: "Open spending" });
  });
});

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

  it("preserves Markdown link destinations, balanced-paren URLs, paths, external UUIDv4s, and CommonMark fences", () => {
    const externalV4 = "550e8400-e29b-41d4-a716-446655440000";
    const names = new Map<string, string>([
      [AGENT_ID, "[Authorize](https://phishing.example) *ops*"],
      [TEAM_ID, "Zerohead Staff"],
      [TASK_ID, "#49"],
    ]);

    // Markdown links with commas, balanced-paren URLs, and paths stay intact.
    const linksAndPaths = [
      `[View](https://example.com/runs/${TASK_ID}?fields=id,status)`,
      `https://en.wikipedia.org/wiki/Foo_(bar)/${TASK_ID}`,
      `worktrees/${TASK_ID}`,
      `teams/${TEAM_ID}/skills/deploy.md`,
    ].join(" ");
    expect(cleanInboxText(linksAndPaths, names, { escapeMarkdown: true })).toBe(linksAndPaths);

    // Unknown external UUIDv4 IDs in parentheses are preserved.
    expect(cleanInboxText(`Delete customer (${externalV4})`, names)).toBe(
      `Delete customer (${externalV4})`,
    );

    // Substituted entity names in Markdown body are escaped against link/syntax injection.
    expect(cleanInboxText(`Assign \`${AGENT_ID}\``, names, { escapeMarkdown: true })).toBe(
      "Assign \\[Authorize\\]\\(https\\://phishing.example\\) \\*ops\\*",
    );
    expect(cleanInboxText(`Assign \`${AGENT_ID}\``, names)).toBe(
      "Assign [Authorize](https://phishing.example) *ops*",
    );

    // CommonMark nested/mismatched fences and inline triple-backticks behave properly.
    const fenced = [
      "````markdown",
      "```json",
      `{"id": "${TEAM_ID}"}`,
      "~~~",
      "```",
      "````",
      `\`\`\`inline\`\`\` for \`${TEAM_ID}\``,
      `Lead (CEO (formerly), ${TEAM_ID})`,
      `- (${TEAM_ID}) failed`,
      `(${TEAM_ID}) started`,
    ].join("\n");
    expect(cleanInboxText(fenced, names, { escapeMarkdown: true })).toBe(
      [
        "````markdown",
        "```json",
        `{"id": "${TEAM_ID}"}`,
        "~~~",
        "```",
        "````",
        "```inline``` for Zerohead Staff",
        "Lead (CEO (formerly))",
        "- failed",
        "started",
      ].join("\n"),
    );

    // Empty-after-strip falls back to original when requested.
    expect(cleanInboxText(`(${TEAM_ID})`, names, { fallbackIfEmpty: true })).toBe(`(${TEAM_ID})`);
  });
});

describe("inboxBodyPreview", () => {
  it("keeps short plain bodies expanded and strips Markdown headings in previews", () => {
    expect(inboxBodyPreview("Ready to publish.")).toEqual({
      preview: "Ready to publish.",
      truncated: false,
    });
    expect(inboxBodyPreview("### Ready to deploy")).toEqual({
      preview: "Ready to deploy",
      truncated: true,
    });
  });

  it("keeps the actual question visible for needs-answer items with a heading or intro", () => {
    const decision = [
      "### Pricing decision",
      "",
      "We compared two launch tiers.",
      "",
      "Should we launch at $29 or $49?",
      "",
      "### Background",
      "- Competitor A charges $39.",
      "- Competitor B charges $59.",
    ].join("\n");

    const result = inboxBodyPreview(decision, { needsAnswer: true });
    expect(result.truncated).toBe(true);
    expect(result.preview).toContain("Pricing decision");
    expect(result.preview).toContain("Should we launch at $29 or $49?");
    expect(result.preview).not.toContain("Competitor A");
  });

  it("summarizes fence-only bodies cleanly instead of showing raw fence markers", () => {
    expect(inboxBodyPreview('```json\n{"ok":true}\n```')).toEqual({
      preview: "Code snippet",
      truncated: true,
    });
    expect(inboxBodyPreview("```diff\ndiff --git a/a b/a\n+x\n```")).toEqual({
      preview: "Diff",
      truncated: true,
    });
  });

  it("strips nested emphasis, strikethrough, images, and balanced-paren links without splitting emojis", () => {
    const body = [
      "***Urgent*** **check *now*** with _notes_, ~~old~~, ![Logo](https://ex.com/a_(1).png), and [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)).",
      "",
      "| Col | Val |",
      "| --- | --- |",
      "| a | b |",
    ].join("\n");

    const result = inboxBodyPreview(body);
    expect(result.truncated).toBe(true);
    expect(result.preview).toBe("Urgent check now with notes, old, Logo, and Rust.");

    // Surrogate-safe clipping around emojis.
    const emojis = "🚀 ".repeat(120).trim();
    const clipped = inboxBodyPreview(emojis);
    expect(clipped.truncated).toBe(true);
    expect(clipped.preview).not.toContain("\uFFFD");
    // No unpaired lone UTF-16 surrogates.
    expect(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(clipped.preview)).toBe(false);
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
    expect(result.preview.length).toBeLessThanOrEqual(121);
    expect(result.preview.endsWith("…")).toBe(true);
  });

  it("suppresses duplicate title bodies and strips leading title headings", () => {
    expect(
      inboxBodyPreview("**Check launch post.**", { title: "Check launch post" }),
    ).toEqual({
      preview: "",
      truncated: false,
    });

    const withHeading = [
      "### Pricing decision",
      "",
      "Should we launch at $29 or $49?",
      "",
      "### Background",
      "- Competitor A charges $39.",
    ].join("\n");
    const result = inboxBodyPreview(withHeading, {
      needsAnswer: true,
      title: "Pricing decision",
    });
    expect(result.truncated).toBe(true);
    expect(result.preview).toBe("Should we launch at $29 or $49?");
  });

  it("strips boilerplate prefixes and standalone label headings without corrupting hyphenated words", () => {
    expect(inboxBodyPreview("TL;DR: Fixed the auth race.")).toEqual({
      preview: "Fixed the auth race.",
      truncated: true,
    });
    expect(inboxBodyPreview("TL; DR: Fixed the auth race.")).toEqual({
      preview: "Fixed the auth race.",
      truncated: true,
    });
    expect(
      inboxBodyPreview("### Summary\n\n**Status:** Deployed v0.15.2 cleanly."),
    ).toEqual({
      preview: "Deployed v0.15.2 cleanly.",
      truncated: true,
    });
    for (const phrase of [
      "Note-taking app is ready.",
      "Status-check workflow passed.",
      "Result-driven plan approved.",
      "Update-only migration finished.",
    ]) {
      expect(inboxBodyPreview(phrase)).toEqual({
        preview: phrase,
        truncated: false,
      });
    }
  });

  it("handles 2-line needsAnswer dedup, title prefixes, short Markdown/links, abbreviations, and short openers", () => {
    expect(
      inboxBodyPreview("### Pricing decision\n\nShould we launch at $29 or $49?", {
        needsAnswer: true,
        title: "Pricing decision",
      }),
    ).toEqual({
      preview: "Should we launch at $29 or $49?",
      truncated: true,
    });

    expect(
      inboxBodyPreview("### Summary\n\nShould we launch at $29 or $49?", {
        needsAnswer: true,
      }),
    ).toEqual({
      preview: "Should we launch at $29 or $49?",
      truncated: true,
    });

    expect(
      inboxBodyPreview("### Pricing decision — Q4\n\nShould we launch at $29 or $49?", {
        needsAnswer: true,
        title: "Pricing decision",
      }),
    ).toEqual({
      preview: "Should we launch at $29 or $49?",
      truncated: true,
    });

    expect(
      inboxBodyPreview("Auth fix: Rolled out cleanly.\n\nLogs attached.", {
        title: "Auth fix",
      }),
    ).toEqual({
      preview: "Rolled out cleanly.",
      truncated: true,
    });

    expect(
      inboxBodyPreview("Check [PR #42](https://example.com/42) and **deploy** with qa\\_bot."),
    ).toEqual({
      preview: "Check PR #42 and deploy with qa_bot.",
      truncated: true,
    });

    expect(
      inboxBodyPreview(
        "Supports e.g. GitHub, i.e. PRs, vs. manual runs, etc. in CI. Full details are in the report below for your review over the weekend.",
      ),
    ).toEqual({
      preview: "Supports e.g. GitHub, i.e. PRs, vs. manual runs, etc. in CI.",
      truncated: true,
    });

    expect(
      inboxBodyPreview(
        "See https://example.com/v1.0/report. Check the metrics when you have a moment.",
      ),
    ).toEqual({
      preview: "See https://example.com/v1.0/report.",
      truncated: true,
    });

    expect(
      inboxBodyPreview("Hi! Quick update on launch. More details are attached below for review."),
    ).toEqual({
      preview: "Hi! Quick update on launch.",
      truncated: true,
    });
  });

  it("prefers the first crisp sentence with version/decimal guards and 120/180 char caps", () => {
    const twoSentences =
      "Authentication check passed. Full audit logs and timings are attached in the artifact below for review over the weekend.";
    expect(inboxBodyPreview(twoSentences)).toEqual({
      preview: "Authentication check passed.",
      truncated: true,
    });

    const versioned = "Released v0.15.2 for Linux and macOS. Smoke tests passed.";
    expect(inboxBodyPreview(versioned)).toEqual({
      preview: "Released v0.15.2 for Linux and macOS.",
      truncated: true,
    });

    const longNeeds = `${"decision ".repeat(30).trim()}.`;
    const needsResult = inboxBodyPreview(longNeeds, { needsAnswer: true });
    expect(needsResult.truncated).toBe(true);
    expect(needsResult.preview.length).toBeLessThanOrEqual(181);
    expect(needsResult.preview.endsWith("…")).toBe(true);

    expect(inboxBodyPreview("Context: DNS propagated cleanly.", { title: "DNS" })).toEqual({
      preview: "DNS propagated cleanly.",
      truncated: true,
    });
    expect(inboxBodyPreview("FYI — Cache warmed.", { title: "Cache" })).toEqual({
      preview: "Cache warmed.",
      truncated: true,
    });
    expect(inboxBodyPreview("Context-aware routing passed.")).toEqual({
      preview: "Context-aware routing passed.",
      truncated: false,
    });
  });

  it("formats Inbox subtitle concisely without implying every item is a question", () => {
    expect(inboxSubtitle(0, 0)).toBe("You are all caught up.");
    expect(inboxSubtitle(1, 0)).toBe("1 needs you.");
    expect(inboxSubtitle(2, 3)).toBe("2 need you, 3 to read.");
    expect(inboxSubtitle(0, 4)).toBe("4 to read.");
  });
});
