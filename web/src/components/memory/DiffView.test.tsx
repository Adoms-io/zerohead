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

  it("renders a clear fallback when diff is empty", () => {
    render(<DiffView diff="" />);
    expect(
      screen.getByText("No diff lines recorded for this change."),
    ).toBeInTheDocument();
  });
});
