import type {
  Approval,
  ConnectorApproval,
  ConnectorAuth,
  ConnectorCallStatus,
  ConnectorGrantScope,
  ConnectorTestError,
} from "../api/types";

/**
 * Text that came from an outside server (a tool's description, a result summary) is shown as
 * plain text, cut to this many characters. Nothing from outside becomes HTML or a link.
 */
export const MAX_OUTSIDE_TEXT_CHARS = 280;

export function capOutsideText(text: string, max = MAX_OUTSIDE_TEXT_CHARS): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

export function describeApproval(rule: ConnectorApproval): string {
  switch (rule.type) {
    case "always":
      return "Every call needs your approval.";
    case "never":
      return "No call needs your approval.";
    case "only":
      return rule.tools.length === 0
        ? "No call needs your approval."
        : `Only these need your approval: ${rule.tools.join(", ")}.`;
    case "all_except":
      return rule.tools.length === 0
        ? "Every call needs your approval."
        : `Everything needs your approval except: ${rule.tools.join(", ")}.`;
  }
}

/** Whether a call to `tool` needs approval under the rule. A tool the server adds later follows
 *  the rule's default. */
export function needsApproval(rule: ConnectorApproval, tool: string): boolean {
  switch (rule.type) {
    case "always":
      return true;
    case "never":
      return false;
    case "only":
      return rule.tools.includes(tool);
    case "all_except":
      return !rule.tools.includes(tool);
  }
}

export function describeScope(scope: ConnectorGrantScope): string {
  return scope.type === "connector"
    ? "Every tool"
    : `Only ${scope.tools.join(", ")}`;
}

export function describeAuth(auth: ConnectorAuth): string {
  switch (auth.type) {
    case "none":
      return "No credential";
    case "bearer":
      return "Bearer token";
    case "header":
      return `Header ${auth.name}`;
  }
}

export const CALL_STATUS_LABEL: Record<ConnectorCallStatus, string> = {
  ok: "Done",
  tool_error: "The tool reported an error",
  denied: "Refused",
  needs_approval: "Waiting for your approval",
  failed: "Failed",
  timed_out: "Timed out",
  cancelled: "Cancelled",
};

export type CallTone = "good" | "warn" | "bad" | "neutral";

export function callTone(status: ConnectorCallStatus): CallTone {
  switch (status) {
    case "ok":
      return "good";
    case "needs_approval":
      return "warn";
    case "denied":
    case "cancelled":
      return "neutral";
    default:
      return "bad";
  }
}

const FAILURE_WORDS: Record<string, string> = {
  timed_out: "The server took too long.",
  cancelled: "The test was cancelled.",
  unauthorized: "The server refused the credential.",
  not_found: "The server could not find that resource.",
  unreachable: "The server could not be reached.",
  protocol: "The server did not answer the way an MCP server does.",
  too_large: "The server sent more than zerohead accepts.",
  unsupported: "The server asked for something this version cannot do.",
};

/** The failure in zerohead's words, then the detail the gateway wrote (never a secret). */
export function describeTestFailure(error: ConnectorTestError): string {
  const lead = FAILURE_WORDS[error.kind] ?? "The test failed.";
  return error.detail ? `${lead} ${error.detail}` : lead;
}

/** Tool names typed as a list: commas or spaces, no empty entries, no repeats. */
export function parseToolNames(text: string): string[] {
  return Array.from(new Set(text.split(/[\s,]+/).filter(Boolean)));
}

export type ExternalState = "waiting" | "ready" | "used" | "expired" | "rejected";

/** Where an outside call's approval stands: only "ready" lets the repeated call run. */
export function externalState(approval: Approval, now: number): ExternalState | null {
  const external = approval.external;
  if (!external) return null;
  if (approval.status === "rejected") return "rejected";
  if (external.used_at != null) return "used";
  if (approval.status === "pending") return "waiting";
  if (external.expires_at != null && external.expires_at <= now) return "expired";
  return "ready";
}

export const EXTERNAL_STATE_TEXT: Record<ExternalState, string> = {
  waiting: "Waiting for your decision. Nothing has been called.",
  ready: "Approved. The agent is told to run exactly this call, once.",
  used: "No longer usable: it was used, or the connector changed or was removed.",
  expired: "Expired. It was not used in time, so it authorises nothing.",
  rejected: "Rejected. Nothing was called.",
};
