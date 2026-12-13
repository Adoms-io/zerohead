//! Tasks, their blockers and their comments.

use std::collections::{HashMap, HashSet};

use rusqlite::{
    Connection, OptionalExtension, Row, ToSql, Transaction, TransactionBehavior, params,
};
use serde_json::json;
use zerohead_core::{
    ActivityId, Actor, AgentId, CommentId, ProjectId, Run, RunId, Task, TaskComment, TaskId,
    TaskKind, TaskPriority, TaskStatus, TaskWorktree, TeamId, WakeReason, WakeupId, WorkspaceMode,
    enum_str, now_ms, parse_enum,
};

use super::{CompanyDb, get_actor};
use crate::db::{bad_value, get_enum, get_id, get_opt_id};
use crate::{Result, StoreError};

/// The engine's note on a task it marked done after a run. The app and the terminal say it as
/// it is (`web/src/lib/whatHappened.ts`, `crates/tui/src/what_happened.rs`).
pub const AUTO_DONE_NOTE: &str = "Marked done: the run finished and nothing was left to do.";

/// What `create_task` needs.
#[derive(Debug, Clone)]
pub struct NewTask {
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub kind: TaskKind,
    pub priority: TaskPriority,
    pub project_id: Option<ProjectId>,
    pub assignee_agent_id: Option<AgentId>,
    /// A team instead of an agent (`plan/22` milestone 3); never both.
    pub assignee_team_id: Option<TeamId>,
    pub parent_task_id: Option<TaskId>,
    pub created_by: Actor,
    pub blocked_by: Vec<TaskId>,
    pub workspace_mode: Option<WorkspaceMode>,
}

/// Changes to a task. `None` leaves a field alone; for the fields that can be cleared,
/// `Some(None)` clears them.
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub project_id: Option<Option<ProjectId>>,
    pub assignee_agent_id: Option<Option<AgentId>>,
    /// An agent and a team are never both: setting one clears the other. `Some(None)` takes the
    /// task from its team.
    pub assignee_team_id: Option<Option<TeamId>>,
    pub parent_task_id: Option<Option<TaskId>>,
    /// Replaces the whole list of blockers.
    pub blocked_by: Option<Vec<TaskId>>,
    pub workspace_mode: Option<Option<WorkspaceMode>>,
}

/// Which tasks `list_tasks` returns. Empty means all non-chat tasks.
#[derive(Debug, Clone, Default)]
pub struct TaskFilter {
    pub status: Option<TaskStatus>,
    pub assignee_agent_id: Option<AgentId>,
    pub project_id: Option<ProjectId>,
    /// Only the tasks this routine made.
    pub routine_id: Option<zerohead_core::RoutineId>,
    /// Filter to one task kind. When `None` and `include_chat` is false, `TaskKind::Chat` is excluded.
    pub kind: Option<TaskKind>,
    /// Include `TaskKind::Chat` threads when `kind` is `None`.
    pub include_chat: bool,
}

impl CompanyDb {
    /// Creates a task and records its activity and assignment wakeup atomically.
    pub fn create_task_with_side_effects(&self, new: NewTask) -> Result<Task> {
        self.create_task_bundle(new, None)
    }

    pub fn create_task_with_tool_activity(&self, new: NewTask, run_id: &RunId) -> Result<Task> {
        self.create_task_bundle(new, Some(run_id))
    }

    fn create_task_bundle(&self, new: NewTask, tool_run: Option<&RunId>) -> Result<Task> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = insert_task_bundle(&tx, &new, tool_run, now_ms())?;
        let task = get_task(&tx, &id)?;
        tx.commit()?;
        Ok(task)
    }

    /// Creates the task with the company's next number.
    pub fn create_task(&self, new: NewTask) -> Result<Task> {
        let id = TaskId::new();
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if new.assignee_agent_id.is_some() && new.assignee_team_id.is_some() {
            return Err(StoreError::Invalid(
                "A task goes to an agent or to a team, not both.".into(),
            ));
        }
        let asked = match &new.assignee_team_id {
            Some(team) => super::teams::agent_to_ask(&tx, team)?,
            None => None,
        };
        tx.execute(
            "INSERT INTO tasks (id, number, title, description, status, kind, priority,
                 project_id, assignee_agent_id, parent_task_id, created_by, created_at, updated_at,
                 assignee_team_id, asked_agent_id, last_message_at, workspace_mode)
             VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM tasks), ?2, ?3, ?4, ?5, ?6,
                 ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?11, ?14)",
            params![
                id.as_str(),
                new.title,
                new.description,
                enum_str(&new.status),
                enum_str(&new.kind),
                enum_str(&new.priority),
                new.project_id.as_ref().map(ProjectId::as_str),
                new.assignee_agent_id.as_ref().map(AgentId::as_str),
                new.parent_task_id.as_ref().map(TaskId::as_str),
                new.created_by.to_string(),
                now,
                new.assignee_team_id.as_ref().map(TeamId::as_str),
                asked.as_ref().map(AgentId::as_str),
                new.workspace_mode.as_ref().map(enum_str),
            ],
        )?;
        set_blockers(&tx, &id, &new.blocked_by, now)?;
        let created = get_task(&tx, &id)?;
        super::assistants::validate_chat_invariant(&tx, &created)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn get_task(&self, id: &TaskId) -> Result<Task> {
        get_task(&self.conn(), id)
    }

    /// Tasks in number order. Excludes `TaskKind::Chat` unless `filter.kind == Some(TaskKind::Chat)`
    /// or `filter.include_chat` is true.
    pub fn list_tasks(&self, filter: &TaskFilter) -> Result<Vec<Task>> {
        let status = filter.status.as_ref().map(enum_str);
        let assignee = filter.assignee_agent_id.as_ref().map(AgentId::as_str);
        let project = filter.project_id.as_ref().map(ProjectId::as_str);
        let routine = filter.routine_id.as_ref().map(|id| id.as_str());
        let kind = filter.kind.as_ref().map(enum_str);
        let include_chat = i64::from(filter.include_chat || filter.kind == Some(TaskKind::Chat));
        select_tasks(
            &self.conn(),
            "WHERE (?1 IS NULL OR status = ?1)
               AND (?2 IS NULL OR assignee_agent_id = ?2)
               AND (?3 IS NULL OR project_id = ?3)
               AND (?4 IS NULL OR routine_id = ?4)
               AND (?5 IS NULL OR kind = ?5)
               AND (?6 = 1 OR kind != 'chat')
             ORDER BY number",
            params![status, assignee, project, routine, kind, include_chat],
        )
    }

    /// The tasks that block `id`, closed ones included.
    pub fn blockers_of(&self, id: &TaskId) -> Result<Vec<Task>> {
        select_tasks(
            &self.conn(),
            "WHERE id IN (SELECT blocked_by_task_id FROM task_blockers WHERE task_id = ?1)
             ORDER BY number",
            params![id.as_str()],
        )
    }

    /// Checks that setting `task_id`'s blockers to `blocked_by` introduces no self-loop or
    /// direct/transitive blocker cycle.
    pub fn check_blocker_acyclic(&self, task_id: &TaskId, blocked_by: &[TaskId]) -> Result<()> {
        check_blocker_acyclic(&self.conn(), task_id, blocked_by)
    }

    /// Applies the patch in one transaction and returns the task before and after.
    /// `status_version` goes up when the status changes.
    pub fn update_task(&self, id: &TaskId, patch: TaskPatch) -> Result<(Task, Task)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = update_task_inner(&tx, id, patch)?;
        tx.commit()?;
        Ok(result)
    }

    /// Updates a task and atomically records its activity and assignment wakeup.
    pub fn update_task_with_side_effects(
        &self,
        id: &TaskId,
        patch: TaskPatch,
        actor: &Actor,
    ) -> Result<(Task, Task)> {
        self.update_task_bundle(id, patch, actor, None)
    }

    pub fn update_task_with_tool_activity(
        &self,
        id: &TaskId,
        patch: TaskPatch,
        actor: &Actor,
        run_id: &RunId,
    ) -> Result<(Task, Task)> {
        self.update_task_bundle(id, patch, actor, Some(("task_set_status", run_id)))
    }

    pub fn update_task_with_named_tool_activity(
        &self,
        id: &TaskId,
        patch: TaskPatch,
        actor: &Actor,
        run_id: &RunId,
        tool_name: &str,
    ) -> Result<(Task, Task)> {
        self.update_task_bundle(id, patch, actor, Some((tool_name, run_id)))
    }

    fn update_task_bundle(
        &self,
        id: &TaskId,
        patch: TaskPatch,
        actor: &Actor,
        tool_run: Option<(&str, &RunId)>,
    ) -> Result<(Task, Task)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (before, after) = update_task_inner(&tx, id, patch)?;
        let mut changes = serde_json::Map::new();
        if before.status != after.status {
            changes.insert(
                "status".into(),
                json!({"from": before.status, "to": after.status}),
            );
        }
        if before.assignee_agent_id != after.assignee_agent_id {
            changes.insert(
                "assignee_agent_id".into(),
                json!({"from": before.assignee_agent_id, "to": after.assignee_agent_id}),
            );
        }
        if before.assignee_team_id != after.assignee_team_id {
            changes.insert(
                "assignee_team_id".into(),
                json!({"from": before.assignee_team_id, "to": after.assignee_team_id}),
            );
        }
        let now = now_ms();
        insert_activity(
            &tx,
            actor,
            "task.updated",
            "task",
            id.as_str(),
            changes.into(),
            now,
        )?;
        if let Some((tool_name, run_id)) = tool_run {
            insert_activity(
                &tx,
                actor,
                &format!("tool.{tool_name}"),
                "task",
                id.as_str(),
                json!({"run_id": run_id, "ok": true, "error": null}),
                now,
            )?;
        }
        if before.assignee_agent_id != after.assignee_agent_id
            && let Some(agent) = &after.assignee_agent_id
            && actor.agent_id() != Some(agent)
        {
            insert_wakeup(&tx, agent, Some(id), WakeReason::Assignment, now)?;
        }
        if before.assignee_team_id != after.assignee_team_id
            && let Some(agent) = &after.asked_agent_id
            && actor.agent_id() != Some(agent)
        {
            insert_wakeup(&tx, agent, Some(id), WakeReason::Assignment, now)?;
        }
        if actor == &Actor::User
            && before.status.is_closed()
            && !after.status.is_closed()
            && let Some(agent) = &after.assignee_agent_id
        {
            insert_wakeup(&tx, agent, Some(id), WakeReason::Reopened, now)?;
        }
        emit_closure_wakeups(&tx, &before, &after, actor, now)?;
        super::inbox::sync_task_inbox(&tx, Some(&before), &after, actor, now)?;
        tx.commit()?;
        Ok((before, after))
    }

    /// The asked agent's run on a team's task ended: the ask is spent, so the task waits for the
    /// owner from now on (`plan/22` milestone 3). `true` when it changed.
    pub fn release_ask(&self, task_id: &TaskId, agent_id: &AgentId) -> Result<bool> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE tasks SET asked_agent_id = NULL, updated_at = ?3
             WHERE id = ?1 AND asked_agent_id = ?2 AND assignee_team_id IS NOT NULL",
            params![task_id.as_str(), agent_id.as_str(), now],
        )?;
        if changed == 1 {
            super::inbox::sync_team_task_inbox_by_id(&tx, task_id, now)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Marks a succeeded run's task done when nothing is pending (`plan/05` §7), in one
    /// transaction: the task is still the run's agent's and open (`backlog`, `todo` or
    /// `in_progress`), the owner did not set its status since the run was made, and it has no
    /// pending approval, open blocker, open child, pending or claimed wakeup of that agent, and
    /// is not an introduction whose agent has no instructions yet, nor has a trigger's note added
    /// since the run was made (the agent has not read it), nor has another run that was made at
    /// or after this one or is still going (only the newest run closes its task). A tie on
    /// `created_at` (`>=`) keeps the task open on purpose. Writes `task.auto_done` and
    /// the engine's note as a comment; wakes nobody. `None` when anything kept the task open.
    pub fn auto_done_task(&self, run: &Run) -> Result<Option<(Task, TaskComment)>> {
        let Some(task_id) = &run.task_id else {
            return Ok(None);
        };
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let nothing_pending = tx
            .query_row(
                "SELECT 1 FROM tasks t
                 WHERE t.id = ?1 AND t.assignee_agent_id = ?2
                   AND t.kind != 'chat'
                   AND t.status IN ('backlog', 'todo', 'in_progress')
                   AND NOT EXISTS (SELECT 1 FROM activity
                       WHERE entity_type = 'task' AND entity_id = t.id AND actor = ?3
                         AND action = 'task.updated' AND created_at >= ?4
                         AND json_extract(details, '$.status') IS NOT NULL)
                   AND NOT EXISTS (SELECT 1 FROM approvals
                       WHERE task_id = t.id AND status = 'pending')
                   AND NOT EXISTS (SELECT 1 FROM task_blockers b
                       JOIN tasks o ON o.id = b.blocked_by_task_id
                       WHERE b.task_id = t.id AND o.status NOT IN ('done', 'cancelled'))
                   AND NOT EXISTS (SELECT 1 FROM tasks c
                       WHERE c.parent_task_id = t.id AND c.status NOT IN ('done', 'cancelled'))
                   AND NOT EXISTS (SELECT 1 FROM wakeups w
                       WHERE w.agent_id = ?2 AND w.task_id = t.id
                         AND w.status IN ('pending', 'claimed'))
                   AND NOT EXISTS (SELECT 1 FROM agents a
                       WHERE a.intro_task_id = t.id AND trim(a.instructions) = '')
                   AND NOT EXISTS (SELECT 1 FROM trigger_events
                       WHERE task_id = t.id AND outcome = 'added_to_task' AND handled_at >= ?4)
                   AND NOT EXISTS (SELECT 1 FROM runs r
                       WHERE r.task_id = t.id AND r.id != ?5
                         AND (r.created_at >= ?4 OR r.finished_at IS NULL))",
                params![
                    task_id.as_str(),
                    run.agent_id.as_str(),
                    Actor::User.to_string(),
                    run.created_at,
                    run.id.as_str()
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !nothing_pending {
            return Ok(None);
        }
        let patch = TaskPatch {
            status: Some(TaskStatus::Done),
            ..TaskPatch::default()
        };
        let (before, task) = update_task_inner(&tx, task_id, patch)?;
        // After the run's end, so "What happened" never puts the note above it.
        let now = now_ms().max(run.finished_at.map_or(0, |finished| finished + 1));
        insert_activity(
            &tx,
            &Actor::System,
            "task.auto_done",
            "task",
            task_id.as_str(),
            json!({"run_id": run.id, "status": {"from": before.status, "to": task.status}}),
            now,
        )?;
        let comment = TaskComment {
            id: CommentId::new(),
            task_id: task_id.clone(),
            author: Actor::System,
            body: AUTO_DONE_NOTE.to_owned(),
            created_at: now,
        };
        tx.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![comment.id.as_str(), task_id.as_str(), Actor::System.to_string(), comment.body, now],
        )?;
        insert_activity(
            &tx,
            &Actor::System,
            "comment.created",
            "task",
            task_id.as_str(),
            json!({"comment_id": comment.id}),
            now,
        )?;
        emit_closure_wakeups(
            &tx,
            &before,
            &task,
            &Actor::Agent(run.agent_id.clone()),
            now,
        )?;
        super::inbox::sync_task_inbox(&tx, Some(&before), &task, &Actor::System, now)?;
        tx.commit()?;
        Ok(Some((task, comment)))
    }

    /// Adds a comment and atomically records its activity and eligible wakeup.
    pub fn add_comment_with_side_effects(
        &self,
        task_id: &TaskId,
        actor: &Actor,
        body: &str,
    ) -> Result<TaskComment> {
        Ok(self.add_comment_bundle(task_id, actor, body, None)?.0)
    }

    /// Like [`Self::add_comment_with_side_effects`], also returning any propagated reply to an
    /// employee's waiting task when a manager answers a `report_up` task.
    pub fn add_comment_with_report_reply(
        &self,
        task_id: &TaskId,
        actor: &Actor,
        body: &str,
        tool_run: Option<&RunId>,
    ) -> Result<(TaskComment, Option<super::ReportReplyPropagation>)> {
        self.add_comment_bundle(task_id, actor, body, tool_run)
    }

    pub fn add_comment_with_tool_activity(
        &self,
        task_id: &TaskId,
        actor: &Actor,
        body: &str,
        run_id: &RunId,
    ) -> Result<TaskComment> {
        Ok(self
            .add_comment_bundle(task_id, actor, body, Some(run_id))?
            .0)
    }

    fn add_comment_bundle(
        &self,
        task_id: &TaskId,
        actor: &Actor,
        body: &str,
        tool_run: Option<&RunId>,
    ) -> Result<(TaskComment, Option<super::ReportReplyPropagation>)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let task = get_task(&tx, task_id)?;
        let comment = TaskComment {
            id: CommentId::new(),
            task_id: task_id.clone(),
            author: actor.clone(),
            body: body.to_owned(),
            created_at: now_ms(),
        };
        tx.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![comment.id.as_str(), task_id.as_str(), actor.to_string(), body, comment.created_at],
        )?;
        if task.kind == TaskKind::Chat {
            tx.execute(
                "UPDATE tasks SET last_message_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![task_id.as_str(), comment.created_at],
            )?;
        }
        insert_activity(
            &tx,
            actor,
            "comment.created",
            "task",
            task_id.as_str(),
            json!({"comment_id": comment.id}),
            comment.created_at,
        )?;
        if let Some(run_id) = tool_run {
            insert_activity(
                &tx,
                actor,
                "tool.task_comment",
                "task",
                task_id.as_str(),
                json!({"run_id": run_id, "ok": true, "error": null}),
                comment.created_at,
            )?;
        }
        if !matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled)
            && actor != &Actor::System
            && let Some(agent) = &task.assignee_agent_id
            && actor.agent_id() != Some(agent)
        {
            insert_wakeup(
                &tx,
                agent,
                Some(task_id),
                WakeReason::Comment,
                comment.created_at,
            )?;
        }
        if actor == &Actor::User {
            super::inbox::close_open_questions_for_task(&tx, task_id, comment.created_at)?;
        }
        let propagated = super::inbox::handle_report_task_comment(
            &tx,
            task_id,
            actor,
            body,
            comment.created_at,
        )?;
        tx.commit()?;
        Ok((comment, propagated))
    }
    /// Checks the task out for a run. One atomic update that only succeeds while nobody else has
    /// it, so `false` means another run holds the task.
    pub fn checkout_task(&self, id: &TaskId, run_id: &RunId) -> Result<bool> {
        Ok(checkout(&self.conn(), id, run_id)?)
    }

    /// Releases whatever the run had checked out.
    pub fn release_checkout(&self, run_id: &RunId) -> Result<()> {
        self.conn().execute(
            "UPDATE tasks SET checkout_run_id = NULL, updated_at = ?2 WHERE checkout_run_id = ?1",
            params![run_id.as_str(), now_ms()],
        )?;
        Ok(())
    }

    // Comments

    pub fn add_comment(&self, task_id: &TaskId, author: &Actor, body: &str) -> Result<TaskComment> {
        let comment = TaskComment {
            id: CommentId::new(),
            task_id: task_id.clone(),
            author: author.clone(),
            body: body.to_owned(),
            created_at: now_ms(),
        };
        self.conn().execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                comment.id.as_str(),
                comment.task_id.as_str(),
                comment.author.to_string(),
                comment.body,
                comment.created_at,
            ],
        )?;
        Ok(comment)
    }

    /// A task's comments, oldest first.
    pub fn list_comments(&self, task_id: &TaskId) -> Result<Vec<TaskComment>> {
        let conn = self.conn();
        let mut statement =
            conn.prepare("SELECT * FROM task_comments WHERE task_id = ?1 ORDER BY id")?;
        let comments = statement.query_map([task_id.as_str()], comment_from_row)?;
        Ok(comments.collect::<rusqlite::Result<_>>()?)
    }
}

/// Inserts a task with its blockers, its activity and its assignee's `assignment` wakeup, inside
/// the caller's transaction. Triggers use it too (`triggers.rs`), so a task a trigger makes wakes
/// its agent exactly as any other task does.
pub(super) fn insert_task_bundle(
    tx: &Transaction<'_>,
    new: &NewTask,
    tool_run: Option<&RunId>,
    now: i64,
) -> Result<TaskId> {
    let id = TaskId::new();
    if new.assignee_agent_id.is_some() && new.assignee_team_id.is_some() {
        return Err(StoreError::Invalid(
            "A task goes to an agent or to a team, not both.".into(),
        ));
    }
    let asked = match &new.assignee_team_id {
        Some(team) => super::teams::agent_to_ask(tx, team)?,
        None => None,
    };
    tx.execute(
        "INSERT INTO tasks (id, number, title, description, status, kind, priority,
             project_id, assignee_agent_id, parent_task_id, created_by, created_at, updated_at,
             assignee_team_id, asked_agent_id, last_message_at, workspace_mode)
         VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM tasks), ?2, ?3, ?4, ?5, ?6,
             ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?11, ?14)",
        params![
            id.as_str(),
            new.title,
            new.description,
            enum_str(&new.status),
            enum_str(&new.kind),
            enum_str(&new.priority),
            new.project_id.as_ref().map(ProjectId::as_str),
            new.assignee_agent_id.as_ref().map(AgentId::as_str),
            new.parent_task_id.as_ref().map(TaskId::as_str),
            new.created_by.to_string(),
            now,
            new.assignee_team_id.as_ref().map(TeamId::as_str),
            asked.as_ref().map(AgentId::as_str),
            new.workspace_mode.as_ref().map(enum_str),
        ],
    )?;
    set_blockers(tx, &id, &new.blocked_by, now)?;
    insert_activity(
        tx,
        &new.created_by,
        "task.created",
        "task",
        id.as_str(),
        json!({"title": new.title, "assignee_agent_id": new.assignee_agent_id,
               "assignee_team_id": new.assignee_team_id}),
        now,
    )?;
    if let Some(run_id) = tool_run
        && let Some(agent_id) = new.created_by.agent_id()
    {
        insert_activity(
            tx,
            &new.created_by,
            "tool.task_create",
            "agent",
            agent_id.as_str(),
            json!({"run_id": run_id, "ok": true, "error": null}),
            now,
        )?;
    }
    if let Some(agent) = &new.assignee_agent_id
        && new.created_by.agent_id() != Some(agent)
    {
        insert_wakeup(tx, agent, Some(&id), WakeReason::Assignment, now)?;
    }
    // A team's task wakes the agent above once, to pick a member; nobody when there is none
    // or when that agent created the task itself.
    if let Some(agent) = &asked
        && new.created_by.agent_id() != Some(agent)
    {
        insert_wakeup(tx, agent, Some(&id), WakeReason::Assignment, now)?;
    }
    let created = get_task(tx, &id)?;
    super::assistants::validate_chat_invariant(tx, &created)?;
    super::inbox::sync_task_inbox(tx, None, &created, &new.created_by, now)?;
    Ok(id)
}

pub(super) fn update_task_inner(
    tx: &Transaction<'_>,
    id: &TaskId,
    patch: TaskPatch,
) -> Result<(Task, Task)> {
    let now = now_ms();
    let before = get_task(tx, id)?;
    let mut after = before.clone();
    if let Some(title) = patch.title {
        after.title = title;
    }
    if let Some(description) = patch.description {
        after.description = description;
    }
    if let Some(status) = patch.status {
        after.status = status;
    }
    if let Some(priority) = patch.priority {
        after.priority = priority;
    }
    if let Some(project_id) = patch.project_id {
        after.project_id = project_id;
    }
    if matches!(
        (&patch.assignee_agent_id, &patch.assignee_team_id),
        (Some(Some(_)), Some(Some(_)))
    ) {
        return Err(StoreError::Invalid(
            "A task goes to an agent or to a team, not both.".into(),
        ));
    }
    if let Some(assignee) = patch.assignee_agent_id {
        if assignee.is_some() {
            after.assignee_team_id = None;
        }
        after.assignee_agent_id = assignee;
    }
    if let Some(team) = patch.assignee_team_id {
        if team.is_some() {
            after.assignee_agent_id = None;
        }
        after.assignee_team_id = team;
    }
    // A new team is a new assignment: its agent above is asked once. The same team again is
    // not, and a task that leaves its team leaves its ask behind.
    if after.assignee_team_id != before.assignee_team_id {
        after.asked_agent_id = match &after.assignee_team_id {
            Some(team) => super::teams::agent_to_ask(tx, team)?,
            None => None,
        };
    }
    if let Some(parent) = patch.parent_task_id {
        after.parent_task_id = parent;
    }
    if let Some(blocked_by) = &patch.blocked_by {
        after.blocked_by = blocked_by.clone();
    }
    if let Some(workspace_mode) = patch.workspace_mode {
        if before.worktree.is_some() && workspace_mode != before.workspace_mode {
            return Err(StoreError::Conflict(
                "Workspace mode is locked once a task worktree has been created.".into(),
            ));
        }
        after.workspace_mode = workspace_mode;
    }
    super::assistants::validate_chat_invariant(tx, &after)?;
    tx.execute(
        "UPDATE tasks SET title = ?2, description = ?3, status = ?4, priority = ?5,
             project_id = ?6, assignee_agent_id = ?7, parent_task_id = ?8,
             assignee_team_id = ?10, asked_agent_id = ?11, workspace_mode = ?12,
             status_version = status_version + (status <> ?4), updated_at = ?9 WHERE id = ?1",
        params![
            id.as_str(),
            after.title,
            after.description,
            enum_str(&after.status),
            enum_str(&after.priority),
            after.project_id.as_ref().map(ProjectId::as_str),
            after.assignee_agent_id.as_ref().map(AgentId::as_str),
            after.parent_task_id.as_ref().map(TaskId::as_str),
            now,
            after.assignee_team_id.as_ref().map(TeamId::as_str),
            after.asked_agent_id.as_ref().map(AgentId::as_str),
            after.workspace_mode.as_ref().map(enum_str),
        ],
    )?;
    if let Some(blocked_by) = &patch.blocked_by {
        set_blockers(tx, id, blocked_by, now)?;
    }
    let after = get_task(tx, id)?;
    Ok((before, after))
}

pub(super) fn insert_activity(
    conn: &Connection,
    actor: &Actor,
    action: &str,
    entity_type: &str,
    entity_id: &str,
    details: serde_json::Value,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            ActivityId::new().as_str(),
            actor.to_string(),
            action,
            entity_type,
            entity_id,
            details.to_string(),
            now
        ],
    )?;
    Ok(())
}

/// Adds a pending wakeup unless one for the same agent and task is pending already, or the
/// agent is archived or deleted: nothing ever wakes one of those.
pub(super) const INSERT_WAKEUP: &str =
    "INSERT INTO wakeups (id, agent_id, task_id, reason, created_at, updated_at)
     SELECT ?1, ?2, ?3, ?4, ?5, ?5
     WHERE EXISTS (SELECT 1 FROM agents
                   WHERE id = ?2 AND archived_at IS NULL AND deleted_at IS NULL)
     ON CONFLICT DO NOTHING";

pub(super) fn insert_wakeup(
    conn: &Connection,
    agent_id: &AgentId,
    task_id: Option<&TaskId>,
    reason: WakeReason,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        INSERT_WAKEUP,
        params![
            WakeupId::new().as_str(),
            agent_id.as_str(),
            task_id.map(TaskId::as_str),
            enum_str(&reason),
            now
        ],
    )?;
    Ok(())
}

pub(super) fn checkout(conn: &Connection, id: &TaskId, run_id: &RunId) -> rusqlite::Result<bool> {
    let updated = conn.execute(
        "UPDATE tasks SET checkout_run_id = ?2, updated_at = ?3
         WHERE id = ?1 AND checkout_run_id IS NULL",
        params![id.as_str(), run_id.as_str(), now_ms()],
    )?;
    Ok(updated == 1)
}

pub(super) fn get_task(conn: &Connection, id: &TaskId) -> Result<Task> {
    select_tasks(conn, "WHERE id = ?1", params![id.as_str()])?
        .pop()
        .ok_or_else(|| StoreError::NotFound(format!("task {id}")))
}

/// Runs `SELECT * FROM tasks <tail>` and fills in each task's blockers.
fn select_tasks(conn: &Connection, tail: &str, params: &[&dyn ToSql]) -> Result<Vec<Task>> {
    let mut statement = conn.prepare(&format!("SELECT * FROM tasks {tail}"))?;
    let mut tasks = statement
        .query_map(params, task_from_row)?
        .collect::<rusqlite::Result<Vec<Task>>>()?;

    // ponytail: reads every blocker row of the company; filter by task when companies get big.
    let mut statement =
        conn.prepare("SELECT task_id, blocked_by_task_id FROM task_blockers ORDER BY rowid")?;
    let mut blockers: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
    let rows = statement.query_map([], |row| {
        Ok((get_id(row, "task_id")?, get_id(row, "blocked_by_task_id")?))
    })?;
    for row in rows {
        let (task_id, blocked_by) = row?;
        blockers.entry(task_id).or_default().push(blocked_by);
    }
    for task in &mut tasks {
        task.blocked_by = blockers.remove(&task.id).unwrap_or_default();
    }

    let mut wt_stmt = conn.prepare("SELECT * FROM task_worktrees")?;
    let mut worktrees: HashMap<TaskId, TaskWorktree> = HashMap::new();
    let wt_rows = wt_stmt.query_map([], super::worktrees::worktree_from_row)?;
    for wt in wt_rows {
        let wt = wt?;
        worktrees.insert(wt.task_id.clone(), wt);
    }
    for task in &mut tasks {
        task.worktree = worktrees.remove(&task.id);
    }
    Ok(tasks)
}

/// Adds a pending wakeup unless one for the same agent and task is pending already, or the
/// agent is paused, archived, or deleted. Used for transactional closure wakeups (`Unblocked` and
/// `ChildrenDone`) so paused/archived agents are never woken.
const INSERT_ACTIVE_WAKEUP: &str =
    "INSERT INTO wakeups (id, agent_id, task_id, reason, created_at, updated_at)
     SELECT ?1, ?2, ?3, ?4, ?5, ?5
     WHERE EXISTS (SELECT 1 FROM agents
                   WHERE id = ?2
                     AND status = 'active'
                     AND archived_at IS NULL
                     AND deleted_at IS NULL)
     ON CONFLICT DO NOTHING";

fn insert_active_wakeup(
    conn: &Connection,
    agent_id: &AgentId,
    task_id: Option<&TaskId>,
    reason: WakeReason,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        INSERT_ACTIVE_WAKEUP,
        params![
            WakeupId::new().as_str(),
            agent_id.as_str(),
            task_id.map(TaskId::as_str),
            enum_str(&reason),
            now
        ],
    )?;
    Ok(())
}

struct WakeTargetRow {
    task_id: TaskId,
    assignee_agent_id: Option<AgentId>,
    assignee_team_id: Option<TeamId>,
    asked_agent_id: Option<AgentId>,
}

impl WakeTargetRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            task_id: get_id(row, "id")?,
            assignee_agent_id: get_opt_id(row, "assignee_agent_id")?,
            assignee_team_id: get_opt_id(row, "assignee_team_id")?,
            asked_agent_id: get_opt_id(row, "asked_agent_id")?,
        })
    }

    fn target_agent(self) -> Option<(TaskId, AgentId)> {
        let agent = self
            .assignee_agent_id
            .or_else(|| self.assignee_team_id.and(self.asked_agent_id))?;
        Some((self.task_id, agent))
    }
}

/// Emits deduplicated `WakeReason::Unblocked` and `WakeReason::ChildrenDone` wakeups inside the
/// same `IMMEDIATE` transaction that closes an open task (`Done` or `Cancelled`).
///
/// Safety invariants:
/// - Only fires on open -> closed transitions.
/// - Never wakes closed/cancelled target tasks or chat threads.
/// - Never wakes paused, archived, or deleted agents.
/// - Never self-wakes the finishing actor (`actor == Actor::Agent(target_agent_id)`).
/// - Deduplicates via `wakeups_one_pending` (`ON CONFLICT DO NOTHING`).
pub(super) fn emit_closure_wakeups(
    tx: &Transaction<'_>,
    before: &Task,
    after: &Task,
    actor: &Actor,
    now: i64,
) -> Result<()> {
    if before.status.is_closed() || !after.status.is_closed() {
        return Ok(());
    }

    // 1. Dependents whose last open blocker just closed -> WakeReason::Unblocked.
    let unblocked: Vec<WakeTargetRow> = {
        let mut stmt = tx.prepare(
            "SELECT d.id, d.assignee_agent_id, d.assignee_team_id, d.asked_agent_id
             FROM task_blockers tb
             JOIN tasks d ON d.id = tb.task_id
             WHERE tb.blocked_by_task_id = ?1
               AND d.kind != 'chat'
               AND d.status NOT IN ('done', 'cancelled')
               AND NOT EXISTS (
                   SELECT 1 FROM task_blockers b
                   JOIN tasks o ON o.id = b.blocked_by_task_id
                   WHERE b.task_id = d.id
                     AND o.status NOT IN ('done', 'cancelled')
               )
             ORDER BY d.id",
        )?;
        let rows = stmt.query_map([after.id.as_str()], WakeTargetRow::from_row)?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for row in unblocked {
        if let Some((dep_id, target_agent)) = row.target_agent()
            && actor.agent_id() != Some(&target_agent)
        {
            insert_active_wakeup(tx, &target_agent, Some(&dep_id), WakeReason::Unblocked, now)?;
        }
    }

    // 2. Parent task whose last open child just closed -> WakeReason::ChildrenDone.
    if let Some(parent_id) = &after.parent_task_id {
        let parent: Option<WakeTargetRow> = tx
            .query_row(
                "SELECT p.id, p.assignee_agent_id, p.assignee_team_id, p.asked_agent_id
                 FROM tasks p
                 WHERE p.id = ?1
                   AND p.kind != 'chat'
                   AND p.status NOT IN ('done', 'cancelled')
                   AND NOT EXISTS (
                       SELECT 1 FROM tasks c
                       WHERE c.parent_task_id = p.id
                         AND c.status NOT IN ('done', 'cancelled')
                   )",
                [parent_id.as_str()],
                WakeTargetRow::from_row,
            )
            .optional()?;
        if let Some(row) = parent
            && let Some((p_id, target_agent)) = row.target_agent()
            && actor.agent_id() != Some(&target_agent)
        {
            insert_active_wakeup(
                tx,
                &target_agent,
                Some(&p_id),
                WakeReason::ChildrenDone,
                now,
            )?;
        }
    }

    Ok(())
}

/// Validates that setting `task_id`'s blockers to `blocked_by` introduces no self-loop or
/// direct/transitive cycle in the `task_blockers` DAG.
pub(super) fn check_blocker_acyclic(
    conn: &Connection,
    task_id: &TaskId,
    blocked_by: &[TaskId],
) -> Result<()> {
    let mut seen = HashSet::new();
    for blocker in blocked_by {
        if blocker == task_id {
            return Err(StoreError::Invalid("a task cannot block itself".into()));
        }
        if !seen.insert(blocker) {
            continue;
        }
        let creates_cycle: bool = conn
            .query_row(
                "WITH RECURSIVE reach(id) AS (
                     SELECT ?1
                     UNION
                     SELECT tb.blocked_by_task_id
                     FROM task_blockers tb
                     JOIN reach r ON tb.task_id = r.id
                     WHERE tb.task_id != ?2
                 )
                 SELECT 1 FROM reach WHERE id = ?2 LIMIT 1",
                params![blocker.as_str(), task_id.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if creates_cycle {
            return Err(StoreError::Invalid(
                "blocker cycle detected: a task cannot directly or transitively block itself"
                    .into(),
            ));
        }
    }
    Ok(())
}

fn set_blockers(conn: &Connection, id: &TaskId, blocked_by: &[TaskId], now: i64) -> Result<()> {
    check_blocker_acyclic(conn, id, blocked_by)?;
    conn.execute(
        "DELETE FROM task_blockers WHERE task_id = ?1",
        [id.as_str()],
    )?;
    for blocker in blocked_by {
        conn.execute(
            "INSERT INTO task_blockers (task_id, blocked_by_task_id, created_at)
             VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            params![id.as_str(), blocker.as_str(), now],
        )?;
    }
    Ok(())
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: get_id(row, "id")?,
        number: row.get("number")?,
        title: row.get("title")?,
        description: row.get("description")?,
        status: get_enum(row, "status")?,
        kind: get_enum(row, "kind")?,
        priority: get_enum(row, "priority")?,
        project_id: get_opt_id(row, "project_id")?,
        assignee_agent_id: get_opt_id(row, "assignee_agent_id")?,
        assignee_team_id: get_opt_id(row, "assignee_team_id")?,
        asked_agent_id: get_opt_id(row, "asked_agent_id")?,
        parent_task_id: get_opt_id(row, "parent_task_id")?,
        created_by: get_actor(row, "created_by")?,
        checkout_run_id: get_opt_id(row, "checkout_run_id")?,
        status_version: row.get("status_version")?,
        blocked_by: Vec::new(),
        last_message_at: row.get("last_message_at")?,
        promoted_from_task_id: get_opt_id(row, "promoted_from_task_id")?,
        workspace_mode: row
            .get::<_, Option<String>>("workspace_mode")?
            .map(|s| parse_enum::<WorkspaceMode>(&s).ok_or_else(|| bad_value("workspace_mode", &s)))
            .transpose()?,
        worktree: None,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn comment_from_row(row: &Row<'_>) -> rusqlite::Result<TaskComment> {
    Ok(TaskComment {
        id: get_id(row, "id")?,
        task_id: get_id(row, "task_id")?,
        author: get_actor(row, "author")?,
        body: row.get("body")?,
        created_at: row.get("created_at")?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::company::tests::{company_db, new_agent};

    pub(crate) fn new_task(title: &str, assignee: Option<&AgentId>) -> NewTask {
        NewTask {
            title: title.to_owned(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: assignee.cloned(),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            blocked_by: Vec::new(),
            workspace_mode: None,
        }
    }

    #[test]
    fn tasks_are_numbered_from_one() {
        let (_dir, db) = company_db();
        let numbers: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|title| db.create_task(new_task(title, None)).unwrap().number)
            .collect();
        assert_eq!(numbers, [1, 2, 3]);
    }

    #[test]
    fn list_tasks_filters_by_status_assignee_and_project() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let project = db.create_project("P", "p").unwrap();
        db.create_task(new_task("mine", Some(&agent.id))).unwrap();
        let mut in_project = new_task("in project", None);
        in_project.project_id = Some(project.id.clone());
        in_project.status = TaskStatus::Backlog;
        db.create_task(in_project).unwrap();

        let titles = |filter: TaskFilter| -> Vec<String> {
            let tasks = db.list_tasks(&filter).unwrap();
            tasks.into_iter().map(|task| task.title).collect()
        };
        assert_eq!(titles(TaskFilter::default()), ["mine", "in project"]);
        let by_assignee = TaskFilter {
            assignee_agent_id: Some(agent.id.clone()),
            ..Default::default()
        };
        assert_eq!(titles(by_assignee), ["mine"]);
        let by_project = TaskFilter {
            project_id: Some(project.id.clone()),
            ..Default::default()
        };
        assert_eq!(titles(by_project), ["in project"]);
        let by_status = TaskFilter {
            status: Some(TaskStatus::Backlog),
            ..Default::default()
        };
        assert_eq!(titles(by_status), ["in project"]);
    }

    #[test]
    fn update_task_patches_fields_and_counts_status_changes() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let task = db.create_task(new_task("t", Some(&agent.id))).unwrap();

        let retitled = TaskPatch {
            title: Some("renamed".into()),
            ..Default::default()
        };
        let (before, after) = db.update_task(&task.id, retitled).unwrap();
        assert_eq!(
            (before.title.as_str(), after.title.as_str()),
            ("t", "renamed")
        );
        assert_eq!(after.status_version, 0, "no status change, no new version");
        assert_eq!(after.assignee_agent_id, Some(agent.id.clone()));

        let done_and_unassigned = TaskPatch {
            status: Some(TaskStatus::Done),
            assignee_agent_id: Some(None),
            ..Default::default()
        };
        let (_, after) = db.update_task(&task.id, done_and_unassigned).unwrap();
        assert_eq!(after.status, TaskStatus::Done);
        assert_eq!(after.status_version, 1);
        assert_eq!(after.assignee_agent_id, None);

        let missing = db.update_task(&TaskId::from("nope"), TaskPatch::default());
        assert!(matches!(missing, Err(StoreError::NotFound(_))));
    }

    #[test]
    fn task_change_activity_and_wakeup_roll_back_as_one_transaction() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_activity BEFORE INSERT ON activity WHEN NEW.action LIKE 'tool.%'
             BEGIN SELECT RAISE(FAIL, 'injected tool activity failure'); END;",
            )
            .unwrap();

        assert!(
            {
                let mut new = new_task("new", Some(&agent.id));
                new.created_by = Actor::Agent(agent.id.clone());
                db.create_task_with_tool_activity(new, &RunId::new())
            }
            .is_err()
        );
        assert!(db.list_tasks(&TaskFilter::default()).unwrap().is_empty());
        assert!(db.pending_wakeups().unwrap().is_empty());

        db.conn()
            .execute_batch("DROP TRIGGER fail_activity;")
            .unwrap();
        let task = db.create_task(new_task("existing", None)).unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_activity BEFORE INSERT ON activity WHEN NEW.action LIKE 'tool.%'
             BEGIN SELECT RAISE(FAIL, 'injected tool activity failure'); END;",
            )
            .unwrap();
        assert!(
            db.update_task_with_tool_activity(
                &task.id,
                TaskPatch {
                    assignee_agent_id: Some(Some(agent.id.clone())),
                    ..Default::default()
                },
                &Actor::User,
                &RunId::new(),
            )
            .is_err()
        );
        assert_eq!(db.get_task(&task.id).unwrap().assignee_agent_id, None);
        assert!(db.pending_wakeups().unwrap().is_empty());
        assert!(
            db.add_comment_with_tool_activity(
                &task.id,
                &Actor::Agent(agent.id.clone()),
                "hello",
                &RunId::new(),
            )
            .is_err()
        );
        assert!(db.list_comments(&task.id).unwrap().is_empty());
    }

    #[test]
    fn blockers_are_stored_and_replaced() {
        let (_dir, db) = company_db();
        let first = db.create_task(new_task("first", None)).unwrap();
        let second = db.create_task(new_task("second", None)).unwrap();
        let mut blocked = new_task("blocked", None);
        blocked.blocked_by = vec![first.id.clone()];
        let blocked = db.create_task(blocked).unwrap();
        assert_eq!(blocked.blocked_by, vec![first.id.clone()]);
        assert_eq!(db.blockers_of(&blocked.id).unwrap()[0].id, first.id);

        let replace = TaskPatch {
            blocked_by: Some(vec![second.id.clone()]),
            ..Default::default()
        };
        let (_, after) = db.update_task(&blocked.id, replace).unwrap();
        assert_eq!(after.blocked_by, vec![second.id]);
        assert_eq!(
            db.list_tasks(&TaskFilter::default()).unwrap()[2].blocked_by,
            after.blocked_by
        );
    }

    #[test]
    fn a_task_can_only_be_checked_out_by_one_run() {
        let (_dir, db) = company_db();
        let task = db.create_task(new_task("t", None)).unwrap();
        let (first, second) = (RunId::new(), RunId::new());
        assert!(db.checkout_task(&task.id, &first).unwrap());
        assert!(!db.checkout_task(&task.id, &second).unwrap());
        assert_eq!(
            db.get_task(&task.id).unwrap().checkout_run_id,
            Some(first.clone())
        );

        db.release_checkout(&second).unwrap();
        assert!(
            !db.checkout_task(&task.id, &second).unwrap(),
            "only the holder can release"
        );
        db.release_checkout(&first).unwrap();
        assert!(db.checkout_task(&task.id, &second).unwrap());
    }

    #[test]
    fn racing_checkouts_have_exactly_one_winner() {
        let (_dir, db) = company_db();
        let db = Arc::new(db);
        let task = db.create_task(new_task("t", None)).unwrap();
        let racers: Vec<_> = (0..16)
            .map(|_| {
                let (db, task_id) = (db.clone(), task.id.clone());
                std::thread::spawn(move || db.checkout_task(&task_id, &RunId::new()).unwrap())
            })
            .collect();
        let winners = racers
            .into_iter()
            .map(|racer| racer.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(winners, 1);
    }

    #[test]
    fn comments_list_oldest_first() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let task = db.create_task(new_task("t", None)).unwrap();
        db.add_comment(&task.id, &Actor::User, "hello").unwrap();
        db.add_comment(&task.id, &Actor::Agent(agent.id.clone()), "on it")
            .unwrap();
        let comments = db.list_comments(&task.id).unwrap();
        let bodies: Vec<_> = comments
            .iter()
            .map(|comment| comment.body.as_str())
            .collect();
        assert_eq!(bodies, ["hello", "on it"]);
        assert_eq!(comments[1].author, Actor::Agent(agent.id));
    }

    #[test]
    fn blocker_dag_rejects_self_two_node_and_transitive_cycles() {
        let (_dir, db) = company_db();
        let a = db.create_task(new_task("A", None)).unwrap();
        let b = db.create_task(new_task("B", None)).unwrap();
        let c = db.create_task(new_task("C", None)).unwrap();
        let d = db.create_task(new_task("D", None)).unwrap();

        // Self-loop rejected.
        let err = db
            .update_task(
                &a.id,
                TaskPatch {
                    blocked_by: Some(vec![a.id.clone()]),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");

        // Valid edge A -> B, and B -> C, plus diamond A -> D -> C.
        db.update_task(
            &a.id,
            TaskPatch {
                blocked_by: Some(vec![b.id.clone(), d.id.clone()]),
                ..Default::default()
            },
        )
        .unwrap();
        db.update_task(
            &b.id,
            TaskPatch {
                blocked_by: Some(vec![c.id.clone()]),
                ..Default::default()
            },
        )
        .unwrap();
        db.update_task(
            &d.id,
            TaskPatch {
                blocked_by: Some(vec![c.id.clone()]),
                ..Default::default()
            },
        )
        .unwrap();

        // Direct 2-node cycle B -> A rejected (since A -> B).
        let err = db
            .update_task(
                &b.id,
                TaskPatch {
                    blocked_by: Some(vec![a.id.clone()]),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");

        // Transitive 3-node cycle C -> A rejected (since A -> B -> C).
        let err = db
            .update_task(
                &c.id,
                TaskPatch {
                    blocked_by: Some(vec![a.id.clone()]),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");
        assert!(db.get_task(&c.id).unwrap().blocked_by.is_empty());

        // Replacing A's blockers to drop B allows B -> A afterward.
        db.update_task(
            &a.id,
            TaskPatch {
                blocked_by: Some(vec![]),
                ..Default::default()
            },
        )
        .unwrap();
        let (_, b_after) = db
            .update_task(
                &b.id,
                TaskPatch {
                    blocked_by: Some(vec![a.id.clone()]),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(b_after.blocked_by, vec![a.id]);
    }

    #[test]
    fn multi_blocker_unblock_emits_single_wakeup_only_on_last_blocker() {
        let (_dir, db) = company_db();
        let worker = db.create_agent(new_agent("Worker", None)).unwrap();
        let other = db.create_agent(new_agent("Other", None)).unwrap();
        let b1 = db.create_task(new_task("B1", Some(&other.id))).unwrap();
        let b2 = db.create_task(new_task("B2", Some(&other.id))).unwrap();
        let mut dep = new_task("Dep", Some(&worker.id));
        dep.blocked_by = vec![b1.id.clone(), b2.id.clone()];
        let dep = db.create_task(dep).unwrap();
        // Clear any wakeups so we strictly measure closure wakeups.
        assert!(db.pending_wakeups().unwrap().is_empty());

        // Closing 1 of 2 blockers emits no Unblocked wakeup.
        db.update_task_with_side_effects(
            &b1.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(other.id.clone()),
        )
        .unwrap();
        assert!(db.pending_wakeups().unwrap().is_empty());

        // Closing the last blocker (via Cancelled) emits exactly 1 Unblocked wakeup.
        db.update_task_with_side_effects(
            &b2.id,
            TaskPatch {
                status: Some(TaskStatus::Cancelled),
                ..Default::default()
            },
            &Actor::Agent(other.id.clone()),
        )
        .unwrap();
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].agent_id, worker.id);
        assert_eq!(pending[0].task_id, Some(dep.id));
        assert_eq!(pending[0].reason, WakeReason::Unblocked);
    }

    #[test]
    fn multi_child_fan_in_emits_children_done_for_done_cancelled_and_auto_done() {
        let (_dir, db) = company_db();
        let manager = db.create_agent(new_agent("Manager", None)).unwrap();
        let w1 = db.create_agent(new_agent("W1", Some(&manager.id))).unwrap();
        let w2 = db.create_agent(new_agent("W2", Some(&manager.id))).unwrap();

        // Case 1: explicit Done + Cancelled closes parent's children.
        let parent = db
            .create_task(new_task("Parent", Some(&manager.id)))
            .unwrap();
        let mut c1 = new_task("C1", Some(&w1.id));
        c1.parent_task_id = Some(parent.id.clone());
        let c1 = db.create_task(c1).unwrap();
        let mut c2 = new_task("C2", Some(&w2.id));
        c2.parent_task_id = Some(parent.id.clone());
        let c2 = db.create_task(c2).unwrap();

        db.update_task_with_side_effects(
            &c1.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(w1.id.clone()),
        )
        .unwrap();
        assert!(db.pending_wakeups().unwrap().is_empty());

        db.update_task_with_side_effects(
            &c2.id,
            TaskPatch {
                status: Some(TaskStatus::Cancelled),
                ..Default::default()
            },
            &Actor::Agent(w2.id.clone()),
        )
        .unwrap();
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].agent_id, manager.id);
        assert_eq!(pending[0].task_id, Some(parent.id.clone()));
        assert_eq!(pending[0].reason, WakeReason::ChildrenDone);
        db.drop_wakeup(&pending[0].id).unwrap();

        // Case 2: auto_done_task closing the last open child wakes the manager with ChildrenDone.
        let parent2 = db
            .create_task(new_task("Parent2", Some(&manager.id)))
            .unwrap();
        let mut child = new_task("ChildAuto", Some(&w1.id));
        child.parent_task_id = Some(parent2.id.clone());
        let child = db.create_task(child).unwrap();
        db.add_wakeup(&w1.id, Some(&child.id), WakeReason::Assignment)
            .unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.mark_run_running(&run.id).unwrap();
        let finished = db
            .finish_run(
                &run.id,
                crate::RunFinish {
                    status: zerohead_core::RunStatus::Succeeded,
                    exit_code: Some(0),
                    error: None,
                    result_text: Some("All done.".into()),
                },
            )
            .unwrap();
        let auto = db.auto_done_task(&finished).unwrap();
        assert!(auto.is_some());
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].agent_id, manager.id);
        assert_eq!(pending[0].task_id, Some(parent2.id));
        assert_eq!(pending[0].reason, WakeReason::ChildrenDone);
    }

    #[test]
    fn closure_wakeups_respect_no_self_wake_dedup_closed_targets_and_agent_state() {
        let (_dir, db) = company_db();
        let active = db.create_agent(new_agent("Active", None)).unwrap();
        let paused = db.create_agent(new_agent("Paused", None)).unwrap();
        db.set_agent_status(&paused.id, zerohead_core::AgentStatus::Paused)
            .unwrap();
        let archived = db.create_agent(new_agent("Archived", None)).unwrap();
        db.archive_agent(&archived.id).unwrap();
        let helper = db.create_agent(new_agent("Helper", None)).unwrap();

        // 1. No self-wake when target agent closes its own blocker or child.
        let b_self = db
            .create_task(new_task("SelfBlocker", Some(&active.id)))
            .unwrap();
        let mut t_self = new_task("SelfDep", Some(&active.id));
        t_self.blocked_by = vec![b_self.id.clone()];
        let _t_self = db.create_task(t_self).unwrap();
        db.update_task_with_side_effects(
            &b_self.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(active.id.clone()),
        )
        .unwrap();
        assert!(
            db.pending_wakeups().unwrap().is_empty(),
            "must not self-wake"
        );

        // 2. Single-wakeup deduplication: existing pending wakeup is preserved without duplicate.
        let b_dup = db
            .create_task(new_task("DupBlocker", Some(&helper.id)))
            .unwrap();
        let mut t_dup = new_task("DupDep", Some(&active.id));
        t_dup.blocked_by = vec![b_dup.id.clone()];
        let t_dup = db.create_task(t_dup).unwrap();
        db.add_wakeup(&active.id, Some(&t_dup.id), WakeReason::Comment)
            .unwrap();
        db.update_task_with_side_effects(
            &b_dup.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(helper.id.clone()),
        )
        .unwrap();
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].reason, WakeReason::Comment);
        db.drop_wakeup(&pending[0].id).unwrap();

        // 3. Closed/cancelled targets are never woken.
        let b_closed = db
            .create_task(new_task("ClosedBlocker", Some(&helper.id)))
            .unwrap();
        let mut t_closed = new_task("AlreadyClosed", Some(&active.id));
        t_closed.status = TaskStatus::Cancelled;
        t_closed.blocked_by = vec![b_closed.id.clone()];
        db.create_task(t_closed).unwrap();
        db.update_task_with_side_effects(
            &b_closed.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(helper.id.clone()),
        )
        .unwrap();
        assert!(db.pending_wakeups().unwrap().is_empty());

        // 4. Paused and archived agents are never woken.
        let b_paused = db
            .create_task(new_task("PausedBlocker", Some(&helper.id)))
            .unwrap();
        let mut t_paused = new_task("PausedTarget", Some(&paused.id));
        t_paused.blocked_by = vec![b_paused.id.clone()];
        db.create_task(t_paused).unwrap();
        let mut t_arch = new_task("ArchivedTarget", Some(&archived.id));
        t_arch.blocked_by = vec![b_paused.id.clone()];
        db.create_task(t_arch).unwrap();
        db.update_task_with_side_effects(
            &b_paused.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(helper.id),
        )
        .unwrap();
        assert!(
            db.pending_wakeups().unwrap().is_empty(),
            "paused and archived agents must not be woken"
        );

        // 5. Team-assigned tasks: when asked_agent_id is set (active manager above team), closing
        // the last blocker wakes that manager unless it is the finishing actor; when asked_agent_id
        // is None (top-level team waiting for owner), nobody is woken.
        let manager = db.create_agent(new_agent("Mgr", None)).unwrap();
        let worker = db
            .create_agent(new_agent("TeamWorker", Some(&manager.id)))
            .unwrap();
        let sub_team = db
            .create_team(
                "SubTeam",
                &zerohead_core::TeamPlace {
                    agent_id: Some(manager.id.clone()),
                    team_id: None,
                },
            )
            .unwrap();
        let top_team = db
            .create_team("TopTeam", &zerohead_core::TeamPlace::default())
            .unwrap();
        let b_team = db
            .create_task(new_task("TeamBlocker", Some(&worker.id)))
            .unwrap();
        let mut sub_team_task = new_task("SubTeamDep", None);
        sub_team_task.assignee_team_id = Some(sub_team.id.clone());
        sub_team_task.blocked_by = vec![b_team.id.clone()];
        let sub_team_task = db.create_task(sub_team_task).unwrap();
        assert_eq!(sub_team_task.asked_agent_id, Some(manager.id.clone()));
        let mut top_team_task = new_task("TopTeamDep", None);
        top_team_task.assignee_team_id = Some(top_team.id.clone());
        top_team_task.blocked_by = vec![b_team.id.clone()];
        let top_team_task = db.create_task(top_team_task).unwrap();
        assert_eq!(top_team_task.asked_agent_id, None);

        db.update_task_with_side_effects(
            &b_team.id,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
            &Actor::Agent(worker.id.clone()),
        )
        .unwrap();
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].agent_id, manager.id);
        assert_eq!(pending[0].task_id, Some(sub_team_task.id));
        assert_eq!(pending[0].reason, WakeReason::Unblocked);
    }
}
