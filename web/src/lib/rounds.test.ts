import { describe, expect, it } from "vitest";
import type { Approval, Run, RunEvent, RunLogEntry, Task, TaskComment } from "../api/types";
import claudeTool from "./fixtures/events/claude-tool.json";
import piTool from "./fixtures/events/pi-tool.json";
import { needsFromYou, partsText, rounds, roundWords, type RunInput } from "./whatHappened";

// Plan 24 §4: a task's history as rounds (the owner asks, the agent works, it answers), and §3:
// the asks under a heading of the newest answer.

const BASE = Date.UTC(2026, 11, 9, 22, 0, 0);
const SEC = 1_000;
const MIN = 60_000;

const TASK = {
  title: "Formal teams",
  description: "Set up a team per product.",
  status: "in_progress" as Task["status"],
  created_by: "user" as Task["created_by"],
  created_at: BASE,
};

const RUN: Run = {
  id: "run-1",
  agent_id: "agent-1",
  task_id: "task-4",
  status: "succeeded",
  started_at: BASE + 1 * MIN,
  finished_at: BASE + 3 * MIN,
  exit_code: 0,
  error: null,
  session_id: null,
  result_text: null,
  input_tokens: 4,
  output_tokens: 77,
  cost_e7: 19_600_000,
  created_at: BASE + 1 * MIN,
  updated_at: BASE + 3 * MIN,
};

function run(id: string, from: number, to: number | null, extra: Partial<Run> = {}): Run {
  return {
    ...RUN,
    id,
    started_at: from,
    created_at: from,
    finished_at: to,
    updated_at: to ?? from,
    status: to === null ? "running" : "succeeded",
    ...extra,
  };
}

function log(events: readonly unknown[], start: number): RunLogEntry[] {
  return (events as RunEvent[]).map((event, i) => ({ seq: i + 1, at: start + i * 5 * SEC, event }));
}

const input = (r: Run, events?: readonly unknown[]): RunInput => ({
  run: r,
  agentName: "CEO",
  adapter: "claude_code",
  entries: events ? log(events, r.started_at ?? r.created_at) : undefined,
});

const comment = (id: string, author: TaskComment["author"], body: string, at: number): TaskComment => ({
  id,
  task_id: "task-4",
  author,
  body,
  created_at: at,
});

const approval = (status: Approval["status"], extra: Partial<Approval> = {}): Approval => ({
  id: `ap-${status}`,
  kind: "risky_step",
  title: "Run the database migration.",
  details: "",
  agent_id: "agent-1",
  run_id: "run-1",
  task_id: "task-4",
  blocked_task: true,
  status,
  decided_by: null,
  decided_at: null,
  reason: null,
  created_at: BASE + 2 * MIN,
  updated_at: BASE + 2 * MIN,
  ...extra,
});

function of(over: {
  task?: Partial<typeof TASK>;
  runs?: RunInput[];
  comments?: TaskComment[];
  approvals?: Approval[];
  now?: number;
}) {
  return rounds({
    task: { ...TASK, ...over.task },
    comments: over.comments ?? [],
    runs: over.runs ?? [],
    approvals: over.approvals ?? [],
    nameOf: (actor) => (actor === "agent:agent-1" ? "CEO" : actor),
    context: {},
    now: over.now ?? BASE + 60 * MIN,
  });
}

describe("rounds: the owner asks, the agent works, it answers", () => {
  it("opens the first round with the task's description, and its answer is the run's final message", () => {
    const [first, ...rest] = of({ runs: [input({ ...RUN, result_text: "Two teams made." })] });
    expect(rest).toEqual([]);
    expect(first).toMatchObject({
      number: 1,
      asker: "You",
      request: "Set up a team per product.",
      at: BASE,
      state: "finished",
      cost_e7: 19_600_000,
      unpriced: false,
      duration: 2 * MIN,
    });
    expect(first!.output).toEqual({ text: "Two teams made.", by: "CEO", at: BASE + 3 * MIN });
    expect(first!.runs.map((r) => r.input.run.id)).toEqual(["run-1"]);
    // The fold tells the run: it started, and how it ended.
    expect(first!.story.map((p) => partsText(p.parts))).toEqual(["CEO started working.", "Finished after 2 min. Cost $1.96."]);
  });

  it("says the title when there is no description", () => {
    expect(of({ task: { description: "  " } })[0]!.request).toBe("Formal teams");
  });

  it("names who made the task as the first round's asker: the owner, an agent, or nobody for zerohead", () => {
    expect(of({ task: { created_by: "user" } })[0]!.asker).toBe("You");
    expect(of({ task: { created_by: "agent:agent-1" } })[0]!.asker).toBe("CEO");
    expect(of({ task: { created_by: "system" } })[0]!.asker).toBeNull();
  });

  it("puts every run a comment caused in that comment's round, and its newest agent comment is the answer", () => {
    const first = run("run-1", BASE + 1 * MIN, BASE + 3 * MIN);
    const second = run("run-2", BASE + 11 * MIN, BASE + 13 * MIN, { cost_e7: 10_000_000 });
    const third = run("run-3", BASE + 14 * MIN, BASE + 15 * MIN, { cost_e7: 5_000_000, result_text: "All set." });
    const comments = [
      comment("c1", "agent:agent-1", "Asked for the heads.", BASE + 2 * MIN),
      comment("c2", "user", "Yes to all, but manage and hire them yourself.", BASE + 10 * MIN),
      comment("c3", "agent:agent-1", "Hired the first.", BASE + 12 * MIN),
      comment("c4", "agent:agent-1", "Hired the rest.", BASE + 14 * MIN + 30 * SEC),
    ];
    const out = of({ runs: [input(third), input(first), input(second)], comments });
    expect(out.map((r) => r.request)).toEqual(["Set up a team per product.", "Yes to all, but manage and hire them yourself."]);
    expect(out[1]!.runs.map((r) => r.input.run.id)).toEqual(["run-2", "run-3"]);
    expect(out[1]!.output).toEqual({ text: "Hired the rest.", by: "CEO", at: BASE + 14 * MIN + 30 * SEC });
    expect(out[0]!.output?.text).toBe("Asked for the heads.");
    // Cost and time are of the round's own runs.
    expect(out[1]!.cost_e7).toBe(15_000_000);
    expect(out[1]!.duration).toBe(3 * MIN);
    // The comments that are not the answer are in the fold, with the runs.
    expect(out[1]!.story.map((p) => partsText(p.parts))).toContain("CEO commented: Hired the first.");
    expect(out[1]!.story.map((p) => partsText(p.parts))).not.toContain("CEO commented: Hired the rest.");
  });

  it("keeps an agent's comment with the run that wrote it, even after the owner wrote again", () => {
    const going = run("run-1", BASE + 1 * MIN, BASE + 20 * MIN);
    const comments = [
      comment("c1", "user", "And the logout too.", BASE + 5 * MIN),
      comment("c2", "agent:agent-1", "Login fixed.", BASE + 8 * MIN),
    ];
    const out = of({ runs: [input(going)], comments });
    expect(out).toHaveLength(2);
    expect(out[0]!.output?.text).toBe("Login fixed.");
    expect(out[1]).toMatchObject({ request: "And the logout too.", runs: [], output: null, state: "quiet" });
  });

  it("joins the owner's words written in a row before any run into one round", () => {
    const comments = [
      comment("c1", "user", "Also the logout.", BASE + 30 * SEC),
      comment("c2", "system", "Moved to review.", BASE + 40 * SEC),
    ];
    const out = of({ runs: [input(RUN)], comments });
    expect(out).toHaveLength(1);
    expect(out[0]!.request).toBe("Set up a team per product.\n\nAlso the logout.");
    // zerohead's own notes never open a round; they are said with it.
    expect(out[0]!.notes.map((n) => n.text)).toEqual(["Moved to review."]);
  });

  it("does not say the engine's note on a failed run, which the round's ending already says", () => {
    const comments = [comment("s1", "system", "Run failed: exited with code 1.", BASE + 4 * MIN)];
    const out = of({ runs: [input({ ...RUN, status: "failed", error: "exited with code 1" })], comments });
    expect(out[0]!.notes).toEqual([]);
  });

  it("opens a round on an approval's answer: what was decided is its request, and it has no asker", () => {
    const asked = run("run-1", BASE + 1 * MIN, BASE + 3 * MIN);
    const after = run("run-2", BASE + 6 * MIN, BASE + 8 * MIN, { result_text: "Migrated." });
    const out = of({
      runs: [input(after), input(asked)],
      approvals: [approval("approved", { decided_at: BASE + 5 * MIN })],
    });
    expect(out).toHaveLength(2);
    expect(out[1]).toMatchObject({ asker: null, request: "You approved: Run the database migration", at: BASE + 5 * MIN });
    expect(out[1]!.output?.text).toBe("Migrated.");
    // The fold of the round that asked says what it asked for.
    expect(out[0]!.story.map((p) => partsText(p.parts))).toContain("Asked you to approve: Run the database migration.");
    const declined = of({
      runs: [input(after), input(asked)],
      approvals: [approval("rejected", { decided_at: BASE + 5 * MIN })],
    });
    expect(declined[1]!.request).toBe("You declined: Run the database migration");
  });

  it("is running while its newest run goes, and says no cost for that run yet", () => {
    const going = run("run-1", BASE + 1 * MIN, null, { cost_e7: null });
    const [round] = of({ runs: [input(going, [{ type: "text", text: "Looking." }])], now: BASE + 4 * MIN });
    expect(round).toMatchObject({ state: "running", cost_e7: null, unpriced: false, duration: 3 * MIN, output: null });
    expect(roundWords(round!)).toBe("CEO · working");
  });

  it("is waiting while a request of its run waits for the owner, or the task is in review", () => {
    const asking = of({ runs: [input(RUN)], approvals: [approval("pending")] });
    expect(asking[0]!.state).toBe("waiting");
    expect(asking[0]!.story.at(-1)).toMatchObject({ tone: "you" });
    // In review: only the newest round waits.
    const comments = [comment("c1", "user", "Again please.", BASE + 10 * MIN)];
    const review = of({
      task: { status: "in_review" },
      runs: [input(RUN), input(run("run-2", BASE + 11 * MIN, BASE + 12 * MIN))],
      comments,
    });
    expect(review.map((r) => r.state)).toEqual(["finished", "waiting"]);
  });

  it("is failed when its newest run failed or timed out", () => {
    expect(of({ runs: [input({ ...RUN, status: "failed", cost_e7: null })] })[0]!.state).toBe("failed");
    expect(of({ runs: [input({ ...RUN, status: "timed_out", cost_e7: null })] })[0]!.state).toBe("failed");
  });

  it("never says unpriced usage is $0", () => {
    const [none] = of({ runs: [input({ ...RUN, cost_e7: null })] });
    expect(none).toMatchObject({ cost_e7: null, unpriced: true });
    expect(roundWords(none!)).toBe("CEO · 2 min · cost unknown");
    const two = run("run-2", BASE + 4 * MIN, BASE + 5 * MIN, { cost_e7: null });
    const [some] = of({ runs: [input(RUN), input(two)] });
    expect(some).toMatchObject({ cost_e7: 19_600_000, unpriced: true });
    expect(roundWords(some!)).toBe("CEO · 3 min · $1.96+");
    expect(roundWords(of({ runs: [input(RUN)] })[0]!)).toBe("CEO · 2 min · $1.96");
    expect(roundWords(of({})[0]!)).toBe("No run");
  });

  it("falls back to the last thing the agent said when its run gave no answer (each adapter's fixture)", () => {
    expect(of({ runs: [input(RUN, claudeTool as unknown[])] })[0]!.output?.text).toBe("done");
    const pi = of({ runs: [input({ ...RUN, result_text: "Pi's answer." }, piTool as unknown[])] })[0]!;
    expect(pi.output?.text).toBe("Pi's answer.");
    // The fold says what the run did, from its log.
    expect(of({ runs: [input(RUN, claudeTool as unknown[])] })[0]!.story[0]!.did.length).toBeGreaterThan(0);
  });

  it("tells nothing of a run still waiting to start but keeps it in its round", () => {
    const queued = run("run-1", BASE + 1 * MIN, null, { status: "queued", started_at: null });
    const [round] = of({ runs: [input(queued)] });
    // Water is only for what runs: a run waiting to start is said plainly.
    expect(round!.state).toBe("starting");
    expect(roundWords(round!)).toBe("CEO · starting");
    expect(round!.story).toEqual([]);
  });
});

describe("what the agent needs from you (plan/24 §3)", () => {
  it("reads the list under a markdown heading, and leaves that part out of the answer", () => {
    const text = "No team exists yet.\n\n## What I need from you\n\n1. Create a team.\n2. Resume the head.\n\nThat is all.";
    expect(needsFromYou(text)).toEqual({
      asks: ["Create a team.", "Resume the head."],
      rest: "No team exists yet.\n\nThat is all.",
      question: null,
    });
  });

  it("reads a line that is all bold as a heading, and a bulleted list", () => {
    const text = "Done this run.\n\n**What I need from you**\n- Say yes.\n- Or say *no*,\n  with a reason.";
    expect(needsFromYou(text)).toEqual({ asks: ["Say yes.", "Or say *no*,\nwith a reason."], rest: "Done this run.", question: null });
    expect(needsFromYou("**Your asks:**\n\n* One")?.asks).toEqual(["One"]);
    expect(needsFromYou("### To do\n1) First")?.asks).toEqual(["First"]);
  });

  it("finds no asks without such a heading, or with no list right after it", () => {
    expect(needsFromYou("Fixed.\n\n- One\n- Two")).toBeNull();
    expect(needsFromYou("## What I need from you\n\nJust read the page.")).toBeNull();
    // A word that only contains one of the words is not the heading.
    expect(needsFromYou("### Tasks created\n- #5\n- #6")).toBeNull();
    expect(needsFromYou("## Background\n- a")).toBeNull();
  });

  it("takes a bold Question label with its words and the options under it", () => {
    const text =
      "I could not check this.\n\n**Question:** how do you want me to reach Composio? Options:\n\n1. Add it to this agent.\n2. Check it yourself.\n\nTask set to blocked until you answer.";
    expect(needsFromYou(text)).toEqual({
      asks: ["Add it to this agent.", "Check it yourself."],
      question: "how do you want me to reach Composio? Options:",
      rest: "I could not check this.\n\nTask set to blocked until you answer.",
    });
  });

  it("looks past a heading with no list to a later one that has it", () => {
    const text = "## To do\nNothing here.\n\n## What I need from you\n- Say yes.";
    expect(needsFromYou(text)?.asks).toEqual(["Say yes."]);
  });
});
