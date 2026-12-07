import { useEffect, useMemo } from "react";
import {
  useAgents,
  useApprovals,
  useBudgets,
  useConnectors,
  useHarnesses,
  useHarnessWaiting,
  useMemoryProposals,
  useRuns,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasComposio, hasSeenMark } from "../api/serverInfo";
import type { CompanyId } from "../api/types";
import { computeAgentsState, type AgentsStateResult } from "./agentsState";
import { unconnectedTools } from "./harness";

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
  // Asked only of a computer that has agent tools; `data` stays undefined on an older one, and
  // a failed or slow answer never holds the rest of the state back.
  const harnesses = useHarnesses();
  const harnessWaiting = useHarnessWaiting(
    companyId,
    unconnectedTools(agents.data ?? [], harnesses.data).length > 0,
  );
  // Used to surface expired Composio accounts (API level 11+); never holds the rest of the state back.
  const connectors = useConnectors(hasComposio(connection.server) ? companyId : null);

  const queries = [agents, approvals, proposals, budgets, ...(seenMark ? [unseenFailed] : []), runs];
  const ready = queries.every((q) => q.data !== undefined || q.isError);
  const failed = queries.some((q) => q.isError && q.data === undefined);

  const result = useMemo<AgentsStateResult | null>(() => {
    if (!companyId || !ready) return null;
    return computeAgentsState({
      agents: agents.data ?? [],
      approvals: approvals.data ?? [],
      proposals: proposals.data ?? [],
      budgets: budgets.data ?? { budgets: [] },
      unseenFailed: seenMark ? (unseenFailed.data ?? []) : [],
      runs: runs.data ?? [],
      harnesses: harnesses.data,
      harnessWaiting: harnessWaiting.data,
      connectors: connectors.data,
    });
  }, [
    companyId,
    ready,
    seenMark,
    agents.data,
    approvals.data,
    proposals.data,
    budgets.data,
    unseenFailed.data,
    runs.data,
    harnesses.data,
    harnessWaiting.data,
    connectors.data,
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
    harnesses: harnesses.data,
    retry: () => {
      for (const q of queries) if (q.isError) void q.refetch();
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
