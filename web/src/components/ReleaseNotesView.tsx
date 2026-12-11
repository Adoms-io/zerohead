import type { ReleaseNoteEntry } from "../api/types";
import { formatReleaseNotesMarkdown } from "../lib/updates";
import { SafeMarkdown } from "./memory/SafeMarkdown";

/**
 * Renders verified release notes safely through `SafeMarkdown` (no raw HTML, sanitized links, no
 * external image fetches). Plain text only; never amber (`plan/37` §3, §4).
 */
export function ReleaseNotesView({
  entries,
  className = "",
}: {
  entries: ReleaseNoteEntry[];
  className?: string;
}) {
  if (entries.length === 0) return null;
  return <SafeMarkdown content={formatReleaseNotesMarkdown(entries)} className={className} />;
}
