# 20. Routines

Status: requested by the owner on 2026-12-09 and built the same day (build 109, API level 16, company migration `0014_routines.sql`). The terminal UI is the next milestone (§5). Nothing is merged until the owner says yes.

A **routine** gives an agent the same task on a schedule. It belongs to a company and has a title, what to do (the description of each task), the agent, a schedule, an IANA time zone, and on or paused. When it is due it makes one task, `<title> — <date>`, assigned to the agent; that task's normal `assignment` wakeup is the only path from a routine to a run.

## 1. What was built

| Where | What |
|---|---|
| `crates/core/src/routines.rs` | `Routine`, `RoutineSchedule` (`daily {at}`, `weekdays {days, at}`, `every_hours {hours}`), `Weekday`, `RoutineOutcome`, the params, the limits (`ROUTINE_MAX_PER_DAY` 24, `ROUTINE_MIN_GAP_MS` one hour); `routine.updated` and `routine.deleted` events; `routine_id` on `tasks.list` |
| `crates/store/migrations/company/0014_routines.sql`, `crates/store/src/company/routines.rs` | The `routines` table (schedule as kind, minute of the day, a weekday bitmask, hours, `anchor_at`), `tasks.routine_id` (`ON DELETE SET NULL`) and `tasks.routine_slot_at`. Every due time is decided in one `IMMEDIATE` transaction that first checks the stored `next_due_at` is still the one the engine read (a second pass for the same minute finds it moved and does nothing), moves it on, then makes the task, skips or pauses. Archive and delete pause the agent's routines in their own transaction |
| `crates/engine/src/routines.rs` | The next due time (`jiff`; the engine asks for the bundled time-zone database, and in the `zerohead` program, where the terminal UI also turns on `tzdb-zoneinfo`, the system's zoneinfo is read first and the bundled copy is the fallback), the checks and their words, why an agent cannot run (`routine_block`), the scheduler pass (`run_routines`, each tick, also while an update holds runs), the start (`routines_after_start`, in `recover`), Run now through the scheduler's gate |
| `crates/server/src/rpc.rs` | `routines.list` / `create` / `update` / `pause` / `resume` / `delete` / `run_now`; `API_LEVEL` 16 |
| `web/src/pages/RoutinesPage.tsx`, `RoutineDetailPage.tsx`, `web/src/components/routines/`, `web/src/lib/routines.ts` | More → Routines (each routine in words), New routine, one routine's page with lines changed in place (`useLineEditor`, `Line` and `Pick` now exported by `AgentLines.tsx`), Pause/Resume, Run now and Delete through `ConfirmSheet`, the tasks it made, and a Routines section on the agent's page. Only at `ROUTINES_API_LEVEL` |
| `site/content/docs/2.using-zerohead/11.routines.md` | The docs page; Tasks and runs → "What starts a run" names routines |

Tests: `crates/engine/tests/routines.rs` (a fixed clock: midnight, New York's March gap and November fold, a computer off for days, after a start, resume, the open task, the agent paused, archived, deleted, held by a budget, at its tool's usage limit, its tool not connected, spend that cannot be recorded, the update hold, Run now, every hour for 26 hours, the 24 cap, weekdays, 200 passes in one minute making one task), the store's unit test of the stale guard, `crates/server/tests/routines.rs` (the methods and events over the protocol, Run now making one task and one run, archive pausing), `crates/server/tests/connect.rs` (a remote session), `web/src/lib/routines.test.ts`, `web/src/pages/Routines.test.tsx` (nothing asked of a computer below level 16; Run now asks first), `web/e2e/routines.spec.ts`.

## 2. The rules (spending safety)

They sit beside the triggers exception in AGENTS.md "Spending safety" and in `plan/05` §7.

- **One open task per routine.** While the task it made last is open (not done or cancelled), a due time makes nothing: "Skipped: the last one is still open." on the routine and in the activity log.
- **No catch-up.** A due time more than 15 minutes late (`ROUTINE_LATE_MS`: the computer was off or asleep) is moved to the next one from now, silently. At start every routine's next due time is worked out from now. Resume works it out from now.
- **24 a day, an hour apart.** Counted on the times the tasks were due (`routine_slot_at`), in the day before the time being decided.
- **Only for an agent that can run.** Paused, held by a budget, a spend fault or a usage limit (the holds are worked out at that moment, as before a start, not read from what was last stored), its tool not connected, or its OpenRouter key missing: nothing is made, and the routine says why. Archived or deleted: the routine is paused ("Paused: Ada was archived."). A check that cannot be made makes nothing ("zerohead could not check whether its agent can run.").
- **Not during an update.** While the update hold or trial is on, a due time is skipped ("Skipped: zerohead was updating.").
- **Run now** is one call per press, refused (and nothing written, except a task withdrawn by the check made again after the commit, decision 17) by the same rules, and through the same gate as an agent's Run now.

## 3. Decisions made while building

1. A due time is moved on whatever happens (made, skipped, paused), so one time is decided once.
2. A missed time is not recorded; only a time that came and was skipped says so. "Skipped" each 15 minutes for a sleeping computer would be noise.
3. Every N hours counts from the minute the schedule was saved (`anchor_at`); a new schedule or zone counts again from then. Resume keeps the anchor.
4. Clock times use `jiff`'s compatible rule: a time in the spring gap is made one hour later (02:30 becomes 03:30 in New York), a time in the autumn fold the first time only.
5. The task's title has the date in the routine's zone ("9 Dec 2026"), also for every N hours. Its description is exactly what to do.
6. Run now works on a paused routine (the owner asked for it on purpose), counts toward the cap and the hour, and does not move the next due time.
7. A routine for an agent held by a budget, a spend fault or a usage limit makes nothing, rather than a task whose wakeup would wait and start a run late.
8. Restoring an archived agent does not resume its routines: the owner presses Resume.
9. Deleting a routine keeps the tasks it made; their link to it is cleared.
10. An unknown time zone is refused on save: "zerohead does not know the time zone "X". Use a name such as Europe/London."
11. A routine's tasks are listed with `tasks.list {routine_id}`; `Task` itself carries no routine field, so no other screen changed.
12. The routine writes are changing methods in the app (`methodKinds.ts`): never sent again after a lost answer.
13. The agent's holds are worked out when a routine is due (`apply_holds`, as the scheduler does before a start), because the stored columns are only refreshed when a run is considered: a tool at its usage limit would otherwise still get a task.
14. At start, a company whose routines cannot be read is logged and skipped, so routines never keep zerohead from starting; its due times are then moved on, not made, at the first pass when they are more than 15 minutes old.
15. The routine pages say "This computer runs a zerohead without routines" on a computer below level 16 and ask it nothing (a switch to an older remembered computer can land on `/routines`).
16. Activity shows routine entries by their action names (`routine.skipped`, `routine.task_created`, …), as it shows every other action.

17. After the review (2026-12-09): the store reads the agent again inside the transaction that decides a due time (paused, budget or usage hold, spend fault, archived, deleted), and decides nothing when the routine's agent, title or zone changed since the engine read it (the next pass decides on what is stored then; Run now says "The routine changed while it was being run. Try again."). The checks only the engine can make (its tool connected, the OpenRouter key, a fault or usage window held in memory) are made again right after the commit; when they now block, the task is cancelled and its wakeup dropped in one transaction (`withdraw_routine_task`), and the routine says why. Owner actions on those settings take neither the scheduler's lock nor the run gate, so this is the only way to keep "never a task for an agent that cannot run" for them. A withdrawn task keeps its `routine_slot_at`, so it still counts toward the hour apart and the 24 a day: the safe side.
18. Create, update, pause and resume read the routine, check the agent and work out the next due time in one `IMMEDIATE` transaction (the engine hands the store its rule for the next due time, which reads nothing). A paused routine never has a due time, a running one always has one (unless its zone is unknown), and at start a running routine with none gets its next. Resuming, or changing anything but the zone of, a routine whose stored zone this build no longer knows is no longer refused: it is saved with no due time, and the routine says nothing until its zone is changed.
19. Run now syncs the usage windows before it decides, so a window a run reported full since the last pass counts at once.
20. `Factory` is refused on save: it is in the time-zone database but names no place, and browsers do not know it. A zone the browser does not know is said in UTC, with "UTC" after the time, instead of failing the page.
21. A routine deleted while a pass is under way is left alone and the pass goes on; a clock time is two ASCII digits, a colon and two ASCII digits (no signs).

## 4. Not verified live

Only the fake agent has run a routine's task. No routine has fired across a real night, a real change of the clocks, or a real sleep of the computer; the tests use a fixed clock.

## 5. Next milestone: the terminal UI

`crates/tui`: More → Routines with the same list line, an `n` New routine form (title, what to do, agent, schedule, the computer's zone by default), one routine's page with `e` change (one `routines.update` per Save), `p` pause or resume, `r` Run now and `x` delete each through `confirm.rs` starting on Go back, its tasks, and the agent's page listing its routines; gated at API level 16 (`ROUTINES_API_LEVEL`).
