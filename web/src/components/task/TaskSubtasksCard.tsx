import { Link } from "react-router";
import { GitBranch, Plus } from "lucide-react";
import type { Task } from "../../api/types";
import { TASK_STATUS_LABELS } from "../../lib/format";
import { TaskStatusIcon } from "../Badges";
import { Button, Card } from "../ui";

export interface TaskSubtasksCardProps {
  parentTask: Task | null;
  subtasks: Task[];
  onOpenAddSubtask: () => void;
}

export function TaskSubtasksCard({
  parentTask,
  subtasks,
  onOpenAddSubtask,
}: TaskSubtasksCardProps) {
  return (
    <Card className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <GitBranch className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Parent &amp; Subtasks
        </h2>
        <Button size="sm" variant="secondary" onClick={onOpenAddSubtask}>
          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          Add subtask
        </Button>
      </div>

      {parentTask ? (
        <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2 text-sm">
          <div className="min-w-0">
            <span className="text-xs text-[var(--text-muted)]">Parent: </span>
            <Link
              to={`/tasks/${parentTask.id}`}
              className="font-medium text-[var(--accent-text)] hover:underline break-words"
            >
              #{parentTask.number} {parentTask.title}
            </Link>
          </div>
          <TaskStatusIcon status={parentTask.status} />
        </div>
      ) : null}

      {subtasks.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">No subtasks yet.</p>
      ) : (
        <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
          {subtasks.map((child) => (
            <li key={child.id}>
              <Link
                to={`/tasks/${child.id}`}
                className="flex items-center justify-between gap-2 px-3 py-2.5 text-sm hover:bg-[var(--surface-hover)]"
              >
                <span className="flex min-w-0 items-center gap-2">
                  <TaskStatusIcon
                    status={child.status}
                    className="h-3.5 w-3.5 shrink-0"
                  />
                  <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                    #{child.number}
                  </span>
                  <span className="truncate text-[var(--text)]">{child.title}</span>
                </span>
                <span className="shrink-0 text-xs text-[var(--text-muted)]">
                  {TASK_STATUS_LABELS[child.status]}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
