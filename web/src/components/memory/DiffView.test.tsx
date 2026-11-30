import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { DiffView, parseUnifiedDiff } from "./DiffView";

describe("DiffView", () => {
  it("classifies added, removed, hunk, meta and context lines while keeping + and - markers", () => {
    const rawDiff = [
      "diff --git a/decisions/db.md b/decisions/db.md",
      "index 1111111..2222222 100644",
      "--- a/decisions/db.md",
      "+++ b/decisions/db.md",
      "@@ -1,3 +1,3 @@",
      " # Database",
      "-Use Postgres",
      "+Use SQLite <script>alert(1)</script>",
      "",
    ].join("\n");

    const parsed = parseUnifiedDiff(rawDiff);
    expect(parsed.map((line) => line.kind)).toEqual([
      "meta",
      "meta",
      "meta",
      "meta",
      "hunk",
      "context",
      "remove",
      "add",
    ]);

    const { container } = render(<DiffView diff={rawDiff} />);

    // Never renders HTML from untrusted diff content
    expect(container.querySelector("script")).toBeNull();

    const added = container.querySelector('[data-diff-kind="add"]');
    const removed = container.querySelector('[data-diff-kind="remove"]');
    expect(added?.textContent).toBe("+Use SQLite <script>alert(1)</script>");
    expect(removed?.textContent).toBe("-Use Postgres");
  });

  it("treats +++ and --- lines inside a hunk as add/remove rather than file metadata", () => {
    const rawDiff = [
      "diff --git a/knowledge/notes.md b/knowledge/notes.md",
      "--- a/knowledge/notes.md",
      "+++ b/knowledge/notes.md",
      "@@ -1,2 +1,2 @@",
      "--- old divider",
      "+++ added heading",
      "diff --git a/knowledge/other.md b/knowledge/other.md",
      "--- a/knowledge/other.md",
      "+++ b/knowledge/other.md",
      "@@ -1 +1 @@",
      "-before",
      "+after",
    ].join("\n");

    const parsed = parseUnifiedDiff(rawDiff);
    expect(parsed.map((line) => [line.kind, line.text])).toEqual([
      ["meta", "diff --git a/knowledge/notes.md b/knowledge/notes.md"],
      ["meta", "--- a/knowledge/notes.md"],
      ["meta", "+++ b/knowledge/notes.md"],
      ["hunk", "@@ -1,2 +1,2 @@"],
      ["remove", "--- old divider"],
      ["add", "+++ added heading"],
      ["meta", "diff --git a/knowledge/other.md b/knowledge/other.md"],
      ["meta", "--- a/knowledge/other.md"],
      ["meta", "+++ b/knowledge/other.md"],
      ["hunk", "@@ -1 +1 @@"],
      ["remove", "-before"],
      ["add", "+after"],
    ]);
  });

  it("renders a clear fallback when diff is empty", () => {
    render(<DiffView diff="" />);
    expect(
      screen.getByText("No diff lines recorded for this change."),
    ).toBeInTheDocument();
  });
});
