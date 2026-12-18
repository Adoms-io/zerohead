import { useMemo, useState } from "react";
import { Columns3, List } from "lucide-react";
import { Link, useSearchParams } from "react-router";
import { useCreateTask, useTaskTeams, useTeams } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentProjects } from "../api/serverInfo";
import type { Task, TaskStatus, Team } from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { TasksBoard } from "../components/task/TasksBoard";
import { TaskRow, useTaskRowFacts } from "../components/TaskRow";
import { TaskCreateSheet } from "../components/TaskCreateForm";
import { TaskDockComposer } from "../components/TaskDockComposer";
import { ErrorState, OfflineState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { agentsByTeam, teamPath } from "../lib/teams";
import { TASK_STATUS_LABELS, TASK_STATUS_ORDER } from "../lib/format";
import {
  NO_PROJECT,
  TASK_FILTERS,
  UNASSIGNED,
  applyExtraFilters,
  filterTasks,
  finishedTodayCount,
  groupTasks,
  isOpenTask,
  keepTaskGrouping,
  readTaskGrouping,
  parseTaskFilter,
  sortTasks,
  tasksSentence,
  type ExtraFilters,
  type TaskFilter,
  type TaskGroup,
  type TaskGrouping,
} from "../lib/tasks";

const EMPTY_WORDS: Record<TaskFilter, string> = {
  open: "Nothing is open.",
  waiting: "Nothing waits on you.",
  finished: "Nothing has finished yet.",
  all: "There are no tasks.",
};

/** The list and board share the same filters, live facts and new task draft. */
export function TasksPage() {
  const { activeCompanyId: companyId, connection, reconnectNow } = useApi();
  const canAttachProjects = hasAgentProjects(connection.server);
  const [params, setParams] = useSearchParams();
  const board = params.get("view") === "board";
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

  const facts = useTaskRowFacts(companyId);
  const { tasksQuery, projects, state, now, agentsById, waiting, runningIds } = facts;
  const createTask = useCreateTask();
  const [createSheet, setCreateSheet] = useState<{
    title: string;
    assigneeId: string;
    projectId: string | null | undefined;
  } | null>(null);
  const [createdTask, setCreatedTask] = useState<Task | null>(null);
  const [draft, setDraft] = useState("");
  const [grouping, setGrouping] = useState<TaskGrouping>(readTaskGrouping);
  const chooseGrouping = (value: TaskGrouping) => {
    setGrouping(value);
    keepTaskGrouping(value);
  };

  const allTasks = tasksQuery.data;

  const narrowed = useMemo(
    () => (allTasks ? applyExtraFilters(allTasks, extra) : []),
    [allTasks, extra.status, extra.agent, extra.project],
  );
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
  // By agent: what waits on the owner, then each agent's in the Team order, then nobody's.
  // All together: one list with no heading, what waits still first, each row naming its agent.
  // With teams (plan/22): agents in no team first, then each team's agents under its name.
  const teams = useTeams(companyId).data;
  const taskTeams = useTaskTeams(companyId);
  const groups = useMemo<TaskGroup[] | null>(() => {
    if (board || grouping === "flat") return null;
    const sections = agentsByTeam(state.agents, teams ?? []);
    const order = sections.flatMap((section) => section.agents.map((a) => a.id));
    const teamOf =
      teams && teams.length > 0
        ? new Map(
            sections.flatMap((section) =>
              section.team ? section.agents.map((a) => [a.id, section.team] as [string, Team]) : [],
            ),
          )
        : undefined;
    return groupTasks(shown, waiting, order, Boolean(extra.agent), teamOf);
  }, [board, grouping, shown, waiting, state.agents, teams, extra.agent]);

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

  function groupHeading(group: TaskGroup) {
    if (group.kind === "waiting") return "Waiting on you";
    if (group.kind === "unassigned") return "Unassigned";
    const agent = agentsById.get(group.agentId);
    // Known agents already say "Bo, deleted".
    const name = agent?.name ?? "An agent";
    return (
      <Link to={`/agents/${group.agentId}`} className="who">
        <AgentFace name={agent?.name ?? "?"} small />
        {name}
      </Link>
    );
  }

  if (!companyId) return null;

  const emptyNotice = allTasks && allTasks.length > 0 && shown.length === 0 ? (
    <p className="home-note" role="status">
      {hasExtra && narrowed.length === 0 ? "No task matches these filters." : EMPTY_WORDS[filter]}
    </p>
  ) : null;

  return (
    <div className="home tasks-page" data-board={board || undefined}>
      <div className="home-body">
        <div className="col">
          <header>
            <h1 className="say">{sentenceNode}</h1>
            {sub ? <p className="sub">{sub}</p> : null}
          </header>

          <div className="tasks-toolbar">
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
            <div role="group" aria-label="Task view" className="task-views">
              <button
                type="button"
                className="filter"
                aria-pressed={!board}
                onClick={() => {
                  if (board) search((next) => next.delete("view"));
                }}
              >
                <List aria-hidden="true" /> List
              </button>
              <button
                type="button"
                className="filter"
                aria-pressed={board}
                onClick={() => {
                  if (!board) search((next) => next.set("view", "board"));
                }}
              >
                <Columns3 aria-hidden="true" /> Board
              </button>
            </div>
          </div>

          {!board ? (
            <div className="grouping" role="group" aria-label="Show the list">
              {(
                [
                  ["agent", "By agent"],
                  ["flat", "All together"],
                ] as const
              ).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  className="filter"
                  aria-pressed={grouping === value}
                  onClick={() => chooseGrouping(value)}
                >
                  {label}
                </button>
              ))}
            </div>
          ) : null}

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
          ) : loading || !allTasks ? null : board ? (
            <>
              {emptyNotice}
              <TasksBoard
                companyId={companyId}
                facts={facts}
                allTasks={allTasks}
                shown={shown}
                filter={filter}
                extra={extra}
              />
            </>
          ) : shown.length === 0 ? emptyNotice : groups === null ? (
            <ul className="task-list">
              {shown.map((task) => (
                <TaskRow key={task.id} task={task} facts={facts} />
              ))}
            </ul>
          ) : (
            teamBlocks(groups).map(({ team, groups: inBlock }) => {
              const sections = inBlock.map((group) => {
                const key = group.kind === "agent" ? group.agentId : group.kind;
                const Heading = team ? "h3" : "h2";
                return (
                  <section key={key} className="task-group" aria-labelledby={`tasks-${key}`}>
                    <Heading className="label" id={`tasks-${key}`}>
                      {groupHeading(group)}
                    </Heading>
                    <ul className="task-list">
                      {group.tasks.map((task) => (
                        <TaskRow key={task.id} task={task} facts={facts} showAgent={group.kind === "waiting"} />
                      ))}
                    </ul>
                  </section>
                );
              });
              if (!team) return sections;
              return (
                <section
                  key={`team-${team.id}`}
                  className="task-team"
                  aria-labelledby={`tasks-team-${team.id}`}
                >
                  <h2 className="team-label" id={`tasks-team-${team.id}`}>
                    {teamPath(team, teams ?? [])}
                  </h2>
                  {sections}
                </section>
              );
            })
          )}
        </div>
      </div>

      <TaskDockComposer
        companyId={companyId}
        inputId="tasks-new-task"
        label="New task"
        placeholder="Write a task for your company"
        draft={draft}
        onDraftChange={setDraft}
        agents={state.agents}
        teams={taskTeams}
        preferredAssignee={extra.agent && extra.agent !== UNASSIGNED ? extra.agent : undefined}
        canAttachProjects={canAttachProjects}
        projects={projects}
        createdTask={createdTask}
        isPending={createTask.isPending}
        onCreateTask={(params) => createTask.mutateAsync(params)}
        onOpenDetails={({ title, assigneeId, projectId }) => setCreateSheet({ title, assigneeId, projectId })}
      />

      {createSheet !== null ? (
        <TaskCreateSheet
          title="New task"
          companyId={companyId}
          agents={state.agents}
          teams={taskTeams}
          projects={projects}
          tasks={allTasks ?? []}
          defaultTitle={createSheet.title}
          defaultAssigneeId={createSheet.assigneeId}
          defaultProjectId={createSheet.projectId}
          canAttachProjects={canAttachProjects}
          submitting={createTask.isPending}
          onSubmit={(params) => createTask.mutateAsync(params)}
          onCreated={(task) => {
            setDraft("");
            setCreateSheet(null);
            setCreatedTask(task);
          }}
          onCancel={() => setCreateSheet(null)}
        />
      ) : null}
    </div>
  );
}

/** The sections in runs of the same team, so each team's agents sit under its name. */
function teamBlocks(groups: TaskGroup[]): { team: Team | null; groups: TaskGroup[] }[] {
  const blocks: { team: Team | null; groups: TaskGroup[] }[] = [];
  for (const group of groups) {
    const team = group.kind === "agent" ? (group.team ?? null) : null;
    const last = blocks[blocks.length - 1];
    if (last && last.team?.id === team?.id) last.groups.push(group);
    else blocks.push({ team, groups: [group] });
  }
  return blocks;
}
