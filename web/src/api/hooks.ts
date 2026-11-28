import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { mergeRunLogEntries, queryKeys } from "./events";
import { fetchHealth } from "./http";
import { useApi } from "./provider";
import type {
  Agent,
  AgentId,
  AgentsCreateParams,
  AgentsRunNowParams,
  AgentsUpdateParams,
  CompaniesCreateParams,
  CompaniesUpdateParams,
  CompanyId,
  DeviceId,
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
} from "./types";

function useIsConnected(): boolean {
  const { connection } = useApi();
  return connection.state === "connected";
}

export function useHealth() {
  return useQuery({
    queryKey: queryKeys.health(),
    queryFn: fetchHealth,
    retry: 1,
    staleTime: 30_000,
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
      void queryClient.invalidateQueries({ queryKey: queryKeys.companies() });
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
    },
  });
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
  },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const cleanFilter = {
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
      queryClient.setQueryData<TaskComment[]>(
        queryKeys.taskComments(params.company_id, params.task_id),
        (prev) => {
          if (!prev) return [comment];
          if (prev.some((c) => c.id === comment.id)) return prev;
          return [...prev, comment];
        },
      );
    },
  });
}

export function useRuns(
  companyId: CompanyId | null,
  filter?: { agent_id?: AgentId; task_id?: TaskId; limit?: number },
) {
  const { client } = useApi();
  const connected = useIsConnected();
  const cleanFilter = {
    ...(filter?.agent_id ? { agent_id: filter.agent_id } : {}),
    ...(filter?.task_id ? { task_id: filter.task_id } : {}),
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

export function useRunLog(companyId: CompanyId | null, runId: RunId | null) {
  const { client } = useApi();
  const queryClient = useQueryClient();
  const connected = useIsConnected();
  return useQuery<RunLogEntry[]>({
    queryKey:
      companyId && runId ? queryKeys.runLog(companyId, runId) : ["run-log", "none"],
    queryFn: async () => {
      const result = await client.rpc("runs.log", {
        company_id: companyId!,
        run_id: runId!,
      });
      // Merge with any live run.event frames that arrived while this fetch was in flight
      const current = queryClient.getQueryData<RunLogEntry[]>(
        queryKeys.runLog(companyId!, runId!),
      );
      return mergeRunLogEntries(current, result.entries);
    },
    enabled: connected && Boolean(companyId) && Boolean(runId),
  });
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
    enabled: connected && Boolean(companyId),
  });
}
