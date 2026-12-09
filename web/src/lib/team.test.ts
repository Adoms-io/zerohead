import { describe, expect, it } from "vitest";
import type { Agent, Budget, CostSummaryRow, Run, Task } from "../api/types";
import {
  ARCHIVE_KEEP_MS,
  agentBudget,
  archiveQuestion,
  agentDisplayName,
  archivedDeletedOn,
  deleteQuestion,
  introductionUnderway,
  introductionWaits,
  knownAgents,
  leadsWords,
  onTheirOwn,
  reportsToWords,
  roleWords,
  runDurationWords,
  runStateWords,
  spendWords,
  spentByAgent,
  teamCounts,
  teamRows,
  teamSentence,
  trustWords,
} from "./team";

const NOW = Date.UTC(2026, 11, 6, 12, 0, 0);

function agent(id: string, name: string, extra: Partial<Agent> = {}): Agent {
  return {
    id,
    name,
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
    ...extra,
  };
}

describe("agents on their own", () => {
  it("leaves them out of the tree and lists them apart, oldest first", () => {
    const agents = [
      agent("ada", "Ada", { created_at: 1 }),
      agent("zed", "Zed", { created_at: 3, independent: true }),
      agent("bo", "Bo", { created_at: 2, reports_to: "ada" }),
      agent("al", "Al", { created_at: 2, independent: true }),
    ];
    expect(teamRows(agents).map((r) => r.agent.name)).toEqual(["Ada", "Bo"]);
    expect(onTheirOwn(agents).map((a) => a.name)).toEqual(["Al", "Zed"]);
  });

  it("is empty when every agent is on the team", () => {
    expect(onTheirOwn([agent("ada", "Ada")])).toEqual([]);
  });
});

describe("teamRows", () => {
  it("puts each manager above its reports, oldest first", () => {
    const rows = teamRows([
      agent("dee", "Dee", { created_at: 4 }),
      agent("cy", "Cy", { created_at: 3, reports_to: "ada" }),
      agent("bo", "Bo", { created_at: 2, reports_to: "ada" }),
      agent("ada", "Ada", { created_at: 1 }),
    ]);
    expect(rows.map((r) => [r.agent.name, r.depth])).toEqual([
      ["Ada", 0],
      ["Bo", 1],
      ["Cy", 1],
      ["Dee", 0],
    ]);
    expect(rows[1]!.manager?.name).toBe("Ada");
    expect(rows[0]!.reports.map((a) => a.name)).toEqual(["Bo", "Cy"]);
  });

  it("goes down as many levels as there are", () => {
    const rows = teamRows([
      agent("a", "A", { created_at: 1 }),
      agent("b", "B", { created_at: 2, reports_to: "a" }),
      agent("c", "C", { created_at: 3, reports_to: "b" }),
    ]);
    expect(rows.map((r) => r.depth)).toEqual([0, 1, 2]);
  });

  it("shows an agent whose manager is not in the company at the top", () => {
    const rows = teamRows([agent("a", "A", { reports_to: "gone" })]);
    expect(rows.map((r) => [r.agent.name, r.depth, r.manager])).toEqual([["A", 0, null]]);
  });

  it("loses nobody when a chain of managers loops back on itself", () => {
    const rows = teamRows([
      agent("a", "A", { created_at: 1, reports_to: "b" }),
      agent("b", "B", { created_at: 2, reports_to: "a" }),
      agent("c", "C", { created_at: 3, reports_to: "c" }),
    ]);
    expect(rows.map((r) => r.agent.name).sort()).toEqual(["A", "B", "C"]);
    expect(rows).toHaveLength(3);
  });

  it("orders agents made at the same time by name, so the order does not move", () => {
    const rows = teamRows([agent("2", "Bo"), agent("1", "Ada")]);
    expect(rows.map((r) => r.agent.name)).toEqual(["Ada", "Bo"]);
  });
});

describe("words about reporting lines", () => {
  it("says who an agent leads", () => {
    expect(leadsWords([])).toBeNull();
    expect(leadsWords([{ name: "Bo" }])).toBe("Leads Bo.");
    expect(leadsWords([{ name: "Bo" }, { name: "Cy" }])).toBe("Leads Bo and Cy.");
    expect(leadsWords([{ name: "Bo" }, { name: "Cy" }, { name: "Dee" }])).toBe("Leads Bo, Cy and Dee.");
    expect(leadsWords([{ name: "Bo" }, { name: "Cy" }, { name: "Dee" }, { name: "Ed" }])).toBe(
      "Leads Bo, Cy and 2 more.",
    );
  });

  it("says who an agent reports to", () => {
    expect(reportsToWords(null)).toBe("Reports to you");
    expect(reportsToWords({ name: "Ada" })).toBe("Reports to Ada");
  });
});

describe("roleWords", () => {
  it("ends the role with a full stop only when more follows", () => {
    expect(roleWords("Engineer")).toBe("Engineer");
    expect(roleWords("Engineer", null, null)).toBe("Engineer");
    expect(roleWords("Engineer", "Reports to Ada.", "Leads Bo.")).toBe("Engineer. Reports to Ada. Leads Bo.");
    expect(roleWords("Head of Ops.", "Leads Bo.")).toBe("Head of Ops. Leads Bo.");
    expect(roleWords("  ", "Leads Bo.")).toBe("Agent. Leads Bo.");
  });
});

describe("teamSentence", () => {
  const counts = (c: Partial<ReturnType<typeof teamCounts>>) => ({ total: 4, needsYou: 0, working: 0, paused: 0, ...c });

  it("says there are no agents, and what to do", () => {
    expect(teamSentence(counts({ total: 0 }))).toMatchObject({
      before: "No agents yet.",
      sub: "Add one, give it a role, and it picks up tasks.",
    });
  });

  it("puts what needs the owner first, the count underlined", () => {
    expect(teamSentence(counts({ needsYou: 2, working: 1 }))).toEqual({
      before: "",
      underlined: "Two agents",
      after: " need you.",
      sub: "Four agents in all, one working.",
    });
    expect(teamSentence(counts({ needsYou: 1 }))).toMatchObject({ underlined: "One agent", after: " needs you." });
  });

  it("says who is at work when nothing needs the owner", () => {
    expect(teamSentence(counts({ working: 2 }))).toMatchObject({
      before: "Two agents are at work.",
      sub: "Four agents in all. No agent needs you.",
    });
    expect(teamSentence(counts({ total: 1, working: 1 })).before).toBe("One agent is at work.");
  });

  it("says the team is quiet, and who is paused", () => {
    expect(teamSentence(counts({}))).toMatchObject({
      before: "Four agents are quiet.",
      sub: "Nobody is working and no agent needs you.",
    });
    expect(teamSentence(counts({ total: 1 })).before).toBe("One agent is quiet.");
    expect(teamSentence(counts({ paused: 1 })).sub).toContain("one paused");
  });

  it("counts in words up to twelve, then digits", () => {
    expect(teamSentence(counts({ total: 13, working: 12 })).before).toBe("Twelve agents are at work.");
    expect(teamSentence(counts({ total: 13, needsYou: 13 })).underlined).toBe("13 agents");
  });

  it("counts from each agent's own line", () => {
    expect(
      teamCounts([
        { agent: { status: "active" }, line: { needsYou: true, ring: "you" } },
        { agent: { status: "active" }, line: { needsYou: false, ring: "working" } },
        { agent: { status: "paused" }, line: { needsYou: false, ring: null } },
      ]),
    ).toEqual({ total: 3, needsYou: 1, working: 1, paused: 1 });
  });
});

describe("spend against a budget", () => {
  const budget = (agentId: string, scope: Budget["scope"] = "agent"): Budget => ({
    id: `b-${agentId}`,
    scope,
    agent_id: scope === "agent" ? agentId : null,
    limit_e7: 500_000_000,
    warn_percent: 80,
    hard_stop: true,
    reservation_e7: 0,
    created_at: 1,
    updated_at: 1,
  });
  const row = (agentId: string, cost: number, estimate = 0): CostSummaryRow => ({
    agent_id: agentId,
    cost_e7: cost,
    estimated_cost_e7: estimate,
    unpriced_input_tokens: 0,
    unpriced_output_tokens: 0,
  });

  it("finds an agent's own budget, never the company's", () => {
    expect(agentBudget("a", [budget("a"), budget("b")])?.id).toBe("b-a");
    expect(agentBudget("a", [budget("x", "company")])).toBeNull();
  });

  it("adds an agent's priced spend and its estimate, exactly", () => {
    const spent = spentByAgent([row("a", 124_000_000, 3_000_000), row("b", 1)]);
    expect(spent.get("a")).toBe(127_000_000);
    expect(spent.get("b")).toBe(1);
  });

  it("says spend of a budget, spend alone, or nothing", () => {
    expect(spendWords(124_000_000, budget("a"))).toBe("$12.40 of $50.00");
    expect(spendWords(undefined, budget("a"))).toBe("$0.00 of $50.00");
    expect(spendWords(124_000_000, null)).toBe("$12.40 this month");
    expect(spendWords(undefined, null)).toBeNull();
    expect(spendWords(0, null)).toBeNull();
  });
});

describe("runStateWords", () => {
  const run = (status: Run["status"], extra: Partial<Run> = {}): Run => ({
    id: "r",
    agent_id: "a",
    task_id: null,
    status,
    started_at: NOW - 180_000,
    finished_at: status === "running" ? null : NOW - 600_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 180_000,
    updated_at: NOW - 600_000,
    ...extra,
  });

  it("says how long a run has gone on, in water", () => {
    expect(runStateWords(run("running"), NOW)).toEqual({ text: "Running, 3 min", tone: "alive" });
  });

  it("says a failed run the owner has not opened in amber, and an opened one with an alert", () => {
    expect(runStateWords(run("failed"), NOW)).toEqual({ text: "Failed", tone: "you" });
    expect(runStateWords(run("failed", { seen_at: NOW }), NOW)).toEqual({
      text: "Failed 10 minutes ago",
      tone: "plain",
      alert: true,
    });
  });

  it("does not make a failure amber on a computer without the seen mark", () => {
    expect(runStateWords(run("failed"), NOW, false).tone).toBe("plain");
  });

  it("says how a finished, stopped or timed out run ended", () => {
    expect(runStateWords(run("succeeded"), NOW).text).toBe("Finished 10 minutes ago");
    expect(runStateWords(run("cancelled"), NOW).text).toBe("Stopped 10 minutes ago");
    expect(runStateWords(run("timed_out"), NOW).text).toBe("Timed out 10 minutes ago");
    expect(runStateWords(run("queued"), NOW).text).toBe("Starting");
  });
});

describe("trustWords", () => {
  it("says whether an agent's pages wait for review", () => {
    expect(trustWords("trusted").main).toBe("Writes pages directly");
    expect(trustWords("low").main).toBe("Pages wait for your review");
  });
});

describe("runDurationWords", () => {
  const at = (started: number | null, finished: number | null) => ({ started_at: started, finished_at: finished });
  it("says how long a run took, and nothing when it took under a second", () => {
    expect(runDurationWords(at(NOW - 90_000, NOW), NOW)).toBe("1m 30s");
    expect(runDurationWords(at(NOW - 400, NOW), NOW)).toBe("");
    expect(runDurationWords(at(null, null), NOW)).toBe("");
  });
});

describe("the archive's words", () => {
  // Noon on the device's own clock: the date said is local, so the test holds in every time zone.
  const NOW = new Date(2026, 11, 6, 12).getTime();
  const ADA = agent("a", "Ada");
  const BO = agent("b", "Bo", { reports_to: "a" });

  it("says exactly what archiving does", () => {
    const archivedAt = NOW;
    expect(
      archiveQuestion(BO, { openTasks: 3, manager: ADA, reports: [agent("c", "Cy")] }, NOW),
    ).toEqual({
      title: "Archive Bo?",
      body: "Bo stops working. Its 3 open tasks become unassigned and Ada now manages Cy. Bo is deleted for good on 5 Jan; until then you can restore it.",
    });
    expect(archivedDeletedOn(archivedAt)).toBe("5 Jan");
  });

  it("says one task, several reports and the owner", () => {
    expect(
      archiveQuestion(ADA, { openTasks: 1, manager: null, reports: [BO, agent("c", "Cy")] }, NOW).body,
    ).toBe(
      "Ada stops working. Its open task becomes unassigned and Bo and Cy now report to you. Ada is deleted for good on 5 Jan; until then you can restore it.",
    );
    expect(archiveQuestion(ADA, { openTasks: 0, manager: null, reports: [] }, NOW).body).toBe(
      "Ada stops working. Ada is deleted for good on 5 Jan; until then you can restore it.",
    );
  });

  it("keeps the agent 30 days", () => {
    expect(ARCHIVE_KEEP_MS).toBe(30 * 24 * 60 * 60 * 1000);
    expect(archivedDeletedOn(new Date(2026, 0, 1, 12).getTime())).toBe("31 Jan");
  });

  it("asks before deleting for good", () => {
    expect(deleteQuestion(BO)).toEqual({
      title: "Delete Bo for good?",
      body: "Its settings, instructions and own files are removed now. Past runs and costs keep its name.",
    });
  });
  it("names every agent a past record may name, a deleted one as deleted", () => {
    const ada = { ...BO, id: "ada", name: "Ada" } as Agent;
    const cy = { ...BO, id: "cy", name: "Cy", archived_at: 5 } as Agent;
    const gone = { ...BO, archived_at: 5, deleted_at: 9 } as Agent;
    expect(knownAgents(undefined, [cy], [gone])).toBeUndefined();
    expect(knownAgents([ada], undefined, undefined)?.map((a) => a.name)).toEqual(["Ada"]);
    expect(knownAgents([ada], [cy], [gone])?.map((a) => a.name)).toEqual([
      "Ada",
      "Cy",
      "Bo, deleted",
    ]);
  });

  it("says a deleted agent's name as deleted, wherever one agent is read", () => {
    expect(agentDisplayName(BO)).toBe("Bo");
    const archived: Agent = { ...BO, archived_at: 5 };
    const deleted: Agent = { ...BO, archived_at: 5, deleted_at: 9 };
    expect(agentDisplayName(archived)).toBe("Bo");
    expect(agentDisplayName(deleted)).toBe("Bo, deleted");
  });
});

describe("introductionUnderway", () => {
  // The introduction task is made with the agent, in one transaction, so it carries the agent's
  // `created_at` (`create_agent_with_introduction`).
  const BO = agent("bo", "Bo", { created_at: 500 });
  const intro: Task = {
    id: "t-intro",
    number: 1,
    title: "Get to know the company and write your instructions",
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: "bo",
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 0,
    blocked_by: [],
    created_at: 500,
    updated_at: 500,
  };
  const run = (status: Run["status"], extra: Partial<Run> = {}): Run => ({
    id: "r",
    agent_id: "bo",
    task_id: "t-intro",
    status,
    started_at: 600,
    finished_at: status === "running" || status === "queued" ? null : 700,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: 600,
    updated_at: 600,
    ...extra,
  });

  it("is true only while a run of the introduction is queued or running", () => {
    expect(introductionUnderway(BO, [intro], [run("queued")], false)).toBe(true);
    expect(introductionUnderway(BO, [intro], [run("running")], false)).toBe(true);
  });

  it("is false before any run starts: a tool not connected leaves the wake-up pending", () => {
    expect(introductionUnderway(BO, [intro], [], false)).toBe(false);
  });

  it("is false when the tool is not connected or a hold stops it, even with a run listed", () => {
    expect(introductionUnderway(BO, [intro], [run("queued")], true)).toBe(false);
  });

  it("waits for Resume for a hired agent whose first draft another agent wrote (`plan/21`)", () => {
    const hired = { ...BO, status: "paused" as const, instructions: "Test things.", instructions_author: "agent:ada" as const };
    expect(introductionWaits(hired, [intro], [])).toBe(true);
    // Written by itself or by the owner, the introduction is over.
    expect(introductionWaits({ ...hired, instructions_author: "agent:bo" }, [intro], [])).toBe(false);
    expect(introductionWaits({ ...hired, instructions_author: "user" }, [intro], [])).toBe(false);
  });

  it("is false for a paused, archived or deleted agent", () => {
    const r = [run("running")];
    expect(introductionUnderway({ ...BO, status: "paused" }, [intro], r, false)).toBe(false);
    expect(introductionUnderway({ ...BO, archived_at: 900 }, [intro], r, false)).toBe(false);
    expect(introductionUnderway({ ...BO, deleted_at: 900 }, [intro], r, false)).toBe(false);
  });

  it("is false once the run ended, whether it failed, timed out, was cancelled or wrote nothing", () => {
    for (const status of ["failed", "timed_out", "cancelled", "succeeded"] as const) {
      expect(introductionUnderway(BO, [intro], [run(status)], false)).toBe(false);
    }
  });

  it("is false once the instructions are written or the task is closed", () => {
    const r = [run("running")];
    expect(introductionUnderway({ ...BO, instructions: "Be kind." }, [intro], r, false)).toBe(false);
    expect(introductionUnderway(BO, [{ ...intro, status: "done" }], r, false)).toBe(false);
    expect(introductionUnderway(BO, [{ ...intro, status: "cancelled" }], r, false)).toBe(false);
  });

  it("is false for a run of any other task", () => {
    const other: Task = { ...intro, id: "t-other", created_at: 800 };
    const r = [run("running", { task_id: "t-other" })];
    expect(introductionUnderway(BO, [intro, other], r, false)).toBe(false);
    // A task the owner gave it later is not its introduction, even when it is the only one.
    expect(introductionUnderway(BO, [other], r, false)).toBe(false);
  });
});
