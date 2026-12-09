import { describe, expect, it, vi } from "vitest";
import type { Agent, AgentHold, Run, Task } from "../api/types";
import {
  applyExtraFilters,
  filterTasks,
  groupTasks,
  keepTaskGrouping,
  readTaskGrouping,
  TASK_GROUPING_KEY,
  finishedTodayCount,
  isOpenTask,
  latestRunsByTask,
  parseTaskFilter,
  sortTasks,
  taskCostWords,
  taskState,
  tasksSentence,
  waitingTaskIds,
  type TaskStateFacts,
} from "./tasks";

const NOW = Date.UTC(2026, 10, 30, 12, 0, 0);

function task(id: string, extra: Partial<Task> = {}): Task {
  return {
    id,
    number: Number(id.replace(/\D/g, "") || 1),
    title: `Task ${id}`,
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: "ada",
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    status_version: 0,
    blocked_by: [],
    created_at: NOW - 3_600_000,
    updated_at: NOW - 600_000,
    ...extra,
  };
}

function run(id: string, taskId: string | null, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: "ada",
    task_id: taskId,
    status,
    started_at: NOW - 180_000,
    finished_at: status === "running" || status === "queued" ? null : NOW - 1_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 180_000,
    updated_at: NOW - 1_000,
    ...extra,
  };
}

function agent(holds: AgentHold[] = []): Agent {
  return {
    id: "ada",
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
    ...(holds.length ? { holds } : {}),
  };
}

describe("the filters", () => {
  const tasks = [
    task("t1"),
    task("t2", { status: "done" }),
    task("t3", { status: "cancelled" }),
    task("t4", { status: "in_progress" }),
    task("t5", { status: "blocked" }),
  ];

  it("keeps the choice in the address: Open unless it says otherwise", () => {
    expect(parseTaskFilter(null)).toBe("open");
    expect(parseTaskFilter("waiting")).toBe("waiting");
    expect(parseTaskFilter("finished")).toBe("finished");
    expect(parseTaskFilter("all")).toBe("all");
    expect(parseTaskFilter("nonsense")).toBe("open");
  });

  it("Open is every task not done or cancelled; Finished is done or cancelled; All is every task", () => {
    const none = new Set<string>();
    expect(filterTasks(tasks, "open", none).map((t) => t.id)).toEqual(["t1", "t4", "t5"]);
    expect(filterTasks(tasks, "finished", none).map((t) => t.id)).toEqual(["t2", "t3"]);
    expect(filterTasks(tasks, "all", none)).toHaveLength(5);
    expect(isOpenTask(task("x", { status: "in_review" }))).toBe(true);
  });

  it("Waiting on you is a task with a pending approval or a failed run not yet opened", () => {
    const waiting = waitingTaskIds({
      approvals: [
        { task_id: "t1", status: "pending" },
        { task_id: "t2", status: "approved" },
        { task_id: null, status: "pending" },
      ],
      unseenFailed: [
        { task_id: "t4", status: "failed", seen_at: null },
        // Opened: no longer needs the owner. Timed out: a question left to the owner, not counted.
        { task_id: "t5", status: "failed", seen_at: 5 },
        { task_id: "t3", status: "timed_out", seen_at: null },
      ],
    });
    expect([...waiting].sort()).toEqual(["t1", "t4"]);
    expect(filterTasks(tasks, "waiting", waiting).map((t) => t.id)).toEqual(["t1", "t4"]);
    // A computer without the seen mark sends no failed runs: only approvals count.
    expect([...waitingTaskIds({ approvals: [{ task_id: "t1", status: "pending" }], unseenFailed: [] })]).toEqual(["t1"]);
  });

  it("narrows by status, agent and project before it counts", () => {
    const list = [
      task("a", { assignee_agent_id: "ada", project_id: "p1" }),
      task("b", { assignee_agent_id: null, project_id: null, status: "backlog" }),
      task("c", { assignee_agent_id: "bo", project_id: "p1", status: "done" }),
    ];
    const ids = (extra: Parameters<typeof applyExtraFilters>[1]) =>
      applyExtraFilters(list, extra).map((t) => t.id);
    const empty = { status: "" as const, agent: "", project: "" };
    expect(ids(empty)).toEqual(["a", "b", "c"]);
    expect(ids({ ...empty, agent: "ada" })).toEqual(["a"]);
    expect(ids({ ...empty, agent: "__unassigned__" })).toEqual(["b"]);
    expect(ids({ ...empty, project: "p1" })).toEqual(["a", "c"]);
    expect(ids({ ...empty, project: "__none__" })).toEqual(["b"]);
    expect(ids({ ...empty, status: "done" })).toEqual(["c"]);
  });

  it("lists what waits first, then what runs, then the rest newest first", () => {
    const list = [
      task("t1", { updated_at: 5 }),
      task("t2", { updated_at: 9 }),
      task("t3", { updated_at: 1 }),
      task("t4", { updated_at: 7 }),
    ];
    expect(sortTasks(list, new Set(["t3"]), new Set(["t1"])).map((t) => t.id)).toEqual(["t3", "t1", "t2", "t4"]);
  });
});

describe("a task's state in words", () => {
  const facts = (extra: Partial<TaskStateFacts> = {}): TaskStateFacts => ({
    agent: agent(),
    approval: false,
    failedUnseen: false,
    runs: [],
    now: NOW,
    ...extra,
  });

  it("waits on the owner for an approval, and says Failed for a run not yet opened", () => {
    expect(taskState(task("t1"), facts({ approval: true }))).toMatchObject({ text: "Waiting on you", tone: "you", ring: "you" });
    expect(taskState(task("t1"), facts({ failedUnseen: true }))).toMatchObject({ text: "Failed", tone: "you" });
  });

  it("runs, with how long", () => {
    const s = taskState(task("t1"), facts({ runs: [run("r1", "t1", "running")] }));
    expect(s).toMatchObject({ text: "Running, 3 min", tone: "alive", ring: "working" });
    expect(
      taskState(task("t1"), facts({ runs: [run("r1", "t1", "running", { started_at: NOW - 1_000 })] })).text,
    ).toBe("Running, just started");
    expect(taskState(task("t1"), facts({ runs: [run("r1", "t1", "queued")] })).text).toBe("Starting");
  });

  it("says a hold in the agent's own words, in amber", () => {
    const held = (hold: AgentHold) => taskState(task("t1"), facts({ agent: agent([hold]) }));
    expect(held({ type: "budget_reached", scope: "agent" } as AgentHold)).toMatchObject({
      text: "Held, budget used up",
      tone: "you",
    });
    expect(held({ type: "budget_reached", scope: "company" } as AgentHold).text).toBe("Held, company budget used up");
    expect(held({ type: "budget_reached", scope: "team" } as AgentHold)).toMatchObject({
      text: "Held, team budget used up",
      tone: "you",
    });
    expect(held({ type: "spend_fault" } as AgentHold).text).toBe("Held until you acknowledge");
  });

  it("falls back to the task's own status", () => {
    const text = (extra: Partial<Task>, f: Partial<TaskStateFacts> = {}) => taskState(task("t1", extra), facts(f)).text;
    expect(text({})).toBe("Next up");
    expect(text({ assignee_agent_id: null })).toBe("Needs an agent");
    expect(text({ status: "backlog" })).toBe("Backlog");
    expect(text({ status: "in_progress" })).toBe("In progress");
    expect(text({ status: "in_review" })).toBe("In review");
    expect(text({ status: "blocked" })).toBe("Blocked");
    expect(text({ status: "done" })).toBe("Finished 10 minutes ago");
    expect(text({ status: "cancelled" })).toBe("Cancelled");
    // A failed run the owner has opened is plain words with an alert.
    expect(taskState(task("t1"), facts({ runs: [run("r1", "t1", "failed", { seen_at: 3 })] }))).toMatchObject({
      text: "Last run failed",
      tone: "plain",
      alert: true,
    });
    // A finished task is never held or running.
    expect(text({ status: "done" }, { agent: agent([{ type: "spend_fault" } as AgentHold]) })).toBe("Finished 10 minutes ago");
  });

  it("groups the latest runs by task", () => {
    const byTask = latestRunsByTask([run("r3", "t1", "running"), run("r2", null, "running"), run("r1", "t1", "failed")]);
    expect(byTask.get("t1")?.map((r) => r.id)).toEqual(["r3", "r1"]);
    expect(byTask.size).toBe(1);
  });
});

describe("what a task cost", () => {
  it("says nothing when no usage was reported: an unknown price is never $0", () => {
    expect(taskCostWords(undefined)).toBeNull();
    expect(taskCostWords({ task_id: "t1", cost_e7: null, unpriced: false })).toBeNull();
  });

  it("shows the priced spend, and says when some usage has no price", () => {
    expect(taskCostWords({ task_id: "t1", cost_e7: 3_800_000, unpriced: false })).toEqual({
      short: "$0.38",
      long: "$0.38 so far",
      // A task that is done has cost this, not "so far".
      total: "$0.38",
    });
    expect(taskCostWords({ task_id: "t1", cost_e7: 3_800_000, unpriced: true })).toEqual({
      short: "$0.38+",
      long: "$0.38 so far, and some usage has no price",
      total: "$0.38, and some usage has no price",
    });
    expect(taskCostWords({ task_id: "t1", cost_e7: null, unpriced: true })).toEqual({
      short: "No price",
      long: "The cost is not known: its usage has no price",
      total: "The cost is not known: its usage has no price",
    });
    // A price of exactly nothing is a price.
    expect(taskCostWords({ task_id: "t1", cost_e7: 0, unpriced: false })?.short).toBe("$0.00");
  });
});

describe("the sentence that titles the list", () => {
  const counts = (extra: Partial<Parameters<typeof tasksSentence>[0]> = {}) => ({
    total: 7,
    open: 5,
    waiting: 0,
    running: 0,
    finishedToday: 0,
    ...extra,
  });

  it("says no tasks yet", () => {
    expect(tasksSentence(counts({ total: 0, open: 0 }))).toMatchObject({ before: "No tasks yet." });
  });

  it("counts what waits on the owner, in words up to twelve", () => {
    expect(tasksSentence(counts({ waiting: 2, running: 1 }))).toEqual({
      before: "",
      underlined: "Two tasks",
      after: " wait on you.",
      sub: "Five open, one running.",
    });
    expect(tasksSentence(counts({ waiting: 1, open: 1 }))).toMatchObject({
      underlined: "One task",
      after: " waits on you.",
      sub: "One open.",
    });
    expect(tasksSentence(counts({ waiting: 14, open: 20 })).underlined).toBe("14 tasks");
  });

  it("says how many are open when nothing waits", () => {
    expect(tasksSentence(counts({ running: 2, finishedToday: 3 }))).toEqual({
      before: "Five tasks are open.",
      underlined: "",
      after: "",
      sub: "Two running, three finished today.",
    });
    expect(tasksSentence(counts({ open: 1 })).before).toBe("One task is open.");
    expect(tasksSentence(counts()).sub).toBe("Nothing waits on you.");
  });

  it("says when everything is finished", () => {
    expect(tasksSentence(counts({ open: 0, total: 4 }))).toMatchObject({
      before: "Nothing is open.",
      sub: "All four tasks are finished.",
    });
    expect(tasksSentence(counts({ open: 0, total: 1 })).sub).toBe("The one task is finished.");
  });

  it("counts the tasks finished today by this device's day", () => {
    const start = new Date(NOW);
    start.setHours(0, 0, 0, 0);
    const list = [
      task("t1", { status: "done", updated_at: start.getTime() + 1 }),
      task("t2", { status: "done", updated_at: start.getTime() - 1 }),
      task("t3", { status: "todo", updated_at: start.getTime() + 1 }),
    ];
    expect(finishedTodayCount(list, NOW)).toBe(1);
  });
});

describe("groupTasks", () => {
  const ids = (groups: ReturnType<typeof groupTasks>) =>
    groups.map((g) => [g.kind === "agent" ? g.agentId : g.kind, g.tasks.map((t) => t.id)]);

  it("puts what waits first, then agents in the Team's order, a retired one after, then nobody's", () => {
    const list = [
      task("t1", { assignee_agent_id: "gone" }),
      task("t2", { assignee_agent_id: "b" }),
      task("t3", { assignee_agent_id: "a" }),
      task("t4", { assignee_agent_id: null }),
      task("t5", { assignee_agent_id: "a" }),
    ];
    expect(ids(groupTasks(list, new Set(["t5"]), ["a", "b"]))).toEqual([
      ["waiting", ["t5"]],
      ["a", ["t3"]],
      ["b", ["t2"]],
      ["gone", ["t1"]],
      ["unassigned", ["t4"]],
    ]);
  });

  it("splits nothing off in one section, and leaves empty sections out", () => {
    const list = [task("t1", { assignee_agent_id: "a" }), task("t2", { assignee_agent_id: "a" })];
    expect(ids(groupTasks(list, new Set(["t2"]), ["a", "b"], true))).toEqual([["a", ["t1", "t2"]]]);
    expect(groupTasks([], new Set(), ["a"])).toEqual([]);
  });
});

describe("the Tasks list's grouping on this device", () => {
  it("is By agent unless All together was kept, and works when storage throws", () => {
    localStorage.removeItem(TASK_GROUPING_KEY);
    expect(readTaskGrouping()).toBe("agent");
    keepTaskGrouping("flat");
    expect(readTaskGrouping()).toBe("flat");
    localStorage.setItem(TASK_GROUPING_KEY, "nonsense");
    expect(readTaskGrouping()).toBe("agent");
    const get = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    const set = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(readTaskGrouping()).toBe("agent");
    expect(() => keepTaskGrouping("flat")).not.toThrow();
    get.mockRestore();
    set.mockRestore();
    localStorage.removeItem(TASK_GROUPING_KEY);
  });
});
