import { Link } from "react-router";
import { Plus } from "lucide-react";
import type { Task } from "../../api/types";
import { PriorityBadge, TaskStatusIcon } from "../Badges";
import { Button, Card } from "../ui";

export interface AgentTasksCardProps {
  agentName: string;
  tasks: Task[];
  loading: boolean;
  /** Left out for a retired agent: nothing on its page gives it work. */
  onAssignTask?: (() => void) | undefined;
}

export function AgentTasksCard({
  agentName,
  tasks,
  loading,
  onAssignTask,
}: AgentTasksCardProps) {
  return (
    <Card className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold text-[var(--text)]">
          Assigned tasks ({tasks.length})
        </h2>
        {onAssignTask ? (
          <Button size="sm" variant="secondary" onClick={onAssignTask}>
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            Assign task
          </Button>
        ) : null}
      </div>

      {loading ? (
        <p className="text-xs text-[var(--text-muted)]">Loading tasks…</p>
      ) : tasks.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">
          No tasks are currently assigned to {agentName}.
        </p>
      ) : (
        <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
          {tasks.map((task) => (
            <li key={task.id}>
              <Link
                to={`/tasks/${task.id}`}
                className="flex items-center justify-between gap-2 px-3 py-2.5 text-sm hover:bg-[var(--surface-hover)]"
              >
                <span className="flex min-w-0 items-center gap-2">
                  <TaskStatusIcon status={task.status} className="h-4 w-4 shrink-0" />
                  <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                    #{task.number}
                  </span>
                  <span className="truncate text-[var(--text)]">{task.title}</span>
                </span>
                <PriorityBadge priority={task.priority} />
              </Link>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
