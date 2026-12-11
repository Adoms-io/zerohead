// Routines in words (`plan/20`): the schedule, when it is next due in the routine's own zone, a
// list's line, and the form's draft of a schedule.
import type { Routine, RoutineNotify, RoutineSchedule, Weekday } from "../api/types";

export const WEEKDAYS: Weekday[] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

export const WEEKDAY_WORDS: Record<Weekday, string> = {
  mon: "Mon",
  tue: "Tue",
  wed: "Wed",
  thu: "Thu",
  fri: "Fri",
  sat: "Sat",
  sun: "Sun",
};

const inOrder = (days: Weekday[]) => WEEKDAYS.filter((d) => days.includes(d));
const same = (a: Weekday[], b: Weekday[]) => a.length === b.length && a.every((d, i) => d === b[i]);

/** "Mon, Wed and Fri". */
function dayList(days: Weekday[]): string {
  const names = inOrder(days).map((d) => WEEKDAY_WORDS[d]);
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}` : (names[0] ?? "");
}

/** "Every day at 09:00", "Every weekday at 09:00", "Every Mon and Thu at 18:30", "Every 3 hours". */
export function scheduleWords(schedule: RoutineSchedule): string {
  switch (schedule.kind) {
    case "daily":
      return `Every day at ${schedule.at}`;
    case "weekdays": {
      const days = inOrder(schedule.days);
      if (days.length === 7) return `Every day at ${schedule.at}`;
      if (same(days, ["mon", "tue", "wed", "thu", "fri"])) return `Every weekday at ${schedule.at}`;
      if (same(days, ["sat", "sun"])) return `Every Saturday and Sunday at ${schedule.at}`;
      return `Every ${dayList(days)} at ${schedule.at}`;
    }
    case "every_hours":
      return schedule.hours === 1 ? "Every hour" : `Every ${schedule.hours} hours`;
  }
}

function format(zone: string): Intl.DateTimeFormat {
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: zone,
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
}

/** The parts of the time in `zone`, or in UTC (`utc`) when this browser does not know `zone`. */
function parts(ms: number, zone: string) {
  let formatter: Intl.DateTimeFormat;
  let utc = false;
  try {
    formatter = format(zone);
  } catch {
    formatter = format("UTC");
    utc = true;
  }
  const out: Record<string, string> = {};
  for (const p of formatter.formatToParts(ms)) {
    out[p.type] = p.value;
  }
  return { part: (type: string) => out[type] ?? "", utc };
}

/**
 * "Mon 09:00" in the routine's zone, or "9 Dec 09:00" when it is a week or more away. A zone this
 * browser does not know is said in UTC, and says so: "Mon 09:00 UTC".
 */
export function dueWords(ms: number, zone: string, now: number): string {
  const p = parts(ms, zone);
  const when = ms - now >= 6 * 86_400_000 ? `${p.part("day")} ${p.part("month")}` : p.part("weekday");
  return `${when} ${p.part("hour")}:${p.part("minute")}${p.utc ? " UTC" : ""}`;
}

/** What is next for it: "next Mon 09:00", or "paused". */
export function nextWords(routine: Routine, now: number): string {
  if (routine.paused) return "paused";
  if (routine.next_due_at == null) return "not due";
  return `next ${dueWords(routine.next_due_at, routine.time_zone, now)}`;
}

/** The list's line: "Every weekday at 09:00 (Asia/Kuala_Lumpur) · Ada · next Mon 09:00". */
export function routineLine(routine: Routine, agentName: string, now: number): string {
  return `${scheduleWords(routine.schedule)} (${routine.time_zone}) · ${agentName} · ${nextWords(routine, now)}`;
}

/** The browser's own time zone, which a new routine starts with. */
export function browserZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** The zones the browser knows, for the field's suggestions (the computer decides). */
export function knownZones(): string[] {
  const intl = Intl as unknown as { supportedValuesOf?: (key: string) => string[] };
  try {
    return intl.supportedValuesOf?.("timeZone") ?? [];
  } catch {
    return [];
  }
}

/** A schedule as the form holds it: every field, whichever kind is chosen. */
export interface ScheduleDraft {
  kind: RoutineSchedule["kind"];
  at: string;
  days: Weekday[];
  hours: string;
}

export function draftOf(schedule: RoutineSchedule): ScheduleDraft {
  return {
    kind: schedule.kind,
    at: schedule.kind === "every_hours" ? "09:00" : schedule.at,
    days: schedule.kind === "weekdays" ? inOrder(schedule.days) : ["mon", "tue", "wed", "thu", "fri"],
    hours: schedule.kind === "every_hours" ? String(schedule.hours) : "4",
  };
}

export const NEW_SCHEDULE: ScheduleDraft = draftOf({
  kind: "weekdays",
  days: ["mon", "tue", "wed", "thu", "fri"],
  at: "09:00",
});

/** What is wrong with the draft, in the computer's words, or null. */
export function scheduleProblem(draft: ScheduleDraft): string | null {
  if (draft.kind !== "every_hours" && !/^([01]\d|2[0-3]):[0-5]\d$/.test(draft.at)) {
    return `"${draft.at}" is not a time like 09:00.`;
  }
  if (draft.kind === "weekdays" && draft.days.length === 0) return "Choose at least one day.";
  if (draft.kind === "every_hours") {
    const n = Number(draft.hours);
    if (!/^\d+$/.test(draft.hours.trim()) || n < 1 || n > 24) return "Every 1 to 24 hours, as a whole number.";
  }
  return null;
}

/** The schedule the draft says; call only when `scheduleProblem` is null. */
export const ROUTINE_NOTIFY_OPTIONS: readonly { value: RoutineNotify; label: string; hint: string }[] = [
  {
    value: "each_time",
    label: "Each time",
    hint: "Send a notification whenever the routine finishes, and put the result in your Inbox.",
  },
  {
    value: "only_when_needed",
    label: "Only when it needs me",
    hint: "Notify only if the routine asks a question, fails, or pauses itself. Finished results still appear in Inbox.",
  },
  {
    value: "never",
    label: "Never",
    hint: "No push notification; put the result in your Inbox only.",
  },
];

export function notifyWords(notify: RoutineNotify | undefined): string {
  switch (notify) {
    case "only_when_needed":
      return "Only when it needs me";
    case "never":
      return "Never";
    case "each_time":
    default:
      return "Each time";
  }
}

export function scheduleOf(draft: ScheduleDraft): RoutineSchedule {
  switch (draft.kind) {
    case "daily":
      return { kind: "daily", at: draft.at };
    case "weekdays":
      return { kind: "weekdays", days: inOrder(draft.days), at: draft.at };
    case "every_hours":
      return { kind: "every_hours", hours: Number(draft.hours.trim()) };
  }
}
