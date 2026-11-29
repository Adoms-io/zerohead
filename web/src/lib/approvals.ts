import { isApiError } from "../api/types";

/** Default path where the server writes a decision into company memory. */
export function approvalDecisionPath(approvalId: string): string {
  return `decisions/approval-${approvalId}.md`;
}

/**
 * Finds the decision page for `approvalId` in company memory, including collision-suffixed
 * paths (`decisions/approval-<id>-2.md`, `-3.md`, …) when an earlier page already existed.
 */
export function findApprovalDecisionPath(
  approvalId: string,
  paths: Iterable<string>,
): string | null {
  const prefix = `decisions/approval-${approvalId}`;
  const exact = `${prefix}.md`;
  let foundExact = false;
  let bestSuffix = 0;
  let bestSuffixedPath: string | null = null;
  for (const path of paths) {
    if (path === exact) {
      foundExact = true;
      continue;
    }
    if (!path.startsWith(`${prefix}-`) || !path.endsWith(".md")) continue;
    const raw = path.slice(prefix.length + 1, -3);
    if (!/^\d+$/.test(raw)) continue;
    const n = Number(raw);
    if (n > bestSuffix) {
      bestSuffix = n;
      bestSuffixedPath = path;
    }
  }
  return bestSuffixedPath ?? (foundExact ? exact : null);
}

/** What the owner sees when a decision is refused, in plain words. */
export function describeDecideError(error: unknown): {
  message: string;
  stale: boolean;
} {
  if (isApiError(error)) {
    if (error.code === "conflict") {
      return {
        message:
          "This approval was already decided, maybe from another device. The decision shown below is the one that counts. Nothing was changed.",
        stale: true,
      };
    }
    if (error.code === "not_found") {
      return {
        message: "This approval no longer exists. Nothing was changed.",
        stale: true,
      };
    }
    const detail = error.message.trim();
    return {
      message: detail
        ? `The server refused the decision: ${detail}`
        : "The server refused the decision.",
      stale: false,
    };
  }
  return {
    message:
      error instanceof Error && error.message.trim()
        ? error.message
        : "Could not save the decision. Check the connection and try again.",
    stale: false,
  };
}
