import {
  useInfiniteQuery,
  useMutation as useBaseMutation,
  useQueries,
  useQuery,
  useQueryClient,
  type UseMutationOptions,
  type UseQueryResult,
} from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  applyStandaloneChatDeleted,
  applyStandaloneChatUpdated,
  mergeStandaloneChatMessage,
  mergeRunLogEntries,
  queryKeys,
} from "./events";
import { fetchHealth } from "./http";
import { useApi } from "./provider";
import {
  hasArchive,
  hasAssistants,
  hasAttachments,
  hasChatBridge,
  hasComposio,
  hasComposioCli,
  hasFallbackModels,
  hasFolderPicker,
  hasHarnesses,
  hasInbox,
  hasModelCatalog,
  hasOpenRouter,
  hasOwnInstructions,
  hasRoutines,
  hasSkills,
  hasPersonalSkills,
  hasSlashCommands,
  hasSlashDispatch,
  hasStandaloneChat,
  hasTemplates,
  hasTeams, hasTeamTasks,
  hasSeenMark,
  hasTaskCosts,
  hasTriggers,
  hasUpdates,
  hasWorktrees,
} from "./serverInfo";
import { isApiError } from "./types";
import { scopeParams } from "../lib/memoryScope";
import { knownAgents } from "../lib/team";
import type {
  Attachment,
  AttachmentsDeleteParams,
  AttachmentsDeleteResult,
  Routine,
  RoutineParams,
  RoutineRunNowResult,
  RoutinesCreateParams,
  RoutinesUpdateParams,
  RoutineId,
  Team,
  TeamParams,
  TeamsCreateParams,
  TeamsUpdateParams,
  Trigger,
  TriggerEvent,
  TriggerResult,
  TriggerType,
  TriggersCreateParams,
  TriggersDeleteParams,
  TriggersUpdateParams,
  OpenRouterModelsResult,
  AdapterCooldown,
  ChatBridgeStatus,
  ChatConfigureParams,
  ChatPairStartResult,
  ChatPlatformParams,
  ChatSetOptionsParams,
  ChatTestResult,
  StandaloneChatCancelParams,
  StandaloneChatCancelResult,
  StandaloneChatCreateParams,
  StandaloneChatCreateResult,
  StandaloneChatDeleteParams,
  StandaloneChatDeleteResult,
  StandaloneChatGetResult,
  StandaloneChatId,
  StandaloneChatSendParams,
  StandaloneChatSendResult,
  StandaloneChatSummary,
  StandaloneChatUpdateParams,
  StandaloneChatUpdateResult,
  FallbackClearCooldownParams,
  OpenRouterSetKeyParams,
  OpenRouterSetKeyResult,
  OpenRouterStatus,
  OpenRouterTestKeyResult,
  OpenRouterWaiting,
  InboxAnswerParams,
  InboxAnswerResult,
  InboxListResult,
  InboxMarkAllReadParams,
  InboxMarkAllReadResult,
  InboxMarkReadParams,
  InboxMarkReadResult,
  ChatThreadSummary,
  EnvironmentsCheckParams,
  EnvironmentsCheckResult,
  FsCreateDirParams,
  FsCreateDirResult,
  FsListDirsParams,
  FsListDirsResult,
  ProjectsInspectGitParams,
  ProjectsInspectGitResult,
  TasksWorktreeDiffResult,
  TasksWorktreeDiscardParams,
  TasksWorktreeDiscardResult,
  TasksWorktreeFileDiffParams,
  TasksWorktreeFileDiffResult,
  TasksWorktreeMergeParams,
  TasksWorktreeOpenPrParams,
  TasksWorktreeOpenPrResult,
  WorktreeDiff,
  WorktreeMergeResult,
  AssistantsCreateThreadParams,
  AssistantsCreateThreadResult,
  AssistantsPromoteToTaskParams,
  AssistantsSendMessageParams,
  AssistantsSendMessageResult,
  AssistantsUpdateThreadParams,
  AssistantsUpdateThreadResult,
  SkillDetail,
  MethodName,
  MethodParams,
  MethodResult,
  SlashCatalogParams,
  SlashExecuteParams,
  SkillScanEntry,
  SkillSource,
  SkillSourcesAddParams,
  SkillSourcesAddResult,
  SkillSourcesRemoveParams,
  SkillSourcesSyncParams,
  SkillSourcesSyncResult,
  SkillSummary,
  SkillsFeedbackParams,
  SkillsFeedbackResult,
  SkillsImportParams,
  SkillsImportResult,
  SkillsRunContextResult,
  SkillsSaveParams,
  SkillsSaveResult,
  SkillsScanParams,
  CompaniesExportParams,
  CompaniesExportResult,
  CompaniesImportParams,
  CompaniesImportPreviewParams,
  CompaniesImportPreviewResult,
  ImportResult,
  TemplateSummary,
} from "./types";
import type {
  Agent,
  AgentId,
  AgentsCreateParams,
  AgentsRunNowParams,
  AgentsUpdateParams,
  Approval,
  ApprovalsDecideParams,
  BudgetsAcknowledgeFaultParams,
  BudgetsDeleteParams,
  BudgetsIncidentsResult,
  BudgetsListResult,
  BudgetsSetParams,
  CompaniesCreateParams,
  CompaniesUpdateParams,
  Company,
  CompanyId,
  CompanySettings,
  CompanySettingsUpdateParams,
  ComposioAccountsResult,
  ComposioConnectParams,
  ComposioConnectResult,
  ComposioDisconnectParams,
  ComposioImportParams,
  ComposioImportResult,
  ComposioSetKeyParams,
  ComposioSetKeyResult,
  ComposioCliInstallParams,
  ComposioCliStatus,
  ComposioStatus,
  ComposioTestKeyResult,
  ComposioToolkit,
  ComposioToolkitToolsResult,
  ComposioUpdateVersionParams,
  ConnectStatus,
  Connector,
  ConnectorCall,
  ConnectorGrant,
  ConnectorId,
  ConnectorPreset,
  ConnectorsCallsResult,
  ConnectorsCreateParams,
  ConnectorsDeleteParams,
  ConnectorsGrantParams,
  ConnectorsRevokeParams,
  ConnectorsSetCredentialParams,
  ConnectorsSetToolApprovalParams,
  ConnectorsTestParams,
  ConnectorsUpdateParams,
  ConnectorTestResult,
  CostGroup,
  CostSummaryRow,
  DeviceId,
  AdapterKind,
  HarnessConnectParams,
  HarnessInfo,
  HarnessInstallParams,
  HarnessModels,
  HarnessParams,
  HarnessWaiting,
  TaskCostRow,
  MemoryApproveParams,
  MemoryChangeDiffResult,
  MemoryChangesResult,
  MemoryDeleteParams,
  MemoryPage,
  MemoryPageInfo,
  MemoryProposal,
  MemoryRejectParams,
  MemorySearchHit,
  MemoryUndoParams,
  MemoryWriteParams,
  Project,
  ProjectId,
  ProjectsCreateParams,
  ProjectsUpdateParams,
  Run,
  RunId,
  RunLogEntry,
  Task,
  TaskComment,
  TaskId,
  TaskStatus,
  TasksCommentParams,
  TasksCreateParams,
  TasksUpdateParams,
  UpdateMode,
  UpdateStatus,
  UsageClearParams,
  UsageWindow,
} from "./types";

function useIsConnected(): boolean {
  const { connection } = useApi();
  return connection.state === "connected";
}

/**
 * Wraps `useMutation` so an in-flight RPC that finishes after the owner switched computers
 * never writes or invalidates the newly selected computer's query cache.
 */
function useMutation<TData = unknown, TError = Error, TVariables = void, TContext = unknown>(
  options: UseMutationOptions<TData, TError, TVariables, TContext>,
) {
  const { getSwitchGen } = useApi();
  return useBaseMutation<TData, TError, TVariables, { gen: number; inner: TContext | undefined }>({
    ...options,
    onMutate: (variables, mutationContext) => {
      const gen = getSwitchGen();
      if (!options.onMutate) return { gen, inner: undefined };
      const res = options.onMutate(variables, mutationContext);
      if (res instanceof Promise) {
        return res.then((inner) => ({ gen, inner }));
      }
      return { gen, inner: res };
    },
    onSuccess: options.onSuccess
      ? (data, variables, onMutateResult, mutationContext) => {
          if (onMutateResult && getSwitchGen() !== onMutateResult.gen) return;
          return options.onSuccess!(
            data,
            variables,
            onMutateResult?.inner as TContext,
            mutationContext,
          );
        }
      : undefined,
    onError: options.onError
      ? (error, variables, onMutateResult, mutationContext) => {
          if (onMutateResult && getSwitchGen() !== onMutateResult.gen) return;
          return options.onError!(
            error,
            variables,
            onMutateResult?.inner as TContext | undefined,
            mutationContext,
          );
        }
      : undefined,
    onSettled: options.onSettled
      ? (data, error, variables, onMutateResult, mutationContext) => {
          if (onMutateResult && getSwitchGen() !== onMutateResult.gen) return;
          return options.onSettled!(
            data,
            error,
            variables,
            onMutateResult?.inner as TContext | undefined,
            mutationContext,
          );
        }
      : undefined,
  });
}

export function useHealth() {
  const { hosted, isRemote } = useApi();
  return useQuery({
    queryKey: queryKeys.health(),
    queryFn: fetchHealth,
    retry: 1,
    staleTime: 30_000,
    // `/api/health` is plain HTTP on this computer; it does not cross the relay or the proxy.
    enabled: !hosted && !isRemote,
  });
}

/** How this computer is linked to Connect. Stays current through the `connect.changed` event. */
export function useConnectStatus() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery({
    queryKey: queryKeys.connectStatus(),
    queryFn: async () => (await client.rpc("connect.status")).status,
    enabled: connected,
    staleTime: Infinity,
  });
}

/** Refuse (`false`) or allow (`true`) a device that reaches this computer through Connect. */
export function useSetConnectDeviceAllowed() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ connectDeviceId, allowed }: { connectDeviceId: string; allowed: boolean }) =>
      (
        await client.rpc(allowed ? "connect.allow" : "connect.refuse", {
          connect_device_id: connectDeviceId,
        })
      ).status,
    onSuccess: (status: ConnectStatus) => {
      queryClient.setQueryData(queryKeys.connectStatus(), status);
      void queryClient.invalidateQueries({ queryKey: queryKeys.devices() });
    },
  });
}

/** The Connect service this computer offers to link to, and what it can do (`connect.status`). */
export function useConnectOffer() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery({
    queryKey: [...queryKeys.connectStatus(), "offer"] as const,
    queryFn: async () => (await client.rpc("connect.status")).default_service_url ?? null,
    enabled: connected,
    staleTime: Infinity,
  });
}

/**
 * Signs in (or up) at the Connect service for the owner and links this computer. The password is
 * in the one request and nowhere else: not in the cache, not in a log, and the caller clears it.
 */
export function useConnectAccount() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (input: {
      mode: "sign_in" | "sign_up";
      email: string;
      password: string;
      name?: string;
    }) => (await client.rpc("connect.account", input)).status,
    // Nothing keeps the password once the call is over: the cache drops it with the observer.
    gcTime: 0,
    onSuccess: (status: ConnectStatus) => {
      queryClient.setQueryData(queryKeys.connectStatus(), status);
    },
  });
}

/** A new pairing code. The answer is the only place the code is. */
export function usePairStart() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async () => await client.rpc("connect.pair_start"),
    onSuccess: (answer) => {
      queryClient.setQueryData(queryKeys.connectStatus(), answer.status);
    },
  });
}

export function usePairCancel() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async () => (await client.rpc("connect.pair_cancel")).status,
    onSuccess: (status: ConnectStatus) => {
      queryClient.setQueryData(queryKeys.connectStatus(), status);
    },
  });
}

/** Removes a Connect device for good: refused here, and deleted at the service if it was paired with a code. */
export function useRemoveConnectDevice() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (connectDeviceId: string) =>
      (await client.rpc("connect.remove_device", { connect_device_id: connectDeviceId })).status,
    onSuccess: (status: ConnectStatus) => {
      queryClient.setQueryData(queryKeys.connectStatus(), status);
      void queryClient.invalidateQueries({ queryKey: queryKeys.devices() });
    },
  });
}

export function useDevices() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery({
    queryKey: queryKeys.devices(),
    queryFn: async () => (await client.rpc("devices.list")).devices,
    enabled: connected,
  });
}

export function useRevokeDevice() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (deviceId: DeviceId) =>
      client.rpc("devices.revoke", { device_id: deviceId }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.devices() });
    },
  });
}

export function useCompanies() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery({
    queryKey: queryKeys.companies(),
    queryFn: async () => (await client.rpc("companies.list")).companies,
    enabled: connected,
  });
}

export function useCreateCompany() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: CompaniesCreateParams) =>
      (await client.rpc("companies.create", params)).company,
    onSuccess: (company) => {
      queryClient.setQueryData(queryKeys.company(company.id), company);
      queryClient.setQueryData<Company[]>(queryKeys.companies(), (prev) => {
        if (!prev) return prev;
        return prev.some((c) => c.id === company.id) ? prev : [...prev, company];
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.companies() });
    },
  });
}

/** The company's own settings (`plan/21`), only on a computer that has them. */
export function useCompanySettings(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<CompanySettings>({
    queryKey: companyId ? queryKeys.companySettings(companyId) : ["company-settings", "none"],
    queryFn: async () =>
      (await client.rpc("companies.settings", { company_id: companyId! })).settings,
    enabled: Boolean(companyId) && connected && hasOwnInstructions(connection.server),
  });
}

export function useUpdateCompanySettings() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: CompanySettingsUpdateParams) =>
      (await client.rpc("companies.update_settings", params)).settings,
    onSuccess: (settings, params) => {
      queryClient.setQueryData(queryKeys.companySettings(params.company_id), settings);
    },
  });
}

export function useUpdateCompany() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: CompaniesUpdateParams) =>
      (await client.rpc("companies.update", params)).company,
    onSuccess: (company) => {
      queryClient.setQueryData(queryKeys.company(company.id), company);
      void queryClient.invalidateQueries({ queryKey: queryKeys.companies() });
    },
  });
}

export function useProjects(companyId: CompanyId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Project[]>({
    queryKey: companyId ? queryKeys.projects(companyId) : ["projects", "none"],
    queryFn: async () =>
      (await client.rpc("projects.list", { company_id: companyId! })).projects,
    enabled: connected && Boolean(companyId),
  });
}

export function useCreateProject() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ProjectsCreateParams) =>
      (await client.rpc("projects.create", params)).project,
    onSuccess: (_project, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.projects(params.company_id),
      });
    },
  });
}

export function useUpdateProject() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ProjectsUpdateParams) =>
      (await client.rpc("projects.update", params)).project,
    onSuccess: (_project, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.projects(params.company_id),
      });
    },
  });
}

export function useAgents(companyId: CompanyId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Agent[]>({
    queryKey: companyId ? queryKeys.agents(companyId) : ["agents", "none"],
    queryFn: async () =>
      (await client.rpc("agents.list", { company_id: companyId! })).agents,
    enabled: connected && Boolean(companyId),
  });
}

/** The archive: archived agents not deleted yet. Empty below API level 9 (`plan/12`). */
export function useArchivedAgents(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const archive = hasArchive(connection.server);
  return useQuery<Agent[]>({
    queryKey: companyId ? queryKeys.archivedAgents(companyId) : ["agents-archived", "none"],
    queryFn: async () =>
      (await client.rpc("agents.list", { company_id: companyId!, archived: true })).agents,
    enabled: connected && archive && Boolean(companyId),
  });
}

/** Deleted agents, only so past records keep their names. Level 9 only. */
export function useDeletedAgents(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const archive = hasArchive(connection.server);
  return useQuery<Agent[]>({
    queryKey: companyId ? queryKeys.deletedAgents(companyId) : ["agents-deleted", "none"],
    queryFn: async () =>
      (await client.rpc("agents.list", { company_id: companyId!, deleted: true })).agents,
    enabled: connected && archive && Boolean(companyId),
  });
}

/**
 * Every agent a past record may name: the team, the archive and deleted agents ("Bo, deleted").
 * Only for names; a picker, the sidebar and Home use `useAgents`, which leaves them out.
 */
export function useKnownAgents(companyId: CompanyId | null): { data: Agent[] | undefined } {
  const live = useAgents(companyId);
  const archived = useArchivedAgents(companyId);
  const deleted = useDeletedAgents(companyId);
  const data = useMemo(
    () => knownAgents(live.data, archived.data, deleted.data),
    [live.data, archived.data, deleted.data],
  );
  return { data };
}

export function useAgent(companyId: CompanyId | null, agentId: AgentId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Agent>({
    queryKey:
      companyId && agentId ? queryKeys.agent(companyId, agentId) : ["agent", "none"],
    queryFn: async () =>
      (await client.rpc("agents.get", { company_id: companyId!, agent_id: agentId! }))
        .agent,
    enabled: connected && Boolean(companyId) && Boolean(agentId),
  });
}

export function useCreateAgent() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: AgentsCreateParams) =>
      (await client.rpc("agents.create", params)).agent,
    onSuccess: (agent, params) => {
      queryClient.setQueryData(queryKeys.agent(params.company_id, agent.id), agent);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.agents(params.company_id),
      });
    },
  });
}

export function useUpdateAgent() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: AgentsUpdateParams) =>
      (await client.rpc("agents.update", params)).agent,
    onSuccess: (agent, params) => {
      queryClient.setQueryData(queryKeys.agent(params.company_id, agent.id), agent);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.agents(params.company_id),
      });
      // Switched on or off, its own memory may now exist (`plan/14`).
      if (params.independent !== undefined) {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.memoryPagesAll(params.company_id, agent.id),
        });
      }
    },
  });
}

/**
 * Asks the computer for one agent again and keeps its answer. It is apart from the page's own
 * query, so an answer that does not come rejects here and leaves the page as it is.
 */
export function useReloadAgent() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: { company_id: CompanyId; agent_id: AgentId }) =>
      (await client.rpc("agents.get", params)).agent,
    onSuccess: (agent, params) => {
      queryClient.setQueryData(queryKeys.agent(params.company_id, agent.id), agent);
    },
  });
}

function useAgentLifecycle<R>(method: "agents.archive" | "agents.restore" | "agents.delete") {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: { company_id: CompanyId; agent_id: AgentId }) =>
      (await client.rpc(method, params)) as R,
    onSuccess: (_result, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.archivedAgents(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.deletedAgents(params.company_id) });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.agent(params.company_id, params.agent_id),
      });
    },
  });
}

/** Archives an agent: it stops, its open tasks are unassigned, its reports move up. */
export function useArchiveAgent() {
  return useAgentLifecycle<{ agent: Agent }>("agents.archive");
}

/** Takes an agent out of the archive, paused. */
export function useRestoreAgent() {
  return useAgentLifecycle<{ agent: Agent }>("agents.restore");
}

/** Deletes an archived agent for good. */
export function useDeleteAgent() {
  return useAgentLifecycle<Record<string, never>>("agents.delete");
}

export function useRunAgentNow() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: AgentsRunNowParams) =>
      client.rpc("agents.run_now", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.runsAll(params.company_id),
      });
    },
  });
}

export function useTasks(
  companyId: CompanyId | null,
  filter?: {
    status?: TaskStatus;
    assignee_agent_id?: AgentId;
    project_id?: ProjectId;
    routine_id?: RoutineId;
  },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const cleanFilter = {
    ...(filter?.routine_id ? { routine_id: filter.routine_id } : {}),
    ...(filter?.status ? { status: filter.status } : {}),
    ...(filter?.assignee_agent_id
      ? { assignee_agent_id: filter.assignee_agent_id }
      : {}),
    ...(filter?.project_id ? { project_id: filter.project_id } : {}),
  };

  return useQuery<Task[]>({
    queryKey: companyId ? queryKeys.tasks(companyId, cleanFilter) : ["tasks", "none"],
    queryFn: async () =>
      (
        await client.rpc("tasks.list", {
          company_id: companyId!,
          ...cleanFilter,
        })
      ).tasks,
    enabled: connected && Boolean(companyId),
  });
}

export function useTask(companyId: CompanyId | null, taskId: TaskId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Task>({
    queryKey:
      companyId && taskId ? queryKeys.task(companyId, taskId) : ["task", "none"],
    queryFn: async () =>
      (await client.rpc("tasks.get", { company_id: companyId!, task_id: taskId! })).task,
    enabled: connected && Boolean(companyId) && Boolean(taskId),
  });
}

export function useCreateTask() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: TasksCreateParams) =>
      (await client.rpc("tasks.create", params)).task,
    onSuccess: (task, params) => {
      queryClient.setQueryData(queryKeys.task(params.company_id, task.id), task);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.tasksAll(params.company_id),
      });
    },
  });
}

export function useUpdateTask() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: TasksUpdateParams) =>
      (await client.rpc("tasks.update", params)).task,
    onSuccess: (task, params) => {
      queryClient.setQueryData(queryKeys.task(params.company_id, task.id), task);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.tasksAll(params.company_id),
      });
    },
  });
}

export function useTaskComments(companyId: CompanyId | null, taskId: TaskId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<TaskComment[]>({
    queryKey:
      companyId && taskId
        ? queryKeys.taskComments(companyId, taskId)
        : ["task-comments", "none"],
    queryFn: async () =>
      (
        await client.rpc("tasks.comments", {
          company_id: companyId!,
          task_id: taskId!,
        })
      ).comments,
    enabled: connected && Boolean(companyId) && Boolean(taskId),
  });
}

export function useAddTaskComment() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: TasksCommentParams) =>
      (await client.rpc("tasks.comment", params)).comment,
    onSuccess: (comment, params) => {
      if (params.staged_upload_ids?.length) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.taskAttachments(params.company_id, params.task_id) });
        void queryClient.invalidateQueries({ queryKey: queryKeys.mediaLibrary(params.company_id) });
      }
      const key = queryKeys.taskComments(params.company_id, params.task_id);
      const existing = queryClient.getQueryData<TaskComment[]>(key);
      if (existing) {
        queryClient.setQueryData<TaskComment[]>(key, (prev) => {
          if (!prev) return prev;
          if (prev.some((c) => c.id === comment.id)) return prev;
          return [...prev, comment];
        });
      } else {
        void queryClient.invalidateQueries({ queryKey: key });
      }
    },
  });
}

export function useRuns(
  companyId: CompanyId | null,
  filter?: { agent_id?: AgentId; task_id?: TaskId; unseen_failed?: boolean; limit?: number },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const cleanFilter = {
    ...(filter?.agent_id ? { agent_id: filter.agent_id } : {}),
    ...(filter?.task_id ? { task_id: filter.task_id } : {}),
    ...(filter?.unseen_failed ? { unseen_failed: true } : {}),
    ...(filter?.limit ? { limit: filter.limit } : {}),
  };

  return useQuery<Run[]>({
    queryKey: companyId ? queryKeys.runs(companyId, cleanFilter) : ["runs", "none"],
    queryFn: async () =>
      (
        await client.rpc("runs.list", {
          company_id: companyId!,
          ...cleanFilter,
        })
      ).runs,
    enabled: connected && Boolean(companyId),
  });
}

export function useRun(companyId: CompanyId | null, runId: RunId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Run>({
    queryKey: companyId && runId ? queryKeys.run(companyId, runId) : ["run", "none"],
    queryFn: async () =>
      (await client.rpc("runs.get", { company_id: companyId!, run_id: runId! })).run,
    enabled: connected && Boolean(companyId) && Boolean(runId),
  });
}

function isContiguousLog(entries: RunLogEntry[]): boolean {
  for (let i = 1; i < entries.length; i += 1) {
    if (entries[i]!.seq !== entries[i - 1]!.seq + 1) {
      return false;
    }
  }
  return true;
}

/** Reads a run's log, adding to what is cached, and keeps the live events that arrive meanwhile. */
async function fetchRunLog(
  client: ReturnType<typeof useApi>["client"],
  queryClient: ReturnType<typeof useQueryClient>,
  companyId: CompanyId,
  runId: RunId,
): Promise<RunLogEntry[]> {
  const key = queryKeys.runLog(companyId, runId);
  const before = queryClient.getQueryData<RunLogEntry[]>(key);
  const afterSeq =
    before && before.length > 0 && isContiguousLog(before)
      ? before[before.length - 1]!.seq
      : undefined;

  // Buffer any live run.event frames that arrive while runs.log is in flight
  const buffered: RunLogEntry[] = [];
  const offEvent = client.onEvent((frame) => {
    if (
      frame.event === "run.event" &&
      frame.company_id === companyId &&
      frame.data.run_id === runId
    ) {
      buffered.push(frame.data.entry);
    }
  });

  try {
    const result = await client.rpc("runs.log", {
      company_id: companyId,
      run_id: runId,
      ...(afterSeq !== undefined ? { after_seq: afterSeq } : {}),
    });
    const current = queryClient.getQueryData<RunLogEntry[]>(key);
    return mergeRunLogEntries(current ?? before, [...result.entries, ...buffered]);
  } finally {
    offEvent();
  }
}

export function useRunLog(companyId: CompanyId | null, runId: RunId | null) {
  const { client } = useApi();
  const queryClient = useQueryClient();
  const connected = useIsConnected();
  return useQuery<RunLogEntry[]>({
    queryKey:
      companyId && runId ? queryKeys.runLog(companyId, runId) : ["run-log", "none"],
    queryFn: () => fetchRunLog(client, queryClient, companyId!, runId!),
    enabled: connected && Boolean(companyId) && Boolean(runId),
  });
}

/**
 * The logs of several runs (a task's page says what happened across all its runs). Each is the
 * same query as `useRunLog`, so a log already loaded or kept live by events is reused.
 */
export function useRunLogs(companyId: CompanyId | null, runIds: readonly RunId[]) {
  const { client } = useApi();
  const queryClient = useQueryClient();
  const connected = useIsConnected();
  return useQueries({
    queries: runIds.map((runId) => ({
      queryKey: companyId ? queryKeys.runLog(companyId, runId) : ["run-log", "none"],
      queryFn: () => fetchRunLog(client, queryClient, companyId!, runId),
      enabled: connected && Boolean(companyId),
    })),
  });
}

/** Records that the owner opened a finished run (the run's page and its task's page call it). */
export function useMarkRunSeen() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: { company_id: CompanyId; run_id: RunId }) =>
      (await client.rpc("runs.mark_seen", params)).run,
    onSuccess: (run, params) => {
      queryClient.setQueryData<Run>(queryKeys.run(params.company_id, run.id), run);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.runsAll(params.company_id),
      });
    },
  });
}

/**
 * Marks each failed run in `runs` that has not been seen: the owner opened it, or the task it
 * belongs to. It changes nothing else and wakes nothing (plan/07 §2). At most one call is in
 * flight per run. A run that was marked, or that the computer refused to mark (any answer but
 * `internal`), is never asked again. A call that got no answer, or `internal`, is tried again
 * only when the connection comes back or the page is looked at again (focus or visibility):
 * never on a timer, and never because the page drew itself again. A computer below
 * SEEN_MARK_API_LEVEL has no seen mark, so nothing is sent to it.
 */
export function useMarkFailedRunsSeen(
  companyId: CompanyId | null,
  runs: readonly Run[] | undefined,
) {
  const { connection } = useApi();
  const { mutateAsync } = useMarkRunSeen();
  const inFlight = useRef(new Set<string>());
  /** Marked, or refused by the computer: never asked again. */
  const settled = useRef(new Set<string>());
  /** The call failed without a refusal: it waits for the connection or a new look. */
  const failed = useRef(new Set<string>());
  const [lookedAgain, setLookedAgain] = useState(0);
  const connected = connection.state === "connected";
  const seenMark = hasSeenMark(connection.server);

  useEffect(() => {
    const again = () => {
      if (document.visibilityState === "visible") setLookedAgain((n) => n + 1);
    };
    window.addEventListener("focus", again);
    document.addEventListener("visibilitychange", again);
    return () => {
      window.removeEventListener("focus", again);
      document.removeEventListener("visibilitychange", again);
    };
  }, []);

  // Back online, or looked at again: the runs whose call failed may be tried once more.
  useEffect(() => {
    failed.current.clear();
  }, [connected, lookedAgain]);

  useEffect(() => {
    if (!companyId || !runs || !connected || !seenMark) return;
    for (const run of runs) {
      if (run.status !== "failed" || run.seen_at != null) continue;
      const id = run.id;
      if (inFlight.current.has(id) || settled.current.has(id) || failed.current.has(id)) continue;
      inFlight.current.add(id);
      // One promise per call: callbacks handed to `mutate` run only for the last of several calls
      // made in a row, which would leave the other runs in flight for ever.
      void mutateAsync({ company_id: companyId, run_id: id })
        .then(
          () => settled.current.add(id),
          (error: unknown) =>
            (isApiError(error) && error.code !== "internal" ? settled : failed).current.add(id),
        )
        .finally(() => inFlight.current.delete(id));
    }
  }, [companyId, runs, connected, seenMark, mutateAsync, lookedAgain]);
}

export function useCancelRun() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: { company_id: CompanyId; run_id: RunId }) =>
      client.rpc("runs.cancel", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.run(params.company_id, params.run_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.runsAll(params.company_id),
      });
    },
  });
}

export function useActivity(companyId: CompanyId | null, limit = 50) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery({
    queryKey: companyId
      ? queryKeys.activity(companyId, limit)
      : ["activity", "none"],
    queryFn: async () =>
      (await client.rpc("activity.list", { company_id: companyId!, limit })).activity,
    placeholderData: (previousData, previousQuery) => {
      if (!companyId || !previousQuery) return undefined;
      return previousQuery.queryKey[0] === "activity" &&
        previousQuery.queryKey[1] === companyId
        ? previousData
        : undefined;
    },
    enabled: connected && Boolean(companyId),
  });
}

// Memory
//
// Every memory hook takes an optional `agentId`: with it, the hook works on that agent's own
// memory (`plan/14`, sent as `agent_id`); without it, on company memory.

export function useMemoryPages(
  companyId: CompanyId | null,
  folder?: string,
  agentId?: AgentId | null,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<MemoryPageInfo[]>({
    queryKey: companyId
      ? queryKeys.memoryPages(companyId, folder, agentId)
      : ["memory-pages", "none"],
    queryFn: async () =>
      (
        await client.rpc("memory.list", {
          company_id: companyId!,
          ...scopeParams(agentId),
          ...(folder ? { folder } : {}),
        })
      ).pages,
    enabled: connected && Boolean(companyId),
  });
}

export function useMemoryPage(
  companyId: CompanyId | null,
  path: string | null,
  agentId?: AgentId | null,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<MemoryPage>({
    queryKey:
      companyId && path
        ? queryKeys.memoryPage(companyId, path, agentId)
        : ["memory-page", "none"],
    queryFn: async () =>
      (
        await client.rpc("memory.read", {
          company_id: companyId!,
          ...scopeParams(agentId),
          path: path!,
        })
      ).page,
    enabled: connected && Boolean(companyId) && Boolean(path),
  });
}

export function useMemorySearch(
  companyId: CompanyId | null,
  query: string,
  options?: { limit?: number; agentId?: AgentId | null },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const trimmed = query.trim();
  const limit = options?.limit ?? 50;
  const agentId = options?.agentId ?? null;
  return useQuery<MemorySearchHit[]>({
    queryKey:
      companyId && trimmed
        ? queryKeys.memorySearch(companyId, trimmed, agentId)
        : ["memory-search", "none"],
    queryFn: async () =>
      (
        await client.rpc("memory.search", {
          company_id: companyId!,
          ...scopeParams(agentId),
          query: trimmed,
          limit,
        })
      ).hits,
    enabled: connected && Boolean(companyId) && trimmed.length > 0,
  });
}

export function useMemoryChanges(
  companyId: CompanyId | null,
  options?: number | { limit?: number; path?: string | null; agentId?: AgentId | null },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const limit =
    typeof options === "number" ? options : (options?.limit ?? 50);
  const path =
    typeof options === "object" && options !== null
      ? (options.path?.trim() || null)
      : null;
  const agentId = typeof options === "object" && options !== null ? (options.agentId ?? null) : null;

  return useInfiniteQuery<MemoryChangesResult>({
    queryKey: companyId
      ? queryKeys.memoryChanges(companyId, limit, path, agentId)
      : ["memory-changes", "none"],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      client.rpc("memory.changes", {
        company_id: companyId!,
        ...scopeParams(agentId),
        limit,
        ...(path ? { path } : {}),
        ...(typeof pageParam === "string" ? { before: pageParam } : {}),
      }),
    getNextPageParam: (lastPage) => lastPage.next_before ?? undefined,
    enabled: connected && Boolean(companyId),
  });
}

export function useMemoryChangeDiff(
  companyId: CompanyId | null,
  changeId: string | null,
  agentId?: AgentId | null,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<MemoryChangeDiffResult>({
    queryKey:
      companyId && changeId
        ? queryKeys.memoryChangeDiff(companyId, changeId, agentId)
        : ["memory-change-diff", "none"],
    queryFn: async () =>
      client.rpc("memory.change_diff", {
        company_id: companyId!,
        ...scopeParams(agentId),
        change_id: changeId!,
      }),
    enabled: connected && Boolean(companyId) && Boolean(changeId),
  });
}

export function useMemoryProposals(companyId: CompanyId | null, agentId?: AgentId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<MemoryProposal[]>({
    queryKey: companyId
      ? queryKeys.memoryProposals(companyId, agentId)
      : ["memory-proposals", "none"],
    queryFn: async () =>
      (
        await client.rpc("memory.proposals", {
          company_id: companyId!,
          ...scopeParams(agentId),
        })
      ).proposals,
    enabled: connected && Boolean(companyId),
  });
}

/**
 * The pages of one agent's own memory (`plan/14`), for its page. An agent in the team with no
 * memory of its own is an error (`invalid`), not asked again: `data` stays a page list or nothing,
 * as `useMemoryPages` keeps it under the same key. Pass `enabled: false` below
 * `INDEPENDENT_API_LEVEL`, where `agent_id` would not be understood.
 */
export function useAgentMemoryPages(
  companyId: CompanyId | null,
  agentId: AgentId | null,
  enabled: boolean,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<MemoryPageInfo[]>({
    queryKey:
      companyId && agentId
        ? queryKeys.memoryPages(companyId, undefined, agentId)
        : ["memory-pages", "none"],
    queryFn: async () =>
      (await client.rpc("memory.list", { company_id: companyId!, agent_id: agentId! })).pages,
    retry: (count, err) => !(isApiError(err) && err.code === "invalid") && count < 1,
    enabled: enabled && connected && Boolean(companyId) && Boolean(agentId),
  });
}

/** Proposals per agent, in the order asked, with whether all answered and a retry of the failed. */
export interface AgentsProposals {
  byAgent: (MemoryProposal[] | undefined)[];
  ready: boolean;
  failed: boolean;
  retry: () => void;
}

// Module-level, so the combined result keeps its identity while the answers do not change.
function combineProposals(results: UseQueryResult<MemoryProposal[]>[]): AgentsProposals {
  return {
    byAgent: results.map((q) => q.data),
    ready: results.every((q) => q.data !== undefined || q.isError),
    failed: results.some((q) => q.isError && q.data === undefined),
    retry: () => {
      for (const q of results) if (q.isError) void q.refetch();
    },
  };
}

/**
 * The proposals waiting in the own memory of each of these agents (agents that work on their
 * own), one call per agent, for Home's count (`plan/14` §4).
 */
export function useAgentsMemoryProposals(
  companyId: CompanyId | null,
  agentIds: AgentId[],
): AgentsProposals {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQueries({
    queries: agentIds.map((agentId) => ({
      queryKey: companyId
        ? queryKeys.memoryProposals(companyId, agentId)
        : ["memory-proposals", "none", agentId],
      queryFn: async () =>
        (
          await client.rpc("memory.proposals", {
            company_id: companyId!,
            agent_id: agentId,
          })
        ).proposals,
      enabled: connected && Boolean(companyId),
    })),
    combine: combineProposals,
  });
}

export function useWriteMemoryPage() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: MemoryWriteParams) =>
      client.rpc("memory.write", params),
    onSuccess: (result, params) => {
      const heading = params.content
        .split(/\r?\n/)
        .find((line) => line.startsWith("# ") && line.slice(2).trim().length > 0);
      const fallbackTitle =
        params.path
          .split("/")
          .pop()
          ?.replace(/\.md$/i, "") || params.path;
      const derivedTitle = heading ? heading.slice(2).trim() : fallbackTitle;
      const pageKey = queryKeys.memoryPage(params.company_id, params.path, params.agent_id);
      queryClient.setQueryData<MemoryPage>(pageKey, (prev) => ({
        path: params.path,
        title: derivedTitle,
        content: params.content,
        revision: result.revision,
        changed_at: result.change.changed
          ? result.change.changed_at
          : (prev?.changed_at ?? result.change.changed_at),
        changed_by: result.change.changed
          ? {
              id: result.change.author_id,
              name: result.change.author_name,
            }
          : (prev?.changed_by ?? {
              id: result.change.author_id,
              name: result.change.author_name,
            }),
      }));
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: pageKey,
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryChangesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memorySearchAll(params.company_id, params.agent_id),
      });
    },
  });
}

export function useDeleteMemoryPage() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: MemoryDeleteParams) =>
      (await client.rpc("memory.delete", params)).change,
    onSuccess: (_change, params) => {
      queryClient.removeQueries({
        queryKey: queryKeys.memoryPage(params.company_id, params.path, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryChangesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memorySearchAll(params.company_id, params.agent_id),
      });
    },
  });
}

export function useUndoMemoryChange() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: MemoryUndoParams) =>
      (await client.rpc("memory.undo", params)).change,
    onSuccess: (_change, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPageAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryChangesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memorySearchAll(params.company_id, params.agent_id),
      });
    },
  });
}

export function useApproveMemoryProposal() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: MemoryApproveParams) =>
      (await client.rpc("memory.approve", params)).change,
    onSuccess: (_change, params) => {
      const proposalsKey = queryKeys.memoryProposals(params.company_id, params.agent_id);
      queryClient.setQueryData<MemoryProposal[]>(proposalsKey, (prev) =>
        prev ? prev.filter((p) => p.id !== params.proposal_id) : prev,
      );
      void queryClient.invalidateQueries({ queryKey: proposalsKey });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPageAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryChangesAll(params.company_id, params.agent_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memorySearchAll(params.company_id, params.agent_id),
      });
    },
  });
}

export function useRejectMemoryProposal() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: MemoryRejectParams) =>
      client.rpc("memory.reject", params),
    onSuccess: (_res, params) => {
      const proposalsKey = queryKeys.memoryProposals(params.company_id, params.agent_id);
      queryClient.setQueryData<MemoryProposal[]>(proposalsKey, (prev) =>
        prev ? prev.filter((p) => p.id !== params.proposal_id) : prev,
      );
      void queryClient.invalidateQueries({ queryKey: proposalsKey });
    },
  });
}

// Approvals

/**
 * `pending` is the owner's inbox. `all` is every approval, newest first (the decided history
 * is the part of it that is not pending). Both are live lists, see `applyApprovalToLists`.
 */
export function useApprovals(
  companyId: CompanyId | null,
  status: "pending" | "all",
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Approval[]>({
    queryKey: companyId
      ? queryKeys.approvals(companyId, status)
      : ["approvals", "none"],
    queryFn: async () =>
      (
        await client.rpc("approvals.list", {
          company_id: companyId!,
          ...(status === "pending" ? { status: "pending" as const } : {}),
          limit: status === "pending" ? 500 : 200,
        })
      ).approvals,
    enabled: connected && Boolean(companyId),
  });
}

export function useApproval(
  companyId: CompanyId | null,
  approvalId: string | null,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Approval>({
    queryKey:
      companyId && approvalId
        ? queryKeys.approval(companyId, approvalId)
        : ["approval", "none"],
    queryFn: async () =>
      (
        await client.rpc("approvals.get", {
          company_id: companyId!,
          approval_id: approvalId!,
        })
      ).approval,
    enabled: connected && Boolean(companyId) && Boolean(approvalId),
  });
}

export function useDecideApproval() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ApprovalsDecideParams) =>
      (await client.rpc("approvals.decide", params)).approval,
    onSuccess: (approval, params) => {
      queryClient.setQueryData(
        queryKeys.approval(params.company_id, approval.id),
        approval,
      );
      void queryClient.invalidateQueries({
        queryKey: queryKeys.approvalsAll(params.company_id),
      });
    },
    onError: (_error, params) => {
      // "Already decided" and "not found" mean this screen is out of date.
      void queryClient.invalidateQueries({
        queryKey: queryKeys.approvalsAll(params.company_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.approval(params.company_id, params.approval_id),
      });
    },
  });
}

// Budgets, costs and subscription usage

export function useBudgets(companyId: CompanyId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<BudgetsListResult>({
    queryKey: companyId ? queryKeys.budgets(companyId) : ["budgets", "none"],
    queryFn: async () =>
      client.rpc("budgets.list", { company_id: companyId! }),
    enabled: connected && Boolean(companyId),
  });
}

function invalidateAfterBudgetChange(
  queryClient: ReturnType<typeof useQueryClient>,
  companyId: CompanyId,
) {
  void queryClient.invalidateQueries({ queryKey: queryKeys.budgets(companyId) });
  void queryClient.invalidateQueries({
    queryKey: queryKeys.budgetIncidents(companyId),
  });
  // A changed budget releases or holds agents.
  void queryClient.invalidateQueries({ queryKey: queryKeys.agents(companyId) });
  void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
}

export function useSetBudget() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: BudgetsSetParams) =>
      (await client.rpc("budgets.set", params)).budget,
    onSuccess: (_budget, params) =>
      invalidateAfterBudgetChange(queryClient, params.company_id),
  });
}

export function useDeleteBudget() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: BudgetsDeleteParams) =>
      client.rpc("budgets.delete", params),
    onSuccess: (_res, params) =>
      invalidateAfterBudgetChange(queryClient, params.company_id),
  });
}

export function useAcknowledgeSpendFault() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: BudgetsAcknowledgeFaultParams) =>
      client.rpc("budgets.acknowledge_fault", params),
    onSuccess: (_res, params) => {
      queryClient.setQueryData<BudgetsListResult>(
        queryKeys.budgets(params.company_id),
        (prev) => (prev ? { budgets: prev.budgets } : prev),
      );
      invalidateAfterBudgetChange(queryClient, params.company_id);
    },
    onError: (_err, params) => {
      // Conflict means another device already cleared it: refresh to match the server.
      invalidateAfterBudgetChange(queryClient, params.company_id);
    },
  });
}

export function useBudgetIncidents(
  companyId: CompanyId | null,
  pageSize = 25,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useInfiniteQuery<BudgetsIncidentsResult>({
    queryKey: companyId
      ? queryKeys.budgetIncidents(companyId)
      : ["budget-incidents", "none"],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      client.rpc("budgets.incidents", {
        company_id: companyId!,
        limit: pageSize,
        ...(typeof pageParam === "string" ? { before: pageParam } : {}),
      }),
    getNextPageParam: (lastPage) => lastPage.next_before ?? undefined,
    enabled: connected && Boolean(companyId),
  });
}

export function useCostsSummary(
  companyId: CompanyId | null,
  range: { from: number; to: number },
  groupBy: CostGroup,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<CostSummaryRow[]>({
    queryKey: companyId
      ? queryKeys.costs(companyId, range.from, range.to, groupBy)
      : ["costs", "none"],
    queryFn: async () =>
      (
        await client.rpc("costs.summary", {
          company_id: companyId!,
          from: range.from,
          to: range.to,
          group_by: groupBy,
        })
      ).rows,
    enabled: connected && Boolean(companyId),
  });
}

/**
 * What each task has cost, in one call (`costs.by_task`). Asked only of a computer that has it
 * (TASK_COSTS_API_LEVEL); an older one gives no rows, so the list leaves the cost out.
 */
export function useTaskCosts(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const available = hasTaskCosts(connection.server);
  return useQuery<TaskCostRow[]>({
    queryKey: companyId ? queryKeys.taskCosts(companyId) : ["task-costs", "none"],
    queryFn: async () =>
      (await client.rpc("costs.by_task", { company_id: companyId! })).rows,
    enabled: connected && available && Boolean(companyId),
  });
}

export function useUsageWindows() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<UsageWindow[]>({
    queryKey: queryKeys.usageWindows(),
    queryFn: async () => (await client.rpc("usage.windows")).windows,
    enabled: connected,
  });
}

export function useClearUsageWindow() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: UsageClearParams) =>
      (await client.rpc("usage.clear", params)).windows,
    onSuccess: (windows) => {
      queryClient.setQueryData<UsageWindow[]>(queryKeys.usageWindows(), windows);
      void queryClient.invalidateQueries({ queryKey: queryKeys.usageWindows() });
      // Usage is install-wide, so agents in any company may be released.
      void queryClient.invalidateQueries({ queryKey: ["agents"] });
      void queryClient.invalidateQueries({ queryKey: ["agent"] });
    },
    onError: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.usageWindows() });
    },
  });
}

/** Active install-wide adapter cooldowns (`plan/32`, API level 33). */
export function useFallbackCooldowns() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const supported = hasFallbackModels(connection.server);
  return useQuery<AdapterCooldown[]>({
    queryKey: queryKeys.fallbackCooldowns(),
    queryFn: async () => (await client.rpc("fallback.cooldowns")).cooldowns,
    enabled: connected && supported,
  });
}

/** Clears an adapter cooldown ("Try primary now", local only; `plan/32`). */
export function useClearFallbackCooldown() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: FallbackClearCooldownParams) =>
      (await client.rpc("fallback.clear_cooldown", params)).cooldowns,
    onSuccess: (cooldowns) => {
      queryClient.setQueryData<AdapterCooldown[]>(queryKeys.fallbackCooldowns(), cooldowns);
      void queryClient.invalidateQueries({ queryKey: queryKeys.fallbackCooldowns() });
      void queryClient.invalidateQueries({ queryKey: ["agents"] });
      void queryClient.invalidateQueries({ queryKey: ["agent"] });
    },
    onError: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.fallbackCooldowns() });
    },
  });
}

// Agent tools (harnesses)

/**
 * The agent tools of the computer. Only asked of a computer that has them (HARNESS_API_LEVEL);
 * `data` is undefined on an older one. While an install runs, the list is asked every second so
 * its output streams in.
 */
export function useHarnesses() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const supported = hasHarnesses(connection.server);
  return useQuery<HarnessInfo[]>({
    queryKey: queryKeys.harnesses(),
    queryFn: async () => (await client.rpc("harness.list")).harnesses,
    enabled: connected && supported,
    refetchInterval: (query) =>
      query.state.data?.some((h) => h.install.run?.state === "running") ? 1_000 : false,
  });
}

/** What a connect, a disconnect or an install answered: the tool's row, and a notice in words. */
export interface HarnessAnswer {
  harness: HarnessInfo;
  notice?: string | null;
}

function useHarnessMutation<P>(call: (params: P) => Promise<HarnessAnswer>) {
  const queryClient = useQueryClient();
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: queryKeys.harnesses() });
    void queryClient.invalidateQueries({ queryKey: ["harness-waiting"] });
    // Whether agents wait changes with a connection.
    void queryClient.invalidateQueries({ queryKey: ["agents"] });
  };
  return useMutation({
    mutationFn: call,
    onSuccess: (answer) => {
      queryClient.setQueryData<HarnessInfo[]>(queryKeys.harnesses(), (prev) =>
        prev?.map((h) => (h.harness === answer.harness.harness ? answer.harness : h)),
      );
      refresh();
    },
    onError: refresh,
  });
}

/** Runs the program's `--version` and sign-in status. Changes nothing. */
export function useCheckHarness() {
  const { client } = useApi();
  return useHarnessMutation<HarnessConnectParams>((params) => client.rpc("harness.check", params));
}

export function useConnectHarness() {
  const { client } = useApi();
  return useHarnessMutation<HarnessConnectParams>((params) => client.rpc("harness.connect", params));
}

export function useDisconnectHarness() {
  const { client } = useApi();
  return useHarnessMutation<HarnessParams>((params) => client.rpc("harness.disconnect", params));
}

/** `confirm` is the exact command the owner was shown; the computer refuses an install without it. */
export function useInstallHarness() {
  const { client } = useApi();
  return useHarnessMutation<HarnessInstallParams>((params) => client.rpc("harness.install", params));
}

/**
 * How many runs wait for each agent whose tool is not connected (Home's card). Asked only of a
 * computer that has agent tools, and only while some tool of this company's agents is not
 * connected; it is asked again every 15 seconds then.
 */
export function useHarnessWaiting(companyId: CompanyId | null, enabled: boolean) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<HarnessWaiting[]>({
    queryKey: companyId ? queryKeys.harnessWaiting(companyId) : ["harness-waiting", "none"],
    queryFn: async () => (await client.rpc("harness.waiting", { company_id: companyId! })).agents,
    enabled: Boolean(companyId) && connected && enabled && hasHarnesses(connection.server),
    refetchInterval: 15_000,
  });
}

/**
 * Discovered or fallback model catalogs for connected harnesses (`plan/30`, API level 32).
 * Below MODEL_CATALOG_API_LEVEL, makes zero calls and returns undefined so callers fall back.
 */
export function useHarnessModels(harness?: AdapterKind, enabled = true) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const supported = harness !== "http" && harness !== "process";
  return useQuery<HarnessModels[]>({
    queryKey: queryKeys.harnessModels(harness),
    queryFn: async () => (await client.rpc("harness.models", harness ? { harness } : {})).catalogs,
    enabled: enabled && supported && connected && hasModelCatalog(connection.server),
  });
}

/** Refreshes one or all harness model catalogs on demand. */
export function useRefreshHarnessModels() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<HarnessModels[], unknown, AdapterKind | undefined>({
    mutationFn: async (harness) =>
      (await client.rpc("harness.models", { ...(harness ? { harness } : {}), refresh: true })).catalogs,
    onSuccess: (catalogs, harness) => {
      queryClient.setQueryData<HarnessModels[]>(queryKeys.harnessModels(harness), catalogs);
      void queryClient.invalidateQueries({ queryKey: queryKeys.harnessModelsAll() });
    },
  });
}

// Updates (`plan/10`)

/**
 * What the computer says about updating itself. Asked only of a computer that has it
 * (UPDATE_API_LEVEL); `data` stays undefined on an older one. The `update.changed` event keeps
 * it current, and a reconnect asks again.
 */
export function useUpdateStatus() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<UpdateStatus>({
    queryKey: queryKeys.updateStatus(),
    queryFn: async () => await client.rpc("update.status"),
    enabled: connected && hasUpdates(connection.server),
  });
}

function useUpdateCall<P>(call: (params: P) => Promise<UpdateStatus>) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: call,
    onSuccess: (status) => queryClient.setQueryData(queryKeys.updateStatus(), status),
  });
}

/** Asks the site now (`update.check`). */
export function useCheckForUpdate() {
  const { client } = useApi();
  return useUpdateCall<void>(() => client.rpc("update.check"));
}

/** Starts the update to the version that is available (`update.apply`): once per press. */
export function useApplyUpdate() {
  const { client } = useApi();
  return useUpdateCall<void>(() => client.rpc("update.apply"));
}

export function useSetUpdateMode() {
  const { client } = useApi();
  return useUpdateCall<UpdateMode>((mode) => client.rpc("update.set_mode", { mode }));
}

/** Marks the post-update "What's new" banner as seen for `version` (`update.dismiss_notes`). */
export function useDismissUpdateNotes() {
  const { client } = useApi();
  return useUpdateCall<string>((version) => client.rpc("update.dismiss_notes", { version }));
}

// Connectors

export function useConnectorPresets() {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<ConnectorPreset[]>({
    queryKey: queryKeys.connectorPresets(),
    queryFn: async () => (await client.rpc("connectors.presets")).presets,
    enabled: connected,
    staleTime: 5 * 60_000,
  });
}

export function useConnectors(companyId: CompanyId | null) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<Connector[]>({
    queryKey: companyId ? queryKeys.connectors(companyId) : ["connectors", "none"],
    queryFn: async () =>
      (await client.rpc("connectors.list", { company_id: companyId! })).connectors,
    enabled: connected && Boolean(companyId),
  });
}

export interface ConnectorFilter {
  connector_id?: ConnectorId;
  agent_id?: AgentId;
}

export function useConnectorGrants(
  companyId: CompanyId | null,
  filter: ConnectorFilter = {},
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useQuery<ConnectorGrant[]>({
    queryKey: companyId
      ? queryKeys.connectorGrants(companyId, filter)
      : ["connector-grants", "none"],
    queryFn: async () =>
      (await client.rpc("connectors.grants", { company_id: companyId!, ...filter })).grants,
    enabled: connected && Boolean(companyId),
  });
}

export function useConnectorCalls(
  companyId: CompanyId | null,
  filter: ConnectorFilter = {},
  pageSize = 20,
) {
  const { client } = useApi();
  const connected = useIsConnected();
  return useInfiniteQuery<ConnectorsCallsResult>({
    queryKey: companyId
      ? queryKeys.connectorCalls(companyId, filter)
      : ["connector-calls", "none"],
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) =>
      client.rpc("connectors.calls", {
        company_id: companyId!,
        limit: pageSize,
        ...filter,
        ...(typeof pageParam === "string" ? { before: pageParam } : {}),
      }),
    getNextPageParam: (lastPage) => lastPage.next_before ?? undefined,
    enabled: connected && Boolean(companyId),
  });
}

export type { ConnectorCall };

function invalidateConnectors(
  queryClient: ReturnType<typeof useQueryClient>,
  companyId: CompanyId,
) {
  void queryClient.invalidateQueries({ queryKey: queryKeys.connectors(companyId) });
  void queryClient.invalidateQueries({ queryKey: queryKeys.connectorGrantsAll(companyId) });
  void queryClient.invalidateQueries({ queryKey: queryKeys.approvalsAll(companyId) });
}

export function useCreateConnector() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsCreateParams) =>
      (await client.rpc("connectors.create", params)).connector,
    onSuccess: (_connector, params) => invalidateConnectors(queryClient, params.company_id),
  });
}

export function useUpdateConnector() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsUpdateParams) =>
      (await client.rpc("connectors.update", params)).connector,
    onSuccess: (connector, params) => {
      queryClient.setQueryData<Connector[]>(queryKeys.connectors(params.company_id), (prev) =>
        prev ? prev.map((c) => (c.id === connector.id ? connector : c)) : prev,
      );
      return invalidateConnectors(queryClient, params.company_id);
    },
  });
}

export function useSetConnectorCredential() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsSetCredentialParams) =>
      (await client.rpc("connectors.set_credential", params)).connector,
    onSuccess: (_connector, params) => invalidateConnectors(queryClient, params.company_id),
  });
}

export function useSetToolApproval() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsSetToolApprovalParams) =>
      (await client.rpc("connectors.set_tool_approval", params)).connector,
    onSuccess: (connector, params) => {
      queryClient.setQueryData<Connector[]>(queryKeys.connectors(params.company_id), (prev) =>
        prev ? prev.map((c) => (c.id === connector.id ? connector : c)) : prev,
      );
      return invalidateConnectors(queryClient, params.company_id);
    },
  });
}

export function useDeleteConnector() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsDeleteParams) =>
      client.rpc("connectors.delete", params),
    onSuccess: (_res, params) => invalidateConnectors(queryClient, params.company_id),
  });
}

export function useTestConnector() {
  const { client } = useApi();
  return useMutation<ConnectorTestResult, unknown, ConnectorsTestParams>({
    mutationFn: async (params) => client.rpc("connectors.test", params),
  });
}

export function useGrantConnector() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsGrantParams) =>
      (await client.rpc("connectors.grant", params)).grant,
    onSuccess: (_grant, params) => invalidateConnectors(queryClient, params.company_id),
  });
}

export function useRevokeConnector() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ConnectorsRevokeParams) =>
      client.rpc("connectors.revoke", params),
    onSuccess: (_res, params) => invalidateConnectors(queryClient, params.company_id),
  });
}

// Composio (`plan/11`)

export function useComposioStatus() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<ComposioStatus>({
    queryKey: queryKeys.composioStatus(),
    queryFn: async () => await client.rpc("composio.status"),
    enabled: connected && hasComposio(connection.server),
  });
}

export function useComposioCliStatus() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const enabled = connected && hasComposioCli(connection.server);
  return useQuery<ComposioCliStatus>({
    queryKey: queryKeys.composioCli(),
    queryFn: async () => await client.rpc("composio.cli_status"),
    enabled,
    refetchInterval: (query) => {
      const phase = query.state.data?.phase;
      return phase === "waiting" || phase === "installing" ? 2_000 : false;
    },
  });
}

function invalidateCli(queryClient: ReturnType<typeof useQueryClient>) {
  void queryClient.invalidateQueries({ queryKey: queryKeys.composioCli() });
}

export function useComposioCliLogin() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioCliStatus, unknown, void>({
    mutationFn: async () => await client.rpc("composio.cli_login"),
    onSuccess: (status) => {
      queryClient.setQueryData(queryKeys.composioCli(), status);
    },
  });
}

export function useComposioCliLogout() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioCliStatus, unknown, void>({
    mutationFn: async () => await client.rpc("composio.cli_logout"),
    onSuccess: (status) => {
      queryClient.setQueryData(queryKeys.composioCli(), status);
      invalidateCli(queryClient);
    },
  });
}

export function useComposioCliInstall() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioCliStatus, unknown, ComposioCliInstallParams>({
    mutationFn: async (params) => await client.rpc("composio.cli_install", params),
    onSuccess: (status) => {
      queryClient.setQueryData(queryKeys.composioCli(), status);
    },
  });
}

export function useSetComposioKey() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioSetKeyResult, unknown, ComposioSetKeyParams>({
    mutationFn: async (params) => await client.rpc("composio.set_key", params),
    onSuccess: (res) => {
      queryClient.setQueryData<ComposioStatus>(queryKeys.composioStatus(), res.status);
      void queryClient.invalidateQueries({ queryKey: ["composio-toolkits"] });
    },
  });
}

export function useRemoveComposioKey() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioStatus, unknown, void>({
    mutationFn: async () => await client.rpc("composio.remove_key"),
    onSuccess: (status) => {
      queryClient.setQueryData<ComposioStatus>(queryKeys.composioStatus(), status);
      void queryClient.invalidateQueries({ queryKey: ["composio-toolkits"] });
    },
  });
}

export function useTestComposioKey() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioTestKeyResult, unknown, void>({
    mutationFn: async () => await client.rpc("composio.test_key"),
    onSuccess: (res) => {
      queryClient.setQueryData<ComposioStatus>(queryKeys.composioStatus(), res.status);
    },
  });
}

export function useComposioToolkits(search: string, enabled = true) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const trimmed = search.trim();
  return useQuery<ComposioToolkit[]>({
    queryKey: queryKeys.composioToolkits(trimmed),
    queryFn: async () =>
      (
        await client.rpc("composio.toolkits", {
          ...(trimmed ? { search: trimmed } : {}),
        })
      ).toolkits,
    enabled: connected && hasComposio(connection.server) && enabled,
    staleTime: 60_000,
  });
}

export function useComposioAccounts(companyId: CompanyId | null, refresh = false) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<ComposioAccountsResult>({
    queryKey: companyId
      ? queryKeys.composioAccounts(companyId, refresh)
      : ["composio-accounts", "none"],
    queryFn: async () =>
      await client.rpc("composio.accounts", {
        company_id: companyId!,
        ...(refresh ? { refresh: true } : {}),
      }),
    enabled: connected && hasComposio(connection.server) && Boolean(companyId),
  });
}

export function useConnectComposio() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioConnectResult, unknown, ComposioConnectParams>({
    mutationFn: async (params) => await client.rpc("composio.connect", params),
    onSuccess: (_res, params) => {
      invalidateConnectors(queryClient, params.company_id);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.composioAccountsAll(params.company_id),
      });
    },
  });
}

export function useImportComposio() {
  const { client, activeCompanyId } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioImportResult, unknown, ComposioImportParams | undefined>({
    mutationFn: async (params) => await client.rpc("composio.import", params ?? {}),
    onSuccess: (_res, params) => {
      const cid = params?.company_id ?? activeCompanyId;
      if (cid) {
        invalidateConnectors(queryClient, cid);
        void queryClient.invalidateQueries({
          queryKey: queryKeys.composioAccountsAll(cid),
        });
      }
    },
  });
}

export function useDisconnectComposio() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ComposioDisconnectParams) =>
      (await client.rpc("composio.disconnect", params)).connector,
    onSuccess: (_connector, params) => {
      invalidateConnectors(queryClient, params.company_id);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.composioAccountsAll(params.company_id),
      });
    },
  });
}

export function useComposioToolkitTools(
  companyId: CompanyId | null,
  connectorId: ConnectorId | null,
  search = "",
  enabled = true,
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const trimmed = search.trim();
  return useQuery<ComposioToolkitToolsResult>({
    queryKey:
      companyId && connectorId
        ? queryKeys.composioToolkitTools(companyId, connectorId, trimmed)
        : ["composio-toolkit-tools", "none"],
    queryFn: async () =>
      await client.rpc("composio.toolkit_tools", {
        company_id: companyId!,
        connector_id: connectorId!,
        ...(trimmed ? { search: trimmed } : {}),
      }),
    enabled:
      connected &&
      hasComposio(connection.server) &&
      Boolean(companyId) &&
      Boolean(connectorId) &&
      enabled,
  });
}

export function useUpdateComposioVersion() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (params: ComposioUpdateVersionParams) =>
      (await client.rpc("composio.update_version", params)).connector,
    onSuccess: (_connector, params) => {
      invalidateConnectors(queryClient, params.company_id);
      void queryClient.invalidateQueries({
        queryKey: ["composio-toolkit-tools", params.company_id, params.connector_id],
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.composioAccountsAll(params.company_id),
      });
    },
  });
}

// Composio triggers (`plan/11` §6, API level 12)

/** Turns trigger events on or off for this computer. Only on the computer itself. */
export function useSetComposioTriggers() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ComposioStatus, unknown, { on: boolean }>({
    mutationFn: async (params) => await client.rpc("composio.set_triggers", params),
    onSuccess: (status) => {
      queryClient.setQueryData<ComposioStatus>(queryKeys.composioStatus(), status);
    },
  });
}

/** Every trigger of the company; filter by connector in the caller. */
export function useTriggers(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<Trigger[]>({
    queryKey: companyId ? queryKeys.triggers(companyId) : ["triggers", "none"],
    queryFn: async () =>
      (await client.rpc("triggers.list", { company_id: companyId! })).triggers,
    enabled: connected && hasTriggers(connection.server) && Boolean(companyId),
  });
}

export function useTriggerEvents(companyId: CompanyId | null, triggerId: string | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<TriggerEvent[]>({
    queryKey: companyId
      ? queryKeys.triggerEvents(companyId, triggerId)
      : ["trigger-events", "none"],
    queryFn: async () =>
      (
        await client.rpc("triggers.events", {
          company_id: companyId!,
          ...(triggerId ? { trigger_id: triggerId } : {}),
          limit: 50,
        })
      ).events,
    enabled: connected && hasTriggers(connection.server) && Boolean(companyId),
  });
}

export function useTriggerTypes(
  companyId: CompanyId | null,
  connectorId: ConnectorId | null,
  enabled: boolean,
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<TriggerType[]>({
    queryKey:
      companyId && connectorId
        ? queryKeys.triggerTypes(companyId, connectorId)
        : ["trigger-types", "none"],
    queryFn: async () =>
      (
        await client.rpc("triggers.types", {
          company_id: companyId!,
          connector_id: connectorId!,
        })
      ).types,
    enabled:
      connected &&
      hasTriggers(connection.server) &&
      Boolean(companyId) &&
      Boolean(connectorId) &&
      enabled,
    staleTime: 60_000,
  });
}

function upsertTrigger(
  queryClient: ReturnType<typeof useQueryClient>,
  companyId: CompanyId,
  trigger: Trigger,
) {
  queryClient.setQueryData<Trigger[]>(queryKeys.triggers(companyId), (prev) => {
    if (!prev) return prev;
    return prev.some((t) => t.id === trigger.id)
      ? prev.map((t) => (t.id === trigger.id ? trigger : t))
      : [...prev, trigger];
  });
}

export function useCreateTrigger() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<TriggerResult, unknown, TriggersCreateParams>({
    mutationFn: async (params) => await client.rpc("triggers.create", params),
    onSuccess: (res, params) => upsertTrigger(queryClient, params.company_id, res.trigger),
  });
}

export function useUpdateTrigger() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<TriggerResult, unknown, TriggersUpdateParams>({
    mutationFn: async (params) => await client.rpc("triggers.update", params),
    onSuccess: (res, params) => upsertTrigger(queryClient, params.company_id, res.trigger),
  });
}

export function useDeleteTrigger() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<unknown, unknown, TriggersDeleteParams>({
    mutationFn: async (params) => await client.rpc("triggers.delete", params),
    onSuccess: (_res, params) => {
      queryClient.setQueryData<Trigger[]>(queryKeys.triggers(params.company_id), (prev) =>
        prev?.filter((t) => t.id !== params.trigger_id),
      );
    },
  });
}

// Routines (`plan/20`)

/** The company's routines, kept current by `routine.updated` and `routine.deleted`. */
export function useRoutines(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<Routine[]>({
    queryKey: companyId ? queryKeys.routines(companyId) : ["routines", "none"],
    queryFn: async () =>
      (await client.rpc("routines.list", { company_id: companyId! })).routines,
    enabled: connected && hasRoutines(connection.server) && Boolean(companyId),
  });
}

function upsertRoutine(
  queryClient: ReturnType<typeof useQueryClient>,
  companyId: CompanyId,
  routine: Routine,
) {
  queryClient.setQueryData<Routine[]>(queryKeys.routines(companyId), (prev) => {
    if (!prev) return prev;
    return prev.some((r) => r.id === routine.id)
      ? prev.map((r) => (r.id === routine.id ? routine : r))
      : [...prev, routine];
  });
}

function useRoutineMutation<P extends { company_id: CompanyId }, R extends { routine: Routine }>(
  call: (client: ReturnType<typeof useApi>["client"], params: P) => Promise<R>,
) {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<R, unknown, P>({
    mutationFn: async (params) => await call(client, params),
    onSuccess: (res, params) => upsertRoutine(queryClient, params.company_id, res.routine),
  });
}

export const useCreateRoutine = () =>
  useRoutineMutation((c, p: RoutinesCreateParams) => c.rpc("routines.create", p));
export const useUpdateRoutine = () =>
  useRoutineMutation((c, p: RoutinesUpdateParams) => c.rpc("routines.update", p));
export const usePauseRoutine = () =>
  useRoutineMutation((c, p: RoutineParams) => c.rpc("routines.pause", p));
export const useResumeRoutine = () =>
  useRoutineMutation((c, p: RoutineParams) => c.rpc("routines.resume", p));
export const useRunRoutineNow = () =>
  useRoutineMutation<RoutineParams, RoutineRunNowResult>((c, p) => c.rpc("routines.run_now", p));

export function useDeleteRoutine() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<unknown, unknown, RoutineParams>({
    mutationFn: async (params) => await client.rpc("routines.delete", params),
    onSuccess: (_res, params) => {
      queryClient.setQueryData<Routine[]>(queryKeys.routines(params.company_id), (prev) =>
        prev?.filter((r) => r.id !== params.routine_id),
      );
    },
  });
}

// Teams (`plan/22`)

/** The company's teams, kept current by `team.updated` and `team.deleted`. Empty below level 19. */
export function useTeams(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  const enabled = connected && hasTeams(connection.server) && Boolean(companyId);
  const query = useQuery<Team[]>({
    queryKey: companyId ? queryKeys.teams(companyId) : ["teams", "none"],
    queryFn: async () => (await client.rpc("teams.list", { company_id: companyId! })).teams,
    enabled,
  });
  return { ...query, enabled };
}

/**
 * The teams a task can be given to (plan/22 milestone 3): `undefined` below level 21, so the
 * assignee menus offer no team and send no team field to an older computer.
 */
export function useTaskTeams(companyId: CompanyId | null): Team[] | undefined {
  const { connection } = useApi();
  const teams = useTeams(companyId);
  return hasTeamTasks(connection.server) ? (teams.data ?? []) : undefined;
}

function upsertTeam(queryClient: ReturnType<typeof useQueryClient>, companyId: CompanyId, team: Team) {
  queryClient.setQueryData<Team[]>(queryKeys.teams(companyId), (prev) => {
    if (!prev) return prev;
    return prev.some((t) => t.id === team.id) ? prev.map((t) => (t.id === team.id ? team : t)) : [...prev, team];
  });
}

export function useCreateTeam() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<Team, unknown, TeamsCreateParams>({
    mutationFn: async (params) => (await client.rpc("teams.create", params)).team,
    onSuccess: (team, params) => upsertTeam(queryClient, params.company_id, team),
  });
}

export function useUpdateTeam() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<Team, unknown, TeamsUpdateParams>({
    mutationFn: async (params) => (await client.rpc("teams.update", params)).team,
    onSuccess: (team, params) => {
      upsertTeam(queryClient, params.company_id, team);
      // Its people's managers may have changed.
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(params.company_id) });
    },
  });
}

export function useDeleteTeam() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<unknown, unknown, TeamParams>({
    mutationFn: async (params) => await client.rpc("teams.delete", params),
    onSuccess: (_res, params) => {
      queryClient.setQueryData<Team[]>(queryKeys.teams(params.company_id), (prev) =>
        prev?.filter((t) => t.id !== params.team_id),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.teams(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.agents(params.company_id) });
    },
  });
}

// OpenRouter (`plan/15`)

/** Whether the install has an OpenRouter key. Asked only of a computer at OPENROUTER_API_LEVEL;
 * `openrouter.changed` keeps it current. */
export function useOpenRouterStatus() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<OpenRouterStatus>({
    queryKey: queryKeys.openRouterStatus(),
    queryFn: async () => await client.rpc("openrouter.status"),
    enabled: connected && hasOpenRouter(connection.server),
  });
}

function useOpenRouterMutation<R, P>(
  call: (params: P) => Promise<R>,
  statusOf: (result: R) => OpenRouterStatus,
) {
  const queryClient = useQueryClient();
  return useMutation<R, unknown, P>({
    mutationFn: call,
    onSuccess: (result) => {
      queryClient.setQueryData<OpenRouterStatus>(queryKeys.openRouterStatus(), statusOf(result));
      void queryClient.invalidateQueries({ queryKey: ["openrouter-waiting"] });
    },
  });
}

export function useSetOpenRouterKey() {
  const { client } = useApi();
  return useOpenRouterMutation<OpenRouterSetKeyResult, OpenRouterSetKeyParams>(
    async (params) => await client.rpc("openrouter.set_key", params),
    (result) => result.status,
  );
}

export function useRemoveOpenRouterKey() {
  const { client } = useApi();
  return useOpenRouterMutation<OpenRouterStatus, void>(
    async () => await client.rpc("openrouter.remove_key"),
    (status) => status,
  );
}

export function useTestOpenRouterKey() {
  const { client } = useApi();
  return useOpenRouterMutation<OpenRouterTestKeyResult, void>(
    async () => await client.rpc("openrouter.test_key"),
    (result) => result.status,
  );
}

// Chat-app bridge (`plan/35`, API level 40)

export function useChatBridgeStatus() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<ChatBridgeStatus>({
    queryKey: queryKeys.chatBridgeStatus(),
    queryFn: async () => await client.rpc("chat.status"),
    enabled: connected && hasChatBridge(connection.server),
  });
}

function useChatBridgeMutation<R, P>(
  call: (params: P) => Promise<R>,
  statusOf: (result: R) => ChatBridgeStatus | null,
) {
  const queryClient = useQueryClient();
  return useMutation<R, unknown, P>({
    mutationFn: call,
    onSuccess: (result) => {
      const next = statusOf(result);
      if (next) queryClient.setQueryData<ChatBridgeStatus>(queryKeys.chatBridgeStatus(), next);
    },
  });
}

export function useConfigureChatBridge() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatBridgeStatus, ChatConfigureParams>(
    async (params) => await client.rpc("chat.configure", params),
    (status) => status,
  );
}

export function useRemoveChatBridge() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatBridgeStatus, ChatPlatformParams>(
    async (params) => await client.rpc("chat.remove", params),
    (status) => status,
  );
}

export function useStartChatPair() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatPairStartResult, ChatPlatformParams>(
    async (params) => await client.rpc("chat.pair_start", params),
    (result) => result.status,
  );
}

export function useCancelChatPair() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatBridgeStatus, ChatPlatformParams>(
    async (params) => await client.rpc("chat.pair_cancel", params),
    (status) => status,
  );
}

export function useUnpairChatBridge() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatBridgeStatus, ChatPlatformParams>(
    async (params) => await client.rpc("chat.unpair", params),
    (status) => status,
  );
}

export function useSetChatOptions() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatBridgeStatus, ChatSetOptionsParams>(
    async (params) => await client.rpc("chat.set_options", params),
    (status) => status,
  );
}

export function useTestChatBridge() {
  const { client } = useApi();
  return useChatBridgeMutation<ChatTestResult, ChatPlatformParams>(
    async (params) => await client.rpc("chat.test", params),
    () => null,
  );
}

/**
 * The agents of a company that wait for the install's OpenRouter key, with their waiting runs
 * (Home's need). Empty while a key is set; asked again every 15 seconds while enabled.
 */
export function useOpenRouterWaiting(companyId: CompanyId | null, enabled: boolean) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<OpenRouterWaiting[]>({
    queryKey: companyId ? queryKeys.openRouterWaiting(companyId) : ["openrouter-waiting", "none"],
    queryFn: async () =>
      (await client.rpc("openrouter.waiting", { company_id: companyId! })).agents,
    enabled: Boolean(companyId) && connected && enabled && hasOpenRouter(connection.server),
    refetchInterval: 15_000,
  });
}

/** OpenRouter's model catalog (`plan/30`, API level 32). Gated on MODEL_CATALOG_API_LEVEL. */
export function useOpenRouterModels(enabled = true) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<OpenRouterModelsResult>({
    queryKey: queryKeys.openRouterModels(),
    queryFn: async () => await client.rpc("openrouter.models", {}),
    enabled: enabled && connected && hasModelCatalog(connection.server),
  });
}

/** Refreshes the OpenRouter model catalog on demand. */
export function useRefreshOpenRouterModels() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<OpenRouterModelsResult, unknown, void>({
    mutationFn: async () => await client.rpc("openrouter.models", { refresh: true }),
    onSuccess: (result) => {
      queryClient.setQueryData<OpenRouterModelsResult>(queryKeys.openRouterModels(), result);
    },
  });
}

// Inbox (`plan/29`)

/** The owner's Inbox items and counts, gated at INBOX_API_LEVEL. */
export function useInbox(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<InboxListResult>({
    queryKey: companyId ? queryKeys.inbox(companyId) : ["inbox", "none"],
    queryFn: async () =>
      await client.rpc("inbox.list", { company_id: companyId!, include_earlier: true }),
    enabled: connected && hasInbox(connection.server) && Boolean(companyId),
  });
}

export function useMarkInboxRead() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<InboxMarkReadResult, unknown, InboxMarkReadParams>({
    mutationFn: async (params) => await client.rpc("inbox.mark_read", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.runsAll(params.company_id) });
    },
  });
}

export function useMarkAllInboxRead() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<InboxMarkAllReadResult, unknown, InboxMarkAllReadParams>({
    mutationFn: async (params) => await client.rpc("inbox.mark_all_read", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.runsAll(params.company_id) });
    },
  });
}

export function useAnswerInbox() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<InboxAnswerResult, unknown, InboxAnswerParams>({
    mutationFn: async (params) => await client.rpc("inbox.answer", params),
    onSuccess: (res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(params.company_id) });
      if (res.task) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(params.company_id) });
        void queryClient.invalidateQueries({
          queryKey: queryKeys.task(params.company_id, res.task.id),
        });
        void queryClient.invalidateQueries({
          queryKey: queryKeys.taskComments(params.company_id, res.task.id),
        });
      }
    },
  });
}

/**
 * Marks unread Inbox items tied to a task or run read once when the owner opens that screen
 * (`plan/29` §2). Never starts, wakes, or retries anything.
 */
export function useMarkInboxReadForTarget(
  companyId: CompanyId | null,
  target: { task_id?: string; run_id?: string },
) {
  const { client, connection } = useApi();
  const queryClient = useQueryClient();
  const connected = useIsConnected();
  const sent = useRef<string | null>(null);
  const key = companyId ? `${companyId}:${target.task_id ?? ""}:${target.run_id ?? ""}` : null;

  useEffect(() => {
    if (!companyId || !connected || !hasInbox(connection.server) || !key) return;
    if (!target.task_id && !target.run_id) return;
    if (sent.current === key) return;
    sent.current = key;
    void client
      .rpc("inbox.mark_read", {
        company_id: companyId,
        ...(target.task_id ? { task_id: target.task_id } : {}),
        ...(target.run_id ? { run_id: target.run_id } : {}),
      })
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: queryKeys.inbox(companyId) });
      })
      .catch(() => {
        // Best effort: leaving unread is harmless.
      });
  }, [client, companyId, connected, connection.server, key, queryClient, target.run_id, target.task_id]);
}

// Personal Assistants (`plan/31`, API level 33)

export function useAssistantThreads(
  companyId: CompanyId | null,
  filter?: { agent_id?: AgentId; include_archived?: boolean },
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<ChatThreadSummary[]>({
    queryKey: companyId
      ? queryKeys.assistantThreads(companyId, filter)
      : ["assistant-threads", "none"],
    queryFn: async () => {
      const res = await client.rpc("assistants.list_threads", {
        company_id: companyId!,
        ...(filter?.agent_id ? { agent_id: filter.agent_id } : {}),
        ...(filter?.include_archived ? { include_archived: true } : {}),
      });
      return res.threads;
    },
    enabled: connected && hasAssistants(connection.server) && Boolean(companyId),
  });
}

export function useCreateAssistantThread() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<AssistantsCreateThreadResult, unknown, AssistantsCreateThreadParams>({
    mutationFn: async (params) => await client.rpc("assistants.create_thread", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<Task>(queryKeys.task(params.company_id, res.thread.id), res.thread);
      queryClient.setQueryData<TaskComment[]>(
        queryKeys.taskComments(params.company_id, res.thread.id),
        [res.comment],
      );
      void queryClient.invalidateQueries({
        queryKey: queryKeys.assistantThreadsAll(params.company_id),
      });
    },
  });
}

export function useSendAssistantMessage() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<AssistantsSendMessageResult, unknown, AssistantsSendMessageParams>({
    mutationFn: async (params) => await client.rpc("assistants.send_message", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<TaskComment[]>(
        queryKeys.taskComments(params.company_id, params.thread_id),
        (prev) => {
          if (!prev) return [res.comment];
          return prev.some((c) => c.id === res.comment.id) ? prev : [...prev, res.comment];
        },
      );
      void queryClient.invalidateQueries({
        queryKey: queryKeys.assistantThreadsAll(params.company_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.task(params.company_id, params.thread_id),
      });
    },
  });
}

export function useUpdateAssistantThread() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<AssistantsUpdateThreadResult, unknown, AssistantsUpdateThreadParams>({
    mutationFn: async (params) => await client.rpc("assistants.update_thread", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<Task>(queryKeys.task(params.company_id, res.thread.id), res.thread);
      void queryClient.invalidateQueries({
        queryKey: queryKeys.assistantThreadsAll(params.company_id),
      });
    },
  });
}

export function usePromoteAssistantThread() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<{ task: Task }, unknown, AssistantsPromoteToTaskParams>({
    mutationFn: async (params) => await client.rpc("assistants.promote_to_task", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<Task>(queryKeys.task(params.company_id, res.task.id), res.task);
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(params.company_id) });
    },
  });
}

// Company Skills & learning loop (`plan/33`, API level 35)

export function useSkills(
  companyId: CompanyId | null,
  filter?: { agent_id?: string | null; team_id?: string | null; include_external?: boolean },
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<SkillSummary[]>({
    queryKey: companyId ? queryKeys.skills(companyId, filter) : ["skills", "none"],
    queryFn: async () => {
      const res = await client.rpc("skills.list", {
        company_id: companyId!,
        ...(filter?.agent_id ? { agent_id: filter.agent_id } : {}),
        ...(filter?.team_id ? { team_id: filter.team_id } : {}),
        ...(filter?.include_external !== undefined
          ? { include_external: filter.include_external }
          : {}),
      });
      return res.skills;
    },
    enabled: connected && hasSkills(connection.server) && Boolean(companyId),
  });
}

export function useSkillDetail(
  companyId: CompanyId | null,
  path: string | null,
  agentId?: string | null,
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<SkillDetail>({
    queryKey:
      companyId && path
        ? queryKeys.skillDetail(companyId, path, agentId)
        : ["skill-detail", "none"],
    queryFn: async () => {
      const res = await client.rpc("skills.get", {
        company_id: companyId!,
        path: path!,
        ...(agentId ? { agent_id: agentId } : {}),
      });
      return res.skill;
    },
    enabled: connected && hasSkills(connection.server) && Boolean(companyId) && Boolean(path),
  });
}

export function useSaveSkill() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<SkillsSaveResult, unknown, SkillsSaveParams>({
    mutationFn: async (params) => await client.rpc("skills.save", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<SkillDetail>(
        queryKeys.skillDetail(params.company_id, params.path, params.agent_id ?? null),
        res.skill,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, params.agent_id ?? null),
      });
    },
  });
}

export function useRunSkillContext(companyId: CompanyId | null, runId: string | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<SkillsRunContextResult>({
    queryKey:
      companyId && runId
        ? queryKeys.skillRunContext(companyId, runId)
        : ["skill-run-context", "none"],
    queryFn: async () =>
      await client.rpc("skills.run_context", {
        company_id: companyId!,
        run_id: runId!,
      }),
    enabled: connected && hasSkills(connection.server) && Boolean(companyId) && Boolean(runId),
  });
}

export function useRunFeedback() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<SkillsFeedbackResult, unknown, SkillsFeedbackParams>({
    mutationFn: async (params) => await client.rpc("skills.feedback", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<SkillsRunContextResult>(
        queryKeys.skillRunContext(params.company_id, params.run_id),
        (prev) => ({
          feedback: res.feedback,
          used_skills: prev?.used_skills ?? [],
        }),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: ["skill-detail", params.company_id] });
    },
  });
}

export function useScanSkills() {
  const { client } = useApi();
  return useMutation<SkillScanEntry[], unknown, SkillsScanParams>({
    mutationFn: async (params) => (await client.rpc("skills.scan", params)).entries,
  });
}

export function useImportSkills() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<SkillsImportResult, unknown, SkillsImportParams>({
    mutationFn: async (params) => await client.rpc("skills.import", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.memoryPagesAll(params.company_id, null),
      });
    },
  });
}

export function useSkillSources(companyId: CompanyId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<SkillSource[]>({
    queryKey: companyId ? queryKeys.skillSources(companyId) : ["skill-sources", "none"],
    queryFn: async () =>
      (await client.rpc("skills.sources.list", { company_id: companyId! })).sources,
    enabled: connected && hasSkills(connection.server) && Boolean(companyId),
  });
}

export function useAddSkillSource() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<SkillSourcesAddResult, unknown, SkillSourcesAddParams>({
    mutationFn: async (params) => await client.rpc("skills.sources.add", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillSources(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
    },
  });
}

export function useRemoveSkillSource() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<unknown, unknown, SkillSourcesRemoveParams>({
    mutationFn: async (params) => await client.rpc("skills.sources.remove", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillSources(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
    },
  });
}

export function useSyncSkillSources() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<SkillSourcesSyncResult, unknown, SkillSourcesSyncParams>({
    mutationFn: async (params) => await client.rpc("skills.sources.sync", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillSources(params.company_id) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      void queryClient.invalidateQueries({ queryKey: queryKeys.skillsAll(params.company_id) });
    },
  });
}

export function useTemplates() {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<TemplateSummary[]>({
    queryKey: ["templates"],
    queryFn: async () => (await client.rpc("templates.list")).templates,
    enabled: connected && hasTemplates(connection.server),
  });
}

export function useExportCompany() {
  const { client } = useApi();
  return useMutation<CompaniesExportResult, unknown, CompaniesExportParams>({
    mutationFn: async (params) => await client.rpc("companies.export", params),
  });
}

export function useImportPreview() {
  const { client } = useApi();
  return useMutation<CompaniesImportPreviewResult, unknown, CompaniesImportPreviewParams>({
    mutationFn: async (params) => await client.rpc("companies.import_preview", params),
  });
}

export function useImportCompany() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<ImportResult, unknown, CompaniesImportParams>({
    mutationFn: async (params) => await client.rpc("companies.import", params),
    onSuccess: (res) => {
      queryClient.setQueryData(queryKeys.company(res.company.id), res.company);
      queryClient.setQueryData<Company[]>(queryKeys.companies(), (prev) => {
        if (!prev) return prev;
        return prev.some((c) => c.id === res.company.id) ? prev : [...prev, res.company];
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.companies() });
    },
  });
}

// Per-task Git worktrees & execution sandboxes (`plan/34`, API level 39)

export function useWorktreeDiff(companyId: CompanyId | null, taskId: TaskId | null) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<WorktreeDiff | null>({
    queryKey:
      companyId && taskId ? queryKeys.worktreeDiff(companyId, taskId) : ["worktree-diff", "none"],
    queryFn: async () => {
      const res: TasksWorktreeDiffResult = await client.rpc("tasks.worktree_diff", {
        company_id: companyId!,
        task_id: taskId!,
      });
      return res.diff ?? null;
    },
    enabled: connected && hasWorktrees(connection.server) && Boolean(companyId) && Boolean(taskId),
  });
}

export function useWorktreeFileDiff() {
  const { client } = useApi();
  return useMutation<TasksWorktreeFileDiffResult, unknown, TasksWorktreeFileDiffParams>({
    mutationFn: async (params) => await client.rpc("tasks.worktree_file_diff", params),
  });
}

export function useMergeWorktree() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<WorktreeMergeResult, unknown, TasksWorktreeMergeParams>({
    mutationFn: async (params) => await client.rpc("tasks.worktree_merge", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.worktreeDiff(params.company_id, params.task_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.task(params.company_id, params.task_id),
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(params.company_id) });
    },
  });
}

export function useOpenWorktreePr() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<TasksWorktreeOpenPrResult, unknown, TasksWorktreeOpenPrParams>({
    mutationFn: async (params) => await client.rpc("tasks.worktree_open_pr", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.worktreeDiff(params.company_id, params.task_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.task(params.company_id, params.task_id),
      });
    },
  });
}

export function useDiscardWorktree() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<TasksWorktreeDiscardResult, unknown, TasksWorktreeDiscardParams>({
    mutationFn: async (params) => await client.rpc("tasks.worktree_discard", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: queryKeys.worktreeDiff(params.company_id, params.task_id),
      });
      void queryClient.invalidateQueries({
        queryKey: queryKeys.task(params.company_id, params.task_id),
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(params.company_id) });
    },
  });
}

export function useInspectProjectGit() {
  const { client } = useApi();
  return useMutation<ProjectsInspectGitResult, unknown, ProjectsInspectGitParams>({
    mutationFn: async (params) => await client.rpc("projects.inspect_git", params),
  });
}

export function useCheckEnvironment() {
  const { client } = useApi();
  return useMutation<EnvironmentsCheckResult, unknown, EnvironmentsCheckParams>({
    mutationFn: async (params) => await client.rpc("environments.check", params),
  });
}

// Standalone continuous chat (`plan/42`, API level 42)

export function useStandaloneChats(includeArchived = false, enabled = true) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<StandaloneChatSummary[]>({
    queryKey: queryKeys.standaloneChats(includeArchived),
    queryFn: async () =>
      (await client.rpc("standalone_chat.list", { include_archived: includeArchived })).chats,
    enabled: enabled && connected && hasStandaloneChat(connection.server),
  });
}

export function useStandaloneChat(chatId: StandaloneChatId | null | undefined, enabled = true) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<StandaloneChatGetResult>({
    queryKey: chatId ? queryKeys.standaloneChat(chatId) : ["standalone-chat", "none"],
    queryFn: async () => await client.rpc("standalone_chat.get", { chat_id: chatId!, limit: 100 }),
    enabled: Boolean(chatId) && enabled && connected && hasStandaloneChat(connection.server),
  });
}

export function useCreateStandaloneChat() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<StandaloneChatCreateResult, unknown, StandaloneChatCreateParams>({
    mutationFn: async (params) => await client.rpc("standalone_chat.create", params),
    onSuccess: (res) => {
      applyStandaloneChatUpdated(queryClient, res.chat);
      if (res.user_message) {
        applyStandaloneChatUpdated(queryClient, res.chat, res.user_message);
      }
      if (res.assistant_message) {
        applyStandaloneChatUpdated(queryClient, res.chat, res.assistant_message);
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.standaloneChatsAll() });
    },
  });
}

export function useSendStandaloneChatMessage() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<StandaloneChatSendResult, unknown, StandaloneChatSendParams>({
    mutationFn: async (params) => await client.rpc("standalone_chat.send", params),
    onSuccess: (res, params) => {
      queryClient.setQueryData<StandaloneChatGetResult>(
        queryKeys.standaloneChat(params.chat_id),
        (prev) => {
          if (!prev) return prev;
          // A synchronous notice occupies both fields with the same id.
          const beforeReply = res.user_message.id === res.assistant_message.id
            ? prev.messages
            : mergeStandaloneChatMessage(prev.messages, res.user_message);
          const messages = mergeStandaloneChatMessage(beforeReply, res.assistant_message);
          const mergedAssistant = messages.find((m) => m.id === res.assistant_message.id);
          const stillRunning = mergedAssistant?.status === "running";
          return {
            ...prev,
            chat: {
              ...prev.chat,
              is_running: stillRunning ? true : prev.chat.is_running,
              last_message_at: Math.max(prev.chat.last_message_at, res.assistant_message.created_at),
            },
            messages,
          };
        },
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.standaloneChatsAll() });
    },
  });
}

export function useCancelStandaloneChat() {
  const { client } = useApi();
  return useMutation<StandaloneChatCancelResult, unknown, StandaloneChatCancelParams>({
    mutationFn: async (params) => await client.rpc("standalone_chat.cancel", params),
  });
}

export function useUpdateStandaloneChat() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<StandaloneChatUpdateResult, unknown, StandaloneChatUpdateParams>({
    mutationFn: async (params) => await client.rpc("standalone_chat.update", params),
    onSuccess: (res) => {
      applyStandaloneChatUpdated(queryClient, res.chat);
      void queryClient.invalidateQueries({ queryKey: queryKeys.standaloneChatsAll() });
    },
  });
}

export function useDeleteStandaloneChat() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<StandaloneChatDeleteResult, unknown, StandaloneChatDeleteParams>({
    mutationFn: async (params) => await client.rpc("standalone_chat.delete", params),
    onSuccess: (_res, params) => {
      applyStandaloneChatDeleted(queryClient, params.chat_id);
      void queryClient.invalidateQueries({ queryKey: queryKeys.standaloneChatsAll() });
    },
  });
}

// Host folder picker (`plan/43`, API level 43)

export function useListDirs(params: FsListDirsParams, enabled: boolean) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<FsListDirsResult>({
    queryKey: queryKeys.fsListDirs(params.path, params.show_hidden ?? false, params.query),
    queryFn: async () => await client.rpc("fs.list_dirs", params),
    enabled: connected && hasFolderPicker(connection.server) && enabled,
    retry: false,
    placeholderData: (previousData, previousQuery) => {
      const prevKey = previousQuery?.queryKey;
      if (
        Array.isArray(prevKey) &&
        prevKey[0] === "fs-list-dirs" &&
        prevKey[1] === (params.path ?? null) &&
        prevKey[2] === (params.show_hidden ?? false)
      ) {
        return previousData;
      }
      return undefined;
    },
  });
}

export function useCreateDir() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<FsCreateDirResult, unknown, FsCreateDirParams>({
    mutationFn: async (params) => await client.rpc("fs.create_dir", params),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.fsListDirsAll() });
    },
  });
}

// Agent media attachments (`plan/44`, API level 44)

export function useTaskAttachments(
  companyId: CompanyId | null | undefined,
  taskId: TaskId | null | undefined,
) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<Attachment[]>({
    queryKey: queryKeys.taskAttachments(companyId ?? "", taskId ?? ""),
    queryFn: async () =>
      (await client.rpc("attachments.list", { company_id: companyId!, task_id: taskId! }))
        .attachments,
    enabled:
      connected &&
      hasAttachments(connection.server) &&
      Boolean(companyId) &&
      Boolean(taskId),
  });
}

export function useStandaloneChatAttachments(chatId: StandaloneChatId | null | undefined) {
  const { client, connection } = useApi();
  const connected = useIsConnected();
  return useQuery<Attachment[]>({
    queryKey: queryKeys.standaloneChatAttachments(chatId ?? ""),
    queryFn: async () =>
      (await client.rpc("standalone_chat.attachments", { chat_id: chatId! })).attachments,
    enabled: connected && hasAttachments(connection.server) && Boolean(chatId),
  });
}

export function useDeleteAttachment() {
  const { client } = useApi();
  const queryClient = useQueryClient();
  return useMutation<AttachmentsDeleteResult, unknown, AttachmentsDeleteParams>({
    mutationFn: async (params) => await client.rpc("attachments.delete", params),
    onSuccess: (_res, params) => {
      void queryClient.invalidateQueries({
        queryKey: params.company_id ? queryKeys.mediaLibrary(params.company_id) : ["media-library"],
      });
      if (params.company_id) {
        void queryClient.invalidateQueries({
          predicate: (q) => q.queryKey[0] === "task-attachments" && q.queryKey[1] === params.company_id,
        });
      }
      if (params.chat_id) {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.standaloneChatAttachments(params.chat_id),
        });
      }
    },
  });
}

export function usePersonalSkills(enabled = true) {
  const { client, connection } = useApi();
  return useQuery({
    queryKey: [...queryKeys.personalSkills, "list"],
    queryFn: async () =>
      (await client.rpc("personal_skills.list", { include_external: true })).skills,
    enabled: useIsConnected() && enabled && hasPersonalSkills(connection.server),
  });
}

export function usePersonalSkill(path: string | null) {
  const { client, connection } = useApi();
  return useQuery({
    queryKey: [...queryKeys.personalSkills, "detail", path],
    queryFn: async () => (await client.rpc("personal_skills.get", { path: path! })).skill,
    enabled: useIsConnected() && !!path && hasPersonalSkills(connection.server),
  });
}

export function usePersonalSkillSources(enabled = true) {
  const { client, connection } = useApi();
  return useQuery({
    queryKey: [...queryKeys.personalSkills, "sources"],
    queryFn: async () => (await client.rpc("personal_skills.sources.list")).sources,
    enabled: useIsConnected() && enabled && hasPersonalSkills(connection.server),
  });
}

type PersonalMutation = Exclude<
  Extract<MethodName, `personal_skills.${string}`>,
  "personal_skills.sources.list" | "personal_skills.list" | "personal_skills.get"
>;

function usePersonalMutation<M extends PersonalMutation>(method: M) {
  const { client, connection, hosted, isRemote } = useApi();
  const cache = useQueryClient();
  return useMutation<MethodResult<M>, unknown, MethodParams<M>>({
    mutationFn: async (params) => {
      if (!hasPersonalSkills(connection.server))
        throw new Error("Update zerohead to manage personal skills.");
      if ((hosted || isRemote) && /\.(scan|import|sources\.)/.test(method)) {
        throw new Error("Manage folders on the computer running zerohead.");
      }
      return client.rpc(method, params);
    },
    onSuccess: () => {
      if (method === "personal_skills.scan") return;
      void cache.invalidateQueries({ queryKey: queryKeys.personalSkills });
      void cache.invalidateQueries({ queryKey: queryKeys.slashCatalog });
    },
  });
}

export const useSavePersonalSkill = () => usePersonalMutation("personal_skills.save");
export const useDeletePersonalSkill = () => usePersonalMutation("personal_skills.delete");
export const useUndoPersonalSkill = () => usePersonalMutation("personal_skills.undo");
export const useScanPersonalSkills = () => usePersonalMutation("personal_skills.scan");
export const useImportPersonalSkills = () => usePersonalMutation("personal_skills.import");
export const useAddPersonalSkillSource = () => usePersonalMutation("personal_skills.sources.add");
export const useRemovePersonalSkillSource = () =>
  usePersonalMutation("personal_skills.sources.remove");
export const useSyncPersonalSkillSource = () => usePersonalMutation("personal_skills.sources.sync");

export function useHarnessCommands(harness?: AdapterKind) {
  const { client, connection } = useApi();
  return useQuery({
    queryKey: [...queryKeys.harnessCommands, harness],
    queryFn: async () => (await client.rpc("harness.commands", { harness })).catalogs,
    enabled: useIsConnected() && hasSlashCommands(connection.server),
  });
}

export function useRefreshHarnessCommands() {
  const { client, connection, hosted, isRemote } = useApi();
  const cache = useQueryClient();
  return useMutation({
    mutationFn: async (harness?: AdapterKind) => {
      if (hosted || isRemote || !hasSlashCommands(connection.server)) {
        throw new Error("Refresh commands on the computer running zerohead.");
      }
      return client.rpc("harness.commands", { harness, refresh: true });
    },
    onSuccess: () => {
      void cache.invalidateQueries({ queryKey: queryKeys.harnessCommands });
      void cache.invalidateQueries({ queryKey: queryKeys.slashCatalog });
    },
  });
}

export function useSlashCatalog(params: SlashCatalogParams, enabled = true) {
  const { client, connection } = useApi();
  return useQuery({
    queryKey: [...queryKeys.slashCatalog, params],
    queryFn: async () => (await client.rpc("slash.catalog", params)).entries,
    enabled: useIsConnected() && enabled && hasSlashCommands(connection.server),
  });
}

export function useExecuteSlash() {
  const { client, connection } = useApi();
  const cache = useQueryClient();
  return useMutation({
    mutationFn: async (params: SlashExecuteParams) => {
      if (!hasSlashDispatch(connection.server)) throw new Error("Update zerohead to run commands.");
      const { outcome } = await client.rpc("slash.execute", params);
      // Do not retain expanded skill bodies in the mutation cache.
      return outcome.kind === "dispatch_ready"
        ? { kind: outcome.kind, invocation: outcome.invocation }
        : outcome;
    },
    onSuccess: (outcome) => {
      if (outcome.kind !== "control_notice") return;
      if (outcome.updated_chat) {
        applyStandaloneChatUpdated(cache, outcome.updated_chat, outcome.message);
      }
      void cache.invalidateQueries({ queryKey: queryKeys.slashCatalog });
    },
  });
}
