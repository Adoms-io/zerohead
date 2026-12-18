import { useMemo } from "react";
import { Link } from "react-router";
import { AlertTriangle } from "lucide-react";
import { useKnownAgents, useProjects, useTaskCosts, useTasks, useTeams } from "../api/hooks";
import type { CompanyId, Task } from "../api/types";
import { AgentFace } from "./AgentFace";
import { LiveStep } from "./run/LiveStep";
import { asSentence } from "../lib/agentsState";
import { latestRunsByTask, taskCostWords, taskState, waitingTaskIds } from "../lib/tasks";
import { useAgentsState } from "../lib/useAgentsState";
import { useNow } from "../lib/useNow";

/**
 * What a task's row needs to say its state, its cost and its second line. Every query here is
 * shared and cached, so the Tasks list and an agent's page ask nothing twice.
 */
export function useTaskRowFacts(companyId: CompanyId | null) {
  const tasksQuery = useTasks(companyId);
  const projects = useProjects(companyId).data;
  const teams = useTeams(companyId).data;
  const teamsById = useMemo(() => new Map((teams ?? []).map((t) => [t.id, t])), [teams]);
  const costs = useTaskCosts(companyId).data;
  const state = useAgentsState(companyId);
  const now = useNow(true, 30_000);
  // A finished task keeps its agent's name after it is archived or deleted.
  const known = useKnownAgents(companyId).data;
  const agentsById = useMemo(
    () => new Map((known ?? state.agents).map((a) => [a.id, a])),
    [known, state.agents],
  );
  const projectsById = useMemo(() => new Map((projects ?? []).map((p) => [p.id, p])), [projects]);
  const costsByTask = useMemo(() => new Map((costs ?? []).map((row) => [row.task_id, row])), [costs]);
  const runsByTask = useMemo(() => latestRunsByTask(state.runs), [state.runs]);
  const waiting = useMemo(
    () =>
      waitingTaskIds({ approvals: state.approvals, unseenFailed: state.unseenFailed, teamTasks: state.teamTasks }),
    [state.approvals, state.unseenFailed, state.teamTasks],
  );
  const runningIds = useMemo(() => {
    const ids = new Set<string>();
    for (const [taskId, runs] of runsByTask) if (runs.some((r) => r.status === "running")) ids.add(taskId);
    return ids;
  }, [runsByTask]);
  const subtasks = useMemo(() => {
    const counts = new Map<string, number>();
    for (const t of tasksQuery.data ?? []) {
      if (t.parent_task_id) counts.set(t.parent_task_id, (counts.get(t.parent_task_id) ?? 0) + 1);
    }
    return counts;
  }, [tasksQuery.data]);
  return {
    companyId,
    tasksQuery,
    projects: projects ?? [],
    state,
    now,
    agentsById,
    projectsById,
    teamsById,
    costsByTask,
    runsByTask,
    waiting,
    runningIds,
    subtasks,
  };
}

export type TaskRowFacts = ReturnType<typeof useTaskRowFacts>;

/** Keep the assignee, team and live state identical on rows and board cards. */
export function taskPresentation(task: Task, facts: TaskRowFacts) {
  const { state, now, agentsById, projectsById, runsByTask } = facts;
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
    pickAgent: state.teamTasks.some((w) => w.task.id === task.id),
  });
  const teamName = task.assignee_team_id
    ? (state.teamTasks.find((w) => w.task.id === task.id)?.team.name ?? facts.teamsById.get(task.assignee_team_id)?.name)
    : undefined;
  return { agent, teamName, project, runs, stateOf };
}

/**
 * One task as a row (Tasks, an agent's page): the agent's face, the title, what matters now or
 * the facts in a line, the state in words and what it has cost. `showAgent` is off where the
 * section already names the agent (or says nobody has it).
 */
export function TaskRow({ task, facts, showAgent = true }: { task: Task; facts: TaskRowFacts; showAgent?: boolean }) {
  const { companyId, state, agentsById, costsByTask, subtasks } = facts;
  const { agent, teamName, project, runs, stateOf } = taskPresentation(task, facts);
  const cost = taskCostWords(costsByTask.get(task.id));
  const blockers = task.blocked_by.length;
  const children = subtasks.get(task.id) ?? 0;
  const urgent = task.priority === "high" || task.priority === "urgent";
  const where = project ? `In ${project.name}.` : null;
  const line = [
    `Task ${task.number}${urgent ? `, ${task.priority} priority` : ""}.`,
    showAgent
      ? agent
        ? `${agent.name}${project ? `, in ${project.name}` : ""}.`
        : teamName
          ? `Given to ${teamName}${project ? `, in ${project.name}` : ""}.`
          : `Nobody yet${project ? `, in ${project.name}` : ""}.`
      : where,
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
    <li>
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
              adapter={going.effective_adapter ?? agentsById.get(going.agent_id)?.adapter ?? null}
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
