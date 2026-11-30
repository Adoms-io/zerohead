import { isApiError } from "../api/types";

/**
 * Formats an API or runtime error into a clear, actionable message.
 * Handles known RPC error codes specifically rather than showing raw errors everywhere.
 */
export function formatErrorMessage(error: unknown, fallback: string): string {
  if (isApiError(error)) {
    const detail = error.message.trim();
    switch (error.code) {
      case "unauthenticated":
        return detail || "Authentication failed. Pair this device again to continue.";
      case "forbidden":
        return detail
          ? `Action not allowed: ${detail}`
          : "You do not have permission to perform this action.";
      case "not_found":
        return detail || "The requested item could not be found.";
      case "budget_exceeded":
        return detail
          ? `Budget limit reached: ${detail}`
          : "Budget limit reached. Increase the budget before continuing.";
      case "conflict":
        return detail || "This item changed or is in a conflicting state. Refresh and try again.";
      case "invalid":
        return detail || "Please check your input and try again.";
      case "internal":
        return detail || fallback;
    }
  }
  if (error instanceof Error && error.message.trim()) {
    return error.message;
  }
  return fallback;
}
