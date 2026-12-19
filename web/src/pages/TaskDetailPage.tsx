import { SlashComposer } from "../components/slash/SlashComposer";
import { useSlashActions } from "../components/slash/useSlashActions";
import { SlashInvocationChip } from "../components/slash/SlashInvocationChip";
import { useEffect, useMemo, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent, ReactNode } from "react";
import { Link, useParams, useSearchParams } from "react-router";
import { AlertTriangle, ArrowLeft, ChevronDown, ChevronRight, CornerDownLeft, GitPullRequest, Link2, Save } from "lucide-react";
import {
  useAddTaskComment,
  useAgents,
  useKnownAgents,
  useApprovals,
  useCancelRun,
  useConnectors,
  useCreateTask,
  useMarkFailedRunsSeen,
  useMarkInboxReadForTarget,
  useMemoryPages,
  useProjects,
  useRunAgentNow,
  useRunLogs,
  useRuns,
  useTask,
  useTaskAttachments,
  useTaskComments,
  useTaskCosts,
  useTasks,
  useUpdateTask,
  useTaskTeams,
  useHarnessModels,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Agent, Approval, Run, TaskId } from "../api/types";
import { ApproveSheet } from "../components/ApproveSheet";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { MediaUploads, useMediaUploads } from "../components/attachments/MediaUploads";
import { AttachmentGallery } from "../components/attachments/AttachmentGallery";
import { RunFeedbackBar } from "../components/skills/RunFeedbackBar";
import { Parts, Story } from "../components/run/Story";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateSheet } from "../components/TaskCreateForm";
import { TaskBlockersCard } from "../components/task/TaskBlockersCard";
import { MarkDoneSplitButton } from "../components/task/MarkDoneSplitButton";
import { TaskMetadataCard, type TaskPatchFields } from "../components/task/TaskMetadataCard";
import { TaskRelationsSection } from "../components/task/TaskRelationsSection";
import { TaskRunsCard } from "../components/task/TaskRunsCard";
import { TaskSubtasksCard } from "../components/task/TaskSubtasksCard";
import { TaskWorktreePanel } from "../components/task/TaskWorktreePanel";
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
import { asSentence, clockTime } from "../lib/agentsState";
import { useAgentsState } from "../lib/useAgentsState";
import { approvalAsk } from "../lib/approvals";
import { formatErrorMessage } from "../lib/errors";
import { getSubtreeIds } from "../lib/format";
import { memoryPageHref } from "../lib/memory";
import { taskLinks } from "../lib/taskLinks";
import { buildTaskRelations } from "../lib/taskRelations";
import { isOpenTask, taskCostWords, taskState } from "../lib/tasks";
import { useNow } from "../lib/useNow";
import { hasAgentProjects, hasIndependentAgents, hasSeenMark, hasTaskCascadeDone, hasTaskModelOverride } from "../api/serverInfo";
import { agentMemoryBase } from "../lib/memoryScope";
import {
  needsFromYou,
  roundAgents,
  roundCost,
  roundWords,
  spanWords,
  whatHappened,
  type Round,
  type RoundState,
} from "../lib/whatHappened";

/** At most this many of a task's newest runs are read for "What happened"; an older one is a line with nothing to open. */
// ponytail: a task with more runs than the server's page of them shows the newest page only.
const RUNS_READ = 20;

/** The working area's column, for a task that is loading or cannot be shown. */
function Frame({ children }: { children: ReactNode }) {
  return (
    <div className="home">
      <div className="home-body">
        <div className="col">{children}</div>
      </div>
    </div>
  );
}

/** The error's last lines: what the lead of a failed task shows of it. */
const ERROR_LINES = 12;

/** A round's first words for its line in the map: its first line, cut short. */
function firstWords(text: string): string {
  const line = text.split(/\r?\n/).find((l) => l.trim())?.trim() ?? "";
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}

/** A round's mark in the map: water while it runs, amber while it waits on the owner, a ring when finished. */
function RoundMark({ state }: { state: RoundState }) {
  if (state === "failed") return <AlertTriangle className="alert-icon" aria-hidden="true" />;
  const tone = state === "running" ? "alive" : state === "waiting" ? "you" : state === "finished" ? "done" : undefined;
  return <span className="dot" data-tone={tone} aria-hidden="true" />;
}

/**
 * One task (plan/24): in the middle the answer (the state line, what the agent needs from the
 * owner, the live step or why it failed, the newest answer and its fold); at the side the map of
 * rounds, which shows an older round in the middle when pressed (`?round=`). Stop asks first.
 * Every other control of the task lives under Details.
 */
export function TaskDetailPage() {
  const { taskId } = useParams<{ taskId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const canAttachProjects = hasAgentProjects(connection.server);

  const taskQuery = useTask(activeCompanyId, taskId ?? null);
  const allTasksQuery = useTasks(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  // Names on past runs and comments include archived agents; the pickers do not.
  const knownAgents = useKnownAgents(activeCompanyId).data;
  const projectsQuery = useProjects(activeCompanyId);
  const commentsQuery = useTaskComments(activeCompanyId, taskId ?? null);
  const taskMedia = useMediaUploads(activeCompanyId, taskId);
  const commentMedia = useMediaUploads(activeCompanyId, taskId);
  const attachmentsQuery = useTaskAttachments(activeCompanyId, taskId ?? null);
  const taskAttachments = useMemo(
    () => attachmentsQuery.data ?? [],
    [attachmentsQuery.data],
  );
  const runsQuery = useRuns(activeCompanyId, taskId ? { task_id: taskId } : undefined);
  // The card and the state come from the pending approvals (every one of them); the newest 200
  // of all approvals only add the history rows.
  const approvalsPending = useApprovals(activeCompanyId, "pending");
  const approvalsAll = useApprovals(activeCompanyId, "all");
  // A task of an agent that works on its own reads and hands off in that agent's memory (plan/14).
  const ownAgentId = hasIndependentAgents(connection.server)
    ? (agentsQuery.data?.find((a) => a.independent && a.id === taskQuery.data?.assignee_agent_id)?.id ?? null)
    : null;
  const memoryBase = ownAgentId ? agentMemoryBase(ownAgentId) : "/memory";
  const pagesQuery = useMemoryPages(activeCompanyId, undefined, ownAgentId);
  const connectorsQuery = useConnectors(activeCompanyId);
  const costsQuery = useTaskCosts(activeCompanyId);
  // Opening a task is opening its runs and its Inbox items.
  useMarkFailedRunsSeen(activeCompanyId, runsQuery.data);
  useMarkInboxReadForTarget(activeCompanyId, taskId ? { task_id: taskId } : {});
  const now = useNow(true, 30_000);

  const updateTask = useUpdateTask();
  const createTask = useCreateTask();
  const addComment = useAddTaskComment();
  const runAgentNow = useRunAgentNow();
  const cancelRun = useCancelRun();

  const task = taskQuery.data;
  const allTasks = allTasksQuery.data ?? [];
  const agents = agentsQuery.data ?? [];
  const projects = projectsQuery.data ?? [];
  const runs = runsQuery.data ?? [];
  // Newest first, as the server sends them; the oldest are not read.
  const readRuns = runs.slice(0, RUNS_READ);
  const logs = useRunLogs(
    activeCompanyId,
    readRuns.map((r) => r.id),
  );

  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [dirtyText, setDirtyText] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [runNotice, setRunNotice] = useState<string | null>(null);
  const [subtaskOpen, setSubtaskOpen] = useState(false);
  const [approving, setApproving] = useState<Approval | null>(null);
  const [decided, setDecided] = useState<string | null>(null);
  const [panel, setPanel] = useState<"files" | "pages" | "written" | null>(null);
  const [stopping, setStopping] = useState<Run | null>(null);
  const [draft, setDraft] = useState("");
  const [dockPending, setDockPending] = useState(false);
  const [dockError, setDockError] = useState<string | null>(null);
  const [dockStatus, setDockStatus] = useState<string | null>(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [linksOpen, setLinksOpen] = useState(false);
  const [searchParams, setSearchParams] = useSearchParams();
  const sending = useRef(false);
  const sendSeqRef = useRef(0);
  const rafIdRef = useRef<number | null>(null);
  const headRef = useRef<HTMLElement | null>(null);

  // Reset local editor state when navigating to a different task or unmounting
  useEffect(() => {
    setDirtyText(false);
    setSaveError(null);
    setRunNotice(null);
    setDecided(null);
    setPanel(null);
    setStopping(null);
    setDraft("");
    setDockPending(false);
    setDockError(null);
    setDockStatus(null);
    setHistoryOpen(false);
    setLinksOpen(false);
    sending.current = false;
    return () => {
      sendSeqRef.current += 1;
      sending.current = false;
      if (rafIdRef.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = null;
      }
    };
  }, [taskId]);

  useEffect(() => {
    if (task && !dirtyText) {
      setTitle(task.title);
      setDescription(task.description);
    }
  }, [task, dirtyText]);

  const agentsById = useMemo(
    () => new Map((knownAgents ?? agents).map((a) => [a.id, a])),
    [knownAgents, agents],
  );
  const tasksById = useMemo(() => new Map(allTasks.map((t) => [t.id, t])), [allTasks]);
  const seenMark = hasSeenMark(connection.server);
  const taskTeams = useTaskTeams(activeCompanyId);
  // A task given to a team that waits for the owner to pick an agent (Home's "Pick an agent in Design").
  const agentsState = useAgentsState(activeCompanyId);
  // Per-task model and effort overrides (plan/49): the assignee's model catalog for the menu.
  const assigneeAgent = agentsById.get(task?.assignee_agent_id ?? "") ?? null;
  const slash = useSlashActions({ surface: "tasks", company_id: activeCompanyId ?? undefined,
    agent_id: assigneeAgent?.id, task_id: taskId });
  const canOverrideModel =
    hasTaskModelOverride(connection.server) && task != null && task.kind !== "chat";
  const overrideCatalog = useHarnessModels(
    assigneeAgent?.adapter,
    canOverrideModel && assigneeAgent !== null,
  );
  const overrideModels =
    overrideCatalog.data?.find((c) => assigneeAgent && c.harness === assigneeAgent.adapter)?.models ??
    overrideCatalog.data?.[0]?.models;
  const { teamTasks } = agentsState;
  const teamsById = useMemo(
    () => new Map((taskTeams ?? agentsState.teams).map((t) => [t.id, t])),
    [taskTeams, agentsState.teams],
  );
  const taskApprovals = useMemo(() => {
    const byId = new Map<string, Approval>();
    for (const a of approvalsAll.data ?? []) if (a.task_id === taskId) byId.set(a.id, a);
    for (const a of approvalsPending.data ?? []) if (a.task_id === taskId) byId.set(a.id, a);
    return [...byId.values()].sort((a, b) => a.created_at - b.created_at);
  }, [approvalsAll.data, approvalsPending.data, taskId]);
  const pageList = pagesQuery.data;
  const project = task?.project_id ? (projects.find((p) => p.id === task.project_id) ?? null) : null;

  // What happened is described again only when what it reads changes (a streamed event changes a
  // log's update time), not on every render.
  const logStamp = logs.map((l) => l.dataUpdatedAt).join(",");
  const history = useMemo(() => {
    if (!task) return null;
    const names = (id: string) => agentsById.get(id)?.name ?? "An agent";
    const titles = new Map((pageList ?? []).map((p) => [p.path, p.title]));
    return whatHappened({
      task,
      comments: commentsQuery.data ?? [],
      // Every run is told; only the newest `RUNS_READ` have a log (`logs` is as long as `readRuns`),
      // so an older one is its one line with nothing to open.
      runs: runs.map((run, i) => {
        const primary = agentsById.get(run.agent_id)?.adapter ?? null;
        return {
          run,
          agentName: names(run.agent_id),
          adapter: run.effective_adapter ?? primary,
          primaryAdapter: primary,
          entries: logs[i]?.data,
        };
      }),
      approvals: taskApprovals,
      nameOf: (actor) => (actor.startsWith("agent:") ? names(actor.slice("agent:".length)) : actor),
      context: {
        connectors: (connectorsQuery.data ?? []).map((c) => ({ slug: c.slug, name: c.name })),
        pageTitle: (path) => titles.get(path),
        projectPath: project?.path ?? null,
      },
      now: Date.now(),
    });
    // The logs themselves are read through `logStamp`.
  }, [task, commentsQuery.data, runsQuery.data, logStamp, taskApprovals, agentsById, connectorsQuery.data, pageList, project?.path]);

  // Links the agents wrote (a pull request above all), kept to one side so they are found at once.
  const links = useMemo(
    () =>
      taskLinks({
        comments: commentsQuery.data ?? [],
        logs: logs.map((l) => l.data),
        answers: runs.map((r) => ({ text: r.result_text ?? null, at: r.finished_at ?? r.created_at })),
        linkAttachments: taskAttachments.filter((a) => a.kind === "link"),
      }),
    // The logs themselves are read through `logStamp`.
    [commentsQuery.data, runsQuery.data, logStamp, taskAttachments],
  );

  if (taskQuery.isLoading) {
    return (
      <Frame>
        <LoadingState label="Loading task…" />
      </Frame>
    );
  }

  if (!task && !taskQuery.isError && connection.state !== "connected") {
    return (
      <Frame>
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
      </Frame>
    );
  }

  if (taskQuery.isError || !task || !activeCompanyId) {
    return (
      <Frame>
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
      </Frame>
    );
  }

  const companyId = activeCompanyId;
  const descendants = getSubtreeIds(allTasks, task.id, (t) => t.parent_task_id);
  const parentCandidates = allTasks.filter((t) => !descendants.has(t.id));
  const parentTask = task.parent_task_id ? (tasksById.get(task.parent_task_id) ?? null) : null;
  const subtasks = allTasks.filter((t) => t.parent_task_id === task.id);
  const blockerCandidates = allTasks.filter(
    (t) => t.id !== task.id && !task.blocked_by.includes(t.id),
  );
  const assignee = task.assignee_agent_id ? (agentsById.get(task.assignee_agent_id) ?? null) : null;
  const liveAssignee = assignee && !assignee.archived_at && !assignee.deleted_at ? assignee : null;
  const assigneePaused = liveAssignee?.status === "paused";
  const isDone = task.status === "done";
  const isCancelled = task.status === "cancelled";
  const isClosed = isDone || isCancelled;
  const openSubtaskCount = allTasks.filter(
    (t) => t.id !== task.id && descendants.has(t.id) && t.kind !== "chat" && isOpenTask(t),
  ).length;
  const willReopen = isDone && liveAssignee !== null;
  const handoffPath = `handoffs/task-${task.number}.md`;
  const hasHandoff = (pageList ?? []).some((p) => p.path === handoffPath);
  const pending = taskApprovals.filter((a) => a.status === "pending");
  const nameOf = (id: string) => agentsById.get(id)?.name ?? "An agent";
  const cost = taskCostWords(costsQuery.data?.find((row) => row.task_id === task.id));

  const stateOf = taskState(task, {
    agent: assignee,
    approval: pending.length > 0,
    // Only a computer that has the seen mark can say a failed run was not opened (as the list does).
    failedUnseen: seenMark && runs.some((r) => r.status === "failed" && r.seen_at == null),
    runs,
    now,
    pickAgent: teamTasks.some((w) => w.task.id === task.id),
  });
  const teamName =
    !assignee && task.assignee_team_id ? (taskTeams?.find((t) => t.id === task.assignee_team_id)?.name ?? null) : null;
  const relations = buildTaskRelations({
    task,
    parentTask,
    subtasks,
    unblockees: allTasks.filter((t) => t.id !== task.id && t.blocked_by.includes(task.id)),
    tasksById,
    agentsById,
    teamsById,
    runs: agentsState.runs,
    approvals: agentsState.approvals,
    unseenFailed: agentsState.unseenFailed,
    teamTasks,
    now,
  });

  /** The run going on now: Stop is offered only while there is one. */
  const going = runs.find((r) => r.status === "running") ?? null;
  const lead = history?.lead ?? null;
  // Blocked by its agent, not by another task or open subtasks: the agent waits for the owner's answer.
  const hasOpenSubtasks = subtasks.some(isOpenTask);
  const blockedOnYou =
    task.status === "blocked" &&
    !hasOpenSubtasks &&
    !task.blocked_by.some((id) => {
      const blocker = tasksById.get(id);
      return !blocker || isOpenTask(blocker);
    }) &&
    !runs.some((r) => r.status === "queued" || r.status === "running");
  // The state in words and whose move it is (plan/24 §2). "In review, waiting on you" and
  // "Blocked, waiting on you" are this page's own: the lists and Home count only what
  // `waitingTaskIds` counts.
  const pageState: { text: string; tone: "plain" | "you" | "alive" | "done"; alert?: boolean } =
    stateOf.tone === "alive" && going
      ? { text: `${nameOf(going.agent_id)} is working`, tone: "alive" }
      : stateOf.tone !== "you" && !stateOf.alert && task.status === "in_review" && !runs.some((r) => r.status === "queued")
        ? { text: "In review, waiting on you", tone: "you" }
        : stateOf.tone !== "you" && !stateOf.alert && blockedOnYou
          ? { text: "Blocked, waiting on you", tone: "you" }
          : task.status === "done"
          ? { text: "Done", tone: "done" }
          : { text: stateOf.text, tone: stateOf.tone === "alive" ? "alive" : stateOf.tone, ...(stateOf.alert ? { alert: true } : {}) };

  async function patch(changes: TaskPatchFields): Promise<boolean> {
    if (!task) return false;
    setSaveError(null);
    setRunNotice(null);
    try {
      await updateTask.mutateAsync({
        company_id: companyId,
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

  async function handleMarkDone(includeSubtasks: boolean): Promise<boolean> {
    return patch(
      includeSubtasks ? { status: "done", include_subtasks: true } : { status: "done" },
    );
  }

  async function handleRunAssignee(agent: Agent) {
    if (!task) return;
    setSaveError(null);
    setRunNotice(null);
    try {
      await runAgentNow.mutateAsync({
        company_id: companyId,
        agent_id: agent.id,
        task_id: task.id,
      });
      setRunNotice(`Wakeup queued for ${agent.name}.`);
    } catch (err) {
      setSaveError(formatErrorMessage(err, `Could not start ${agent.name}.`));
    }
  }

  /** The docked box: a comment on the task, reopening a Done task when continuing with a live assignee. */
  async function send(input = draft) {
    // A second send while one is going is refused, even in the same moment.
    if (sending.current || dockPending || !task) return;
    const body = input.trim();
    if (!body) {
      setDockStatus(null);
      setDockError("Write something before sending.");
      return;
    }
    const targetTaskId = task.id;
    const targetCompanyId = companyId;
    const shouldReopen = willReopen;
    const targetAssignee = liveAssignee;
    const targetPaused = assigneePaused;
    const wasCancelled = isCancelled;
    const wasOnNewest = onNewest;
    const seq = ++sendSeqRef.current;
    const isCurrent = () => sendSeqRef.current === seq;

    setDockError(null);
    setDockStatus(null);
    sending.current = true;
    setDockPending(true);
    try {
      if (await slash.resolve(body)) {
        if (isCurrent()) setDraft("");
        return;
      }
      await commentMedia.submitStaged((ids) => addComment.mutateAsync({
        company_id: targetCompanyId, task_id: targetTaskId, body,
        ...(ids && { staged_upload_ids: ids }),
      }));
      if (isCurrent()) {
        setDraft("");
        if (!wasOnNewest) {
          setSearchParams({}, { replace: false });
        }
      }
      let reopenFailed = false;
      if (shouldReopen) {
        try {
          // Always finish reopening on the server even if the user navigated away mid-flight.
          await updateTask.mutateAsync({
            company_id: targetCompanyId,
            task_id: targetTaskId,
            status: "todo",
          });
          if (isCurrent()) {
            setDockStatus(
              targetAssignee
                ? targetPaused
                  ? `Reopened for ${targetAssignee.name} (paused).`
                  : `Reopened and sent to ${targetAssignee.name}.`
                : "Task reopened.",
            );
          }
        } catch (err) {
          reopenFailed = true;
          if (isCurrent()) {
            const detail = formatErrorMessage(err, "Could not update task status.");
            setDockError(`Comment saved, but could not reopen the task: ${detail} Open Details to reopen it.`);
          }
        }
      } else if (isCurrent()) {
        setDockStatus(
          targetAssignee && !wasCancelled
            ? targetPaused
              ? `Saved for ${targetAssignee.name} (paused).`
              : `Sent to ${targetAssignee.name}.`
            : "Comment added.",
        );
      }
      if (!reopenFailed && isCurrent() && typeof requestAnimationFrame === "function") {
        if (rafIdRef.current !== null && typeof cancelAnimationFrame === "function") {
          cancelAnimationFrame(rafIdRef.current);
        }
        rafIdRef.current = requestAnimationFrame(() => {
          rafIdRef.current = null;
          if (!isCurrent()) return;
          const el = headRef.current;
          if (
            el &&
            typeof el.getBoundingClientRect === "function" &&
            typeof el.scrollIntoView === "function" &&
            el.getBoundingClientRect().top < 0
          ) {
            const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
            el.scrollIntoView({ behavior: reduced ? "auto" : "smooth", block: "start" });
          }
        });
      }
    } catch (err) {
      if (isCurrent()) {
        setDockError(formatErrorMessage(err, "Could not send that."));
      }
    } finally {
      if (isCurrent()) {
        sending.current = false;
        setDockPending(false);
      }
    }
  }

  /**
   * With a keyboard Enter sends and Shift+Enter starts a new line; on a touch screen Enter always
   * starts a new line and only the button sends; nothing is sent while a text composition is
   * going (an input method's Enter picks a candidate).
   */
  function onWriteKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (window.matchMedia?.("(pointer: coarse)").matches) return;
    e.preventDefault();
    void send();
  }

  const togglePanel = (which: "files" | "pages" | "written") => setPanel((p) => (p === which ? null : which));
  const files = history?.changedFiles ?? [];
  const pagesRead = history?.pagesRead ?? [];
  const pagesWritten = history?.pagesWritten ?? [];
  const handoffLink = hasHandoff ? <Link to={memoryPageHref(handoffPath, memoryBase)}>Handoff</Link> : null;
  const writeLabel =
    liveAssignee && !isCancelled
      ? `Write to ${liveAssignee.name} about this task`
      : "Write a comment on this task";

  // The rounds, the one shown in the middle (`?round=`, 1 is the oldest; the newest has none), and its runs.
  const allRounds = history?.rounds ?? [];
  const newestRound = allRounds[allRounds.length - 1] ?? null;
  const asked = Number(searchParams.get("round"));
  const shown =
    Number.isInteger(asked) && asked >= 1 && asked < allRounds.length ? allRounds[asked - 1]! : newestRound;
  const onNewest = shown === newestRound;
  const pick = (round: Round) =>
    setSearchParams(round === newestRound ? {} : { round: String(round.number) }, { replace: false });
  const shownRuns = shown?.runs ?? [];
  // A round with no run of its own (a comment on a task that is done) shows the task's newest run's log.
  const shownLastRun = shownRuns[shownRuns.length - 1]?.input.run ?? (onNewest ? (runs[0] ?? null) : null);

  // What the agent needs from the owner (plan/24 §3): a request that waits, or the asks of the
  // newest answer of a task in review. Only on the newest round.
  const inReview = task.status === "in_review";
  const asks = (inReview || blockedOnYou) && newestRound?.output ? needsFromYou(newestRound.output.text) : null;
  // A task its agent blocked with an answer waits for the owner's reply, asks or not.
  const card = onNewest && (pending.length > 0 || asks !== null || (blockedOnYou && !!newestRound?.output));
  const askerName = pending[0] ? nameOf(pending[0].agent_id) : (assignee?.name ?? newestRound?.output?.by ?? "the agent");

  // The answer in the middle: the shown round's, else (while the newest round runs, or when nothing
  // ran in it) the last one given. A newest round that has not run yet shows what the owner asked.
  const lastAnswer =
    onNewest && shown && !shown.output && (shown.state === "running" || shown.state === "starting" || shown.state === "quiet")
      ? ([...allRounds].reverse().find((r) => r.output)?.output ?? null)
      : null;
  const output = shown?.output ?? lastAnswer;
  const outputText = output && onNewest && asks && output === newestRound?.output ? asks.rest : output?.text;
  const showRequest =
    shown !== null && (!onNewest || (!shown.output && ((shown.state !== "running" && shown.state !== "starting") || !lastAnswer)));

  // The totals: every run's time, added up, and the task's cost as the list says it.
  const totalTime = runs.reduce((sum, r) => {
    if (r.status === "queued") return sum;
    const from = r.started_at ?? r.created_at;
    return sum + Math.max(0, (r.finished_at ?? (r.status === "running" ? now : r.updated_at)) - from);
  }, 0);
  const runsWords = runs.length > 0 ? `${runs.length} ${runs.length === 1 ? "run" : "runs"}` : null;
  const timeWords = totalTime > 0 ? spanWords(0, totalTime) : null;
  const facts = [
    assignee ? assignee.name : teamName ? `Given to ${teamName}` : "Nobody yet",
    runsWords,
    cost?.short ?? null,
    timeWords,
    project?.name ?? null,
  ]
    .filter(Boolean)
    .join(" · ");

  const filesLink =
    files.length > 0 ? (
      <button type="button" aria-expanded={panel === "files"} aria-controls="task-files" onClick={() => togglePanel("files")}>
        {files.length} {files.length === 1 ? "file" : "files"} changed
      </button>
    ) : null;

  const retiredName = assignee ? assignee.name.replace(/, deleted$/, "") : "";
  const dockHint = willReopen
    ? assigneePaused
      ? `Sending this reopens the task. ${liveAssignee.name} is paused and will run when resumed.`
      : `Sending this reopens the task and wakes ${liveAssignee.name}.`
    : isCancelled && liveAssignee
      ? `This task is cancelled. Sending adds a note without waking ${liveAssignee.name}.`
      : assignee && !liveAssignee
        ? assignee.deleted_at
          ? `${retiredName} was deleted. Sending adds a note without waking it.`
          : `${retiredName} is archived. Sending adds a note without waking it.`
        : liveAssignee
          ? assigneePaused
            ? `${liveAssignee.name} is paused. Sending saves your message until it is resumed.`
            : `Sending this wakes ${liveAssignee.name}.`
          : null;

  /** The box that writes to the agent: in the card when the card is shown, else docked at the bottom. */
  const writeBox = (label: string) => (
    <>
      {dockError ? (
        <p className="dock-note" role="alert">
          {dockError}
        </p>
      ) : dockStatus ? (
        <p className="dock-note" role="status">
          {dockStatus}
        </p>
      ) : dockHint ? (
        <p className="dock-note">{dockHint}</p>
      ) : null}
      <MediaUploads queue={commentMedia} label="Attach to comment" disabled={dockPending} />
      {slash.feedback}
      <form className="write" {...commentMedia.dropTarget(dockPending)} onSubmit={(e) => { e.preventDefault(); void send(); }}>
        <label className="sr-only" htmlFor="task-write">
          {label}
        </label>
        <SlashComposer
          context={{ surface: "tasks", company_id: companyId, agent_id: assigneeAgent?.id }}
          agent={assigneeAgent}
          model={task.model_override}
          onRun={text => void send(text)}
          id="task-write"
          rows={1}
          placeholder={label}
          autoComplete="off"
          value={draft}
          readOnly={dockPending}
          aria-busy={dockPending}
          onValueChange={(value) => {
            setDraft(value);
            if (dockStatus) setDockStatus(null);
            if (dockError) setDockError(null);
          }}
          onKeyDown={onWriteKey}
        />
        <button
          type="submit"
          className="icon-btn"
          aria-label={liveAssignee && !isCancelled ? `Send to ${liveAssignee.name}` : "Send the comment"}
          disabled={dockPending}
        >
          <CornerDownLeft className="icon" aria-hidden="true" />
        </button>
      </form>
    </>
  );

  return (
    <div className="home task-page" {...taskMedia.dropTarget(false, true)}>
      <div className="home-body">
        <div className="task-grid">
          <header className="task-head" ref={headRef}>
            <p className="crumb">
              <Link to="/tasks">Tasks</Link> / {task.number}
            </p>
            <SlashInvocationChip invocation={task.invocation} />
            <h1 className="say">{task.invocation?.args || task.invocation?.label || task.title}</h1>
            <div className="meta-row state-line">
              <span className="state-words">
                {pageState.alert ? (
                  <AlertTriangle className="alert-icon" aria-hidden="true" />
                ) : (
                  <span className="dot" data-tone={pageState.tone === "plain" ? undefined : pageState.tone} aria-hidden="true" />
                )}
                <span className="who-words">{pageState.text}</span>
              </span>
              <span>{facts}</span>
              {canOverrideModel && (task.model_override || task.effort_override) ? (
                <span data-testid="task-override-fact">
                  Override:{" "}
                  {[task.model_override, task.effort_override].filter(Boolean).join(" · ")}
                </span>
              ) : null}
              {going || !isClosed ? (
                <div className="task-head-actions meta-end">
                  {going ? (
                    <button type="button" className="btn btn-plain" onClick={() => setStopping(going)}>
                      Stop
                    </button>
                  ) : null}
                  {!isClosed ? (
                    <MarkDoneSplitButton
                      openSubtaskCount={openSubtaskCount}
                      cascadeSupported={hasTaskCascadeDone(connection.server)}
                      pending={updateTask.isPending}
                      onMarkDone={() => void handleMarkDone(false)}
                      onMarkDoneWithSubtasks={() => void handleMarkDone(true)}
                    />
                  ) : null}
                </div>
              ) : null}
            </div>
            {decided ? (
              <p className="task-note" role="status" data-testid="task-decided">
                {decided}
              </p>
            ) : null}
            {runNotice ? <InlineAlert tone="success" className="mt-3">{runNotice}</InlineAlert> : null}
            {saveError ? <InlineAlert className="mt-3">{saveError}</InlineAlert> : null}
          </header>

          <div className="task-side" data-open={historyOpen || undefined}>
            <button
              type="button"
              className="hist-row"
              aria-expanded={historyOpen}
              aria-controls="task-rail"
              onClick={() => setHistoryOpen((o) => !o)}
            >
              <span>
                History · {allRounds.length} {allRounds.length === 1 ? "round" : "rounds"}
              </span>
              <ChevronDown className="fold-icon" aria-hidden="true" />
            </button>
            <aside className="task-rail" id="task-rail" aria-label="What happened">
              {runsWords ? (
                <p className="rail-total">
                  {cost ? <b>{cost.short}</b> : null}
                  {[cost ? "" : null, runsWords, timeWords].filter((w) => w !== null).join(" · ")}
                </p>
              ) : null}
              <h2 className="label">What happened</h2>
              <ol className="rounds">
                {allRounds.map((round) => (
                  <li key={round.key}>
                    <button
                      type="button"
                      className="round"
                      aria-current={round === shown ? "true" : undefined}
                      onClick={() => pick(round)}
                    >
                      <RoundMark state={round.state} />
                      <span>
                        <span className="q">
                          <i>{clockTime(round.at, now)}</i>
                          {round.asker ? `${round.asker}: ` : ""}
                          {firstWords(round.request)}
                        </span>
                        <span className="m">{roundWords(round)}</span>
                      </span>
                    </button>
                  </li>
                ))}
              </ol>
            </aside>
            {links.length > 0 ? (
              <aside className="task-links" aria-label="Links" data-open={linksOpen || undefined}>
                <button
                  type="button"
                  className="task-links-toggle"
                  aria-expanded={linksOpen}
                  aria-controls={linksOpen ? "task-links-list" : undefined}
                  onClick={() => setLinksOpen((o) => !o)}
                >
                  <span>Links · {links.length}</span>
                  <ChevronDown className="fold-icon" aria-hidden="true" />
                </button>
                {linksOpen ? (
                  <ul id="task-links-list" className="task-links-list">
                    {links.map((link) => (
                      <li key={link.url}>
                        <a href={link.url} target="_blank" rel="noopener noreferrer" title={link.url}>
                          {link.pullRequest ? (
                            <GitPullRequest className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                          ) : (
                            <Link2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                          )}
                          <span>{link.pullRequest ? `Pull request ${link.label}` : link.label}</span>
                        </a>
                      </li>
                    ))}
                  </ul>
                ) : null}
              </aside>
            ) : null}
          </div>

          <div className="task-centre">
            {activeCompanyId ? (
              <TaskWorktreePanel key={task.id} companyId={activeCompanyId} task={task} />
            ) : null}
            {!onNewest && shown ? (
              <p className="round-back">
                <span>
                  Round {shown.number} of {allRounds.length}
                </span>{" "}
                · <Link to={{ search: "" }}>Back to the newest</Link>
              </p>
            ) : null}

            {card ? (
              <section className="needs" aria-labelledby="needs-title">
                <h2 id="needs-title">
                  <span className="dot" data-tone="you" aria-hidden="true" />
                  What {askerName} needs from you
                </h2>
                {pending.length > 0 ? (
                  <ul className="needs-asks">
                    {pending.map((approval, index) => {
                      const ask = approvalAsk(approval);
                      return (
                        <li key={approval.id} className="needs-ask">
                          <p className="slip-say">
                            <b>{nameOf(approval.agent_id)}</b> asks: {asSentence(approval.title)}
                          </p>
                          <p className="slip-meta">{ask.reason}</p>
                          {ask.command ? <pre className="cmd">{ask.command}</pre> : null}
                          {ask.moreBlocks > 0 ? <p className="slip-meta">and {ask.moreBlocks} more in the details</p> : null}
                          <div className="slip-acts">
                            <button
                              type="button"
                              className={index === 0 ? "btn btn-main" : "btn"}
                              onClick={() => setApproving(approval)}
                            >
                              Approve
                            </button>
                            <Link to={`/approvals/${approval.id}`} className="btn btn-plain">
                              Look first
                            </Link>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                ) : null}
                {asks?.question ? <SafeMarkdown content={asks.question} className="needs-md" /> : null}
                {asks ? (
                  <ol className="needs-list">
                    {asks.asks.map((item, i) => (
                      <li key={i}>
                        <SafeMarkdown content={item} className="needs-md" />
                      </li>
                    ))}
                  </ol>
                ) : null}
                <div className="needs-reply">{writeBox(`Reply to ${askerName}`)}</div>
              </section>
            ) : null}

            {onNewest && lead && lead.kind !== "answer" && lead.kind !== "asked" && pending.length === 0 ? (
              <section className="lead" aria-label="Now">
                {lead.kind === "live" ? (
                  <p className="lead-now">
                    <span className="dot" data-tone="alive" aria-hidden="true" />
                    <Parts parts={lead.step.parts} base={memoryBase} />
                  </p>
                ) : lead.kind === "failed" ? (
                  <>
                    <p className="lead-now">
                      <AlertTriangle className="alert-icon" aria-hidden="true" />
                      {lead.text}
                    </p>
                    {lead.error.length > 0 ? <pre className="cmd">{lead.error.slice(-ERROR_LINES).join("\n")}</pre> : null}
                    <p className="lead-note">
                      {lead.note}
                      {assignee ? ` Write to ${assignee.name} below to have it try again.` : null}
                    </p>
                  </>
                ) : (
                  <p className="lead-now">{lead.text}</p>
                )}
              </section>
            ) : null}

            {shown &&
            (showRequest ||
              (output && outputText) ||
              shown.notes.length > 0 ||
              taskAttachments.some(
                (a) =>
                  !a.comment_id &&
                  ((a.run_id && shown.runs.some((r) => r.input.run.id === a.run_id)) ||
                    (!taskMedia.enabled && !a.run_id && onNewest)),
              )) ? (
              <section className="answer" aria-label="Answer">
                {showRequest ? (
                  <>
                    <p className="by">
                      {shown.asker ? `${shown.asker} asked at ${clockTime(shown.at, now)}` : clockTime(shown.at, now)}
                    </p>
                    <SafeMarkdown content={shown.request} className="answer-md answer-request" />
                  </>
                ) : null}
                {output && outputText ? (
                  <>
                    <p className="by">
                      {lastAnswer
                        ? `${output.by}'s last answer, ${clockTime(output.at, now)}`
                        : `${output.by} answered at ${clockTime(output.at, now)}`}
                    </p>
                    <SafeMarkdown content={outputText} className="answer-md" />
                  </>
                ) : null}
                {activeCompanyId ? (
                  <AttachmentGallery
                    attachments={taskAttachments.filter(
                      (a) =>
                        !a.comment_id &&
                        ((a.run_id && shown.runs.some((r) => r.input.run.id === a.run_id)) ||
                          (!taskMedia.enabled && !a.run_id && onNewest)),
                    )}
                    scope={{ companyId: activeCompanyId }}
                  />
                ) : null}
                {shown.notes.map((note) => (
                  <p key={note.key} className="home-note">
                    {note.text}
                  </p>
                ))}
              </section>
            ) : null}

            {taskMedia.enabled && (
              <section aria-label="Task attachments">
                <MediaUploads queue={taskMedia} label="Attach media" immediate />
                <AttachmentGallery
                  attachments={taskAttachments.filter((a) => !a.comment_id && !a.run_id)}
                  scope={{ companyId }}
                  allowDelete
                />
              </section>
            )}

            {shown && shown.story.length > 0 ? (
              // Keyed by the round: a fold opened on one round is not open on the next.
              <details className="round-fold" key={`${task.id}:${shown.key}`}>
                <summary>
                  <ChevronRight className="fold-icon" aria-hidden="true" />
                  <span>
                    {[
                      `What ${roundAgents(shown)} did`,
                      shown.state !== "running" && shown.duration > 0 ? spanWords(0, shown.duration) : null,
                      roundCost(shown),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </summary>
                <Story passages={shown.story} now={now} base={memoryBase} />
              </details>
            ) : null}

            {!runsQuery.isLoading && runs.length === 0 ? (
              <p className="home-note">No run has worked on this task yet.</p>
            ) : null}
            <div className="raw">
              {shownLastRun ? <Link to={`/runs/${shownLastRun.id}?view=raw`}>Show the raw log</Link> : null}
              {filesLink}
              {pagesRead.length > 0 ? (
                <button type="button" aria-expanded={panel === "pages"} aria-controls="task-pages" onClick={() => togglePanel("pages")}>
                  {pagesRead.length} memory {pagesRead.length === 1 ? "page" : "pages"} read
                </button>
              ) : null}
              {pagesWritten.length > 0 ? (
                <button
                  type="button"
                  aria-expanded={panel === "written"}
                  aria-controls="task-written"
                  onClick={() => togglePanel("written")}
                >
                  {pagesWritten.length} memory {pagesWritten.length === 1 ? "page" : "pages"} written
                </button>
              ) : null}
              {handoffLink}
            </div>
            {panel === "files" ? (
              <ul className="raw-panel" id="task-files">
                {files.map((file) => (
                  <li key={file}>
                    <code>{file}</code>
                  </li>
                ))}
              </ul>
            ) : null}
            {panel === "pages" || panel === "written" ? (
              <ul className="raw-panel" id={panel === "pages" ? "task-pages" : "task-written"}>
                {(panel === "pages" ? pagesRead : pagesWritten).map((page) => (
                  <li key={page.path}>
                    <Link to={memoryPageHref(page.path, memoryBase)}>{page.title}</Link>
                  </li>
                ))}
              </ul>
            ) : null}

            {shownLastRun && shownLastRun.status !== "queued" && shownLastRun.status !== "running" ? (
              <RunFeedbackBar
                runId={shownLastRun.id}
                agentId={shownLastRun.agent_id}
                agentName={nameOf(shownLastRun.agent_id)}
                taskTitle={task.title}
                resultExcerpt={shownLastRun.result_text}
              />
            ) : null}

            <TaskRelationsSection relations={relations} />

            <details className="task-details">
            <summary>Details</summary>
            <div className="task-details-body">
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
                      <Button type="submit" size="sm" variant="primary" disabled={updateTask.isPending}>
                        <Save className="h-3.5 w-3.5" aria-hidden="true" />
                        {updateTask.isPending ? "Saving…" : "Save changes"}
                      </Button>
                    </div>
                  ) : null}
                </form>
              </Card>

              <TaskMetadataCard
                task={task}
                agents={agents}
                teams={taskTeams}
                projects={projects}
                parentCandidates={parentCandidates}
                assignee={assignee}
                runningNow={runAgentNow.isPending}
                onPatch={patch}
                onRunAssignee={handleRunAssignee}
                modelCatalog={overrideModels}
                canOverrideModel={canOverrideModel}
              />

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
                  companyId={activeCompanyId}
                  attachments={taskAttachments}
                  loading={commentsQuery.isLoading}
                  listOnly
                />
              </Card>

              <TaskRunsCard runs={runs} agentsById={agentsById} loading={runsQuery.isLoading} />
            </div>
          </details>
          </div>
        </div>
      </div>

      {card ? null : (
        <div className="home-dock">
          <div className="col">{writeBox(writeLabel)}</div>
        </div>
      )}

      <ConfirmSheet
        open={stopping !== null}
        title={`Stop ${stopping ? nameOf(stopping.agent_id) : "the agent"}'s run?`}
        body="It ends now. What it changed so far stays."
        action="Stop the run"
        onConfirm={async () => {
          if (!stopping) return;
          await cancelRun.mutateAsync({ company_id: companyId, run_id: stopping.id });
          setStopping(null);
        }}
        onClose={() => setStopping(null)}
      />

      {approving ? (
        <ApproveSheet
          companyId={companyId}
          approval={approving}
          agentName={nameOf(approving.agent_id)}
          task={task}
          now={now}
          onClose={() => setApproving(null)}
          onDecided={(message) => {
            setDecided(message);
            setApproving(null);
          }}
        />
      ) : null}

      {subtaskOpen ? (
        <TaskCreateSheet
          title={`New subtask of #${task.number}`}
          companyId={companyId}
          agents={agents}
          teams={taskTeams}
          projects={projects}
          tasks={allTasks}
          defaultParentTaskId={task.id}
          canAttachProjects={canAttachProjects}
          submitting={createTask.isPending}
          onSubmit={(params) => createTask.mutateAsync(params)}
          onCreated={() => setSubtaskOpen(false)}
          onCancel={() => setSubtaskOpen(false)}
        />
      ) : null}
    </div>
  );
}
