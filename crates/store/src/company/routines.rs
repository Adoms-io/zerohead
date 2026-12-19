//! Routines (`plan/20`): work an agent is given at set clock times. Every limit is decided here,
//! in one transaction with the task it makes and the routine's next due time: one open task per
//! routine, at most [`ROUTINE_MAX_PER_DAY`] tasks in 24 hours, at least [`ROUTINE_MIN_GAP_MS`]
//! between two, and nothing for an archived or deleted agent (the routine pauses). The engine
//! (`crates/engine/src/routines.rs`) works out the due times and the checks only it can make.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, AgentId, AgentStatus, ROUTINE_MAX_PER_DAY, ROUTINE_MIN_GAP_MS, Routine, RoutineId,
    RoutineNotify, RoutineOutcome, RoutineSchedule, Task, TaskId, TaskKind, TaskPriority,
    TaskStatus, Weekday, enum_str, format_clock, parse_clock,
};

use super::CompanyDb;
use super::TaskPatch;
use super::tasks::{
    emit_closure_wakeups, get_task, insert_activity, insert_task_bundle, update_task_inner,
};
use crate::db::get_id;
use crate::{Result, StoreError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MINUTE_MS: i64 = 60 * 1000;

/// The engine's rule for a routine's next due time after now: from its schedule, its time zone's
/// name and its anchor, or `None` when the zone is not known. The store calls it inside its
/// transaction, on the row as read there, so a change made meanwhile is never undone.
pub type NextDue<'a> = &'a dyn Fn(&RoutineSchedule, &str, i64) -> Option<i64>;

#[derive(Debug, Clone)]
pub struct NewRoutine {
    pub title: String,
    pub instructions: String,
    pub agent_id: AgentId,
    pub schedule: RoutineSchedule,
    pub time_zone: String,
    pub paused: bool,
    pub notify: RoutineNotify,
    /// When the schedule was saved: `every_hours` counts from here.
    pub anchor_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct RoutinePatch {
    pub title: Option<String>,
    pub instructions: Option<String>,
    pub agent_id: Option<AgentId>,
    pub schedule: Option<RoutineSchedule>,
    pub time_zone: Option<String>,
    pub paused: Option<bool>,
    pub notify: Option<RoutineNotify>,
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
    /// What `block` and `title` were worked out for. When the stored routine no longer has
    /// them (the owner changed it meanwhile), nothing is decided on them.
    pub agent_id: AgentId,
    pub routine_title: String,
    pub time_zone: String,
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
    /// Creates it in one transaction with the check of its agent, its due time worked out there.
    pub fn create_routine(
        &self,
        new: NewRoutine,
        now: i64,
        next_due: NextDue<'_>,
    ) -> Result<Routine> {
        self.create_routine_by(&Actor::User, new, now, next_due)
    }

    /// Like [`Self::create_routine`], recording `actor` in the activity log.
    pub fn create_routine_by(
        &self,
        actor: &Actor,
        new: NewRoutine,
        now: i64,
        next_due: NextDue<'_>,
    ) -> Result<Routine> {
        let id = RoutineId::new();
        let parts = Parts::of(&new.schedule)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        working_agent(&tx, &new.agent_id)?;
        let next_due_at = if new.paused {
            None
        } else {
            next_due(&new.schedule, &new.time_zone, new.anchor_at)
        };
        tx.execute(
            "INSERT INTO routines (id, title, instructions, agent_id, kind, at_minute, days,
                 every_hours, time_zone, anchor_at, paused, notify, next_due_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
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
                enum_str(&new.notify),
                next_due_at,
                now,
            ],
        )?;
        insert_activity(
            &tx,
            actor,
            "routine.created",
            "routine",
            id.as_str(),
            json!({"title": new.title, "agent_id": new.agent_id}),
            now,
        )?;
        let routine = view(&tx, &id)?;
        tx.commit()?;
        Ok(routine)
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

    /// Routines that are not paused and are due at or before `now`, each with its anchor.
    pub fn due_routines(&self, now: i64) -> Result<Vec<(Routine, i64)>> {
        with_anchors(
            &self.conn(),
            "SELECT id, anchor_at FROM routines WHERE paused = 0 AND next_due_at <= ?1
             ORDER BY next_due_at, id",
            now,
        )
    }

    /// Routines that are not paused, each with its anchor, for working out their due times
    /// again after a start.
    pub fn running_routines(&self) -> Result<Vec<(Routine, i64)>> {
        with_anchors(
            &self.conn(),
            "SELECT id, anchor_at FROM routines WHERE paused = 0 AND ?1 IS NOT NULL ORDER BY id",
            0,
        )
    }

    /// Moves the due time without recording anything: after a start, or a time that passed
    /// while the computer was off. Only while it is still `was`, so a change made meanwhile wins.
    /// Returns the routine when it moved.
    pub fn move_routine_due(
        &self,
        id: &RoutineId,
        was: Option<i64>,
        next: Option<i64>,
    ) -> Result<Option<Routine>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE routines SET next_due_at = ?3
             WHERE id = ?1 AND paused = 0 AND next_due_at IS ?2",
            params![id.as_str(), was, next],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let routine = view(&tx, id)?;
        tx.commit()?;
        Ok(Some(routine))
    }

    /// Changes what the patch names, in one transaction that reads the routine, checks its agent
    /// and works out its next due time from the row as read there. A paused routine has no due
    /// time and a running one always has one (unless its zone is unknown). A new schedule or zone
    /// counts from now; a routine resumed is due next after now, never at a time that passed.
    /// `action` is the activity it is recorded as.
    pub fn update_routine(
        &self,
        id: &RoutineId,
        patch: RoutinePatch,
        action: &str,
        now: i64,
        next_due: NextDue<'_>,
    ) -> Result<Routine> {
        self.update_routine_by(&Actor::User, id, patch, action, now, next_due)
    }

    /// Like [`Self::update_routine`], recording `actor` in the activity log.
    pub fn update_routine_by(
        &self,
        actor: &Actor,
        id: &RoutineId,
        patch: RoutinePatch,
        action: &str,
        now: i64,
        next_due: NextDue<'_>,
    ) -> Result<Routine> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = view(&tx, id)?;
        let row = stored(&tx, id)?;
        let agent_id = patch.agent_id.unwrap_or_else(|| before.agent_id.clone());
        let paused = patch.paused.unwrap_or(before.paused);
        if agent_id != before.agent_id || (before.paused && !paused) {
            working_agent(&tx, &agent_id)?;
        }
        let schedule = patch.schedule.unwrap_or_else(|| before.schedule.clone());
        let time_zone = patch.time_zone.unwrap_or_else(|| before.time_zone.clone());
        let parts = Parts::of(&schedule)?;
        let retimed = schedule != before.schedule || time_zone != before.time_zone;
        let anchor_at = if retimed {
            now - now.rem_euclid(MINUTE_MS)
        } else {
            row.anchor_at
        };
        let next_due_at = if paused {
            None
        } else if retimed || before.paused || before.next_due_at.is_none() {
            next_due(&schedule, &time_zone, anchor_at)
        } else {
            before.next_due_at
        };
        let notify = patch.notify.unwrap_or(before.notify);
        tx.execute(
            "UPDATE routines SET title = ?2, instructions = ?3, agent_id = ?4, kind = ?5,
                 at_minute = ?6, days = ?7, every_hours = ?8, time_zone = ?9,
                 anchor_at = ?10, paused = ?11, notify = ?12, next_due_at = ?13, updated_at = ?14
             WHERE id = ?1",
            params![
                id.as_str(),
                patch.title.unwrap_or(before.title),
                patch.instructions.unwrap_or(before.instructions),
                agent_id.as_str(),
                parts.kind,
                parts.at_minute,
                parts.days,
                parts.every_hours,
                time_zone,
                anchor_at,
                paused,
                enum_str(&notify),
                next_due_at,
                now,
            ],
        )?;
        if !paused {
            super::inbox::close_routine_paused_inbox(&tx, id, now)?;
        }
        insert_activity(
            &tx,
            actor,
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
        self.delete_routine_by(&Actor::User, id, now)
    }

    /// Like [`Self::delete_routine`], recording `actor` in the activity log.
    pub fn delete_routine_by(&self, actor: &Actor, id: &RoutineId, now: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute("DELETE FROM routines WHERE id = ?1", [id.as_str()])?;
        if removed == 0 {
            return Err(StoreError::NotFound(format!("routine {id}")));
        }
        super::inbox::close_routine_paused_inbox(&tx, id, now)?;
        insert_activity(
            &tx,
            actor,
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
        // Deleted since the engine read it: nothing to decide.
        let row = match stored(&tx, id) {
            Ok(row) => row,
            Err(StoreError::NotFound(_)) => return Ok(RoutineFired::Stale),
            Err(error) => return Err(error),
        };
        // Changed since the engine read it (another pass, or the owner): the next pass decides
        // again on what is stored then.
        if row.paused || fire.due_at.is_none() || row.next_due_at != fire.due_at || !row.fits(fire)
        {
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
        self.run_routine_now_by(&Actor::User, id, fire)
    }

    /// Like [`Self::run_routine_now`], recording `actor` on the `routine.task_created` activity.
    pub fn run_routine_now_by(
        &self,
        actor: &Actor,
        id: &RoutineId,
        fire: &RoutineFire,
    ) -> Result<(Routine, Task)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = stored(&tx, id)?;
        if !row.fits(fire) {
            return Err(StoreError::Conflict(
                "the routine changed while it was being run. Try again.".into(),
            ));
        }
        match decide(&tx, &row, fire)? {
            Decision::Pause(why) | Decision::Skip(why) => Err(StoreError::Conflict(why)),
            Decision::Create => {
                let task = create_task(&tx, &row, fire, actor)?;
                let routine = view(&tx, id)?;
                tx.commit()?;
                Ok((routine, task))
            }
        }
    }

    /// Takes back a task a routine just made, when a check the engine makes again after the
    /// commit says its agent cannot run after all (its tool was disconnected meanwhile): the
    /// task is cancelled and its wakeup dropped, in one transaction, so no run comes of it.
    pub fn withdraw_routine_task(
        &self,
        id: &RoutineId,
        task_id: &TaskId,
        why: &str,
        now: i64,
    ) -> Result<Task> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (before, task) = update_task_inner(
            &tx,
            task_id,
            TaskPatch {
                status: Some(TaskStatus::Cancelled),
                ..TaskPatch::default()
            },
        )?;
        emit_closure_wakeups(&tx, &before, &task, &Actor::System, now)?;
        tx.execute(
            "UPDATE wakeups SET status = 'done', updated_at = ?2
             WHERE task_id = ?1 AND status = 'pending'",
            params![task_id.as_str(), now],
        )?;
        note(
            &tx,
            id,
            RoutineOutcome::Skipped,
            &format!("Skipped: {why}"),
            now,
        )?;
        insert_activity(
            &tx,
            &Actor::System,
            "routine.skipped",
            "routine",
            id.as_str(),
            json!({"why": why, "withdrawn_task_id": task_id}),
            now,
        )?;
        tx.commit()?;
        Ok(task)
    }
}

/// The agent a routine is given to must exist and not be archived.
fn working_agent(conn: &Connection, id: &AgentId) -> Result<()> {
    let agent: Option<(String, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT name, archived_at, deleted_at FROM agents WHERE id = ?1",
            [id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match agent {
        None | Some((_, _, Some(_))) => Err(StoreError::NotFound(format!("agent {id}"))),
        Some((name, Some(_), None)) => Err(StoreError::Conflict(format!(
            "{name} is archived. Restore it first."
        ))),
        Some(_) => Ok(()),
    }
}

fn with_anchors(conn: &Connection, sql: &str, param: i64) -> Result<Vec<(Routine, i64)>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement
        .query_map([param], |row| {
            Ok((
                get_id::<RoutineId>(row, "id")?,
                row.get::<_, i64>("anchor_at")?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(id, anchor)| Ok((view(conn, &id)?, anchor)))
        .collect()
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

/// What `decide` reads of the routine's agent.
struct AgentNow {
    name: String,
    archived: bool,
    deleted: bool,
    status: String,
    budget_blocked: bool,
    hold_reason: Option<String>,
    usage_limited_until: Option<i64>,
}

enum Decision {
    Pause(String),
    Skip(String),
    Create,
}

fn decide(tx: &Transaction<'_>, row: &StoredRow, fire: &RoutineFire) -> Result<Decision> {
    let Some(agent) = tx
        .query_row(
            "SELECT name, archived_at, deleted_at, status, budget_blocked, hold_reason,
                 usage_limited_until
             FROM agents WHERE id = ?1",
            [row.agent_id.as_str()],
            |r| {
                Ok(AgentNow {
                    name: r.get(0)?,
                    archived: r.get::<_, Option<i64>>(1)?.is_some(),
                    deleted: r.get::<_, Option<i64>>(2)?.is_some(),
                    status: r.get(3)?,
                    budget_blocked: r.get(4)?,
                    hold_reason: r.get(5)?,
                    usage_limited_until: r.get(6)?,
                })
            },
        )
        .optional()?
    else {
        return Ok(Decision::Pause("its agent was deleted.".into()));
    };
    let name = &agent.name;
    if agent.deleted {
        return Ok(Decision::Pause("its agent was deleted.".into()));
    }
    if agent.archived {
        return Ok(Decision::Pause(format!("{name} was archived.")));
    }
    if let Some(why) = &fire.block {
        return Ok(Decision::Skip(why.clone()));
    }
    // The engine's checks were made before this transaction; what changed since in this
    // database (the agent paused, a hold written) is read again here.
    if agent.status == enum_str(&AgentStatus::Paused) {
        return Ok(Decision::Skip(format!("{name} is paused.")));
    }
    let fault: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM spend_fault WHERE id = 1)",
        [],
        |r| r.get(0),
    )?;
    if fault {
        return Ok(Decision::Skip(
            "spend could not be recorded, so no run can start until it is acknowledged.".into(),
        ));
    }
    if agent.budget_blocked {
        return Ok(Decision::Skip(match &agent.hold_reason {
            Some(reason) => format!("{name} is held: {reason}."),
            None => format!("{name} is held by a budget."),
        }));
    }
    if agent
        .usage_limited_until
        .is_some_and(|until| fire.now < until)
    {
        return Ok(Decision::Skip(format!(
            "{name}'s tool is at its usage limit."
        )));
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
            inherit_default_project: true,
            assignee_agent_id: Some(row.agent_id.clone()),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: Actor::System,
            blocked_by: Vec::new(),
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            invoked_skill_path: None,
            invocation: None,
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
        params![id.as_str(), enum_str(&outcome), words, now],
    )?;
    Ok(())
}

fn pause(tx: &Transaction<'_>, id: &RoutineId, why: &str, now: i64) -> Result<()> {
    let info: Option<(String, AgentId)> = tx
        .query_row(
            "SELECT title, agent_id FROM routines WHERE id = ?1",
            [id.as_str()],
            |row| Ok((row.get(0)?, get_id(row, "agent_id")?)),
        )
        .optional()?;
    tx.execute(
        "UPDATE routines SET paused = 1, next_due_at = NULL, updated_at = ?2 WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    let words = format!("Paused: {why}");
    note(tx, id, RoutineOutcome::Paused, &words, now)?;
    insert_activity(
        tx,
        &Actor::System,
        "routine.paused",
        "routine",
        id.as_str(),
        json!({"why": why}),
        now,
    )?;
    if let Some((title, agent_id)) = info {
        super::inbox::record_routine_paused_inbox(tx, id, &title, &agent_id, &words, now)?;
    }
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
    title: String,
    instructions: String,
    time_zone: String,
    anchor_at: i64,
    paused: bool,
    next_due_at: Option<i64>,
}

impl StoredRow {
    /// Whether the engine worked `fire` out for the routine as it is stored now.
    fn fits(&self, fire: &RoutineFire) -> bool {
        self.agent_id == fire.agent_id
            && self.title == fire.routine_title
            && self.time_zone == fire.time_zone
    }
}

fn stored(conn: &Connection, id: &RoutineId) -> Result<StoredRow> {
    conn.query_row(
        "SELECT id, agent_id, title, instructions, time_zone, anchor_at, paused, next_due_at
         FROM routines WHERE id = ?1",
        [id.as_str()],
        |row| {
            Ok(StoredRow {
                id: get_id(row, "id")?,
                agent_id: get_id(row, "agent_id")?,
                title: row.get("title")?,
                instructions: row.get("instructions")?,
                time_zone: row.get("time_zone")?,
                anchor_at: row.get("anchor_at")?,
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
                notify: {
                    let text: String = row.get("notify")?;
                    zerohead_core::parse_enum(&text)
                        .ok_or_else(|| crate::db::bad_value("notify", &text))?
                },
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

    /// Due one hour after its anchor; `None` for a zone named "Nowhere".
    fn hour_on(_: &RoutineSchedule, zone: &str, anchor: i64) -> Option<i64> {
        (zone != "Nowhere").then_some(anchor + 3_600_000)
    }

    fn routine_for(db: &CompanyDb, agent_id: &AgentId, paused: bool) -> Routine {
        db.create_routine(
            NewRoutine {
                title: "Check".into(),
                instructions: String::new(),
                agent_id: agent_id.clone(),
                schedule: RoutineSchedule::Daily { at: "09:00".into() },
                time_zone: "UTC".into(),
                paused,
                notify: RoutineNotify::EachTime,
                anchor_at: 0,
            },
            0,
            &hour_on,
        )
        .unwrap()
    }

    /// What the engine hands over for the routine as it read it.
    fn fire_for(routine: &Routine, due_at: Option<i64>, now: i64) -> RoutineFire {
        RoutineFire {
            due_at,
            next_due_at: Some(due_at.unwrap_or(now) + 86_400_000),
            slot_at: due_at.unwrap_or(now),
            agent_id: routine.agent_id.clone(),
            routine_title: routine.title.clone(),
            time_zone: routine.time_zone.clone(),
            block: None,
            title: "Check — today".into(),
            now,
        }
    }

    fn made(db: &CompanyDb, routine: &Routine) -> Vec<Task> {
        db.list_tasks(&TaskFilter {
            routine_id: Some(routine.id.clone()),
            ..TaskFilter::default()
        })
        .unwrap()
    }

    fn patch() -> RoutinePatch {
        RoutinePatch::default()
    }

    #[test]
    fn a_due_time_is_decided_once_and_a_stale_one_writes_nothing() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        assert_eq!(routine.next_due_at, Some(3_600_000));
        let due = Some(3_600_000);
        // Another pass handled it already, or the owner moved it: nothing is written.
        assert!(matches!(
            db.fire_routine(&routine.id, &fire_for(&routine, Some(999), 3_600_000))
                .unwrap(),
            RoutineFired::Stale
        ));
        assert_eq!(db.get_routine(&routine.id).unwrap().next_due_at, due);
        assert!(matches!(
            db.fire_routine(&routine.id, &fire_for(&routine, due, 3_600_000))
                .unwrap(),
            RoutineFired::Created { .. }
        ));
        assert!(matches!(
            db.fire_routine(&routine.id, &fire_for(&routine, due, 3_600_000))
                .unwrap(),
            RoutineFired::Stale
        ));
        let tasks = made(&db, &routine);
        assert_eq!(tasks.len(), 1);
        // Deleting the routine keeps its tasks; they no longer name it.
        db.delete_routine(&routine.id, 4_000_000).unwrap();
        assert_eq!(db.get_task(&tasks[0].id).unwrap().title, "Check — today");
        assert!(made(&db, &routine).is_empty());
    }

    #[test]
    fn a_due_time_worked_out_for_another_agent_decides_nothing() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        // The engine checked Ada; the owner gives the routine to Bo before the store decides.
        let fire = fire_for(&routine, routine.next_due_at, 3_600_000);
        db.update_routine(
            &routine.id,
            RoutinePatch {
                agent_id: Some(bo.id.clone()),
                ..patch()
            },
            "routine.updated",
            1_000,
            &hour_on,
        )
        .unwrap();
        assert!(matches!(
            db.fire_routine(&routine.id, &fire).unwrap(),
            RoutineFired::Stale
        ));
        assert!(made(&db, &routine).is_empty());
        // Nothing moved: the next pass decides for Bo.
        assert_eq!(
            db.get_routine(&routine.id).unwrap().next_due_at,
            routine.next_due_at
        );
        // Run now worked out for Ada is refused the same way.
        let error = db.run_routine_now(&routine.id, &fire).unwrap_err();
        assert!(matches!(error, StoreError::Conflict(_)), "{error}");
        assert!(made(&db, &routine).is_empty());
    }

    #[test]
    fn an_agent_paused_or_held_after_the_engines_checks_gets_nothing() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        let now = 3_600_000;
        let skipped = |fire: &RoutineFire| match db.fire_routine(&routine.id, fire).unwrap() {
            RoutineFired::Skipped { why, .. } => why,
            other => panic!("not skipped: {other:?}"),
        };

        // The engine found Ada able to run; she is paused before the store decides.
        db.set_agent_status(&ada.id, AgentStatus::Paused).unwrap();
        let fire = fire_for(&db.get_routine(&routine.id).unwrap(), Some(now), now);
        assert_eq!(skipped(&fire), "Ada is paused.");
        let error = db.run_routine_now(&routine.id, &fire_for(&routine, None, now));
        assert!(matches!(error, Err(StoreError::Conflict(_))));
        db.set_agent_status(&ada.id, AgentStatus::Active).unwrap();

        // A budget hold written meanwhile.
        db.set_agent_holds(&ada.id, true, None, Some("its budget is spent"), &[])
            .unwrap();
        let due = db.get_routine(&routine.id).unwrap().next_due_at;
        assert_eq!(
            skipped(&fire_for(&routine, due, due.unwrap())),
            "Ada is held: its budget is spent."
        );
        db.set_agent_holds(&ada.id, false, None, None, &[]).unwrap();

        // A usage limit written meanwhile.
        let due = db.get_routine(&routine.id).unwrap().next_due_at.unwrap();
        db.set_agent_holds(&ada.id, false, Some(due + 1), None, &[])
            .unwrap();
        assert_eq!(
            skipped(&fire_for(&routine, Some(due), due)),
            "Ada's tool is at its usage limit."
        );
        db.set_agent_holds(&ada.id, false, None, None, &[]).unwrap();

        // A spend fault raised meanwhile.
        db.raise_spend_fault(&zerohead_core::SpendFault {
            raised_at: 0,
            run_id: None,
            detail: "the cost record could not be written".into(),
        })
        .unwrap();
        let due = db.get_routine(&routine.id).unwrap().next_due_at.unwrap();
        assert!(skipped(&fire_for(&routine, Some(due), due)).starts_with("spend could not"));
        assert!(made(&db, &routine).is_empty());
        assert!(db.pending_wakeups().unwrap().is_empty());
    }

    #[test]
    fn a_routine_deleted_after_it_was_listed_is_left_alone() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        let listed = db.due_routines(3_600_000).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].1, 0, "the anchor comes with the routine");
        db.delete_routine(&routine.id, 1_000).unwrap();
        assert!(matches!(
            db.fire_routine(
                &routine.id,
                &fire_for(&routine, routine.next_due_at, 3_600_000)
            )
            .unwrap(),
            RoutineFired::Stale
        ));
        assert!(
            db.move_routine_due(&routine.id, routine.next_due_at, Some(9))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_running_routine_always_has_a_due_time_and_a_paused_one_never() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = routine_for(&db, &ada.id, true);
        assert_eq!(routine.next_due_at, None);
        let set = |p: RoutinePatch, now: i64| {
            db.update_routine(&routine.id, p, "routine.updated", now, &hour_on)
                .unwrap()
        };
        // A new schedule while paused: still no due time.
        let changed = set(
            RoutinePatch {
                schedule: Some(RoutineSchedule::Daily { at: "10:00".into() }),
                ..patch()
            },
            120_000,
        );
        assert!(changed.paused);
        assert_eq!(changed.next_due_at, None);
        // Resumed: due from the row as stored now (anchored at the new schedule's minute).
        let resumed = set(
            RoutinePatch {
                paused: Some(false),
                ..patch()
            },
            200_000,
        );
        assert!(!resumed.paused);
        assert_eq!(resumed.next_due_at, Some(120_000 + 3_600_000));
        // A title change keeps the due time; a new zone counts from now.
        let renamed = set(
            RoutinePatch {
                title: Some("Look".into()),
                ..patch()
            },
            300_000,
        );
        assert_eq!(renamed.next_due_at, resumed.next_due_at);
        let moved = set(
            RoutinePatch {
                time_zone: Some("Europe/Paris".into()),
                ..patch()
            },
            300_000,
        );
        assert_eq!(moved.next_due_at, Some(300_000 + 3_600_000));
        // Paused again: no due time.
        let paused = set(
            RoutinePatch {
                paused: Some(true),
                ..patch()
            },
            400_000,
        );
        assert_eq!(paused.next_due_at, None);
    }

    #[test]
    fn the_agent_is_checked_in_the_same_transaction_as_the_write() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        let paused = db
            .update_routine(
                &routine.id,
                RoutinePatch {
                    paused: Some(true),
                    ..patch()
                },
                "routine.paused",
                1_000,
                &hour_on,
            )
            .unwrap();
        assert!(paused.paused);
        db.archive_agent(&ada.id).unwrap();
        // Resuming for an archived agent, or giving the routine to one, is refused.
        let resume = db.update_routine(
            &routine.id,
            RoutinePatch {
                paused: Some(false),
                ..patch()
            },
            "routine.resumed",
            2_000,
            &hour_on,
        );
        assert!(matches!(resume, Err(StoreError::Conflict(_))), "{resume:?}");
        db.archive_agent(&bo.id).unwrap();
        let other = db.create_agent(new_agent("Cy", None)).unwrap();
        db.update_routine(
            &routine.id,
            RoutinePatch {
                agent_id: Some(other.id.clone()),
                ..patch()
            },
            "routine.updated",
            3_000,
            &hour_on,
        )
        .unwrap();
        let to_archived = db.update_routine(
            &routine.id,
            RoutinePatch {
                agent_id: Some(bo.id.clone()),
                ..patch()
            },
            "routine.updated",
            4_000,
            &hour_on,
        );
        assert!(matches!(to_archived, Err(StoreError::Conflict(_))));
        let new_for_archived = db.create_routine(
            NewRoutine {
                title: "Check".into(),
                instructions: String::new(),
                agent_id: bo.id.clone(),
                schedule: RoutineSchedule::Daily { at: "09:00".into() },
                time_zone: "UTC".into(),
                paused: false,
                notify: RoutineNotify::EachTime,
                anchor_at: 0,
            },
            0,
            &hour_on,
        );
        assert!(matches!(new_for_archived, Err(StoreError::Conflict(_))));
    }

    #[test]
    fn a_task_withdrawn_after_the_commit_is_cancelled_and_wakes_nobody() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let routine = routine_for(&db, &ada.id, false);
        let (_, task) = db
            .run_routine_now(&routine.id, &fire_for(&routine, None, 5_000))
            .unwrap();
        assert_eq!(db.pending_wakeups().unwrap().len(), 1);
        let withdrawn = db
            .withdraw_routine_task(
                &routine.id,
                &task.id,
                "Claude Code is not connected.",
                6_000,
            )
            .unwrap();
        assert_eq!(withdrawn.status, TaskStatus::Cancelled);
        assert!(db.pending_wakeups().unwrap().is_empty());
        let after = db.get_routine(&routine.id).unwrap();
        assert_eq!(after.open_task_id, None);
        assert_eq!(
            after.last_note.as_deref(),
            Some("Skipped: Claude Code is not connected.")
        );
    }

    #[test]
    fn routine_mutations_attribute_actor_in_activity_log() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let agent_actor = Actor::Agent(ada.id.clone());

        // Owner create -> Actor::User
        let owner_routine = routine_for(&db, &ada.id, false);
        // Agent create -> Actor::Agent
        let agent_routine = db
            .create_routine_by(
                &agent_actor,
                NewRoutine {
                    title: "Agent check".into(),
                    instructions: "Check queue.".into(),
                    agent_id: ada.id.clone(),
                    schedule: RoutineSchedule::Daily { at: "09:00".into() },
                    time_zone: "UTC".into(),
                    paused: false,
                    notify: RoutineNotify::EachTime,
                    anchor_at: 0,
                },
                1_000,
                &hour_on,
            )
            .unwrap();
        db.update_routine_by(
            &agent_actor,
            &agent_routine.id,
            RoutinePatch {
                title: Some("Agent check v2".into()),
                ..patch()
            },
            "routine.updated",
            2_000,
            &hour_on,
        )
        .unwrap();
        db.run_routine_now_by(
            &agent_actor,
            &agent_routine.id,
            &fire_for(&agent_routine, None, 3_000),
        )
        .unwrap_err(); // title changed -> stale fire
        let refreshed = db.get_routine(&agent_routine.id).unwrap();
        db.run_routine_now_by(
            &agent_actor,
            &refreshed.id,
            &fire_for(&refreshed, None, 3_000),
        )
        .unwrap();
        db.delete_routine_by(&agent_actor, &agent_routine.id, 4_000)
            .unwrap();

        let activity = db.list_activity(50).unwrap();
        let find = |action: &str, entity_id: &str| {
            activity
                .iter()
                .find(|a| a.action == action && a.entity_id == entity_id)
                .unwrap_or_else(|| panic!("missing activity {action} for {entity_id}"))
        };
        assert_eq!(
            find("routine.created", owner_routine.id.as_str()).actor,
            Actor::User
        );
        for action in [
            "routine.created",
            "routine.updated",
            "routine.task_created",
            "routine.deleted",
        ] {
            assert_eq!(
                find(action, agent_routine.id.as_str()).actor,
                agent_actor,
                "wrong actor for {action}"
            );
        }
    }
}
