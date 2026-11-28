import type { QueryClient } from "@tanstack/react-query";
import type {
  Agent,
  AgentId,
  Company,
  CompanyId,
  EventFrame,
  Project,
  Run,
  RunId,
  RunLogEntry,
  Task,
  TaskComment,
  TaskId,
  TaskStatus,
} from "./types";

export const queryKeys = {
  health: () => ["health"] as const,
  devices: () => ["devices"] as const,
  companies: () => ["companies"] as const,
  company: (companyId: CompanyId) => ["company", companyId] as const,
  projects: (companyId: CompanyId) => ["projects", companyId] as const,
  agents: (companyId: CompanyId) => ["agents", companyId] as const,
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
  runsAll: (companyId: CompanyId) => ["runs", companyId] as const,
  runs: (
    companyId: CompanyId,
    filter?: { agent_id?: AgentId; task_id?: TaskId; limit?: number },
  ) => ["runs", companyId, filter ?? {}] as const,
  run: (companyId: CompanyId, runId: RunId) => ["run", companyId, runId] as const,
  runLog: (companyId: CompanyId, runId: RunId) =>
    ["run-log", companyId, runId] as const,
  activityAll: (companyId: CompanyId) => ["activity", companyId] as const,
  activity: (companyId: CompanyId, limit?: number) =>
    ["activity", companyId, limit ?? 50] as const,
};

function upsertById<T extends { id: string }>(
  list: T[] | undefined,
  item: T,
  prepend = false,
): T[] {
  if (!list) return [item];
  const idx = list.findIndex((existing) => existing.id === item.id);
  if (idx !== -1) {
    const next = list.slice();
    next[idx] = item;
    return next;
  }
  return prepend ? [item, ...list] : [...list, item];
}

export function mergeRunLogEntries(
  existing: RunLogEntry[] | undefined,
  incoming: RunLogEntry[],
): RunLogEntry[] {
  if (!existing || existing.length === 0) {
    return incoming.slice().sort((a, b) => a.seq - b.seq);
  }
  const bySeq = new Map<number, RunLogEntry>();
  for (const entry of existing) {
    bySeq.set(entry.seq, entry);
  }
  for (const entry of incoming) {
    bySeq.set(entry.seq, entry);
  }
  return Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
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
        upsertById(prev, company),
      );
      queryClient.setQueryData<Company>(queryKeys.company(company.id), company);
      return;
    }

    case "project.created":
    case "project.updated": {
      const project: Project = frame.data.project;
      queryClient.setQueryData<Project[]>(queryKeys.projects(companyId), (prev) =>
        upsertById(prev, project),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "agent.created":
    case "agent.updated": {
      const agent: Agent = frame.data.agent;
      queryClient.setQueryData<Agent[]>(queryKeys.agents(companyId), (prev) =>
        upsertById(prev, agent),
      );
      queryClient.setQueryData<Agent>(queryKeys.agent(companyId, agent.id), agent);
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "task.created":
    case "task.updated": {
      const task: Task = frame.data.task;
      queryClient.setQueryData<Task>(queryKeys.task(companyId, task.id), task);
      // Update unfiltered task list immediately and invalidate filtered lists so filter matches stay accurate
      queryClient.setQueryData<Task[]>(queryKeys.tasks(companyId, {}), (prev) =>
        prev ? upsertById(prev, task) : prev,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.tasksAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "comment.created": {
      const comment: TaskComment = frame.data.comment;
      queryClient.setQueryData<TaskComment[]>(
        queryKeys.taskComments(companyId, comment.task_id),
        (prev) => (prev ? upsertById(prev, comment) : [comment]),
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "run.started":
    case "run.finished": {
      const run: Run = frame.data.run;
      queryClient.setQueryData<Run>(queryKeys.run(companyId, run.id), run);
      queryClient.setQueryData<Run[]>(queryKeys.runs(companyId, {}), (prev) =>
        prev ? upsertById(prev, run, true) : prev,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.runsAll(companyId) });
      void queryClient.invalidateQueries({ queryKey: queryKeys.activityAll(companyId) });
      return;
    }

    case "run.event": {
      const { run_id, entry } = frame.data;
      queryClient.setQueryData<RunLogEntry[]>(
        queryKeys.runLog(companyId, run_id),
        (prev) => mergeRunLogEntries(prev, [entry]),
      );
      if (entry.event.type === "usage") {
        const usage = entry.event;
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
  }
}
