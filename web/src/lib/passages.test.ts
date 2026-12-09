import { describe, expect, it } from "vitest";
import type { Approval, Run, RunEvent, RunLogEntry, TaskComment } from "../api/types";
import claudeTool from "./fixtures/events/claude-tool.json";
import codexTool from "./fixtures/events/codex-tool.json";
import cursorDocs from "./fixtures/events/cursor-docs.json";
import cursorMcp from "./fixtures/events/cursor-mcp.json";
import piTool from "./fixtures/events/pi-tool.json";
import {
  describeRun,
  errorWords,
  partsText,
  rawLines,
  runLead,
  spanWords,
  whatHappened,
  type Did,
  type Passage,
  type SayContext,
} from "./whatHappened";

// Plan 17: a run's steps grouped under the agent's own words (passages), the folded line that
// says what it did, how a run ended, the lead of each state, and the raw view's lines. The
// fixture files are what the parsers in `crates/runner` say of the captured or documented output.

const BASE = Date.UTC(2026, 11, 8, 9, 49, 0);
const SEC = 1_000;
const MIN = 60_000;

function log(events: readonly unknown[], start = BASE, gap = 5 * SEC): RunLogEntry[] {
  return (events as RunEvent[]).map((event, i) => ({ seq: i + 1, at: start + i * gap, event }));
}
const call = (name: string, summary = ""): RunEvent => ({ type: "tool_call", name, summary });
const result = (name: string, ok = true, summary = "ok"): RunEvent => ({ type: "tool_result", name, ok, summary });
const text = (value: string): RunEvent => ({ type: "text", text: value });
const finished = (
  outcome: "succeeded" | "failed" | "cancelled" | "timed_out",
  extra: Partial<Extract<RunEvent, { type: "finished" }>> = {},
): RunEvent => ({ type: "finished", outcome, exit_code: 0, result_text: null, error: null, ...extra });
/** A call and its good answer. */
const did = (name: string, summary = ""): RunEvent[] => [call(name, summary), result(name)];

const didText = (d: Did) => partsText(d.parts);
/** A passage as the page shows it: its words, then each line under them (a fold with what is inside). */
function shown(passage: Passage): unknown[] {
  return [
    partsText(passage.parts),
    ...passage.did.map((d) => (d.steps.length > 0 ? [didText(d), d.steps.map((s) => partsText(s.parts))] : didText(d))),
  ];
}
const story = (events: readonly unknown[], context: SayContext = {}, live = false) =>
  describeRun(log(events), context, { live });

/** The made-up bug fix of the mockup, as Claude Code's parser would say it. */
const LOOK: RunEvent[] = [
  ...did("mcp__zerohead__task_get"),
  ...did("mcp__zerohead__memory_read", "product/login-flow.md"),
  text("I will start with the redirect handler and the session code."),
  ...did("Read", "/work/site/src/auth/redirect.rs"),
  ...did("Read", "/work/site/src/auth/session.rs"),
  ...did("Read", "/work/site/src/auth/cookies.rs"),
  ...did("Grep", "clear_session"),
  text("Found the cause: an expired session cookie is never cleared."),
  ...did("Edit", "/work/site/src/auth/session.rs"),
  ...did("Edit", "/work/site/src/auth/redirect.rs"),
  call("Bash", "cargo test -p web auth"),
  result("Bash", false, "test result: FAILED. 13 passed; 1 failed"),
  text("One test fails: redirect_keeps_next_param."),
];
const SITE: SayContext = { projectPath: "/work/site", pageTitle: () => "Login flow" };

describe("passages: what the agent said, and under it what it did", () => {
  it("groups a run's steps under the agent's own words, and what came before its first word apart", () => {
    const run = story(LOOK, SITE);
    expect(run.before.map(didText)).toEqual(["Read the task and the memory page Login flow."]);
    expect(run.before[0]!.steps.map((s) => partsText(s.parts))).toEqual([
      "Read the task.",
      "Read the memory page Login flow.",
    ]);
    expect(run.passages.map(shown)).toEqual([
      [
        "I will start with the redirect handler and the session code.",
        [
          "Read 3 files and searched the code.",
          [
            "Read src/auth/redirect.rs.",
            "Read src/auth/session.rs.",
            "Read src/auth/cookies.rs.",
            "Searched the code for clear_session.",
          ],
        ],
      ],
      [
        "Found the cause: an expired session cookie is never cleared.",
        ["Changed 2 files.", ["Changed src/auth/session.rs.", "Changed src/auth/redirect.rs."]],
        "Ran the tests. It did not work.",
      ],
      ["One test fails: redirect_keeps_next_param."],
    ]);
  });

  it("gives each passage the time it began, and each step inside a fold its own time", () => {
    const run = story(LOOK, SITE);
    expect(run.passages[0]!.at).toBe(BASE + 4 * 5 * SEC);
    expect(run.passages[0]!.did[0]!.steps.map((s) => s.at)).toEqual(
      [5, 7, 9, 11].map((i) => BASE + i * 5 * SEC),
    );
  });

  it("never puts a failed step inside a fold, and keeps the order around it", () => {
    const run = story(
      [
        text("Trying."),
        ...did("Edit", "a.rs"),
        ...did("Edit", "b.rs"),
        call("Bash", "make"),
        result("Bash", false),
        ...did("Edit", "c.rs"),
      ],
      {},
    );
    const lines = run.passages[0]!.did;
    expect(lines.map(didText)).toEqual(["Changed 2 files.", "Built the project. It did not work.", "Changed c.rs."]);
    expect(lines.map((d) => d.tone)).toEqual(["plain", "failed", "plain"]);
    // One step is its own whole sentence and has nothing to open.
    expect(lines[2]!.steps).toEqual([]);
    expect(lines[1]!.steps).toEqual([]);
  });

  it("says a call that never got an answer by itself: unfinished once the run is over, going on while it is live", () => {
    const events = [text("Go."), ...did("Read", "a.rs"), call("Edit", "b.rs"), ...did("Read", "c.rs")];
    const over = story(events).passages[0]!.did;
    expect(over.map(didText)).toEqual(["Read a.rs.", "Started changing b.rs. It did not finish.", "Read c.rs."]);
    expect(over[1]!.tone).toBe("failed");
    const live = story(events, {}, true).passages[0]!.did;
    expect(live.map(didText)).toEqual(["Read a.rs.", "Changing b.rs.", "Read c.rs."]);
  });

  it("keeps the call going on now out of the passages: it is the live step", () => {
    const run = story([text("Go."), ...did("Edit", "a.rs"), call("Bash", "cargo test")], {}, true);
    expect(run.passages.map(shown)).toEqual([["Go.", "Changed a.rs."]]);
    expect(partsText(run.pending!.parts)).toBe("Running the tests.");
  });

  it("keeps a fold's key the same while the run goes on, so an open fold stays open", () => {
    const first = [text("Go."), ...did("Read", "a.rs"), ...did("Read", "b.rs")];
    const a = story(first, {}, true).passages[0]!;
    const b = story([...first, ...did("Read", "c.rs")], {}, true).passages[0]!;
    expect(b.key).toBe(a.key);
    expect(b.did[0]!.key).toBe(a.did[0]!.key);
    expect(didText(b.did[0]!)).toBe("Read 3 files.");
  });

  it("shortens a long message as before, and keeps the whole text", () => {
    const long = `First line of the answer.\nSecond line.`;
    const passage = story([text(long)]).passages[0]!;
    expect(partsText(passage.parts)).toBe("First line of the answer.");
    expect(passage.full).toBe(long);
  });

  it("says what the fixtures hold", () => {
    expect(story(claudeTool as unknown[]).before.map(didText)).toEqual(["Ran echo hi."]);
    expect(story(claudeTool as unknown[]).passages.map(shown)).toEqual([["done"]]);
    expect(story(codexTool as unknown[]).before.map(didText)).toEqual(["Ran echo hi."]);
    expect(story(piTool as unknown[]).before.map(didText)).toEqual(["Ran ls -la."]);
    expect(story(cursorDocs as unknown[]).passages.map(shown)).toEqual([
      ["I'll read the README.md file", "Read README.md."],
      ["Based on the README, I'll create a summary", "Changed summary.txt."],
      ["Done! I've created the summary in summary.txt"],
    ]);
    // A refused command and a refused write are each said, never folded; a tool it cannot say is nothing.
    expect(story(cursorMcp as unknown[]).before.map((d) => [didText(d), d.tone])).toEqual([
      ["Commented on the task.", "plain"],
      ["Ran rm -rf /. It did not work.", "failed"],
      ["Changed /etc/x. It did not work.", "failed"],
    ]);
  });
});

describe("the folded line", () => {
  const fold = (events: RunEvent[], context: SayContext = {}) => {
    const run = story(events, context);
    return run.before.map(didText);
  };

  it("says each kind of step once, with its count, in the order they happened, and no names", () => {
    expect(fold([...did("Read", "a.rs"), ...did("Read", "b.rs"), ...did("Read", "c.rs"), ...did("Grep", "x")])).toEqual([
      "Read 3 files and searched the code.",
    ]);
    expect(fold([...did("Edit", "a.rs"), ...did("Write", "b.rs")])).toEqual(["Changed 2 files."]);
    expect(fold([...did("Edit", "a.rs"), ...did("Write", "b.rs"), ...did("Bash", "cargo test")])).toEqual([
      "Changed 2 files and ran the tests.",
    ]);
  });

  it("says a long one with commas, and shares a verb between kinds that have the same one", () => {
    expect(
      fold(
        [
          ...did("Edit", "a.rs"),
          ...did("Write", "b.rs"),
          ...did("Bash", "cargo test"),
          ...did("Bash", "git status --short"),
          ...did("mcp__zerohead__memory_write", "product/login-flow.md"),
        ],
        SITE,
      ),
    ).toEqual(["Changed 2 files, ran the tests and 1 command, and wrote the memory page Login flow."]);
    expect(fold([...did("mcp__zerohead__task_get"), ...did("mcp__zerohead__memory_read", "a.md")], SITE)).toEqual([
      "Read the task and the memory page Login flow.",
    ]);
  });

  it("counts a kind that comes back later with its first time, and the same file once", () => {
    expect(
      fold([...did("Read", "a.rs"), ...did("Edit", "a.rs"), ...did("Read", "b.rs"), ...did("Read", "a.rs")]),
    ).toEqual(["Read 2 files and changed 1 file."]);
  });

  it("says how many times for what has no count of its own", () => {
    expect(fold([...did("Grep", "a"), ...did("Grep", "b"), ...did("Bash", "pnpm test"), ...did("Bash", "pnpm test")])).toEqual([
      "Searched the code 2 times and ran the tests 2 times.",
    ]);
    expect(
      fold([
        ...did("mcp__zerohead__memory_read", "a.md"),
        ...did("mcp__zerohead__memory_read", "b.md"),
        ...did("mcp__zerohead__x_github_list_pull_requests"),
        ...did("mcp__zerohead__x_github_list_pull_requests"),
      ]),
    ).toEqual(["Read 2 memory pages and asked Github to list pull requests 2 times."]);
  });

  it("keeps a single step's whole sentence", () => {
    expect(fold(did("Bash", "git status --short"))).toEqual(["Ran git status --short."]);
    expect(fold(did("mcp__zerohead__task_get"))).toEqual(["Read the task."]);
  });
});

// ---- A task ----

const RUN: Run = {
  id: "run-1",
  agent_id: "agent-1",
  task_id: "task-1",
  status: "succeeded",
  started_at: BASE,
  finished_at: BASE + 5 * MIN + 7 * SEC,
  exit_code: 0,
  error: null,
  session_id: null,
  result_text: null,
  input_tokens: 4,
  output_tokens: 77,
  cost_e7: 3_812_000,
  created_at: BASE,
  updated_at: BASE + 5 * MIN + 7 * SEC,
};
const TASK = {
  title: "Fix the login redirect",
  description: "The login redirect loops when the session cookie has expired. Fix it and add a test.",
  created_at: BASE - 60 * MIN,
};
const input = (run: Run, events: readonly unknown[] | undefined, start = run.started_at ?? BASE) => ({
  run,
  agentName: "Ada",
  adapter: "claude_code" as const,
  entries: events ? log(events, start) : undefined,
});
function history(overrides: {
  runs?: Parameters<typeof whatHappened>[0]["runs"];
  comments?: TaskComment[];
  approvals?: Approval[];
}) {
  return whatHappened({
    task: TASK,
    comments: overrides.comments ?? [],
    runs: overrides.runs ?? [],
    approvals: overrides.approvals ?? [],
    nameOf: (actor) => (actor === "agent:agent-1" ? "Ada" : actor),
    context: SITE,
    now: BASE + 60 * MIN,
  });
}
const approval = (status: Approval["status"], extra: Partial<Approval> = {}): Approval => ({
  id: `ap-${status}`,
  kind: "risky_step",
  title: "Run the database migration.",
  details: "",
  agent_id: "agent-1",
  run_id: "run-1",
  task_id: "task-1",
  blocked_task: true,
  status,
  decided_by: null,
  decided_at: null,
  reason: null,
  created_at: BASE + 4 * MIN,
  updated_at: BASE + 4 * MIN,
  ...extra,
});
const heads = (passages: Passage[]) => passages.map((p) => partsText(p.parts));

describe("a task's history, in passages", () => {
  it("starts with what the owner wrote, then the run: its start with what it did first, its words, its ending", () => {
    const { passages } = history({ runs: [input({ ...RUN, result_text: "Fixed." }, [...LOOK, finished("succeeded")])] });
    expect(heads(passages)).toEqual([
      "You wrote: The login redirect loops when the session cookie has expired. Fix it and add a test.",
      "Ada started working.",
      "I will start with the redirect handler and the session code.",
      "Found the cause: an expired session cookie is never cleared.",
      "One test fails: redirect_keeps_next_param.",
      "Finished after 5 min. Cost $0.3812.",
    ]);
    expect(passages.map((p) => p.tone)).toEqual(["said", "soft", "said", "said", "said", "soft"]);
    expect(passages[1]!.did.map(didText)).toEqual(["Read the task and the memory page Login flow."]);
    expect(passages[0]!.at).toBe(TASK.created_at);
  });

  it("says each ending with how long the run took", () => {
    const end = (run: Run, events: unknown[] = []) => {
      const { passages } = history({ runs: [input(run, events)] });
      const last = passages[passages.length - 1]!;
      return [partsText(last.parts), last.tone];
    };
    const failed: Run = {
      ...RUN,
      status: "failed",
      cost_e7: null,
      finished_at: BASE + 3 * MIN + 2 * SEC,
      error: "exited with code 1: error: could not connect\nerror: process didn't exit successfully",
    };
    expect(end(failed)).toEqual(["Failed after 3 min. Exited with code 1.", "failed"]);
    expect(end({ ...failed, error: "claude was not found. Install it, then run the agent again" })).toEqual([
      "Failed after 3 min. Claude was not found. Install it, then run the agent again.",
      "failed",
    ]);
    expect(end({ ...RUN, status: "cancelled", cost_e7: null })).toEqual(["Stopped before it finished.", "soft"]);
    expect(end({ ...RUN, status: "timed_out", cost_e7: null, error: "timed out after 600 s" })).toEqual([
      "Timed out after 10 minutes.",
      "failed",
    ]);
    expect(end({ ...RUN, finished_at: BASE + 40 * SEC, cost_e7: null })).toEqual(["Finished after 40 s.", "soft"]);
  });

  it("ends with the amber request and no Finished when the run ended by asking", () => {
    const asked = history({
      runs: [input(RUN, [text("I am asking before I run it."), finished("succeeded")])],
      approvals: [approval("pending")],
    });
    const last = asked.passages[asked.passages.length - 1]!;
    expect([partsText(last.parts), last.tone]).toEqual([
      "Asked you to approve: Run the database migration. Waiting for you.",
      "you",
    ]);
    expect(heads(asked.passages).some((h) => h.startsWith("Finished"))).toBe(false);
    // Once it is answered the run's ending is said again, and the answer after it.
    const decided = history({
      runs: [input(RUN, [text("I am asking before I run it."), finished("succeeded")])],
      approvals: [approval("approved", { decided_at: BASE + 9 * MIN })],
    });
    expect(heads(decided.passages).slice(-3)).toEqual([
      "Asked you to approve: Run the database migration.",
      "Finished after 5 min. Cost $0.3812.",
      "You approved it.",
    ]);
  });

  it("shows the newest run in passages, and each earlier run as one line that opens", () => {
    const first: Run = { ...RUN, id: "run-0", started_at: BASE - 40 * MIN, created_at: BASE - 40 * MIN, finished_at: BASE - 34 * MIN, cost_e7: 2_100_000 };
    const failed: Run = { ...RUN, id: "run-f", status: "failed", cost_e7: null, started_at: BASE - 20 * MIN, created_at: BASE - 20 * MIN, finished_at: BASE - 18 * MIN, error: "exited with code 2: boom" };
    const { passages } = history({
      runs: [
        input({ ...RUN, result_text: "Done." }, [text("Second go."), finished("succeeded")]),
        input(first, [text("First go."), ...did("Edit", "a.rs"), finished("succeeded")]),
        input(failed, undefined),
      ],
    });
    expect(heads(passages)).toEqual([
      "You wrote: The login redirect loops when the session cookie has expired. Fix it and add a test.",
      "Ada worked for 6 min and finished. Cost $0.21.",
      "Ada worked for 2 min and failed. Exited with code 2.",
      "Ada started working.",
      "Second go.",
      "Finished after 5 min. Cost $0.3812.",
    ]);
    expect(heads(passages[1]!.inside!)).toEqual(["Ada started working.", "First go.", "Finished after 6 min. Cost $0.21."]);
    expect(passages[1]!.inside![1]!.did.map(didText)).toEqual(["Changed a.rs."]);
    // A run whose log was not read has nothing to open.
    expect(passages[2]!.inside).toBeUndefined();
  });

  it("puts comments and answered approvals at their times, between the passages", () => {
    const comments: TaskComment[] = [
      { id: "c1", task_id: "task-1", author: "user", body: "Check the logout too.", created_at: BASE + 20 * SEC },
      { id: "c2", task_id: "task-1", author: "agent:agent-1", body: "Logout is fine.", created_at: BASE + 4 * MIN },
      { id: "c3", task_id: "task-1", author: "system", body: "Run failed: exited with code 1", created_at: BASE + 4 * MIN },
    ];
    const { passages } = history({
      comments,
      runs: [input(RUN, [text("Looking."), call("mcp__zerohead__task_comment", "{}"), result("mcp__zerohead__task_comment"), finished("succeeded")])],
    });
    expect(heads(passages).slice(1)).toEqual([
      "Ada started working.",
      "Looking.",
      "You wrote: Check the logout too.",
      "Ada commented: Logout is fine.",
      "Finished after 5 min. Cost $0.3812.",
    ]);
    // The call that wrote the comment adds nothing under the passage.
    expect(passages[2]!.did).toEqual([]);
  });

  it("says the title when there is no description", () => {
    const { passages } = whatHappened({
      task: { ...TASK, description: "  " },
      comments: [],
      runs: [],
      approvals: [],
      nameOf: (actor) => actor,
      context: {},
      now: BASE,
    });
    expect(heads(passages)).toEqual(["You wrote: Fix the login redirect"]);
  });

  it("does not say twice what the engine's own note on a failed run says", () => {
    const comments: TaskComment[] = [
      { id: "s1", task_id: "task-1", author: "system", body: "Run failed: exited with code 1. It will not be retried automatically.", created_at: BASE + 6 * MIN },
      { id: "s2", task_id: "task-1", author: "system", body: "Moved to review.", created_at: BASE + 7 * MIN },
    ];
    const { passages } = history({
      comments,
      runs: [input({ ...RUN, status: "failed", cost_e7: null, error: "exited with code 1" }, undefined)],
    });
    expect(heads(passages).filter((h) => h.toLowerCase().includes("exited with code 1"))).toHaveLength(1);
    // Another note from zerohead is said as it was written.
    expect(heads(passages)).toContain("Moved to review.");
  });

  it("says the engine's note when it marked the task done after the run, after the run's ending", () => {
    const comments: TaskComment[] = [
      {
        id: "s1",
        task_id: "task-1",
        author: "system",
        body: "Marked done: the run finished and nothing was left to do.",
        // What the engine writes: one millisecond after the run's end. A note in the same
        // millisecond would be said above the run's ending.
        created_at: RUN.finished_at! + 1,
      },
    ];
    const { passages } = history({ comments, runs: [input(RUN, [finished("succeeded")])] });
    expect(heads(passages).at(-1)).toBe("Marked done: the run finished and nothing was left to do.");
    expect(passages.at(-1)!.tone).toBe("soft");
  });

  it("says the answer of a run that sent no message, when the answer is not the lead", () => {
    const run = input({ ...RUN, result_text: "Refund sent to Marta." }, [finished("succeeded")]);
    // The request is the lead: the answer is in the list, before the request.
    const asked = history({ runs: [run], approvals: [approval("pending")] });
    expect(heads(asked.passages).slice(-2)).toEqual([
      "Refund sent to Marta.",
      "Asked you to approve: Run the database migration. Waiting for you.",
    ]);
    // With nothing asked the answer is the lead and the list does not repeat it.
    const plain = history({ runs: [run] });
    expect(plain.lead).toEqual({ kind: "answer", text: "Refund sent to Marta." });
    expect(heads(plain.passages)).not.toContain("Refund sent to Marta.");
  });

  it("tells nothing of a run that waits to start, and a log still loading adds nothing", () => {
    const queued = history({ runs: [input({ ...RUN, status: "queued", started_at: null, finished_at: null }, undefined)] });
    expect(heads(queued.passages)).toHaveLength(1);
    const loading = history({ runs: [input({ ...RUN, status: "running", finished_at: null }, undefined)] });
    expect(heads(loading.passages).slice(1)).toEqual(["Ada started working."]);
  });

  it("puts the passages of two agents' runs in time order", () => {
    const other: Run = { ...RUN, id: "run-2", agent_id: "agent-2", status: "running", started_at: BASE + 10 * MIN, created_at: BASE + 10 * MIN, finished_at: null };
    const { passages, lead } = history({
      runs: [
        { run: other, agentName: "Bo", adapter: "pi", entries: log([text("Taking over.")], BASE + 11 * MIN) },
        input({ ...RUN, result_text: "Done." }, [text("First."), ...did("Edit", "a.rs"), finished("succeeded")]),
      ],
    });
    expect(heads(passages).slice(1)).toEqual([
      "Ada worked for 5 min and finished. Cost $0.3812.",
      "Bo started working.",
      "Taking over.",
    ]);
    // The lead is the newest run's.
    expect(lead?.kind).toBe("live");
  });

  it("lists the files changed, the pages read and the pages written, across runs", () => {
    const out = history({
      runs: [
        input(RUN, [
          ...did("mcp__zerohead__memory_read", "product/login-flow.md"),
          ...did("Edit", "/work/site/src/a.rs"),
          ...did("mcp__zerohead__memory_write", "product/login-flow.md"),
          call("mcp__zerohead__memory_write", "product/other.md"),
          result("mcp__zerohead__memory_write", false),
          finished("succeeded"),
        ]),
      ],
    });
    expect(out.changedFiles).toEqual(["src/a.rs"]);
    expect(out.pagesRead.map((p) => p.path)).toEqual(["product/login-flow.md"]);
    expect(out.pagesWritten.map((p) => p.path)).toEqual(["product/login-flow.md"]);
  });
});

describe("the lead: the one thing that matters now", () => {
  const lead = (run: Run, events: unknown[] | undefined, approvals: Approval[] = []) =>
    history({ runs: [input(run, events)], approvals }).lead;

  it("is the live step while the run goes, and Working when there is nothing to say", () => {
    const running: Run = { ...RUN, status: "running", finished_at: null, cost_e7: null };
    const going = lead(running, [text("Go."), call("Bash", "cargo test")]);
    expect(going?.kind).toBe("live");
    expect(going?.kind === "live" && partsText(going.step.parts)).toBe("Running the tests.");
    const quiet = lead(running, [text("Thinking.")]);
    expect(quiet?.kind === "live" && partsText(quiet.step.parts)).toBe("Working.");
    // The live step is the lead, not a line of the list.
    const { passages } = history({ runs: [input(running, [text("Go."), call("Bash", "cargo test")])] });
    expect(heads(passages).slice(1)).toEqual(["Ada started working.", "Go."]);
  });

  it("is the agent's answer in full when the run finished, said once", () => {
    const answer = "Fixed. An expired session cookie is now cleared.\n\nAll 14 tests pass.";
    const done: Run = { ...RUN, result_text: answer };
    expect(lead(done, [text("Looking."), text(answer), finished("succeeded", { result_text: answer })])).toEqual({
      kind: "answer",
      text: answer,
    });
    // The message that is the answer is not said a second time in the list.
    const { passages } = history({
      runs: [input(done, [text("Looking."), text(answer), finished("succeeded", { result_text: answer })])],
    });
    expect(heads(passages).slice(1)).toEqual(["Ada started working.", "Looking.", "Finished after 5 min. Cost $0.3812."]);
    // A last message that says something else stays, and the answer is the lead.
    const other = history({
      runs: [input({ ...RUN, result_text: "Done." }, [text("All 14 tests pass."), finished("succeeded")])],
    });
    expect(other.lead).toEqual({ kind: "answer", text: "Done." });
    expect(heads(other.passages)).toContain("All 14 tests pass.");
    // With no answer of its own, the last thing the agent said is the lead.
    expect(lead({ ...RUN, result_text: null }, [text("All 14 tests pass."), finished("succeeded")])).toEqual({
      kind: "answer",
      text: "All 14 tests pass.",
    });
    expect(lead({ ...RUN, result_text: null }, [finished("succeeded")])).toBeNull();
  });

  it("says why a run failed, with the error's own lines, and that nothing retries it", () => {
    const failed: Run = {
      ...RUN,
      status: "failed",
      cost_e7: null,
      finished_at: BASE + 3 * MIN + 2 * SEC,
      error: "exited with code 1: error: could not connect to the test database\nerror: process didn't exit successfully",
    };
    expect(lead(failed, [finished("failed")])).toEqual({
      kind: "failed",
      text: "The run failed after 3 min. Exited with code 1.",
      error: ["error: could not connect to the test database", "error: process didn't exit successfully"],
      note: "It will not be retried automatically.",
    });
    expect(lead({ ...failed, status: "timed_out", error: "timed out after 600 s" }, [])).toEqual({
      kind: "failed",
      text: "The run timed out after 10 minutes.",
      error: [],
      note: "It will not be retried automatically.",
    });
  });

  it("covers a run that waits to start, one that was stopped, and no run at all", () => {
    expect(lead({ ...RUN, status: "queued", started_at: null, finished_at: null }, undefined)).toEqual({
      kind: "plain",
      text: "Ada is waiting to start.",
    });
    expect(lead({ ...RUN, status: "cancelled" }, [])).toEqual({
      kind: "plain",
      text: "The run was stopped before it finished.",
    });
    expect(history({}).lead).toBeNull();
  });

  it("on the run's own page says the request it ended on, and the failure without its length", () => {
    const run = input(RUN, [finished("succeeded")]);
    const steps = describeRun(run.entries, {}, {});
    expect(runLead(run, steps, { asked: approval("pending"), page: "run" })).toEqual({
      kind: "asked",
      text: "It ended by asking you to approve: Run the database migration.",
    });
    const failed = input({ ...RUN, status: "failed", error: "exited with code 1: boom" }, []);
    expect(runLead(failed, describeRun(failed.entries, {}, {}), { asked: null, page: "run" })).toMatchObject({
      text: "The run failed. Exited with code 1.",
      error: ["boom"],
    });
  });
});

describe("a failed run's error, in words", () => {
  it("says only the code on the line and keeps the output's lines apart", () => {
    expect(errorWords("exited with code 1: error: a\n\nerror: b\n")).toEqual({
      sentence: "Exited with code 1.",
      lines: ["error: a", "error: b"],
      first: "error: a",
    });
    expect(errorWords("killed by a signal: Killed")).toMatchObject({ sentence: "Killed by a signal.", first: "Killed" });
    expect(errorWords("the agent exited before it finished: panic at main.rs")).toMatchObject({
      sentence: "The agent exited before it finished.",
      lines: ["panic at main.rs"],
    });
  });

  it("says zerohead's own sentence whole", () => {
    expect(errorWords("claude was not found. Install it first")).toEqual({
      sentence: "Claude was not found. Install it first.",
      lines: [],
      first: "Claude was not found. Install it first.",
    });
    expect(errorWords(null)).toEqual({ sentence: "", lines: [], first: "" });
  });
});

describe("how long, in words", () => {
  it("says seconds under a minute, then minutes, then hours", () => {
    expect(spanWords(BASE, BASE + 400)).toBe("1 s");
    expect(spanWords(BASE, BASE + 40 * SEC)).toBe("40 s");
    expect(spanWords(BASE, BASE + 5 * MIN + 50 * SEC)).toBe("5 min");
    expect(spanWords(BASE, BASE + 65 * MIN)).toBe("1 h 5 min");
  });
});

describe("the raw view: every event, a call and its result on one line", () => {
  const raw = (events: readonly unknown[], live = false, context: SayContext = SITE) =>
    rawLines(log(events), context, { live });
  const line = (l: ReturnType<typeof raw>["lines"][number]) =>
    [l.kind, l.name, l.text, l.outcome ?? null, l.took ?? null, l.result ?? null] as const;

  it("pairs a call with its result, names the tool by its own name and the file from the project's folder", () => {
    const { lines } = raw([
      ...did("mcp__zerohead__task_get"),
      ...did("Read", "/work/site/src/auth/redirect.rs"),
      text("Found the cause."),
      call("Bash", "cargo test -p web auth"),
      { type: "stderr", line: "warning: unused" },
      result("Bash", false, "test result: FAILED. 13 passed; 1 failed"),
    ]);
    expect(lines.map(line)).toEqual([
      ["call", "task_get", "", "ok", 5 * SEC, null],
      ["call", "Read", "src/auth/redirect.rs", "ok", 5 * SEC, null],
      ["says", "", "Found the cause.", null, null, null],
      ["call", "Bash", "cargo test -p web auth", "failed", 10 * SEC, "test result: FAILED. 13 passed; 1 failed"],
      ["stderr", "stderr", "warning: unused", null, null, null],
    ]);
    expect(lines.map((l) => l.at)).toEqual([0, 2, 4, 5, 6].map((i) => BASE + i * 5 * SEC));
  });

  it("says each file of a call that changed several from the project's folder, not only the first", () => {
    const { lines } = raw([...did("file_change", "/work/site/src/a.rs, /work/site/src/b.rs")], false, {
      ...SITE,
      adapter: "codex",
    });
    expect(lines.map((l) => l.text)).toEqual(["src/a.rs, src/b.rs"]);
  });

  it("says nothing for a call with no arguments, not its empty braces", () => {
    const { lines } = raw([call("mcp__zerohead__task_get", "{}"), result("mcp__zerohead__task_get", true, "ok")]);
    expect(lines.map(line)).toEqual([["call", "task_get", "", "ok", 5 * SEC, null]]);
  });

  it("prints a result that says something other than ok under its call", () => {
    const { lines } = raw(claudeTool as unknown[]);
    expect(lines.map(line)).toEqual([
      ["call", "Bash", "echo hi", "ok", 15 * SEC, "hi"],
      ["says", "", "done", null, null, null],
    ]);
  });

  it("says a call with no answer is going while the run is live, and that it never answered afterwards", () => {
    const events = [call("Bash", "cargo test")];
    expect(raw(events, true).lines.map(line)).toEqual([["call", "Bash", "cargo test", "going", null, null]]);
    expect(raw(events).lines.map(line)).toEqual([["call", "Bash", "cargo test", "unanswered", null, null]]);
  });

  it("keeps a tool the words do not know, a result with no call, and the end of the run", () => {
    const { lines } = raw([
      ...(cursorMcp as RunEvent[]).slice(7),
      result("file_change", true, ""),
      finished("failed", { exit_code: 1, error: "exited with code 1: boom" }),
    ]);
    expect(lines.map(line)).toEqual([
      ["call", "lookup", '{"q":1}', "ok", 5 * SEC, "found"],
      ["call", "file_change", "", "ok", null, null],
      ["end", "finished", "failed, exit 1", null, null, null],
    ]);
  });

  it("puts the machine's own lines apart: process, session and the usage windows as last said", () => {
    const { lines, tech } = raw([
      { type: "started", pid: 849167 },
      ...(claudeTool as RunEvent[]),
    ]);
    expect(lines.map((l) => l.kind)).toEqual(["call", "says"]);
    expect(tech).toEqual({
      pid: 849167,
      session: "dcfe83bf-d011-42c1-9ce1-97d203e2f2d5",
      windows: [
        { label: "five_hour", used_pct: 1.0, resets_at: 1795910400000 },
        { label: "seven_day", used_pct: 2.0, resets_at: 1796490000000 },
      ],
    });
  });
});
