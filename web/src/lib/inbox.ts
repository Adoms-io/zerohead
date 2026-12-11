// Pure helpers for the owner's Inbox (`plan/29`): grouping into Needs you / To read / Earlier,
// plain-English labels, links to targets, and summary sentence.
import type { InboxItem, InboxItemKind } from "../api/types";

export function needsAnswer(kind: InboxItemKind): boolean {
  return (
    kind === "question" ||
    kind === "decision" ||
    kind === "approval" ||
    kind === "team_task" ||
    kind === "skill_proposal"
  );
}

export const INBOX_KIND_LABEL: Record<InboxItemKind, string> = {
  question: "Question",
  decision: "Decision",
  review: "Review",
  note: "Note",
  approval: "Approval",
  team_task: "Pick an agent",
  in_review: "In review",
  failed_run: "Run failed",
  routine_result: "Routine",
  routine_paused: "Routine paused",
  expired_account: "Account expired",
  skill_proposal: "Skill proposal",
};

export interface InboxSections {
  needsYou: InboxItem[];
  toRead: InboxItem[];
  earlier: InboxItem[];
}

/** Splits items into Needs you (open needing answer), To read (unread informational), and Earlier. */
export function partitionInbox(items: readonly InboxItem[]): InboxSections {
  const needsYou: InboxItem[] = [];
  const toRead: InboxItem[] = [];
  const earlier: InboxItem[] = [];
  for (const item of items) {
    if (item.done_at == null && needsAnswer(item.kind)) {
      needsYou.push(item);
    } else if (item.done_at == null && item.read_at == null) {
      toRead.push(item);
    } else {
      earlier.push(item);
    }
  }
  return { needsYou, toRead, earlier };
}

/** Where opening an Inbox item navigates, if it points to another screen. */
export function inboxTargetLink(
  item: InboxItem,
  chatThreads?: ReadonlyMap<string, string>,
  independentAgentIds?: ReadonlySet<string>,
): { to: string; label: string } | null {
  if (item.approval_id) return { to: `/approvals/${item.approval_id}`, label: "Open approval" };
  if (item.proposal_id) {
    if (item.agent_id && independentAgentIds?.has(item.agent_id)) {
      return {
        to: `/agents/${encodeURIComponent(item.agent_id)}/memory/proposals`,
        label: "Review in Proposals",
      };
    }
    return { to: "/memory/proposals", label: "Review in Proposals" };
  }
  if (item.task_id) {
    const chatAgentId = chatThreads?.get(item.task_id);
    if (chatAgentId) {
      return { to: `/assistants/${chatAgentId}/${item.task_id}`, label: "Open chat" };
    }
    return { to: `/tasks/${item.task_id}`, label: "Open task" };
  }
  if (item.run_id) return { to: `/runs/${item.run_id}`, label: "Open run" };
  if (item.routine_id) return { to: `/routines/${item.routine_id}`, label: "Open routine" };
  if (item.connector_id) return { to: `/connectors/${item.connector_id}`, label: "Open connector" };
  return null;
}

/** Plain summary sentence under the Inbox title. */
export function inboxSubtitle(needsCount: number, toReadCount: number): string {
  const parts: string[] = [];
  if (needsCount > 0) parts.push(`${needsCount} needing your answer`);
  if (toReadCount > 0) parts.push(`${toReadCount} to read`);
  if (parts.length === 0) return "You are all caught up.";
  return `${parts.join(", ")}.`;
}
