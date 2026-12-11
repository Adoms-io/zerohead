// Pure helpers for the owner's Inbox (`plan/29`): grouping into Needs you / To read / Earlier,
// plain-English labels, links to targets, and summary sentence.
import type { InboxItem, InboxItemKind } from "../api/types";

export function needsAnswer(kind: InboxItemKind): boolean {
  return (
    kind === "question" ||
    kind === "decision" ||
    kind === "approval" ||
    kind === "team_task" ||
    kind === "skill_proposal"
  );
}

export const INBOX_KIND_LABEL: Record<InboxItemKind, string> = {
  question: "Question",
  decision: "Decision",
  review: "Review",
  note: "Note",
  approval: "Approval",
  team_task: "Pick an agent",
  in_review: "In review",
  failed_run: "Run failed",
  routine_result: "Routine",
  routine_paused: "Routine paused",
  expired_account: "Account expired",
  skill_proposal: "Skill proposal",
};

export interface InboxSections {
  needsYou: InboxItem[];
  toRead: InboxItem[];
  earlier: InboxItem[];
}

/** Splits items into Needs you (open needing answer), To read (unread informational), and Earlier. */
export function partitionInbox(items: readonly InboxItem[]): InboxSections {
  const needsYou: InboxItem[] = [];
  const toRead: InboxItem[] = [];
  const earlier: InboxItem[] = [];
  for (const item of items) {
    if (item.done_at == null && needsAnswer(item.kind)) {
      needsYou.push(item);
    } else if (item.done_at == null && item.read_at == null) {
      toRead.push(item);
    } else {
      earlier.push(item);
    }
  }
  return { needsYou, toRead, earlier };
}

/** Where opening an Inbox item navigates, if it points to another screen. */
export function inboxTargetLink(
  item: InboxItem,
  chatThreads?: ReadonlyMap<string, string>,
  independentAgentIds?: ReadonlySet<string>,
): { to: string; label: string } | null {
  if (item.approval_id) return { to: `/approvals/${item.approval_id}`, label: "Open approval" };
  if (item.proposal_id) {
    if (item.agent_id && independentAgentIds?.has(item.agent_id)) {
      return {
        to: `/agents/${encodeURIComponent(item.agent_id)}/memory/proposals`,
        label: "Review in Proposals",
      };
    }
    return { to: "/memory/proposals", label: "Review in Proposals" };
  }
  if (item.task_id) {
    const chatAgentId = chatThreads?.get(item.task_id);
    if (chatAgentId) {
      return { to: `/assistants/${chatAgentId}/${item.task_id}`, label: "Open chat" };
    }
    return { to: `/tasks/${item.task_id}`, label: "Open task" };
  }
  if (item.run_id) return { to: `/runs/${item.run_id}`, label: "Open run" };
  if (item.routine_id) return { to: `/routines/${item.routine_id}`, label: "Open routine" };
  if (item.connector_id) return { to: `/connectors/${item.connector_id}`, label: "Open connector" };
  return null;
}

/** Plain summary sentence under the Inbox title. */
export function inboxSubtitle(needsCount: number, toReadCount: number): string {
  const parts: string[] = [];
  if (needsCount > 0) parts.push(`${needsCount} needing your answer`);
  if (toReadCount > 0) parts.push(`${toReadCount} to read`);
  if (parts.length === 0) return "You are all caught up.";
  return `${parts.join(", ")}.`;
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ANY_UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i;
const UUID_PREFIX_RE =
  /^(?:agent_id|team_id|task_id|run_id|approval_id|connector_id|routine_id|proposal_id|agent|team|task|run|approval|connector|routine|id)(?:[:=]\s*|\s+)/i;

function isUuidOnlySegment(segment: string): boolean {
  let s = segment.trim();
  if (!s) return false;
  s = s.replace(UUID_PREFIX_RE, "").trim();
  if (s.startsWith("`") && s.endsWith("`") && s.length >= 2) {
    s = s.slice(1, -1).trim();
  }
  return UUID_RE.test(s);
}

function replaceStandaloneUuids(line: string, entityNames?: ReadonlyMap<string, string>): string {
  if (!entityNames || entityNames.size === 0 || !ANY_UUID_RE.test(line)) return line;
  // Split around URLs so UUIDs inside links are untouched.
  return line.replace(
    /(https?:\/\/[^\s)\]>"'`]+)|(`([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})`|(?<![0-9a-zA-Z_-])([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(?![0-9a-zA-Z_-]))/gi,
    (match, url: string | undefined, _tok: string | undefined, tickId: string | undefined, bareId: string | undefined) => {
      if (url) return url;
      const id = (tickId ?? bareId ?? "").toLowerCase();
      return entityNames.get(id) ?? match;
    },
  );
}

function cleanInboxLine(line: string, entityNames?: ReadonlyMap<string, string>): string {
  if (!ANY_UUID_RE.test(line)) return line;
  // Protect URLs while cleaning simple non-nested parentheticals containing UUIDs.
  const urls: string[] = [];
  let work = line.replace(/https?:\/\/[^\s)\]>"'`]+/gi, (url) => {
    const idx = urls.length;
    urls.push(url);
    return `\u0000URL${idx}\u0000`;
  });

  work = work.replace(/( ?)\(([^()]*)\)/g, (match, leadSpace: string, inner: string) => {
    if (!ANY_UUID_RE.test(inner)) return match;
    const kept = inner
      .split(",")
      .filter((seg) => !isUuidOnlySegment(seg))
      .map((seg) => replaceStandaloneUuids(seg.trim(), entityNames))
      .filter(Boolean);
    if (kept.length === 0) return "";
    return `${leadSpace}(${kept.join(", ")})`;
  });

  work = replaceStandaloneUuids(work, entityNames);

  return work.replace(/\u0000URL(\d+)\u0000/g, (_m, i: string) => urls[Number(i)] ?? "");
}

/**
 * Strips redundant parenthetical internal UUIDs (e.g. `Name (`01a2...`)`) and replaces standalone
 * known entity UUIDs with their human names, preserving URLs and fenced code blocks.
 */
export function cleanInboxText(text: string, entityNames?: ReadonlyMap<string, string>): string {
  if (!text || !ANY_UUID_RE.test(text)) return text;
  const lines = text.split("\n");
  let inFence = false;
  return lines
    .map((line) => {
      const trimmed = line.trimStart();
      if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
        inFence = !inFence;
        return line;
      }
      if (inFence) return line;
      return cleanInboxLine(line, entityNames);
    })
    .join("\n");
}

function stripInlineMarkdown(line: string): string {
  return line
    .replace(/^#{1,6}\s+/, "")
    .replace(/^>\s*/, "")
    .replace(/^(?:[-*+]|\d+\.)\s+/, "")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
}

function clipWords(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  const slice = text.slice(0, maxChars).trimEnd();
  const lastSpace = slice.lastIndexOf(" ");
  const cut = lastSpace > Math.floor(maxChars * 0.6) ? slice.slice(0, lastSpace) : slice;
  return `${cut.replace(/[,:;.\-–—]+$/, "").trimEnd()}…`;
}

export interface InboxBodyPreview {
  /** Concise plain-text summary shown when collapsed, or the full text if short. */
  preview: string;
  /** True when the body is long or structured and should start collapsed with "Show more". */
  truncated: boolean;
}

/**
 * Builds a concise, scannable preview for an Inbox item body. Short plain items stay expanded
 * inline; long reports, multi-section updates, or diff/code dumps collapse to their opening
 * takeaway (~220 chars, or ~320 chars for open questions/decisions).
 */
export function inboxBodyPreview(body: string, opts?: { needsAnswer?: boolean }): InboxBodyPreview {
  const trimmed = body.trim();
  if (!trimmed) return { preview: "", truncated: false };

  const maxChars = opts?.needsAnswer ? 320 : 220;
  const maxLines = opts?.needsAnswer ? 4 : 3;
  const hasFence = /(?:^|\n)\s*(?:```|~~~)/.test(trimmed);
  const hasHeading = /(?:^|\n)\s*#{1,6}\s/.test(trimmed);
  const hasRule = /(?:^|\n)\s*(?:[-*_]){3,}\s*(?:\n|$)/.test(trimmed);
  const nonEmptyLines = trimmed.split("\n").filter((l) => l.trim().length > 0);

  if (!hasFence && !hasHeading && !hasRule && trimmed.length <= maxChars && nonEmptyLines.length <= maxLines) {
    return { preview: trimmed, truncated: false };
  }

  // Drop fenced code blocks (including an unclosed trailing fence from a clipped 4,000-char diff).
  const withoutFences = trimmed
    .replace(/(?:^|\n)\s*(?:```|~~~)[\s\S]*?(?:\n\s*(?:```|~~~)[^\n]*|$)/g, "\n")
    .trim();

  const summaryParts: string[] = [];
  let inLead = false;
  for (const rawLine of withoutFences.split("\n")) {
    const t = rawLine.trim();
    if (!t) {
      if (inLead) break;
      continue;
    }
    if (/^([-*_])\1{2,}$/.test(t)) {
      if (inLead) break;
      continue;
    }
    // Stop before a secondary section heading once we already have a lead takeaway.
    if (/^#{1,6}\s/.test(t) && inLead) break;
    const plain = stripInlineMarkdown(t);
    if (!plain) continue;
    summaryParts.push(plain);
    inLead = true;
    if (summaryParts.join(" ").length >= maxChars) break;
  }

  const joined = summaryParts.join(" ").replace(/\s+/g, " ").trim();
  const fallback = joined || stripInlineMarkdown(nonEmptyLines[0] ?? trimmed);
  return {
    preview: clipWords(fallback, maxChars),
    truncated: true,
  };
}
