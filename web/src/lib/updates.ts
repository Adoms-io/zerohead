import type { ReleaseNoteEntry, UpdateStatus } from "../api/types";
import { hasUpdateNotes, type ServerInfo } from "../api/serverInfo";
import { readStorage, writeStorage } from "../api/storage";
import { agoWords } from "./agentsState";

/**
 * The words of Settings → Updates, the notice and Home's line (`plan/10` §5 and §6). Pure: the
 * computer's answer (`update.status`) goes in, sentences come out. Plain text; an update never
 * needs the owner, so nothing here is amber.
 */

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** Whether an update is going: from the download until the new version is trusted. */
export function updateInProgress(status: UpdateStatus): boolean {
  switch (status.phase.state) {
    case "checking":
    case "downloading":
    case "waiting":
    case "ready":
    case "restarting":
    case "trial":
      return true;
    case "idle":
    case "done":
      return false;
  }
}

/** "6 Dec", in this device's time, as the other dates of the app are said. */
export function dateWords(ms: number): string {
  return new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short" });
}

/** The short sentences that end an update, which take the date at their end. */
const SHORT_ENDS = [
  /^Updated to \S+\.$/,
  /^\S+ did not start, so zerohead went back to \S+\.$/,
  /^The update to \S+ did not finish\.$/,
];

/**
 * "Updated to 0.2.0." becomes "Updated to 0.2.0 on 6 Dec."; any other words get the date in front
 * ("6 Dec: …"), so it is never glued to a path or a version. With no time the words stay. The
 * terminal's `dated` keeps the same rule.
 */
function withDate(sentence: string, finishedAt: number | undefined): string {
  if (finishedAt === undefined) return sentence;
  const date = dateWords(finishedAt);
  return SHORT_ENDS.some((short) => short.test(sentence))
    ? `${sentence.slice(0, -1)} on ${date}.`
    : `${date}: ${sentence}`;
}

/** The one line of state. */
export function updateLine(status: UpdateStatus, now: number): string {
  const phase = status.phase;
  switch (phase.state) {
    case "checking":
      return "Checking for a new version.";
    case "downloading":
      return `Downloading ${phase.version}.`;
    case "waiting":
      return status.runs_going > 0
        ? `Updating to ${phase.version}: waiting for ${plural(status.runs_going, "run", "runs")} to end.`
        : `Updating to ${phase.version}: no run is going, so it starts now.`;
    case "ready":
      return status.detail ?? `Updating to ${phase.version}: getting ready to restart.`;
    case "restarting":
      return status.detail ?? `Restarting to finish the update to ${phase.version}.`;
    case "trial":
      return `zerohead ${status.running} has just started. Runs begin again in a moment.`;
    case "idle":
    case "done":
      break;
  }
  const result = status.result?.trim();
  // A version that did not finish is still available (the owner's Update tries it again), and
  // the computer's own sentence says what happened.
  if (status.available && result === `The update to ${status.available} did not finish.`) {
    return withDate(result, status.finished_at);
  }
  if (status.available) return `${status.available} is available.`;
  if (!result) return `zerohead ${status.running}. Not checked yet.`;
  if (result === "Up to date.") {
    const when = status.checked_at ? `, checked ${agoWords(status.checked_at, now)}` : "";
    const failing = status.last_error ? ` Checks have been failing: ${status.last_error}` : "";
    return `zerohead ${status.running}. Up to date${when}.${failing}`;
  }
  // "Updated to 0.2.0.", "0.2.0 did not start, so zerohead went back to 0.1.4.", "The update to
  // 0.2.0 did not finish.", or why a check could not be made: the computer's own words. The
  // first three are the end of an update, and say when it was when the computer knows.
  return withDate(result, status.finished_at);
}

/** Whether Update now makes sense: a version waits, this computer can take it, and nothing goes. */
export function canApply(status: UpdateStatus): boolean {
  return Boolean(status.available) && status.can_update && !updateInProgress(status);
}

/** Only this computer's own app changes updates; a remote session sees the state and no more. */
export function canChangeUpdates(where: { hosted: boolean; isRemote: boolean }): boolean {
  return !where.hosted && !where.isRemote;
}

export const MODE_WORDS = {
  off: { label: "Off", detail: "Only checks when you press Check now." },
  notify: { label: "Notify", detail: "Checks every day and tells you. You press Update." },
  auto: { label: "Automatic", detail: "Checks every day and updates by itself, between runs." },
} as const;

/**
 * Home's line while new runs are held for an update: from the wait for the runs going, through the
 * restart, to the new version's trial (the server's phases; `crates/server/src/update.rs`).
 * Absent while nothing is held.
 */
export function holdSentence(status: UpdateStatus | undefined): string | null {
  if (!status) return null;
  switch (status.phase.state) {
    case "waiting": {
      const hold = "Holding new runs to update zerohead.";
      const n = status.runs_going;
      if (n <= 0) return hold;
      return `${hold} ${n} ${n === 1 ? "run is" : "runs are"} still going.`;
    }
    case "restarting":
      return "Holding new runs while zerohead restarts to update.";
    case "trial":
      return `zerohead ${status.running} has just started. New runs begin again in a moment.`;
    default:
      return null;
  }
}

export const NOTICE_DISMISSED_KEY = "zerohead.update_notice_dismissed";

export function dismissedVersion(): string | null {
  return readStorage(NOTICE_DISMISSED_KEY);
}

export function dismissVersion(version: string): void {
  writeStorage(NOTICE_DISMISSED_KEY, version);
}

export interface UpdateNoticeContent {
  version: string;
  text: string;
}

/**
 * The calm line at the top, in notify mode only, for a version the owner has not dismissed. Not
 * shown while an update goes or when this computer cannot take one (Settings says why).
 */
export function noticeFor(
  status: UpdateStatus | undefined,
  dismissed: string | null,
): UpdateNoticeContent | null {
  if (!status || status.mode !== "notify" || !status.available) return null;
  if (!status.can_update || updateInProgress(status)) return null;
  if (dismissed === status.available) return null;
  return { version: status.available, text: `zerohead ${status.available} is available.` };
}

export const POST_UPDATE_DISMISSED_KEY = "zerohead.whats_new_dismissed";
const MAX_BUNDLED_RELEASES = 10;

export function localDismissedWhatsNew(): string | null {
  return readStorage(POST_UPDATE_DISMISSED_KEY);
}

export function dismissLocalWhatsNew(version: string): void {
  writeStorage(POST_UPDATE_DISMISSED_KEY, version);
}

/** Label for a "What's new" disclosure button (`plan/37` §3.1.2). */
export function whatsNewHeading(entries: ReleaseNoteEntry[], fallbackVersion?: string): string {
  if (entries.length === 1) {
    return `What's new in ${entries[0]!.version}`;
  }
  if (entries.length > 1) {
    const newest = entries[0]!.version;
    const oldest = entries[entries.length - 1]!.version;
    return `What's new in ${oldest}–${newest}`;
  }
  return fallbackVersion ? `What's new in ${fallbackVersion}` : "What's new";
}

/** Formats verified `ReleaseNoteEntry[]` into Markdown for `SafeMarkdown`. */
export function formatReleaseNotesMarkdown(entries: ReleaseNoteEntry[]): string {
  if (entries.length === 0) return "";
  const sections =
    entries.length === 1
      ? [
          entries[0]!.date
            ? `*Released ${entries[0]!.date}*\n\n${entries[0]!.notes}`
            : entries[0]!.notes,
        ]
      : entries.map((entry) => {
          const title = entry.date ? `${entry.version} (${entry.date})` : entry.version;
          return `#### ${title}\n\n${entry.notes}`;
        });
  if (entries.length >= MAX_BUNDLED_RELEASES) {
    sections.push("*Earlier releases omitted.*");
  }
  return sections.join("\n\n");
}

/** Whether Home should show the quiet post-update "What's new" banner (`plan/37` §3.2). */
export function shouldShowPostUpdateBanner(
  status: UpdateStatus | undefined,
  server: ServerInfo | null,
  localDismissed: string | null,
): boolean {
  if (!hasUpdateNotes(server) || !status) return false;
  if (status.phase.state !== "done" && status.phase.state !== "idle") return false;
  if (!status.installed_notes || status.installed_notes.length === 0) return false;
  if (status.whats_new_unseen !== true) return false;
  return localDismissed !== status.running;
}
