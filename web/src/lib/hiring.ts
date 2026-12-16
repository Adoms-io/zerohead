import type { Approval, ApprovalDecision, DeleteRequest, HireRequest, Project } from "../api/types";
import { specFor } from "./agentSettings";
import { fallbackTargetLabel } from "./fallback";
import { ADAPTER_LABELS, formatHeartbeat, getAdapterConfigRecord } from "./format";

/** The kind of an approval an agent raised with `hire_agent` (`plan/21`). */
export const HIRE_AGENT_KIND = "hire_agent";

/** The tool, with its model when one was asked for: "Claude Code, model sonnet". */
function toolWords(hire: HireRequest): string {
  const tool = ADAPTER_LABELS[hire.adapter] ?? hire.adapter;
  return hire.model ? `${tool}, model ${hire.model}` : tool;
}

/**
 * The projects a hire carries, in words: names from `projects` when they are known, an id on its
 * own when not, and the default said beside its name. An empty list says nothing.
 */
function projectWords(hire: HireRequest, projects?: Project[]): string | null {
  if (!hire.project_ids || hire.project_ids.length === 0) return null;
  const nameOf = (id: string) => projects?.find((p) => p.id === id)?.name ?? id;
  const names = hire.project_ids.map((id) =>
    id === hire.default_project_id ? `${nameOf(id)} (default)` : nameOf(id),
  );
  return names.join(", ");
}

/** The facts of a hire, in the order the owner reads them. The first instructions go apart. */
export function hireFacts(
  hire: HireRequest,
  projects?: Project[],
): { label: string; value: string }[] {
  const facts: { label: string; value: string }[] = [
    { label: "Name", value: hire.name },
    { label: "Role", value: hire.title },
    { label: "Tool", value: toolWords(hire) },
  ];
  const team = hire.team_name ?? hire.team_id;
  if (team) facts.push({ label: "Team", value: team });
  const projectsLine = projectWords(hire, projects);
  if (projectsLine) facts.push({ label: "Projects", value: projectsLine });
  if (hire.heartbeat_interval_s != null) {
    facts.push({ label: "Wakes", value: formatHeartbeat(hire.heartbeat_interval_s) });
  }
  if (hire.trust) {
    facts.push({ label: "Memory trust", value: hire.trust === "trusted" ? "Trusted" : "Low" });
  }
  if (hire.can_edit_own_instructions != null) {
    facts.push({
      label: "Can change its own instructions",
      value: hire.can_edit_own_instructions ? "On" : "Off",
    });
  }
  if (hire.use_all_connectors != null) {
    facts.push({ label: "Uses every connector", value: hire.use_all_connectors ? "On" : "Off" });
  }
  if (hire.fallback_mode) {
    const chain = hire.fallback_chain ?? [];
    const mode = hire.fallback_mode;
    if (mode === "off") {
      facts.push({ label: "Fallback", value: "Off" });
    } else {
      const list = mode === "custom" ? chain.map(fallbackTargetLabel).join(" → ") : "";
      facts.push({
        label: "Fallback",
        value: mode === "custom" ? list || "None" : `Follows company default${list ? ` (${list})` : ""}`,
      });
    }
  }
  if (hire.workspace_mode) {
    facts.push({
      label: "Workspace",
      value: hire.workspace_mode === "worktree" ? "Worktree" : "In place",
    });
  }
  if (hire.paused) {
    facts.push({ label: "Starts paused", value: "Yes" });
  }
  if (hire.adapter_config) {
    const config = getAdapterConfigRecord(hire.adapter_config);
    const spec = specFor(hire.adapter);
    const seen = new Set<string>(["model", "env", "headers"]);
    for (const field of spec?.fields ?? []) {
      if (field.key === "model") continue;
      seen.add(field.key);
      const val = config[field.key];
      if (val == null || val === "") continue;
      const value =
        typeof val === "boolean"
          ? val
            ? "On"
            : "Off"
          : typeof val === "string" || typeof val === "number"
            ? String(val)
            : null;
      if (value != null) facts.push({ label: field.label, value });
    }
    for (const key of Object.keys(config).sort()) {
      if (seen.has(key)) continue;
      const val = config[key];
      if (val == null || val === "") continue;
      const value =
        typeof val === "boolean"
          ? val
            ? "On"
            : "Off"
          : typeof val === "string" || typeof val === "number"
            ? String(val)
            : null;
      if (value != null) facts.push({ label: key, value });
    }
    const secretKey = hire.adapter === "http" ? "headers" : "env";
    const secrets = getAdapterConfigRecord(config[secretKey]);
    const names = Object.keys(secrets).sort();
    if (names.length > 0) {
      facts.push({
        label: secretKey === "headers" ? "Headers" : "Environment",
        value: names.join(", "),
      });
    }
  }
  facts.push({ label: "Why", value: hire.reason });
  return facts;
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
