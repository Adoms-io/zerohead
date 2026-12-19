//! Composio triggers and their events (`plan/11` §6). Every limit of a trigger that creates tasks
//! is decided here, in one transaction with the record of the event: duplicates by `webhook-id`,
//! one open task per trigger, the hourly and daily caps and the hold at a cap. The engine
//! (`crates/engine/src/triggers.rs`) brings the words and the loop check.

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::Value;
use zerohead_core::{
    Actor, AgentId, ConnectorId, Task, TaskComment, TaskId, TaskKind, TaskPriority, TaskStatus,
    Trigger, TriggerCap, TriggerEvent, TriggerEventId, TriggerHold, TriggerId, TriggerOutcome,
    TriggerResume, TriggerRule, enum_str,
};

use super::CompanyDb;
use super::tasks::{get_task, insert_activity, insert_task_bundle};
use crate::db::{get_enum, get_id, get_json, get_opt_id};
use crate::{Result, StoreError};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// Events are listed for 30 days; a `webhook-id` is refused as a duplicate for as long as its row
/// lives, which is past the 7 days `plan/11` §6 asks for.
pub const TRIGGER_EVENTS_KEPT_MS: i64 = 30 * DAY_MS;
/// Later events added to one open task as notes, at most. Past it they are only listed, so a
/// burst of thousands cannot fill a task with notes.
pub const TRIGGER_NOTES_PER_TASK: u32 = 50;

#[derive(Debug, Clone)]
pub struct NewTrigger {
    pub connector_id: ConnectorId,
    pub slug: String,
    pub name: String,
    pub composio_trigger_id: String,
    pub config: Value,
    pub rule: TriggerRule,
    pub agent_id: Option<AgentId>,
    pub template: Option<String>,
    pub per_hour: u32,
    pub per_day: u32,
    pub resume: TriggerResume,
}

#[derive(Debug, Clone, Default)]
pub struct TriggerPatch {
    pub paused: Option<bool>,
    pub rule: Option<TriggerRule>,
    pub agent_id: Option<Option<AgentId>>,
    pub template: Option<Option<String>>,
    pub per_hour: Option<u32>,
    pub per_day: Option<u32>,
    pub resume: Option<TriggerResume>,
    /// The owner lets a held trigger create tasks again; tasks made before now stop counting.
    pub release: bool,
}

/// One event as it reached the computer, checked and opened.
#[derive(Debug, Clone)]
pub struct IncomingTriggerEvent {
    pub webhook_id: String,
    pub event_type: String,
    /// When Connect received it (Unix ms).
    pub received_at: i64,
    /// Composio's trigger instance it names; `None` for a lifecycle event.
    pub composio_trigger_id: Option<String>,
    /// What is kept to show (already cut to size by the caller).
    pub payload: Value,
    /// The engine's loop check found it names something zerohead itself made a moment ago.
    pub own_action: bool,
}

/// The words of one event, written by the engine from the trigger it belongs to.
#[derive(Debug, Clone, Default)]
pub struct TriggerWords {
    pub summary: String,
    pub title: String,
    pub description: String,
    pub note: String,
}

#[derive(Debug, Clone)]
pub enum TriggerRecord {
    /// Its `webhook-id` was handled before; nothing was written.
    Duplicate,
    /// Its trigger is paused, which records nothing.
    Paused,
    Recorded {
        event: Box<TriggerEvent>,
        trigger: Option<Box<Trigger>>,
        task: Option<Box<Task>>,
        comment: Option<Box<TaskComment>>,
    },
}

impl CompanyDb {
    pub fn create_trigger(&self, new: NewTrigger, now: i64) -> Result<Trigger> {
        self.create_trigger_by(&Actor::User, new, now)
    }

    /// Like [`Self::create_trigger`], recording `actor` in the activity log.
    pub fn create_trigger_by(&self, actor: &Actor, new: NewTrigger, now: i64) -> Result<Trigger> {
        check_caps(new.per_hour, new.per_day)?;
        let id = TriggerId::new();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO triggers (id, connector_id, slug, name, composio_trigger_id, config, rule,
                 agent_id, template, per_hour, per_day, resume, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                id.as_str(),
                new.connector_id.as_str(),
                new.slug,
                new.name,
                new.composio_trigger_id,
                new.config.to_string(),
                enum_str(&new.rule),
                new.agent_id.as_ref().map(AgentId::as_str),
                new.template,
                new.per_hour,
                new.per_day,
                enum_str(&new.resume),
                now,
            ],
        )?;
        insert_activity(
            &tx,
            actor,
            "trigger.created",
            "trigger",
            id.as_str(),
            serde_json::json!({"slug": new.slug, "rule": new.rule}),
            now,
        )?;
        let trigger = view(&tx, &id, now)?;
        tx.commit()?;
        Ok(trigger)
    }

    /// Triggers, the first made first; only one connector's when `connector_id` is given.
    pub fn list_triggers(
        &self,
        connector_id: Option<&ConnectorId>,
        now: i64,
    ) -> Result<Vec<Trigger>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id FROM triggers WHERE ?1 IS NULL OR connector_id = ?1 ORDER BY created_at, id",
        )?;
        let ids = statement
            .query_map([connector_id.map(ConnectorId::as_str)], |row| {
                get_id::<TriggerId>(row, "id")
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.iter().map(|id| view(&conn, id, now)).collect()
    }

    pub fn get_trigger(&self, id: &TriggerId, now: i64) -> Result<Trigger> {
        view(&self.conn(), id, now)
    }

    /// Composio's id of the trigger instance, for pausing or removing it there.
    pub fn trigger_composio_id(&self, id: &TriggerId) -> Result<String> {
        self.conn()
            .query_row(
                "SELECT composio_trigger_id FROM triggers WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("trigger {id}")))
    }

    pub fn update_trigger(&self, id: &TriggerId, patch: TriggerPatch, now: i64) -> Result<Trigger> {
        self.update_trigger_by(&Actor::User, id, patch, now)
    }

    /// Like [`Self::update_trigger`], recording `actor` in the activity log.
    pub fn update_trigger_by(
        &self,
        actor: &Actor,
        id: &TriggerId,
        patch: TriggerPatch,
        now: i64,
    ) -> Result<Trigger> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = stored(&tx, id)?;
        let per_hour = patch.per_hour.unwrap_or(row.per_hour);
        let per_day = patch.per_day.unwrap_or(row.per_day);
        check_caps(per_hour, per_day)?;
        let agent_id = patch.agent_id.unwrap_or(row.agent_id);
        let template = patch.template.unwrap_or(row.template);
        let rule = patch.rule.unwrap_or(row.rule);
        let resume = patch.resume.unwrap_or(row.resume);
        let paused = patch.paused.unwrap_or(row.paused);
        let (held_cap, held_at, released_at) = if patch.release {
            (None, None, Some(now))
        } else if rule == TriggerRule::Record {
            // A trigger that only records is never held.
            (None, None, row.released_at)
        } else {
            (row.held_cap, row.held_at, row.released_at)
        };
        tx.execute(
            "UPDATE triggers SET rule = ?2, agent_id = ?3, template = ?4, per_hour = ?5,
                 per_day = ?6, resume = ?7, paused = ?8, held_cap = ?9, held_at = ?10,
                 released_at = ?11, updated_at = ?12
             WHERE id = ?1",
            params![
                id.as_str(),
                enum_str(&rule),
                agent_id.as_ref().map(AgentId::as_str),
                template,
                per_hour,
                per_day,
                enum_str(&resume),
                paused,
                held_cap.as_ref().map(enum_str),
                held_at,
                released_at,
                now,
            ],
        )?;
        insert_activity(
            &tx,
            actor,
            if patch.release {
                "trigger.released"
            } else {
                "trigger.updated"
            },
            "trigger",
            id.as_str(),
            serde_json::json!({"paused": paused, "rule": rule, "per_hour": per_hour, "per_day": per_day}),
            now,
        )?;
        let trigger = view(&tx, id, now)?;
        tx.commit()?;
        Ok(trigger)
    }

    pub fn delete_trigger(&self, id: &TriggerId, now: i64) -> Result<()> {
        self.delete_trigger_by(&Actor::User, id, now)
    }

    /// Like [`Self::delete_trigger`], recording `actor` in the activity log.
    pub fn delete_trigger_by(&self, actor: &Actor, id: &TriggerId, now: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute("DELETE FROM triggers WHERE id = ?1", [id.as_str()])?;
        if removed == 0 {
            return Err(StoreError::NotFound(format!("trigger {id}")));
        }
        insert_activity(
            &tx,
            actor,
            "trigger.deleted",
            "trigger",
            id.as_str(),
            Value::Null,
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Recorded events, newest first.
    pub fn list_trigger_events(
        &self,
        trigger_id: Option<&TriggerId>,
        limit: u32,
    ) -> Result<Vec<TriggerEvent>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM trigger_events WHERE ?1 IS NULL OR trigger_id = ?1
             ORDER BY handled_at DESC, id DESC LIMIT ?2",
        )?;
        let events = statement
            .query_map(
                params![trigger_id.map(TriggerId::as_str), limit],
                event_from_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(events)
    }

    /// Recorded events belonging strictly to `trigger_ids`, newest first. Never returns events
    /// with `trigger_id IS NULL` or triggers outside `trigger_ids`.
    pub fn list_trigger_events_for_triggers(
        &self,
        trigger_ids: &[TriggerId],
        limit: u32,
    ) -> Result<Vec<TriggerEvent>> {
        if trigger_ids.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let placeholders = (1..=trigger_ids.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let limit_idx = trigger_ids.len() + 1;
        let sql = format!(
            "SELECT * FROM trigger_events WHERE trigger_id IN ({placeholders})
             ORDER BY handled_at DESC, id DESC LIMIT ?{limit_idx}"
        );
        let mut statement = conn.prepare(&sql)?;
        let mut bound: Vec<rusqlite::types::Value> = trigger_ids
            .iter()
            .map(|id| rusqlite::types::Value::Text(id.as_str().to_owned()))
            .collect();
        bound.push(rusqlite::types::Value::Integer(i64::from(limit)));
        let events = statement
            .query_map(rusqlite::params_from_iter(bound), event_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(events)
    }

    /// Triggers of this company that Composio names by these ids: the ones it would deliver.
    pub fn trigger_by_composio_id(&self, composio_trigger_id: &str) -> Result<Option<TriggerId>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT id FROM triggers WHERE composio_trigger_id = ?1",
                [composio_trigger_id],
                |row| get_id(row, "id"),
            )
            .optional()?)
    }

    /// Handles one event once: records it and does what its trigger's rule and limits allow, in
    /// one transaction, so a task and the mark that its event was handled are written together
    /// or not at all. `words` writes the summary, the task and the note from the trigger.
    pub fn record_trigger_event(
        &self,
        incoming: &IncomingTriggerEvent,
        now: i64,
        words: &dyn Fn(Option<&Trigger>) -> TriggerWords,
    ) -> Result<TriggerRecord> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM trigger_events WHERE handled_at < ?1",
            [now - TRIGGER_EVENTS_KEPT_MS],
        )?;
        let seen: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM trigger_events WHERE webhook_id = ?1)",
            [&incoming.webhook_id],
            |row| row.get(0),
        )?;
        if seen {
            tx.commit()?;
            return Ok(TriggerRecord::Duplicate);
        }

        let trigger_id = match &incoming.composio_trigger_id {
            Some(composio_id) => tx
                .query_row(
                    "SELECT id FROM triggers WHERE composio_trigger_id = ?1",
                    [composio_id],
                    |row| get_id::<TriggerId>(row, "id"),
                )
                .optional()?,
            None => None,
        };
        let Some(trigger_id) = trigger_id else {
            let written = words(None);
            let (outcome, detail) = if incoming.composio_trigger_id.is_some() {
                (
                    TriggerOutcome::NotHandled,
                    Some("No trigger here matches this event.".to_owned()),
                )
            } else {
                (TriggerOutcome::Recorded, None)
            };
            let event = insert_event(
                &tx,
                incoming,
                None,
                &written.summary,
                outcome,
                None,
                detail,
                now,
            )?;
            tx.commit()?;
            return Ok(TriggerRecord::Recorded {
                event: Box::new(event),
                trigger: None,
                task: None,
                comment: None,
            });
        };

        let row = stored(&tx, &trigger_id)?;
        if row.paused {
            tx.commit()?;
            return Ok(TriggerRecord::Paused);
        }
        tx.execute(
            "UPDATE triggers SET last_event_at = ?2 WHERE id = ?1",
            params![trigger_id.as_str(), now],
        )?;
        let before = view(&tx, &trigger_id, now)?;
        let written = words(Some(&before));
        let decision = decide(&tx, &row, incoming.own_action, now)?;

        let mut task = None;
        let mut comment = None;
        let (outcome, task_id, detail) = match decision {
            Decision::Record => (TriggerOutcome::Recorded, None, None),
            Decision::OwnAction => (
                TriggerOutcome::OwnAction,
                None,
                Some("It names something zerohead itself made a few minutes before.".to_owned()),
            ),
            Decision::NotHandled(why) => (TriggerOutcome::NotHandled, None, Some(why)),
            Decision::NoteFull(open) => (
                TriggerOutcome::Recorded,
                Some(open.clone()),
                Some(format!(
                    "Its task already has {TRIGGER_NOTES_PER_TASK} events added; this one is only listed."
                )),
            ),
            Decision::Note(open) => {
                let added = insert_note(&tx, &open, &written.note, now)?;
                comment = Some(Box::new(added));
                (TriggerOutcome::AddedToTask, Some(open), None)
            }
            Decision::Held(cap, limit) => {
                if row.held_cap.is_none() || row.resume == TriggerResume::Auto {
                    tx.execute(
                        "UPDATE triggers SET held_cap = ?2,
                             held_at = CASE WHEN held_cap IS ?2 THEN COALESCE(held_at, ?3) ELSE ?3 END
                         WHERE id = ?1",
                        params![trigger_id.as_str(), enum_str(&cap), now],
                    )?;
                }
                let words = match cap {
                    TriggerCap::Hour => format!("It reached its limit of {limit} tasks an hour."),
                    TriggerCap::Day => format!("It reached its limit of {limit} tasks today."),
                };
                (TriggerOutcome::HeldByCap, None, Some(words))
            }
            Decision::Create(agent_id) => {
                let id = insert_task_bundle(
                    &tx,
                    &super::NewTask {
                        title: written.title.clone(),
                        description: written.description.clone(),
                        status: TaskStatus::Todo,
                        kind: TaskKind::Work,
                        priority: TaskPriority::Medium,
                        project_id: None,
                        inherit_default_project: true,
                        assignee_agent_id: Some(agent_id),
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
                    now,
                )?;
                tx.execute(
                    "UPDATE triggers SET open_task_id = ?2, held_cap = NULL, held_at = NULL
                     WHERE id = ?1",
                    params![trigger_id.as_str(), id.as_str()],
                )?;
                task = Some(Box::new(get_task(&tx, &id)?));
                (TriggerOutcome::CreatedTask, Some(id), None)
            }
        };
        let event = insert_event(
            &tx,
            incoming,
            Some(&trigger_id),
            &written.summary,
            outcome,
            task_id.as_ref(),
            detail,
            now,
        )?;
        if row.rule == TriggerRule::Record {
            // `plan/11` §6: a Record trigger's event is in its event list and in Activity. Other
            // outcomes are in Activity through what they did (the task, the note).
            insert_activity(
                &tx,
                &Actor::System,
                "trigger.event",
                "trigger",
                trigger_id.as_str(),
                serde_json::json!({"outcome": event.outcome, "summary": event.summary}),
                now,
            )?;
        }
        let trigger = view(&tx, &trigger_id, now)?;
        tx.commit()?;
        Ok(TriggerRecord::Recorded {
            event: Box::new(event),
            trigger: Some(Box::new(trigger)),
            task,
            comment,
        })
    }

    /// Records an event that could not be handled because a check failed, so the owner sees it
    /// and nothing starts. `None` when it was handled before.
    pub fn record_unhandled_trigger_event(
        &self,
        incoming: &IncomingTriggerEvent,
        summary: &str,
        why: &str,
        now: i64,
    ) -> Result<Option<TriggerEvent>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seen: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM trigger_events WHERE webhook_id = ?1)",
            [&incoming.webhook_id],
            |row| row.get(0),
        )?;
        if seen {
            return Ok(None);
        }
        let trigger_id = match &incoming.composio_trigger_id {
            Some(composio_id) => tx
                .query_row(
                    "SELECT id FROM triggers WHERE composio_trigger_id = ?1",
                    [composio_id],
                    |row| get_id::<TriggerId>(row, "id"),
                )
                .optional()?,
            None => None,
        };
        let event = insert_event(
            &tx,
            incoming,
            trigger_id.as_ref(),
            summary,
            TriggerOutcome::NotHandled,
            None,
            Some(why.to_owned()),
            now,
        )?;
        tx.commit()?;
        Ok(Some(event))
    }
}

/// What one event does, decided from the trigger, its open task, its agent and its caps.
#[derive(Debug)]
enum Decision {
    Record,
    OwnAction,
    NotHandled(String),
    Note(TaskId),
    NoteFull(TaskId),
    Held(TriggerCap, u32),
    Create(AgentId),
}

fn decide(tx: &Transaction<'_>, row: &StoredRow, own_action: bool, now: i64) -> Result<Decision> {
    if row.rule == TriggerRule::Record {
        return Ok(Decision::Record);
    }
    // An app that cannot be used makes no task: its agent's run could not work.
    let connector: Option<(bool, Option<String>)> = tx
        .query_row(
            "SELECT enabled, composio_account_status FROM connectors WHERE id = ?1",
            [row.connector_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match connector {
        None | Some((false, _)) => {
            return Ok(Decision::NotHandled("The connector is off.".to_owned()));
        }
        Some((true, Some(status))) if status == "active" => {}
        Some((true, Some(status))) if status == "expired" => {
            return Ok(Decision::NotHandled(
                "The app's sign-in has expired.".to_owned(),
            ));
        }
        Some((true, _)) => {
            return Ok(Decision::NotHandled(
                "The app's sign-in is not finished.".to_owned(),
            ));
        }
    }
    // Checked before the open task, so an agent's own action is never added to it as a note.
    if own_action {
        return Ok(Decision::OwnAction);
    }
    // One open task per trigger: later events are notes on it, which wake nobody.
    if let Some(open) = open_task(tx, row)? {
        let notes: u32 = tx.query_row(
            "SELECT COUNT(*) FROM trigger_events WHERE task_id = ?1 AND outcome = 'added_to_task'",
            [open.as_str()],
            |r| r.get(0),
        )?;
        return Ok(if notes >= TRIGGER_NOTES_PER_TASK {
            Decision::NoteFull(open)
        } else {
            Decision::Note(open)
        });
    }
    let Some(agent_id) = &row.agent_id else {
        return Ok(Decision::NotHandled(
            "No agent is chosen for its tasks.".to_owned(),
        ));
    };
    let agent: Option<(String, Option<i64>, Option<i64>)> = tx
        .query_row(
            "SELECT name, archived_at, deleted_at FROM agents WHERE id = ?1",
            [agent_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match agent {
        None | Some((_, _, Some(_))) => {
            return Ok(Decision::NotHandled(
                "The agent it gave tasks to was deleted.".to_owned(),
            ));
        }
        Some((name, Some(_), None)) => {
            return Ok(Decision::NotHandled(format!("{name} is archived.")));
        }
        Some(_) => {}
    }
    // Held by the owner's choice stays held until the owner lets it go.
    if row.resume == TriggerResume::Owner
        && let Some(cap) = row.held_cap
    {
        let limit = match cap {
            TriggerCap::Hour => row.per_hour,
            TriggerCap::Day => row.per_day,
        };
        return Ok(Decision::Held(cap, limit));
    }
    let (hour, day, whole_day) = counts(tx, row, now)?;
    // The ceiling holds whatever the owner let go: never more than 60 tasks in one UTC day.
    let ceiling = zerohead_core::TRIGGER_MAX_PER_DAY;
    if whole_day >= ceiling {
        return Ok(Decision::Held(TriggerCap::Day, ceiling));
    }
    if day >= row.per_day {
        return Ok(Decision::Held(TriggerCap::Day, row.per_day));
    }
    if hour >= row.per_hour {
        return Ok(Decision::Held(TriggerCap::Hour, row.per_hour));
    }
    Ok(Decision::Create(agent_id.clone()))
}

/// Tasks the trigger made in the last hour and since the UTC day began, counting none made
/// before the owner last let it go; and every task it made since the UTC day began, for the
/// ceiling that letting it go does not lift.
fn counts(conn: &Connection, row: &StoredRow, now: i64) -> Result<(u32, u32, u32)> {
    let floor = row.released_at.unwrap_or(i64::MIN);
    let day_start = now - now.rem_euclid(DAY_MS);
    let count = |since: i64| -> rusqlite::Result<u32> {
        conn.query_row(
            "SELECT COUNT(*) FROM trigger_events
             WHERE trigger_id = ?1 AND outcome = 'created_task' AND handled_at > ?2",
            params![row.id.as_str(), since],
            |r| r.get(0),
        )
    };
    Ok((
        count((now - HOUR_MS).max(floor))?,
        count((day_start - 1).max(floor))?,
        count(day_start - 1)?,
    ))
}

fn open_task(conn: &Connection, row: &StoredRow) -> Result<Option<TaskId>> {
    let Some(id) = &row.open_task_id else {
        return Ok(None);
    };
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM tasks WHERE id = ?1",
            [id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    let open = status
        .and_then(|s| zerohead_core::parse_enum::<TaskStatus>(&s))
        .is_some_and(|s| !s.is_closed());
    Ok(open.then(|| id.clone()))
}

fn insert_note(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    body: &str,
    now: i64,
) -> Result<TaskComment> {
    // zerohead itself writes it, so it wakes nobody (`add_comment_bundle`'s rule); the agent
    // reads it on its next run.
    let comment = TaskComment {
        id: zerohead_core::CommentId::new(),
        task_id: task_id.clone(),
        author: Actor::System,
        body: body.to_owned(),
        invocation: None,
        created_at: now,
    };
    tx.execute(
        "INSERT INTO task_comments (id, task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![comment.id.as_str(), task_id.as_str(), Actor::System.to_string(), body, now],
    )?;
    insert_activity(
        tx,
        &Actor::System,
        "comment.created",
        "task",
        task_id.as_str(),
        serde_json::json!({"comment_id": comment.id}),
        now,
    )?;
    Ok(comment)
}

#[allow(clippy::too_many_arguments)]
fn insert_event(
    tx: &Transaction<'_>,
    incoming: &IncomingTriggerEvent,
    trigger_id: Option<&TriggerId>,
    summary: &str,
    outcome: TriggerOutcome,
    task_id: Option<&TaskId>,
    detail: Option<String>,
    now: i64,
) -> Result<TriggerEvent> {
    let event = TriggerEvent {
        id: TriggerEventId::new(),
        trigger_id: trigger_id.cloned(),
        event_type: incoming.event_type.clone(),
        received_at: incoming.received_at,
        summary: summary.to_owned(),
        outcome,
        task_id: task_id.cloned(),
        detail,
        payload: incoming.payload.clone(),
    };
    tx.execute(
        "INSERT INTO trigger_events (id, trigger_id, webhook_id, event_type, received_at,
             handled_at, summary, outcome, task_id, detail, payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            event.id.as_str(),
            trigger_id.map(TriggerId::as_str),
            incoming.webhook_id,
            event.event_type,
            event.received_at,
            now,
            event.summary,
            enum_str(&event.outcome),
            task_id.map(TaskId::as_str),
            event.detail,
            event.payload.to_string(),
        ],
    )?;
    Ok(event)
}

fn check_caps(per_hour: u32, per_day: u32) -> Result<()> {
    let max = zerohead_core::TRIGGER_MAX_PER_DAY;
    if per_day > max || per_hour > max {
        return Err(StoreError::Conflict(format!(
            "A trigger makes at most {max} tasks a day."
        )));
    }
    Ok(())
}

/// A trigger's row as stored.
#[derive(Debug)]
struct StoredRow {
    id: TriggerId,
    connector_id: ConnectorId,
    rule: TriggerRule,
    agent_id: Option<AgentId>,
    template: Option<String>,
    per_hour: u32,
    per_day: u32,
    resume: TriggerResume,
    paused: bool,
    held_cap: Option<TriggerCap>,
    held_at: Option<i64>,
    released_at: Option<i64>,
    open_task_id: Option<TaskId>,
}

fn stored(conn: &Connection, id: &TriggerId) -> Result<StoredRow> {
    conn.query_row(
        "SELECT * FROM triggers WHERE id = ?1",
        [id.as_str()],
        |row| {
            Ok(StoredRow {
                id: get_id(row, "id")?,
                connector_id: get_id(row, "connector_id")?,
                rule: get_enum(row, "rule")?,
                agent_id: get_opt_id(row, "agent_id")?,
                template: row.get("template")?,
                per_hour: row.get("per_hour")?,
                per_day: row.get("per_day")?,
                resume: get_enum(row, "resume")?,
                paused: row.get("paused")?,
                held_cap: opt_enum(row, "held_cap")?,
                held_at: row.get("held_at")?,
                released_at: row.get("released_at")?,
                open_task_id: get_opt_id(row, "open_task_id")?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("trigger {id}")))
}

/// The trigger as clients see it at `now`: a hold that resumes by itself is shown only while its
/// window is still full, and the open task only while it is open.
fn view(conn: &Connection, id: &TriggerId, now: i64) -> Result<Trigger> {
    let row = stored(conn, id)?;
    let (hour, day, whole_day) = counts(conn, &row, now)?;
    let ceiling = zerohead_core::TRIGGER_MAX_PER_DAY;
    let held = match (row.held_cap, row.held_at) {
        (Some(cap), Some(since)) if row.rule == TriggerRule::CreateTask => {
            let limit = match cap {
                TriggerCap::Hour => row.per_hour,
                TriggerCap::Day if whole_day >= ceiling => ceiling,
                TriggerCap::Day => row.per_day,
            };
            let still = row.resume == TriggerResume::Owner
                || whole_day >= ceiling
                || match cap {
                    TriggerCap::Hour => hour >= row.per_hour,
                    TriggerCap::Day => day >= row.per_day,
                };
            still.then_some(TriggerHold { cap, limit, since })
        }
        _ => None,
    };
    let open_task_id = open_task(conn, &row)?;
    conn.query_row(
        "SELECT t.*, c.composio_toolkit AS toolkit FROM triggers t
         JOIN connectors c ON c.id = t.connector_id WHERE t.id = ?1",
        [id.as_str()],
        |r| {
            Ok(Trigger {
                id: get_id(r, "id")?,
                connector_id: get_id(r, "connector_id")?,
                toolkit: r.get::<_, Option<String>>("toolkit")?.unwrap_or_default(),
                slug: r.get("slug")?,
                name: r.get("name")?,
                config: get_json(r, "config")?,
                rule: row.rule,
                agent_id: row.agent_id.clone(),
                template: row.template.clone(),
                per_hour: row.per_hour,
                per_day: row.per_day,
                resume: row.resume,
                paused: row.paused,
                held: held.clone(),
                tasks_today: whole_day,
                open_task_id: open_task_id.clone(),
                last_event_at: r.get("last_event_at")?,
                created_at: r.get("created_at")?,
                updated_at: r.get("updated_at")?,
            })
        },
    )
    .map_err(Into::into)
}

fn opt_enum<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    column: &str,
) -> rusqlite::Result<Option<T>> {
    let Some(text) = row.get::<_, Option<String>>(column)? else {
        return Ok(None);
    };
    zerohead_core::parse_enum(&text)
        .map(Some)
        .ok_or_else(|| crate::db::bad_value(column, &text))
}

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<TriggerEvent> {
    Ok(TriggerEvent {
        id: get_id(row, "id")?,
        trigger_id: get_opt_id(row, "trigger_id")?,
        event_type: row.get("event_type")?,
        received_at: row.get("received_at")?,
        summary: row.get("summary")?,
        outcome: get_enum(row, "outcome")?,
        task_id: get_opt_id(row, "task_id")?,
        detail: row.get("detail")?,
        payload: get_json(row, "payload")?,
    })
}
