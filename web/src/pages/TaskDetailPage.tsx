import { useEffect, useMemo, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent, ReactNode } from "react";
import { Link, useParams } from "react-router";
import { AlertTriangle, ArrowLeft, CornerDownLeft, Save } from "lucide-react";
import {
  useAddTaskComment,
  useAgents,
  useKnownAgents,
  useApprovals,
  useConnectors,
  useCreateTask,
  useMarkFailedRunsSeen,
  useMemoryPages,
  useProjects,
  useRunAgentNow,
  useRunLogs,
  useRuns,
  useTask,
  useTaskComments,
  useTaskCosts,
  useTasks,
  useUpdateTask,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Agent, Approval, TaskId } from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { ApproveSheet } from "../components/ApproveSheet";
import { Sheet } from "../components/Sheet";
import { TaskComments } from "../components/TaskComments";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { TaskBlockersCard } from "../components/task/TaskBlockersCard";
import { TaskMetadataCard, type TaskPatchFields } from "../components/task/TaskMetadataCard";
import { TaskRunsCard } from "../components/task/TaskRunsCard";
import { TaskSubtasksCard } from "../components/task/TaskSubtasksCard";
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
import { approvalAsk } from "../lib/approvals";
import { formatErrorMessage } from "../lib/errors";
import { getSubtreeIds } from "../lib/format";
import { memoryPageHref } from "../lib/memory";
import { taskCostWords, taskState } from "../lib/tasks";
import { useNow } from "../lib/useNow";
import { hasIndependentAgents, hasSeenMark } from "../api/serverInfo";
import { agentMemoryBase } from "../lib/memoryScope";
import { whatHappened, type Part, type Step } from "../lib/whatHappened";

/** At most this many of a task's newest runs are read for "What happened"; older ones show only how they began and ended. */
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

function Parts({ parts, base }: { parts: readonly Part[]; base: string }) {
  return (
    <>
      {parts.map((part, i) => {
        switch (part.kind) {
          case "strong":
            return <b key={i}>{part.text}</b>;
          case "code":
            return <code key={i}>{part.text}</code>;
          case "page":
            return (
              <Link key={i} to={memoryPageHref(part.path, base)}>
                {part.title}
              </Link>
            );
          default:
            return <span key={i}>{part.text}</span>;
        }
      })}
    </>
  );
}

function StepRow({
  step,
  now,
  open,
  onToggle,
  base,
}: {
  step: Step;
  now: number;
  open: boolean;
  onToggle: () => void;
  base: string;
}) {
  return (
    <li className="step" data-tone={step.tone}>
      <span className="when">{step.at === null ? "now" : clockTime(step.at, now)}</span>
      <span className="step-body">
        {step.tone === "live" ? <span className="dot" data-tone="alive" aria-hidden="true" /> : null}
        {step.tone === "you" ? <span className="dot" data-tone="you" aria-hidden="true" /> : null}
        {step.tone === "failed" ? <AlertTriangle className="alert-icon" aria-hidden="true" /> : null}
        {step.full && open ? (
          <span className="step-full">{step.full}</span>
        ) : (
          <Parts parts={step.parts} base={base} />
        )}
        {step.full ? (
          <button type="button" className="link-btn" aria-expanded={open} onClick={onToggle}>
            {open ? "Show less" : "Show all"}
          </button>
        ) : null}
      </span>
    </li>
  );
}

/**
 * One task: its title, who has it and in what state, the approval it waits on, what happened in
 * plain sentences (from the runs' structured events), and the box to write to the agent. Every
 * other control of the task lives under Details.
 */
export function TaskDetailPage() {
  const { taskId } = useParams<{ taskId: string }>();
  const { activeCompanyId, connection, reconnectNow } = useApi();

  const taskQuery = useTask(activeCompanyId, taskId ?? null);
  const allTasksQuery = useTasks(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  // Names on past runs and comments include archived agents; the pickers do not.
  const knownAgents = useKnownAgents(activeCompanyId).data;
  const projectsQuery = useProjects(activeCompanyId);
  const commentsQuery = useTaskComments(activeCompanyId, taskId ?? null);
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
  // Opening a task is opening its runs: a failed one no longer needs the owner.
  useMarkFailedRunsSeen(activeCompanyId, runsQuery.data);
  const now = useNow(true, 30_000);

  const updateTask = useUpdateTask();
  const createTask = useCreateTask();
  const addComment = useAddTaskComment();
  const runAgentNow = useRunAgentNow();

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
  const [panel, setPanel] = useState<"files" | "pages" | null>(null);
  const [openSteps, setOpenSteps] = useState<ReadonlySet<string>>(new Set());
  const [draft, setDraft] = useState("");
  const [dockError, setDockError] = useState<string | null>(null);
  const sending = useRef(false);

  // Reset local editor state when navigating to a different task
  useEffect(() => {
    setDirtyText(false);
    setSaveError(null);
    setRunNotice(null);
    setDecided(null);
    setPanel(null);
    setOpenSteps(new Set());
    setDraft("");
    setDockError(null);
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
      runs: readRuns.map((run, i) => ({
        run,
        agentName: names(run.agent_id),
        adapter: agentsById.get(run.agent_id)?.adapter ?? null,
        entries: logs[i]?.data,
      })),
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
  });

  const steps = history?.steps ?? [];
  const wide = steps.some(
    (s) => s.at !== null && new Date(s.at).toDateString() !== new Date(now).toDateString(),
  );
  const latestRun = runs[0] ?? null;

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

  /** The docked box: a comment on the task, through the same method the comment form used. */
  async function send(e: { preventDefault: () => void }) {
    e.preventDefault();
    // A second send while one is going is refused, even in the same moment.
    if (sending.current || addComment.isPending || !task) return;
    const body = draft.trim();
    if (!body) {
      setDockError("Write something before sending.");
      return;
    }
    setDockError(null);
    sending.current = true;
    try {
      await addComment.mutateAsync({ company_id: companyId, task_id: task.id, body });
      setDraft("");
    } catch (err) {
      setDockError(formatErrorMessage(err, "Could not send that."));
    } finally {
      sending.current = false;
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
    void send(e);
  }

  const toggleStep = (key: string) =>
    setOpenSteps((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  const togglePanel = (which: "files" | "pages") => setPanel((p) => (p === which ? null : which));
  const files = history?.changedFiles ?? [];
  const pagesRead = history?.pagesRead ?? [];
  const writeLabel = assignee ? `Write to ${assignee.name} about this task` : "Write a comment on this task";

  return (
    <div className="home task-page">
      <div className="home-body">
        <div className="col">
          <header>
            <p className="crumb">
              <Link to="/tasks">Tasks</Link> / {task.number}
            </p>
            <h1 className="say">{task.title}</h1>
            <p className="meta-row">
              <span className="who">
                {assignee ? <AgentFace name={assignee.name} ring={stateOf.ring} small /> : null}
                {assignee ? assignee.name : "Nobody yet"}
              </span>
              <span className={stateOf.tone === "you" ? "you-text" : undefined}>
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
              {project ? <span>{project.name}</span> : null}
              {cost ? <span>{cost.long}</span> : null}
            </p>
            {decided ? (
              <p className="task-note" role="status" data-testid="task-decided">
                {decided}
              </p>
            ) : null}
            {runNotice ? <InlineAlert tone="success" className="mt-3">{runNotice}</InlineAlert> : null}
            {saveError ? <InlineAlert className="mt-3">{saveError}</InlineAlert> : null}
          </header>

          {pending.length > 0 ? (
            <section aria-label="Waiting on you">
              <ul className="slips">
                {pending.map((approval, index) => {
                  const ask = approvalAsk(approval);
                  return (
                    <li key={approval.id}>
                      <div className="slip slip-tall">
                        <div className="slip-body">
                          <p className="slip-say">
                            <b>{nameOf(approval.agent_id)}</b> asks: {asSentence(approval.title)}
                          </p>
                          <p className="slip-meta">{ask.reason}</p>
                          {ask.command ? <pre className="cmd">{ask.command}</pre> : null}
                          {ask.moreBlocks > 0 ? (
                            <p className="slip-meta">and {ask.moreBlocks} more in the details</p>
                          ) : null}
                        </div>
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
                      </div>
                    </li>
                  );
                })}
              </ul>
            </section>
          ) : null}

          <section aria-labelledby="what-happened">
            <h2 className="label" id="what-happened">
              What happened
            </h2>
            <ol className="steps" data-wide={wide || undefined}>
              {steps.map((step) => (
                <StepRow
                  key={step.key}
                  step={step}
                  now={now}
                  open={openSteps.has(step.key)}
                  onToggle={() => toggleStep(step.key)}
                  base={memoryBase}
                />
              ))}
            </ol>
            {!runsQuery.isLoading && runs.length === 0 ? (
              <p className="home-note">No run has worked on this task yet.</p>
            ) : null}
            <div className="raw">
              {latestRun ? <Link to={`/runs/${latestRun.id}`}>Show the raw log</Link> : null}
              {files.length > 0 ? (
                <button
                  type="button"
                  aria-expanded={panel === "files"}
                  aria-controls="task-files"
                  onClick={() => togglePanel("files")}
                >
                  {files.length} {files.length === 1 ? "file" : "files"} changed
                </button>
              ) : null}
              {pagesRead.length > 0 ? (
                <button
                  type="button"
                  aria-expanded={panel === "pages"}
                  aria-controls="task-pages"
                  onClick={() => togglePanel("pages")}
                >
                  {pagesRead.length} memory {pagesRead.length === 1 ? "page" : "pages"} read
                </button>
              ) : null}
              {hasHandoff ? <Link to={memoryPageHref(handoffPath, memoryBase)}>Handoff</Link> : null}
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
            {panel === "pages" ? (
              <ul className="raw-panel" id="task-pages">
                {pagesRead.map((page) => (
                  <li key={page.path}>
                    <Link to={memoryPageHref(page.path, memoryBase)}>{page.title}</Link>
                  </li>
                ))}
              </ul>
            ) : null}
          </section>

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
                projects={projects}
                parentCandidates={parentCandidates}
                assignee={assignee}
                runningNow={runAgentNow.isPending}
                onPatch={patch}
                onRunAssignee={handleRunAssignee}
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
                  loading={commentsQuery.isLoading}
                  listOnly
                />
              </Card>

              <TaskRunsCard runs={runs} agentsById={agentsById} loading={runsQuery.isLoading} />
            </div>
          </details>
        </div>
      </div>

      <div className="home-dock">
        <div className="col">
          {dockError ? (
            <p className="dock-note" role="alert">
              {dockError}
            </p>
          ) : assignee ? (
            <p className="dock-note">Sending this wakes {assignee.name}.</p>
          ) : null}
          <form className="write" onSubmit={(e) => void send(e)}>
            <label className="sr-only" htmlFor="task-write">
              {writeLabel}
            </label>
            <textarea
              id="task-write"
              rows={1}
              placeholder={writeLabel}
              autoComplete="off"
              value={draft}
              readOnly={addComment.isPending}
              aria-busy={addComment.isPending}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={onWriteKey}
            />
            <button
              type="submit"
              className="icon-btn"
              aria-label={assignee ? `Send to ${assignee.name}` : "Send the comment"}
              disabled={addComment.isPending}
            >
              <CornerDownLeft className="icon" aria-hidden="true" />
            </button>
          </form>
        </div>
      </div>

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

      <Sheet
        open={subtaskOpen}
        onOpenChange={setSubtaskOpen}
        title={`New subtask of #${task.number}`}
      >
        <TaskCreateForm
          companyId={companyId}
          agents={agents}
          projects={projects}
          tasks={allTasks}
          defaultParentTaskId={task.id}
          submitting={createTask.isPending}
          onSubmit={async (params) => {
            await createTask.mutateAsync(params);
            setSubtaskOpen(false);
          }}
          onCancel={() => setSubtaskOpen(false)}
        />
      </Sheet>
    </div>
  );
}
