import { useEffect, useMemo, useRef, useState } from "react";
import { SlashComposer } from "./slash/SlashComposer";
import { Link } from "react-router";
import { CornerDownLeft, Loader2, SlidersHorizontal } from "lucide-react";
import type { Agent, AgentId, CompanyId, Project, Task, TasksCreateParams, Team } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { TEAM_ASSIGNEE, teamPath } from "../lib/teams";
import { AssigneeOptions } from "./task/TaskMetadataCard";

export interface TaskDockComposerProps {
  companyId: CompanyId;
  slashEnabled?: boolean;
  inputId: string;
  label: string;
  placeholder: string;
  draft: string;
  onDraftChange: (value: string) => void;
  /** Fixed assignee (on AgentDetailPage): hides the selector and always dispatches to this agent. */
  fixedAssignee?: { agentId: AgentId; name: string };
  /** Available agents for the inline quick-assignee selector (HomePage / TasksPage). */
  agents?: readonly Agent[];
  /** Available teams for the inline quick-assignee selector (HomePage / TasksPage). */
  teams?: readonly Team[];
  /** Preferred initial assignee on Home/Tasks (e.g., `?agent=` filter on TasksPage), if valid. */
  preferredAssignee?: string;
  /** The computer is at `AGENT_PROJECTS_API_LEVEL` (API level 50): the assignee's default project
   * is pre-filled, and the assignee's change is followed while the owner has not chosen. */
  canAttachProjects?: boolean;
  /** The company's projects (API level 50): the picker on the assignee's attached projects. */
  projects?: readonly Project[];
  /** External task created via the "Add details" sheet, to display the `.dock-note` confirmation. */
  createdTask?: Task | null;
  isPending: boolean;
  onCreateTask: (params: TasksCreateParams) => Promise<Task>;
  onOpenDetails: (info: { title: string; assigneeId: string; projectId: string | null | undefined }) => void;
}

type DockNotice =
  | { kind: "status"; task: Task; targetName: string | null }
  | { kind: "error"; message: string };

function targetExists(value: string, agents: readonly Agent[], teams: readonly Team[]): boolean {
  if (value === "") return true;
  if (value.startsWith(TEAM_ASSIGNEE)) {
    const teamId = value.slice(TEAM_ASSIGNEE.length);
    return teams.some((t) => t.id === teamId);
  }
  return agents.some((a) => a.id === value);
}

function resolveTargetName(
  task: Pick<Task, "assignee_agent_id" | "assignee_team_id">,
  fixedAssignee: { agentId: AgentId; name: string } | undefined,
  agents: readonly Agent[],
  teams: readonly Team[],
): string | null {
  if (fixedAssignee && task.assignee_agent_id === fixedAssignee.agentId) {
    return fixedAssignee.name;
  }
  if (task.assignee_agent_id) {
    return agents.find((a) => a.id === task.assignee_agent_id)?.name ?? null;
  }
  if (task.assignee_team_id) {
    const team = teams.find((t) => t.id === task.assignee_team_id);
    return team ? teamPath(team, [...teams]) : null;
  }
  return null;
}

export function TaskDockComposer({
  companyId,
  slashEnabled,
  inputId,
  label,
  placeholder,
  draft,
  onDraftChange,
  fixedAssignee,
  agents = [],
  teams = [],
  preferredAssignee,
  canAttachProjects = false,
  projects = [],
  createdTask,
  isPending,
  onCreateTask,
  onOpenDetails,
}: TaskDockComposerProps) {
  const mountedRef = useRef(true);
  const contextGenRef = useRef(0);
  const submittingRef = useRef(false);
  const lastExternalIdRef = useRef<string | null>(createdTask?.id ?? null);
  const [skillBlocked, setSkillBlocked] = useState(false);
  const sendBlocked = isPending || (slashEnabled && skillBlocked);
  const [manualTarget, setManualTarget] = useState<string | null>(null);
  const [notice, setNotice] = useState<DockNotice | null>(null);
  const fixedAgentId = fixedAssignee?.agentId ?? null;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    contextGenRef.current += 1;
    submittingRef.current = false;
    setManualTarget(null);
    setProjectChoice(undefined);
    setNotice(null);
    lastExternalIdRef.current = createdTask?.id ?? null;
  }, [companyId, fixedAgentId]);

  useEffect(() => {
    if (manualTarget !== null && !targetExists(manualTarget, agents, teams)) {
      setManualTarget(null);
    }
  }, [manualTarget, agents, teams]);

  useEffect(() => {
    if (!createdTask) return;
    if (createdTask.id === lastExternalIdRef.current) return;
    lastExternalIdRef.current = createdTask.id;
    setNotice({
      kind: "status",
      task: createdTask,
      targetName: resolveTargetName(createdTask, fixedAssignee, agents, teams),
    });
  }, [createdTask, fixedAssignee, agents, teams]);

  const defaultTarget = useMemo(() => {
    if (fixedAssignee) return fixedAssignee.agentId;
    if (preferredAssignee && preferredAssignee !== "" && targetExists(preferredAssignee, agents, teams)) {
      return preferredAssignee;
    }
    const activeAgents = agents.filter((a) => a.status === "active");
    if (activeAgents.length === 1) return activeAgents[0]!.id;
    return "";
  }, [fixedAssignee, preferredAssignee, agents, teams]);

  const selectedTarget = useMemo(() => {
    if (fixedAssignee) return fixedAssignee.agentId;
    if (manualTarget !== null && targetExists(manualTarget, agents, teams)) {
      return manualTarget;
    }
    return defaultTarget;
  }, [fixedAssignee, manualTarget, agents, teams, defaultTarget]);

  // The project the task goes to (API level 50): the assignee's attached projects as options,
  // and the assignee's default project followed while the owner has not chosen one. With no
  // assignee there is no default to inherit.
  const projectOptions = useMemo(() => {
    if (!canAttachProjects || selectedTarget === "" || selectedTarget.startsWith(TEAM_ASSIGNEE)) {
      return [] as Project[];
    }
    return (
      agents
        .find((a) => a.id === selectedTarget)
        ?.project_ids?.map((id) => projects.find((p) => p.id === id))
        .filter((p): p is Project => p !== undefined) ?? []
    );
  }, [canAttachProjects, selectedTarget, agents, projects]);
  const assigneeDefaultProjectId = useMemo(() => {
    if (!canAttachProjects || selectedTarget === "" || selectedTarget.startsWith(TEAM_ASSIGNEE)) {
      return null;
    }
    return agents.find((a) => a.id === selectedTarget)?.default_project_id ?? null;
  }, [canAttachProjects, selectedTarget, agents]);

  // The owner's choice of project, or `null` for none; `undefined` means they never chose, so
  // the assignee's default project is followed.
  const [projectChoice, setProjectChoice] = useState<string | null | undefined>(undefined);
  const projectId =
    canAttachProjects && projectChoice !== undefined ? projectChoice : assigneeDefaultProjectId;

  const showSelector = !fixedAssignee && agents.length > 0;
  const showProjectSelector =
    canAttachProjects &&
    selectedTarget !== "" &&
    !selectedTarget.startsWith(TEAM_ASSIGNEE) &&
    projectOptions.length > 0;

  async function handleSubmit(input = draft) {
    const trimmed = input.trim();
    if (!trimmed) return;
    if (submittingRef.current || sendBlocked) return;

    const gen = contextGenRef.current;
    submittingRef.current = true;
    try {
      const params: TasksCreateParams = {
        company_id: companyId,
        title: trimmed,
        description: "",
        status: "todo",
        priority: "medium",
        kind: "work",
        ...(selectedTarget.startsWith(TEAM_ASSIGNEE)
          ? { assignee_team_id: selectedTarget.slice(TEAM_ASSIGNEE.length) }
          : selectedTarget
            ? { assignee_agent_id: selectedTarget }
            : {}),
        // An explicit null means no project, not "inherit the assignee's default".
        ...(canAttachProjects && selectedTarget && !selectedTarget.startsWith(TEAM_ASSIGNEE)
          ? { project_id: projectId ?? null }
          : {}),
      };
      const task = await onCreateTask(params);
      if (!mountedRef.current || contextGenRef.current !== gen) return;
      onDraftChange("");
      setNotice({
        kind: "status",
        task,
        targetName: resolveTargetName(task, fixedAssignee, agents, teams),
      });
    } catch (err) {
      if (!mountedRef.current || contextGenRef.current !== gen) return;
      setNotice({
        kind: "error",
        message: formatErrorMessage(err, "Could not create task."),
      });
    } finally {
      if (mountedRef.current && contextGenRef.current === gen) {
        submittingRef.current = false;
      }
    }
  }

  return (
    <div className="home-dock">
      <div className="col">
        {showSelector || showProjectSelector || notice ? (
          <div className="dock-bar">
            {showSelector ? (
              <select
                className="dock-target"
                aria-label="Assign task to"
                value={selectedTarget}
                disabled={isPending}
                onChange={(e) => {
                  if (notice) setNotice(null);
                  setManualTarget(e.target.value);
                  setProjectChoice(undefined);
                }}
              >
                <option value="">Unassigned</option>
                <AssigneeOptions agents={agents} teams={teams} />
              </select>
            ) : null}
            {showProjectSelector ? (
              <select
                className="dock-target"
                aria-label="Project"
                value={projectId ?? ""}
                disabled={isPending}
                onChange={(e) => {
                  if (notice) setNotice(null);
                  setProjectChoice(e.target.value || null);
                }}
              >
                <option value="">No project</option>
                {projectOptions.map((project) => (
                  <option key={project.id} value={project.id}>
                    {project.name}
                  </option>
                ))}
              </select>
            ) : null}
            {notice?.kind === "error" ? (
              <p className="dock-note" role="alert">
                {notice.message}
              </p>
            ) : notice?.kind === "status" ? (
              <p className="dock-note" role="status">
                {notice.targetName
                  ? `Task #${notice.task.number} given to ${notice.targetName}. `
                  : !notice.task.assignee_agent_id && !notice.task.assignee_team_id
                    ? `Task #${notice.task.number} created (unassigned). `
                    : `Task #${notice.task.number} created. `}
                <Link to={`/tasks/${notice.task.id}`}>Open</Link>
              </p>
            ) : null}
          </div>
        ) : null}

        <form className="write" onSubmit={e => { e.preventDefault(); void handleSubmit(); }}>
          <label className="sr-only" htmlFor={inputId}>
            {label}
          </label>
          {slashEnabled ? <SlashComposer
            context={{ surface: "home_dock", company_id: companyId,
              agent_id: selectedTarget && !selectedTarget.startsWith(TEAM_ASSIGNEE) ? selectedTarget : undefined }}
            id={inputId} rows={1} placeholder={placeholder} autoComplete="off"
            value={draft} readOnly={isPending} aria-busy={isPending || undefined}
            onSubmissionBlocked={setSkillBlocked}
            onValueChange={text => { setNotice(null); onDraftChange(text); }}
            onKeyDown={e => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
            onRun={text => void handleSubmit(text)}
          /> : <input
            id={inputId}
            type="text"
            placeholder={placeholder}
            autoComplete="off"
            value={draft}
            readOnly={isPending}
            aria-busy={isPending || undefined}
            onChange={(e) => {
              if (notice) setNotice(null);
              onDraftChange(e.target.value);
            }}
          />}
          <button
            type="button"
            className="dock-details"
            aria-label="Add details"
            title="Add details"
            disabled={sendBlocked}
            onClick={() => {
              if (submittingRef.current) return;
              onOpenDetails({ title: draft.trim(), assigneeId: selectedTarget, projectId: projectChoice });
            }}
          >
            <SlidersHorizontal className="icon" aria-hidden="true" />
            <span className="dock-details-label">Add details</span>
          </button>
          <button
            type="submit"
            className="icon-btn dock-send"
            aria-label={fixedAssignee ? `Send task to ${fixedAssignee.name}` : "Send task"}
            title="Send task"
            disabled={sendBlocked}
            data-ready={draft.trim().length > 0 && !sendBlocked ? "true" : undefined}
          >
            {isPending ? (
              <Loader2 className="icon animate-spin" aria-hidden="true" />
            ) : (
              <CornerDownLeft className="icon" aria-hidden="true" />
            )}
          </button>
        </form>
      </div>
    </div>
  );
}
