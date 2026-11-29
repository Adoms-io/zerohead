type DiffLineKind = "add" | "remove" | "hunk" | "meta" | "context";

export interface ParsedDiffLine {
  kind: DiffLineKind;
  text: string;
}

export function parseUnifiedDiff(diff: string): ParsedDiffLine[] {
  if (!diff) return [];
  const rawLines = diff.replace(/\r\n/g, "\n").split("\n");
  // Drop a single trailing empty element produced by a final newline
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") {
    rawLines.pop();
  }
  let inHunk = false;
  return rawLines.map((line): ParsedDiffLine => {
    if (line.startsWith("diff --git ")) {
      inHunk = false;
      return { kind: "meta", text: line };
    }
    if (line.startsWith("@@")) {
      inHunk = true;
      return { kind: "hunk", text: line };
    }
    if (!inHunk) {
      if (
        line.startsWith("index ") ||
        line.startsWith("--- ") ||
        line.startsWith("+++ ") ||
        line.startsWith("new file mode ") ||
        line.startsWith("deleted file mode ") ||
        line.startsWith("old mode ") ||
        line.startsWith("new mode ") ||
        line.startsWith("similarity index ") ||
        line.startsWith("rename from ") ||
        line.startsWith("rename to ")
      ) {
        return { kind: "meta", text: line };
      }
    }
    if (line.startsWith("+")) {
      return { kind: "add", text: line };
    }
    if (line.startsWith("-")) {
      return { kind: "remove", text: line };
    }
    return { kind: "context", text: line };
  });
}

const lineClasses: Record<DiffLineKind, string> = {
  add: "bg-[var(--success-soft)] text-[var(--success)]",
  remove: "bg-[var(--danger-soft)] text-[var(--danger)]",
  hunk: "bg-[var(--accent-soft)] text-[var(--accent-text)] font-medium",
  meta: "bg-[var(--surface-subtle)] text-[var(--text-muted)]",
  context: "text-[var(--text-secondary)]",
};

export function DiffView({ diff }: { diff: string }) {
  const lines = parseUnifiedDiff(diff);

  if (lines.length === 0) {
    return (
      <p className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-4 text-center text-xs text-[var(--text-muted)]">
        No diff lines recorded for this change.
      </p>
    );
  }

  return (
    <div
      role="region"
      aria-label="Change diff"
      className="overflow-x-auto rounded-lg border border-[var(--border)] bg-[var(--surface)]"
    >
      <div className="min-w-full font-mono text-xs leading-5">
        {lines.map((line, index) => (
          <div
            key={index}
            data-diff-kind={line.kind}
            className={`px-3 py-0.5 whitespace-pre ${lineClasses[line.kind]}`}
          >
            {line.text || " "}
          </div>
        ))}
      </div>
    </div>
  );
}
