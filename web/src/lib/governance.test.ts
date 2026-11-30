import { describe, expect, it } from "vitest";
import type {
  Agent,
  Approval,
  Budget,
  BudgetIncident,
  CostSummaryRow,
  UsageWindow,
} from "../api/types";
import { ApiError } from "../api/types";
import {
  SPEND_FAULT_HOLD_REASON,
  agentHolds,
  budgetRefusalMessage,
  budgetStatus,
  groupWindowsByAdapter,
  incidentAmountsSummary,
  incidentBudgetLabel,
  isHeld,
  isWindowExhausted,
  isWindowHoldCapped,
  pendingByAgent,
  periodRange,
  runNowErrorMessage,
  totalCosts,
  windowHoldEnd,
} from "./governance";

const NOW = Date.UTC(2026, 10, 29, 13, 30); // 2026-11-29 13:30 UTC

const AGENT: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1,
  updated_at: 1,
};

function budget(partial: Partial<Budget> = {}): Budget {
  return {
    id: "b-1",
    scope: "company",
    agent_id: null,
    limit_e7: 100_000_000, // $10
    warn_percent: 80,
    hard_stop: true,
    reservation_e7: 5_000_000,
    created_at: 1,
    updated_at: 1,
    ...partial,
  };
}

describe("periodRange (UTC)", () => {
  it("this month runs from the first of the month to the first of the next", () => {
    expect(periodRange("this_month", NOW)).toEqual({
      from: Date.UTC(2026, 10, 1),
      to: Date.UTC(2026, 11, 1),
    });
  });

  it("last month, across a year boundary", () => {
    expect(periodRange("last_month", Date.UTC(2026, 0, 15))).toEqual({
      from: Date.UTC(2025, 11, 1),
      to: Date.UTC(2026, 0, 1),
    });
  });

  it("last 7 days is seven whole UTC days ending with today", () => {
    const { from, to } = periodRange("last_7_days", NOW);
    expect(from).toBe(Date.UTC(2026, 10, 23));
    expect(to).toBe(Date.UTC(2026, 10, 30));
    expect((to - from) / 86_400_000).toBe(7);
  });

  it("uses UTC even right after local midnight elsewhere", () => {
    const justBeforeMonthEnd = Date.UTC(2026, 10, 30, 23, 59, 59);
    expect(periodRange("this_month", justBeforeMonthEnd).to).toBe(Date.UTC(2026, 11, 1));
  });
});

describe("totalCosts", () => {
  const rows: CostSummaryRow[] = [
    { agent_id: "a", cost_e7: 1_000_000, estimated_cost_e7: 4_000_000, unpriced_input_tokens: 0, unpriced_output_tokens: 0 },
    { agent_id: "b", cost_e7: 2_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 120, unpriced_output_tokens: 30 },
    { agent_id: "c", cost_e7: 0, estimated_cost_e7: 500_000, unpriced_input_tokens: 500, unpriced_output_tokens: 0 },
  ];

  it("adds priced cost and estimates separately, sums them for budgets, and keeps unpriced tokens separate", () => {
    const t = totalCosts(rows);
    expect(t.pricedE7).toBe(3_000_000);
    expect(t.estimatedE7).toBe(4_500_000);
    expect(t.countedE7).toBe(7_500_000);
    expect(t.hasEstimated).toBe(true);
    expect(t.unpricedInput).toBe(620);
    expect(t.unpricedOutput).toBe(30);
    expect(t.hasUnpriced).toBe(true);
  });

  it("reports no unpriced usage or estimates when there are none", () => {
    const t = totalCosts([{ agent_id: "a", cost_e7: 1_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 }]);
    expect(t.hasUnpriced).toBe(false);
    expect(t.hasEstimated).toBe(false);
  });
});

describe("budgetStatus", () => {
  it("is ok below the warning point", () => {
    const s = budgetStatus(budget(), 79_999_999);
    expect(s.level).toBe("ok");
    expect(s.percent).toBe(79);
    expect(s.warnMark).toBe(80);
  });

  it("warns exactly at the warning point and is over exactly at the limit", () => {
    expect(budgetStatus(budget(), 80_000_000).level).toBe("warning");
    expect(budgetStatus(budget(), 99_999_999).level).toBe("warning");
    expect(budgetStatus(budget(), 100_000_000).level).toBe("over");
    expect(budgetStatus(budget(), 250_000_000).percent).toBe(250);
  });

  it("a zero limit is over as soon as anything is spent", () => {
    expect(budgetStatus(budget({ limit_e7: 0 }), 0).level).toBe("over");
    expect(budgetStatus(budget({ limit_e7: 0 }), 1).percent).toBe(100);
  });
});

describe("budgetStatus and the amount held back per run", () => {
  // $10 limit, $0.50 held back per run.
  it("blocks new runs when what is left is less than the amount held back, even far below the limit", () => {
    const s = budgetStatus(budget(), 95_000_001); // $9.5000001 spent, $0.4999999 left
    expect(s.level).toBe("warning");
    expect(s.blocksNewRuns).toBe(true);
    expect(s.remainingE7).toBe(4_999_999);
  });

  it("does not block while spend plus the amount held back still fits, exactly at the edge included", () => {
    expect(budgetStatus(budget(), 95_000_000).blocksNewRuns).toBe(false);
    expect(budgetStatus(budget(), 0).blocksNewRuns).toBe(false);
  });

  it("a budget that never stops runs never blocks them", () => {
    expect(budgetStatus(budget({ hard_stop: false }), 99_000_000).blocksNewRuns).toBe(false);
  });

  it("over the limit is its own state, with nothing left", () => {
    const s = budgetStatus(budget(), 100_000_000);
    expect(s.level).toBe("over");
    expect(s.blocksNewRuns).toBe(false);
    expect(s.remainingE7).toBe(0);
  });

  it("a zero amount held back blocks only once the limit itself is reached", () => {
    expect(budgetStatus(budget({ reservation_e7: 0 }), 99_999_999).blocksNewRuns).toBe(false);
  });
});

describe("budget incidents helpers", () => {
  const agents = new Map([["agent-1", { name: "Ada" }]]);
  const base: BudgetIncident = {
    id: "inc-1",
    budget_id: "b-1",
    budget_scope: "company",
    budget_agent_id: null,
    agent_id: "agent-1",
    kind: "blocked",
    month: "2026-11",
    spend_e7: 6_000_000,
    limit_e7: 10_000_000,
    reservation_e7: 5_000_000,
    created_at: 300,
  };

  it("names company vs agent budget and formats exact incident amounts", () => {
    expect(incidentBudgetLabel(base, agents)).toBe("Company budget");
    expect(
      incidentBudgetLabel(
        { ...base, budget_scope: "agent", budget_agent_id: "agent-1" },
        agents,
      ),
    ).toBe("Ada's budget");
    expect(incidentAmountsSummary(base)).toBe("$0.60 of $1.00 limit ($0.50 held back per run)");
    expect(incidentAmountsSummary({ ...base, kind: "stop" })).toBe("$0.60 of $1.00 limit");
  });
});

describe("usage windows", () => {
  const full: UsageWindow = {
    adapter: "claude_code",
    label: "5-hour",
    used_pct: 100,
    resets_at: NOW + 3_600_000,
    observed_at: NOW - 60_000,
  };

  it("a full window holds until its reset", () => {
    expect(isWindowExhausted(full, NOW)).toBe(true);
    expect(windowHoldEnd(full)).toBe(full.resets_at);
    expect(isWindowExhausted(full, NOW + 3_600_001)).toBe(false);
  });

  it("a window that is not full holds nothing", () => {
    expect(isWindowExhausted({ ...full, used_pct: 99.9 }, NOW)).toBe(false);
    expect(windowHoldEnd({ ...full, used_pct: 99.9 })).toBeNull();
  });

  it("a full window with no reset time holds for an hour from when it was seen", () => {
    const w = { ...full, resets_at: null, observed_at: NOW - 600_000 };
    expect(windowHoldEnd(w)).toBe(NOW - 600_000 + 3_600_000);
    expect(isWindowExhausted(w, NOW)).toBe(true);
    expect(isWindowExhausted(w, NOW + 3_600_000)).toBe(false);
  });

  it("caps a far-future reset time at 8 days from when the window was observed", () => {
    const yearOut = NOW + 365 * 86_400_000;
    const w = { ...full, resets_at: yearOut, observed_at: NOW };
    expect(windowHoldEnd(w)).toBe(NOW + 8 * 86_400_000);
    expect(isWindowHoldCapped(w)).toBe(true);
    expect(isWindowHoldCapped(full)).toBe(false);
  });

  it("groups by adapter and orders labels", () => {
    const groups = groupWindowsByAdapter([
      { ...full, label: "7-day" },
      { ...full, adapter: "codex", label: "weekly" },
      full,
    ]);
    expect(groups.map((g) => g.adapter)).toEqual(["claude_code", "codex"]);
    expect(groups[0]!.windows.map((w) => w.label)).toEqual(["5-hour", "7-day"]);
  });
});

describe("why an agent is held", () => {
  it("says nothing for a free agent", () => {
    expect(agentHolds(AGENT, NOW, 0)).toEqual([]);
    expect(isHeld(AGENT, NOW)).toBe(false);
  });

  it("a budget names the rule and says the month rollover or a raised budget ends it", () => {
    const [hold] = agentHolds({ ...AGENT, budget_blocked: true, hold_reason: "monthly budget reached" }, NOW, 0);
    expect(hold!.rule).toBe("budget");
    expect(hold!.title).toMatch(/monthly budget/i);
    expect(hold!.ends).toContain("2026-12-01 00:00 UTC");
    expect(hold!.ends).toMatch(/raise or remove the budget, or lower the amount held back per run/i);
    expect(hold!.to).toBe("/budgets");
  });

  it("an exhausted usage window names the agent type and the reset time", () => {
    const until = Date.UTC(2026, 10, 29, 18, 0);
    const [hold] = agentHolds({ ...AGENT, usage_limited_until: until }, NOW, 0);
    expect(hold!.rule).toBe("usage");
    expect(hold!.title).toContain("Claude Code");
    expect(hold!.ends).toContain("2026-11-29 18:00 UTC");
    expect(hold!.to).toBe("/usage");
  });

  it("an expired usage hold is not shown", () => {
    expect(agentHolds({ ...AGENT, usage_limited_until: NOW - 1 }, NOW, 0)).toEqual([]);
  });

  it("the hourly run limit says when it ends and how to raise it", () => {
    const until = Date.UTC(2026, 10, 29, 14, 15);
    const [hold] = agentHolds({ ...AGENT, limited_until: until }, NOW, 0);
    expect(hold!.rule).toBe("hourly_limit");
    expect(hold!.title).toMatch(/hourly run limit/i);
    expect(hold!.ends).toContain("2026-11-29 14:15 UTC");
    expect(hold!.ends).toContain("ZEROHEAD_RUNS_PER_HOUR");
  });

  it("only what waits on the owner is a warning: the hourly limit and a full usage window are not", () => {
    const [hourly] = agentHolds({ ...AGENT, limited_until: NOW + 60_000 }, NOW, 0);
    expect(hourly!.tone).toBe("info");
    const [usage] = agentHolds({ ...AGENT, usage_limited_until: NOW + 60_000 }, NOW, 0);
    expect(usage!.tone).toBe("info");
    const [approval] = agentHolds(AGENT, NOW, 1);
    expect(approval!.tone).toBe("warning");
  });

  it("pending approvals say deciding them ends the wait", () => {
    const [one] = agentHolds(AGENT, NOW, 1);
    expect(one!.rule).toBe("approval");
    expect(one!.title).toBe("Waiting for you: 1 pending approval.");
    expect(one!.ends).toMatch(/after you decide/i);
    expect(agentHolds(AGENT, NOW, 3)[0]!.title).toContain("3 pending approvals");
    // A pending approval is a wait, not a server-side hold.
    expect(isHeld(AGENT, NOW)).toBe(false);
  });

  it("names company vs agent budget, reservation wait, spend fault, and usage window from typed holds", () => {
    const until = Date.UTC(2026, 10, 29, 18, 0);
    const companyReached = agentHolds(
      {
        ...AGENT,
        budget_blocked: true,
        hold_reason: "monthly budget reached",
        holds: [{ type: "budget_reached", budget_id: "b-co", scope: "company" }],
      },
      NOW,
      0,
    );
    expect(companyReached).toHaveLength(1);
    expect(companyReached[0]!.title).toContain("the company monthly budget");

    const agentReached = agentHolds(
      {
        ...AGENT,
        budget_blocked: true,
        hold_reason: "monthly budget reached",
        holds: [{ type: "budget_reached", budget_id: "b-ag", scope: "agent" }],
      },
      NOW,
      0,
    );
    expect(agentReached).toHaveLength(1);
    expect(agentReached[0]!.title).toContain("this agent's monthly budget");

    const reserved = agentHolds(
      {
        ...AGENT,
        budget_blocked: false,
        hold_reason: "waiting for a running run to finish",
        holds: [{ type: "budget_reserved", budget_id: "b-co", scope: "company" }],
      },
      NOW,
      0,
    );
    expect(reserved).toHaveLength(1);
    expect(reserved[0]!.rule).toBe("budget_reserved");
    expect(reserved[0]!.ends).toMatch(/No action needed/i);
    expect(isHeld({ ...AGENT, holds: [{ type: "budget_reserved", budget_id: "b-co", scope: "company" }] }, NOW)).toBe(true);

    const usage = agentHolds(
      {
        ...AGENT,
        usage_limited_until: until,
        hold_reason: "subscription usage is full",
        holds: [{ type: "usage_exhausted", adapter: "claude_code", label: "seven_day", resets_at: until }],
      },
      NOW,
      0,
    );
    expect(usage).toHaveLength(1);
    expect(usage[0]!.title).toContain("Claude Code seven-day window");
    expect(usage[0]!.ends).toContain("2026-11-29 18:00 UTC");
  });

  it("probe: spend fault via hold_reason is never mislabelled as a monthly budget", () => {
    const faultAgent: Agent = {
      ...AGENT,
      budget_blocked: true,
      hold_reason: SPEND_FAULT_HOLD_REASON,
    };
    const holds = agentHolds(faultAgent, NOW, 0);
    expect(holds).toHaveLength(1);
    expect(holds[0]!.rule).toBe("spend_fault");
    expect(holds[0]!.title).toMatch(/spend could not be recorded/i);
    expect(holds[0]!.ends).toMatch(/acknowledge the fault/i);
    expect(holds[0]!.ends).not.toMatch(/month rolls over/i);
    expect(isHeld(faultAgent, NOW)).toBe(true);
  });

  it("probe: an unknown hold_reason is never hidden and never mislabelled as a monthly budget", () => {
    const unknownOnly: Agent = { ...AGENT, hold_reason: "custom server maintenance hold" };
    expect(isHeld(unknownOnly, NOW)).toBe(true);
    const holds = agentHolds(unknownOnly, NOW, 0);
    expect(holds).toHaveLength(1);
    expect(holds[0]!.rule).toBe("unknown");
    expect(holds[0]!.title).toContain("custom server maintenance hold");
    expect(holds[0]!.ends).not.toMatch(/monthly budget/i);

    const unknownWithFlag: Agent = {
      ...AGENT,
      budget_blocked: true,
      hold_reason: "custom compliance pause",
    };
    const flaggedHolds = agentHolds(unknownWithFlag, NOW, 0);
    expect(flaggedHolds).toHaveLength(1);
    expect(flaggedHolds[0]!.rule).toBe("unknown");
    expect(flaggedHolds[0]!.title).toContain("custom compliance pause");
  });

  it("lists every rule that applies", () => {
    const holds = agentHolds(
      {
        ...AGENT,
        budget_blocked: true,
        usage_limited_until: NOW + 1000,
        limited_until: NOW + 1000,
      },
      NOW,
      2,
    );
    expect(holds.map((h) => h.rule)).toEqual(["budget", "usage", "hourly_limit", "approval"]);
  });

  it("counts pending approvals per agent and ignores decided ones", () => {
    const mk = (id: string, agent: string, status: Approval["status"]): Approval => ({
      id,
      kind: "plan",
      title: "t",
      details: "",
      agent_id: agent,
      run_id: "r",
      task_id: null,
      blocked_task: false,
      status,
      decided_by: null,
      decided_at: null,
      reason: null,
      created_at: 1,
      updated_at: 1,
    });
    const counts = pendingByAgent([
      mk("1", "a", "pending"),
      mk("2", "a", "pending"),
      mk("3", "b", "approved"),
    ]);
    expect(counts.get("a")).toBe(2);
    expect(counts.has("b")).toBe(false);
  });
});

describe("run now refused by a budget", () => {
  it("adds what ends the hold to the server's reason", () => {
    const message = budgetRefusalMessage("monthly budget reached", NOW);
    expect(message).toContain("monthly budget reached");
    expect(message).toContain("2026-12-01 00:00 UTC");
    expect(message).toMatch(/raise or remove the budget, or lower the amount held back per run/i);
  });

  it("handles budget_exceeded and budget_fault distinctly", () => {
    const budgetError = new ApiError({ code: "budget_exceeded", message: "monthly budget reached" });
    expect(runNowErrorMessage(budgetError, "fallback")).toMatch(/raise or remove the budget/i);
    const faultError = new ApiError({ code: "budget_fault", message: "spend fault" });
    const faultMsg = runNowErrorMessage(faultError, "fallback");
    expect(faultMsg).toMatch(/Spend could not be recorded/i);
    expect(faultMsg).toMatch(/acknowledge/i);
    expect(faultMsg).not.toMatch(/raise or remove the budget/i);
    const other = new ApiError({ code: "invalid", message: "agent is paused" });
    expect(runNowErrorMessage(other, "fallback")).toBe("agent is paused");
  });
});
