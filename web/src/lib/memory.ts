import type {
  Agent,
  AgentId,
  MemoryAuthor,
  MemoryChange,
  MemoryPageInfo,
  Team,
} from "../api/types";
import { countWord } from "./agentsState";

export const MEMORY_FOLDERS = [
  {
    id: "decisions",
    label: "decisions/",
    title: "Decisions",
    description: "What was approved or rejected and why, plus owner preferences.",
  },
  {
    id: "skills",
    label: "skills/",
    title: "Skills",
    description: "How-tos learned from finished tasks and updated when things break.",
  },
  {
    id: "knowledge",
    label: "knowledge/",
    title: "Knowledge",
    description: "Facts about each codebase, customer, system and document.",
  },
  {
    id: "notes",
    label: "notes/",
    title: "Notes",
    description: "Ideas and transcripts saved with Quick Capture.",
  },
  {
    id: "people",
    label: "people/",
    title: "People",
    description: "Names, contact details and roles linked from notes.",
  },
  {
    id: "handoffs",
    label: "handoffs/",
    title: "Handoffs",
    description: "Run summaries an older zerohead wrote after each task run.",
  },
] as const;

export const WRITABLE_MEMORY_FOLDERS = MEMORY_FOLDERS.filter(
  (folder) => folder.id !== "handoffs",
);

export function getMemoryFolder(path: string): string {
  const slash = path.indexOf("/");
  return slash === -1 ? "" : path.slice(0, slash);
}

export function isHandoffPath(path: string): boolean {
  return path.startsWith("handoffs/");
}

/** One page's address, in company memory or under `base` (an agent's own memory). */
export function memoryPageHref(path: string, base = "/memory"): string {
  const encoded = path
    .split("/")
    .map((segment) => encodeURIComponent(segment))
    .join("/");
  return `${base}/page/${encoded}`;
}

export function decodeMemoryPageSplat(splat: string | undefined): string | null {
  if (!splat) return null;
  try {
    const decoded = splat
      .split("/")
      .map((segment) => decodeURIComponent(segment))
      .join("/");
    return decoded || null;
  } catch {
    return splat;
  }
}

export function formatMemoryAuthor(
  authorId: string,
  authorName: string,
  agentsById: Map<AgentId, Agent>,
): string {
  if (authorId === "user") return "You";
  if (authorId === "system") return "zerohead";
  if (authorId.startsWith("agent:")) {
    const id = authorId.slice("agent:".length);
    const agent = agentsById.get(id);
    if (agent) return agent.name;
    if (authorName.trim()) return authorName.trim();
    return `Agent ${id.slice(0, 8)}`;
  }
  return authorName.trim() || authorId;
}

export function formatProposalAuthor(
  author: MemoryAuthor,
  agentsById: Map<AgentId, Agent>,
): string {
  return formatMemoryAuthor(author.id, author.name, agentsById);
}

/**
 * Validates and normalizes a URL from untrusted Markdown content.
 * Only `http:`, `https:` and `mailto:` URLs are allowed to be clickable.
 */
export function safeExternalUrl(raw: string | undefined | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  // Reject control characters
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return null;
  }
  try {
    const parsed = new URL(trimmed);
    if (
      parsed.protocol === "http:" ||
      parsed.protocol === "https:" ||
      parsed.protocol === "mailto:"
    ) {
      return parsed.href;
    }
    return null;
  } catch {
    return null;
  }
}

/**
 * Normalizes a new page filename inside a folder, automatically appending `.md`
 * when omitted and checking basic path validity before submitting.
 */
export function normalizeNewMemoryPath(
  folder: string,
  fileName: string,
): { path: string; error: null } | { path: null; error: string } {
  const cleanFolder = folder.trim().replace(/^\/+|\/+$/g, "");
  let cleanName = fileName.trim().replace(/^\/+/, "");
  if (!cleanName) {
    return { path: null, error: "File name is required." };
  }
  if (cleanName.includes("\\") || cleanName.includes("..")) {
    return {
      path: null,
      error: "File name cannot contain backslashes or parent paths (..).",
    };
  }
  if (!cleanName.endsWith(".md")) {
    cleanName = `${cleanName}.md`;
  }
  const segments = cleanName.split("/");
  for (const seg of segments) {
    if (
      !seg ||
      seg === "." ||
      seg === ".." ||
      seg.startsWith(".") ||
      /[<>:"|?*]/.test(seg)
    ) {
      return {
        path: null,
        error: "File name contains invalid path characters.",
      };
    }
  }
  return { path: `${cleanFolder}/${cleanName}`, error: null };
}

// ---- The Memory screens (plan/07 §3) -------------------------------------------------

/** The pages newest change first (a page with no change yet last), then by path. */
export function pagesByRecency(pages: readonly MemoryPageInfo[]): MemoryPageInfo[] {
  return [...pages].sort(
    (a, b) => (b.changed_at ?? 0) - (a.changed_at ?? 0) || a.path.localeCompare(b.path),
  );
}

/** The list shows this many pages, then "Show all N". */
export const PAGES_SHOWN = 8;

export interface MemorySentence {
  /** The title in three parts: `underlined` is the count that needs the owner (amber). */
  before: string;
  underlined: string;
  after: string;
  sub: string;
}

function cap(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * The title says the state of memory; counts are words up to twelve, then digits. A page that
 * waits for review comes first, because it needs the owner.
 */
/**
 * The memory list's title sentence. `owner` is the name of the agent whose own memory it is
 * (an agent that works on its own, `plan/14`); without it, it is company memory.
 */
export function memorySentence(pages: number, proposals: number, owner?: string | null): MemorySentence {
  const pageWords = `${countWord(pages)} ${pages === 1 ? "page" : "pages"}`;
  const readers = owner ? `${owner} cannot read` : "Agents cannot read";
  if (proposals > 0) {
    return {
      before: "",
      underlined: `${cap(countWord(proposals))} ${proposals === 1 ? "page waits" : "pages wait"}`,
      after: " for your review.",
      sub:
        pages === 0
          ? `${readers} it until you approve it.`
          : `${cap(pageWords)} in memory besides. ${readers} what waits until you approve it.`,
    };
  }
  if (pages === 0) {
    return {
      before: "Memory is empty.",
      underlined: "",
      after: "",
      sub: owner
        ? `Write a page, or let ${owner} write one as it works.`
        : "Write a page, or let an agent write one as it works.",
    };
  }
  return {
    before: `${cap(pageWords)} in memory.`,
    underlined: "",
    after: "",
    sub: owner
      ? `Only ${owner} reads them, before it works.`
      : "Your agents read them before they work.",
  };
}

/**
 * A page's path as the screens say it, with a team's folder named by its team (plan/22 §6):
 * `teams/<team id>/brand.md` is "teams/Design/brand.md". A team that is not known keeps its id.
 */
export function teamMemoryPath(path: string, teams: readonly Pick<Team, "id" | "name">[]): string {
  const match = /^teams\/([^/]+)\/(.+)$/.exec(path);
  if (!match) return path;
  const team = teams.find((t) => t.id === match[1]);
  return team ? `teams/${team.name}/${match[2]}` : path;
}

/** The crumb path split for display: "support / refund-policy.md". */
export function crumbPath(path: string): string {
  return path.split("/").join(" / ");
}

/**
 * What one change did to a page, as a sentence's end: "wrote the page" (added), "changed the page",
 * "deleted the page". A change that touched other pages too says so.
 */
export function changeToPageWords(change: Pick<MemoryChange, "paths">, path: string): string {
  const mine = change.paths.find((p) => p.path === path);
  const others = change.paths.length - (mine ? 1 : 0);
  const verb =
    mine?.action === "added" ? "wrote the page" : mine?.action === "deleted" ? "deleted the page" : "changed the page";
  return others > 0 ? `${verb}, and ${others === 1 ? "1 other page" : `${others} other pages`}` : verb;
}

/**
 * A page's text without its first heading when that heading is the title the screen already
 * shows as its own title, so the title is not said twice. Any other text is left as it is.
 */
export function withoutTitleHeading(content: string, title: string | null | undefined): string {
  const match = /^\s*#[ \t]+(.+?)[ \t]*(?:\r?\n|$)/.exec(content);
  if (!match || !title || match[1]!.trim() !== title.trim()) return content;
  return content.slice(match[0].length).replace(/^\s*\n/, "");
}
