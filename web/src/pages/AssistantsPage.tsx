import { SlashComposer } from "../components/slash/SlashComposer";
import { useSlashActions } from "../components/slash/useSlashActions";
import { InvocationText } from "../components/slash/SlashInvocationChip";
import {
  Archive,
  ArchiveRestore,
  ArrowLeft,
  ArrowUpRight,
  BookOpen,
  ChevronRight,
  MessageSquarePlus,
  Plus,
  Send,
  Settings,
  Square,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import {
  useAgents,
  useApprovals,
  useArchivedAgents,
  useAssistantThreads,
  useCancelRun,
  useCreateAssistantThread,
  useMarkInboxReadForTarget,
  useMarkRunSeen,
  useProjects,
  usePromoteAssistantThread,
  useRunLog,
  useRuns,
  useSendAssistantMessage,
  useTask,
  useTaskAttachments,
  useTaskComments,
  useTeams,
  useUpdateAssistantThread,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAssistants } from "../api/serverInfo";
import type {
  Agent,
  Approval,
  Attachment,
  ChatThreadSummary,
  CompanyId,
  Run,
  Task,
  TaskComment,
  TaskPriority,
} from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { ApproveSheet } from "../components/ApproveSheet";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { AttachmentGallery } from "../components/attachments/AttachmentGallery";
import { Sheet } from "../components/Sheet";
import { Button, InlineAlert, Input, Select, Textarea } from "../components/ui";
import { agoWords } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { formatMoneyE7 } from "../lib/money";
import { useNow } from "../lib/useNow";
import { describeRun, errorWords, latestStep, spanWords, stepText } from "../lib/whatHappened";

type StreamEntry =
  | { kind: "owner"; id: string; createdAt: number; comment: TaskComment }
  | { kind: "assistant"; id: string; createdAt: number; run: Run };

function suggestTaskTitle(text: string): string {
  const firstLine =
    text
      .split(/\r?\n/)
      .map((l) => l.trim().replace(/^#+\s*/, ""))
      .find((l) => l.length > 0) ?? "Follow up from chat";
  return firstLine.length > 80 ? `${firstLine.slice(0, 79)}…` : firstLine;
}

function isCoarsePointer(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(pointer: coarse)").matches
    : false;
}

function AssistantRunTurn({
  companyId,
  agent,
  run,
  attachments,
  now,
  onPromote,
}: {
  companyId: CompanyId;
  agent: Agent;
  run: Run;
  attachments: Attachment[];
  now: number;
  onPromote: (text: string) => void;
}) {
  const active = run.status === "queued" || run.status === "running";
  const logQuery = useRunLog(companyId, run.id);
  const markSeen = useMarkRunSeen();
  const markedRef = useRef(false);

  useEffect(() => {
    if (
      !markedRef.current &&
      (run.status === "failed" || run.status === "timed_out") &&
      run.seen_at == null
    ) {
      markedRef.current = true;
      markSeen.mutate({ company_id: companyId, run_id: run.id });
    }
  }, [companyId, markSeen, run.id, run.seen_at, run.status]);

  const entries = logQuery.data;
  const described = useMemo(
    () => describeRun(entries, {}, { live: active }),
    [active, entries],
  );
  const liveLine = useMemo(
    () => (active ? latestStep(entries) : null),
    [active, entries],
  );

  const duration =
    run.started_at != null && run.finished_at != null
      ? spanWords(run.started_at, run.finished_at)
      : null;
  const cost = run.cost_e7 != null ? formatMoneyE7(run.cost_e7) : null;
  const summaryBits = [`What ${agent.name} did`, duration, cost].filter(Boolean).join(" · ");
  const replyText = run.result_text?.trim() ?? "";

  return (
    <div className="assistants-turn" data-role="assistant">
      <div className="assistants-turn-meta">
        <span>
          <span className="assistants-turn-who">{agent.name}</span>{" "}
          {agoWords(run.finished_at ?? run.created_at, now)}
        </span>
        {replyText ? (
          <button
            type="button"
            className="btn-plain"
            onClick={() => onPromote(replyText)}
            aria-label="Turn into task"
          >
            Turn into task
          </button>
        ) : null}
      </div>

      {active ? (
        <div className="assistants-live-step" role="status" aria-live="polite">
          <span className="assistants-dot animate-pulse-dot" data-tone="water" aria-hidden="true" />
          <span>{liveLine ?? "Working"}</span>
        </div>
      ) : null}

      {replyText ? (
        <div className="assistants-turn-markdown">
          <SafeMarkdown content={replyText} />
        </div>
      ) : null}

      {attachments.length > 0 ? (
        <AttachmentGallery attachments={attachments} scope={{ companyId }} />
      ) : null}

      {run.status === "failed" || run.status === "timed_out" ? (
        <div
          className="assistants-failed-note"
          data-seen={run.seen_at != null ? "true" : undefined}
        >
          <strong>{run.status === "timed_out" ? "Timed out" : "Failed"}</strong>
          <span>{errorWords(run.error).lines.join(" ")}</span>
          <span>It will not be retried automatically. Send a message below to try again.</span>
        </div>
      ) : null}

      {run.status === "cancelled" ? (
        <div className="assistants-failed-note" data-seen="true">
          <strong>Stopped</strong>
          <span>Send a message below when you want to continue.</span>
        </div>
      ) : null}

      {!active && (described.steps.length > 0 || duration || cost) ? (
        <details className="assistants-did-fold">
          <summary>
            <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{summaryBits}</span>
          </summary>
          <div className="assistants-did-body">
            {described.steps.length > 0 ? (
              <ul className="assistants-did-steps">
                {described.steps.map((step, idx) => (
                  <li key={idx}>{stepText(step)}</li>
                ))}
              </ul>
            ) : (
              <span>No tool calls recorded.</span>
            )}
            <Link to={`/runs/${run.id}`} className="foot-link">
              Show the raw log <ArrowUpRight className="inline h-3.5 w-3.5" aria-hidden="true" />
            </Link>
          </div>
        </details>
      ) : null}
    </div>
  );
}

export function AssistantsPage() {
  const { agentId: paramAgentId, threadId: paramThreadId } = useParams<{
    agentId?: string;
    threadId?: string;
  }>();
  const navigate = useNavigate();
  const { activeCompanyId, connection } = useApi();
  const assistantsOn = hasAssistants(connection.server);
  const now = useNow(true);

  const agentsQuery = useAgents(activeCompanyId);
  const archivedAgentsQuery = useArchivedAgents(activeCompanyId);
  const teamsQuery = useTeams(activeCompanyId);
  const projectsQuery = useProjects(activeCompanyId);

  const activeAssistants = useMemo(
    () => (agentsQuery.data ?? []).filter((a) => a.independent),
    [agentsQuery.data],
  );
  const archivedAssistants = useMemo(
    () => (archivedAgentsQuery.data ?? []).filter((a) => a.independent),
    [archivedAgentsQuery.data],
  );
  const allAssistants = useMemo(() => {
    const seen = new Set(activeAssistants.map((a) => a.id));
    return [...activeAssistants, ...archivedAssistants.filter((a) => !seen.has(a.id))];
  }, [activeAssistants, archivedAssistants]);
  const teamAgents = useMemo(
    () => (agentsQuery.data ?? []).filter((a) => !a.independent),
    [agentsQuery.data],
  );

  const allThreadsQuery = useAssistantThreads(activeCompanyId, { include_archived: true });
  const allThreads = useMemo(() => allThreadsQuery.data ?? [], [allThreadsQuery.data]);

  // Resolve active assistant: URL param -> most recently active assistant -> first assistant.
  const selectedAgent = useMemo<Agent | null>(() => {
    if (paramAgentId) {
      return allAssistants.find((a) => a.id === paramAgentId) ?? null;
    }
    if (allThreads.length > 0) {
      const latest = allThreads.find((t) =>
        allAssistants.some((a) => a.id === t.agent_id),
      );
      if (latest) {
        return allAssistants.find((a) => a.id === latest.agent_id) ?? null;
      }
    }
    return activeAssistants[0] ?? archivedAssistants[0] ?? null;
  }, [activeAssistants, allAssistants, allThreads, archivedAssistants, paramAgentId]);

  const agentThreads = useMemo(() => {
    if (!selectedAgent) return [];
    return allThreads.filter((t) => t.agent_id === selectedAgent.id);
  }, [allThreads, selectedAgent]);

  const openThreads = useMemo(
    () => agentThreads.filter((t) => t.status !== "done" && t.status !== "cancelled"),
    [agentThreads],
  );
  const archivedThreads = useMemo(
    () => agentThreads.filter((t) => t.status === "done" || t.status === "cancelled"),
    [agentThreads],
  );

  const [composingFor, setComposingFor] = useState<string | null>(null);
  const composingNew = composingFor === selectedAgent?.id;
  const [mobileView, setMobileView] = useState<"rail" | "chat">(
    paramAgentId || paramThreadId ? "chat" : "rail",
  );

  const selectedThreadId = useMemo<string | null>(() => {
    if (composingNew) return null;
    if (paramThreadId) return paramThreadId;
    return openThreads[0]?.id ?? null;
  }, [composingNew, openThreads, paramThreadId]);

  useEffect(() => {
    if (paramThreadId) setComposingFor(null);
    if (paramAgentId || paramThreadId) setMobileView("chat");
  }, [paramAgentId, paramThreadId]);

  const slash = useSlashActions({ surface: "assistants", company_id: activeCompanyId ?? undefined,
    agent_id: selectedAgent?.id, task_id: selectedThreadId ?? undefined });
  const taskQuery = useTask(activeCompanyId, selectedThreadId);
  const commentsQuery = useTaskComments(activeCompanyId, selectedThreadId);
  const attachmentsQuery = useTaskAttachments(activeCompanyId, selectedThreadId);
  const threadAttachments = useMemo(
    () => attachmentsQuery.data ?? [],
    [attachmentsQuery.data],
  );
  const unattachedThreadMedia = useMemo(
    () => threadAttachments.filter((a) => !a.run_id && !a.comment_id),
    [threadAttachments],
  );
  const runsQuery = useRuns(
    activeCompanyId,
    selectedThreadId ? { task_id: selectedThreadId, limit: 100 } : undefined,
  );
  const approvalsQuery = useApprovals(activeCompanyId, "pending");

  useMarkInboxReadForTarget(activeCompanyId, {
    task_id: selectedThreadId ?? undefined,
  });

  const createThread = useCreateAssistantThread();
  const sendMessage = useSendAssistantMessage();
  const updateThread = useUpdateAssistantThread();
  const promoteToTask = usePromoteAssistantThread();
  const cancelRun = useCancelRun();

  // Workspace search can change the recipient without unmounting the composer.
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftKey = selectedThreadId ?? "new:" + selectedAgent?.id;
  const draft = drafts[draftKey] ?? "";
  function setDraft(value: string) {
    setDrafts((previous) => ({ ...previous, [draftKey]: value }));
  }
  const [sendError, setSendError] = useState<string | null>(null);
  const sendingRef = useRef(false);

  // Inline title rename state
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");

  // Stop / archive / approve / promote sheets
  const [confirmStopRun, setConfirmStopRun] = useState<Run | null>(null);
  const [confirmArchive, setConfirmArchive] = useState(false);
  const [approving, setApproving] = useState<Approval | null>(null);
  const [promoteSource, setPromoteSource] = useState<string | null>(null);
  const [promoteTitle, setPromoteTitle] = useState("");
  const [promoteDescription, setPromoteDescription] = useState("");
  const [promoteAssignee, setPromoteAssignee] = useState("");
  const [promoteProject, setPromoteProject] = useState("");
  const [promotePriority, setPromotePriority] = useState<TaskPriority>("medium");
  const [promoteError, setPromoteError] = useState<string | null>(null);
  const [promotedTask, setPromotedTask] = useState<Task | null>(null);

  const activeThread = taskQuery.data ?? null;
  const threadRuns = useMemo(
    () => (selectedThreadId ? (runsQuery.data ?? []) : []),
    [runsQuery.data, selectedThreadId],
  );
  const runningRun = useMemo(
    () => threadRuns.find((r) => r.status === "queued" || r.status === "running") ?? null,
    [threadRuns],
  );
  const threadApprovals = useMemo(
    () =>
      selectedThreadId
        ? (approvalsQuery.data ?? []).filter((a) => a.task_id === selectedThreadId)
        : [],
    [approvalsQuery.data, selectedThreadId],
  );

  const streamEntries = useMemo<StreamEntry[]>(() => {
    if (!selectedThreadId) return [];
    const items: StreamEntry[] = [];
    for (const comment of commentsQuery.data ?? []) {
      if (comment.author === "user") {
        items.push({
          kind: "owner",
          id: `c-${comment.id}`,
          createdAt: comment.created_at,
          comment,
        });
      }
    }
    for (const run of threadRuns) {
      items.push({
        kind: "assistant",
        id: `r-${run.id}`,
        createdAt: run.started_at ?? run.created_at,
        run,
      });
    }
    items.sort((a, b) => {
      if (a.createdAt !== b.createdAt) return a.createdAt - b.createdAt;
      if (a.kind === b.kind) return a.id.localeCompare(b.id);
      return a.kind === "owner" ? -1 : 1;
    });
    return items;
  }, [commentsQuery.data, selectedThreadId, threadRuns]);

  const statusByAgentId = useMemo(() => {
    const map = new Map<
      string,
      { ring: "working" | "you" | null; text: string; needsYou: boolean }
    >();
    for (const agent of allAssistants) {
      const threads = allThreads.filter((t) => t.agent_id === agent.id);
      const running = threads.some((t) => t.has_running_run);
      const needs = threads.some((t) => t.pending_approvals > 0 || t.unseen_failed);
      if (agent.archived_at) {
        map.set(agent.id, { ring: null, text: "Archived", needsYou: false });
      } else if (needs) {
        map.set(agent.id, { ring: "you", text: "Waiting on you", needsYou: true });
      } else if (running) {
        map.set(agent.id, { ring: "working", text: "Working", needsYou: false });
      } else if (agent.hold_reason) {
        map.set(agent.id, { ring: "you", text: agent.hold_reason, needsYou: true });
      } else if (agent.status === "paused") {
        map.set(agent.id, { ring: null, text: "Paused", needsYou: false });
      } else {
        map.set(agent.id, { ring: null, text: "Idle", needsYou: false });
      }
    }
    return map;
  }, [allAssistants, allThreads]);

  if (!assistantsOn) {
    return (
      <div className="assistants-empty">
        <h1 className="page-title">Assistants</h1>
        <p className="text-secondary">
          This computer is running an older version of zerohead. Update zerohead to chat with
          personal assistants.
        </p>
      </div>
    );
  }

  if (!activeCompanyId) return null;

  if (agentsQuery.isSuccess && allAssistants.length === 0) {
    return (
      <div className="assistants-empty">
        <h1 className="page-title">Assistants</h1>
        <p className="text-secondary">
          No assistants yet. Create an independent agent to chat with it directly in 1-on-1
          conversations.
        </p>
        <div>
          <Link
            to="/agents"
            state={{ openNewAgent: true }}
            className="btn-main inline-flex items-center gap-1.5"
          >
            <Plus className="h-4 w-4" aria-hidden="true" />
            New assistant
          </Link>
        </div>
      </div>
    );
  }

  const isArchivedAgent = Boolean(selectedAgent?.archived_at);
  const isArchivedThread =
    activeThread != null &&
    (activeThread.status === "done" || activeThread.status === "cancelled");
  const selectedStatus = selectedAgent ? statusByAgentId.get(selectedAgent.id) : undefined;

  async function handleSend(input = draft) {
    if (!activeCompanyId || !selectedAgent) return;
    const body = input.trim();
    if (!body || sendingRef.current || isArchivedAgent || isArchivedThread) return;
    sendingRef.current = true;
    setSendError(null);
    try {
      if (await slash.resolve(body)) {
        setDraft("");
        return;
      }
      if (!selectedThreadId) {
        const res = await createThread.mutateAsync({
          company_id: activeCompanyId,
          agent_id: selectedAgent.id,
          message: body,
        });
        setDraft("");
        setComposingFor(null);
        void navigate(`/assistants/${selectedAgent.id}/${res.thread.id}`);
      } else {
        await sendMessage.mutateAsync({
          company_id: activeCompanyId,
          thread_id: selectedThreadId,
          body,
        });
        setDraft("");
      }
    } catch (err) {
      setSendError(formatErrorMessage(err, "Could not send message."));
    } finally {
      sendingRef.current = false;
    }
  }

  function handleComposerKeyDown(e: React.KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key !== "Enter") return;
    if (e.shiftKey || e.nativeEvent.isComposing || e.keyCode === 229 || isCoarsePointer()) {
      return;
    }
    e.preventDefault();
    void handleSend();
  }

  async function saveTitle() {
    if (!activeCompanyId || !activeThread) {
      setEditingTitle(false);
      return;
    }
    const next = titleDraft.trim();
    setEditingTitle(false);
    if (!next || next === activeThread.title) return;
    try {
      await updateThread.mutateAsync({
        company_id: activeCompanyId,
        thread_id: activeThread.id,
        title: next,
      });
    } catch (err) {
      setSendError(formatErrorMessage(err, "Could not rename chat."));
    }
  }

  async function toggleArchiveThread(archive: boolean) {
    if (!activeCompanyId || !activeThread) return;
    try {
      await updateThread.mutateAsync({
        company_id: activeCompanyId,
        thread_id: activeThread.id,
        archived: archive,
      });
    } catch (err) {
      setSendError(formatErrorMessage(err, "Could not update chat."));
    }
  }

  function openPromote(text: string) {
    setPromoteSource(text);
    setPromoteTitle(suggestTaskTitle(text));
    setPromoteDescription(text);
    setPromoteAssignee("");
    setPromoteProject("");
    setPromotePriority("medium");
    setPromoteError(null);
  }

  async function submitPromote(e: React.FormEvent) {
    e.preventDefault();
    if (!activeCompanyId || !selectedThreadId) return;
    const title = promoteTitle.trim();
    if (!title) {
      setPromoteError("Title is required.");
      return;
    }
    setPromoteError(null);
    const isTeam = promoteAssignee.startsWith("team:");
    const isAgent = promoteAssignee.startsWith("agent:");
    try {
      const res = await promoteToTask.mutateAsync({
        company_id: activeCompanyId,
        thread_id: selectedThreadId,
        title,
        description: promoteDescription.trim() || undefined,
        assignee_agent_id: isAgent ? promoteAssignee.slice("agent:".length) : undefined,
        assignee_team_id: isTeam ? promoteAssignee.slice("team:".length) : undefined,
        project_id: promoteProject || undefined,
        priority: promotePriority,
      });
      setPromotedTask(res.task);
      setPromoteSource(null);
    } catch (err) {
      setPromoteError(formatErrorMessage(err, "Could not create task."));
    }
  }

  function threadDotTone(thread: ChatThreadSummary): "water" | "light" | null {
    if (thread.pending_approvals > 0 || thread.unseen_failed) return "light";
    if (thread.has_running_run) return "water";
    return null;
  }

  const composerHoldMessage = (() => {
    if (!selectedAgent) return null;
    if (isArchivedAgent) {
      return `${selectedAgent.name} is archived. Restore ${selectedAgent.name} to continue chatting.`;
    }
    if (isArchivedThread) {
      return "This chat is archived. Reopen it to continue chatting.";
    }
    if (selectedAgent.status === "paused") {
      return `${selectedAgent.name} is paused. Sending saves your message; resume ${selectedAgent.name} in Settings to reply.`;
    }
    if (selectedAgent.hold_reason) {
      return selectedAgent.hold_reason;
    }
    return null;
  })();

  return (
    <div className="assistants-shell" data-mobile-view={mobileView}>
      <aside className="assistants-rail" aria-label="Assistants and chats">
        <div className="assistants-rail-head">
          <p className="assistants-rail-label">Assistants</p>
          <Link
            to="/agents"
            state={{ openNewAgent: true }}
            className="side-add"
            aria-label="New assistant"
            title="New assistant"
          >
            <Plus className="h-4 w-4" aria-hidden="true" />
          </Link>
        </div>

        <ul className="assistants-list" aria-label="Choose an assistant">
          {allAssistants.map((agent) => {
            const st = statusByAgentId.get(agent.id);
            const active = selectedAgent?.id === agent.id;
            return (
              <li key={agent.id}>
                <Link
                  to={`/assistants/${agent.id}`}
                  className="assistants-agent-btn"
                  data-active={active ? "true" : undefined}
                  onClick={() => {
                    setComposingFor(null);
                    setMobileView("chat");
                  }}
                >
                  <AgentFace name={agent.name} ring={st?.ring ?? null} />
                  <span className="assistants-agent-meta">
                    <span className="assistants-agent-name">{agent.name}</span>
                    <span className="assistants-agent-role">
                      {agent.archived_at ? "Archived" : agent.title}
                    </span>
                  </span>
                </Link>
              </li>
            );
          })}
        </ul>

        {selectedAgent ? (
          <div className="assistants-threads-section">
            <div className="assistants-rail-head">
              <p className="assistants-rail-label">Chats</p>
              <button
                type="button"
                className="btn-plain inline-flex items-center gap-1"
                disabled={isArchivedAgent}
                onClick={() => {
                  setComposingFor(selectedAgent.id);
                  setMobileView("chat");
                  void navigate(`/assistants/${selectedAgent.id}`);
                }}
              >
                <MessageSquarePlus className="h-3.5 w-3.5" aria-hidden="true" />
                New chat
              </button>
            </div>

            {openThreads.length === 0 ? (
              <p className="side-empty">No open chats yet.</p>
            ) : (
              <ul className="assistants-threads-list">
                {openThreads.map((thread) => {
                  const tone = threadDotTone(thread);
                  const active = selectedThreadId === thread.id && !composingNew;
                  return (
                    <li key={thread.id}>
                      <Link
                        to={`/assistants/${selectedAgent.id}/${thread.id}`}
                        className="assistants-thread-link"
                        data-active={active ? "true" : undefined}
                        onClick={() => {
                          setComposingFor(null);
                          setMobileView("chat");
                        }}
                      >
                        <span className="assistants-thread-top">
                          <span className="flex min-w-0 items-center gap-1.5">
                            {tone ? (
                              <span
                                className="assistants-dot"
                                data-tone={tone}
                                aria-hidden="true"
                              />
                            ) : null}
                            <span className="assistants-thread-title">{thread.title}</span>
                          </span>
                          <span className="assistants-thread-time">
                            {agoWords(thread.last_message_at, now)}
                          </span>
                        </span>
                        {thread.last_preview ? (
                          <span className="assistants-thread-preview">{thread.last_preview}</span>
                        ) : null}
                      </Link>
                    </li>
                  );
                })}
              </ul>
            )}

            {archivedThreads.length > 0 ? (
              <details className="assistants-archived-fold">
                <summary>Archived ({archivedThreads.length})</summary>
                <ul className="assistants-threads-list">
                  {archivedThreads.map((thread) => {
                    const active = selectedThreadId === thread.id && !composingNew;
                    return (
                      <li key={thread.id}>
                        <Link
                          to={`/assistants/${selectedAgent.id}/${thread.id}`}
                          className="assistants-thread-link"
                          data-active={active ? "true" : undefined}
                          onClick={() => {
                            setComposingFor(null);
                            setMobileView("chat");
                          }}
                        >
                          <span className="assistants-thread-top">
                            <span className="assistants-thread-title">{thread.title}</span>
                            <span className="assistants-thread-time">
                              {agoWords(thread.last_message_at, now)}
                            </span>
                          </span>
                        </Link>
                      </li>
                    );
                  })}
                </ul>
              </details>
            ) : null}
          </div>
        ) : null}
      </aside>

      <section className="assistants-main" aria-label="Conversation">
        {selectedAgent ? (
          <>
            <header className="assistants-head">
              <div className="assistants-head-left">
                <button
                  type="button"
                  className="btn-plain assistants-mobile-back"
                  onClick={() => setMobileView("rail")}
                  aria-label="Back to assistants"
                >
                  <ArrowLeft className="h-4 w-4" aria-hidden="true" />
                </button>
                <AgentFace name={selectedAgent.name} ring={selectedStatus?.ring ?? null} />
                <div className="assistants-head-info">
                  {activeThread && editingTitle ? (
                    <input
                      type="text"
                      className="assistants-head-title-input"
                      value={titleDraft}
                      autoFocus
                      aria-label="Chat title"
                      onChange={(e) => setTitleDraft(e.target.value)}
                      onBlur={() => void saveTitle()}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          void saveTitle();
                        } else if (e.key === "Escape") {
                          setEditingTitle(false);
                        }
                      }}
                    />
                  ) : activeThread ? (
                    <button
                      type="button"
                      className="assistants-head-title-btn"
                      title="Rename chat"
                      onClick={() => {
                        setTitleDraft(activeThread.title);
                        setEditingTitle(true);
                      }}
                    >
                      {activeThread.title}
                    </button>
                  ) : (
                    <h1 className="assistants-head-title-btn">
                      New chat with {selectedAgent.name}
                    </h1>
                  )}
                  <div
                    className="assistants-head-state"
                    data-you={selectedStatus?.needsYou ? "true" : undefined}
                  >
                    <span>{selectedAgent.name}</span>
                    <span aria-hidden="true">·</span>
                    <span>
                      {isArchivedAgent
                        ? "Archived"
                        : selectedStatus?.text ?? "Idle"}
                    </span>
                  </div>
                </div>
              </div>

              <div className="assistants-head-links">
                <Link
                  to={`/agents/${selectedAgent.id}/memory`}
                  className="btn-plain inline-flex items-center gap-1"
                >
                  <BookOpen className="h-3.5 w-3.5" aria-hidden="true" />
                  Memory
                </Link>
                <Link
                  to={`/agents/${selectedAgent.id}`}
                  className="btn-plain inline-flex items-center gap-1"
                >
                  <Settings className="h-3.5 w-3.5" aria-hidden="true" />
                  Settings
                </Link>
                {activeThread ? (
                  isArchivedThread ? (
                    <button
                      type="button"
                      className="btn-plain inline-flex items-center gap-1"
                      onClick={() => void toggleArchiveThread(false)}
                    >
                      <ArchiveRestore className="h-3.5 w-3.5" aria-hidden="true" />
                      Reopen
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn-plain inline-flex items-center gap-1"
                      onClick={() => {
                        if (runningRun) {
                          setConfirmArchive(true);
                        } else {
                          void toggleArchiveThread(true);
                        }
                      }}
                    >
                      <Archive className="h-3.5 w-3.5" aria-hidden="true" />
                      Archive
                    </button>
                  )
                ) : null}
              </div>
            </header>

            <div className="assistants-stream">
              <div className="assistants-stream-inner">
                {promotedTask ? (
                  <div className="assistants-promoted-banner" role="status">
                    <span>
                      Created{" "}
                      <Link to={`/tasks/${promotedTask.id}`} className="underline">
                        task #{promotedTask.number}: {promotedTask.title}
                      </Link>
                    </span>
                    <button
                      type="button"
                      className="btn-plain"
                      onClick={() => setPromotedTask(null)}
                    >
                      Dismiss
                    </button>
                  </div>
                ) : null}

                {!selectedThreadId ? (
                  <div className="assistants-empty">
                    <p className="text-secondary">
                      Start a conversation with {selectedAgent.name}. {selectedAgent.name} keeps
                      its own private memory across chats.
                    </p>
                  </div>
                ) : streamEntries.length === 0 ? (
                  <p className="text-secondary">No messages yet.</p>
                ) : (
                  streamEntries.map((entry) =>
                    entry.kind === "owner" ? (
                      <div key={entry.id} className="assistants-turn" data-role="owner">
                        <div className="assistants-turn-meta">
                          <span>
                            <span className="assistants-turn-who">You</span>{" "}
                            {agoWords(entry.createdAt, now)}
                          </span>
                          <button
                            type="button"
                            className="btn-plain"
                            onClick={() => openPromote(entry.comment.body)}
                            aria-label="Turn into task"
                          >
                            Turn into task
                          </button>
                        </div>
                        <div className="assistants-turn-body"><InvocationText invocation={entry.comment.invocation} text={entry.comment.body} /></div>
                        <AttachmentGallery
                          attachments={threadAttachments.filter(
                            (a) => a.comment_id === entry.comment.id,
                          )}
                          scope={{ companyId: activeCompanyId }}
                        />
                      </div>
                    ) : (
                      <AssistantRunTurn
                        key={entry.id}
                        companyId={activeCompanyId}
                        agent={selectedAgent}
                        run={entry.run}
                        attachments={threadAttachments.filter(
                          (a) => a.run_id === entry.run.id && !a.comment_id,
                        )}
                        now={now}
                        onPromote={openPromote}
                      />
                    ),
                  )
                )}

                {selectedThreadId && unattachedThreadMedia.length > 0 ? (
                  <AttachmentGallery
                    attachments={unattachedThreadMedia}
                    scope={{ companyId: activeCompanyId }}
                  />
                ) : null}

                {threadApprovals.map((approval) => (
                  <div key={approval.id} className="assistants-approval-card">
                    <p className="assistants-approval-title">
                      Waiting for approval: {approval.title}
                    </p>
                    {approval.details ? (
                      <div className="assistants-turn-markdown">
                        <SafeMarkdown content={approval.details} />
                      </div>
                    ) : null}
                    <div className="assistants-approval-actions">
                      <Button size="sm" onClick={() => setApproving(approval)}>
                        Approve
                      </Button>
                      <Link
                        to={`/approvals/${approval.id}`}
                        className="btn-outline inline-flex items-center"
                      >
                        Look first
                      </Link>
                    </div>
                  </div>
                ))}
              </div>
            </div>

            <div className="assistants-composer-dock">
              <div className="assistants-composer-inner">
                {sendError ? <InlineAlert tone="error">{sendError}</InlineAlert> : null}
                <div
                  className="assistants-composer-note"
                  data-you={composerHoldMessage ? "true" : undefined}
                >
                  <span>
                    {composerHoldMessage
                      ? composerHoldMessage
                      : runningRun
                        ? `${selectedAgent.name} is replying. Sending queues a follow-up.`
                        : `Sending this wakes ${selectedAgent.name}.`}
                  </span>
                  {runningRun ? (
                    <button
                      type="button"
                      className="btn-outline inline-flex items-center gap-1"
                      onClick={() => setConfirmStopRun(runningRun)}
                    >
                      <Square className="h-3 w-3" aria-hidden="true" />
                      Stop
                    </button>
                  ) : null}
                </div>

                {slash.feedback}
                <div className="assistants-composer-row">
                  <SlashComposer
                    context={{ surface: "assistants", agent_id: selectedAgent.id, company_id: activeCompanyId }}
                    agent={selectedAgent}
                    onRun={text => void handleSend(text)}
                    className="assistants-composer-input"
                    rows={1}
                    placeholder={
                      isArchivedAgent
                        ? `${selectedAgent.name} is archived.`
                        : isArchivedThread
                          ? "Reopen this chat to send a message."
                          : `Message ${selectedAgent.name}…`
                    }
                    aria-label={`Message ${selectedAgent.name}`}
                    disabled={isArchivedAgent || isArchivedThread}
                    value={draft}
                    onValueChange={setDraft}
                    onKeyDown={handleComposerKeyDown}
                  />
                  <Button
                    size="sm"
                    disabled={
                      isArchivedAgent ||
                      isArchivedThread ||
                      !draft.trim() ||
                      createThread.isPending ||
                      sendMessage.isPending
                    }
                    onClick={() => void handleSend()}
                    aria-label="Send message"
                  >
                    <Send className="h-3.5 w-3.5" aria-hidden="true" />
                    Send
                  </Button>
                </div>
              </div>
            </div>
          </>
        ) : null}
      </section>

      {approving && selectedAgent ? (
        <ApproveSheet
          companyId={activeCompanyId}
          approval={approving}
          agentName={selectedAgent.name}
          task={activeThread ?? undefined}
          now={now}
          onClose={() => setApproving(null)}
          onDecided={() => setApproving(null)}
        />
      ) : null}

      <ConfirmSheet
        open={confirmStopRun != null}
        title="Stop this reply?"
        body={`${selectedAgent?.name ?? "The assistant"} will stop working on this turn.`}
        action="Stop reply"
        onClose={() => setConfirmStopRun(null)}
        onConfirm={async () => {
          if (!activeCompanyId || !confirmStopRun) return;
          await cancelRun.mutateAsync({
            company_id: activeCompanyId,
            run_id: confirmStopRun.id,
          });
          setConfirmStopRun(null);
        }}
      />

      <ConfirmSheet
        open={confirmArchive}
        title="Archive this chat?"
        body={`${selectedAgent?.name ?? "The assistant"} is currently replying. Archiving keeps the history read-only until you reopen it.`}
        action="Archive chat"
        onClose={() => setConfirmArchive(false)}
        onConfirm={async () => {
          await toggleArchiveThread(true);
          setConfirmArchive(false);
        }}
      />

      <Sheet
        open={promoteSource != null}
        onOpenChange={(open) => {
          if (!open) setPromoteSource(null);
        }}
        title="Turn into task"
      >
        <form onSubmit={(e) => void submitPromote(e)} className="flex flex-col gap-3">
          {promoteError ? <InlineAlert tone="error">{promoteError}</InlineAlert> : null}
          <label className="flex flex-col gap-1 text-sm">
            <span>Title</span>
            <Input
              value={promoteTitle}
              onChange={(e) => setPromoteTitle(e.target.value)}
              required
            />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            <span>Description</span>
            <Textarea
              rows={4}
              value={promoteDescription}
              onChange={(e) => setPromoteDescription(e.target.value)}
            />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            <span>Assignee</span>
            <Select
              value={promoteAssignee}
              onChange={(e) => setPromoteAssignee(e.target.value)}
            >
              <option value="">Unassigned</option>
              {(teamsQuery.data ?? []).map((team) => (
                <option key={`team:${team.id}`} value={`team:${team.id}`}>
                  Team: {team.name}
                </option>
              ))}
              {teamAgents.map((agent) => (
                <option key={`agent:${agent.id}`} value={`agent:${agent.id}`}>
                  {agent.name} ({agent.title})
                </option>
              ))}
              {activeAssistants.map((agent) => (
                <option key={`agent:${agent.id}`} value={`agent:${agent.id}`}>
                  {agent.name} (Assistant)
                </option>
              ))}
            </Select>
          </label>
          <label className="flex flex-col gap-1 text-sm">
            <span>Project</span>
            <Select
              value={promoteProject}
              onChange={(e) => setPromoteProject(e.target.value)}
            >
              <option value="">No project</option>
              {(projectsQuery.data ?? []).map((project) => (
                <option key={project.id} value={project.id}>
                  {project.name}
                </option>
              ))}
            </Select>
          </label>
          <label className="flex flex-col gap-1 text-sm">
            <span>Priority</span>
            <Select
              value={promotePriority}
              onChange={(e) => setPromotePriority(e.target.value as TaskPriority)}
            >
              <option value="low">Low</option>
              <option value="medium">Medium</option>
              <option value="high">High</option>
              <option value="urgent">Urgent</option>
            </Select>
          </label>
          <div className="flex justify-end gap-2 pt-2">
            <Button
              type="button"
              variant="secondary"
              onClick={() => setPromoteSource(null)}
            >
              Cancel
            </Button>
            <Button type="submit" disabled={promoteToTask.isPending}>
              Create task
            </Button>
          </div>
        </form>
      </Sheet>
    </div>
  );
}
