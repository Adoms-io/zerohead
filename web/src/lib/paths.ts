/** Cross-platform path helpers for POSIX, Windows drive, and Windows UNC paths. */

export interface BreadcrumbSegment {
  label: string;
  path: string;
}

/** Whether `path` looks like an absolute POSIX, Windows drive, or Windows UNC path. */
export function looksAbsolutePath(path: string): boolean {
  return /^(\/|\\\\|[A-Za-z]:[\\/])/.test(path.trim());
}

/**
 * Splits a POSIX (`/`), Windows drive (`C:\...`), or Windows UNC (`\\server\share\...`) path
 * into `{ anchor, rest, sep }` where `anchor` is the filesystem root.
 */
function parseRoot(raw: string): { anchor: string; rest: string[]; sep: string } | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  // UNC path: \\server\share or \\server\share\a\b
  if (trimmed.startsWith("\\\\")) {
    const parts = trimmed.slice(2).split(/[\\/]+/).filter(Boolean);
    if (parts.length < 2) return null;
    const anchor = `\\\\${parts[0]}\\${parts[1]}`;
    return { anchor, rest: parts.slice(2), sep: "\\" };
  }

  // Windows drive path: C:\ or C:\a\b or C:/a/b
  const driveMatch = /^([A-Za-z]:)[\\/](.*)$/.exec(trimmed);
  if (driveMatch) {
    const drive = driveMatch[1]!.toUpperCase();
    const tail = driveMatch[2]!.split(/[\\/]+/).filter(Boolean);
    return { anchor: `${drive}\\`, rest: tail, sep: "\\" };
  }

  // POSIX path: / or /a/b
  if (trimmed.startsWith("/")) {
    const parts = trimmed.split("/").filter(Boolean);
    return { anchor: "/", rest: parts, sep: "/" };
  }

  return null;
}

/** Returns the last path segment, or `""` for roots like `/`, `C:\`, or `\\server\share`. */
export function pathBasename(path: string): string {
  const trimmed = path.trim();
  if (!trimmed) return "";
  const parsed = parseRoot(trimmed);
  if (parsed) {
    return parsed.rest.length === 0 ? "" : parsed.rest[parsed.rest.length - 1]!;
  }
  const parts = trimmed.split(/[\\/]+/).filter(Boolean);
  return parts.length === 0 ? "" : parts[parts.length - 1]!;
}

/** Returns the parent directory path, or `null` when at a root. */
export function pathParent(path: string): string | null {
  const trimmed = path.trim();
  if (!trimmed) return null;
  const parsed = parseRoot(trimmed);
  if (parsed) {
    if (parsed.rest.length === 0) return null;
    if (parsed.rest.length === 1) return parsed.anchor;
    const prefix = parsed.anchor.endsWith(parsed.sep)
      ? parsed.anchor
      : `${parsed.anchor}${parsed.sep}`;
    return `${prefix}${parsed.rest.slice(0, -1).join(parsed.sep)}`;
  }
  const sep = trimmed.includes("\\") && !trimmed.includes("/") ? "\\" : "/";
  const parts = trimmed.split(/[\\/]+/).filter(Boolean);
  if (parts.length <= 1) return null;
  return parts.slice(0, -1).join(sep);
}

/** Splits an absolute path into clickable breadcrumb segments from its root down to itself. */
export function splitBreadcrumbs(path: string): BreadcrumbSegment[] {
  const trimmed = path.trim();
  if (!trimmed) return [];
  const parsed = parseRoot(trimmed);
  if (!parsed) {
    return [{ label: trimmed, path: trimmed }];
  }

  const segments: BreadcrumbSegment[] = [{ label: parsed.anchor, path: parsed.anchor }];
  let acc = parsed.anchor;
  for (const part of parsed.rest) {
    acc = acc.endsWith(parsed.sep) ? `${acc}${part}` : `${acc}${parsed.sep}${part}`;
    segments.push({ label: part, path: acc });
  }
  return segments;
}

/** Joins `base` and `child` using the style of `base` (backslash for Windows, slash for POSIX). */
export function joinChildPath(base: string, child: string): string {
  const trimmed = base.trim();
  const sep =
    trimmed.startsWith("\\\\") ||
    (/^[A-Za-z]:/.test(trimmed) && !(trimmed.includes("/") && !trimmed.includes("\\")))
      ? "\\"
      : "/";
  const cleanBase =
    trimmed === "/" || /^[A-Za-z]:[\\/]?$/.test(trimmed)
      ? trimmed.endsWith(sep)
        ? trimmed
        : `${trimmed}${sep}`
      : trimmed.replace(/[\\/]+$/, "");
  return cleanBase.endsWith(sep) ? `${cleanBase}${child}` : `${cleanBase}${sep}${child}`;
}
