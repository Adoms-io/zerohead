//! Routines (`plan/20`): work an agent is given at set clock times. Every limit is decided here,
//! in one transaction with the task it makes and the routine's next due time: one open task per
//! routine, at most [`ROUTINE_MAX_PER_DAY`] tasks in 24 hours, at least [`ROUTINE_MIN_GAP_MS`]
//! between two, and nothing for an archived or deleted agent (the routine pauses). The engine
//! (`crates/engine/src/routines.rs`) works out the due times and the checks only it can make.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, AgentId, ROUTINE_MAX_PER_DAY, ROUTINE_MIN_GAP_MS, Routine, RoutineId, RoutineOutcome,
    RoutineSchedule, Task, TaskKind, TaskPriority, TaskStatus, Weekday, format_clock, parse_clock,
};

use super::CompanyDb;
use super::tasks::{get_task, insert_activity, insert_task_bundle};
use crate::db::get_id;
use crate::{Result, StoreError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub struct NewRoutine {
    pub title: String,
    pub instructions: String,
    pub agent_id: AgentId,
    pub schedule: RoutineSchedule,
    pub time_zone: String,
    pub paused: bool,
    /// When the schedule was saved: `every_hours` counts from here.
    pub anchor_at: i64,
    /// Unset when paused.
    pub next_due_at: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct RoutinePatch {
    pub title: Option<String>,
    pub instructions: Option<String>,
    pub agent_id: Option<AgentId>,
    pub schedule: Option<RoutineSchedule>,
    pub time_zone: Option<String>,
    pub anchor_at: Option<i64>,
    pub paused: Option<bool>,
    /// `Some(None)` clears it.
    pub next_due_at: Option<Option<i64>>,
}

/// One due time of a routine, or a press of Run now, as the engine hands it over.
#[derive(Debug, Clone)]
pub struct RoutineFire {
    /// The due time this is for: the routine must still be due at exactly this time, or nothing
    /// is written (another pass handled it, or the owner changed it). `None` for Run now.
    pub due_at: Option<i64>,
    /// The next due time, written whatever happens to this one. Ignored for Run now.
    pub next_due_at: Option<i64>,
    /// The time the limits count this task at: its due time, or now for Run now.
    pub slot_at: i64,
    /// Why the agent cannot run, from the checks only the engine can make.
    pub block: Option<String>,
    /// The task's title.
    pub title: String,
    pub now: i64,
}

/// What became of one due time.
#[derive(Debug, Clone)]
pub enum RoutineFired {
    /// It was no longer due at that time; nothing was written.
    Stale,
    Created {
        routine: Box<Routine>,
        task: Box<Task>,
    },
    Skipped {
        routine: Box<Routine>,
        why: String,
    },
    /// Its agent is archived or deleted: the routine was paused.
    Paused {
        routine: Box<Routine>,
    },
}

impl CompanyDb {
    pub fn create_routine(&self, new: NewRoutine, now: i64) -> Result<Routine> {
        let id = RoutineId::new();
        let parts = Parts::of(&new.schedule)?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO routines (id, title, instructions, agent_id, kind, at_minute, days,
                 every_hours, time_zone, anchor_at, paused, next_due_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                id.as_str(),
                new.title,
                new.instructions,
                new.agent_id.as_str(),
                parts.kind,
                parts.at_minute,
                parts.days,
                parts.every_hours,
                new.time_zone,
                new.anchor_at,
                new.paused,
                new.next_due_at,
                now,
            ],
        )?;
        insert_activity(
            &conn,
            &Actor::User,
            "routine.created",
            "routine",
            id.as_str(),
            json!({"title": new.title, "agent_id": new.agent_id}),
            now,
        )?;
        view(&conn, &id)
    }

    /// Routines, the first made first; only one agent's when `agent_id` is given.
    pub fn list_routines(&self, agent_id: Option<&AgentId>) -> Result<Vec<Routine>> {
        let conn = self.conn();
        let ids = ids(
            &conn,
            "SELECT id FROM routines WHERE ?1 IS NULL OR agent_id = ?1 ORDER BY created_at, id",
            agent_id.map(AgentId::as_str),
        )?;
        ids.iter().map(|id| view(&conn, id)).collect()
    }

    pub fn get_routine(&self, id: &RoutineId) -> Result<Routine> {
        view(&self.conn(), id)
    }

    /// Routines that are not paused and are due at or before `now`.
    pub fn due_routines(&self, now: i64) -> Result<Vec<Routine>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id FROM routines WHERE paused = 0 AND next_due_at <= ?1
             ORDER BY next_due_at, id",
        )?;
        let ids = statement
            .query_map([now], |row| get_id::<RoutineId>(row, "id"))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| view(&conn, id)).collect()
    }

    /// Routines that are not paused, for working out their due times again after a start.
    pub fn running_routines(&self) -> Result<Vec<Routine>> {
        let conn = self.conn();
        let ids = ids(
            &conn,
            "SELECT id FROM routines WHERE paused = 0 AND ?1 IS NULL ORDER BY id",
            None,
        )?;
        ids.iter().map(|id| view(&conn, id)).collect()
    }

    /// `every_hours` counts from this time.
    pub fn routine_anchor(&self, id: &RoutineId) -> Result<i64> {
        self.conn()
            .query_row(
                "SELECT anchor_at FROM routines WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("routine {id}")))
    }

    /// Moves the due time without recording anything: after a start, or a time that passed
    /// while the computer was off. Only while it is still `was`, so a change made meanwhile wins.
    pub fn move_routine_due(
        &self,
        id: &RoutineId,
        was: Option<i64>,
        next: Option<i64>,
    ) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE routines SET next_due_at = ?3
             WHERE id = ?1 AND paused = 0 AND next_due_at IS ?2",
            params![id.as_str(), was, next],
        )?;
        Ok(changed > 0)
    }

    /// Changes what the patch names. `action` is the activity it is recorded as.
    pub fn update_routine(
        &self,
        id: &RoutineId,
        patch: RoutinePatch,
        action: &str,
        now: i64,
    ) -> Result<Routine> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = view(&tx, id)?;
        let schedule = patch.schedule.unwrap_or(before.schedule);
        let parts = Parts::of(&schedule)?;
        let paused = patch.paused.unwrap_or(before.paused);
        let next_due_at = patch.next_due_at.unwrap_or(before.next_due_at);
        tx.execute(
            "UPDATE routines SET title = ?2, instructions = ?3, agent_id = ?4, kind = ?5,
                 at_minute = ?6, days = ?7, every_hours = ?8, time_zone = ?9,
                 anchor_at = COALESCE(?10, anchor_at), paused = ?11, next_due_at = ?12,
                 updated_at = ?13
             WHERE id = ?1",
            params![
                id.as_str(),
                patch.title.unwrap_or(before.title),
                patch.instructions.unwrap_or(before.instructions),
                patch.agent_id.unwrap_or(before.agent_id).as_str(),
                parts.kind,
                parts.at_minute,
                parts.days,
                parts.every_hours,
                patch.time_zone.unwrap_or(before.time_zone),
                patch.anchor_at,
                paused,
                next_due_at,
                now,
            ],
        )?;
        insert_activity(
            &tx,
            &Actor::User,
            action,
            "routine",
            id.as_str(),
            json!({"paused": paused}),
            now,
        )?;
        let routine = view(&tx, id)?;
        tx.commit()?;
        Ok(routine)
    }

    /// Deletes the routine. Its tasks stay; they no longer name it.
    pub fn delete_routine(&self, id: &RoutineId, now: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute("DELETE FROM routines WHERE id = ?1", [id.as_str()])?;
        if removed == 0 {
            return Err(StoreError::NotFound(format!("routine {id}")));
        }
        insert_activity(
            &tx,
            &Actor::User,
            "routine.deleted",
            "routine",
            id.as_str(),
            json!({}),
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Handles one due time of a routine once, in one transaction: the next due time is written
    /// whatever happens, so each due time is decided once and no pass decides it again.
    pub fn fire_routine(&self, id: &RoutineId, fire: &RoutineFire) -> Result<RoutineFired> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = stored(&tx, id)?;
        if row.paused || fire.due_at.is_none() || row.next_due_at != fire.due_at {
            return Ok(RoutineFired::Stale);
        }
        tx.execute(
            "UPDATE routines SET next_due_at = ?2 WHERE id = ?1",
            params![id.as_str(), fire.next_due_at],
        )?;
        let fired = match decide(&tx, &row, fire)? {
            Decision::Pause(why) => {
                pause(&tx, id, &why, fire.now)?;
                RoutineFired::Paused {
                    routine: Box::new(view(&tx, id)?),
                }
            }
            Decision::Skip(why) => {
                note(
                    &tx,
                    id,
                    RoutineOutcome::Skipped,
                    &format!("Skipped: {why}"),
                    fire.now,
                )?;
                insert_activity(
                    &tx,
                    &Actor::System,
                    "routine.skipped",
                    "routine",
                    id.as_str(),
                    json!({"why": why, "due_at": fire.due_at}),
                    fire.now,
                )?;
                RoutineFired::Skipped {
                    routine: Box::new(view(&tx, id)?),
                    why,
                }
            }
            Decision::Create => {
                let task = create_task(&tx, &row, fire, &Actor::System)?;
                RoutineFired::Created {
                    routine: Box::new(view(&tx, id)?),
                    task: Box::new(task),
                }
            }
        };
        tx.commit()?;
        Ok(fired)
    }

    /// Run now: makes the routine's task at once under the same rules, or refuses with why and
    /// writes nothing. Its due time does not move.
    pub fn run_routine_now(&self, id: &RoutineId, fire: &RoutineFire) -> Result<(Routine, Task)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = stored(&tx, id)?;
        match decide(&tx, &row, fire)? {
            Decision::Pause(why) | Decision::Skip(why) => Err(StoreError::Conflict(why)),
            Decision::Create => {
                let task = create_task(&tx, &row, fire, &Actor::User)?;
                let routine = view(&tx, id)?;
                tx.commit()?;
                Ok((routine, task))
            }
        }
    }
}

/// Pauses every routine of an agent that is being archived or deleted, inside that
/// transaction. Returns the routines it paused.
pub(super) fn pause_agent_routines(
    tx: &Transaction<'_>,
    agent_id: &AgentId,
    why: &str,
    now: i64,
) -> Result<Vec<RoutineId>> {
    let ids = ids(
        tx,
        "SELECT id FROM routines WHERE agent_id = ?1 AND paused = 0 ORDER BY id",
        Some(agent_id.as_str()),
    )?;
    for id in &ids {
        pause(tx, id, why, now)?;
    }
    Ok(ids)
}

enum Decision {
    Pause(String),
    Skip(String),
    Create,
}

fn decide(tx: &Transaction<'_>, row: &StoredRow, fire: &RoutineFire) -> Result<Decision> {
    let agent: Option<(String, Option<i64>, Option<i64>)> = tx
        .query_row(
            "SELECT name, archived_at, deleted_at FROM agents WHERE id = ?1",
            [row.agent_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match agent {
        None | Some((_, _, Some(_))) => {
            return Ok(Decision::Pause("its agent was deleted.".into()));
        }
        Some((name, Some(_), None)) => {
            return Ok(Decision::Pause(format!("{name} was archived.")));
        }
        Some(_) => {}
    }
    if let Some(why) = &fire.block {
        return Ok(Decision::Skip(why.clone()));
    }
    if open_task(tx, &row.id)?.is_some() {
        return Ok(Decision::Skip("the last one is still open.".into()));
    }
    let (in_day, last): (u32, Option<i64>) = tx.query_row(
        "SELECT COUNT(*) FILTER (WHERE routine_slot_at > ?2), MAX(routine_slot_at)
         FROM tasks WHERE routine_id = ?1",
        params![row.id.as_str(), fire.slot_at - DAY_MS],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if in_day >= ROUTINE_MAX_PER_DAY {
        return Ok(Decision::Skip(format!(
            "it made {ROUTINE_MAX_PER_DAY} tasks in the last day."
        )));
    }
    if last.is_some_and(|last| fire.slot_at - last < ROUTINE_MIN_GAP_MS) {
        return Ok(Decision::Skip(
            "the last one was made less than an hour before.".into(),
        ));
    }
    Ok(Decision::Create)
}

fn create_task(
    tx: &Transaction<'_>,
    row: &StoredRow,
    fire: &RoutineFire,
    actor: &Actor,
) -> Result<Task> {
    // `created_by` is zerohead, so the assignment wakeup is made (the owner's press is in the
    // activity log below): that wakeup is the only way a routine leads to a run.
    let task_id = insert_task_bundle(
        tx,
        &super::NewTask {
            title: fire.title.clone(),
            description: row.instructions.clone(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(row.agent_id.clone()),
            parent_task_id: None,
            created_by: Actor::System,
            blocked_by: Vec::new(),
        },
        None,
        fire.now,
    )?;
    tx.execute(
        "UPDATE tasks SET routine_id = ?2, routine_slot_at = ?3 WHERE id = ?1",
        params![task_id.as_str(), row.id.as_str(), fire.slot_at],
    )?;
    let task = get_task(tx, &task_id)?;
    note(
        tx,
        &row.id,
        RoutineOutcome::Created,
        &format!("Made task #{}.", task.number),
        fire.now,
    )?;
    insert_activity(
        tx,
        actor,
        "routine.task_created",
        "routine",
        row.id.as_str(),
        json!({"task_id": task.id, "due_at": fire.due_at}),
        fire.now,
    )?;
    Ok(task)
}

fn note(
    conn: &Connection,
    id: &RoutineId,
    outcome: RoutineOutcome,
    words: &str,
    now: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE routines SET last_outcome = ?2, last_note = ?3, last_at = ?4 WHERE id = ?1",
        params![id.as_str(), zerohead_core::enum_str(&outcome), words, now],
    )?;
    Ok(())
}

fn pause(conn: &Connection, id: &RoutineId, why: &str, now: i64) -> Result<()> {
    conn.execute(
        "UPDATE routines SET paused = 1, next_due_at = NULL, updated_at = ?2 WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    note(
        conn,
        id,
        RoutineOutcome::Paused,
        &format!("Paused: {why}"),
        now,
    )?;
    insert_activity(
        conn,
        &Actor::System,
        "routine.paused",
        "routine",
        id.as_str(),
        json!({"why": why}),
        now,
    )?;
    Ok(())
}

fn ids(conn: &Connection, sql: &str, param: Option<&str>) -> Result<Vec<RoutineId>> {
    let mut statement = conn.prepare(sql)?;
    let ids = statement
        .query_map([param], |row| get_id::<RoutineId>(row, "id"))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

fn open_task(conn: &Connection, id: &RoutineId) -> Result<Option<zerohead_core::TaskId>> {
    Ok(conn
        .query_row(
            "SELECT id FROM tasks WHERE routine_id = ?1 AND status NOT IN ('done', 'cancelled')
             ORDER BY number DESC LIMIT 1",
            [id.as_str()],
            |row| get_id(row, "id"),
        )
        .optional()?)
}

/// A schedule as its columns.
struct Parts {
    kind: &'static str,
    at_minute: Option<u32>,
    days: Option<u32>,
    every_hours: Option<u32>,
}

impl Parts {
    fn of(schedule: &RoutineSchedule) -> Result<Parts> {
        let clock = |at: &str| {
            parse_clock(at).ok_or_else(|| StoreError::Conflict(format!("{at} is not a time.")))
        };
        Ok(match schedule {
            RoutineSchedule::Daily { at } => Parts {
                kind: "daily",
                at_minute: Some(clock(at)?),
                days: None,
                every_hours: None,
            },
            RoutineSchedule::Weekdays { days, at } => Parts {
                kind: "weekdays",
                at_minute: Some(clock(at)?),
                days: Some(days.iter().fold(0, |mask, day| mask | 1 << day.index())),
                every_hours: None,
            },
            RoutineSchedule::EveryHours { hours } => Parts {
                kind: "every_hours",
                at_minute: None,
                days: None,
                every_hours: Some(*hours),
            },
        })
    }
}

fn schedule_from_row(row: &Row<'_>) -> rusqlite::Result<RoutineSchedule> {
    let kind: String = row.get("kind")?;
    let at = || -> rusqlite::Result<String> {
        Ok(format_clock(
            row.get::<_, Option<u32>>("at_minute")?.unwrap_or(0),
        ))
    };
    Ok(match kind.as_str() {
        "daily" => RoutineSchedule::Daily { at: at()? },
        "weekdays" => {
            let mask: u32 = row.get::<_, Option<u32>>("days")?.unwrap_or(0);
            RoutineSchedule::Weekdays {
                days: Weekday::ALL
                    .into_iter()
                    .filter(|day| mask & (1 << day.index()) != 0)
                    .collect(),
                at: at()?,
            }
        }
        "every_hours" => RoutineSchedule::EveryHours {
            hours: row.get::<_, Option<u32>>("every_hours")?.unwrap_or(24),
        },
        other => return Err(crate::db::bad_value("kind", other)),
    })
}

/// What the limits read of a routine's row.
struct StoredRow {
    id: RoutineId,
    agent_id: AgentId,
    instructions: String,
    paused: bool,
    next_due_at: Option<i64>,
}

fn stored(conn: &Connection, id: &RoutineId) -> Result<StoredRow> {
    conn.query_row(
        "SELECT id, agent_id, instructions, paused, next_due_at FROM routines WHERE id = ?1",
        [id.as_str()],
        |row| {
            Ok(StoredRow {
                id: get_id(row, "id")?,
                agent_id: get_id(row, "agent_id")?,
                instructions: row.get("instructions")?,
                paused: row.get("paused")?,
                next_due_at: row.get("next_due_at")?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("routine {id}")))
}

fn view(conn: &Connection, id: &RoutineId) -> Result<Routine> {
    let open_task_id = open_task(conn, id)?;
    conn.query_row(
        "SELECT * FROM routines WHERE id = ?1",
        [id.as_str()],
        |row| {
            let last_outcome = match row.get::<_, Option<String>>("last_outcome")? {
                Some(text) => Some(
                    zerohead_core::parse_enum(&text)
                        .ok_or_else(|| crate::db::bad_value("last_outcome", &text))?,
                ),
                None => None,
            };
            Ok(Routine {
                id: get_id(row, "id")?,
                title: row.get("title")?,
                instructions: row.get("instructions")?,
                agent_id: get_id(row, "agent_id")?,
                schedule: schedule_from_row(row)?,
                time_zone: row.get("time_zone")?,
                paused: row.get("paused")?,
                next_due_at: row.get("next_due_at")?,
                last_outcome,
                last_note: row.get("last_note")?,
                last_at: row.get("last_at")?,
                open_task_id: open_task_id.clone(),
                created_at: row.get("created_at")?,
                updated_at: row.get("updated_at")?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("routine {id}")))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{company_db, new_agent};
    use super::*;
    use crate::TaskFilter;

    #[test]
    fn a_due_time_is_decided_once_and_a_stale_one_writes_nothing() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = db
            .create_routine(
                NewRoutine {
                    title: "Check".into(),
                    instructions: String::new(),
                    agent_id: ada.id.clone(),
                    schedule: RoutineSchedule::Daily { at: "09:00".into() },
                    time_zone: "UTC".into(),
                    paused: false,
                    anchor_at: 0,
                    next_due_at: Some(1_000),
                },
                0,
            )
            .unwrap();
        let fire = |due_at: i64| RoutineFire {
            due_at: Some(due_at),
            next_due_at: Some(2_000),
            slot_at: due_at,
            block: None,
            title: "Check — today".into(),
            now: 1_000,
        };
        // Another pass handled 1 000 already, or the owner moved it: nothing is written.
        assert!(matches!(
            db.fire_routine(&routine.id, &fire(999)).unwrap(),
            RoutineFired::Stale
        ));
        assert_eq!(
            db.get_routine(&routine.id).unwrap().next_due_at,
            Some(1_000)
        );
        assert!(matches!(
            db.fire_routine(&routine.id, &fire(1_000)).unwrap(),
            RoutineFired::Created { .. }
        ));
        assert!(matches!(
            db.fire_routine(&routine.id, &fire(1_000)).unwrap(),
            RoutineFired::Stale
        ));
        let made = db
            .list_tasks(&TaskFilter {
                routine_id: Some(routine.id.clone()),
                ..TaskFilter::default()
            })
            .unwrap();
        assert_eq!(made.len(), 1);
        // Deleting the routine keeps its tasks; they no longer name it.
        db.delete_routine(&routine.id, 3_000).unwrap();
        assert_eq!(db.get_task(&made[0].id).unwrap().title, "Check — today");
        assert!(
            db.list_tasks(&TaskFilter {
                routine_id: Some(routine.id.clone()),
                ..TaskFilter::default()
            })
            .unwrap()
            .is_empty()
        );
    }
}
