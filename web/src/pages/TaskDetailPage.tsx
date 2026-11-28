import { useEffect, useMemo, useState } from "react";
import type { FormEvent } from "react";
import { Link, useParams } from "react-router";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowUpRight,
  GitBranch,
  Play,
  Plus,
  Save,
  X,
} from "lucide-react";
import {
  useAddTaskComment,
  useAgents,
  useCreateTask,
  useProjects,
  useRunAgentNow,
  useRuns,
  useTask,
  useTaskComments,
  useTasks,
  useUpdateTask,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type {
  AgentId,
  ProjectId,
  TaskId,
  TaskPriority,
  TaskStatus,
} from "../api/types";
import {
  RunStatusBadge,
  TaskStatusBadge,
  TaskStatusIcon,
} from "../components/Badges";
import { Sheet } from "../components/Sheet";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateForm } from "../components/TaskCreateForm";
import {
  Button,
  Card,
  ErrorState,
  Field,
  Input,
  LoadingState,
  Select,
  Textarea,
} from "../components/ui";
import {
  TASK_PRIORITY_LABELS,
  TASK_STATUS_LABELS,
  TASK_STATUS_ORDER,
  formatCostE7,
  formatDuration,
  formatRelativeTime,
  formatTokens,
} from "../lib/format";

function getTaskDescendants(tasks: { id: TaskId; parent_task_id: TaskId | null }[], rootId: TaskId): Set<TaskId> {
  const result = new Set<TaskId>([rootId]);
  let added = true;
  while (added) {
    added = false;
    for (const t of tasks) {
      if (t.parent_task_id && result.has(t.parent_task_id) && !result.has(t.id)) {
        result.add(t.id);
        added = true;
      }
    }
  }
  return result;
}

export function TaskDetailPage() {
  const { taskId } = useParams<{ taskId: string }>();
  const { activeCompanyId } = useApi();

  const taskQuery = useTask(activeCompanyId, taskId ?? null);
  const allTasksQuery = useTasks(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);
  const commentsQuery = useTaskComments(activeCompanyId, taskId ?? null);
  const runsQuery = useRuns(activeCompanyId, taskId ? { task_id: taskId } : undefined);

  const updateTask = useUpdateTask();
  const createTask = useCreateTask();
  const addComment = useAddTaskComment();
  const runAgentNow = useRunAgentNow();

  const task = taskQuery.data;
  const allTasks = allTasksQuery.data ?? [];
  const agents = agentsQuery.data ?? [];
  const projects = projectsQuery.data ?? [];
  const runs = runsQuery.data ?? [];

  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [dirtyText, setDirtyText] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [blockerToAdd, setBlockerToAdd] = useState<string>("");
  const [subtaskOpen, setSubtaskOpen] = useState(false);

  useEffect(() => {
    if (task && !dirtyText) {
      setTitle(task.title);
      setDescription(task.description);
    }
  }, [task, dirtyText]);

  const agentsById = useMemo(
    () => new Map(agents.map((a) => [a.id, a])),
    [agents],
  );
  const tasksById = useMemo(
    () => new Map(allTasks.map((t) => [t.id, t])),
    [allTasks],
  );

  if (taskQuery.isLoading) {
    return <LoadingState label="Loading task…" />;
  }

  if (taskQuery.isError || !task || !activeCompanyId) {
    return (
      <div className="space-y-4">
        <Link
          to="/tasks"
          className="inline-flex items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to tasks
        </Link>
        <ErrorState
          title="Could not load task"
          message={
            taskQuery.error instanceof Error
              ? taskQuery.error.message
              : "This task may not exist."
          }
          onRetry={() => void taskQuery.refetch()}
        />
      </div>
    );
  }

  const descendants = getTaskDescendants(allTasks, task.id);
  const parentCandidates = allTasks.filter((t) => !descendants.has(t.id));
  const parentTask = task.parent_task_id
    ? tasksById.get(task.parent_task_id) ?? null
    : null;
  const subtasks = allTasks.filter((t) => t.parent_task_id === task.id);
  const blockerCandidates = allTasks.filter(
    (t) => t.id !== task.id && !task.blocked_by.includes(t.id),
  );
  const assignee = task.assignee_agent_id
    ? agentsById.get(task.assignee_agent_id) ?? null
    : null;

  async function patch(
    changes: Omit<
      Parameters<typeof updateTask.mutateAsync>[0],
      "company_id" | "task_id"
    >,
  ) {
    if (!activeCompanyId || !task) return;
    setSaveError(null);
    try {
      await updateTask.mutateAsync({
        company_id: activeCompanyId,
        task_id: task.id,
        ...changes,
      });
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : "Could not update task.");
    }
  }

  async function handleSaveText(e: FormEvent) {
    e.preventDefault();
    const trimmed = title.trim();
    if (!trimmed) {
      setSaveError("Title must not be empty.");
      return;
    }
    await patch({ title: trimmed, description });
    setDirtyText(false);
  }

  async function handleAddBlocker() {
    if (!blockerToAdd || !task) return;
    const next = [...task.blocked_by, blockerToAdd as TaskId];
    setBlockerToAdd("");
    await patch({ blocked_by: next });
  }

  async function handleRemoveBlocker(blockerId: TaskId) {
    if (!task) return;
    await patch({
      blocked_by: task.blocked_by.filter((id) => id !== blockerId),
    });
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to="/tasks"
          className="inline-flex items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Tasks
        </Link>
        <div className="flex items-center gap-2">
          <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
            #{task.number}
          </span>
          <TaskStatusBadge status={task.status} />
        </div>
      </div>

      {task.checkout_run_id ? (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--accent)]/35 bg-[var(--accent-soft)] px-3.5 py-2.5 text-sm">
          <div className="flex items-center gap-2 text-[var(--accent-text)]">
            <span className="h-2 w-2 rounded-full bg-[var(--accent)] animate-pulse-dot" />
            <span className="font-medium">An agent run is currently working on this task</span>
          </div>
          <Link
            to={`/runs/${task.checkout_run_id}`}
            className="inline-flex items-center gap-1 font-medium text-[var(--accent-text)] underline underline-offset-2"
          >
            View live log
            <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Link>
        </div>
      ) : null}

      {saveError ? (
        <p
          role="alert"
          className="rounded-lg border border-[var(--danger)]/35 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
        >
          {saveError}
        </p>
      ) : null}

      <div className="grid grid-cols-1 gap-5 lg:grid-cols-3">
        {/* Main column: title/description, subtasks, blockers, comments */}
        <div className="space-y-5 lg:col-span-2">
          <Card className="p-4">
            <form onSubmit={handleSaveText} className="space-y-3">
              <Field label="Title" htmlFor="task-detail-title">
                <Input
                  id="task-detail-title"
                  value={title}
                  onChange={(e) => {
                    setTitle(e.target.value);
                    setDirtyText(true);
                  }}
                />
              </Field>

              <Field label="Description" htmlFor="task-detail-description">
                <Textarea
                  id="task-detail-description"
                  rows={5}
                  placeholder="Add details, context or acceptance criteria…"
                  value={description}
                  onChange={(e) => {
                    setDescription(e.target.value);
                    setDirtyText(true);
                  }}
                />
              </Field>

              {dirtyText ? (
                <div className="flex justify-end gap-2">
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setTitle(task.title);
                      setDescription(task.description);
                      setDirtyText(false);
                    }}
                  >
                    Discard
                  </Button>
                  <Button
                    type="submit"
                    size="sm"
                    variant="primary"
                    disabled={updateTask.isPending}
                  >
                    <Save className="h-3.5 w-3.5" aria-hidden="true" />
                    {updateTask.isPending ? "Saving…" : "Save changes"}
                  </Button>
                </div>
              ) : null}
            </form>
          </Card>

          {/* Parent & Subtasks */}
          <Card className="p-4 space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
                <GitBranch className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
                Parent &amp; Subtasks
              </h2>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => setSubtaskOpen(true)}
              >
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
                    className="font-medium text-[var(--accent-text)] hover:underline"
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
                      className="flex items-center justify-between gap-2 px-3 py-2 text-sm hover:bg-[var(--surface-hover)]"
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <TaskStatusIcon status={child.status} className="h-3.5 w-3.5 shrink-0" />
                        <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                          #{child.number}
                        </span>
                        <span className="truncate text-[var(--text)]">
                          {child.title}
                        </span>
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

          {/* Blockers */}
          <Card className="p-4 space-y-3">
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
                          <TaskStatusIcon status={blocker.status} className="h-3.5 w-3.5 shrink-0" />
                          <span className="font-mono text-xs text-[var(--text-muted)] tabular-nums">
                            #{blocker.number}
                          </span>
                          <span className="truncate text-[var(--text)]">
                            {blocker.title}
                          </span>
                        </Link>
                      ) : (
                        <span className="font-mono text-xs text-[var(--text-muted)]">
                          {blockerId}
                        </span>
                      )}
                      <button
                        type="button"
                        aria-label={`Remove blocker ${blocker ? blocker.title : blockerId}`}
                        onClick={() => void handleRemoveBlocker(blockerId)}
                        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--danger)] cursor-pointer"
                      >
                        <X className="h-3.5 w-3.5" aria-hidden="true" />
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
                  disabled={!blockerToAdd || updateTask.isPending}
                  onClick={() => void handleAddBlocker()}
                >
                  Add
                </Button>
              </div>
            ) : null}
          </Card>

          {/* Comments */}
          <Card className="p-4">
            <TaskComments
              comments={commentsQuery.data ?? []}
              agentsById={agentsById}
              loading={commentsQuery.isLoading}
              submitting={addComment.isPending}
              onAddComment={async (body) => {
                await addComment.mutateAsync({
                  company_id: activeCompanyId,
                  task_id: task.id,
                  body,
                });
              }}
            />
          </Card>
        </div>

        {/* Right column: metadata + runs */}
        <div className="space-y-5">
          <Card className="p-4 space-y-3.5">
            <h2 className="text-sm font-semibold text-[var(--text)]">Details</h2>

            <Field label="Status" htmlFor="task-field-status">
              <Select
                id="task-field-status"
                value={task.status}
                onChange={(e) =>
                  void patch({ status: e.target.value as TaskStatus })
                }
              >
                {TASK_STATUS_ORDER.map((s) => (
                  <option key={s} value={s}>
                    {TASK_STATUS_LABELS[s]}
                  </option>
                ))}
              </Select>
            </Field>

            <Field label="Priority" htmlFor="task-field-priority">
              <Select
                id="task-field-priority"
                value={task.priority}
                onChange={(e) =>
                  void patch({ priority: e.target.value as TaskPriority })
                }
              >
                {(["urgent", "high", "medium", "low"] as TaskPriority[]).map(
                  (p) => (
                    <option key={p} value={p}>
                      {TASK_PRIORITY_LABELS[p]}
                    </option>
                  ),
                )}
              </Select>
            </Field>

            <Field label="Assignee" htmlFor="task-field-assignee">
              <Select
                id="task-field-assignee"
                value={task.assignee_agent_id ?? ""}
                onChange={(e) =>
                  void patch({
                    assignee_agent_id: e.target.value
                      ? (e.target.value as AgentId)
                      : null,
                  })
                }
              >
                <option value="">Unassigned</option>
                {agents.map((agent) => (
                  <option key={agent.id} value={agent.id}>
                    {agent.name} — {agent.title}
                    {agent.status === "paused" ? " (paused)" : ""}
                  </option>
                ))}
              </Select>
            </Field>

            <Field label="Project" htmlFor="task-field-project">
              <Select
                id="task-field-project"
                value={task.project_id ?? ""}
                onChange={(e) =>
                  void patch({
                    project_id: e.target.value
                      ? (e.target.value as ProjectId)
                      : null,
                  })
                }
              >
                <option value="">No project</option>
                {projects.map((project) => (
                  <option key={project.id} value={project.id}>
                    {project.name}
                  </option>
                ))}
              </Select>
            </Field>

            <Field label="Parent task" htmlFor="task-field-parent">
              <Select
                id="task-field-parent"
                value={task.parent_task_id ?? ""}
                onChange={(e) =>
                  void patch({
                    parent_task_id: e.target.value
                      ? (e.target.value as TaskId)
                      : null,
                  })
                }
              >
                <option value="">None</option>
                {parentCandidates.map((candidate) => (
                  <option key={candidate.id} value={candidate.id}>
                    #{candidate.number} {candidate.title}
                  </option>
                ))}
              </Select>
            </Field>

            {assignee ? (
              <div className="pt-1">
                <Button
                  variant="secondary"
                  size="sm"
                  className="w-full"
                  disabled={
                    assignee.status === "paused" || runAgentNow.isPending
                  }
                  onClick={() =>
                    void runAgentNow.mutateAsync({
                      company_id: activeCompanyId,
                      agent_id: assignee.id,
                      task_id: task.id,
                    })
                  }
                >
                  <Play className="h-3.5 w-3.5" aria-hidden="true" />
                  {assignee.status === "paused"
                    ? `${assignee.name} is paused`
                    : runAgentNow.isPending
                      ? "Waking agent…"
                      : `Run ${assignee.name} on this task`}
                </Button>
              </div>
            ) : null}
          </Card>

          {/* Task's runs */}
          <Card className="p-4 space-y-3">
            <div className="flex items-center justify-between">
              <h2 className="text-sm font-semibold text-[var(--text)]">Runs</h2>
              <span className="text-xs text-[var(--text-muted)] tabular-nums">
                {runs.length}
              </span>
            </div>

            {runsQuery.isLoading ? (
              <p className="text-xs text-[var(--text-muted)]">Loading runs…</p>
            ) : runs.length === 0 ? (
              <p className="text-xs text-[var(--text-muted)]">
                No runs have worked on this task yet.
              </p>
            ) : (
              <ul className="space-y-2">
                {runs.map((run) => {
                  const runAgent = agentsById.get(run.agent_id);
                  const cost = formatCostE7(run.cost_e7);
                  const tokens = formatTokens(run.input_tokens, run.output_tokens);
                  return (
                    <li key={run.id}>
                      <Link
                        to={`/runs/${run.id}`}
                        className="block rounded-lg border border-[var(--border)] bg-[var(--bg)] p-2.5 text-xs transition-colors hover:bg-[var(--surface-hover)]"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <RunStatusBadge status={run.status} />
                          <span className="text-[var(--text-muted)] tabular-nums">
                            {formatRelativeTime(run.started_at ?? run.created_at)}
                          </span>
                        </div>
                        <div className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[var(--text-secondary)]">
                          <span className="font-medium">
                            {runAgent ? runAgent.name : run.agent_id.slice(0, 8)}
                          </span>
                          <span className="tabular-nums">
                            {formatDuration(run.started_at, run.finished_at)}
                          </span>
                          {tokens ? <span className="tabular-nums">{tokens}</span> : null}
                          {cost ? <span className="tabular-nums">{cost}</span> : null}
                        </div>
                      </Link>
                    </li>
                  );
                })}
              </ul>
            )}
          </Card>
        </div>
      </div>

      <Sheet
        open={subtaskOpen}
        onOpenChange={setSubtaskOpen}
        title={`New subtask of #${task.number}`}
      >
        <TaskCreateForm
          companyId={activeCompanyId}
          agents={agents}
          projects={projects}
          tasks={allTasks}
          defaultParentTaskId={task.id}
          submitting={createTask.isPending}
          onSubmit={async (params) => {
            await createTask.mutateAsync(params);
            setSubtaskOpen(false);
          }}
          onCancel={() => setSubtaskOpen(false)}
        />
      </Sheet>
    </div>
  );
}
