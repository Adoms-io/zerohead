import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import { applyEventToQueryCache, queryKeys } from "./events";
import type { Approval, EventFrame } from "./types";

function approval(partial: Partial<Approval> = {}): Approval {
  return {
    id: "ap-1",
    kind: "plan",
    title: "Approve the plan",
    details: "details",
    agent_id: "agent-1",
    run_id: "run-1",
    task_id: "task-1",
    blocked_task: true,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: 1000,
    updated_at: 1000,
    ...partial,
  };
}

function frame<E extends EventFrame["event"]>(
  event: E,
  data: Extract<EventFrame, { event: E }>["data"],
  seq = 1,
): EventFrame {
  return { event, company_id: "c1", seq, data } as EventFrame;
}

function client() {
  return new QueryClient({
    defaultOptions: { queries: { staleTime: 30_000, retry: false, gcTime: Infinity } },
  });
}

describe("approval events", () => {
  it("never creates a list that was not loaded", () => {
    const qc = client();
    applyEventToQueryCache(qc, frame("approval.requested", { approval: approval() }));
    expect(qc.getQueryData(queryKeys.approvals("c1", "pending"))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.approvals("c1", "all"))).toBeUndefined();
    // The single approval is cached, so its screen opens instantly.
    expect(qc.getQueryData(queryKeys.approval("c1", "ap-1"))).toMatchObject({ id: "ap-1" });
  });

  it("invalidates a list that exists but has no data yet, instead of filling it", () => {
    const qc = client();
    qc.setQueryDefaults(queryKeys.approvals("c1", "pending"), {});
    void qc.prefetchQuery({
      queryKey: queryKeys.approvals("c1", "pending"),
      queryFn: () => new Promise<Approval[]>(() => undefined), // still loading
    });
    applyEventToQueryCache(qc, frame("approval.requested", { approval: approval() }));
    expect(qc.getQueryData(queryKeys.approvals("c1", "pending"))).toBeUndefined();
    expect(qc.getQueryState(queryKeys.approvals("c1", "pending"))?.isInvalidated).toBe(true);
  });

  it("a request joins the loaded pending list and the loaded full list, newest first", () => {
    const qc = client();
    const older = approval({ id: "ap-0", created_at: 500 });
    qc.setQueryData(queryKeys.approvals("c1", "pending"), [older]);
    qc.setQueryData(queryKeys.approvals("c1", "all"), [older]);
    applyEventToQueryCache(qc, frame("approval.requested", { approval: approval() }));
    expect(
      qc.getQueryData<Approval[]>(queryKeys.approvals("c1", "pending"))!.map((a) => a.id),
    ).toEqual(["ap-1", "ap-0"]);
    expect(
      qc.getQueryData<Approval[]>(queryKeys.approvals("c1", "all"))!.map((a) => a.id),
    ).toEqual(["ap-1", "ap-0"]);
  });

  it("a decision leaves the pending list and updates the full list in place", () => {
    const qc = client();
    const pending = approval();
    qc.setQueryData(queryKeys.approvals("c1", "pending"), [pending]);
    qc.setQueryData(queryKeys.approvals("c1", "all"), [pending]);
    const decided = approval({
      status: "approved",
      decided_by: "user",
      decided_at: 2000,
      reason: "ok",
    });
    applyEventToQueryCache(qc, frame("approval.decided", { approval: decided }, 2));
    expect(qc.getQueryData<Approval[]>(queryKeys.approvals("c1", "pending"))).toEqual([]);
    expect(qc.getQueryData<Approval[]>(queryKeys.approvals("c1", "all"))).toEqual([decided]);
    expect(qc.getQueryData(queryKeys.approval("c1", "ap-1"))).toEqual(decided);
  });

  it("does not duplicate an approval the list already has", () => {
    const qc = client();
    qc.setQueryData(queryKeys.approvals("c1", "pending"), [approval()]);
    applyEventToQueryCache(qc, frame("approval.requested", { approval: approval() }));
    expect(qc.getQueryData<Approval[]>(queryKeys.approvals("c1", "pending"))).toHaveLength(1);
  });

  it("does not touch another company's lists", () => {
    const qc = client();
    qc.setQueryData(queryKeys.approvals("c2", "pending"), []);
    applyEventToQueryCache(qc, frame("approval.requested", { approval: approval() }));
    expect(qc.getQueryData<Approval[]>(queryKeys.approvals("c2", "pending"))).toEqual([]);
  });
});

describe("budget and usage events", () => {
  it("a budget incident refreshes budgets, costs, agents and the activity feed", () => {
    const qc = client();
    const keys = [
      queryKeys.budgets("c1"),
      queryKeys.costs("c1", 0, 1, "agent"),
      queryKeys.agents("c1"),
      queryKeys.activity("c1", 500),
    ];
    for (const key of keys) qc.setQueryData(key, []);
    applyEventToQueryCache(
      qc,
      frame("budget.incident", {
        incident: {
          id: "i1",
          budget_id: "b1",
          agent_id: null,
          kind: "warning",
          month: "2026-11",
          created_at: 1,
        },
      }),
    );
    for (const key of keys) {
      expect(qc.getQueryState(key)?.isInvalidated, JSON.stringify(key)).toBe(true);
    }
  });

  it("usage limited and cleared refresh the install-wide usage windows", () => {
    const qc = client();
    qc.setQueryData(queryKeys.usageWindows(), []);
    applyEventToQueryCache(
      qc,
      frame("usage.limited", {
        adapter: "claude_code",
        label: "5-hour",
        used_pct: 100,
        resets_at: 5000,
      }),
    );
    expect(qc.getQueryState(queryKeys.usageWindows())?.isInvalidated).toBe(true);
    qc.setQueryData(queryKeys.usageWindows(), []);
    applyEventToQueryCache(qc, frame("usage.cleared", { adapter: "claude_code" }, 2));
    expect(qc.getQueryState(queryKeys.usageWindows())?.isInvalidated).toBe(true);
  });

  it("a finished run refreshes the period's costs", () => {
    const qc = client();
    qc.setQueryData(queryKeys.costs("c1", 0, 1, "day"), []);
    applyEventToQueryCache(
      qc,
      frame("run.finished", {
        run: {
          id: "r1",
          agent_id: "a1",
          task_id: null,
          status: "succeeded",
          started_at: 1,
          finished_at: 2,
          exit_code: 0,
          error: null,
          session_id: null,
          result_text: null,
          input_tokens: 1,
          output_tokens: 1,
          cost_e7: 5,
          created_at: 1,
          updated_at: 2,
        },
      }),
    );
    expect(qc.getQueryState(queryKeys.costs("c1", 0, 1, "day"))?.isInvalidated).toBe(true);
  });
});
