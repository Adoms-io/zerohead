import type { Approval, Run } from "../api/types";
import { asSentence, clockTime, countWord } from "./agentsState";
import { errorWords, spanWords } from "./whatHappened";

/**
 * The Runs list and one run's facts in words (plan/17 §6). Pure: the pages draw what this says.
 * Nothing here reads a log; a running row's live step comes from `latestStep`.
 */

export type RunFilter = "all" | "going" | "failed";

export const RUN_FILTERS: readonly { key: RunFilter; label: string }[] = [
  { key: "all", label: "All" },
  { key: "going", label: "Going" },
  { key: "failed", label: "Failed" },
];

export function parseRunFilter(value: string | null): RunFilter {
  return value === "going" || value === "failed" ? value : "all";
}

const isGoing = (run: Run) => run.status === "running" || run.status === "queued";
const isFailed = (run: Run) => run.status === "failed" || run.status === "timed_out";

export function filterRuns(runs: readonly Run[], filter: RunFilter): Run[] {
  if (filter === "going") return runs.filter(isGoing);
  if (filter === "failed") return runs.filter(isFailed);
  return [...runs];
}

export function runCounts(runs: readonly Run[]): Record<RunFilter, number> {
  return { all: runs.length, going: runs.filter(isGoing).length, failed: runs.filter(isFailed).length };
}

/** A failed run the owner has not opened: only a computer with the seen mark can say. */
function unseenFailure(run: Run, seenMark: boolean): boolean {
  return seenMark && run.status === "failed" && run.seen_at == null;
}

const cap = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

export interface RunsSentence {
  before: string;
  underlined: string;
  after: string;
  sub: string;
}

/**
 * The title says what the runs are doing; a failure nobody opened leads, underlined. `asked` holds
 * the runs that ended on an approval that still waits: such a run has not finished. `filtered`
 * says the list was narrowed by agent or task, so an empty one is not "no runs yet".
 */
export function runsSentence(
  runs: readonly Run[],
  now: number,
  options: { seenMark: boolean; asked?: ReadonlySet<string>; filtered?: boolean },
): RunsSentence {
  if (runs.length === 0 && options.filtered) {
    return { before: "No run matches these filters.", underlined: "", after: "", sub: "Clear the filters to see every run." };
  }
  if (runs.length === 0) {
    return {
      before: "No runs yet.",
      underlined: "",
      after: "",
      sub: "A run starts when an agent has a task, or when you press Run now.",
    };
  }
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  const going = runs.filter(isGoing).length;
  const finished = runs.filter(
    (run) =>
      run.status === "succeeded" &&
      run.finished_at !== null &&
      run.finished_at >= start.getTime() &&
      !options.asked?.has(run.id),
  ).length;
  const failed = runs.filter((run) => unseenFailure(run, options.seenMark)).length;
  const goingWords =
    going === 0 ? "No run is going." : `${cap(countWord(going))} ${going === 1 ? "run is" : "runs are"} going.`;
  const finishedWords = finished === 0 ? "Nothing has finished today." : `${cap(countWord(finished))} finished today.`;
  if (failed > 0) {
    return {
      before: "",
      underlined: `${cap(countWord(failed))} ${failed === 1 ? "run" : "runs"}`,
      after: " failed.",
      sub: `${goingWords} ${finishedWords}`,
    };
  }
  return { before: goingWords, underlined: "", after: "", sub: finishedWords };
}

export interface RunStateWords {
  text: string;
  /** `alive` is water (it runs), `you` amber (it needs the owner); a failure once seen is plain. */
  tone: "alive" | "you" | "plain";
  /** Plain text with the warning icon in place of the dot. */
  alert: boolean;
  ring: "working" | "you" | undefined;
}

const ENDED: Record<string, string> = {
  succeeded: "Finished",
  failed: "Failed",
  cancelled: "Stopped",
  timed_out: "Timed out",
};

function took(run: Run, now: number): string {
  return spanWords(run.started_at ?? run.created_at, run.finished_at ?? now);
}

/** A row's state: "Running, 4 min", "Finished, 5 min", "Ended, 4 min" when it asked the owner. */
export function runState(run: Run, now: number, options: { asked: boolean; seenMark: boolean }): RunStateWords {
  if (run.status === "queued") return { text: "Starting", tone: "plain", alert: false, ring: undefined };
  if (run.status === "running") {
    return { text: `Running, ${took(run, now)}`, tone: "alive", alert: false, ring: "working" };
  }
  const span = took(run, now);
  if (options.asked) return { text: `Ended, ${span}`, tone: "plain", alert: false, ring: "you" };
  if (unseenFailure(run, options.seenMark)) return { text: `Failed, ${span}`, tone: "you", alert: false, ring: "you" };
  return { text: `${ENDED[run.status] ?? "Ended"}, ${span}`, tone: "plain", alert: isFailed(run), ring: undefined };
}

/** A row's second line, for a run that is not going: a going run says its live step. */
export function runSub(run: Run, asked: Pick<Approval, "title"> | null): string {
  if (asked) return `Asked you to approve: ${asSentence(asked.title)}`;
  if (run.status === "queued") return "Waiting to start.";
  if (isFailed(run)) return errorWords(run.error).first;
  if (run.status === "succeeded") return (run.result_text ?? "").replace(/\s+/g, " ").trim();
  return "";
}

/** "48.2k tokens in, 3.1k out"; nothing when the run reported none. */
export function tokenWords(input: number | null | undefined, output: number | null | undefined): string | null {
  if (input == null && output == null) return null;
  const fmt = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n));
  return `${fmt(input ?? 0)} tokens in, ${fmt(output ?? 0)} out`;
}

export interface RunFacts {
  /** "Finished 09:54, after 5 min", or only "4 min" while it runs: the lead says that it runs. */
  state: string;
  alert: boolean;
  live: boolean;
}

/** One run's own line of facts under its title. */
export function runFacts(run: Run, now: number, options: { asked: boolean }): RunFacts {
  if (run.status === "queued") return { state: "Waiting to start", alert: false, live: false };
  if (run.status === "running") return { state: took(run, now), alert: false, live: true };
  const word = options.asked ? "Ended" : (ENDED[run.status] ?? "Ended");
  const at = clockTime(run.finished_at ?? run.updated_at, now);
  return { state: `${word} ${at}, after ${took(run, now)}`, alert: !options.asked && isFailed(run), live: false };
}
