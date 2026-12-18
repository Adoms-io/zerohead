import * as Menu from "@radix-ui/react-dropdown-menu";
import { ChevronDown } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { useUpdateTask } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasTaskCascadeDone } from "../../api/serverInfo";
import type { CompanyId, Task, TaskStatus } from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import { TASK_PRIORITY_LABELS, TASK_STATUS_LABELS, TASK_STATUS_ORDER } from "../../lib/format";
import { isOpenTask, taskSubtree, type TaskFilter } from "../../lib/tasks";
import { AgentFace } from "../AgentFace";
import { Sheet } from "../Sheet";
import { taskPresentation, type TaskRowFacts } from "../TaskRow";
import { Button } from "../ui";

const COLUMNS: TaskStatus[] = ["backlog", "todo", "in_progress", "in_review", "blocked", "done"];

interface BoardProps {
  companyId: CompanyId;
  facts: TaskRowFacts;
  allTasks: Task[];
  shown: Task[];
  filter: TaskFilter;
  status: TaskStatus | "";
}

function columnsFor(filter: TaskFilter, status: TaskStatus | "", shown: Task[]): TaskStatus[] {
  if (status) return filter === "open" && status !== "done" ? [status, "done"] : [status];
  if (filter === "finished") return ["done", "cancelled"];
  // A failed run may still need attention after its task was cancelled.
  if (filter === "all" || shown.some((t) => t.status === "cancelled")) return [...COLUMNS, "cancelled"];
  return COLUMNS;
}

export function TasksBoard({ companyId, facts, allTasks, shown, filter, status }: BoardProps) {
  const { connection } = useApi();
  const cascade = hasTaskCascadeDone(connection.server);
  const update = useUpdateTask();
  const pendingId = update.isPending ? update.variables.task_id : null;
  const [dragId, setDragId] = useState<string | null>(null);
  const [target, setTarget] = useState<TaskStatus | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const [error, setError] = useState("");
  const board = useRef<HTMLDivElement>(null);
  const focusAfterMove = useRef<string | null>(null);
  const confirming = confirmId ? allTasks.find((task) => task.id === confirmId) : null;
  const count = confirming ? taskSubtree(allTasks, confirming.id).openSubtaskCount : 0;
  const dragging = dragId ? shown.find((task) => task.id === dragId) : null;

  // Moving across columns remounts the control. A filter may also hide the moved card.
  useEffect(() => {
    const id = focusAfterMove.current;
    if (!id || confirming || update.isPending || facts.tasksQuery.isFetching) return;
    focusAfterMove.current = null;
    if (document.activeElement === document.body) {
      (document.getElementById(`move-${id}`) ?? board.current)?.focus();
    }
  }, [shown, confirming, update.isPending, facts.tasksQuery.isFetching]);

  function endDrag() {
    setDragId(null);
    setTarget(null);
  }

  function move(task: Task, next: TaskStatus, includeSubtasks?: boolean) {
    setConfirmId(null);
    if (update.isPending || task.status === next) return;
    setError("");
    if (next === "done") {
      // Recheck on confirmation, since a live update may have added a blocker.
      const blocker = allTasks.find((other) => task.blocked_by.includes(other.id) && isOpenTask(other));
      if (blocker) {
        setError(`Task #${task.number} is blocked by #${blocker.number} “${blocker.title}”. Finish it first.`);
        return;
      }
      if (includeSubtasks === undefined) {
        const { openSubtaskCount } = taskSubtree(allTasks, task.id);
        if (openSubtaskCount > 0) {
          focusAfterMove.current = task.id;
          setConfirmId(task.id);
          return;
        }
      }
    }
    if (!dragId) focusAfterMove.current = task.id;
    // Keep the original card in place until the shared tasks query refreshes.
    update.mutate(
      {
        company_id: companyId,
        task_id: task.id,
        status: next,
        ...(cascade && includeSubtasks !== undefined ? { include_subtasks: includeSubtasks } : {}),
      },
      { onError: (err) => setError(formatErrorMessage(err, "Could not move this task.")) },
    );
  }

  return (
    <>
      {error ? <p className="board-error" role="alert">{error}</p> : null}
      <span role="status" className="sr-only">
        {update.isSuccess && update.data ? `Moved ${update.data.title} to ${TASK_STATUS_LABELS[update.data.status]}.` : ""}
      </span>
      <div className="tasks-board" role="region" aria-label="Task board" tabIndex={0} ref={board} onDragEnd={endDrag}>
        {columnsFor(filter, status, shown).map((column) => {
          const cards = shown.filter((task) => task.status === column);
          const canDrop = dragging && dragging.status !== column;
          return (
            <section
              key={column}
              className="board-column"
              aria-labelledby={`column-${column}`}
              data-target={canDrop && target === column ? "true" : undefined}
              onDragOver={(event) => {
                if (!canDrop) return;
                event.preventDefault();
                event.dataTransfer.dropEffect = "move";
                setTarget(column);
              }}
              onDragLeave={(event) => {
                if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setTarget(null);
              }}
              onDrop={(event) => {
                if (!dragging) return;
                event.preventDefault();
                endDrag();
                move(dragging, column);
              }}
            >
              <h2 id={`column-${column}`}>
                {TASK_STATUS_LABELS[column]} <span>{cards.length}</span>
              </h2>
              {cards.length === 0 ? (
                <p className="board-empty">
                  {column === "done" && filter === "open" ? "Drop here to finish a task." : "No tasks here."}
                </p>
              ) : (
                <ul>
                  {cards.map((task) => (
                    <li
                      className="board-card"
                      key={task.id}
                      draggable={!update.isPending}
                      aria-busy={pendingId === task.id}
                      onDragStart={(event) => {
                        event.dataTransfer.effectAllowed = "move";
                        event.dataTransfer.setData("application/x-zerohead-task", task.id);
                        setDragId(task.id);
                      }}
                    >
                      <CardLink task={task} facts={facts} />
                      <MoveMenu task={task} pendingId={pendingId} onMove={(next) => move(task, next)} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          );
        })}
      </div>
      {confirming ? (
        <Sheet
          open
          title="Mark as done?"
          description={`Task #${confirming.number} has ${count} open ${count === 1 ? "subtask" : "subtasks"}.`}
          onOpenChange={() => setConfirmId(null)}
        >
          <div className="grid gap-2">
            <p className="mb-2 text-sm font-semibold wrap-anywhere">{confirming.title}</p>
            <Button onClick={() => move(confirming, "done", false)}>Complete this task only</Button>
            {count === 0 ? null : cascade ? (
              <Button onClick={() => move(confirming, "done", true)}>Complete this task and open subtasks</Button>
            ) : (
              <p className="text-sm text-[var(--text-muted)]">Update zerohead to complete subtasks together.</p>
            )}
            <Button variant="ghost" onClick={() => setConfirmId(null)}>Cancel</Button>
          </div>
        </Sheet>
      ) : null}
    </>
  );
}

function CardLink({ task, facts }: { task: Task; facts: TaskRowFacts }) {
  const { agent, teamName, project, stateOf } = taskPresentation(task, facts);
  return (
    <Link to={`/tasks/${task.id}`} draggable={false} className="board-link">
      <span className="board-context">
        #{task.number} · {TASK_PRIORITY_LABELS[task.priority]} priority{project ? ` · ${project.name}` : ""}
      </span>
      <span className="task-title">{task.title}</span>
      {stateOf.tone !== "plain" || stateOf.alert ? (
        <span className="board-live">
          <span className="dot" data-tone={stateOf.tone} aria-hidden="true" />
          {stateOf.text}
        </span>
      ) : null}
      <span className="board-owner">
        <AgentFace small name={agent?.name ?? teamName ?? "?"} ring={stateOf.ring} />
        {agent?.name ?? teamName ?? "Nobody yet"}
      </span>
    </Link>
  );
}

function MoveMenu({ task, pendingId, onMove }: {
  task: Task;
  pendingId: string | null;
  onMove: (next: TaskStatus) => void;
}) {
  return (
    <Menu.Root modal={false}>
      <Menu.Trigger
        id={`move-${task.id}`}
        className="board-move"
        aria-label={`Move ${task.title}`}
        disabled={Boolean(pendingId)}
      >
        {pendingId === task.id ? "Moving…" : "Move"}
        <ChevronDown size={14} aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content className="menu board-menu" align="end" collisionPadding={8} sideOffset={4}>
          {TASK_STATUS_ORDER.filter((s) => s !== task.status).map((s) => (
            <Menu.Item key={s} className="menu-item" onSelect={() => onMove(s)}>
              {TASK_STATUS_LABELS[s]}
            </Menu.Item>
          ))}
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}
