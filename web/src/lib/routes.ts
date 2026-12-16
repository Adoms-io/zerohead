import type { MediaLibraryItem } from "../api/types";

/**
 * Maps a detail route to its parent list route when switching companies or computers so an ID
 * belonging to the previous company or computer is never looked up on the next one.
 */
export function listRouteForDetailPath(pathname: string): string | null {
  if (pathname.startsWith("/chat/")) return "/chat";
  if (pathname.startsWith("/assistants/")) return "/assistants";
  if (pathname.startsWith("/tasks/")) return "/tasks";
  if (pathname.startsWith("/agents/")) return "/agents";
  if (pathname.startsWith("/runs/")) return "/tasks";
  if (pathname.startsWith("/memory/page/") || pathname === "/memory/new") return "/memory";
  if (pathname.startsWith("/approvals/")) return "/approvals";
  if (pathname.startsWith("/connectors/")) return "/connectors";
  if (pathname.startsWith("/routines/")) return "/routines";
  return null;
}

export function mediaSourceRoute({ source_kind, attachment }: MediaLibraryItem): string {
  if (source_kind === "standalone_chat") return "/chat";
  if (source_kind === "assistant") return "/assistants";
  return attachment.task_id ? `/tasks/${attachment.task_id}` : "/tasks";
}
