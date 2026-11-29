import { Fragment } from "react";

interface SnippetPart {
  text: string;
  highlighted: boolean;
}

function extractQueryTerms(query: string | undefined): Set<string> | null {
  if (!query || !query.trim()) return null;
  const terms = query
    .toLowerCase()
    .split(/[^a-z0-9_]+/i)
    .filter(Boolean);
  return terms.length > 0 ? new Set(terms) : null;
}

/**
 * Splits an FTS5 search snippet (where matches are bracketed with `[` and `]`)
 * into plain text and highlighted segments without ever interpreting HTML.
 * When `query` is provided, literal Markdown brackets like `[alt text]` whose
 * contents do not match a query term are preserved as plain text.
 */
export function parseSearchSnippet(
  snippet: string,
  query?: string,
): SnippetPart[] {
  const queryTerms = extractQueryTerms(query);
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
    const isRealMatch =
      matchText.length > 0 &&
      (!queryTerms || queryTerms.has(matchText.toLowerCase()));
    if (isRealMatch) {
      parts.push({ text: matchText, highlighted: true });
    } else {
      parts.push({ text: snippet.slice(open, close + 1), highlighted: false });
    }
    cursor = close + 1;
  }

  return parts;
}

export function SearchSnippet({
  snippet,
  query,
}: {
  snippet: string;
  query?: string;
}) {
  const parts = parseSearchSnippet(snippet, query);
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
