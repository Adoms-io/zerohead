import { describe, expect, it } from "vitest";
import type { Run } from "../api/types";
import { filterRuns, parseRunFilter, runCounts, runFacts, runState, runSub, runsSentence, tokenWords } from "./runs";

const MIN = 60_000;
// Noon of a fixed day, in the device's own time: "today" starts twelve hours before it.
const NOW = new Date(2026, 11, 8, 12, 0, 0).getTime();

function run(id: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  const going = status === "running" || status === "queued";
  return {
    id,
    agent_id: "agent-1",
    task_id: "task-1",
    status,
    started_at: status === "queued" ? null : NOW - 5 * MIN,
    finished_at: going ? null : NOW - MIN,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 5 * MIN,
    updated_at: NOW - MIN,
    ...extra,
  };
}

describe("the title of Runs", () => {
  const say = (runs: Run[], seenMark = true, more: { asked?: ReadonlySet<string>; filtered?: boolean } = {}) => {
    const s = runsSentence(runs, NOW, { seenMark, ...more });
    return [`${s.before}${s.underlined}${s.after}`, s.sub, s.underlined];
  };

  it("says there are none yet", () => {
    expect(say([])).toEqual(["No runs yet.", "A run starts when an agent has a task, or when you press Run now.", ""]);
  });

  it("says how many are going, then what finished today", () => {
    expect(say([run("a", "running"), run("b", "queued"), run("c", "succeeded")])).toEqual([
      "Two runs are going.",
      "One finished today.",
      "",
    ]);
    expect(say([run("a", "running"), run("c", "succeeded"), run("d", "succeeded")])).toEqual([
      "One run is going.",
      "Two finished today.",
      "",
    ]);
    // Finished is a run that ended well: one that was stopped or failed is not counted.
    expect(say([run("c", "succeeded"), run("d", "cancelled")])).toEqual(["No run is going.", "One finished today.", ""]);
  });

  it("does not count a run as finished while the approval it ended on waits", () => {
    const runs = [run("asked", "succeeded"), run("c", "succeeded")];
    expect(say(runs, true, { asked: new Set(["asked"]) })).toEqual(["No run is going.", "One finished today.", ""]);
    expect(say([run("asked", "succeeded")], true, { asked: new Set(["asked"]) })).toEqual([
      "No run is going.",
      "Nothing has finished today.",
      "",
    ]);
  });

  it("says that no run matches when filters are on, not that there are none yet", () => {
    expect(say([], true, { filtered: true })).toEqual([
      "No run matches these filters.",
      "Clear the filters to see every run.",
      "",
    ]);
  });

  it("says nothing finished today when the newest ended yesterday", () => {
    expect(say([run("c", "succeeded", { finished_at: NOW - 30 * 60 * MIN })])).toEqual([
      "No run is going.",
      "Nothing has finished today.",
      "",
    ]);
  });

  it("leads with a failed run the owner has not opened, underlined", () => {
    const failed = run("f", "failed", { seen_at: null });
    expect(say([failed, run("c", "succeeded")])).toEqual([
      "One run failed.",
      "No run is going. One finished today.",
      "One run",
    ]);
    expect(say([failed, run("g", "failed", { seen_at: null }), run("a", "running")])).toEqual([
      "Two runs failed.",
      "One run is going. Nothing has finished today.",
      "Two runs",
    ]);
    // Once it was opened it no longer leads.
    expect(say([run("f", "failed", { seen_at: 5 })])[0]).toBe("No run is going.");
    // A computer with no seen mark cannot say which were opened: none leads.
    expect(say([failed], false)[0]).toBe("No run is going.");
  });
});

describe("a run's state in words", () => {
  const state = (r: Run, options: { asked?: boolean; seenMark?: boolean } = {}) =>
    runState(r, NOW, { asked: options.asked ?? false, seenMark: options.seenMark ?? true });

  it("says running with how long, in water", () => {
    expect(state(run("a", "running"))).toEqual({ text: "Running, 5 min", tone: "alive", alert: false, ring: "working" });
  });

  it("says a run that has not started", () => {
    expect(state(run("a", "queued"))).toEqual({ text: "Starting", tone: "plain", alert: false, ring: undefined });
  });

  it("says finished with how long it took, and ended when it asked for an approval", () => {
    expect(state(run("a", "succeeded"))).toEqual({ text: "Finished, 4 min", tone: "plain", alert: false, ring: undefined });
    expect(state(run("a", "succeeded"), { asked: true })).toEqual({
      text: "Ended, 4 min",
      tone: "plain",
      alert: false,
      ring: "you",
    });
  });

  it("says failed in amber until it is opened, then plain with the icon", () => {
    expect(state(run("f", "failed", { seen_at: null }))).toEqual({
      text: "Failed, 4 min",
      tone: "you",
      alert: false,
      ring: "you",
    });
    expect(state(run("f", "failed", { seen_at: 9 }))).toEqual({
      text: "Failed, 4 min",
      tone: "plain",
      alert: true,
      ring: undefined,
    });
    // No seen mark on the computer: a failure is plain.
    expect(state(run("f", "failed", { seen_at: null }), { seenMark: false }).tone).toBe("plain");
  });

  it("says stopped and timed out", () => {
    expect(state(run("a", "cancelled")).text).toBe("Stopped, 4 min");
    expect(state(run("a", "timed_out"))).toMatchObject({ text: "Timed out, 4 min", alert: true });
  });
});

describe("a run's second line", () => {
  it("is the question it ended on, the answer, or the first line of why it failed", () => {
    expect(runSub(run("a", "succeeded", { result_text: "Fixed.\n\nAll 14 tests pass." }), null)).toBe(
      "Fixed. All 14 tests pass.",
    );
    expect(runSub(run("a", "succeeded", { result_text: "Fixed." }), { title: "Run the migration" })).toBe(
      "Asked you to approve: Run the migration.",
    );
    expect(
      runSub(run("a", "failed", { error: "exited with code 1: error: no database\nerror: gave up" }), null),
    ).toBe("error: no database");
    expect(runSub(run("a", "queued"), null)).toBe("Waiting to start.");
    expect(runSub(run("a", "cancelled"), null)).toBe("");
  });
});

describe("the filters of Runs", () => {
  const runs = [run("a", "running"), run("b", "queued"), run("c", "succeeded"), run("d", "failed"), run("e", "timed_out")];

  it("reads the filter from the address, and falls back to all", () => {
    expect(parseRunFilter("going")).toBe("going");
    expect(parseRunFilter("failed")).toBe("failed");
    expect(parseRunFilter("nope")).toBe("all");
    expect(parseRunFilter(null)).toBe("all");
  });

  it("shows what each names, and counts them", () => {
    expect(filterRuns(runs, "all").map((r) => r.id)).toEqual(["a", "b", "c", "d", "e"]);
    expect(filterRuns(runs, "going").map((r) => r.id)).toEqual(["a", "b"]);
    expect(filterRuns(runs, "failed").map((r) => r.id)).toEqual(["d", "e"]);
    expect(runCounts(runs)).toEqual({ all: 5, going: 2, failed: 2 });
  });
});

describe("one run's facts", () => {
  it("says the tokens in words", () => {
    expect(tokenWords(48_200, 3_100)).toBe("48.2k tokens in, 3.1k out");
    expect(tokenWords(900, null)).toBe("900 tokens in, 0 out");
    expect(tokenWords(null, null)).toBeNull();
  });

  it("says how it ended, when and after how long", () => {
    const at = new Date(NOW - MIN).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
    expect(runFacts(run("a", "succeeded"), NOW, { asked: false })).toEqual({
      state: `Finished ${at}, after 4 min`,
      alert: false,
      live: false,
    });
    expect(runFacts(run("a", "succeeded"), NOW, { asked: true }).state).toBe(`Ended ${at}, after 4 min`);
    expect(runFacts(run("a", "failed"), NOW, { asked: false })).toEqual({
      state: `Failed ${at}, after 4 min`,
      alert: true,
      live: false,
    });
    expect(runFacts(run("a", "cancelled"), NOW, { asked: false }).state).toBe(`Stopped ${at}, after 4 min`);
    expect(runFacts(run("a", "timed_out"), NOW, { asked: false }).state).toBe(`Timed out ${at}, after 4 min`);
    // While it goes, only how long: the lead says it runs.
    expect(runFacts(run("a", "running"), NOW, { asked: false })).toEqual({ state: "5 min", alert: false, live: true });
    expect(runFacts(run("a", "queued"), NOW, { asked: false })).toEqual({
      state: "Waiting to start",
      alert: false,
      live: false,
    });
  });
});
