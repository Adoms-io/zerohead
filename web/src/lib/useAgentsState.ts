import { useEffect, useMemo } from "react";
import {
  useAgents,
  useApprovals,
  useBudgets,
  useConnectors,
  useTriggers,
  useHarnesses,
  useHarnessWaiting,
  useOpenRouterStatus,
  useOpenRouterWaiting,
  useAgentsMemoryProposals,
  useMemoryProposals,
  useRuns,
  useTasks,
  useTeams,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasComposio, hasIndependentAgents, hasSeenMark, hasTeamBudgets, hasTeamTasks } from "../api/serverInfo";
import type { AgentId, CompanyId, MemoryProposal } from "../api/types";
import { computeAgentsState, tabTitle, type AgentsStateResult } from "./agentsState";
import { unconnectedTools } from "./harness";
import { needsInstallKey } from "./openrouter";
import { agentMemoryBase } from "./memoryScope";
import { teamTasksWaiting } from "./teams";

/** The newest runs: the ones going now and the ones that ended today come from here. */
export const RECENT_RUNS = { limit: 100 } as const;
export const UNSEEN_FAILED_RUNS = { unseen_failed: true, limit: 500 } as const;

/**
 * The agents' state of the selected company, from requests the app already makes (agents with
 * their holds, pending approvals, memory proposals, budgets with the spend fault, the latest
 * runs) plus the failed runs not yet seen, asked only of a computer that has the seen mark
 * (SEEN_MARK_API_LEVEL; an older one leaves that source out). Live events keep every one of them current. `result`
 * is null until each request has answered; a request that failed counts as empty and is named in
 * `failed`, so the screen can say so.
 */
export function useAgentsState(companyId: CompanyId | null) {
  const agents = useAgents(companyId);
  const approvals = useApprovals(companyId, "pending");
  const proposals = useMemoryProposals(companyId);
  const budgets = useBudgets(companyId);
  const { connection } = useApi();
  const seenMark = hasSeenMark(connection.server);
  const unseenFailed = useRuns(seenMark ? companyId : null, UNSEEN_FAILED_RUNS);
  const runs = useRuns(companyId, RECENT_RUNS);
  // Agents that work on their own keep their proposals in their own memory (plan/14): asked of
  // each of them, only on a computer that has them, and counted with the company's.
  const ownIds = useMemo(
    () =>
      hasIndependentAgents(connection.server)
        ? (agents.data ?? []).filter((a) => a.independent).map((a) => a.id)
        : [],
    [agents.data, connection.server],
  );
  const own = useAgentsMemoryProposals(companyId, ownIds);
  const { allProposals, proposalAgent } = useMemo(() => {
    const agentOf = new Map<string, AgentId>();
    const list: MemoryProposal[] = [...(proposals.data ?? [])];
    ownIds.forEach((agentId, i) => {
      for (const p of own.byAgent[i] ?? []) {
        agentOf.set(p.id, agentId);
        list.push(p);
      }
    });
    return { allProposals: list, proposalAgent: agentOf };
  }, [proposals.data, ownIds, own.byAgent]);
  // Asked only of a computer that has agent tools; `data` stays undefined on an older one, and
  // a failed or slow answer never holds the rest of the state back.
  const harnesses = useHarnesses();
  const harnessWaiting = useHarnessWaiting(
    companyId,
    unconnectedTools(agents.data ?? [], harnesses.data).length > 0,
  );
  // OpenRouter (API level 13; asks nothing below it). The waiting runs are asked only while the
  // key is not set and some active agent here needs it.
  const openRouter = useOpenRouterStatus();
  const openRouterKeySet = openRouter.data ? openRouter.data.key.set : undefined;
  const openRouterWaiting = useOpenRouterWaiting(
    companyId,
    openRouterKeySet === false &&
      (agents.data ?? []).some((a) => a.status === "active" && needsInstallKey(a.adapter, a.adapter_config)),
  );
  // Used to surface expired Composio accounts (API level 11+); never holds the rest of the state back.
  const connectors = useConnectors(hasComposio(connection.server) ? companyId : null);
  // Triggers held at their cap (API level 12; `useTriggers` asks nothing below it).
  const triggers = useTriggers(companyId);
  // Tasks given to a team that wait for the owner to pick an agent (level 21; asks nothing below
  // it). Neither answer holds the rest of the state back.
  const teamTasksOn = hasTeamTasks(connection.server);
  // The teams also name a team held by its budget (level 20).
  const teams = useTeams(hasTeamBudgets(connection.server) ? companyId : null);
  const tasks = useTasks(teamTasksOn ? companyId : null);
  const teamTasks = useMemo(
    () => (teamTasksOn ? teamTasksWaiting(tasks.data ?? [], agents.data ?? [], teams.data ?? []) : []),
    [teamTasksOn, tasks.data, agents.data, teams.data],
  );

  const queries = [agents, approvals, proposals, budgets, ...(seenMark ? [unseenFailed] : []), runs];
  // The combined answers match `ownIds` by position: not ready while the two differ in length.
  const ready =
    queries.every((q) => q.data !== undefined || q.isError) &&
    own.ready &&
    own.byAgent.length === ownIds.length;
  const failed = queries.some((q) => q.isError && q.data === undefined) || own.failed;

  const result = useMemo<AgentsStateResult | null>(() => {
    if (!companyId || !ready) return null;
    return computeAgentsState({
      agents: agents.data ?? [],
      approvals: approvals.data ?? [],
      proposals: allProposals,
      budgets: budgets.data ?? { budgets: [] },
      unseenFailed: seenMark ? (unseenFailed.data ?? []) : [],
      runs: runs.data ?? [],
      harnesses: harnesses.data,
      harnessWaiting: harnessWaiting.data,
      openRouterKeySet,
      openRouterWaiting: openRouterWaiting.data,
      connectors: connectors.data,
      triggers: triggers.data,
      teamTasks,
      teams: teams.data,
    });
  }, [
    companyId,
    ready,
    seenMark,
    agents.data,
    approvals.data,
    allProposals,
    budgets.data,
    unseenFailed.data,
    runs.data,
    harnesses.data,
    harnessWaiting.data,
    openRouterKeySet,
    openRouterWaiting.data,
    connectors.data,
    triggers.data,
    teamTasks,
    teams.data,
  ]);

  return {
    result,
    failed,
    agents: agents.data ?? [],
    approvals: approvals.data ?? [],
    /** The failed runs the owner has not opened; empty on a computer without the seen mark. */
    unseenFailed: seenMark ? (unseenFailed.data ?? []) : [],
    budgets: budgets.data ?? { budgets: [] },
    runs: runs.data ?? [],
    /** Tasks given to a team that wait for the owner to pick an agent (level 21). */
    teamTasks,
    /** The company's teams (level 20; empty below it). */
    teams: teams.data ?? [],
    harnesses: harnesses.data,
    /** The agent whose own memory a proposal waits in; `null` for company memory. */
    proposalAgent: (id: string) => proposalAgent.get(id) ?? null,
    /** Where a proposal is reviewed: its agent's own memory, or company memory. */
    proposalHref: (id: string) => {
      const agentId = proposalAgent.get(id);
      return agentId ? `${agentMemoryBase(agentId)}/proposals` : "/memory/proposals";
    },
    retry: () => {
      for (const q of queries) if (q.isError) void q.refetch();
      own.retry();
    },
  };
}

/** Puts the state on <html> as data-agents-state (the tint in tokens.css); none without one. */
export function useAgentsStateAttribute(state: AgentsStateResult["state"] | null): void {
  useEffect(() => {
    const root = document.documentElement;
    if (state) root.setAttribute("data-agents-state", state);
    else root.removeAttribute("data-agents-state");
  }, [state]);
  useEffect(() => () => document.documentElement.removeAttribute("data-agents-state"), []);
}

/**
 * The tab: the favicon with a water dot while the state is working, and, while the owner is in
 * another tab, Home's sentence as the title ("Two things need you · zerohead"). Back in this tab
 * the title is the name again.
 */
export function useAgentsStateTab(result: AgentsStateResult | null): void {
  const working = result?.state === "working";
  useEffect(() => {
    const icon = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
    if (!icon) return;
    icon.href = working ? "/favicon-working.svg" : "/favicon.svg";
    return () => {
      icon.href = "/favicon.svg";
    };
  }, [working]);

  const title = tabTitle(result);
  useEffect(() => {
    const apply = () => {
      document.title = document.hidden ? title : "zerohead";
    };
    apply();
    document.addEventListener("visibilitychange", apply);
    return () => {
      document.removeEventListener("visibilitychange", apply);
      document.title = "zerohead";
    };
  }, [title]);
}
