import type { Approval, ApprovalDecision, DeleteRequest, HireRequest } from "../api/types";
import { ADAPTER_LABELS } from "./format";

/** The kind of an approval an agent raised with `hire_agent` (`plan/21`). */
export const HIRE_AGENT_KIND = "hire_agent";

/** The tool, with its model when one was asked for: "Claude Code, model sonnet". */
function toolWords(hire: HireRequest): string {
  const tool = ADAPTER_LABELS[hire.adapter] ?? hire.adapter;
  return hire.model ? `${tool}, model ${hire.model}` : tool;
}

/** The facts of a hire, in the order the owner reads them. The first instructions go apart. */
export function hireFacts(hire: HireRequest): { label: string; value: string }[] {
  return [
    { label: "Name", value: hire.name },
    { label: "Role", value: hire.title },
    { label: "Tool", value: toolWords(hire) },
    { label: "Why", value: hire.reason },
  ];
}

/** One line for a list: "Wants to hire Bo, Tester, on Claude Code." */
export function hireSummary(hire: HireRequest): string {
  return `Wants to hire ${hire.name}, ${hire.title}, on ${ADAPTER_LABELS[hire.adapter] ?? hire.adapter}.`;
}

/** One line for a list: "Wants Tim, Toolsmith, deleted for good." (`plan/23`) */
export function deleteSummary(request: DeleteRequest): string {
  return `Wants ${request.name}, ${request.title}, deleted for good.`;
}

/**
 * What the owner is told once a decision is saved. Approving a hire can come back rejected,
 * with the computer's words why (`Not hired: …`): that is said as it is, and that nothing was made.
 */
export function decidedWords(
  choice: ApprovalDecision,
  saved: Approval,
  agentName: string,
  withReason: boolean,
): string {
  const again = `${agentName} will run again once${withReason ? ", and is shown your reason" : ""}.`;
  if (saved.hire && choice === "approved") {
    if (saved.status === "approved") {
      return `Approved. ${saved.hire.name} is in the team, paused: resume it to start its introduction. ${again}`;
    }
    const why = saved.reason?.trim() || "Not hired.";
    return `${why} Nothing was made. ${again}`;
  }
  if (saved.delete && choice === "approved") {
    if (saved.status === "approved") return `Approved. ${saved.delete.name} is deleted for good. ${again}`;
    const why = saved.reason?.trim() || "Not deleted.";
    return `${why} Nothing was deleted. ${again}`;
  }
  return `${choice === "approved" ? "Approved" : "Rejected"}. ${again}`;
}

/** The choices of the agent's line "Can change its own instructions". */
export type OwnInstructionsChoice = "company" | "on" | "off";

/** What the line says: the agent's own value, or the company's, saying which. */
export function ownInstructionsWords(own: boolean | null | undefined, company: boolean): string {
  if (own == null) return `Company setting (${company ? "On" : "Off"})`;
  return own ? "On" : "Off";
}

/** The choice the agent's value is now. */
export function ownInstructionsCurrent(own: boolean | null | undefined): OwnInstructionsChoice {
  if (own == null) return "company";
  return own ? "on" : "off";
}

/** What `agents.update` sends for a choice: `null` follows the company. */
export function ownInstructionsChoice(choice: OwnInstructionsChoice): boolean | null {
  return choice === "company" ? null : choice === "on";
}
