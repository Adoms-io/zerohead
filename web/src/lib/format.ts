import type {
  Actor,
  AdapterKind,
  Agent,
  AgentId,
  RunStatus,
  TaskKind,
  TaskPriority,
  TaskStatus,
} from "../api/types";

export const TASK_STATUS_ORDER: TaskStatus[] = [
  "in_progress",
  "in_review",
  "todo",
  "blocked",
  "backlog",
  "done",
  "cancelled",
];

export const TASK_STATUS_LABELS: Record<TaskStatus, string> = {
  backlog: "Backlog",
  todo: "To do",
  in_progress: "In progress",
  in_review: "In review",
  blocked: "Blocked",
  done: "Done",
  cancelled: "Cancelled",
};

export const TASK_PRIORITY_ORDER: TaskPriority[] = [
  "urgent",
  "high",
  "medium",
  "low",
];

export const TASK_PRIORITY_LABELS: Record<TaskPriority, string> = {
  urgent: "Urgent",
  high: "High",
  medium: "Medium",
  low: "Low",
};

export const TASK_KIND_ORDER: TaskKind[] = ["work", "chat", "routine_run"];

export const TASK_KIND_LABELS: Record<TaskKind, string> = {
  work: "Work",
  chat: "Chat",
  routine_run: "Routine",
};

export const RUN_STATUS_LABELS: Record<RunStatus, string> = {
  queued: "Queued",
  running: "Running",
  succeeded: "Succeeded",
  failed: "Failed",
  cancelled: "Cancelled",
  timed_out: "Timed out",
};

export const ADAPTER_LABELS: Record<AdapterKind, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  opencode: "OpenCode",
  cursor: "Cursor",
  pi: "Pi",
  http: "HTTP",
  process: "Process",
};

export const ADAPTER_KINDS: AdapterKind[] = [
  "claude_code",
  "codex",
  "opencode",
  "cursor",
  "pi",
  "http",
  "process",
];

export function formatRelativeTime(timestampMs: number | null | undefined): string {
  if (!timestampMs) return "Never";
  const diffMs = Date.now() - timestampMs;
  const absSec = Math.floor(Math.abs(diffMs) / 1000);
  if (absSec < 5) return "just now";
  if (absSec < 60) return `${absSec}s ago`;
  const min = Math.floor(absSec / 60);
  if (min < 60) return `${min}m ago`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}h ago`;
  const day = Math.floor(hr / 24);
  if (day < 30) return `${day}d ago`;
  return new Date(timestampMs).toLocaleDateString();
}

export function formatTimestamp(timestampMs: number | null | undefined): string {
  if (!timestampMs) return "—";
  return new Date(timestampMs).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function formatDuration(
  startedAt: number | null | undefined,
  finishedAt: number | null | undefined,
  nowMs?: number,
): string {
  if (!startedAt) return "—";
  const end = finishedAt ?? nowMs ?? Date.now();
  const totalSec = Math.max(0, Math.round((end - startedAt) / 1000));
  if (totalSec < 60) return `${totalSec}s`;
  const min = Math.floor(totalSec / 60);
  const sec = totalSec % 60;
  if (min < 60) return sec > 0 ? `${min}m ${sec}s` : `${min}m`;
  const hr = Math.floor(min / 60);
  const remMin = min % 60;
  return `${hr}h ${remMin}m`;
}

export function formatCostE7(costE7: number | null | undefined): string | null {
  if (costE7 === null || costE7 === undefined) return null;
  const dollars = costE7 / 10_000_000;
  if (dollars === 0) return "$0.00";
  if (dollars < 0.01) return `$${dollars.toFixed(4)}`;
  return `$${dollars.toFixed(2)}`;
}

export function formatTokens(
  input: number | null | undefined,
  output: number | null | undefined,
): string | null {
  if (input == null && output == null) return null;
  const fmt = (n: number) =>
    n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n);
  return `${fmt(input ?? 0)} in / ${fmt(output ?? 0)} out`;
}

export function formatHeartbeat(seconds: number | null | undefined): string {
  if (!seconds) return "On wake only";
  if (seconds < 60) return `Every ${seconds}s`;
  if (seconds % 3600 === 0) {
    const h = seconds / 3600;
    return h === 1 ? "Every hour" : `Every ${h}h`;
  }
  if (seconds % 60 === 0) {
    const m = seconds / 60;
    return m === 1 ? "Every 1m" : `Every ${m}m`;
  }
  return `Every ${seconds}s`;
}

export function formatActor(
  actor: Actor,
  agentsById: Map<AgentId, Agent>,
): string {
  if (actor === "user") return "You";
  if (actor === "system") return "System";
  if (actor.startsWith("agent:")) {
    const id = actor.slice("agent:".length);
    const agent = agentsById.get(id);
    return agent ? agent.name : `Agent ${id.slice(0, 8)}`;
  }
  return actor;
}

export function getAdapterConfigRecord(
  config: unknown,
): Record<string, unknown> {
  if (config && typeof config === "object" && !Array.isArray(config)) {
    return config as Record<string, unknown>;
  }
  return {};
}

export function getSubtreeIds<T extends { id: string }>(
  items: readonly T[],
  rootId: string,
  getParentId: (item: T) => string | null,
): Set<string> {
  const result = new Set<string>([rootId]);
  let added = true;
  while (added) {
    added = false;
    for (const item of items) {
      const parentId = getParentId(item);
      if (parentId && result.has(parentId) && !result.has(item.id)) {
        result.add(item.id);
        added = true;
      }
    }
  }
  return result;
}

export function getAgentSubtreeIds(
  agents: Agent[],
  rootId: AgentId,
): Set<AgentId> {
  return getSubtreeIds(agents, rootId, (agent) => agent.reports_to);
}
