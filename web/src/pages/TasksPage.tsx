import { useMemo, useState } from "react";
import { Link } from "react-router";
import {
  AlertTriangle,
  Bot,
  CheckSquare,
  FolderGit2,
  GitBranch,
  Play,
  Plus,
  X,
} from "lucide-react";
import {
  useAgents,
  useCreateTask,
  useProjects,
  useTasks,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Task, TaskStatus } from "../api/types";
import { PriorityBadge, TaskStatusIcon } from "../components/Badges";
import { Sheet } from "../components/Sheet";
import { TaskCreateForm } from "../components/TaskCreateForm";
import {
  Button,
  EmptyState,
  ErrorState,
  LoadingState,
  OfflineState,
  PageHeader,
  Select,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { TASK_STATUS_LABELS, TASK_STATUS_ORDER } from "../lib/format";

export function TasksPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [statusFilter, setStatusFilter] = useState<string>("");
  const [assigneeFilter, setAssigneeFilter] = useState<string>("");
  const [projectFilter, setProjectFilter] = useState<string>("");
  const [createOpen, setCreateOpen] = useState(false);

  const serverFilter = useMemo(
    () => ({
      ...(statusFilter ? { status: statusFilter as TaskStatus } : {}),
      ...(assigneeFilter && assigneeFilter !== "__unassigned__"
        ? { assignee_agent_id: assigneeFilter }
        : {}),
      ...(projectFilter && projectFilter !== "__none__"
        ? { project_id: projectFilter }
        : {}),
    }),
    [statusFilter, assigneeFilter, projectFilter],
  );

  const tasksQuery = useTasks(activeCompanyId, serverFilter);
  const allTasksQuery = useTasks(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);
  const createTask = useCreateTask();

  const agents = agentsQuery.data ?? [];
  const projects = projectsQuery.data ?? [];
  const allTasks = allTasksQuery.data ?? [];

  const agentsById = useMemo(
    () => new Map(agents.map((a) => [a.id, a])),
    [agents],
  );
  const projectsById = useMemo(
    () => new Map(projects.map((p) => [p.id, p])),
    [projects],
  );
  const subtaskCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const t of allTasks) {
      if (t.parent_task_id) {
        counts.set(t.parent_task_id, (counts.get(t.parent_task_id) ?? 0) + 1);
      }
    }
    return counts;
  }, [allTasks]);

  const filteredTasks = useMemo(() => {
    const list = tasksQuery.data ?? [];
    return list.filter((task) => {
      if (assigneeFilter === "__unassigned__" && task.assignee_agent_id !== null) {
        return false;
      }
      if (projectFilter === "__none__" && task.project_id !== null) {
        return false;
      }
      return true;
    });
  }, [tasksQuery.data, assigneeFilter, projectFilter]);

  const grouped = useMemo(() => {
    const map = new Map<TaskStatus, Task[]>();
    for (const status of TASK_STATUS_ORDER) {
      map.set(status, []);
    }
    for (const task of filteredTasks) {
      map.get(task.status)?.push(task);
    }
    return TASK_STATUS_ORDER.map((status) => ({
      status,
      tasks: map.get(status) ?? [],
    })).filter((group) => group.tasks.length > 0);
  }, [filteredTasks]);

  const hasFilters = Boolean(statusFilter || assigneeFilter || projectFilter);
  const isOfflineUnloaded =
    tasksQuery.data === undefined &&
    !tasksQuery.isError &&
    connection.state !== "connected";

  return (
    <div>
      <PageHeader
        title="Tasks"
        subtitle={
          tasksQuery.data
            ? `${filteredTasks.length} task${filteredTasks.length === 1 ? "" : "s"}`
            : undefined
        }
        actions={
          <Button
            variant="primary"
            size="sm"
            onClick={() => setCreateOpen(true)}
          >
            <Plus className="h-4 w-4" aria-hidden="true" />
            New task
          </Button>
        }
      />

      {/* Filter bar */}
      <div className="mb-4 grid grid-cols-1 gap-2 sm:grid-cols-3">
        <div>
          <label htmlFor="filter-status" className="sr-only">
            Filter by status
          </label>
          <Select
            id="filter-status"
            aria-label="Filter by status"
            value={statusFilter}
            onChange={(e) => setStatusFilter(e.target.value)}
          >
            <option value="">All statuses</option>
            {TASK_STATUS_ORDER.map((s) => (
              <option key={s} value={s}>
                {TASK_STATUS_LABELS[s]}
              </option>
            ))}
          </Select>
        </div>

        <div>
          <label htmlFor="filter-assignee" className="sr-only">
            Filter by assignee
          </label>
          <Select
            id="filter-assignee"
            aria-label="Filter by assignee"
            value={assigneeFilter}
            onChange={(e) => setAssigneeFilter(e.target.value)}
          >
            <option value="">All assignees</option>
            <option value="__unassigned__">Unassigned</option>
            {agents.map((agent) => (
              <option key={agent.id} value={agent.id}>
                {agent.name}
              </option>
            ))}
          </Select>
        </div>

        <div>
          <label htmlFor="filter-project" className="sr-only">
            Filter by project
          </label>
          <Select
            id="filter-project"
            aria-label="Filter by project"
            value={projectFilter}
            onChange={(e) => setProjectFilter(e.target.value)}
          >
            <option value="">All projects</option>
            <option value="__none__">No project</option>
            {projects.map((project) => (
              <option key={project.id} value={project.id}>
                {project.name}
              </option>
            ))}
          </Select>
        </div>
      </div>

      {hasFilters ? (
        <div className="mb-3 flex items-center justify-end">
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setStatusFilter("");
              setAssigneeFilter("");
              setProjectFilter("");
            }}
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
            Clear filters
          </Button>
        </div>
      ) : null}

      {tasksQuery.isLoading ? (
        <LoadingState label="Loading tasks…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="tasks" onReconnect={reconnectNow} />
      ) : tasksQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(tasksQuery.error, "Could not load tasks.")}
          onRetry={() => void tasksQuery.refetch()}
        />
      ) : grouped.length === 0 ? (
        <EmptyState
          icon={<CheckSquare className="h-5 w-5" aria-hidden="true" />}
          title={hasFilters ? "No matching tasks" : "No tasks yet"}
          description={
            hasFilters
              ? "Try clearing one of the filters to see more tasks."
              : "Create a task and assign it to an agent to start a run."
          }
          action={
            hasFilters ? (
              <Button
                variant="secondary"
                onClick={() => {
                  setStatusFilter("");
                  setAssigneeFilter("");
                  setProjectFilter("");
                }}
              >
                Clear filters
              </Button>
            ) : (
              <Button variant="primary" onClick={() => setCreateOpen(true)}>
                <Plus className="h-4 w-4" aria-hidden="true" />
                Create your first task
              </Button>
            )
          }
        />
      ) : (
        <div className="space-y-5">
          {grouped.map(({ status, tasks }) => (
            <section key={status} aria-label={TASK_STATUS_LABELS[status]}>
              <div className="mb-1.5 flex items-center gap-2 px-1">
                <TaskStatusIcon status={status} className="h-4 w-4" />
                <h2 className="text-xs font-semibold uppercase tracking-wide text-[var(--text-secondary)]">
                  {TASK_STATUS_LABELS[status]}
                </h2>
                <span className="rounded-full bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-muted)] tabular-nums">
                  {tasks.length}
                </span>
              </div>

              <div className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--surface)]">
                {tasks.map((task) => {
                  const assignee = task.assignee_agent_id
                    ? agentsById.get(task.assignee_agent_id)
                    : null;
                  const project = task.project_id
                    ? projectsById.get(task.project_id)
                    : null;
                  const childrenCount = subtaskCounts.get(task.id) ?? 0;

                  return (
                    <Link
                      key={task.id}
                      to={`/tasks/${task.id}`}
                      className="flex flex-col gap-1.5 px-3.5 py-3 transition-colors hover:bg-[var(--surface-hover)] sm:flex-row sm:items-center sm:justify-between sm:gap-3"
                    >
                      <div className="flex min-w-0 items-start gap-2.5 sm:items-center">
                        <span className="mt-0.5 shrink-0 font-mono text-xs text-[var(--text-muted)] tabular-nums sm:mt-0">
                          #{task.number}
                        </span>
                        <span className="min-w-0 flex-1 break-words text-sm font-medium text-[var(--text)]">
                          {task.title}
                        </span>
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5 pl-6 text-xs sm:shrink-0 sm:pl-0">
                        {task.checkout_run_id ? (
                          <span className="inline-flex items-center gap-1 rounded-md border border-[var(--accent)]/35 bg-[var(--accent-soft)] px-1.5 py-0.5 font-medium text-[var(--accent-text)]">
                            <Play className="h-3 w-3" aria-hidden="true" />
                            Running
                          </span>
                        ) : null}

                        {task.blocked_by.length > 0 ? (
                          <span className="inline-flex items-center gap-1 rounded-md border border-[var(--border-strong)] bg-[var(--surface-subtle)] px-1.5 py-0.5 font-medium text-[var(--text)]">
                            <AlertTriangle className="h-3 w-3" aria-hidden="true" />
                            {task.blocked_by.length}
                          </span>
                        ) : null}

                        {childrenCount > 0 ? (
                          <span className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-muted)] tabular-nums">
                            <GitBranch className="h-3 w-3" aria-hidden="true" />
                            {childrenCount}
                          </span>
                        ) : null}

                        <PriorityBadge priority={task.priority} />

                        {project ? (
                          <span className="inline-flex max-w-[130px] items-center gap-1 truncate rounded-md border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)]">
                            <FolderGit2 className="h-3 w-3 shrink-0" aria-hidden="true" />
                            <span className="truncate">{project.name}</span>
                          </span>
                        ) : null}

                        {assignee ? (
                          <span className="inline-flex max-w-[130px] items-center gap-1 truncate rounded-md border border-[var(--border)] bg-[var(--bg)] px-1.5 py-0.5 text-[var(--text-secondary)]">
                            <Bot className="h-3 w-3 shrink-0 text-[var(--accent)]" aria-hidden="true" />
                            <span className="truncate">{assignee.name}</span>
                          </span>
                        ) : null}
                      </div>
                    </Link>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      )}

      {activeCompanyId ? (
        <Sheet
          open={createOpen}
          onOpenChange={setCreateOpen}
          title="New task"
          description="Assigning an active agent starts a heartbeat run automatically."
        >
          <TaskCreateForm
            companyId={activeCompanyId}
            agents={agents}
            projects={projects}
            tasks={allTasks}
            submitting={createTask.isPending}
            onSubmit={async (params) => {
              await createTask.mutateAsync(params);
              setCreateOpen(false);
            }}
            onCancel={() => setCreateOpen(false)}
          />
        </Sheet>
      ) : null}
    </div>
  );
}
