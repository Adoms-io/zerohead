import { useMemo } from "react";
import { useTasks } from "../api/hooks";
import type { Agent, CompanyId, HarnessInfo, Run } from "../api/types";
import { agentLine, type AgentLine, type AgentsStateResult } from "./agentsState";
import { pendingByAgent } from "./governance";
import { waitingFor } from "./harness";
import { useAgentsState } from "./useAgentsState";
import { useNow } from "./useNow";

export interface AgentRowData {
  agent: Agent;
  line: AgentLine;
}

/**
 * What each agent does now (plan/07 §3, "Words"): the sidebar, Team and one agent's page all say
 * it with this one rule, so the three never disagree.
 */
export function useAgentRows(
  agents: Agent[],
  result: AgentsStateResult | null,
  pending: ReturnType<typeof pendingByAgent>,
  taskTitle: (id: string | null) => string | null,
  now: number,
  harnesses: readonly HarnessInfo[] | undefined,
): AgentRowData[] {
  return useMemo(() => {
    const runningBy = new Map<string, Run>();
    for (const run of result?.running ?? []) {
      if (!runningBy.has(run.agent_id)) runningBy.set(run.agent_id, run);
    }
    return agents.map((agent) => {
      const runningRun = runningBy.get(agent.id) ?? null;
      return {
        agent,
        line: agentLine(agent, {
          runningRun,
          taskTitle: taskTitle(runningRun?.task_id ?? null),
          pendingApprovals: pending.get(agent.id) ?? 0,
          now,
          waitingFor: agent.status === "active" ? waitingFor(agent, harnesses) : null,
        }),
      };
    });
  }, [agents, result, pending, taskTitle, now, harnesses]);
}

/** The same lines for a screen that is not the shell: it asks the (shared, cached) queries itself. */
export function useAgentLines(companyId: CompanyId | null) {
  const state = useAgentsState(companyId);
  const tasks = useTasks(companyId);
  const now = useNow(true, 30_000);
  const taskTitle = useMemo(() => {
    const byId = new Map((tasks.data ?? []).map((t) => [t.id, t.title]));
    return (id: string | null) => (id ? (byId.get(id) ?? null) : null);
  }, [tasks.data]);
  const pending = useMemo(() => pendingByAgent(state.approvals), [state.approvals]);
  const rows = useAgentRows(state.agents, state.result, pending, taskTitle, now, state.harnesses);
  return { state, rows, now, tasks: tasks.data };
}
