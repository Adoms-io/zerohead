// Pure helpers for the owner's Inbox (`plan/29`): grouping into Needs you / To read / Earlier,
// plain-English labels, links to targets, and summary sentence.
import type { InboxItem, InboxItemKind } from "../api/types";

export function needsAnswer(kind: InboxItemKind): boolean {
  return (
    kind === "question" ||
    kind === "action_needed" ||
    kind === "decision" ||
    kind === "approval" ||
    kind === "team_task" ||
    kind === "skill_proposal"
  );
}

export const INBOX_KIND_LABEL: Record<InboxItemKind, string> = {
  question: "Question",
  action_needed: "Action needed",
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
  spend_anomaly: "Spend spike",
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
  if (item.kind === "spend_anomaly") return { to: "/budgets/costs", label: "Open spending" };
  return null;
}

/** Plain summary sentence under the Inbox title. */
export function inboxSubtitle(needsCount: number, toReadCount: number): string {
  const parts: string[] = [];
  if (needsCount > 0) parts.push(`${needsCount} ${needsCount === 1 ? "needs" : "need"} you`);
  if (toReadCount > 0) parts.push(`${toReadCount} to read`);
  if (parts.length === 0) return "You are all caught up.";
  return `${parts.join(", ")}.`;
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const UUID_V7_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const ANY_UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i;
const UUID_PREFIX_RE =
  /^(?:agent_id|team_id|task_id|run_id|approval_id|connector_id|routine_id|project_id|proposal_id|agent|team|task|run|approval|connector|routine|project|id)(?:[:=]\s*|\s+)/i;

interface FenceState {
  ch: "`" | "~";
  len: number;
}

/**
 * CommonMark §4.5 fenced code block tracker (`0..=3` leading spaces, `>= 3` backticks or tildes,
 * no backticks in backtick opening info strings, matching char and `>=` length with whitespace-only
 * tail to close). Returns `{ inFence, openedInfo }`.
 */
function stepFence(
  line: string,
  state: { current: FenceState | null },
): { inFence: boolean; openedInfo: string | null } {
  const noCr = line.endsWith("\r") ? line.slice(0, -1) : line;
  let indent = 0;
  while (indent < noCr.length && noCr[indent] === " ") indent += 1;
  if (indent <= 3) {
    const first = noCr[indent];
    if (first === "`" || first === "~") {
      let len = 0;
      while (indent + len < noCr.length && noCr[indent + len] === first) len += 1;
      const tail = noCr.slice(indent + len);
      if (state.current === null) {
        if (len >= 3 && (first === "~" || !tail.includes("`"))) {
          state.current = { ch: first, len };
          return { inFence: true, openedInfo: tail.trim() };
        }
      } else if (
        first === state.current.ch &&
        len >= state.current.len &&
        /^[ \t]*$/.test(tail)
      ) {
        state.current = null;
        return { inFence: true, openedInfo: null };
      }
    }
  }
  return { inFence: state.current !== null, openedInfo: null };
}

function isUuidAt(line: string, idx: number): boolean {
  if (idx + 36 > line.length) return false;
  return UUID_RE.test(line.slice(idx, idx + 36));
}

function isIdentBoundary(line: string, idx: number): boolean {
  if (idx < 0 || idx >= line.length) return true;
  return !/[0-9a-zA-Z_/-]/.test(line[idx]!);
}

function scanUrl(line: string, start: number): number {
  let i = start;
  let parenDepth = 0;
  while (i < line.length) {
    const ch = line[i]!;
    if (/\s/.test(ch) || ch === "]" || ch === ">" || ch === '"' || ch === "'" || ch === "`") {
      break;
    }
    if (ch === "(") {
      parenDepth += 1;
      i += 1;
    } else if (ch === ")") {
      if (parenDepth === 0) break;
      parenDepth -= 1;
      i += 1;
    } else {
      i += 1;
    }
  }
  return i;
}

function findMatchingParen(line: string, openIdx: number): number {
  let depth = 1;
  let i = openIdx + 1;
  while (i < line.length) {
    const ch = line[i]!;
    if (ch === "\\" && i + 1 < line.length) {
      i += 2;
      continue;
    }
    if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth === 0) return i;
    }
    i += 1;
  }
  return -1;
}

function splitTopLevelCommas(inner: string): string[] {
  const parts: string[] = [];
  let segStart = 0;
  let parenDepth = 0;
  let i = 0;
  while (i < inner.length) {
    if (
      (inner.startsWith("http://", i) || inner.startsWith("https://", i)) &&
      isIdentBoundary(inner, i - 1)
    ) {
      i = scanUrl(inner, i);
      continue;
    }
    const ch = inner[i]!;
    if (ch === "(") {
      parenDepth += 1;
      i += 1;
    } else if (ch === ")") {
      if (parenDepth > 0) parenDepth -= 1;
      i += 1;
    } else if (ch === "," && parenDepth === 0) {
      parts.push(inner.slice(segStart, i));
      i += 1;
      segStart = i;
    } else {
      i += 1;
    }
  }
  parts.push(inner.slice(segStart));
  return parts;
}

function uuidFromOnlySegment(segment: string): string | null {
  let s = segment.trim();
  if (!s) return null;
  s = s.replace(UUID_PREFIX_RE, "").trim();
  if (s.startsWith("`") && s.endsWith("`") && s.length >= 2) {
    s = s.slice(1, -1).trim();
  }
  return UUID_RE.test(s) ? s.toLowerCase() : null;
}

function shouldStripParentheticalUuid(
  uuid: string,
  entityNames?: ReadonlyMap<string, string>,
): boolean {
  return Boolean(entityNames?.has(uuid) || UUID_V7_RE.test(uuid));
}

function escapeMarkdownInline(name: string): string {
  return name.replace(/:\/\/|[\\[\]()*_`|~<>]/g, (m) => (m === "://" ? "\\://" : `\\${m}`));
}

function formatEntityName(name: string, escapeMarkdown: boolean): string {
  return escapeMarkdown ? escapeMarkdownInline(name) : name;
}

function endsWithMarkdownPrefix(out: string): boolean {
  if (!out.endsWith(" ")) return false;
  const trimmed = out.slice(0, -1).replace(/^[ \t]+/, "");
  if (!trimmed) return true;
  if (trimmed === "-" || trimmed === "*" || trimmed === "+" || trimmed === ">") return true;
  if (/^#{1,6}$/.test(trimmed)) return true;
  if (/^\d+[.)]$/.test(trimmed)) return true;
  return false;
}

function cleanInboxLine(
  line: string,
  entityNames: ReadonlyMap<string, string> | undefined,
  escapeMarkdown: boolean,
): string {
  if (!ANY_UUID_RE.test(line)) return line;
  let out = "";
  let i = 0;
  while (i < line.length) {
    // Preserve Markdown link/image destinations `](...)` verbatim.
    if (line[i] === "(" && i > 0 && line[i - 1] === "]") {
      const end = findMatchingParen(line, i);
      if (end !== -1) {
        out += line.slice(i, end + 1);
        i = end + 1;
        continue;
      }
    }
    // Preserve URLs (including balanced parentheses inside the URL).
    if (
      (line.startsWith("http://", i) || line.startsWith("https://", i)) &&
      isIdentBoundary(line, i - 1)
    ) {
      const end = scanUrl(line, i);
      out += line.slice(i, end);
      i = end;
      continue;
    }
    // Balanced parenthetical `(...)` containing an internal UUID.
    if (line[i] === "(") {
      const end = findMatchingParen(line, i);
      if (end !== -1) {
        const inner = line.slice(i + 1, end);
        const trimmedInner = inner.trim();
        const startsWithUrl =
          trimmedInner.startsWith("http://") ||
          trimmedInner.startsWith("https://") ||
          trimmedInner.startsWith("<http://") ||
          trimmedInner.startsWith("<https://");
        if (!startsWithUrl && ANY_UUID_RE.test(inner)) {
          let changed = false;
          const kept: string[] = [];
          for (const seg of splitTopLevelCommas(inner)) {
            const onlyUuid = uuidFromOnlySegment(seg);
            if (onlyUuid && shouldStripParentheticalUuid(onlyUuid, entityNames)) {
              changed = true;
              continue;
            }
            const trimmedSeg = seg.trim();
            const cleaned = cleanInboxLine(trimmedSeg, entityNames, escapeMarkdown);
            if (cleaned !== trimmedSeg) changed = true;
            if (cleaned) kept.push(cleaned);
          }
          if (changed) {
            if (kept.length === 0) {
              if (out.endsWith(" ") && !endsWithMarkdownPrefix(out)) {
                out = out.slice(0, -1);
              } else if (line[end + 1] === " ") {
                i = end + 2;
                continue;
              }
            } else {
              out += `(${kept.join(", ")})`;
            }
            i = end + 1;
            continue;
          }
        }
      }
    }
    // Backticked UUID: `` `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` ``
    if (line[i] === "`" && i + 38 <= line.length && line[i + 37] === "`" && isUuidAt(line, i + 1)) {
      const id = line.slice(i + 1, i + 37).toLowerCase();
      const name = entityNames?.get(id);
      if (name) {
        out += formatEntityName(name, escapeMarkdown);
        i += 38;
        continue;
      }
    }
    // Bare UUID bounded by non-identifier characters (excluding `/`).
    if (isUuidAt(line, i) && isIdentBoundary(line, i - 1) && isIdentBoundary(line, i + 36)) {
      const id = line.slice(i, i + 36).toLowerCase();
      const name = entityNames?.get(id);
      if (name) {
        out += formatEntityName(name, escapeMarkdown);
        i += 36;
        continue;
      }
    }
    out += line[i]!;
    i += 1;
  }
  return out;
}

export interface CleanInboxTextOptions {
  /** Escape Markdown metacharacters in substituted entity names (use for Markdown bodies). */
  escapeMarkdown?: boolean;
  /** Fall back to the original string if stripping leaves only whitespace (use for titles/options). */
  fallbackIfEmpty?: boolean;
}

/**
 * Strips redundant parenthetical internal UUIDs (e.g. `Name (`01a2...`)`) and replaces standalone
 * known entity UUIDs with their human names, preserving URLs, Markdown link destinations,
 * filesystem paths, external UUIDv4 IDs, and fenced code blocks.
 */
export function cleanInboxText(
  text: string,
  entityNames?: ReadonlyMap<string, string>,
  opts?: CleanInboxTextOptions,
): string {
  if (!text || !ANY_UUID_RE.test(text)) return text;
  const escapeMarkdown = Boolean(opts?.escapeMarkdown);
  const fence: { current: FenceState | null } = { current: null };
  const cleaned = text
    .split("\n")
    .map((line) => {
      if (stepFence(line, fence).inFence) return line;
      return cleanInboxLine(line, entityNames, escapeMarkdown);
    })
    .join("\n");
  if (opts?.fallbackIfEmpty && !cleaned.trim()) return text;
  return cleaned;
}

/** Replaces Markdown links `[label](url)` and images `![alt](url)` with their visible labels,
 * supporting balanced parentheses in URLs. */
function stripMarkdownLinks(text: string): string {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const isImage = text[i] === "!" && text[i + 1] === "[";
    if (isImage || text[i] === "[") {
      const openBracket = isImage ? i + 1 : i;
      const closeBracket = text.indexOf("]", openBracket + 1);
      if (closeBracket !== -1 && text[closeBracket + 1] === "(") {
        const closeParen = findMatchingParen(text, closeBracket + 1);
        if (closeParen !== -1) {
          out += text.slice(openBracket + 1, closeBracket);
          i = closeParen + 1;
          continue;
        }
      }
    }
    out += text[i]!;
    i += 1;
  }
  return out;
}

function stripInlineMarkdown(line: string): string {
  let s = line
    .replace(/^#{1,6}\s+/, "")
    .replace(/\s+#+\s*$/, "")
    .replace(/^(?:>\s*)+/, "")
    .replace(/^(?:[-*+]|\d+[.)])\s+/, "")
    .replace(/^\[[ xX]\]\s+/, "");
  s = stripMarkdownLinks(s);
  s = s.replace(/`([^`]+)`/g, "$1");
  // Unwrap nested emphasis/strong/strikethrough delimiters cleanly (including ***x***, **a *b* c**, **a *b***, _x_, ~~x~~).
  let prev = "";
  for (let pass = 0; pass < 4 && s !== prev; pass += 1) {
    prev = s;
    s = s
      .replace(/~~([^~\n]+)~~/g, "$1")
      .replace(/\*\*\*([^*\n]+)\*\*\*/g, "$1")
      .replace(/___([^_\n]+)___/g, "$1")
      .replace(/\*\*([^*\n]+)\*\*/g, "$1")
      .replace(/__([^_\n]+)__/g, "$1")
      .replace(/(?<!\*)\*(?!\s)([^*\n]+?)(?<!\s)\*/g, "$1")
      .replace(/(?<![0-9a-zA-Z_])_(?!\s)([^_\n]+?)(?<!\s)_(?![0-9a-zA-Z])/g, "$1");
  }
  // Unescape CommonMark backslash-escaped ASCII punctuation.
  s = s.replace(/\\([\\`*_[\]()<>|~:#!+-])/g, "$1");
  return s.replace(/\s+/g, " ").trim();
}

function isHorizontalRule(line: string): boolean {
  const m = /^[ ]{0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/.exec(line);
  return m !== null;
}

function isAtxHeading(line: string): boolean {
  return /^[ ]{0,3}#{1,6}(?:[ \t]+|$)/.test(line);
}

function isTableDivider(line: string): boolean {
  const t = line.trim();
  if (!t || !t.includes("-")) return false;
  return /^\|?[ \t]*:?-{3,}:?[ \t]*(?:\|[ \t]*:?-{3,}:?[ \t]*)+\|?$/.test(t);
}

function isTableRow(line: string): boolean {
  const t = line.trim();
  return t.includes("|") && (t.startsWith("|") || t.endsWith("|") || t.split("|").length >= 3);
}

function isIndentedCode(line: string): boolean {
  return /^(?: {4}|\t)\S/.test(line);
}

function clipWords(text: string, maxChars: number): string {
  const chars = Array.from(text);
  if (chars.length <= maxChars) return text;
  const slice = chars.slice(0, maxChars).join("").trimEnd();
  const lastSpace = slice.lastIndexOf(" ");
  const cut = lastSpace > Math.floor(slice.length * 0.6) ? slice.slice(0, lastSpace) : slice;
  return `${cut.replace(/[,:;.\-–—]+$/, "").trimEnd()}…`;
}

const BOILERPLATE_ONLY_RE =
  /^(?:tl\s*;?\s*dr|summary|status|update|result|overview|note|takeaway|details|context|background|recap|progress|fyi)\s*[:\-–—]?$/i;
const BOILERPLATE_PREFIX_RE =
  /^(?:tl\s*;?\s*dr|summary|status|update|result|overview|note|takeaway|details|context|background|recap|progress|fyi)(?:\s*:\s*|\s+[-–—]\s*)(.+)$/i;

function stripBoilerplatePrefix(plain: string): {
  text: string;
  stripped: boolean;
  isOnlyLabel: boolean;
} {
  const trimmed = plain.trim();
  if (!trimmed) return { text: "", stripped: false, isOnlyLabel: false };
  if (BOILERPLATE_ONLY_RE.test(trimmed)) {
    return { text: "", stripped: true, isOnlyLabel: true };
  }
  const match = BOILERPLATE_PREFIX_RE.exec(trimmed);
  if (match) {
    return { text: match[1]!.trim(), stripped: true, isOnlyLabel: false };
  }
  return { text: trimmed, stripped: false, isOnlyLabel: false };
}

function normalizeForCompare(text: string): string {
  const plain = stripInlineMarkdown(text);
  const { text: withoutPrefix } = stripBoilerplatePrefix(plain);
  return withoutPrefix
    .replace(/[.!?:;…—–-]+$/g, "")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();
}

function isAbbreviationEnd(chars: readonly string[], dotIdx: number): boolean {
  const start = Math.max(0, dotIdx - 4);
  const tail = chars.slice(start, dotIdx + 1).join("").toLowerCase();
  const abbrevs = ["e.g.", "i.e.", "etc.", "vs."];
  for (const abbr of abbrevs) {
    if (tail.endsWith(abbr)) {
      const beforeIdx = dotIdx + 1 - abbr.length - 1;
      if (beforeIdx < 0 || !/[0-9a-zA-Z]/.test(chars[beforeIdx]!)) {
        return true;
      }
    }
  }
  return false;
}

function firstSentenceOrClip(
  text: string,
  maxChars: number,
  maxSentences: number,
): { preview: string; clipped: boolean } {
  const chars = Array.from(text);
  if (chars.length === 0) return { preview: "", clipped: false };

  let sentences = 0;
  let lastEnd = -1;
  const scanLimit = Math.min(chars.length, maxChars);

  for (let i = 0; i < scanLimit; i += 1) {
    const ch = chars[i]!;
    if (ch !== "." && ch !== "!" && ch !== "?") continue;
    if (ch === ".") {
      const prev = i > 0 ? chars[i - 1]! : "";
      const next = i + 1 < chars.length ? chars[i + 1]! : "";
      // Guard ellipses and decimal/version numbers like v0.15.2 or $29.99.
      if (prev === "." || next === ".") continue;
      if (/[0-9]/.test(prev) && /[0-9]/.test(next)) continue;
      if (isAbbreviationEnd(chars, i)) continue;
    }
    const after = i + 1 < chars.length ? chars[i + 1]! : "";
    if (after !== "" && !/\s/.test(after)) continue;

    const end = i + 1;
    if (end >= 20) sentences += 1;
    lastEnd = end;
    if (lastEnd >= 20 && sentences >= maxSentences) {
      const lead = chars.slice(0, lastEnd).join("").trimEnd();
      return { preview: lead, clipped: lastEnd < chars.length };
    }
  }

  if (chars.length <= maxChars) {
    return { preview: text, clipped: false };
  }
  if (lastEnd >= 20) {
    const lead = chars.slice(0, lastEnd).join("").trimEnd();
    return { preview: lead, clipped: true };
  }
  return { preview: clipWords(text, maxChars), clipped: true };
}

export interface InboxBodyPreview {
  /** Concise plain-text summary shown when collapsed, or the full text if short. */
  preview: string;
  /** True when the body is long, structured, or had content omitted from the preview. */
  truncated: boolean;
}

/**
 * Builds a concise, scannable preview for an Inbox item body. Deduplicates against `title`,
 * strips boilerplate prefixes (`Summary:`, `TL;DR:`, etc.), and extracts the opening 1–2 crisp
 * sentences (~120 chars informational, ~180 chars when `needsAnswer` is true).
 */
export function inboxBodyPreview(
  body: string,
  opts?: { needsAnswer?: boolean; title?: string },
): InboxBodyPreview {
  const trimmed = body.trim();
  if (!trimmed) return { preview: "", truncated: false };

  const isNeeds = Boolean(opts?.needsAnswer);
  const maxChars = isNeeds ? 180 : 120;
  const maxLines = isNeeds ? 2 : 1;
  const maxSentences = isNeeds ? 2 : 1;
  const normalizedTitle = opts?.title ? normalizeForCompare(opts.title) : "";

  const lines = trimmed.split("\n");
  const fence: { current: FenceState | null } = { current: null };

  let hasFence = false;
  let firstFenceIsDiff = false;
  let hasRule = false;
  let hasTable = false;
  let hasIndentedCode = false;
  let hasSecondaryHeading = false;
  let nonEmptyOutsideFence = 0;
  let seenNonHeadingOutsideFence = false;
  let prevWasBlankOrStart = true;
  let prevSawRule = false;

  interface ProseLine {
    text: string;
    isHeading: boolean;
    afterBlank: boolean;
    afterRule: boolean;
  }
  const proseLines: ProseLine[] = [];
  let firstTableRow: string | null = null;

  for (const rawLine of lines) {
    const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
    const wasInFence = fence.current !== null;
    const { inFence, openedInfo } = stepFence(line, fence);
    if (openedInfo !== null) {
      if (!hasFence) {
        hasFence = true;
        firstFenceIsDiff = /^diff\b/i.test(openedInfo);
      }
      prevWasBlankOrStart = true;
      continue;
    }
    if (inFence) {
      if (!firstFenceIsDiff && wasInFence && line.trimStart().startsWith("diff --git ")) {
        firstFenceIsDiff = true;
      }
      continue;
    }
    if (!line.trim()) {
      prevWasBlankOrStart = true;
      continue;
    }
    if (isHorizontalRule(line)) {
      hasRule = true;
      prevWasBlankOrStart = true;
      prevSawRule = true;
      continue;
    }
    if (isTableDivider(line)) {
      hasTable = true;
      continue;
    }
    if (isTableRow(line)) {
      hasTable = true;
      if (firstTableRow === null) {
        const cells = line
          .trim()
          .replace(/^\|/, "")
          .replace(/\|$/, "")
          .split("|")
          .map((c) => stripInlineMarkdown(c))
          .filter(Boolean);
        if (cells.length > 0) firstTableRow = cells.join(" · ");
      }
      prevWasBlankOrStart = false;
      continue;
    }
    if (prevWasBlankOrStart && isIndentedCode(line)) {
      hasIndentedCode = true;
      continue;
    }

    const heading = isAtxHeading(line);
    if (heading && seenNonHeadingOutsideFence) {
      hasSecondaryHeading = true;
    }
    if (!heading) {
      seenNonHeadingOutsideFence = true;
    }
    nonEmptyOutsideFence += 1;
    proseLines.push({
      text: line,
      isHeading: heading,
      afterBlank: prevWasBlankOrStart,
      afterRule: prevSawRule,
    });
    prevWasBlankOrStart = false;
    prevSawRule = false;
  }

  const hasStructured = hasFence || hasRule || hasTable || hasIndentedCode || hasSecondaryHeading;

  if (normalizedTitle && !hasStructured && normalizeForCompare(trimmed) === normalizedTitle) {
    return { preview: "", truncated: false };
  }

  const summaryParts: string[] = [];
  let hasBodyProse = false;
  let lastWasHeading = false;
  let totalChars = 0;
  let checkedLeadingTitle = false;
  let droppedContent = hasStructured || nonEmptyOutsideFence > maxLines;
  let hasFormattingOrLink = /https?:\/\/|\[[^\]]+\]\([^)]+\)/i.test(trimmed);

  for (let idx = 0; idx < proseLines.length; idx += 1) {
    const entry = proseLines[idx]!;
    if ((entry.isHeading || entry.afterRule) && hasBodyProse) {
      droppedContent = true;
      break;
    }
    if (entry.afterBlank && hasBodyProse && !isNeeds) {
      droppedContent = true;
      break;
    }
    const entryNormalized = entry.text.trim().replace(/\s+/g, " ");
    const rawPlain = stripInlineMarkdown(entry.text);
    if (rawPlain !== entryNormalized) {
      hasFormattingOrLink = true;
    }
    const { text: strippedPlain, stripped, isOnlyLabel } = stripBoilerplatePrefix(rawPlain);
    if (stripped) droppedContent = true;
    if (isOnlyLabel || !strippedPlain) continue;
    let plain = strippedPlain;

    if (!checkedLeadingTitle) {
      if (normalizedTitle) {
        const normLine = normalizeForCompare(plain);
        const hasMoreLines = idx + 1 < proseLines.length;
        if (normLine === normalizedTitle) {
          droppedContent = true;
          continue;
        }
        if (
          normLine.startsWith(normalizedTitle) &&
          /^(?:[:\-–—.!?]|\s+[-–—])/.test(normLine.slice(normalizedTitle.length))
        ) {
          if (entry.isHeading && hasMoreLines) {
            droppedContent = true;
            continue;
          }
          if (plain.toLowerCase().startsWith(normalizedTitle)) {
            const afterTitle = plain.slice(normalizedTitle.length);
            const sepMatch = /^\s*(?:[:.!?]|\s[-–—]|[-–—](?=\s|$))\s*/.exec(afterTitle);
            if (sepMatch) {
              const withoutTitle = afterTitle.slice(sepMatch[0].length).trim();
              droppedContent = true;
              if (!withoutTitle) continue;
              plain = withoutTitle;
            }
          }
        }
      }
      checkedLeadingTitle = true;
    }

    if (summaryParts.length > 0) {
      const prev = summaryParts[summaryParts.length - 1]!;
      const sep = lastWasHeading && !/[.?!:—–-]$/.test(prev) ? " — " : " ";
      summaryParts[summaryParts.length - 1] = `${prev}${sep}${plain}`;
      totalChars += sep.length + Array.from(plain).length;
    } else {
      summaryParts.push(plain);
      totalChars += Array.from(plain).length;
    }
    lastWasHeading = entry.isHeading;
    if (!entry.isHeading) hasBodyProse = true;
    if (totalChars >= maxChars) {
      if (idx + 1 < proseLines.length) droppedContent = true;
      break;
    }
  }

  const joined = summaryParts.join(" ").replace(/\s+/g, " ").trim();
  if (!joined) {
    if (hasFence) {
      return { preview: firstFenceIsDiff ? "Diff" : "Code snippet", truncated: true };
    }
    if (hasTable) {
      return { preview: firstTableRow ?? "Table", truncated: true };
    }
    if (hasIndentedCode) {
      return { preview: "Code snippet", truncated: true };
    }
    return { preview: "", truncated: false };
  }

  const { preview, clipped } = firstSentenceOrClip(joined, maxChars, maxSentences);
  return {
    preview,
    truncated: clipped || droppedContent || hasFormattingOrLink,
  };
}
