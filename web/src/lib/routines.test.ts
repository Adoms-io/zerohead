import { describe, expect, it } from "vitest";
import type { Routine } from "../api/types";
import { draftOf, dueWords, nextWords, routineLine, scheduleOf, scheduleProblem, scheduleWords } from "./routines";

const routine = (over: Partial<Routine> = {}): Routine => ({
  id: "r1",
  title: "Morning check",
  instructions: "",
  agent_id: "a1",
  schedule: { kind: "weekdays", days: ["fri", "mon", "tue", "wed", "thu"], at: "09:00" },
  time_zone: "Asia/Kuala_Lumpur",
  paused: false,
  notify: "each_time",
  created_at: 0,
  updated_at: 0,
  ...over,
});

// Wed 9 Dec 2026, 10:00 in Kuala Lumpur (UTC+8).
const NOW = Date.UTC(2026, 11, 9, 2, 0);

describe("routines in words", () => {
  it("says each schedule", () => {
    expect(scheduleWords({ kind: "daily", at: "07:30" })).toBe("Every day at 07:30");
    expect(scheduleWords({ kind: "weekdays", days: ["fri", "mon", "tue", "wed", "thu"], at: "09:00" })).toBe(
      "Every weekday at 09:00",
    );
    expect(scheduleWords({ kind: "weekdays", days: ["thu", "mon"], at: "18:30" })).toBe("Every Mon and Thu at 18:30");
    expect(scheduleWords({ kind: "weekdays", days: ["fri", "mon", "wed"], at: "08:00" })).toBe(
      "Every Mon, Wed and Fri at 08:00",
    );
    expect(scheduleWords({ kind: "weekdays", days: ["sat", "sun"], at: "10:00" })).toBe(
      "Every Saturday and Sunday at 10:00",
    );
    expect(scheduleWords({ kind: "every_hours", hours: 1 })).toBe("Every hour");
    expect(scheduleWords({ kind: "every_hours", hours: 6 })).toBe("Every 6 hours");
  });

  it("says the next time in the routine's zone, not the browser's", () => {
    // Thu 10 Dec 09:00 in Kuala Lumpur is 01:00 UTC.
    const r = routine({ next_due_at: Date.UTC(2026, 11, 10, 1, 0) });
    expect(routineLine(r, "Ada", NOW)).toBe(
      "Every weekday at 09:00 (Asia/Kuala_Lumpur) · Ada · next Thu 09:00",
    );
    expect(nextWords(routine({ paused: true }), NOW)).toBe("paused");
    expect(nextWords(routine({ next_due_at: Date.UTC(2026, 11, 20, 1, 0) }), NOW)).toBe("next 20 Dec 09:00");
  });

  it("checks a draft as the computer would and builds the schedule", () => {
    const draft = draftOf({ kind: "daily", at: "09:00" });
    expect(scheduleProblem({ ...draft, at: "9am" })).toBe('"9am" is not a time like 09:00.');
    expect(scheduleProblem({ ...draft, kind: "weekdays", days: [] })).toBe("Choose at least one day.");
    expect(scheduleProblem({ ...draft, kind: "every_hours", hours: "25" })).toBe(
      "Every 1 to 24 hours, as a whole number.",
    );
    expect(scheduleProblem({ ...draft, kind: "every_hours", hours: "1.5" })).toBe(
      "Every 1 to 24 hours, as a whole number.",
    );
    expect(scheduleOf({ ...draft, kind: "weekdays", days: ["fri", "mon"] })).toEqual({
      kind: "weekdays",
      days: ["mon", "fri"],
      at: "09:00",
    });
    expect(scheduleOf({ ...draft, kind: "every_hours", hours: " 3 " })).toEqual({ kind: "every_hours", hours: 3 });
  });

  it("says a time in UTC, and names UTC, for a zone this browser does not know", () => {
    // 9 Dec 2026 is a Wednesday; 09:00 UTC.
    const at = Date.UTC(2026, 11, 9, 9, 0);
    expect(() => new Intl.DateTimeFormat("en-GB", { timeZone: "Nowhere/Here" })).toThrow();
    expect(dueWords(at, "Nowhere/Here", at - 3_600_000)).toBe("Wed 09:00 UTC");
    expect(nextWords(routine({ time_zone: "Nowhere/Here", next_due_at: at }), at - 3_600_000)).toBe(
      "next Wed 09:00 UTC",
    );
  });
});
