//! Routines (`plan/20`): work an agent is given at set clock times. Here are the due times
//! (`jiff`, in the routine's own time zone), the checks only the engine can make (the agent's
//! tool, its holds, the update hold), and the events. The limits are decided in one store
//! transaction (`zerohead_store`'s `fire_routine`).
//!
//! A routine only ever starts work through the task it makes: the task's `assignment` wakeup, so
//! every budget, usage window, spend fault, hourly run limit and harness check applies unchanged.
//! Times missed while the computer was off or the routine was paused are never made up.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use zerohead_core::{
    Actor, AgentStatus, CompanyId, Event, ROUTINE_INSTRUCTIONS_CHARS, ROUTINE_TITLE_CHARS, Routine,
    RoutineId, RoutineNotify, RoutineSchedule, RoutinesCreateParams, RoutinesUpdateParams, Task,
    parse_clock,
};
use zerohead_store::{CompanyDb, NewRoutine, RoutineFire, RoutineFired, RoutinePatch, StoreError};

/// `next_due` for the store, which calls it inside its transaction: `None` for a zone this build
/// does not know.
fn due_after(now: i64) -> impl Fn(&RoutineSchedule, &str, i64) -> Option<i64> {
    move |schedule, zone, anchor| {
        TimeZone::get(zone)
            .ok()
            .map(|zone| next_due(schedule, &zone, anchor, now))
    }
}

use crate::{Engine, EngineError, Result};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
/// A due time is kept this long after it passes. A pass that comes later than this (the
/// computer slept, or the server could not check) treats it as missed: nothing is made up.
pub const ROUTINE_LATE_MS: i64 = 15 * MINUTE_MS;
/// What a routine due during an update says.
const UPDATING_WORDS: &str = "zerohead was updating.";

/// The next time `schedule` is due strictly after `after` (Unix ms). Clock times are read in
/// `zone`; a time that does not exist that day (a daylight-saving gap) resolves the way `jiff`
/// does by default, to the same distance after the gap, and a time that happens twice (the
/// clocks going back) is due the first time only. `every_hours` counts from `anchor`.
pub fn next_due(schedule: &RoutineSchedule, zone: &TimeZone, anchor: i64, after: i64) -> i64 {
    let (at, days) = match schedule {
        RoutineSchedule::EveryHours { hours } => {
            let step = i64::from((*hours).clamp(1, 24)) * HOUR_MS;
            return anchor + ((after - anchor).div_euclid(step) + 1) * step;
        }
        RoutineSchedule::Daily { at } => (at, None),
        RoutineSchedule::Weekdays { days, at } => (at, Some(days)),
    };
    let minutes = parse_clock(at).unwrap_or(0);
    let (hour, minute) = ((minutes / 60) as i8, (minutes % 60) as i8);
    let Ok(from) = Timestamp::from_millisecond(after) else {
        return after + HOUR_MS * 24;
    };
    let mut date: Date = from.to_zoned_datetime(zone.clone()).date();
    // Eight days always reach the next chosen weekday and a time after `after`.
    for _ in 0..9 {
        let wanted = days.is_none_or(|days| {
            days.iter()
                .any(|day| day.index() as i8 == date.weekday().to_monday_zero_offset())
        });
        if wanted && let Ok(due) = date.at(hour, minute, 0, 0).to_zoned_datetime(zone.clone()) {
            let due = due.timestamp().as_millisecond();
            if due > after {
                return due;
            }
        }
        match date.tomorrow() {
            Ok(next) => date = next,
            Err(_) => break,
        }
    }
    after + HOUR_MS * 24
}

/// The time zone a routine names, or why it cannot be used.
pub fn zone_of(name: &str) -> Result<TimeZone> {
    TimeZone::get(name).map_err(|_| {
        EngineError::Invalid(format!(
            "zerohead does not know the time zone \"{name}\". Use a name such as Europe/London."
        ))
    })
}

/// A zone a routine may be saved with: one `jiff` knows, except `Factory`, a placeholder in the
/// time-zone database that names no place and that browsers do not know.
fn check_zone(name: &str) -> Result<()> {
    zone_of(name)?;
    if name == "Factory" {
        return Err(EngineError::Invalid(format!(
            "zerohead does not know the time zone \"{name}\". Use a name such as Europe/London."
        )));
    }
    Ok(())
}

/// `<routine title> — <date>`, the date as it is in the routine's time zone at `at`.
pub fn task_title(title: &str, zone: &TimeZone, at: i64) -> String {
    match Timestamp::from_millisecond(at) {
        Ok(at) => format!(
            "{title} — {}",
            at.to_zoned_datetime(zone.clone()).strftime("%-d %b %Y")
        ),
        Err(_) => title.to_owned(),
    }
}

fn check_schedule(schedule: &RoutineSchedule) -> Result<()> {
    let clock = |at: &str| {
        parse_clock(at)
            .map(|_| ())
            .ok_or_else(|| EngineError::Invalid(format!("\"{at}\" is not a time like 09:00.")))
    };
    match schedule {
        RoutineSchedule::Daily { at } => clock(at),
        RoutineSchedule::Weekdays { days, at } => {
            if days.is_empty() {
                return Err(EngineError::Invalid("Choose at least one day.".into()));
            }
            clock(at)
        }
        RoutineSchedule::EveryHours { hours } => {
            if !(1..=24).contains(hours) {
                return Err(EngineError::Invalid(
                    "Every 1 to 24 hours, as a whole number.".into(),
                ));
            }
            Ok(())
        }
    }
}

fn check_title(title: &str) -> Result<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(EngineError::Invalid("Give the routine a title.".into()));
    }
    if title.chars().count() > ROUTINE_TITLE_CHARS {
        return Err(EngineError::Invalid(format!(
            "A title is at most {ROUTINE_TITLE_CHARS} characters."
        )));
    }
    Ok(title.to_owned())
}

fn check_instructions(text: &str) -> Result<()> {
    if text.chars().count() > ROUTINE_INSTRUCTIONS_CHARS {
        return Err(EngineError::Invalid(format!(
            "What it does is at most {ROUTINE_INSTRUCTIONS_CHARS} characters."
        )));
    }
    Ok(())
}

fn minute_of(now: i64) -> i64 {
    now - now.rem_euclid(MINUTE_MS)
}

impl Engine {
    pub fn create_routine(&self, p: RoutinesCreateParams, now: i64) -> Result<Routine> {
        self.create_routine_by(&Actor::User, p, now)
    }

    pub fn create_routine_by(
        &self,
        actor: &Actor,
        p: RoutinesCreateParams,
        now: i64,
    ) -> Result<Routine> {
        let db = self.inner.store.company(&p.company_id)?;
        let title = check_title(&p.title)?;
        check_instructions(&p.instructions)?;
        check_schedule(&p.schedule)?;
        check_zone(&p.time_zone)?;
        let routine = db.create_routine_by(
            actor,
            NewRoutine {
                title,
                instructions: p.instructions,
                agent_id: p.agent_id,
                schedule: p.schedule,
                time_zone: p.time_zone,
                paused: p.paused.unwrap_or(false),
                notify: p.notify.unwrap_or(RoutineNotify::EachTime),
                anchor_at: minute_of(now),
            },
            now,
            &due_after(now),
        )?;
        self.announce(&p.company_id, &routine);
        Ok(routine)
    }

    pub fn list_routines(
        &self,
        company_id: &CompanyId,
        agent_id: Option<&zerohead_core::AgentId>,
    ) -> Result<Vec<Routine>> {
        Ok(self
            .inner
            .store
            .company(company_id)?
            .list_routines(agent_id)?)
    }

    /// Changes the lines given. A new schedule or time zone counts from now: nothing that would
    /// have been due before is made up. The store reads the routine, checks the agent and works
    /// out the due time in one transaction.
    pub fn update_routine(&self, p: RoutinesUpdateParams, now: i64) -> Result<Routine> {
        self.update_routine_by(&Actor::User, p, now)
    }

    pub fn update_routine_by(
        &self,
        actor: &Actor,
        p: RoutinesUpdateParams,
        now: i64,
    ) -> Result<Routine> {
        let db = self.inner.store.company(&p.company_id)?;
        let title = p.title.as_deref().map(check_title).transpose()?;
        if let Some(text) = &p.instructions {
            check_instructions(text)?;
        }
        if let Some(schedule) = &p.schedule {
            check_schedule(schedule)?;
        }
        if let Some(zone) = &p.time_zone {
            check_zone(zone)?;
        }
        let patch = RoutinePatch {
            title,
            instructions: p.instructions,
            agent_id: p.agent_id,
            schedule: p.schedule,
            time_zone: p.time_zone,
            paused: None,
            notify: p.notify,
        };
        let routine = db.update_routine_by(
            actor,
            &p.routine_id,
            patch,
            "routine.updated",
            now,
            &due_after(now),
        )?;
        self.announce(&p.company_id, &routine);
        Ok(routine)
    }

    pub fn pause_routine(
        &self,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<Routine> {
        self.pause_routine_by(&Actor::User, company_id, id, now)
    }

    pub fn pause_routine_by(
        &self,
        actor: &Actor,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<Routine> {
        self.set_routine_paused(actor, company_id, id, true, now)
    }

    /// Resumes it from now: the next due time after now, never one that passed while paused.
    pub fn resume_routine(
        &self,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<Routine> {
        self.resume_routine_by(&Actor::User, company_id, id, now)
    }

    pub fn resume_routine_by(
        &self,
        actor: &Actor,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<Routine> {
        self.set_routine_paused(actor, company_id, id, false, now)
    }

    fn set_routine_paused(
        &self,
        actor: &Actor,
        company_id: &CompanyId,
        id: &RoutineId,
        paused: bool,
        now: i64,
    ) -> Result<Routine> {
        let db = self.inner.store.company(company_id)?;
        let patch = RoutinePatch {
            paused: Some(paused),
            ..RoutinePatch::default()
        };
        let action = if paused {
            "routine.paused"
        } else {
            "routine.resumed"
        };
        let routine = db.update_routine_by(actor, id, patch, action, now, &due_after(now))?;
        self.announce(company_id, &routine);
        Ok(routine)
    }

    pub fn delete_routine(&self, company_id: &CompanyId, id: &RoutineId, now: i64) -> Result<()> {
        self.delete_routine_by(&Actor::User, company_id, id, now)
    }

    pub fn delete_routine_by(
        &self,
        actor: &Actor,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<()> {
        self.inner
            .store
            .company(company_id)?
            .delete_routine_by(actor, id, now)?;
        self.publish(
            company_id,
            Event::RoutineDeleted {
                routine_id: id.clone(),
            },
        );
        Ok(())
    }

    /// Run now: makes the routine's task at once, under every rule a due time is under, or
    /// refuses with why and makes nothing. A paused routine can be run this way; its due time
    /// does not move.
    pub fn run_routine_now(
        &self,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<(Routine, Task)> {
        self.run_routine_now_by(&Actor::User, company_id, id, now)
    }

    /// Like [`Self::run_routine_now`], recording `actor` on the `routine.task_created` activity.
    pub fn run_routine_now_by(
        &self,
        actor: &Actor,
        company_id: &CompanyId,
        id: &RoutineId,
        now: i64,
    ) -> Result<(Routine, Task)> {
        // Held for the whole request, as `agents.run_now` does: an update cannot start its hold
        // between this check and the task's wakeup.
        let _not_held = self.run_gate()?;
        // A usage window a run reported since the last pass counts now, not at the next pass.
        // When it cannot be read, nothing is made.
        let transitions = self.sync_usage_limits(now)?;
        self.publish_usage_transitions(&transitions)?;
        let db = self.inner.store.company(company_id)?;
        let routine = db.get_routine(id)?;
        let zone = zone_of(&routine.time_zone)?;
        let block = self.routine_block(company_id, &db, &routine, now)?;
        let fire = RoutineFire {
            due_at: None,
            next_due_at: None,
            slot_at: now,
            agent_id: routine.agent_id.clone(),
            routine_title: routine.title.clone(),
            time_zone: routine.time_zone.clone(),
            block,
            title: task_title(&routine.title, &zone, now),
            now,
        };
        let refused = |why: &str| EngineError::Conflict(capital(why));
        let (routine, task) =
            db.run_routine_now_by(actor, id, &fire)
                .map_err(|error| match error {
                    StoreError::Conflict(why) => refused(&why),
                    other => other.into(),
                })?;
        if let Some(why) = self.withdraw_if_blocked(company_id, &db, &routine, &task, now) {
            return Err(refused(&why));
        }
        // Nothing withdrawn: the task and the routine are announced here.
        self.publish(company_id, Event::TaskCreated { task: task.clone() });
        self.announce(company_id, &routine);
        Ok((routine, task))
    }

    /// After a start, every running routine is due next at its first time after `now`: a time
    /// that passed while the computer was off is not made up.
    pub fn routines_after_start(&self, now: i64) -> Result<()> {
        for company in self.inner.store.list_companies()? {
            // One company's routines that cannot be read never keep zerohead from starting. Their
            // stored due times are then left as they were: one passed more than
            // `ROUTINE_LATE_MS` ago is still moved on, not made, at its first pass.
            if let Err(error) = self.company_routines_after_start(&company.id, now) {
                tracing::error!(company = %company.id, %error, "could not move routines on at start");
            }
        }
        Ok(())
    }

    fn company_routines_after_start(&self, company_id: &CompanyId, now: i64) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        for (routine, anchor) in db.running_routines()? {
            // A zone this build does not know leaves the routine not due until it is changed. A
            // running routine left with no due time gets one here.
            let next = due_after(now)(&routine.schedule, &routine.time_zone, anchor);
            if next != routine.next_due_at
                && let Some(moved) = db.move_routine_due(&routine.id, routine.next_due_at, next)?
            {
                self.announce(company_id, &moved);
            }
        }
        Ok(())
    }

    /// The scheduler's part: each routine due at `now` is decided once. `held` is the update
    /// hold (or the trial after one): then nothing is made and the routine says so.
    pub(crate) fn run_routines(&self, now: i64, held: bool) {
        let companies = match self.inner.store.list_companies() {
            Ok(companies) => companies,
            Err(error) => {
                tracing::error!(%error, "could not list companies for routines");
                return;
            }
        };
        for company in companies {
            let result = self
                .inner
                .store
                .company(&company.id)
                .map_err(EngineError::from)
                .and_then(|db| self.run_company_routines(&company.id, &db, now, held));
            if let Err(error) = result {
                tracing::error!(company = %company.id, %error, "could not check routines");
            }
        }
    }

    fn run_company_routines(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        now: i64,
        held: bool,
    ) -> Result<()> {
        // A routine deleted or changed after this list was read is left alone: the store finds
        // it gone or changed and writes nothing, and the pass goes on to the next one.
        for (routine, anchor) in db.due_routines(now)? {
            let Some(due_at) = routine.next_due_at else {
                continue;
            };
            let zone = zone_of(&routine.time_zone).ok();
            let next = zone
                .as_ref()
                .map(|zone| next_due(&routine.schedule, zone, anchor, now));
            // Missed while the computer was off or asleep: not made up.
            if now - due_at > ROUTINE_LATE_MS {
                if let Some(moved) = db.move_routine_due(&routine.id, Some(due_at), next)? {
                    self.announce(company_id, &moved);
                }
                continue;
            }
            let block = if held {
                Some(UPDATING_WORDS.to_owned())
            } else if zone.is_none() {
                Some(format!(
                    "zerohead no longer knows the time zone \"{}\".",
                    routine.time_zone
                ))
            } else {
                match self.routine_block(company_id, db, &routine, now) {
                    Ok(block) => block,
                    Err(error) => {
                        tracing::error!(%error, routine = %routine.id, "could not check a routine's agent");
                        Some("zerohead could not check whether its agent can run.".to_owned())
                    }
                }
            };
            let fire = RoutineFire {
                due_at: Some(due_at),
                next_due_at: next,
                slot_at: due_at,
                agent_id: routine.agent_id.clone(),
                routine_title: routine.title.clone(),
                time_zone: routine.time_zone.clone(),
                block,
                title: match &zone {
                    Some(zone) => task_title(&routine.title, zone, due_at),
                    None => routine.title.clone(),
                },
                now,
            };
            match db.fire_routine(&routine.id, &fire)? {
                RoutineFired::Stale => {}
                RoutineFired::Created { routine, task } => {
                    if self
                        .withdraw_if_blocked(company_id, db, &routine, &task, now)
                        .is_none()
                    {
                        self.publish(company_id, Event::TaskCreated { task: *task });
                        self.announce(company_id, &routine);
                    }
                }
                RoutineFired::Skipped { routine, .. } | RoutineFired::Paused { routine } => {
                    self.announce(company_id, &routine);
                }
            }
        }
        Ok(())
    }

    /// Why the routine's agent cannot run now, from what only the engine knows, or `None`. An
    /// archived or deleted agent is the store's to decide (the routine pauses).
    fn routine_block(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        routine: &Routine,
        now: i64,
    ) -> Result<Option<String>> {
        let agent = match db.get_agent(&routine.agent_id) {
            Ok(agent) => agent,
            Err(StoreError::NotFound(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if agent.archived_at.is_some() || agent.deleted_at.is_some() {
            return Ok(None);
        }
        // The hold columns are written when a run is considered, so they can be stale here: work
        // them out now, as the scheduler does before a start (budgets, spend fault, usage window).
        let agent = self.apply_holds(company_id, db, &agent, now)?;
        let name = &agent.name;
        if agent.status == AgentStatus::Paused {
            return Ok(Some(format!("{name} is paused.")));
        }
        if self.fault_in(company_id, db)?.is_some() {
            return Ok(Some(
                "spend could not be recorded, so no run can start until it is acknowledged.".into(),
            ));
        }
        if agent.budget_blocked {
            return Ok(Some(match &agent.hold_reason {
                Some(reason) => format!("{name} is held: {reason}."),
                None => format!("{name} is held by a budget."),
            }));
        }
        if agent.usage_limited_until.is_some_and(|until| now < until) {
            return Ok(Some(format!("{name}'s tool is at its usage limit.")));
        }
        if let Some(words) = self.harness_block(agent.adapter)? {
            return Ok(Some(words));
        }
        if let Some(words) = self.openrouter_block(&agent)? {
            return Ok(Some(words));
        }
        Ok(None)
    }

    /// The checks only the engine can make (its tool connected, the OpenRouter key, a fault or
    /// usage window held in memory) were made before the store's transaction, and the owner can
    /// change them meanwhile. They are made again once the task is in: when the agent cannot run
    /// after all, or the check cannot be made, the task is cancelled and its wakeup dropped
    /// before any pass can claim it. Returns why, after announcing the task and the routine.
    fn withdraw_if_blocked(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        routine: &Routine,
        task: &Task,
        now: i64,
    ) -> Option<String> {
        let why = match self.routine_block(company_id, db, routine, now) {
            Ok(None) => return None,
            Ok(Some(why)) => why,
            Err(error) => {
                tracing::error!(%error, routine = %routine.id, "could not check a routine's agent");
                "zerohead could not check whether its agent can run.".to_owned()
            }
        };
        // The task is new to every client either way: it is announced once, as it now is.
        let task = match db.withdraw_routine_task(&routine.id, &task.id, &why, now) {
            Ok(task) => task,
            Err(error) => {
                tracing::error!(%error, task = %task.id, "could not withdraw a routine's task");
                task.clone()
            }
        };
        self.publish(company_id, Event::TaskCreated { task });
        if let Ok(routine) = db.get_routine(&routine.id) {
            self.announce(company_id, &routine);
        }
        Some(why)
    }

    fn announce(&self, company_id: &CompanyId, routine: &Routine) {
        self.publish(
            company_id,
            Event::RoutineUpdated {
                routine: Box::new(routine.clone()),
            },
        );
    }

    /// `routine.updated` for each routine archiving or deleting an agent paused.
    pub(crate) fn announce_routines(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        ids: &[RoutineId],
    ) {
        for id in ids {
            match db.get_routine(id) {
                Ok(routine) => self.announce(company_id, &routine),
                Err(error) => tracing::error!(%error, routine = %id, "could not read a routine"),
            }
        }
    }
}

/// The store's words start a sentence after "Skipped: "; alone they start with a capital.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::Weekday;

    fn ms(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn daily_times_are_read_in_the_routines_zone() {
        let zone = TimeZone::get("Asia/Kuala_Lumpur").unwrap();
        let daily = RoutineSchedule::Daily { at: "09:00".into() };
        // 2026-12-09 00:30 UTC is 08:30 in Kuala Lumpur: due at 09:00 there, 01:00 UTC.
        assert_eq!(
            next_due(&daily, &zone, 0, ms("2026-12-09T00:30:00Z")),
            ms("2026-12-09T01:00:00Z")
        );
        // Exactly at the due time, the next one is tomorrow's.
        assert_eq!(
            next_due(&daily, &zone, 0, ms("2026-12-09T01:00:00Z")),
            ms("2026-12-10T01:00:00Z")
        );
    }

    #[test]
    fn weekdays_skip_the_days_not_chosen() {
        let zone = TimeZone::get("UTC").unwrap();
        let weekdays = RoutineSchedule::Weekdays {
            days: vec![Weekday::Mon],
            at: "09:00".into(),
        };
        // 2026-12-09 is a Wednesday; the next Monday is the 14th.
        assert_eq!(
            next_due(&weekdays, &zone, 0, ms("2026-12-09T10:00:00Z")),
            ms("2026-12-14T09:00:00Z")
        );
    }

    #[test]
    fn every_hours_counts_from_its_anchor() {
        let zone = TimeZone::get("UTC").unwrap();
        let every = RoutineSchedule::EveryHours { hours: 4 };
        let anchor = ms("2026-12-09T14:37:00Z");
        assert_eq!(
            next_due(&every, &zone, anchor, anchor),
            anchor + 4 * HOUR_MS
        );
        assert_eq!(
            next_due(&every, &zone, anchor, anchor + 9 * HOUR_MS),
            anchor + 12 * HOUR_MS
        );
    }

    #[test]
    fn titles_carry_the_date_in_the_routines_zone() {
        let zone = TimeZone::get("Asia/Kuala_Lumpur").unwrap();
        // 23:30 UTC on the 9th is the 10th in Kuala Lumpur.
        assert_eq!(
            task_title("Inbox", &zone, ms("2026-12-09T23:30:00Z")),
            "Inbox — 10 Dec 2026"
        );
    }

    #[test]
    fn unknown_zones_are_refused_in_words() {
        let error = zone_of("Mars/Olympus").unwrap_err().to_string();
        assert!(error.contains("Mars/Olympus"), "{error}");
        assert!(zone_of("America/New_York").is_ok());
    }
}
