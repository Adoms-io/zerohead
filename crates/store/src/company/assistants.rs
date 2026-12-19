//! Personal Assistants (`plan/31`): chat-first ongoing threads backed by `TaskKind::Chat`.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, AgentId, ChatThreadSummary, CommentId, SlashInvocation, Task, TaskComment, TaskId,
    TaskKind, TaskPriority, TaskStatus, WakeReason, enum_str, now_ms,
};

use super::CompanyDb;
use super::tasks::{
    NewTask, get_task, insert_activity, insert_task_bundle, insert_wakeup, serialize_invocation,
};
use crate::db::{get_enum, get_id};
use crate::{Result, StoreError};

/// Max characters in an auto-derived chat thread title.
const AUTO_TITLE_MAX_CHARS: usize = 60;
/// Max characters in a thread list preview snippet.
const PREVIEW_MAX_CHARS: usize = 120;

/// Derives a one-line title from the first non-empty line of a chat message.
pub fn derive_chat_title(message: &str) -> String {
    let first_line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("New chat");
    truncate_one_line(first_line, AUTO_TITLE_MAX_CHARS)
}

fn truncate_one_line(text: &str, max_chars: usize) -> String {
    let collapsed: String = text
        .chars()
        .filter(|ch| !ch.is_control() || ch.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = collapsed.chars().count();
    if count <= max_chars {
        collapsed
    } else {
        let mut out: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

fn ensure_active_independent_agent(conn: &Connection, agent_id: &AgentId) -> Result<String> {
    let row: Option<(String, bool, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT name, independent, archived_at, deleted_at FROM agents WHERE id = ?1",
            [agent_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, independent, archived_at, deleted_at)) = row else {
        return Err(StoreError::NotFound(format!("agent {agent_id}")));
    };
    if deleted_at.is_some() {
        return Err(StoreError::NotFound(format!("agent {agent_id}")));
    }
    if !independent {
        return Err(StoreError::Invalid(format!(
            "{name} is a team agent. Only independent agents have assistant chats."
        )));
    }
    if archived_at.is_some() {
        return Err(StoreError::Invalid(format!(
            "{name} is archived. Restore {name} to continue chatting."
        )));
    }
    Ok(name)
}

pub(super) fn validate_chat_invariant(conn: &Connection, task: &Task) -> Result<()> {
    if task.kind != TaskKind::Chat {
        return Ok(());
    }
    if task.assignee_team_id.is_some() {
        return Err(StoreError::Invalid(
            "A chat thread cannot be assigned to a team.".into(),
        ));
    }
    if task.parent_task_id.is_some() {
        return Err(StoreError::Invalid(
            "A chat thread cannot have a parent task.".into(),
        ));
    }
    if !task.blocked_by.is_empty() {
        return Err(StoreError::Invalid(
            "A chat thread cannot have blockers.".into(),
        ));
    }
    let Some(agent_id) = &task.assignee_agent_id else {
        return Err(StoreError::Invalid(
            "A chat thread must belong to an assistant.".into(),
        ));
    };
    let row: Option<(String, bool, Option<i64>)> = conn
        .query_row(
            "SELECT name, independent, deleted_at FROM agents WHERE id = ?1",
            [agent_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((name, independent, deleted_at)) = row else {
        return Err(StoreError::NotFound(format!("agent {agent_id}")));
    };
    if deleted_at.is_some() || !independent {
        return Err(StoreError::Invalid(format!(
            "{name} is not an independent assistant."
        )));
    }
    Ok(())
}

impl CompanyDb {
    /// Lists chat threads newest-activity-first, optionally filtered to one assistant.
    /// Excludes archived (`done` / `cancelled`) threads unless `include_archived` is true.
    pub fn list_chat_threads(
        &self,
        agent_id: Option<&AgentId>,
        include_archived: bool,
    ) -> Result<Vec<ChatThreadSummary>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT
                 t.id,
                 t.assignee_agent_id,
                 t.title,
                 t.status,
                 COALESCE(t.last_message_at, t.updated_at) AS last_message_at,
                 t.created_at,
                 EXISTS (
                     SELECT 1 FROM runs r
                     WHERE r.task_id = t.id AND r.status IN ('queued', 'running')
                 ) AS has_running_run,
                 (
                     SELECT COUNT(*) FROM approvals a
                     WHERE a.task_id = t.id AND a.status = 'pending'
                 ) AS pending_approvals,
                 EXISTS (
                     SELECT 1 FROM runs r
                     WHERE r.task_id = t.id
                       AND r.status IN ('failed', 'timed_out')
                       AND r.seen_at IS NULL
                 ) AS unseen_failed,
                 COALESCE((
                     SELECT SUM(c.cost_e7) FROM costs c
                     JOIN runs r ON r.id = c.run_id
                     WHERE r.task_id = t.id
                 ), 0) AS cost_e7
             FROM tasks t
             JOIN agents a ON a.id = t.assignee_agent_id
             WHERE t.kind = 'chat'
               AND a.independent = 1
               AND a.deleted_at IS NULL
               AND (?1 IS NULL OR t.assignee_agent_id = ?1)
               AND (?2 = 1 OR t.status NOT IN ('done', 'cancelled'))
             ORDER BY COALESCE(t.last_message_at, t.updated_at) DESC, t.id DESC",
        )?;
        let rows = stmt.query_map(
            params![agent_id.map(AgentId::as_str), i64::from(include_archived)],
            |row| {
                let id: TaskId = get_id(row, "id")?;
                let agent_id: AgentId = get_id(row, "assignee_agent_id")?;
                let title: String = row.get("title")?;
                let status: TaskStatus = get_enum(row, "status")?;
                let last_message_at: i64 = row.get("last_message_at")?;
                let created_at: i64 = row.get("created_at")?;
                let has_running_run: bool = row.get("has_running_run")?;
                let pending_approvals: i64 = row.get("pending_approvals")?;
                let unseen_failed: bool = row.get("unseen_failed")?;
                let cost_e7: i64 = row.get("cost_e7")?;
                Ok((
                    id,
                    agent_id,
                    title,
                    status,
                    last_message_at,
                    created_at,
                    has_running_run,
                    u32::try_from(pending_approvals).unwrap_or(0),
                    unseen_failed,
                    cost_e7,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                agent_id,
                title,
                status,
                last_message_at,
                created_at,
                has_running_run,
                pending_approvals,
                unseen_failed,
                cost_e7,
            ) = row?;
            let last_preview = latest_thread_preview(&conn, &id)?;
            out.push(ChatThreadSummary {
                id,
                agent_id,
                title,
                status,
                last_message_at,
                last_preview,
                has_running_run,
                pending_approvals,
                unseen_failed,
                cost_e7,
                created_at,
            });
        }
        Ok(out)
    }

    /// Creates a new empty chat thread for an active/paused independent agent with no opening
    /// message and no wakeup (used by `/new`).
    pub fn create_empty_chat_thread(&self, agent_id: &AgentId) -> Result<Task> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_active_independent_agent(&tx, agent_id)?;
        let task_id = TaskId::new();
        tx.execute(
            "INSERT INTO tasks (id, number, title, description, status, kind, priority,
                 project_id, assignee_agent_id, parent_task_id, created_by, created_at, updated_at,
                 last_message_at)
             VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM tasks), 'New chat', '', ?2, ?3, ?4,
                 NULL, ?5, NULL, ?6, ?7, ?7, ?7)",
            params![
                task_id.as_str(),
                enum_str(&TaskStatus::InProgress),
                enum_str(&TaskKind::Chat),
                enum_str(&TaskPriority::Medium),
                agent_id.as_str(),
                Actor::User.to_string(),
                now,
            ],
        )?;
        insert_activity(
            &tx,
            &Actor::User,
            "task.created",
            "task",
            task_id.as_str(),
            json!({"title": "New chat", "assignee_agent_id": agent_id, "kind": "chat"}),
            now,
        )?;
        let thread = get_task(&tx, &task_id)?;
        tx.commit()?;
        Ok(thread)
    }

    /// Creates a new chat thread for an active/paused independent agent, saves the owner's opening
    /// message, records activity, and queues one `Comment` wakeup atomically.
    pub fn create_chat_thread(
        &self,
        agent_id: &AgentId,
        message: &str,
        title: Option<&str>,
    ) -> Result<(Task, TaskComment)> {
        self.create_chat_thread_with_invocation(agent_id, message, title, None)
    }

    /// Like [`Self::create_chat_thread`], optionally storing `invocation` on the opening comment.
    pub fn create_chat_thread_with_invocation(
        &self,
        agent_id: &AgentId,
        message: &str,
        title: Option<&str>,
        invocation: Option<&SlashInvocation>,
    ) -> Result<(Task, TaskComment)> {
        let invocation_json = serialize_invocation(invocation)?;
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_active_independent_agent(&tx, agent_id)?;
        let resolved_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| derive_chat_title(message));
        let task_id = TaskId::new();
        tx.execute(
            "INSERT INTO tasks (id, number, title, description, status, kind, priority,
                 project_id, assignee_agent_id, parent_task_id, created_by, created_at, updated_at,
                 last_message_at)
             VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM tasks), ?2, '', ?3, ?4, ?5,
                 NULL, ?6, NULL, ?7, ?8, ?8, ?8)",
            params![
                task_id.as_str(),
                resolved_title,
                enum_str(&TaskStatus::InProgress),
                enum_str(&TaskKind::Chat),
                enum_str(&TaskPriority::Medium),
                agent_id.as_str(),
                Actor::User.to_string(),
                now,
            ],
        )?;
        insert_activity(
            &tx,
            &Actor::User,
            "task.created",
            "task",
            task_id.as_str(),
            json!({"title": resolved_title, "assignee_agent_id": agent_id, "kind": "chat"}),
            now,
        )?;
        let comment = TaskComment {
            id: CommentId::new(),
            task_id: task_id.clone(),
            author: Actor::User,
            body: message.to_owned(),
            invocation: invocation.cloned(),
            created_at: now,
        };
        tx.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at, invocation_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                comment.id.as_str(),
                task_id.as_str(),
                Actor::User.to_string(),
                comment.body,
                now,
                invocation_json,
            ],
        )?;
        insert_activity(
            &tx,
            &Actor::User,
            "comment.created",
            "task",
            task_id.as_str(),
            json!({"comment_id": comment.id}),
            now,
        )?;
        insert_wakeup(&tx, agent_id, Some(&task_id), WakeReason::Comment, now)?;
        let thread = get_task(&tx, &task_id)?;
        tx.commit()?;
        Ok((thread, comment))
    }

    /// Appends an owner message to an open chat thread, updates `last_message_at`, closes open
    /// Inbox questions on the thread, and queues one `Comment` wakeup (coalescing rapid messages).
    pub fn send_chat_message(&self, thread_id: &TaskId, body: &str) -> Result<(Task, TaskComment)> {
        self.send_chat_message_with_invocation(thread_id, body, None)
    }

    /// Like [`Self::send_chat_message`], optionally storing `invocation` on the comment.
    pub fn send_chat_message_with_invocation(
        &self,
        thread_id: &TaskId,
        body: &str,
        invocation: Option<&SlashInvocation>,
    ) -> Result<(Task, TaskComment)> {
        let invocation_json = serialize_invocation(invocation)?;
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let thread = get_task(&tx, thread_id)?;
        if thread.kind != TaskKind::Chat {
            return Err(StoreError::Invalid(
                "That task is not a chat thread.".into(),
            ));
        }
        let Some(agent_id) = &thread.assignee_agent_id else {
            return Err(StoreError::Invalid(
                "This chat thread has no assistant.".into(),
            ));
        };
        ensure_active_independent_agent(&tx, agent_id)?;
        if thread.status.is_closed() {
            return Err(StoreError::Invalid(
                "This chat is archived. Reopen it to continue chatting.".into(),
            ));
        }
        let comment = TaskComment {
            id: CommentId::new(),
            task_id: thread_id.clone(),
            author: Actor::User,
            body: body.to_owned(),
            invocation: invocation.cloned(),
            created_at: now,
        };
        tx.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at, invocation_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                comment.id.as_str(),
                thread_id.as_str(),
                Actor::User.to_string(),
                comment.body,
                now,
                invocation_json,
            ],
        )?;
        tx.execute(
            "UPDATE tasks SET last_message_at = ?2, updated_at = ?2 WHERE id = ?1",
            params![thread_id.as_str(), now],
        )?;
        insert_activity(
            &tx,
            &Actor::User,
            "comment.created",
            "task",
            thread_id.as_str(),
            json!({"comment_id": comment.id}),
            now,
        )?;
        insert_wakeup(&tx, agent_id, Some(thread_id), WakeReason::Comment, now)?;
        super::inbox::close_open_questions_for_task(&tx, thread_id, now)?;
        let updated = get_task(&tx, thread_id)?;
        tx.commit()?;
        Ok((updated, comment))
    }

    /// Renames or archives/reopens a chat thread. Reopening sets status back to `in_progress`
    /// without waking the assistant until the owner sends a message.
    pub fn update_chat_thread(
        &self,
        thread_id: &TaskId,
        title: Option<&str>,
        archived: Option<bool>,
    ) -> Result<(Task, Task)> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = get_task(&tx, thread_id)?;
        if before.kind != TaskKind::Chat {
            return Err(StoreError::Invalid(
                "That task is not a chat thread.".into(),
            ));
        }
        let next_title = title
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| before.title.clone());
        let next_status = match archived {
            Some(true) => TaskStatus::Done,
            Some(false) => TaskStatus::InProgress,
            None => before.status,
        };
        tx.execute(
            "UPDATE tasks
             SET title = ?2,
                 status = ?3,
                 status_version = status_version + (status <> ?3),
                 updated_at = ?4
             WHERE id = ?1",
            params![thread_id.as_str(), next_title, enum_str(&next_status), now,],
        )?;
        if next_status == TaskStatus::Done {
            tx.execute(
                "UPDATE wakeups SET status = 'done', updated_at = ?2
                 WHERE task_id = ?1 AND status = 'pending'",
                params![thread_id.as_str(), now],
            )?;
        }
        let after = get_task(&tx, thread_id)?;
        let mut changes = serde_json::Map::new();
        if before.title != after.title {
            changes.insert(
                "title".into(),
                json!({"from": before.title, "to": after.title}),
            );
        }
        if before.status != after.status {
            changes.insert(
                "status".into(),
                json!({"from": before.status, "to": after.status}),
            );
        }
        insert_activity(
            &tx,
            &Actor::User,
            "task.updated",
            "task",
            thread_id.as_str(),
            changes.into(),
            now,
        )?;
        super::inbox::sync_task_inbox(&tx, Some(&before), &after, &Actor::User, now)?;
        tx.commit()?;
        Ok((before, after))
    }

    /// Promotes a chat turn into a real `TaskKind::Work` task linked back via
    /// `promoted_from_task_id`, leaving the chat thread open and untouched.
    pub fn promote_chat_to_task(&self, thread_id: &TaskId, mut new: NewTask) -> Result<Task> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let thread = get_task(&tx, thread_id)?;
        if thread.kind != TaskKind::Chat {
            return Err(StoreError::Invalid(
                "Only a chat thread can be promoted to a task.".into(),
            ));
        }
        new.kind = TaskKind::Work;
        let id = insert_task_bundle(&tx, &new, None, now)?;
        tx.execute(
            "UPDATE tasks SET promoted_from_task_id = ?2 WHERE id = ?1",
            params![id.as_str(), thread_id.as_str()],
        )?;
        let task = get_task(&tx, &id)?;
        tx.commit()?;
        Ok(task)
    }
}

fn latest_thread_preview(conn: &Connection, thread_id: &TaskId) -> Result<String> {
    let comment: Option<(i64, String)> = conn
        .query_row(
            "SELECT created_at, body FROM task_comments
             WHERE task_id = ?1 AND author != 'system'
             ORDER BY created_at DESC, id DESC LIMIT 1",
            [thread_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let run_reply: Option<(i64, String)> = conn
        .query_row(
            "SELECT COALESCE(finished_at, updated_at), result_text FROM runs
             WHERE task_id = ?1 AND status = 'succeeded'
               AND TRIM(COALESCE(result_text, ''), ' ' || char(9, 10, 13)) <> ''
             ORDER BY COALESCE(finished_at, updated_at) DESC, id DESC LIMIT 1",
            [thread_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let chosen = match (comment, run_reply) {
        (Some((ct, cb)), Some((rt, rb))) => {
            if rt >= ct {
                Some(rb)
            } else {
                Some(cb)
            }
        }
        (Some((_, cb)), None) => Some(cb),
        (None, Some((_, rb))) => Some(rb),
        (None, None) => None,
    };
    let Some(text) = chosen else {
        return Ok(String::new());
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    Ok(truncate_one_line(line, PREVIEW_MAX_CHARS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company::runs::RunFinish;
    use crate::company::tasks::{TaskFilter, TaskPatch, tests::new_task};
    use crate::company::tests::{company_db, new_agent};
    use zerohead_core::RunStatus;

    fn independent_agent(db: &CompanyDb, name: &str) -> zerohead_core::Agent {
        let mut agent = new_agent(name, None);
        agent.independent = true;
        db.create_agent(agent).unwrap()
    }

    #[test]
    fn create_chat_thread_refuses_team_and_archived_agents() {
        let (_dir, db) = company_db();
        let team_agent = db.create_agent(new_agent("Ada", None)).unwrap();
        let err = db
            .create_chat_thread(&team_agent.id, "Hello", None)
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err}");

        let assistant = independent_agent(&db, "Bo");
        db.archive_agent(&assistant.id).unwrap();
        let err = db
            .create_chat_thread(&assistant.id, "Hello", None)
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err}");
    }

    #[test]
    fn list_tasks_excludes_chat_by_default_and_includes_when_asked() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        db.create_task(new_task("Regular work", Some(&assistant.id)))
            .unwrap();
        let (thread, comment) = db
            .create_chat_thread(&assistant.id, "First line of chat\nSecond line", None)
            .unwrap();
        assert_eq!(thread.kind, TaskKind::Chat);
        assert_eq!(thread.status, TaskStatus::InProgress);
        assert_eq!(thread.title, "First line of chat");
        assert!(thread.last_message_at.is_some());
        assert_eq!(comment.body, "First line of chat\nSecond line");

        let default_tasks = db.list_tasks(&TaskFilter::default()).unwrap();
        assert_eq!(default_tasks.len(), 1);
        assert_eq!(default_tasks[0].title, "Regular work");

        let chat_only = db
            .list_tasks(&TaskFilter {
                kind: Some(TaskKind::Chat),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(chat_only.len(), 1);
        assert_eq!(chat_only[0].id, thread.id);

        let all_tasks = db
            .list_tasks(&TaskFilter {
                include_chat: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(all_tasks.len(), 2);
    }

    #[test]
    fn auto_done_task_never_closes_chat_threads() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let (thread, _) = db
            .create_chat_thread(&assistant.id, "Hey Bo", Some("Daily check"))
            .unwrap();
        let wakeups = db.pending_wakeups().unwrap();
        assert_eq!(wakeups.len(), 1);
        let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
        let finished = db
            .finish_run(
                &run.id,
                RunFinish {
                    status: RunStatus::Succeeded,
                    exit_code: Some(0),
                    error: None,
                    result_text: Some("Morning! Ready when you are.".into()),
                },
            )
            .unwrap();
        let auto = db.auto_done_task(&finished).unwrap();
        assert!(auto.is_none(), "chat threads must never be auto-closed");
        let refreshed = db.get_task(&thread.id).unwrap();
        assert_eq!(refreshed.status, TaskStatus::InProgress);
    }

    #[test]
    fn send_message_updates_last_message_at_and_coalesces_wakeups() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let (thread, _) = db
            .create_chat_thread(&assistant.id, "Message 1", None)
            .unwrap();
        // Sending two more messages while wakeup is pending coalesces into one pending wakeup.
        let (t2, c2) = db.send_chat_message(&thread.id, "Message 2").unwrap();
        let (t3, c3) = db.send_chat_message(&thread.id, "Message 3").unwrap();
        assert!(t3.last_message_at >= t2.last_message_at);
        let comments = db.list_comments(&thread.id).unwrap();
        assert_eq!(comments.len(), 3);
        assert_eq!(comments[1].id, c2.id);
        assert_eq!(comments[2].id, c3.id);

        let wakeups = db.pending_wakeups().unwrap();
        assert_eq!(wakeups.len(), 1, "rapid messages coalesce into one wakeup");
        let run = db.claim_wakeup(&wakeups[0]).unwrap();
        assert!(run.is_some());
        assert!(db.pending_wakeups().unwrap().is_empty());
    }

    #[test]
    fn update_thread_archives_and_reopens_without_waking() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let (thread, _) = db.create_chat_thread(&assistant.id, "Start", None).unwrap();
        // Consume initial wakeup.
        let wakeups = db.pending_wakeups().unwrap();
        let run = db.claim_wakeup(&wakeups[0]).unwrap().unwrap();
        db.finish_run(
            &run.id,
            RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: Some("Hi!".into()),
            },
        )
        .unwrap();

        let (_, archived) = db
            .update_chat_thread(&thread.id, Some("Renamed"), Some(true))
            .unwrap();
        assert_eq!(archived.title, "Renamed");
        assert_eq!(archived.status, TaskStatus::Done);
        assert!(
            db.list_chat_threads(Some(&assistant.id), false)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            db.list_chat_threads(Some(&assistant.id), true)
                .unwrap()
                .len(),
            1
        );

        let (_, reopened) = db
            .update_chat_thread(&thread.id, None, Some(false))
            .unwrap();
        assert_eq!(reopened.status, TaskStatus::InProgress);
        assert!(
            db.pending_wakeups().unwrap().is_empty(),
            "reopening must not wake the assistant"
        );
    }

    #[test]
    fn promote_to_task_creates_linked_work_task_leaving_chat_open() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let worker = db.create_agent(new_agent("Ada", None)).unwrap();
        let (thread, _) = db
            .create_chat_thread(&assistant.id, "Let's ship v2", None)
            .unwrap();
        let mut work = new_task("Ship v2", Some(&worker.id));
        work.description = "Promoted from chat".into();
        let created = db.promote_chat_to_task(&thread.id, work).unwrap();
        assert_eq!(created.kind, TaskKind::Work);
        assert_eq!(created.promoted_from_task_id.as_ref(), Some(&thread.id));

        let chat_after = db.get_task(&thread.id).unwrap();
        assert_eq!(chat_after.status, TaskStatus::InProgress);
        assert_eq!(chat_after.kind, TaskKind::Chat);
    }

    #[test]
    fn chat_invariants_refuse_team_parent_and_blockers() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let work = db.create_task(new_task("Blocker", None)).unwrap();
        let (thread, _) = db.create_chat_thread(&assistant.id, "Hello", None).unwrap();
        let err = db
            .update_task(
                &thread.id,
                TaskPatch {
                    parent_task_id: Some(Some(work.id.clone())),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)));

        let err = db
            .update_task(
                &thread.id,
                TaskPatch {
                    blocked_by: Some(vec![work.id]),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)));

        // Direct create_task with TaskKind::Chat enforces chat invariants too.
        let worker = db.create_agent(new_agent("Ada", None)).unwrap();
        let mut invalid_chat = new_task("Bad chat", Some(&worker.id));
        invalid_chat.kind = TaskKind::Chat;
        assert!(matches!(
            db.create_task(invalid_chat),
            Err(StoreError::Invalid(_))
        ));

        let mut unassigned_chat = new_task("Orphan chat", None);
        unassigned_chat.kind = TaskKind::Chat;
        assert!(matches!(
            db.create_task(unassigned_chat),
            Err(StoreError::Invalid(_))
        ));
    }

    #[test]
    fn archiving_chat_thread_drops_its_pending_wakeups() {
        let (_dir, db) = company_db();
        let assistant = independent_agent(&db, "Bo");
        let (thread, _) = db
            .create_chat_thread(&assistant.id, "Draft something", None)
            .unwrap();
        assert_eq!(db.pending_wakeups().unwrap().len(), 1);

        let (_, archived) = db.update_chat_thread(&thread.id, None, Some(true)).unwrap();
        assert_eq!(archived.status, TaskStatus::Done);
        assert!(
            db.pending_wakeups().unwrap().is_empty(),
            "archiving a chat marks its pending wakeups done"
        );
    }
}
