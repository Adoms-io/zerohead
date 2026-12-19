import type { InfiniteData, QueryClient } from "@tanstack/react-query";
import type {
  AdapterKind,
  Agent,
  AgentId,
  Approval,
  Attachment,
  AttachmentId,
  BudgetsListResult,
  Company,
  CompanyId,
  Connector,
  EventFrame,
  MemoryChange,
  MemoryChangesResult,
  MemoryPageInfo,
  MemoryProposal,
  Project,
  Run,
  RunId,
  RunLogEntry,
  Task,
  TaskComment,
  TaskId,
  TaskStatus,
  Routine,
  StandaloneChatGetResult,
  StandaloneChatId,
  StandaloneChatMessage,
  StandaloneChatMessageId,
  StandaloneChatSummary,
  Team,
  Trigger,
} from "./types";

export interface RunsFilter {
  agent_id?: AgentId;
  task_id?: TaskId;
  /** Only failed runs the owner has not opened (`seen_at` unset). */
  unseen_failed?: boolean;
  limit?: number;
}

/** Whether `run` belongs in a list loaded with `filter`. */
function runFitsFilter(run: Run, filter: RunsFilter): boolean {
  if (filter.agent_id && filter.agent_id !== run.agent_id) return false;
  if (filter.task_id && filter.task_id !== run.task_id) return false;
  if (filter.unseen_failed && !(run.status === "failed" && run.seen_at == null)) return false;
  return true;
}

export const queryKeys = {
  health: () => ["health"] as const,
  connectStatus: () => ["connect-status"] as const,
  devices: () => ["devices"] as const,
  companies: () => ["companies"] as const,
  company: (companyId: CompanyId) => ["company", companyId] as const,
  companySettings: (companyId: CompanyId) => ["company-settings", companyId] as const,
  projects: (companyId: CompanyId) => ["projects", companyId] as const,
  agents: (companyId: CompanyId) => ["agents", companyId] as const,
  /** The archive: archived agents that are not deleted yet (API level 9). */
  archivedAgents: (companyId: CompanyId) => ["agents-archived", companyId] as const,
  deletedAgents: (companyId: CompanyId) => ["agents-deleted", companyId] as const,
  agent: (companyId: CompanyId, agentId: AgentId) =>
    ["agent", companyId, agentId] as const,
  tasksAll: (companyId: CompanyId) => ["tasks", companyId] as const,
  tasks: (
    companyId: CompanyId,
    filter?: {
      status?: TaskStatus;
      assignee_agent_id?: AgentId;
      project_id?: string;
    },
  ) => ["tasks", companyId, filter ?? {}] as const,
  task: (companyId: CompanyId, taskId: TaskId) =>
    ["task", companyId, taskId] as const,
  taskComments: (companyId: CompanyId, taskId: TaskId) =>
    ["task-comments", companyId, taskId] as const,
  worktreeDiff: (companyId: CompanyId, taskId: TaskId) =>
    ["worktree-diff", companyId, taskId] as const,
  assistantThreadsAll: (companyId: CompanyId) => ["assistant-threads", companyId] as const,
  assistantThreads: (
    companyId: CompanyId,
    filter?: { agent_id?: AgentId; include_archived?: boolean },
  ) => ["assistant-threads", companyId, filter ?? {}] as const,
  runsAll: (companyId: CompanyId) => ["runs", companyId] as const,
  runs: (companyId: CompanyId, filter?: RunsFilter) =>
    ["runs", companyId, filter ?? {}] as const,
  run: (companyId: CompanyId, runId: RunId) => ["run", companyId, runId] as const,
  runLog: (companyId: CompanyId, runId: RunId) =>
    ["run-log", companyId, runId] as const,
  activityAll: (companyId: CompanyId) => ["activity", companyId] as const,
  activity: (companyId: CompanyId, limit?: number) =>
    ["activity", companyId, limit ?? 50] as const,
  // Memory keys carry whose memory they are: "company", or an agent's id (`plan/14`).
  memoryPagesAll: (companyId: CompanyId, agentId?: AgentId | null) =>
    ["memory-pages", companyId, agentId ?? "company"] as const,
  memoryPages: (companyId: CompanyId, folder?: string, agentId?: AgentId | null) =>
    ["memory-pages", companyId, agentId ?? "company", folder ?? "all"] as const,
  memoryPageAll: (companyId: CompanyId, agentId?: AgentId | null) =>
    ["memory-page", companyId, agentId ?? "company"] as const,
  memoryPage: (companyId: CompanyId, path: string, agentId?: AgentId | null) =>
    ["memory-page", companyId, agentId ?? "company", path] as const,
  memorySearchAll: (companyId: CompanyId, agentId?: AgentId | null) =>
    ["memory-search", companyId, agentId ?? "company"] as const,
  memorySearch: (companyId: CompanyId, query: string, agentId?: AgentId | null) =>
    ["memory-search", companyId, agentId ?? "company", query] as const,
  memoryChangesAll: (companyId: CompanyId, agentId?: AgentId | null) =>
    ["memory-changes", companyId, agentId ?? "company"] as const,
  memoryChanges: (
    companyId: CompanyId,
    limit?: number,
    path?: string | null,
    agentId?: AgentId | null,
  ) => ["memory-changes", companyId, agentId ?? "company", limit ?? 50, path ?? null] as const,
  memoryChangeDiff: (companyId: CompanyId, changeId: string, agentId?: AgentId | null) =>
    ["memory-change-diff", companyId, agentId ?? "company", changeId] as const,
  memoryProposals: (companyId: CompanyId, agentId?: AgentId | null) =>
    ["memory-proposals", companyId, agentId ?? "company"] as const,
  approvalsAll: (companyId: CompanyId) => ["approvals", companyId] as const,
  /** `status` is "pending" or "all" (every status, newest first). */
  approvals: (companyId: CompanyId, status: "pending" | "all") =>
    ["approvals", companyId, status] as const,
  approval: (companyId: CompanyId, approvalId: string) =>
    ["approval", companyId, approvalId] as const,
  budgets: (companyId: CompanyId) => ["budgets", companyId] as const,
  budgetIncidents: (companyId: CompanyId) =>
    ["budget-incidents", companyId] as const,
  costsAll: (companyId: CompanyId) => ["costs", companyId] as const,
  /** Under `costsAll`, so a usage report or a finished run refreshes it. */
  taskCosts: (companyId: CompanyId) => ["costs", companyId, "by-task"] as const,
  costs: (
    companyId: CompanyId,
    from: number,
    to: number,
    groupBy: "agent" | "day",
  ) => ["costs", companyId, from, to, groupBy] as const,
  usageWindows: () => ["usage-windows"] as const,
  fallbackCooldowns: () => ["fallback-cooldowns"] as const,
  harnesses: () => ["harnesses"] as const,
  harnessModelsAll: () => ["harness-models"] as const,
  harnessModels: (harness?: AdapterKind) => ["harness-models", harness ?? "all"] as const,
  openRouterModels: () => ["openrouter-models"] as const,
  updateStatus: () => ["update-status"] as const,
  composioStatus: () => ["composio-status"] as const,
  composioCli: () => ["composio-cli"] as const,
  composioToolkits: (search?: string) => ["composio-toolkits", search ?? ""] as const,
  composioAccountsAll: (companyId: CompanyId) => ["composio-accounts", companyId] as const,
  composioAccounts: (companyId: CompanyId, refresh = false) =>
    ["composio-accounts", companyId, refresh] as const,
  composioToolkitTools: (companyId: CompanyId, connectorId: string, search?: string) =>
    ["composio-toolkit-tools", companyId, connectorId, search ?? ""] as const,
  harnessWaiting: (companyId: CompanyId) => ["harness-waiting", companyId] as const,
  openRouterStatus: () => ["openrouter-status"] as const,
  chatBridgeStatus: () => ["chat-bridge-status"] as const,
  standaloneChatsAll: () => ["standalone-chats"] as const,
  standaloneChats: (includeArchived = false) =>
    ["standalone-chats", includeArchived] as const,
  standaloneChat: (chatId: StandaloneChatId) =>
    ["standalone-chat", chatId] as const,
  openRouterWaiting: (companyId: CompanyId) => ["openrouter-waiting", companyId] as const,
  /** Every trigger of a company (API level 12); each list is filtered in the app. */
  triggers: (companyId: CompanyId) => ["triggers", companyId] as const,
  routines: (companyId: CompanyId) => ["routines", companyId] as const,
  teams: (companyId: CompanyId) => ["teams", companyId] as const,
  inbox: (companyId: CompanyId) => ["inbox", companyId] as const,
  triggerEventsAll: (companyId: CompanyId) => ["trigger-events", companyId] as const,
  triggerEvents: (companyId: CompanyId, triggerId: string | null) =>
    ["trigger-events", companyId, triggerId ?? "all"] as const,
  triggerTypes: (companyId: CompanyId, connectorId: string) =>
    ["trigger-types", companyId, connectorId] as const,
  connectorPresets: () => ["connector-presets"] as const,
  connectors: (companyId: CompanyId) => ["connectors", companyId] as const,
  connectorGrantsAll: (companyId: CompanyId) =>
    ["connector-grants", companyId] as const,
  connectorGrants: (
    companyId: CompanyId,
    filter?: { connector_id?: string; agent_id?: string },
  ) => ["connector-grants", companyId, filter ?? {}] as const,
  connectorCallsAll: (companyId: CompanyId) =>
    ["connector-calls", companyId] as const,
  connectorCalls: (
    companyId: CompanyId,
    filter?: { connector_id?: string; agent_id?: string },
  ) => ["connector-calls", companyId, filter ?? {}] as const,
  personalSkills: ["personal-skills"] as const,
  harnessCommands: ["harness-commands"] as const,
  slashCatalog: ["slash-catalog"] as const,
  skillsAll: (companyId: CompanyId) => ["skills", companyId] as const,
  skills: (
    companyId: CompanyId,
    filter?: { agent_id?: string | null; team_id?: string | null; include_external?: boolean },
  ) => ["skills", companyId, filter ?? {}] as const,
  skillDetail: (companyId: CompanyId, path: string, agentId?: string | null) =>
    ["skill-detail", companyId, agentId ?? "company", path] as const,
  skillSources: (companyId: CompanyId) => ["skill-sources", companyId] as const,
  skillRunContext: (companyId: CompanyId, runId: string) =>
    ["skill-run-context", companyId, runId] as const,
  fsListDirsAll: () => ["fs-list-dirs"] as const,
  fsListDirs: (path: string | undefined, showHidden: boolean, query: string | undefined) =>
    ["fs-list-dirs", path ?? null, showHidden, query ?? ""] as const,
  mediaLibraryAll: () => ["media-library"] as const,
  mediaLibrary: (companyId: CompanyId) => ["media-library", companyId] as const,
  taskAttachments: (companyId: CompanyId, taskId: TaskId) =>
    ["task-attachments", companyId, taskId] as const,
  standaloneChatAttachments: (chatId: StandaloneChatId) =>
    ["standalone-chat-attachments", chatId] as const,
};

/**
 * Upserts an item into an already-loaded list cache.
 * Returns `undefined` when `list` has not been loaded yet so live events
 * never create partial list caches that suppress the initial fetch.
 */
function removeIfLoaded<T extends { id: string }>(list: T[] | undefined, id: string): T[] | undefined {
  if (!list) return undefined;
  return list.some((existing) => existing.id === id) ? list.filter((existing) => existing.id !== id) : list;
}

function upsertIfLoaded<T extends { id: string }>(
  list: T[] | undefined,
  item: T,
  prepend = false,
): T[] | undefined {
  if (!list) return undefined;
  const idx = list.findIndex((existing) => existing.id === item.id);
  if (idx !== -1) {
    const next = list.slice();
    next[idx] = item;
    return next;
  }
  return prepend ? [item, ...list] : [...list, item];
}

export const MAX_RETAINED_RUN_LOG_ENTRIES = 2_000;

export function mergeRunLogEntries(
  existing: RunLogEntry[] | undefined,
  incoming: RunLogEntry[],
): RunLogEntry[] {
  const bySeq = new Map<number, RunLogEntry>();
  if (existing && existing.length > 0) {
    for (const entry of existing) {
      bySeq.set(entry.seq, entry);
    }
  }
  for (const entry of incoming) {
    bySeq.set(entry.seq, entry);
  }
  const sorted = Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
  return sorted.length > MAX_RETAINED_RUN_LOG_ENTRIES
    ? sorted.slice(-MAX_RETAINED_RUN_LOG_ENTRIES)
    : sorted;
}

export function invalidateCompanyQueries(
  queryClient: QueryClient,
  companyId: CompanyId,
): Promise<void> {
  return queryClient.invalidateQueries({
    predicate: (query) => query.queryKey[1] === companyId,
  });
}

function updateLoadedRunLists(
  queryClient: QueryClient,
  companyId: CompanyId,
  run: Run,
): void {
  const cached = queryClient.getQueriesData<Run[]>({
    queryKey: queryKeys.runsAll(companyId),
  });
  for (const [key, prev] of cached) {
    if (!prev) continue;
    const filter = (key[2] as RunsFilter | undefined) ?? {};
    if (!runFitsFilter(run, filter)) {
      // It left this list (a run that failed and was seen, or one that is no longer failed).
      if (prev.some((existing) => existing.id === run.id)) {
        queryClient.setQueryData<Run[]>(
          key,
          prev.filter((existing) => existing.id !== run.id),
        );
      }
      continue;
    }
    const updated = upsertIfLoaded(prev, run, true);
    if (!updated) continue;
    const capped =
      typeof filter.limit === "number" && updated.length > filter.limit
        ? updated.slice(0, filter.limit)
        : updated;
    queryClient.setQueryData<Run[]>(key, capped);
  }
}

/** Replaces `run` in every loaded list that already holds it, and never adds it: a change to
 *  an old run must not put it at the top of a list it is not part of. A list it no longer fits
 *  (the failed runs not yet seen, once it is seen) drops it. */
function replaceInLoadedRunLists(
  queryClient: QueryClient,
  companyId: CompanyId,
  run: Run,
): void {
  const cached = queryClient.getQueriesData<Run[]>({
    queryKey: queryKeys.runsAll(companyId),
  });
  for (const [key, prev] of cached) {
    if (!prev || !prev.some((existing) => existing.id === run.id)) continue;
    const filter = (key[2] as RunsFilter | undefined) ?? {};
    queryClient.setQueryData<Run[]>(
      key,
      runFitsFilter(run, filter)
        ? prev.map((existing) => (existing.id === run.id ? run : existing))
        : prev.filter((existing) => existing.id !== run.id),
    );
  }
}

export function applyEventToQueryCache(
  queryClient: QueryClient,
  frame: EventFrame,
): void {
  const companyId = frame.company_id;

  switch (frame.event) {
    case "company.created":
    case "company.updated": {
      const company: Company = frame.data.company;
      queryClient.setQueryData<Company[]>(queryKeys.companies(), (prev) =>
        upsertIfLoaded(prev, company),
      );
      queryClient.setQueryData<Company>(queryKeys.company(company.id), company);
      return;
    }

    case "company.settings_updated": {
      queryClient.setQueryData(queryKeys.companySettings(companyId), frame.data.settings);
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "project.created":
    case "project.updated": {
      const project: Project = frame.data.project;
      queryClient.setQueryData<Project[]>(queryKeys.projects(companyId), (prev) =>
        upsertIfLoaded(prev, project),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "agent.created":
    case "agent.updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      const agent: Agent = frame.data.agent;
      // An archived agent leaves the team's list for the archive; a restored one comes back.
      // A deleted one is in neither: only its name stays, in the deleted list.
      const deleted = agent.deleted_at != null;
      const archived = !deleted && agent.archived_at != null;
      queryClient.setQueryData<Agent[]>(queryKeys.agents(companyId), (prev) =>
        archived || deleted ? removeIfLoaded(prev, agent.id) : upsertIfLoaded(prev, agent),
      );
      queryClient.setQueryData<Agent[]>(queryKeys.archivedAgents(companyId), (prev) =>
        archived ? upsertIfLoaded(prev, agent) : removeIfLoaded(prev, agent.id),
      );
      if (deleted) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.deletedAgents(companyId) });
      }
      queryClient.setQueryData<Agent>(queryKeys.agent(companyId, agent.id), agent);
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      // Switched to work on its own, from any client: its own memory may exist now (`plan/14`).
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(companyId, agent.id),
      });
      return;
    }

    case "agent.deleted": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      const agentId: AgentId = frame.data.agent_id;
      queryClient.setQueryData<Agent[]>(queryKeys.agents(companyId), (prev) =>
        removeIfLoaded(prev, agentId),
      );
      queryClient.setQueryData<Agent[]>(queryKeys.archivedAgents(companyId), (prev) =>
        removeIfLoaded(prev, agentId),
      );
      // Its page reads it again: a deleted agent is answered with `deleted_at`.
      void queryClient.invalidateQueries({ queryKey: queryKeys.agent(companyId, agentId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.deletedAgents(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "task.created":
    case "task.updated": {
      const task: Task = frame.data.task;
      queryClient.setQueryData<Task>(queryKeys.task(companyId, task.id), task);
      // Update loaded unfiltered task list immediately and invalidate all task lists.
      // Chat threads (`task.kind === "chat"`) never belong in the work tasks list (`plan/31`).
      if (task.kind !== "chat") {
        queryClient.setQueryData<Task[]>(queryKeys.tasks(companyId, {}), (prev) =>
          upsertIfLoaded(prev, task),
        );
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.assistantThreadsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "comment.created": {
      const comment: TaskComment = frame.data.comment;
      queryClient.setQueryData<TaskComment[]>(
        queryKeys.taskComments(companyId, comment.task_id),
        (prev) => upsertIfLoaded(prev, comment),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.assistantThreadsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "run.updated": {
      const run: Run = frame.data.run;
      queryClient.setQueryData<Run>(queryKeys.run(companyId, run.id), run);
      replaceInLoadedRunLists(queryClient, companyId, run);
      void queryClient.invalidateQueries({ queryKey: queryKeys.assistantThreadsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "run.started":
    case "run.finished": {
      const incoming: Run = frame.data.run;
      // The end of a run is announced with the run as it was read at that moment, so a seen
      // mark made just after can arrive first. A run never becomes unseen: keep the mark.
      const known = queryClient.getQueryData<Run>(queryKeys.run(companyId, incoming.id));
      const run: Run =
        incoming.seen_at == null && known?.seen_at != null
          ? { ...incoming, seen_at: known.seen_at }
          : incoming;
      queryClient.setQueryData<Run>(queryKeys.run(companyId, run.id), run);
      updateLoadedRunLists(queryClient, companyId, run);
      void queryClient.invalidateQueries({ queryKey: queryKeys.runsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.assistantThreadsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.costsAll(companyId) });
      if (frame.event === "run.finished") {
        void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      }
      return;
    }

    case "run.event": {
      const { run_id, entry } = frame.data;
      queryClient.setQueryData<RunLogEntry[]>(
        queryKeys.runLog(companyId, run_id),
        (prev) => (prev ? mergeRunLogEntries(prev, [entry]) : prev),
      );
      if (entry.event.type === "usage_window") {
        void queryClient.invalidateQueries({ queryKey: queryKeys.usageWindows() });
      }
      if (entry.event.type === "usage") {
        const usage = entry.event;
        void queryClient.invalidateQueries({ queryKey: queryKeys.costsAll(companyId) });
        queryClient.setQueryData<Run>(queryKeys.run(companyId, run_id), (prev) =>
          prev
            ? {
                ...prev,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cost_e7: usage.cost_e7 ?? prev.cost_e7,
              }
            : prev,
        );
      }
      if (entry.event.type === "tool_result") {
        void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      }
      return;
    }

    case "memory.changed": {
      const change: MemoryChange = frame.data.change;
      // Whose memory changed: an agent's own, or the company's when it is left out.
      const agentId = frame.data.agent_id ?? null;
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: ["skill-detail", companyId] });
      const cachedFeeds = queryClient.getQueriesData<
        InfiniteData<MemoryChangesResult, string | undefined>
      >({
        queryKey: queryKeys.memoryChangesAll(companyId, agentId),
      });
      let hadLoadedFeed = false;
      for (const [key, prev] of cachedFeeds) {
        if (!prev || prev.pages.length === 0) continue;
        hadLoadedFeed = true;
        const filterPath = key[4] as string | null | undefined;
        if (filterPath && !change.paths.some((p) => p.path === filterPath)) {
          continue;
        }
        const alreadyPresent = prev.pages.some((page) =>
          page.changes.some((existing) => existing.id === change.id),
        );
        if (!alreadyPresent) {
          const firstPage = prev.pages[0]!;
          const nextPages = [
            { ...firstPage, changes: [change, ...firstPage.changes] },
            ...prev.pages.slice(1),
          ];
          queryClient.setQueryData(key, { ...prev, pages: nextPages });
        }
      }
      if (!hadLoadedFeed) {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.memoryChangesAll(companyId, agentId),
        });
      }

      const deletedPaths = new Set(
        change.paths.filter((p) => p.action === "deleted").map((p) => p.path),
      );
      if (deletedPaths.size > 0) {
        const cachedLists = queryClient.getQueriesData<MemoryPageInfo[]>({
          queryKey: queryKeys.memoryPagesAll(companyId, agentId),
        });
        for (const [key, prev] of cachedLists) {
          if (!prev) continue;
          queryClient.setQueryData<MemoryPageInfo[]>(
            key,
            prev.filter((page) => !deletedPaths.has(page.path)),
          );
        }
      }
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(companyId, agentId),
      });

      for (const touched of change.paths) {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.memoryPage(companyId, touched.path, agentId),
        });
      }
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memorySearchAll(companyId, agentId),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryProposals(companyId, agentId),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.activityAll(companyId),
      });
      return;
    }

    case "memory.proposal_created": {
      const proposal: MemoryProposal = frame.data.proposal;
      const key = queryKeys.memoryProposals(companyId, frame.data.agent_id ?? null);
      const existing = queryClient.getQueryData<MemoryProposal[]>(key);
      if (existing) {
        queryClient.setQueryData<MemoryProposal[]>(key, (prev) =>
          upsertIfLoaded(prev, proposal, false),
        );
      } else {
        void queryClient.invalidateQueries({ queryKey: key });
      }
      void queryClient.invalidateQueries({
        queryKey: queryKeys.activityAll(companyId),
      });
      return;
    }

    case "memory.proposal_resolved": {
      const { proposal_id } = frame.data;
      const key = queryKeys.memoryProposals(companyId, frame.data.agent_id ?? null);
      const existing = queryClient.getQueryData<MemoryProposal[]>(key);
      if (existing) {
        queryClient.setQueryData<MemoryProposal[]>(key, (prev) =>
          prev ? prev.filter((p) => p.id !== proposal_id) : prev,
        );
      } else {
        void queryClient.invalidateQueries({ queryKey: key });
      }
      void queryClient.invalidateQueries({
        queryKey: queryKeys.activityAll(companyId),
      });
      return;
    }

    case "approval.requested":
    case "approval.decided": {
      const approval: Approval = frame.data.approval;
      applyApprovalToLists(queryClient, companyId, approval);
      queryClient.setQueryData<Approval>(
        queryKeys.approval(companyId, approval.id),
        approval,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      if (frame.event === "approval.decided") {
        // Deciding unblocks the task, wakes the agent and writes a memory page.
        void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(companyId) });
        void queryClient.invalidateQueries({ queryKey: queryKeys.memoryPagesAll(companyId) });
      }
      return;
    }

    case "connector.created":
    case "connector.updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      const connector: Connector = frame.data.connector;
      queryClient.setQueryData<Connector[]>(queryKeys.connectors(companyId), (prev) =>
        upsertIfLoaded(prev, connector),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      // A changed address or credential retires approvals.
      void queryClient.invalidateQueries({ queryKey: queryKeys.approvalsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.composioAccountsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "connector.deleted": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      const id = frame.data.connector_id;
      queryClient.setQueryData<Connector[]>(queryKeys.connectors(companyId), (prev) =>
        prev ? prev.filter((connector) => connector.id !== id) : prev,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.connectorGrantsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.approvalsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.composioAccountsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "connector.granted":
    case "connector.revoked": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.connectorGrantsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "trigger.updated": {
      const trigger = frame.data.trigger;
      queryClient.setQueryData<Trigger[]>(queryKeys.triggers(companyId), (prev) =>
        upsertIfLoaded(prev, trigger),
      );
      return;
    }

    case "trigger.deleted": {
      queryClient.setQueryData<Trigger[]>(queryKeys.triggers(companyId), (prev) =>
        removeIfLoaded(prev, frame.data.trigger_id),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.triggerEventsAll(companyId) });
      return;
    }

    case "routine.updated": {
      const routine = frame.data.routine;
      queryClient.setQueryData<Routine[]>(queryKeys.routines(companyId), (prev) =>
        upsertIfLoaded(prev, routine),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "routine.deleted": {
      queryClient.setQueryData<Routine[]>(queryKeys.routines(companyId), (prev) =>
        removeIfLoaded(prev, frame.data.routine_id),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "inbox.updated":
    case "inbox.bulk_read": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      return;
    }

    case "team.updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      const team = frame.data.team;
      queryClient.setQueryData<Team[]>(queryKeys.teams(companyId), (prev) => upsertIfLoaded(prev, team));
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "team.deleted": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      queryClient.setQueryData<Team[]>(queryKeys.teams(companyId), (prev) =>
        removeIfLoaded(prev, frame.data.team_id),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      // A team's budget goes with it (plan/22 milestone 2).
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
      return;
    }

    case "trigger.event": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.triggerEventsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "connector.call": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.connectorCallsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.composioAccountsAll(companyId) });
      return;
    }

    case "budget.incident": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgetIncidents(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.costsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
      return;
    }

    case "budget.fault_raised": {
      queryClient.setQueryData<BudgetsListResult>(
        queryKeys.budgets(companyId),
        (prev) => (prev ? { ...prev, fault: frame.data.fault } : prev),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "budget.updated": {
      // A budget set or changed on another device (API level 23): in place, or added.
      const { budget } = frame.data;
      queryClient.setQueryData<BudgetsListResult>(queryKeys.budgets(companyId), (prev) => {
        if (!prev) return prev;
        const known = prev.budgets.some((b) => b.id === budget.id);
        return {
          ...prev,
          budgets: known ? prev.budgets.map((b) => (b.id === budget.id ? budget : b)) : [...prev.budgets, budget],
        };
      });
      return;
    }

    case "budget.deleted": {
      const { budget_id } = frame.data;
      queryClient.setQueryData<BudgetsListResult>(queryKeys.budgets(companyId), (prev) =>
        prev ? { ...prev, budgets: prev.budgets.filter((b) => b.id !== budget_id) } : prev,
      );
      return;
    }

    case "budget.fault_cleared": {
      queryClient.setQueryData<BudgetsListResult>(
        queryKeys.budgets(companyId),
        (prev) => (prev ? { budgets: prev.budgets } : prev),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "usage.limited":
    case "usage.cleared": {
      // Usage windows belong to the whole install, not to one company.
      void queryClient.invalidateQueries({ queryKey: queryKeys.usageWindows() });
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
      return;
    }

    case "harness.models_updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.harnessModelsAll() });
      return;
    }

    case "openrouter.models_updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.openRouterModels() });
      return;
    }

    case "fallback.changed": {
      queryClient.setQueryData(queryKeys.fallbackCooldowns(), frame.data.cooldowns);
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
      return;
    }

    case "skill.feedback_updated": {
      const { feedback } = frame.data;
      void queryClient.invalidateQueries({
        queryKey: queryKeys.skillRunContext(companyId, feedback.run_id),
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: ["skill-detail", companyId] });
      return;
    }

    case "skill.sources_updated": {
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillSources(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(companyId) });
      return;
    }

    case "task.worktree_updated": {
      const { task_id, worktree } = frame.data;
      queryClient.setQueryData<Task>(queryKeys.task(companyId, task_id), (prev) =>
        prev ? { ...prev, worktree } : prev,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.worktreeDiff(companyId, task_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(companyId) });
      return;
    }

    case "attachment.created": {
      const { attachment } = frame.data;
      applyTaskAttachmentCreated(queryClient, companyId, attachment);
      return;
    }

    case "attachment.deleted": {
      const { attachment_id, task_id } = frame.data;
      void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibrary(companyId) });
      queryClient.setQueryData<Attachment[]>(
        queryKeys.taskAttachments(companyId, task_id),
        (prev) => removeIfLoaded(prev, attachment_id),
      );
      return;
    }
  }
}

/**
 * Applies an approval to every approvals list that is already loaded: it joins the lists it
 * belongs to (pending, or all) and leaves the ones it no longer fits. A list that is not
 * loaded is only invalidated, so a live event never makes a partial list.
 */
function applyApprovalToLists(
  queryClient: QueryClient,
  companyId: CompanyId,
  approval: Approval,
): void {
  const cached = queryClient.getQueriesData<Approval[]>({
    queryKey: queryKeys.approvalsAll(companyId),
  });
  if (cached.length === 0) return;
  for (const [key, prev] of cached) {
    if (!prev) {
      void queryClient.invalidateQueries({ queryKey: key, exact: true });
      continue;
    }
    const wanted = key[2] === "pending" ? approval.status === "pending" : true;
    if (!wanted) {
      queryClient.setQueryData<Approval[]>(
        key,
        prev.filter((a) => a.id !== approval.id),
      );
      continue;
    }
    const next = upsertIfLoaded(prev, approval, true) ?? prev;
    queryClient.setQueryData<Approval[]>(
      key,
      [...next].sort((a, b) => b.created_at - a.created_at),
    );
  }
}

export interface StandaloneChatDeltaPayload {
  chat_id: StandaloneChatId;
  message_id: StandaloneChatMessageId;
  seq: number;
  delta: string;
  activity?: string;
}

type DeltaListener = (payload: StandaloneChatDeltaPayload) => void;
const standaloneChatDeltaListeners = new Set<DeltaListener>();

export function subscribeStandaloneChatDelta(listener: DeltaListener): () => void {
  standaloneChatDeltaListeners.add(listener);
  return () => {
    standaloneChatDeltaListeners.delete(listener);
  };
}

/**
 * Merges a standalone chat message into an existing list without letting a stale `running`
 * placeholder from an RPC response overwrite streamed deltas or revert a fast-completed turn.
 */
export function mergeStandaloneChatMessage(
  messages: StandaloneChatMessage[],
  incoming: StandaloneChatMessage,
): StandaloneChatMessage[] {
  const idx = messages.findIndex((m) => m.id === incoming.id);
  if (idx < 0) {
    // Live events and RPC replies can arrive in either order, even within a turn.
    const before = messages.findIndex(
      (message) =>
        message.created_at > incoming.created_at ||
        (message.created_at === incoming.created_at &&
          message.role === "assistant" &&
          incoming.role === "user"),
    );
    if (before < 0) return [...messages, incoming];
    return [...messages.slice(0, before), incoming, ...messages.slice(before)];
  }
  const existing = messages[idx];
  if (existing && incoming.status === "running") {
    if (existing.status !== "running") {
      return messages;
    }
    if (existing.content.length > incoming.content.length) {
      return messages;
    }
  }
  const next = [...messages];
  next[idx] = incoming;
  return next;
}

export function applyStandaloneChatUpdated(
  queryClient: QueryClient,
  chat: StandaloneChatSummary,
  message?: StandaloneChatMessage,
): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibraryAll() });
  const lists = queryClient.getQueriesData<StandaloneChatSummary[]>({
    queryKey: queryKeys.standaloneChatsAll(),
  });
  for (const [key, prev] of lists) {
    if (!prev) continue;
    const includeArchived = Boolean(key[1]);
    const shouldShow = includeArchived || chat.archived_at == null;
    if (!shouldShow) {
      queryClient.setQueryData<StandaloneChatSummary[]>(
        key,
        prev.filter((c) => c.id !== chat.id),
      );
      continue;
    }
    const next = upsertIfLoaded(prev, chat, true) ?? prev;
    queryClient.setQueryData<StandaloneChatSummary[]>(
      key,
      [...next].sort((a, b) => b.last_message_at - a.last_message_at),
    );
  }

  queryClient.setQueryData<StandaloneChatGetResult>(
    queryKeys.standaloneChat(chat.id),
    (prev) => {
      if (!prev) return prev;
      const messages = message ? mergeStandaloneChatMessage(prev.messages, message) : prev.messages;
      const staleRunning = message?.status === "running" &&
        messages.some(m => m.id === message.id && m.status !== "running");
      return { ...prev, chat: staleRunning || chat.updated_at < prev.chat.updated_at ? prev.chat : chat, messages };
    },
  );
}

export function applyStandaloneChatDelta(
  queryClient: QueryClient,
  payload: StandaloneChatDeltaPayload,
): void {
  if (payload.delta) {
    queryClient.setQueryData<StandaloneChatGetResult>(
      queryKeys.standaloneChat(payload.chat_id),
      (prev) => {
        if (!prev) return prev;
        const idx = prev.messages.findIndex((m) => m.id === payload.message_id);
        if (idx < 0) return prev;
        const target = prev.messages[idx];
        if (!target || target.status !== "running") return prev;
        const messages = [...prev.messages];
        messages[idx] = { ...target, content: target.content + payload.delta };
        return { ...prev, messages };
      },
    );
  }
  for (const listener of standaloneChatDeltaListeners) {
    listener(payload);
  }
}

export function applyStandaloneChatDeleted(
  queryClient: QueryClient,
  chatId: StandaloneChatId,
): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibraryAll() });
  const lists = queryClient.getQueriesData<StandaloneChatSummary[]>({
    queryKey: queryKeys.standaloneChatsAll(),
  });
  for (const [key, prev] of lists) {
    if (!prev) continue;
    queryClient.setQueryData<StandaloneChatSummary[]>(
      key,
      prev.filter((c) => c.id !== chatId),
    );
  }
  queryClient.removeQueries({ queryKey: queryKeys.standaloneChat(chatId), exact: true });
  queryClient.removeQueries({ queryKey: queryKeys.standaloneChatAttachments(chatId), exact: true });
}

export function applyTaskAttachmentCreated(
  queryClient: QueryClient,
  companyId: CompanyId,
  attachment: Attachment,
): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibrary(companyId) });
  if (attachment.task_id) {
    queryClient.setQueryData<Attachment[]>(
      queryKeys.taskAttachments(companyId, attachment.task_id),
      (prev) => upsertIfLoaded(prev, attachment),
    );
  }
}

export function applyStandaloneChatAttachmentCreated(
  queryClient: QueryClient,
  chatId: StandaloneChatId,
  attachment: Attachment,
): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibraryAll() });
  queryClient.setQueryData<Attachment[]>(
    queryKeys.standaloneChatAttachments(chatId),
    (prev) => upsertIfLoaded(prev, attachment),
  );
}

export function applyStandaloneChatAttachmentDeleted(
  queryClient: QueryClient,
  chatId: StandaloneChatId,
  attachmentId: AttachmentId,
): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibraryAll() });
  queryClient.setQueryData<Attachment[]>(
    queryKeys.standaloneChatAttachments(chatId),
    (prev) => removeIfLoaded(prev, attachmentId),
  );
}
