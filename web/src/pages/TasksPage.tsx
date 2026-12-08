import { useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { AlertTriangle, CornerDownLeft } from "lucide-react";
import { useCreateTask, useKnownAgents, useProjects, useRunLog, useTaskCosts, useTasks } from "../api/hooks";
import { useApi } from "../api/provider";
import type { AdapterKind, CompanyId, RunId, Task, TaskStatus } from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { Sheet } from "../components/Sheet";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { ErrorState, OfflineState } from "../components/ui";
import { asSentence } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { TASK_STATUS_LABELS, TASK_STATUS_ORDER } from "../lib/format";
import {
  NO_PROJECT,
  TASK_FILTERS,
  UNASSIGNED,
  applyExtraFilters,
  filterTasks,
  finishedTodayCount,
  isOpenTask,
  latestRunsByTask,
  parseTaskFilter,
  sortTasks,
  taskCostWords,
  taskState,
  tasksSentence,
  waitingTaskIds,
  type ExtraFilters,
  type TaskFilter,
} from "../lib/tasks";
import { useAgentsState } from "../lib/useAgentsState";
import { useNow } from "../lib/useNow";
import { latestStep } from "../lib/whatHappened";

const EMPTY_WORDS: Record<TaskFilter, string> = {
  open: "Nothing is open.",
  waiting: "Nothing waits on you.",
  finished: "Nothing has finished yet.",
  all: "There are no tasks.",
};

/**
 * The Tasks list: one sentence that says the state of the list, the filter words (kept in the
 * address), and rows divided by hairlines: the agent's face, the title, the state in words and
 * what the task has cost. The box at the bottom writes a task.
 */
export function TasksPage() {
  const { activeCompanyId: companyId, connection, reconnectNow } = useApi();
  const [params, setParams] = useSearchParams();
  const filter = parseTaskFilter(params.get("show"));
  const statusParam = params.get("status") ?? "";
  const extra: ExtraFilters = {
    status: (TASK_STATUS_ORDER as readonly string[]).includes(statusParam)
      ? (statusParam as TaskStatus)
      : "",
    agent: params.get("agent") ?? "",
    project: params.get("project") ?? "",
  };
  const hasExtra = Boolean(extra.status || extra.agent || extra.project);

  const tasksQuery = useTasks(companyId);
  const projectsQuery = useProjects(companyId);
  const costsQuery = useTaskCosts(companyId);
  const state = useAgentsState(companyId);
  const createTask = useCreateTask();
  const now = useNow(true, 30_000);
  const [createTitle, setCreateTitle] = useState<string | null>(null);
  const [draft, setDraft] = useState("");

  const allTasks = tasksQuery.data;
  const projects = projectsQuery.data ?? [];
  // A finished task keeps its agent's name after it is archived or deleted; the filter stays live.
  const known = useKnownAgents(companyId).data;
  const agentsById = useMemo(
    () => new Map((known ?? state.agents).map((a) => [a.id, a])),
    [known, state.agents],
  );
  const projectsById = useMemo(() => new Map(projects.map((p) => [p.id, p])), [projects]);
  const costsByTask = useMemo(
    () => new Map((costsQuery.data ?? []).map((row) => [row.task_id, row])),
    [costsQuery.data],
  );
  const runsByTask = useMemo(() => latestRunsByTask(state.runs), [state.runs]);
  const waiting = useMemo(
    () => waitingTaskIds({ approvals: state.approvals, unseenFailed: state.unseenFailed }),
    [state.approvals, state.unseenFailed],
  );
  const subtasks = useMemo(() => {
    const counts = new Map<string, number>();
    for (const t of allTasks ?? []) {
      if (t.parent_task_id) counts.set(t.parent_task_id, (counts.get(t.parent_task_id) ?? 0) + 1);
    }
    return counts;
  }, [allTasks]);

  const narrowed = useMemo(
    () => (allTasks ? applyExtraFilters(allTasks, extra) : []),
    [allTasks, extra.status, extra.agent, extra.project],
  );
  const runningIds = useMemo(() => {
    const ids = new Set<string>();
    for (const [taskId, runs] of runsByTask) if (runs.some((r) => r.status === "running")) ids.add(taskId);
    return ids;
  }, [runsByTask]);
  const counts = {
    total: narrowed.length,
    open: narrowed.filter(isOpenTask).length,
    waiting: narrowed.filter((t) => waiting.has(t.id)).length,
    running: narrowed.filter((t) => runningIds.has(t.id) && isOpenTask(t)).length,
    finishedToday: finishedTodayCount(narrowed, now),
  };
  const shown = useMemo(
    () => sortTasks(filterTasks(narrowed, filter, waiting), waiting, runningIds),
    [narrowed, filter, waiting, runningIds],
  );

  const offline = allTasks === undefined && !tasksQuery.isError && connection.state !== "connected";
  const loading = allTasks === undefined && !tasksQuery.isError && !offline;

  const sentence = allTasks ? tasksSentence(counts) : null;
  let sub: string | undefined = sentence?.sub;
  if (loading) sub = "Loading your tasks.";
  if (offline) sub = "Not connected to zerohead yet, so there is nothing to show.";

  function search(change: (next: URLSearchParams) => void, replace = false) {
    const next = new URLSearchParams(params);
    change(next);
    setParams(next, { replace });
  }
  const filterSearch = (show: TaskFilter) => {
    const next = new URLSearchParams(params);
    if (show === "open") next.delete("show");
    else next.set("show", show);
    return next.toString();
  };
  const setExtra = (key: "status" | "agent" | "project", value: string) =>
    search((next) => (value ? next.set(key, value) : next.delete(key)), true);

  const sentenceNode = sentence ? (
    <>
      {sentence.before}
      {sentence.underlined ? <u>{sentence.underlined}</u> : null}
      {sentence.after}
    </>
  ) : loading ? (
    "One moment."
  ) : (
    "Tasks"
  );

  function row(task: Task) {
    const agent = task.assignee_agent_id ? (agentsById.get(task.assignee_agent_id) ?? null) : null;
    const project = task.project_id ? (projectsById.get(task.project_id) ?? null) : null;
    const runs = runsByTask.get(task.id) ?? [];
    const stateOf = taskState(task, {
      agent,
      approval: state.approvals.some((a) => a.task_id === task.id && a.status === "pending"),
      failedUnseen: state.unseenFailed.some(
        (r) => r.task_id === task.id && r.status === "failed" && r.seen_at == null,
      ),
      runs,
      now,
    });
    const cost = taskCostWords(costsByTask.get(task.id));
    const blockers = task.blocked_by.length;
    const children = subtasks.get(task.id) ?? 0;
    const urgent = task.priority === "high" || task.priority === "urgent";
    const line = [
      `Task ${task.number}${urgent ? `, ${task.priority} priority` : ""}.`,
      agent
        ? `${agent.name}${project ? `, in ${project.name}` : ""}.`
        : `Nobody yet${project ? `, in ${project.name}` : ""}.`,
      blockers > 0 ? `Blocked by ${blockers}.` : null,
      children > 0 ? `${children} ${children === 1 ? "sub-task" : "sub-tasks"}.` : null,
    ]
      .filter(Boolean)
      .join(" ");
    // What matters now takes the second line (plan/17 §4): the question that waits, else the
    // live step of the run that is going. The face says who, the title's hover the rest.
    const asked = state.approvals.find((a) => a.task_id === task.id && a.status === "pending");
    const going = asked ? undefined : runs.find((r) => r.status === "running");
    return (
      <li key={task.id}>
        <Link to={`/tasks/${task.id}`} className="task-row">
          <AgentFace name={agent?.name ?? "?"} ring={stateOf.ring} />
          <span className="task-main">
            <span className="task-title">{task.title}</span>
            {asked ? (
              <span className="task-sub" data-now="true" title={line}>
                {agentsById.get(asked.agent_id)?.name ?? "An agent"} asks: {asSentence(asked.title)}
              </span>
            ) : going && companyId ? (
              <LiveStep
                companyId={companyId}
                runId={going.id}
                adapter={agentsById.get(going.agent_id)?.adapter ?? null}
                projectPath={project?.path ?? null}
                title={line}
              />
            ) : (
              <span className="task-sub" title={line}>
                {line}
              </span>
            )}
          </span>
          <span className="task-state" data-tone={stateOf.tone === "plain" ? undefined : stateOf.tone}>
            {stateOf.alert ? (
              <AlertTriangle className="alert-icon" aria-hidden="true" />
            ) : (
              <span
                className="dot"
                data-tone={stateOf.tone === "plain" ? undefined : stateOf.tone}
                aria-hidden="true"
              />
            )}
            {stateOf.text}
          </span>
          {/* Always there, so the states line up whether or not a cost is known. */}
          <span
            className="task-cost"
            {...(cost ? { title: cost.long, "aria-label": cost.long } : { "aria-hidden": true })}
          >
            {cost?.short}
          </span>
        </Link>
      </li>
    );
  }

  if (!companyId) return null;

  return (
    <div className="home tasks-page">
      <div className="home-body">
        <div className="col">
          <header>
            <h1 className="say">{sentenceNode}</h1>
            {sub ? <p className="sub">{sub}</p> : null}
          </header>

          <nav className="filters" aria-label="Show tasks">
            {TASK_FILTERS.map(({ key, label }) => {
              const count = key === "open" ? counts.open : key === "waiting" ? counts.waiting : null;
              return (
                <Link
                  key={key}
                  to={{ search: filterSearch(key) }}
                  className="filter"
                  aria-current={filter === key ? "true" : undefined}
                >
                  {label}
                  {count !== null && allTasks ? (
                    <span className="filter-count" data-you={key === "waiting" && count > 0 ? "true" : undefined}>
                      {count}
                    </span>
                  ) : null}
                </Link>
              );
            })}
          </nav>

          <details className="more-filters" open={hasExtra || undefined}>
            <summary>More filters{hasExtra ? " (on)" : ""}</summary>
            <div className="more-filters-body">
              <label>
                <span>Status</span>
                <select
                  aria-label="Filter by status"
                  value={extra.status}
                  onChange={(e) => setExtra("status", e.target.value)}
                >
                  <option value="">Any status</option>
                  {TASK_STATUS_ORDER.map((s) => (
                    <option key={s} value={s}>
                      {TASK_STATUS_LABELS[s]}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                <span>Agent</span>
                <select
                  aria-label="Filter by assignee"
                  value={extra.agent}
                  onChange={(e) => setExtra("agent", e.target.value)}
                >
                  <option value="">Any agent</option>
                  <option value={UNASSIGNED}>Nobody yet</option>
                  {state.agents.map((agent) => (
                    <option key={agent.id} value={agent.id}>
                      {agent.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                <span>Project</span>
                <select
                  aria-label="Filter by project"
                  value={extra.project}
                  onChange={(e) => setExtra("project", e.target.value)}
                >
                  <option value="">Any project</option>
                  <option value={NO_PROJECT}>No project</option>
                  {projects.map((project) => (
                    <option key={project.id} value={project.id}>
                      {project.name}
                    </option>
                  ))}
                </select>
              </label>
              {hasExtra ? (
                <button
                  type="button"
                  className="btn btn-plain"
                  onClick={() =>
                    search((next) => {
                      next.delete("status");
                      next.delete("agent");
                      next.delete("project");
                    }, true)
                  }
                >
                  Clear filters
                </button>
              ) : null}
            </div>
          </details>

          {offline ? (
            <OfflineState resource="tasks" onReconnect={reconnectNow} />
          ) : tasksQuery.isError ? (
            <ErrorState
              message={formatErrorMessage(tasksQuery.error, "Could not load tasks.")}
              onRetry={() => void tasksQuery.refetch()}
            />
          ) : loading || (allTasks?.length ?? 0) === 0 ? null : shown.length === 0 ? (
            // With no task at all the title and the line under it say so already.
            <p className="home-note" role="status">
              {hasExtra && narrowed.length === 0 && (allTasks?.length ?? 0) > 0
                ? "No task matches these filters."
                : EMPTY_WORDS[filter]}
            </p>
          ) : (
            <ul className="task-list">{shown.map(row)}</ul>
          )}
        </div>
      </div>

      <div className="home-dock">
        <div className="col">
          <form
            className="write"
            onSubmit={(e) => {
              e.preventDefault();
              setCreateTitle(draft.trim());
            }}
          >
            <label className="sr-only" htmlFor="tasks-new-task">
              New task
            </label>
            <input
              id="tasks-new-task"
              type="text"
              placeholder="Write a task for your company"
              autoComplete="off"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
            />
            <button type="submit" className="icon-btn" aria-label="Create the task">
              <CornerDownLeft className="icon" aria-hidden="true" />
            </button>
          </form>
        </div>
      </div>

      {createTitle !== null ? (
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) setCreateTitle(null);
          }}
          title="New task"
          description="Pick the agent and the project. Assigning an active agent starts a run."
        >
          <TaskCreateForm
            companyId={companyId}
            agents={state.agents}
            projects={projects}
            tasks={allTasks ?? []}
            defaultTitle={createTitle}
            submitting={createTask.isPending}
            onSubmit={async (params) => {
              await createTask.mutateAsync(params);
              setDraft("");
              setCreateTitle(null);
            }}
            onCancel={() => setCreateTitle(null)}
          />
        </Sheet>
      ) : null}
    </div>
  );
}

/** The second line of a row whose run is going: its live step, in the task page's own words. */
function LiveStep({
  companyId,
  runId,
  adapter,
  projectPath,
  title,
}: {
  companyId: CompanyId;
  runId: RunId;
  adapter: AdapterKind | null;
  projectPath: string | null;
  title: string;
}) {
  const log = useRunLog(companyId, runId);
  return (
    <span className="task-sub" data-now="true" title={title}>
      {latestStep(log.data, { adapter, projectPath })}
    </span>
  );
}
