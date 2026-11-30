import { useEffect, useMemo, useState } from "react";
import type { FormEvent } from "react";
import { Link, useParams } from "react-router";
import { ArrowLeft, ArrowUpRight, BookOpen, Save } from "lucide-react";
import {
  useAddTaskComment,
  useAgents,
  useCreateTask,
  useMemoryPages,
  useProjects,
  useRunAgentNow,
  useMarkFailedRunsSeen,
  useRuns,
  useTask,
  useTaskComments,
  useTasks,
  useUpdateTask,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Agent, TaskId } from "../api/types";
import { TaskStatusBadge } from "../components/Badges";
import { Sheet } from "../components/Sheet";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { TaskBlockersCard } from "../components/task/TaskBlockersCard";
import {
  TaskMetadataCard,
  type TaskPatchFields,
} from "../components/task/TaskMetadataCard";
import { TaskRunsCard } from "../components/task/TaskRunsCard";
import { TaskSubtasksCard } from "../components/task/TaskSubtasksCard";
import {
  Button,
  Card,
  ErrorState,
  Field,
  InlineAlert,
  Input,
  LoadingState,
  OfflineState,
  Textarea,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { getSubtreeIds } from "../lib/format";
import { memoryPageHref } from "../lib/memory";

export function TaskDetailPage() {
  const { taskId } = useParams<{ taskId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();

  const taskQuery = useTask(activeCompanyId, taskId ?? null);
  const allTasksQuery = useTasks(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);
  const commentsQuery = useTaskComments(activeCompanyId, taskId ?? null);
  const runsQuery = useRuns(
    activeCompanyId,
    taskId ? { task_id: taskId } : undefined,
  );
  const handoffsQuery = useMemoryPages(activeCompanyId, "handoffs");
  // Opening a task is opening its runs: a failed one no longer needs the owner.
  useMarkFailedRunsSeen(activeCompanyId, runsQuery.data);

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
  const [runNotice, setRunNotice] = useState<string | null>(null);
  const [subtaskOpen, setSubtaskOpen] = useState(false);

  // Reset local editor state when navigating to a different task
  useEffect(() => {
    setDirtyText(false);
    setSaveError(null);
    setRunNotice(null);
  }, [taskId]);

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

  if (!task && !taskQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        <Link
          to="/tasks"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to tasks
        </Link>
        <OfflineState resource="this task" onReconnect={reconnectNow} />
      </div>
    );
  }

  if (taskQuery.isError || !task || !activeCompanyId) {
    return (
      <div className="space-y-4">
        <Link
          to="/tasks"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
        >
          <ArrowLeft className="h-4 w-4" aria-hidden="true" />
          Back to tasks
        </Link>
        <ErrorState
          title="Could not load task"
          message={formatErrorMessage(taskQuery.error, "This task may not exist.")}
          onRetry={() => void taskQuery.refetch()}
        />
      </div>
    );
  }

  const descendants = getSubtreeIds(allTasks, task.id, (t) => t.parent_task_id);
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
  const handoffPath = `handoffs/task-${task.number}.md`;
  const hasHandoff = (handoffsQuery.data ?? []).some((p) => p.path === handoffPath);

  async function patch(changes: TaskPatchFields): Promise<boolean> {
    if (!activeCompanyId || !task) return false;
    setSaveError(null);
    setRunNotice(null);
    try {
      await updateTask.mutateAsync({
        company_id: activeCompanyId,
        task_id: task.id,
        ...changes,
      });
      return true;
    } catch (err) {
      setSaveError(formatErrorMessage(err, "Could not update task."));
      return false;
    }
  }

  async function handleSaveText(e: FormEvent) {
    e.preventDefault();
    const trimmed = title.trim();
    if (!trimmed) {
      setSaveError("Title must not be empty.");
      return;
    }
    const ok = await patch({ title: trimmed, description });
    if (ok) {
      setDirtyText(false);
    }
  }

  async function handleUpdateBlockers(nextBlockers: TaskId[]): Promise<boolean> {
    return patch({ blocked_by: nextBlockers });
  }

  async function handleRunAssignee(agent: Agent) {
    if (!activeCompanyId || !task) return;
    setSaveError(null);
    setRunNotice(null);
    try {
      await runAgentNow.mutateAsync({
        company_id: activeCompanyId,
        agent_id: agent.id,
        task_id: task.id,
      });
      setRunNotice(`Wakeup queued for ${agent.name}.`);
    } catch (err) {
      setSaveError(formatErrorMessage(err, `Could not start ${agent.name}.`));
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Link
          to="/tasks"
          className="inline-flex min-h-10 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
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
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border)] bg-[var(--accent-soft)] px-3.5 py-2.5 text-sm">
          <div className="flex items-center gap-2 text-[var(--accent-text)]">
            <span className="h-2 w-2 shrink-0 rounded-full bg-[var(--water)] animate-pulse-dot" />
            <span className="font-medium">
              An agent run is currently working on this task
            </span>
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

      {hasHandoff ? (
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] px-3.5 py-2.5 text-sm">
          <div className="flex items-center gap-2 text-[var(--text-secondary)]">
            <BookOpen
              className="h-4 w-4 shrink-0 text-[var(--accent)]"
              aria-hidden="true"
            />
            <span>Run handoff available in company memory</span>
          </div>
          <Link
            to={memoryPageHref(handoffPath)}
            className="inline-flex min-h-11 sm:min-h-9 items-center gap-1 font-medium text-[var(--accent-text)] underline underline-offset-2"
          >
            Handoff
            <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
          </Link>
        </div>
      ) : null}

      {runNotice ? <InlineAlert tone="success">{runNotice}</InlineAlert> : null}
      {saveError ? <InlineAlert>{saveError}</InlineAlert> : null}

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
                      setSaveError(null);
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

          <TaskSubtasksCard
            parentTask={parentTask}
            subtasks={subtasks}
            onOpenAddSubtask={() => setSubtaskOpen(true)}
          />

          <TaskBlockersCard
            task={task}
            tasksById={tasksById}
            blockerCandidates={blockerCandidates}
            disabled={updateTask.isPending}
            onUpdateBlockers={handleUpdateBlockers}
          />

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
          <TaskMetadataCard
            task={task}
            agents={agents}
            projects={projects}
            parentCandidates={parentCandidates}
            assignee={assignee}
            runningNow={runAgentNow.isPending}
            onPatch={patch}
            onRunAssignee={handleRunAssignee}
          />

          <TaskRunsCard
            runs={runs}
            agentsById={agentsById}
            loading={runsQuery.isLoading}
          />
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
