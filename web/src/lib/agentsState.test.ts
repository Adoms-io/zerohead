import { describe, expect, it } from "vitest";
import type { Agent, AgentHold, Approval, Budget, Connector, MemoryProposal, Run, Trigger } from "../api/types";
import {
  agentLine,
  computeAgentsState,
  countWord,
  finishedToday,
  homeSentence,
  setupSteps,
  tabTitle,
  visibleNeeds,
  type AgentsStateInput,
  type AgentsStateResult,
} from "./agentsState";
import { formatMoneyE7 } from "./money";

const NOW = Date.UTC(2026, 10, 30, 12, 0, 0);

function agent(id: string, holds: AgentHold[] = [], extra: Partial<Agent> = {}): Agent {
  return {
    id,
    name: id.toUpperCase(),
    title: "Designer",
    reports_to: null,
    adapter: "claude_code",
    adapter_config: {},
    status: "active",
    trust: "trusted",
    heartbeat_interval_s: null,
    instructions: "",
    created_at: 1,
    updated_at: 1,
    ...(holds.length ? { holds } : {}),
    ...extra,
  };
}

function run(id: string, agentId: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: agentId,
    task_id: null,
    status,
    started_at: NOW - 60_000,
    finished_at: status === "running" || status === "queued" ? null : NOW - 1_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 60_000,
    updated_at: NOW - 1_000,
    ...extra,
  };
}

function approval(id: string, agentId: string, createdAt: number, extra: Partial<Approval> = {}): Approval {
  return {
    id,
    kind: "risky_step",
    title: "Run the migration",
    details: "",
    agent_id: agentId,
    run_id: "r",
    task_id: null,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: createdAt,
    updated_at: createdAt,
    ...extra,
  };
}

const proposal = (id: string, createdAt: number): MemoryProposal => ({
  id,
  path: "policies/refunds.md",
  content: "# Refund policy",
  author: { id: "agent:d", name: "D" },
  message: "",
  created_at: createdAt,
});

const companyBudget: Budget = {
  id: "b-company",
  scope: "company",
  agent_id: null,
  limit_e7: 2_000_000_000,
  warn_percent: 80,
  hard_stop: true,
  reservation_e7: 5_000_000,
  created_at: 1,
  updated_at: 1,
};

const COMPANY_HOLD: AgentHold = { type: "budget_reached", budget_id: "b-company", scope: "company" };
const OWN_HOLD: AgentHold = { type: "budget_reached", budget_id: "b-own", scope: "agent" };
const TEAM_HOLD: AgentHold = { type: "budget_reached", budget_id: "b-team", scope: "team" };
const RESERVED: AgentHold = { type: "budget_reserved", budget_id: "b-company", scope: "company" };
const FAULT: AgentHold = { type: "spend_fault" };
const USAGE: AgentHold = {
  type: "usage_exhausted",
  adapter: "claude_code",
  label: "five_hour",
  resets_at: NOW + 3_600_000,
};

function input(extra: Partial<AgentsStateInput> = {}): AgentsStateInput {
  return {
    agents: [agent("a"), agent("b")],
    approvals: [],
    proposals: [],
    budgets: { budgets: [] },
    unseenFailed: [],
    runs: [],
    ...extra,
  };
}

describe("the agents' state", () => {
  it("is quiet when nothing applies", () => {
    const result = computeAgentsState(input());
    expect(result.state).toBe("quiet");
    expect(result.needs).toEqual([]);
  });

  it("is working while a run is going", () => {
    const result = computeAgentsState(input({ runs: [run("r1", "a", "running"), run("r0", "b", "succeeded")] }));
    expect(result.state).toBe("working");
    expect(result.runningAgentIds).toEqual(["a"]);
  });

  it("is stopped by a spend fault, with one way out first", () => {
    const fault = { raised_at: 5, detail: "disk full" };
    const result = computeAgentsState(
      input({
        agents: [agent("a", [FAULT]), agent("b", [FAULT])],
        budgets: { budgets: [], fault },
        approvals: [approval("p1", "a", 1)],
        runs: [run("r1", "a", "running")],
      }),
    );
    expect(result.state).toBe("stopped");
    expect(result.stoppedBy).toBe("spend_fault");
    expect(result.needs.map((n) => n.kind)).toEqual(["spend_fault", "approval"]);
  });

  it("is stopped when every agent is held by the company budget", () => {
    const result = computeAgentsState(
      input({
        agents: [agent("a", [COMPANY_HOLD]), agent("b", [COMPANY_HOLD, OWN_HOLD])],
        budgets: { budgets: [companyBudget] },
      }),
    );
    expect(result.state).toBe("stopped");
    expect(result.stoppedBy).toBe("company_budget");
    expect(result.needs[0]).toMatchObject({ kind: "company_budget", budget: companyBudget });
  });

  it("is not stopped when only some agents are held by the company budget, or there are none", () => {
    expect(
      computeAgentsState(input({ agents: [agent("a", [COMPANY_HOLD]), agent("b")] })).state,
    ).toBe("quiet");
    expect(computeAgentsState(input({ agents: [] })).state).toBe("quiet");
  });

  it("needs the owner for a pending approval of any kind, over working", () => {
    const external = approval("p1", "a", 1, { kind: "external_action" });
    const result = computeAgentsState(
      input({ approvals: [external], runs: [run("r1", "b", "running")] }),
    );
    expect(result.state).toBe("needs");
    expect(result.needs).toHaveLength(1);
    expect(result.runningAgentIds).toEqual(["b"]);
  });

  it("needs the owner for a memory proposal waiting for review", () => {
    expect(computeAgentsState(input({ proposals: [proposal("m1", 1)] })).state).toBe("needs");
  });

  it("needs the owner for an agent held by its own budget", () => {
    const result = computeAgentsState(input({ agents: [agent("a", [OWN_HOLD]), agent("b")] }));
    expect(result.state).toBe("needs");
    expect(result.needs.map((n) => n.kind)).toEqual(["held_agent"]);
  });

  it("needs the owner once for a team held by its team budget, naming the team", () => {
    const teamBudget: Budget = { ...companyBudget, id: "b-team", scope: "team", team_id: "t-design" };
    const design = { id: "t-design", name: "Design", created_at: 1, updated_at: 1 };
    const result = computeAgentsState(
      input({
        agents: [agent("a", [TEAM_HOLD]), agent("b", [TEAM_HOLD]), agent("c")],
        budgets: { budgets: [teamBudget] },
        teams: [design],
      }),
    );
    expect(result.state).toBe("needs");
    expect(result.needs).toEqual([
      { kind: "held_team", key: "held_team:b-team", team: design, budget: teamBudget },
    ]);
  });

  it("does not need the owner for a full usage window", () => {
    expect(computeAgentsState(input({ agents: [agent("a", [USAGE]), agent("b", [USAGE])] })).state).toBe(
      "quiet",
    );
  });

  it("counts a run waiting for room in the budget as neither running nor needing the owner", () => {
    const result = computeAgentsState(
      input({ agents: [agent("a", [RESERVED]), agent("b")], runs: [run("r1", "a", "queued")] }),
    );
    expect(result.state).toBe("quiet");
    expect(result.running).toEqual([]);
  });

  it("needs the owner for a failed run until it is seen", () => {
    const unseen = run("r1", "a", "failed");
    expect(computeAgentsState(input({ unseenFailed: [unseen] })).state).toBe("needs");
    const seen = { ...unseen, seen_at: NOW };
    expect(computeAgentsState(input({ unseenFailed: [seen], runs: [seen] })).state).toBe("quiet");
  });

  it("orders what needs the owner: way out, approvals oldest first, held agents, proposals, failed runs", () => {
    const result = computeAgentsState(
      input({
        agents: [agent("a", [OWN_HOLD]), agent("b")],
        approvals: [approval("new", "b", 20), approval("old", "b", 10)],
        proposals: [proposal("m2", 30), proposal("m1", 5)],
        unseenFailed: [run("r1", "a", "failed")],
      }),
    );
    expect(result.needs.map((n) => n.key)).toEqual([
      "approval:old",
      "approval:new",
      "held:a",
      "proposal:m1",
      "proposal:m2",
      "run:r1",
    ]);
    expect(visibleNeeds(result.needs, false).map((n) => n.key)).toEqual([
      "approval:old",
      "approval:new",
      "held:a",
    ]);
    expect(visibleNeeds(result.needs, true)).toHaveLength(6);
  });
});

describe("the tab's title", () => {
  const of = (state: AgentsStateResult["state"], needs = 0, working = 0): AgentsStateResult => ({
    state,
    stoppedBy: state === "stopped" ? "spend_fault" : null,
    needs: Array.from({ length: needs }, () => ({}) as AgentsStateResult["needs"][number]),
    running: [],
    runningAgentIds: Array.from({ length: working }, (_, i) => `a${i}`),
  });

  it("says Home's sentence, without its full stop, and only the name when all is quiet", () => {
    expect(tabTitle(null)).toBe("zerohead");
    expect(tabTitle(of("quiet"))).toBe("zerohead");
    expect(tabTitle(of("working", 0, 2))).toBe("Two agents are at work · zerohead");
    expect(tabTitle(of("needs", 1, 1))).toBe("One thing needs you · zerohead");
    expect(tabTitle(of("stopped"))).toBe("Everything is stopped · zerohead");
  });
});

describe("Home's sentence", () => {
  const name = (id: string) => id.toUpperCase();
  const words = (n: Parameters<typeof homeSentence>[0]) =>
    homeSentence(n, name, { now: NOW, formatMoney: formatMoneyE7 });

  it("says the count in words up to twelve", () => {
    expect([1, 3, 12, 13].map(countWord)).toEqual(["one", "three", "twelve", "13"]);
  });

  it("underlines the thing counted when it needs the owner", () => {
    const three = computeAgentsState(
      input({
        approvals: [approval("p1", "a", 1), approval("p2", "a", 2), approval("p3", "b", 3)],
        runs: [run("r1", "b", "running")],
      }),
    );
    expect(words(three)).toEqual({
      before: "",
      underlined: "Three things",
      after: " need you.",
      sub: "B keeps working in the meantime.",
    });
    const one = computeAgentsState(input({ proposals: [proposal("m", 1)] }));
    expect(words(one)).toMatchObject({ underlined: "One thing", after: " needs you." });
    expect(words(one).sub).toBe("No agent is working right now.");
  });

  it("counts agents at work, not runs", () => {
    const two = computeAgentsState(
      input({ runs: [run("r1", "a", "running"), run("r2", "b", "running")] }),
    );
    expect(words(two).before).toBe("Two agents are at work.");
    const one = computeAgentsState(input({ runs: [run("r1", "a", "running")] }));
    expect(words(one).before).toBe("One agent is at work.");
  });

  it("says all quiet, and why everything is stopped", () => {
    expect(words(computeAgentsState(input())).before).toBe("All quiet.");
    const stopped = computeAgentsState(
      input({
        agents: [agent("a", [COMPANY_HOLD])],
        budgets: { budgets: [companyBudget] },
      }),
    );
    expect(words(stopped)).toEqual({
      before: "Everything is ",
      underlined: "stopped",
      after: ".",
      sub: "November's $200.00 budget is spent, so no agent will start a run.",
    });
  });
});

describe("an agent's line", () => {
  const ctx = { runningRun: null, taskTitle: null, pendingApprovals: 0, now: NOW };

  it("follows plan/07 §3", () => {
    const working = run("r1", "a", "running");
    expect(agentLine(agent("a"), { ...ctx, runningRun: working, taskTitle: "Fix the login redirect" })).toEqual({
      text: "Fix the login redirect",
      needsYou: false,
      ring: "working",
    });
    expect(agentLine(agent("a"), { ...ctx, runningRun: working }).text).toBe("Working");
    expect(agentLine(agent("a"), { ...ctx, pendingApprovals: 2 })).toEqual({
      text: "Waiting on you",
      needsYou: true,
      ring: "you",
    });
    expect(agentLine(agent("a", [OWN_HOLD]), ctx).text).toBe("Held, budget used up");
    expect(agentLine(agent("a", [COMPANY_HOLD]), ctx).text).toBe("Held, company budget used up");
    expect(agentLine(agent("a", [TEAM_HOLD]), ctx)).toEqual({
      text: "Held, team budget used up",
      needsYou: true,
      ring: "you",
    });
    expect(agentLine(agent("a", [FAULT]), ctx)).toMatchObject({
      text: "Held until you acknowledge",
      ring: "you",
    });
    expect(agentLine(agent("a", [USAGE]), ctx)).toEqual({
      text: `Paused until ${new Date(NOW + 3_600_000).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" })}, usage window full`,
      needsYou: false,
      ring: null,
    });
    expect(agentLine(agent("a", [RESERVED]), ctx)).toEqual({
      text: "Waiting for room in the budget",
      needsYou: false,
      ring: null,
    });
    expect(agentLine(agent("a"), ctx)).toEqual({ text: "Designer, idle", needsYou: false, ring: null });
    expect(agentLine(agent("a", [], { status: "paused" }), ctx).text).toBe("Designer, paused");
  });

  it("puts being held or waiting on the owner before running", () => {
    const working = run("r1", "a", "running");
    expect(agentLine(agent("a", [OWN_HOLD]), { ...ctx, runningRun: working }).ring).toBe("you");
    expect(agentLine(agent("a"), { ...ctx, runningRun: working, pendingApprovals: 1 }).text).toBe(
      "Waiting on you",
    );
  });
});

describe("Finished today", () => {
  it("lists the runs that ended today, newest first, at most five", () => {
    const today = new Date(NOW);
    today.setHours(0, 0, 0, 0);
    const runs = [
      run("yesterday", "a", "succeeded", { finished_at: today.getTime() - 1 }),
      run("going", "a", "running"),
      ...Array.from({ length: 6 }, (_, i) =>
        run(`r${i}`, "a", i === 2 ? "failed" : "succeeded", { finished_at: today.getTime() + i * 1000 }),
      ),
    ];
    expect(finishedToday(runs, NOW).map((r) => r.id)).toEqual(["r5", "r4", "r3", "r2", "r1"]);
  });
});

describe("setup steps", () => {
  it("are done from what exists", () => {
    const none = setupSteps({ agents: 0, tasks: 0, memoryPages: 0, notificationsDone: false });
    expect(none.filter((s) => !s.done)).toHaveLength(4);
    const some = setupSteps({ agents: 2, tasks: 0, memoryPages: 1, notificationsDone: true });
    expect(some.filter((s) => !s.done).map((s) => s.key)).toEqual(["task"]);
    expect(some.map((s) => s.to)).toEqual(["/agents", "/tasks", "/memory/new", "/settings/notifications"]);
  });

  it("omits notifications when includeNotifications is false", () => {
    const remote = setupSteps({
      agents: 0,
      tasks: 0,
      memoryPages: 0,
      notificationsDone: false,
      includeNotifications: false,
    });
    expect(remote.map((s) => s.key)).toEqual(["agent", "task", "memory"]);
    expect(remote.filter((s) => !s.done)).toHaveLength(3);
  });
});

describe("an agent tool that is not connected", () => {
  const tools = [
    {
      harness: "claude_code",
      label: "Claude Code",
      program: "claude",
      state: "not_connected",
      install: { supported: true, command: "x", vendor_url: "https://v.test" },
    },
  ] as unknown as NonNullable<AgentsStateInput["harnesses"]>;

  it("needs the owner once, after a stop and before approvals, and counts in Home's sentence", () => {
    const result = computeAgentsState({
      agents: [agent("ada"), agent("bo")],
      approvals: [approval("ap1", "ada", 5)],
      proposals: [],
      budgets: { budgets: [] },
      unseenFailed: [],
      runs: [],
      harnesses: tools,
    });
    expect(result.state).toBe("needs");
    expect(result.needs.map((need) => need.kind)).toEqual(["tool_not_connected", "approval"]);
    const first = result.needs[0];
    expect(first?.kind === "tool_not_connected" && first.agents.map((a) => a.id)).toEqual(["ada", "bo"]);
    expect(homeSentence(result, (id) => id, { now: NOW, formatMoney: formatMoneyE7 }).underlined).toBe(
      "Two things",
    );
  });

  it("is nothing for paused agents, other adapters, or a computer that has no tools", () => {
    const base = { approvals: [], proposals: [], budgets: { budgets: [] }, unseenFailed: [], runs: [] };
    const state = (agents: Agent[], harnesses: AgentsStateInput["harnesses"]) =>
      computeAgentsState({ ...base, agents, harnesses }).needs;
    expect(state([agent("ada", [], { status: "paused" })], tools)).toEqual([]);
    expect(state([agent("ada", [], { adapter: "http" })], tools)).toEqual([]);
    expect(state([agent("ada")], undefined)).toEqual([]);
  });

  it("is the first thing an agent's line says, in amber", () => {
    const line = agentLine(agent("ada"), {
      runningRun: null,
      taskTitle: null,
      pendingApprovals: 0,
      now: NOW,
      waitingFor: tools[0]!,
    });
    expect(line).toEqual({ text: "Claude Code is not connected", needsYou: true, ring: "you" });
  });
});

describe("an OpenRouter key that is not set (plan/15)", () => {
  const base = { approvals: [], proposals: [], budgets: { budgets: [] }, unseenFailed: [], runs: [] };
  const onOpenRouter = (id: string, extra: Partial<Agent> = {}) =>
    agent(id, [], { adapter: "pi", adapter_config: { provider: "openrouter", model: "a/b" }, ...extra });

  it("needs the owner once for the agents that wait, with their runs", () => {
    const result = computeAgentsState({
      ...base,
      agents: [onOpenRouter("ada"), onOpenRouter("bo", { adapter: "opencode", adapter_config: { model: "openrouter/a/b" } }), agent("cy")],
      approvals: [approval("ap1", "cy", 5)],
      openRouterKeySet: false,
      openRouterWaiting: [{ agent_id: "ada", runs: 3 }],
    });
    expect(result.needs.map((need) => need.kind)).toEqual(["openrouter_key_missing", "approval"]);
    const first = result.needs[0];
    expect(first?.kind === "openrouter_key_missing" && first.agents.map((a) => a.id)).toEqual(["ada", "bo"]);
    expect(first?.kind === "openrouter_key_missing" && first.runs).toEqual({ ada: 3 });
  });

  it("is nothing with a key, an older computer, an agent's own key, or a paused agent", () => {
    const needs = (agents: Agent[], openRouterKeySet: boolean | undefined) =>
      computeAgentsState({ ...base, agents, openRouterKeySet }).needs;
    expect(needs([onOpenRouter("ada")], true)).toEqual([]);
    expect(needs([onOpenRouter("ada")], undefined)).toEqual([]);
    expect(
      needs([onOpenRouter("ada", { adapter_config: { provider: "openrouter", model: "a/b", env: { OPENROUTER_API_KEY: { set: true } } } })], false),
    ).toEqual([]);
    expect(needs([onOpenRouter("ada", { status: "paused" })], false)).toEqual([]);
    expect(needs([agent("ada", [], { adapter: "pi", adapter_config: { model: "a/b" } })], false)).toEqual([]);
  });
});

describe("an expired Composio account", () => {
  const composio = (
    id: string,
    name: string,
    status: "active" | "pending" | "expired" | "failed" | "disconnected",
    enabled = true,
  ): Connector => ({
    id,
    kind: "composio",
    slug: name.toLowerCase(),
    name,
    url: "",
    auth: { type: "none" },
    headers: {},
    enabled,
    approval: { type: "always" },
    preset: null,
    credential_set: false,
    composio: {
      toolkit: name.toLowerCase(),
      version: "20260101_00",
      account_id: "ca-1",
      account_status: status,
      imported: false,
    },
    created_at: 1,
    updated_at: 1,
  });

  it("needs the owner for an enabled expired Composio connector and ignores active, pending, unfinished (failed) or disabled ones", () => {
    const result = computeAgentsState(
      input({
        connectors: [
          composio("c-gmail", "Gmail", "expired", true),
          composio("c-slack", "Slack", "active", true),
          composio("c-linear", "Linear", "pending", true),
          composio("c-github", "GitHub", "failed", true),
          composio("c-notion", "Notion", "expired", false),
        ],
      }),
    );
    expect(result.state).toBe("needs");
    expect(result.needs.map((n) => n.kind)).toEqual(["composio_expired"]);
    expect(result.needs[0]).toMatchObject({
      kind: "composio_expired",
      connector: { id: "c-gmail", name: "Gmail" },
    });
  });

  it("needs the owner for a trigger held at its cap, named with its app, and not for a paused one", () => {
    const trigger = (id: string, extra: Partial<Trigger>): Trigger => ({
      id,
      connector_id: "c-gmail",
      toolkit: "gmail",
      slug: "GMAIL_NEW_GMAIL_MESSAGE",
      name: "New email",
      config: {},
      rule: "create_task",
      agent_id: "a",
      per_hour: 6,
      per_day: 30,
      resume: "owner",
      paused: false,
      tasks_today: 30,
      created_at: 0,
      updated_at: 0,
      ...extra,
    });
    const held = { cap: "day" as const, limit: 30, since: 0 };
    const result = computeAgentsState(
      input({
        connectors: [composio("c-gmail", "Gmail", "active", true)],
        triggers: [
          trigger("t1", { held }),
          trigger("t2", {}),
          trigger("t3", { held, paused: true }),
          trigger("t4", { held, rule: "record" }),
        ],
      }),
    );
    expect(result.state).toBe("needs");
    expect(result.needs.map((n) => n.key)).toEqual(["trigger:t1"]);
    expect(result.needs[0]).toMatchObject({ kind: "trigger_held", appName: "Gmail" });
  });
});
