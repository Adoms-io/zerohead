import { describe, expect, it } from "vitest";
import type {
  Activity,
  Agent,
  Approval,
  Budget,
  CostSummaryRow,
  UsageWindow,
} from "../api/types";
import { ApiError } from "../api/types";
import {
  agentHolds,
  budgetRefusalMessage,
  budgetStatus,
  groupWindowsByAdapter,
  incidentsFromActivity,
  isHeld,
  isWindowExhausted,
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
    { agent_id: "a", cost_e7: 1_000_000, unpriced_input_tokens: 0, unpriced_output_tokens: 0 },
    { agent_id: "b", cost_e7: 2_000_000, unpriced_input_tokens: 120, unpriced_output_tokens: 30 },
    { agent_id: "c", cost_e7: 0, unpriced_input_tokens: 500, unpriced_output_tokens: 0 },
  ];

  it("adds priced cost exactly and keeps unpriced tokens separate", () => {
    const t = totalCosts(rows);
    expect(t.pricedE7).toBe(3_000_000);
    expect(t.unpricedInput).toBe(620);
    expect(t.unpricedOutput).toBe(30);
    expect(t.hasUnpriced).toBe(true);
  });

  it("reports no unpriced usage when there is none", () => {
    expect(totalCosts(rows.slice(0, 1)).hasUnpriced).toBe(false);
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

describe("incidentsFromActivity", () => {
  const rows: Activity[] = [
    {
      id: "act-1",
      actor: "system",
      action: "budget.incident",
      entity_type: "budget",
      entity_id: "b-1",
      details: { incident_id: "inc-1", kind: "warning", month: "2026-11", agent_id: null },
      created_at: 100,
    },
    {
      id: "act-2",
      actor: "system",
      action: "budget.incident",
      entity_type: "budget",
      entity_id: "b-1",
      details: { incident_id: "inc-2", kind: "blocked", month: "2026-11", agent_id: "agent-1" },
      created_at: 300,
    },
    {
      id: "act-3",
      actor: "user",
      action: "task.created",
      entity_type: "task",
      entity_id: "t",
      details: {},
      created_at: 400,
    },
    {
      id: "act-4",
      actor: "system",
      action: "budget.incident",
      entity_type: "budget",
      entity_id: "b-1",
      details: { kind: "nonsense", month: "2026-11" },
      created_at: 500,
    },
  ];

  it("keeps only well-formed budget incidents, newest first", () => {
    const out = incidentsFromActivity(rows);
    expect(out.map((i) => i.id)).toEqual(["inc-2", "inc-1"]);
    expect(out[0]).toMatchObject({ kind: "blocked", agentId: "agent-1", budgetId: "b-1" });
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

  it("pending approvals say deciding them ends the wait", () => {
    const [one] = agentHolds(AGENT, NOW, 1);
    expect(one!.rule).toBe("approval");
    expect(one!.title).toBe("Waiting for you: 1 pending approval.");
    expect(one!.ends).toMatch(/after you decide/i);
    expect(agentHolds(AGENT, NOW, 3)[0]!.title).toContain("3 pending approvals");
    // A pending approval is a wait, not a server-side hold.
    expect(isHeld(AGENT, NOW)).toBe(false);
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

  it("only budget_exceeded gets that text", () => {
    const budgetError = new ApiError({ code: "budget_exceeded", message: "monthly budget reached" });
    expect(runNowErrorMessage(budgetError, "fallback")).toMatch(/raise or remove the budget/i);
    const other = new ApiError({ code: "invalid", message: "agent is paused" });
    expect(runNowErrorMessage(other, "fallback")).toBe("agent is paused");
  });
});
