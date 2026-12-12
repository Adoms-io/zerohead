import { useEffect, useMemo, useRef, useState } from "react";
import type { FormEvent } from "react";
import { Link } from "react-router";
import { CornerDownLeft, Loader2, SlidersHorizontal } from "lucide-react";
import type { Agent, AgentId, CompanyId, Task, TasksCreateParams, Team } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { TEAM_ASSIGNEE, teamPath } from "../lib/teams";
import { AssigneeOptions } from "./task/TaskMetadataCard";

export interface TaskDockComposerProps {
  companyId: CompanyId;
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
  /** External task created via the "Add details" sheet, to display the `.dock-note` confirmation. */
  createdTask?: Task | null;
  isPending: boolean;
  onCreateTask: (params: TasksCreateParams) => Promise<Task>;
  onOpenDetails: (info: { title: string; assigneeId: string }) => void;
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
  inputId,
  label,
  placeholder,
  draft,
  onDraftChange,
  fixedAssignee,
  agents = [],
  teams = [],
  preferredAssignee,
  createdTask,
  isPending,
  onCreateTask,
  onOpenDetails,
}: TaskDockComposerProps) {
  const mountedRef = useRef(true);
  const contextGenRef = useRef(0);
  const submittingRef = useRef(false);
  const lastExternalIdRef = useRef<string | null>(createdTask?.id ?? null);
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

  const showSelector = !fixedAssignee && agents.length > 0;

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!trimmed) return;
    if (submittingRef.current || isPending) return;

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
        {showSelector || notice ? (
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
                }}
              >
                <option value="">Unassigned</option>
                <AssigneeOptions agents={agents} teams={teams} />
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

        <form className="write" onSubmit={handleSubmit}>
          <label className="sr-only" htmlFor={inputId}>
            {label}
          </label>
          <input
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
          />
          <button
            type="button"
            className="dock-details"
            aria-label="Add details"
            title="Add details"
            disabled={isPending}
            onClick={() => {
              if (submittingRef.current) return;
              onOpenDetails({ title: draft.trim(), assigneeId: selectedTarget });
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
            disabled={isPending}
            data-ready={draft.trim().length > 0 && !isPending ? "true" : undefined}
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
