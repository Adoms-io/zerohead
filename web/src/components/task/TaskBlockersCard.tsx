import { useState } from "react";
import { Link } from "react-router";
import { AlertTriangle, X } from "lucide-react";
import type { Task, TaskId } from "../../api/types";
import { TaskStatusIcon } from "../Badges";
import { Button, Card, Select } from "../ui";

export interface TaskBlockersCardProps {
  task: Task;
  tasksById: Map<TaskId, Task>;
  blockerCandidates: Task[];
  disabled?: boolean;
  onUpdateBlockers: (nextBlockers: TaskId[]) => Promise<boolean>;
}

export function TaskBlockersCard({
  task,
  tasksById,
  blockerCandidates,
  disabled = false,
  onUpdateBlockers,
}: TaskBlockersCardProps) {
  const [blockerToAdd, setBlockerToAdd] = useState("");

  async function handleAdd() {
    if (!blockerToAdd) return;
    const ok = await onUpdateBlockers([...task.blocked_by, blockerToAdd]);
    if (ok) {
      setBlockerToAdd("");
    }
  }

  return (
    <Card className="space-y-3 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <AlertTriangle className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Blockers
      </h2>

      {task.blocked_by.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">
          No blockers. Agents cannot mark a task done while it has open blockers.
        </p>
      ) : (
        <ul className="space-y-1.5">
          {task.blocked_by.map((blockerId) => {
            const blocker = tasksById.get(blockerId);
            return (
              <li
                key={blockerId}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg)] px-3 py-2 text-sm"
              >
                {blocker ? (
                  <Link
                    to={`/tasks/${blocker.id}`}
                    className="flex min-w-0 items-center gap-2 hover:underline"
                  >
                    <TaskStatusIcon
                      status={blocker.status}
                      className="h-3.5 w-3.5 shrink-0"
                    />
                    <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                      #{blocker.number}
                    </span>
                    <span className="truncate text-[var(--text)]">{blocker.title}</span>
                  </Link>
                ) : (
                  <span className="font-mono text-xs text-[var(--text-muted)]">
                    {blockerId}
                  </span>
                )}
                <button
                  type="button"
                  aria-label={`Remove blocker ${blocker ? blocker.title : blockerId}`}
                  disabled={disabled}
                  onClick={() =>
                    void onUpdateBlockers(
                      task.blocked_by.filter((id) => id !== blockerId),
                    )
                  }
                  className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--danger)] cursor-pointer disabled:opacity-50"
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              </li>
            );
          })}
        </ul>
      )}

      {blockerCandidates.length > 0 ? (
        <div className="flex gap-2">
          <label htmlFor="add-blocker-select" className="sr-only">
            Add blocker task
          </label>
          <Select
            id="add-blocker-select"
            value={blockerToAdd}
            onChange={(e) => setBlockerToAdd(e.target.value)}
            disabled={disabled}
          >
            <option value="">Add a blocker…</option>
            {blockerCandidates.map((candidate) => (
              <option key={candidate.id} value={candidate.id}>
                #{candidate.number} {candidate.title}
              </option>
            ))}
          </Select>
          <Button
            size="sm"
            variant="secondary"
            disabled={!blockerToAdd || disabled}
            onClick={() => void handleAdd()}
          >
            Add
          </Button>
        </div>
      ) : null}
    </Card>
  );
}
