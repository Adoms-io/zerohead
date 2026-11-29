import { Fragment } from "react";
import type { MemorySnippetPart } from "../../api/types";

/**
 * Renders structured search snippet parts returned by the server.
 * Never interprets HTML or strips characters from the page text.
 */
export function SearchSnippet({ parts }: { parts: MemorySnippetPart[] }) {
  return (
    <p className="text-sm leading-relaxed text-[var(--text-secondary)] break-words">
      {parts.map((part, idx) =>
        part.matched ? (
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
