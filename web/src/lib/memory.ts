import type {
  Agent,
  AgentId,
  MemoryAuthor,
  MemoryChange,
  MemoryPageInfo,
} from "../api/types";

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
    id: "handoffs",
    label: "handoffs/",
    title: "Handoffs",
    description: "Automatic run summaries written by zerohead after each task run.",
  },
] as const;

export const WRITABLE_MEMORY_FOLDERS = MEMORY_FOLDERS.filter(
  (folder) => folder.id !== "handoffs",
);

const KNOWN_FOLDER_ORDER = new Map<string, number>(
  MEMORY_FOLDERS.map((folder, index) => [folder.id, index]),
);

export function getMemoryFolder(path: string): string {
  const slash = path.indexOf("/");
  return slash === -1 ? "" : path.slice(0, slash);
}

export function isHandoffPath(path: string): boolean {
  return path.startsWith("handoffs/");
}

export function groupMemoryPagesByFolder(
  pages: MemoryPageInfo[],
): Array<{ folder: string; label: string; pages: MemoryPageInfo[] }> {
  const buckets = new Map<string, MemoryPageInfo[]>();
  for (const page of pages) {
    const folder = getMemoryFolder(page.path) || "other";
    const list = buckets.get(folder) ?? [];
    list.push(page);
    buckets.set(folder, list);
  }

  return Array.from(buckets.entries())
    .sort(([a], [b]) => {
      const aRank = KNOWN_FOLDER_ORDER.get(a) ?? 100;
      const bRank = KNOWN_FOLDER_ORDER.get(b) ?? 100;
      if (aRank !== bRank) return aRank - bRank;
      return a.localeCompare(b);
    })
    .map(([folder, folderPages]) => ({
      folder,
      label: folder === "other" ? "Other" : `${folder}/`,
      pages: folderPages.slice().sort((a, b) => a.path.localeCompare(b.path)),
    }));
}

export function memoryPageHref(path: string): string {
  const encoded = path
    .split("/")
    .map((segment) => encodeURIComponent(segment))
    .join("/");
  return `/memory/page/${encoded}`;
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
 * Builds a lookup map of the newest known change for each page path from a
 * newest-first list of memory changes.
 */
export function buildLastChangeByPath(
  changes: MemoryChange[],
): Map<string, MemoryChange> {
  const map = new Map<string, MemoryChange>();
  for (const change of changes) {
    for (const touched of change.paths) {
      if (!map.has(touched.path)) {
        map.set(touched.path, change);
      }
    }
  }
  return map;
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
