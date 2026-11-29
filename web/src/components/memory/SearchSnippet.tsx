import { Fragment } from "react";

interface SnippetPart {
  text: string;
  highlighted: boolean;
}

/**
 * Splits an FTS5 search snippet (where matches are bracketed with `[` and `]`)
 * into plain text and highlighted segments without ever interpreting HTML.
 */
export function parseSearchSnippet(snippet: string): SnippetPart[] {
  const parts: SnippetPart[] = [];
  let cursor = 0;

  while (cursor < snippet.length) {
    const open = snippet.indexOf("[", cursor);
    if (open === -1) {
      parts.push({ text: snippet.slice(cursor), highlighted: false });
      break;
    }
    const close = snippet.indexOf("]", open + 1);
    if (close === -1) {
      parts.push({ text: snippet.slice(cursor), highlighted: false });
      break;
    }
    if (open > cursor) {
      parts.push({ text: snippet.slice(cursor, open), highlighted: false });
    }
    const matchText = snippet.slice(open + 1, close);
    if (matchText.length > 0) {
      parts.push({ text: matchText, highlighted: true });
    }
    cursor = close + 1;
  }

  return parts;
}

export function SearchSnippet({ snippet }: { snippet: string }) {
  const parts = parseSearchSnippet(snippet);
  return (
    <p className="text-sm leading-relaxed text-[var(--text-secondary)] break-words">
      {parts.map((part, idx) =>
        part.highlighted ? (
          <mark
            key={idx}
            className="rounded bg-[var(--accent-soft)] px-0.5 font-medium text-[var(--accent-text)]"
          >
            {part.text}
          </mark>
        ) : (
          <Fragment key={idx}>{part.text}</Fragment>
        ),
      )}
    </p>
  );
}
