import {
  AlertTriangle,
  Ban,
  CheckCircle2,
  Circle,
  CircleDashed,
  CircleDot,
  Clock,
  Eye,
  PauseCircle,
  PlayCircle,
  ShieldAlert,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import type {
  AgentStatus,
  AgentTrust,
  ConnectionState,
  RunStatus,
  TaskPriority,
  TaskStatus,
} from "../api/types";
import {
  RUN_STATUS_LABELS,
  TASK_PRIORITY_LABELS,
  TASK_STATUS_LABELS,
} from "../lib/format";

export function TaskStatusIcon({
  status,
  className = "h-4 w-4",
}: {
  status: TaskStatus;
  className?: string;
}) {
  switch (status) {
    case "backlog":
      return <CircleDashed className={`${className} text-[var(--text-muted)]`} aria-hidden="true" />;
    case "todo":
      return <Circle className={`${className} text-[var(--text-secondary)]`} aria-hidden="true" />;
    case "in_progress":
      return <CircleDot className={`${className} text-[var(--accent)]`} aria-hidden="true" />;
    case "in_review":
      return <Eye className={`${className} text-[var(--accent)]`} aria-hidden="true" />;
    case "blocked":
      return <AlertTriangle className={`${className} text-[var(--text)]`} aria-hidden="true" />;
    case "done":
      return <CheckCircle2 className={`${className} text-[var(--success)]`} aria-hidden="true" />;
    case "cancelled":
      return <Ban className={`${className} text-[var(--text-muted)]`} aria-hidden="true" />;
  }
}

export function TaskStatusBadge({ status }: { status: TaskStatus }) {
  return (
    <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-secondary)]">
      <TaskStatusIcon status={status} className="h-3.5 w-3.5" />
      {TASK_STATUS_LABELS[status]}
    </span>
  );
}

const priorityClasses: Record<TaskPriority, string> = {
  urgent: "border-[var(--danger)]/35 bg-[var(--danger-soft)] text-[var(--danger)]",
  high: "border-[var(--border-strong)] bg-[var(--surface-subtle)] text-[var(--text)]",
  medium: "border-[var(--border)] bg-[var(--surface-subtle)] text-[var(--text-secondary)]",
  low: "border-[var(--border)] bg-transparent text-[var(--text-muted)]",
};

export function PriorityBadge({ priority }: { priority: TaskPriority }) {
  return (
    <span
      className={`inline-flex items-center rounded-md border px-1.5 py-0.5 text-xs font-medium ${priorityClasses[priority]}`}
    >
      {TASK_PRIORITY_LABELS[priority]}
    </span>
  );
}

export function AgentStatusBadge({ status }: { status: AgentStatus }) {
  const active = status === "active";
  return (
    <span
      className={`inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-xs font-medium ${
        active
          ? "border-[var(--success)]/30 bg-[var(--success-soft)] text-[var(--success)]"
          : "border-[var(--border)] bg-[var(--surface-subtle)] text-[var(--text-muted)]"
      }`}
    >
      {active ? (
        <PlayCircle className="h-3 w-3" aria-hidden="true" />
      ) : (
        <PauseCircle className="h-3 w-3" aria-hidden="true" />
      )}
      {active ? "Active" : "Paused"}
    </span>
  );
}

export function AgentTrustBadge({ trust }: { trust: AgentTrust }) {
  const trusted = trust === "trusted";
  return (
    <span
      className={`inline-flex items-center gap-1 rounded-md border px-2 py-0.5 text-xs font-medium ${
        trusted
          ? "border-[var(--border)] bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
          : "border-[var(--border-strong)] bg-[var(--surface-subtle)] text-[var(--text)]"
      }`}
    >
      {trusted ? (
        <ShieldCheck className="h-3 w-3" aria-hidden="true" />
      ) : (
        <ShieldAlert className="h-3 w-3" aria-hidden="true" />
      )}
      {trusted ? "Trusted" : "Low trust"}
    </span>
  );
}

export function RunStatusBadge({ status }: { status: RunStatus }) {
  switch (status) {
    case "running":
      return (
        <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-secondary)]">
          <span className="h-2 w-2 rounded-full bg-[var(--water)] animate-pulse-dot" />
          {RUN_STATUS_LABELS[status]}
        </span>
      );
    case "queued":
      return (
        <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-secondary)]">
          <Clock className="h-3 w-3" aria-hidden="true" />
          {RUN_STATUS_LABELS[status]}
        </span>
      );
    case "succeeded":
      return (
        <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--success)]/30 bg-[var(--success-soft)] px-2 py-0.5 text-xs font-medium text-[var(--success)]">
          <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
          {RUN_STATUS_LABELS[status]}
        </span>
      );
    case "failed":
    case "timed_out":
      return (
        <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--danger)]/35 bg-[var(--danger-soft)] px-2 py-0.5 text-xs font-medium text-[var(--danger)]">
          <XCircle className="h-3 w-3" aria-hidden="true" />
          {RUN_STATUS_LABELS[status]}
        </span>
      );
    case "cancelled":
      return (
        <span className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-muted)]">
          <Ban className="h-3 w-3" aria-hidden="true" />
          {RUN_STATUS_LABELS[status]}
        </span>
      );
  }
}

export function ConnectionPill({
  state,
  compact = false,
}: {
  state: ConnectionState;
  compact?: boolean;
}) {
  const config: Record<
    ConnectionState,
    { dot: string; label: string; tone: string }
  > = {
    connected: {
      dot: "bg-[var(--success)]",
      label: "Connected",
      tone: "text-[var(--text-secondary)]",
    },
    connecting: {
      dot: "bg-[var(--accent)] animate-pulse-dot",
      label: "Connecting",
      tone: "text-[var(--text-secondary)]",
    },
    authenticating: {
      dot: "bg-[var(--accent)] animate-pulse-dot",
      label: "Signing in",
      tone: "text-[var(--text-secondary)]",
    },
    reconnecting: {
      dot: "bg-[var(--text-muted)] animate-pulse-dot",
      label: "Reconnecting",
      tone: "text-[var(--text-secondary)]",
    },
    disconnected: {
      dot: "bg-[var(--danger)]",
      label: "Disconnected",
      tone: "text-[var(--danger)]",
    },
    revoked: {
      dot: "bg-[var(--danger)]",
      label: "Revoked",
      tone: "text-[var(--danger)]",
    },
    blocked: {
      dot: "bg-[var(--danger)]",
      label: "Cannot connect",
      tone: "text-[var(--danger)]",
    },
    unpaired: {
      dot: "bg-[var(--text-muted)]",
      label: "Unpaired",
      tone: "text-[var(--text-muted)]",
    },
  };
  const current = config[state];
  return (
    <span
      className={`inline-flex items-center gap-1.5 text-xs font-medium ${current.tone}`}
      title={current.label}
    >
      <span className={`h-2 w-2 shrink-0 rounded-full ${current.dot}`} />
      {compact ? <span className="sr-only">{current.label}</span> : <span>{current.label}</span>}
    </span>
  );
}
