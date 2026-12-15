import { Play } from "lucide-react";
import { useEffect, useState } from "react";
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
import {
  effortLabel,
  fallbackHarnessCatalog,
  modelLabel,
  resolveModelOption,
  validEffortLevels,
} from "../../lib/models";
import type { EffortLevel, ModelOption } from "../../api/types";
import { assigneeFields, assigneeValue, TEAM_ASSIGNEE, teamPath, teamsInOrder } from "../../lib/teams";
import { Button, Card, Field, Select } from "../ui";

export type TaskPatchFields = Omit<TasksUpdateParams, "company_id" | "task_id">;

/**
 * Per-task model and effort overrides (`plan/49`, API level 49). Shown only when the computer has
 * them (`canOverrideModel`) and the task is not a chat thread, which always runs on its agent's
 * model and effort. The model and effort lists follow the assignee's catalog, the same way the
 * agent page's own model and effort lines do (`validEffortLevels`).
 */
function OverrideControls({
  task,
  agent,
  models,
  onPatch,
}: {
  task: Task;
  agent: Agent | null;
  /** The assignee's model catalog; the curated fallback catalog when discovery is not available. */
  models: readonly ModelOption[] | undefined;
  onPatch: (changes: TaskPatchFields) => Promise<boolean>;
}) {
  const [modelDraft, setModelDraft] = useState(task.model_override ?? "");
  const [otherOpen, setOtherOpen] = useState(false);
  const savedModel = task.model_override ?? "";
  const savedEffort = task.effort_override ?? "";
  const name = agent?.name ?? "the agent";

  // The saved value is the source of truth: when it changes underneath (another device, the
  // server's answer), the controls follow it again.
  useEffect(() => {
    setModelDraft(task.model_override ?? "");
    setOtherOpen(false);
  }, [task.model_override]);

  const options = models ?? [];
  const customModel = savedModel !== "" && resolveModelOption(savedModel, options) === null;
  const levels = validEffortLevels(modelDraft, options);
  // A saved value no list holds is still shown, as on the agent page.
  const effortOptions: EffortLevel[] =
    savedEffort !== "" && !levels.includes(savedEffort as EffortLevel)
      ? [...levels, savedEffort as EffortLevel]
      : levels;


  async function commitModel(next: string | null) {
    const ok = await onPatch({ model_override: next });
    if (!ok) return;
    setModelDraft(next ?? "");
    setOtherOpen(false);
  }

  function commitOtherDraft(): void {
    const trimmed = modelDraft.trim();
    if (trimmed === savedModel) {
      setOtherOpen(false);
      return;
    }
    void commitModel(trimmed === "" ? null : trimmed);
  }

  return (
    <>
      <Field
        label="Model override"
        htmlFor="task-field-model"
        hint={`The model this task runs on instead of ${name}'s own.`}
      >
        <Select
          id="task-field-model"
          value={otherOpen ? "__other__" : modelDraft}
          onChange={(e) => {
            const value = e.target.value;
            if (value === "__other__") {
              setOtherOpen(true);
              setModelDraft("");
              return;
            }
            void commitModel(value === "" ? null : value);
          }}
        >
          <option value="">Follow {name}</option>
          {options.map((option) => (
            <option key={option.id} value={option.id}>
              {option.label}
            </option>
          ))}
          {customModel && !otherOpen ? <option value={savedModel}>{savedModel}</option> : null}
          <option value="__other__">Other model…</option>
        </Select>
        {otherOpen ? (
          <input
            aria-label="Other model"
            className="mt-2 w-full rounded-lg border border-[var(--border)] bg-[var(--surface)] px-3 py-2 font-mono text-sm"
            value={modelDraft}
            placeholder="Type the model slug"
            onChange={(e) => setModelDraft(e.target.value)}
            onBlur={commitOtherDraft}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                commitOtherDraft();
              }
            }}
          />
        ) : null}
      </Field>

      <Field
        label="Effort override"
        htmlFor="task-field-effort"
        hint="How much the agent reasons on this task, instead of its own effort."
      >
        <Select
          id="task-field-effort"
          value={savedEffort}
          onChange={(e) => void onPatch({ effort_override: e.target.value || null })}
        >
          <option value="">Follow {name}</option>
          {effortOptions.map((level) => (
            <option key={level} value={level}>
              {effortLabel(level)}
            </option>
          ))}
        </Select>
      </Field>

      {task.model_override || task.effort_override ? (
        <div className="flex items-center justify-between gap-2 text-xs text-[var(--text-muted)]">
          <p>
            {task.model_override
              ? `This task runs on ${modelLabel(task.model_override, options)}. `
              : ""}
            {task.effort_override ? `Effort: ${effortLabel(task.effort_override)}.` : ""}
          </p>
          <button
            type="button"
            className="shrink-0 underline underline-offset-2 hover:text-[var(--text)]"
            onClick={() => void onPatch({ model_override: null, effort_override: null })}
          >
            Clear override
          </button>
        </div>
      ) : null}
    </>
  );
}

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
  /**
   * The assignee's model catalog, for the model override's list (plan/49). Without it the
   * controls still show, with the curated fallback catalog for the assignee's tool.
   */
  modelCatalog?: readonly ModelOption[] | undefined;
  /** False on an older computer or a chat task; the override controls are left out then. */
  canOverrideModel?: boolean;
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
  modelCatalog,
  canOverrideModel = false,
}: TaskMetadataCardProps) {
  const agent = assignee;
  const showOverride =
    canOverrideModel &&
    task.kind !== "chat" &&
    agent !== null &&
    agent.adapter !== "http" &&
    agent.adapter !== "process";
  const catalog =
    modelCatalog ??
    (showOverride ? fallbackHarnessCatalog(agent.adapter).models : undefined);
  const overrideFields = showOverride ? (
    <OverrideControls
      task={task}
      agent={agent}
      models={catalog}
      onPatch={onPatch}
    />
  ) : null;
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

      {overrideFields}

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
