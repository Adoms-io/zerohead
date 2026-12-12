import type { RunLogEntry, TaskComment } from "../api/types";

/** A link an agent wrote on a task: a pull request first, then the rest, newest first. */
export interface TaskLink {
  url: string;
  /** "Adoms-io/zerohead #93" for a pull request, else the host and path, shortened. */
  label: string;
  pullRequest: boolean;
  at: number;
}

const URL_RE = /https?:\/\/[^\s<>"'`]+/g;
const TRAILING = /[.,;:!?\]}*_]+$/;
// GitHub `/pull/N`, GitLab `/-/merge_requests/N`, Bitbucket `/pull-requests/N`.
const PULL_RE = /^\/([^/]+\/[^/]+(?:\/[^/-][^/]*)*?)\/(?:pull|-\/merge_requests|pull-requests)\/(\d+)/;

function cleanUrl(raw: string): string | null {
  let url = raw;
  // Punctuation after the address goes; a closing bracket only when it did not open inside the
  // address (a Wikipedia page keeps its own).
  for (let before = ""; before !== url; ) {
    before = url;
    url = url.replace(TRAILING, "");
    if (url.endsWith(")") && (url.match(/\(/g)?.length ?? 0) < (url.match(/\)/g)?.length ?? 0)) url = url.slice(0, -1);
  }
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}

function describe(url: string): Pick<TaskLink, "label" | "pullRequest"> {
  const parsed = new URL(url);
  const pull = PULL_RE.exec(parsed.pathname);
  if (pull) return { label: `${pull[1]} #${pull[2]}`, pullRequest: true };
  const path = parsed.pathname === "/" ? "" : parsed.pathname.replace(/\/$/, "");
  const label = `${parsed.host}${path}`;
  return { label: label.length > 48 ? `${label.slice(0, 47)}…` : label, pullRequest: false };
}

/**
 * The links an agent wrote on a task: in its comments, its messages during a run and its runs'
 * answers. The owner's own words are left out. One entry per address.
 */
export function taskLinks(input: {
  comments: readonly TaskComment[];
  logs: readonly (readonly RunLogEntry[] | undefined)[];
  answers: readonly { text: string | null; at: number }[];
  linkAttachments?: readonly { url?: string | null; title?: string; created_at: number }[];
}): TaskLink[] {
  const found = new Map<string, TaskLink>();
  const scan = (text: string, at: number) => {
    for (const match of text.matchAll(URL_RE)) {
      const url = cleanUrl(match[0]);
      if (!url) continue;
      const seen = found.get(url);
      if (!seen) found.set(url, { url, at, ...describe(url) });
      else if (at > seen.at) seen.at = at;
    }
  };
  for (const attachment of input.linkAttachments ?? []) {
    if (!attachment.url) continue;
    const url = cleanUrl(attachment.url);
    if (!url) continue;
    const desc = describe(url);
    const label =
      desc.pullRequest || !attachment.title?.trim()
        ? desc.label
        : attachment.title.trim().length > 48
          ? `${attachment.title.trim().slice(0, 47)}…`
          : attachment.title.trim();
    const seen = found.get(url);
    if (!seen) found.set(url, { url, at: attachment.created_at, label, pullRequest: desc.pullRequest });
    else if (attachment.created_at > seen.at) seen.at = attachment.created_at;
  }
  for (const comment of input.comments) {
    if (comment.author.startsWith("agent:")) scan(comment.body, comment.created_at);
  }
  for (const entries of input.logs) {
    for (const entry of entries ?? []) {
      if (entry.event.type === "text") scan(entry.event.text, entry.at);
    }
  }
  for (const answer of input.answers) if (answer.text) scan(answer.text, answer.at);
  return [...found.values()].sort((a, b) => Number(b.pullRequest) - Number(a.pullRequest) || b.at - a.at);
}
