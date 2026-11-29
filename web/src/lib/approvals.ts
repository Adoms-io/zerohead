import { isApiError } from "../api/types";

/** Where the server writes a decision into company memory. */
export function approvalDecisionPath(approvalId: string): string {
  return `decisions/approval-${approvalId}.md`;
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
