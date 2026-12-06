import { describe, expect, it } from "vitest";
import type { MemoryPageInfo } from "../api/types";
import { changeToPageWords, crumbPath, memorySentence, pagesByRecency, withoutTitleHeading } from "./memory";

describe("memorySentence", () => {
  it("puts a page that waits for review first, the count underlined", () => {
    expect(memorySentence(12, 1)).toEqual({
      before: "",
      underlined: "One page waits",
      after: " for your review.",
      sub: "Twelve pages in memory besides. Agents cannot read what waits until you approve it.",
    });
    expect(memorySentence(0, 3)).toMatchObject({
      underlined: "Three pages wait",
      sub: "Agents cannot read it until you approve it.",
    });
  });

  it("says how many pages there are, in words up to twelve", () => {
    expect(memorySentence(12, 0)).toMatchObject({ before: "Twelve pages in memory.", sub: "Your agents read them before they work." });
    expect(memorySentence(1, 0).before).toBe("One page in memory.");
    expect(memorySentence(13, 0).before).toBe("13 pages in memory.");
  });

  it("says memory is empty, and what to do", () => {
    expect(memorySentence(0, 0)).toMatchObject({
      before: "Memory is empty.",
      sub: "Write a page, or let an agent write one as it works.",
    });
  });
});

describe("pagesByRecency", () => {
  const page = (path: string, changed_at?: number): MemoryPageInfo => ({ path, title: path, changed_at: changed_at ?? null });
  it("puts the newest change first and a page with no change last", () => {
    expect(pagesByRecency([page("b.md", 1), page("c.md"), page("a.md", 5), page("a2.md", 5)]).map((p) => p.path)).toEqual([
      "a.md",
      "a2.md",
      "b.md",
      "c.md",
    ]);
  });
});

describe("one page's history in words", () => {
  const change = (...paths: [string, "added" | "modified" | "deleted"][]) => ({
    paths: paths.map(([path, action]) => ({ path, action })),
  });
  it("says what a change did to this page", () => {
    expect(changeToPageWords(change(["a.md", "added"]), "a.md")).toBe("wrote the page");
    expect(changeToPageWords(change(["a.md", "modified"]), "a.md")).toBe("changed the page");
    expect(changeToPageWords(change(["a.md", "deleted"]), "a.md")).toBe("deleted the page");
  });
  it("says when a change touched other pages too", () => {
    expect(changeToPageWords(change(["a.md", "added"], ["b.md", "added"]), "a.md")).toBe("wrote the page, and 1 other page");
    expect(changeToPageWords(change(["a.md", "modified"], ["b.md", "added"], ["c.md", "added"]), "a.md")).toBe(
      "changed the page, and 2 other pages",
    );
  });
  it("shows the crumb with spaces around the slashes", () => {
    expect(crumbPath("support/refund-policy.md")).toBe("support / refund-policy.md");
  });
});

describe("withoutTitleHeading", () => {
  it("drops the first heading when it is the title", () => {
    expect(withoutTitleHeading("# Refund policy\n\nWithin 30 days.\n", "Refund policy")).toBe("Within 30 days.\n");
    expect(withoutTitleHeading("\n# Refund policy\r\nText", "Refund policy")).toBe("Text");
  });
  it("keeps any other text", () => {
    expect(withoutTitleHeading("# Other\n\nText", "Refund policy")).toBe("# Other\n\nText");
    expect(withoutTitleHeading("Text\n\n# Refund policy", "Refund policy")).toBe("Text\n\n# Refund policy");
    expect(withoutTitleHeading("## Refund policy\n", "Refund policy")).toBe("## Refund policy\n");
    expect(withoutTitleHeading("# Refund policy", undefined)).toBe("# Refund policy");
  });
});
