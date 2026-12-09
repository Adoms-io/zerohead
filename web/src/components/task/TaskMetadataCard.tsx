import { Play } from "lucide-react";
import type {
  Agent,
  Project,
  Task,
  TaskPriority,
  TaskStatus,
  TasksUpdateParams,
  Team,
} from "../../api/types";
import {
  TASK_PRIORITY_LABELS,
  TASK_PRIORITY_ORDER,
  TASK_STATUS_LABELS,
  TASK_STATUS_ORDER,
} from "../../lib/format";
import { assigneeFields, assigneeValue, TEAM_ASSIGNEE, teamPath, teamsInOrder } from "../../lib/teams";
import { Button, Card, Field, Select } from "../ui";

export type TaskPatchFields = Omit<TasksUpdateParams, "company_id" | "task_id">;

export interface TaskMetadataCardProps {
  task: Task;
  agents: Agent[];
  /** The teams a task can be given to; left out below level 21 (plan/22 milestone 3). */
  teams?: Team[] | undefined;
  projects: Project[];
  parentCandidates: Task[];
  assignee: Agent | null;
  runningNow: boolean;
  onPatch: (changes: TaskPatchFields) => Promise<boolean>;
  onRunAssignee: (agent: Agent) => Promise<void>;
}

export function TaskMetadataCard({
  task,
  agents,
  teams,
  projects,
  parentCandidates,
  assignee,
  runningNow,
  onPatch,
  onRunAssignee,
}: TaskMetadataCardProps) {
  return (
    <Card className="space-y-3.5 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">Details</h2>

      <Field label="Status" htmlFor="task-field-status">
        <Select
          id="task-field-status"
          value={task.status}
          onChange={(e) => void onPatch({ status: e.target.value as TaskStatus })}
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
          onChange={(e) => void onPatch({ priority: e.target.value as TaskPriority })}
        >
          {TASK_PRIORITY_ORDER.map((p) => (
            <option key={p} value={p}>
              {TASK_PRIORITY_LABELS[p]}
            </option>
          ))}
        </Select>
      </Field>

      <Field label="Assignee" htmlFor="task-field-assignee">
        <Select
          id="task-field-assignee"
          value={assigneeValue(task)}
          onChange={(e) => void onPatch(assigneeFields(e.target.value, teams !== undefined))}
        >
          <option value="">Unassigned</option>
          <AssigneeOptions agents={agents} teams={teams} />
        </Select>
      </Field>

      <Field label="Project" htmlFor="task-field-project">
        <Select
          id="task-field-project"
          value={task.project_id ?? ""}
          onChange={(e) =>
            void onPatch({
              project_id: e.target.value || null,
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
            void onPatch({
              parent_task_id: e.target.value || null,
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
            disabled={assignee.status === "paused" || runningNow}
            onClick={() => void onRunAssignee(assignee)}
          >
            <Play className="h-3.5 w-3.5" aria-hidden="true" />
            {assignee.status === "paused"
              ? `${assignee.name} is paused`
              : runningNow
                ? "Waking agent…"
                : `Run ${assignee.name} on this task`}
          </Button>
        </div>
      ) : null}
    </Card>
  );
}

/**
 * The assignee menu's choices: the agents, then the teams (plan/22 milestone 3) by their path.
 * Giving a task to a team asks the agent above it to pick one of its people.
 */
export function AssigneeOptions({ agents, teams }: { agents: readonly Agent[]; teams?: readonly Team[] | undefined }) {
  const agentOptions = agents.map((agent) => (
    <option key={agent.id} value={agent.id}>
      {agent.name} — {agent.title}
      {agent.status === "paused" ? " (paused)" : ""}
    </option>
  ));
  if (!teams || teams.length === 0) return <>{agentOptions}</>;
  return (
    <>
      <optgroup label="Agents">{agentOptions}</optgroup>
      <optgroup label="Teams">
        {teamsInOrder([...agents], [...teams]).map(({ team }) => (
          <option key={team.id} value={`${TEAM_ASSIGNEE}${team.id}`}>
            {teamPath(team, [...teams])} (team)
          </option>
        ))}
      </optgroup>
    </>
  );
}
