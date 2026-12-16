import { useRef, useState } from "react";
import type { FormEvent } from "react";
import type {
  Agent,
  CompanyId,
  Project,
  Task,
  TaskId,
  TaskKind,
  TaskPriority,
  TaskStatus,
  TasksCreateParams,
  Team,
} from "../api/types";
import { useApi } from "../api/provider";
import { hasTaskModelOverride } from "../api/serverInfo";
import { effortLabel, EFFORT_LEVELS } from "../lib/models";
import { MediaUploads, useMediaUploads } from "./attachments/MediaUploads";
import { formatErrorMessage } from "../lib/errors";
import {
  TASK_KIND_LABELS,
  TASK_KIND_ORDER,
  TASK_PRIORITY_LABELS,
  TASK_PRIORITY_ORDER,
  TASK_STATUS_LABELS,
  TASK_STATUS_ORDER,
} from "../lib/format";
import { ChevronRight } from "lucide-react";
import { TEAM_ASSIGNEE } from "../lib/teams";
import { AssigneeOptions } from "./task/TaskMetadataCard";
import { Sheet } from "./Sheet";
import { Button, Field, Input, Select, Textarea } from "./ui";

export interface TaskCreateFormProps {
  companyId: CompanyId;
  agents: Agent[];
  /** The teams a task can be given to; left out below level 21 (plan/22 milestone 3). */
  teams?: Team[] | undefined;
  projects: Project[];
  tasks: Task[];
  defaultParentTaskId?: TaskId;
  /** An agent id or `team:<id>` value from the dock's quick-assignee selector. */
  defaultAssigneeId?: string;
  /** A project explicitly chosen in the quick composer. `null` means No project. */
  defaultProjectId?: string | null;
  /** The computer is at `AGENT_PROJECTS_API_LEVEL` (API level 50): the Project field starts from
   * the assignee's default project, and "No project" means none, sent as an explicit null. */
  canAttachProjects?: boolean;
  /** A title the owner already typed (Home's write box). */
  defaultTitle?: string;
  submitting?: boolean;
  onSubmit: (params: TasksCreateParams) => Promise<Task>;
  onCreated?: (task: Task) => void;
  onCancel?: () => void;
  onBusyChange?: (busy: boolean) => void;
}

export function TaskCreateSheet({ title, onCancel, ...form }: Omit<TaskCreateFormProps, "onBusyChange" | "onCancel"> & {
  title: string;
  onCancel: () => void;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <Sheet open title={title} busy={busy || form.submitting} onOpenChange={(open) => { if (!open) onCancel(); }}>
      <TaskCreateForm {...form} onCancel={onCancel} onBusyChange={setBusy} />
    </Sheet>
  );
}

export function TaskCreateForm({
  companyId,
  agents,
  teams,
  projects,
  tasks,
  defaultParentTaskId,
  defaultAssigneeId,
  defaultProjectId,
  defaultTitle,
  canAttachProjects = false,
  submitting: saving = false,
  onCreated,
  onSubmit,
  onCancel,
  onBusyChange,
}: TaskCreateFormProps) {
  const { connection } = useApi();
  const media = useMediaUploads(companyId);
  const [pending, setPending] = useState(false);
  const sending = useRef(false);
  const submitting = saving || pending;
  const [title, setTitle] = useState(defaultTitle ?? "");
  const [description, setDescription] = useState("");
  const [status, setStatus] = useState<TaskStatus>("todo");
  const [priority, setPriority] = useState<TaskPriority>("medium");
  const [kind, setKind] = useState<TaskKind>("work");
  const [assigneeId, setAssigneeId] = useState<string>(defaultAssigneeId ?? "");
  const assignee = agents.find((agent) => agent.id === assigneeId);
  const [projectChoice, setProjectChoice] = useState(defaultProjectId);
  const inheritedProjectId = canAttachProjects && kind !== "chat"
    ? assignee?.default_project_id ?? null
    : null;
  const projectId = projectChoice === undefined ? inheritedProjectId : projectChoice;
  const canOverrideModel = hasTaskModelOverride(connection.server) && kind !== "chat"
    && assignee?.adapter !== "http" && assignee?.adapter !== "process";
  const [modelOverride, setModelOverride] = useState("");
  const [effortOverride, setEffortOverride] = useState("");
  const [parentTaskId, setParentTaskId] = useState<string>(
    defaultParentTaskId ?? "",
  );
  const [blockedBy, setBlockedBy] = useState<TaskId[]>([]);
  const [error, setError] = useState<string | null>(null);

  function toggleBlocker(id: TaskId) {
    setBlockedBy((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  }

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    if (submitting || sending.current) return;
    const trimmed = title.trim();
    if (!trimmed) {
      setError("Title is required.");
      return;
    }
    setError(null);
    const params: TasksCreateParams = {
      company_id: companyId,
      title: trimmed,
      status,
      priority,
      kind,
      ...(description.trim() ? { description } : {}),
      ...(assigneeId.startsWith(TEAM_ASSIGNEE)
        ? { assignee_team_id: assigneeId.slice(TEAM_ASSIGNEE.length) }
        : assigneeId
          ? { assignee_agent_id: assigneeId }
          : {}),
      // API level 50: an explicit null means no project, not "inherit the assignee's default".
      // Without an assignee there is no default to inherit, so nothing is sent.
      ...(projectId
        ? { project_id: projectId }
        : canAttachProjects && projectChoice === null && assignee
          ? { project_id: null }
          : {}),
      ...(canOverrideModel && modelOverride.trim() ? { model_override: modelOverride.trim() } : {}),
      ...(canOverrideModel && effortOverride ? { effort_override: effortOverride } : {}),
      ...(parentTaskId ? { parent_task_id: parentTaskId } : {}),
      ...(blockedBy.length > 0 ? { blocked_by: blockedBy } : {}),
    };

    sending.current = true;
    setPending(true);
    onBusyChange?.(true);
    try {
      const task = await media.submitStaged((ids) => onSubmit({
        ...params,
        ...(ids && { staged_upload_ids: ids }),
      }));
      onCreated?.(task);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not create task."));
    } finally {
      sending.current = false;
      setPending(false);
      onBusyChange?.(false);
    }
  }

  return (
    <form onSubmit={handleSubmit} className="space-y-4" {...media.dropTarget(submitting)}>
      <Field label="Title" htmlFor="task-create-title" error={error}>
        <Input
          id="task-create-title"
          placeholder="Implement API health check"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          disabled={submitting}
          autoFocus
        />
      </Field>

      <Field label="Description" htmlFor="task-create-description">
        <Textarea
          id="task-create-description"
          rows={3}
          placeholder="Context, acceptance criteria, links…"
          value={description}
          onChange={(e) => setDescription(e.target.value)}
          disabled={submitting}
        />
      </Field>

      <Field
        label="Assignee"
        htmlFor="task-create-assignee"
        hint="Assigning an active agent wakes it up."
      >
        <Select
          id="task-create-assignee"
          value={assigneeId}
          onChange={(e) => setAssigneeId(e.target.value)}
          disabled={submitting}
        >
          <option value="">Unassigned</option>
          <AssigneeOptions agents={agents} teams={teams} />
        </Select>
      </Field>

      <MediaUploads queue={media} label="Attach photos or videos" disabled={submitting} />

      {/* The rest have defaults (To do, Medium, Work, none), so they wait under one toggle. */}
      <details className="group min-w-0" open={defaultParentTaskId ? true : undefined}>
        <summary className="flex min-h-10 cursor-pointer list-none items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text-secondary)] [&::-webkit-details-marker]:hidden">
          <ChevronRight aria-hidden="true" className="h-4 w-4 transition-transform group-open:rotate-90" />
          More options
        </summary>
        <div className="space-y-4 pt-2">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <Field label="Status" htmlFor="task-create-status">
              <Select
                id="task-create-status"
                value={status}
                onChange={(e) => setStatus(e.target.value as TaskStatus)}
                disabled={submitting}
              >
                {TASK_STATUS_ORDER.map((s) => (
                  <option key={s} value={s}>
                    {TASK_STATUS_LABELS[s]}
                  </option>
                ))}
              </Select>
            </Field>

            <Field label="Priority" htmlFor="task-create-priority">
              <Select
                id="task-create-priority"
                value={priority}
                onChange={(e) => setPriority(e.target.value as TaskPriority)}
                disabled={submitting}
              >
                {TASK_PRIORITY_ORDER.map((p) => (
                  <option key={p} value={p}>
                    {TASK_PRIORITY_LABELS[p]}
                  </option>
                ))}
              </Select>
            </Field>

            <Field label="Kind" htmlFor="task-create-kind">
              <Select
                id="task-create-kind"
                value={kind}
                onChange={(e) => setKind(e.target.value as TaskKind)}
                disabled={submitting}
              >
                {TASK_KIND_ORDER.map((k) => (
                  <option key={k} value={k}>
                    {TASK_KIND_LABELS[k]}
                  </option>
                ))}
              </Select>
            </Field>
          </div>

          {projects.length > 0 ? (
            <Field
              label="Project"
              htmlFor="task-create-project"
              hint={
                projectChoice === undefined && inheritedProjectId !== null
                  ? "Pre-filled from the assignee's default project."
                  : undefined
              }
            >
              <Select
                id="task-create-project"
                value={projectId ?? ""}
                onChange={(e) => setProjectChoice(e.target.value || null)}
                disabled={submitting}
              >
                <option value="">No project</option>
                {projects.map((project) => (
                  <option key={project.id} value={project.id}>
                    {project.name}
                  </option>
                ))}
              </Select>
            </Field>
          ) : null}

          {canOverrideModel ? (
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label="Model override" htmlFor="task-create-model">
                <Input
                  id="task-create-model"
                  value={modelOverride}
                  placeholder="Follow the agent"
                  onChange={(e) => setModelOverride(e.target.value)}
                  maxLength={256}
                  disabled={submitting}
                />
              </Field>
              <Field label="Effort override" htmlFor="task-create-effort">
                <Select
                  id="task-create-effort"
                  value={effortOverride}
                  onChange={(e) => setEffortOverride(e.target.value)}
                  disabled={submitting}
                >
                  <option value="">Follow the agent</option>
                  {EFFORT_LEVELS.map((level) => (
                    <option key={level} value={level}>{effortLabel(level)}</option>
                  ))}
                </Select>
              </Field>
            </div>
          ) : null}

          {tasks.length > 0 ? (
            <>
              <Field label="Parent task" htmlFor="task-create-parent">
                <Select
                  id="task-create-parent"
                  value={parentTaskId}
                  onChange={(e) => setParentTaskId(e.target.value)}
                  disabled={submitting}
                >
                  <option value="">None</option>
                  {tasks.map((t) => (
                    <option key={t.id} value={t.id}>
                      #{t.number} {t.title}
                    </option>
                  ))}
                </Select>
              </Field>

              {/* min-w-0: a fieldset is as wide as its longest title otherwise, past the dialog. */}
              <fieldset className="min-w-0 space-y-1.5">
                <legend className="text-sm font-medium text-[var(--text)]">
                  Blocked by
                </legend>
                <div className="max-h-36 space-y-1 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg)] p-2">
                  {tasks.map((t) => {
                    const checked = blockedBy.includes(t.id);
                    return (
                      <label
                        key={t.id}
                        className="flex min-h-9 min-w-0 cursor-pointer items-center gap-2 rounded px-1.5 py-1 text-sm text-[var(--text)] hover:bg-[var(--surface-hover)]"
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleBlocker(t.id)}
                          className="h-4 w-4 shrink-0 rounded accent-[var(--accent-solid)]"
                        />
                        <span className="shrink-0 font-mono text-xs text-[var(--text-muted)] tabular-nums">
                          #{t.number}
                        </span>
                        <span className="min-w-0 truncate">{t.title}</span>
                      </label>
                    );
                  })}
                </div>
              </fieldset>
            </>
          ) : null}
        </div>
      </details>

      <div className="flex justify-end gap-2 pt-2">
        {onCancel ? (
          <Button variant="ghost" onClick={onCancel} disabled={submitting}>
            Cancel
          </Button>
        ) : null}
        <Button type="submit" variant="primary" disabled={submitting}>
          {submitting ? "Creating…" : "Create task"}
        </Button>
      </div>
    </form>
  );
}
