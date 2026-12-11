//! Per-task git worktree persistence (`task_worktrees`, `plan/34`).

use rusqlite::{Connection, OptionalExtension, Row, params};
use zerohead_core::{ProjectId, TaskId, TaskWorktree, WorktreeStatus, enum_str, now_ms};

use super::CompanyDb;
use crate::Result;
use crate::db::{get_enum, get_id};

/// Parameters to insert or update a task's worktree record.
#[derive(Debug, Clone)]
pub struct UpsertTaskWorktree {
    pub task_id: TaskId,
    pub project_id: ProjectId,
    pub path: String,
    pub branch: String,
    pub base_branch: String,
    pub base_commit: String,
    pub status: WorktreeStatus,
}

impl CompanyDb {
    pub fn get_task_worktree(&self, task_id: &TaskId) -> Result<Option<TaskWorktree>> {
        get_task_worktree(&self.conn(), task_id)
    }

    pub fn upsert_task_worktree(&self, input: &UpsertTaskWorktree) -> Result<TaskWorktree> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO task_worktrees (
                 task_id, project_id, path, branch, base_branch, base_commit, status,
                 created_at, updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
             ON CONFLICT(task_id) DO UPDATE SET
                 project_id = excluded.project_id,
                 path = excluded.path,
                 branch = excluded.branch,
                 base_branch = excluded.base_branch,
                 base_commit = excluded.base_commit,
                 status = excluded.status,
                 cleaned_at = CASE WHEN excluded.status = 'active' THEN NULL ELSE task_worktrees.cleaned_at END,
                 updated_at = excluded.updated_at",
            params![
                input.task_id.as_str(),
                input.project_id.as_str(),
                input.path,
                input.branch,
                input.base_branch,
                input.base_commit,
                enum_str(&input.status),
                now,
            ],
        )?;
        self.get_task_worktree(&input.task_id)?.ok_or_else(|| {
            crate::StoreError::NotFound(format!("worktree for task {}", input.task_id))
        })
    }

    pub fn set_task_worktree_status(
        &self,
        task_id: &TaskId,
        status: WorktreeStatus,
        cleaned: bool,
    ) -> Result<TaskWorktree> {
        let now = now_ms();
        let cleaned_at = cleaned.then_some(now);
        let updated = self.conn().execute(
            "UPDATE task_worktrees
             SET status = ?2,
                 cleaned_at = COALESCE(?3, cleaned_at),
                 updated_at = ?4
             WHERE task_id = ?1",
            params![task_id.as_str(), enum_str(&status), cleaned_at, now],
        )?;
        if updated != 1 {
            return Err(crate::StoreError::NotFound(format!(
                "worktree for task {task_id}"
            )));
        }
        self.get_task_worktree(task_id)?
            .ok_or_else(|| crate::StoreError::NotFound(format!("worktree for task {task_id}")))
    }

    pub fn set_task_worktree_pr_url(&self, task_id: &TaskId, pr_url: &str) -> Result<TaskWorktree> {
        let now = now_ms();
        let updated = self.conn().execute(
            "UPDATE task_worktrees
             SET pr_url = ?2, updated_at = ?3
             WHERE task_id = ?1",
            params![task_id.as_str(), pr_url, now],
        )?;
        if updated != 1 {
            return Err(crate::StoreError::NotFound(format!(
                "worktree for task {task_id}"
            )));
        }
        self.get_task_worktree(task_id)?
            .ok_or_else(|| crate::StoreError::NotFound(format!("worktree for task {task_id}")))
    }

    /// Active or merged worktrees whose directory has not yet been cleaned up, belonging to
    /// closed (`done` or `cancelled`) tasks. Used by the periodic safe cleanup sweep.
    pub fn list_uncleaned_closed_worktrees(&self) -> Result<Vec<(TaskWorktree, i64, Option<i64>)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT w.*, t.updated_at AS task_closed_at
             FROM task_worktrees w
             JOIN tasks t ON t.id = w.task_id
             WHERE w.cleaned_at IS NULL
               AND w.status IN ('active', 'merged')
               AND t.status IN ('done', 'cancelled')
               AND t.checkout_run_id IS NULL
             ORDER BY w.updated_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                worktree_from_row(row)?,
                row.get::<_, i64>("task_closed_at")?,
                row.get::<_, Option<i64>>("stale_notified_at")?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_worktrees_stale_notified(&self, task_ids: &[TaskId]) -> Result<()> {
        if task_ids.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for id in task_ids {
            tx.execute(
                "UPDATE task_worktrees SET stale_notified_at = ?2 WHERE task_id = ?1",
                params![id.as_str(), now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records a single `to_read` Inbox notice for stale unmerged worktrees (`plan/34` §2.5).
    pub fn record_stale_worktrees_inbox_notice(
        &self,
        count: usize,
    ) -> Result<zerohead_core::InboxItem> {
        let now = now_ms();
        let title = if count == 1 {
            "1 finished task still has an unmerged worktree".to_owned()
        } else {
            format!("{count} finished tasks still have unmerged worktrees")
        };
        let body = "Open these tasks to review their diff, merge into the base branch, or discard the worktree.".to_owned();
        let id = zerohead_core::InboxItemId::new();
        let cause_key = format!("stale-worktrees-{now}");
        self.conn().execute(
            "INSERT INTO inbox_items (
                 id, cause_key, kind, source, title, body, options_json, created_at, updated_at
             )
             VALUES (?1, ?2, 'note', 'system', ?3, ?4, '[]', ?5, ?5)",
            params![id.as_str(), cause_key, title, body, now],
        )?;
        self.get_inbox_item(&id)
    }
}

pub(super) fn get_task_worktree(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<TaskWorktree>> {
    Ok(conn
        .query_row(
            "SELECT * FROM task_worktrees WHERE task_id = ?1",
            [task_id.as_str()],
            worktree_from_row,
        )
        .optional()?)
}

pub(super) fn worktree_from_row(row: &Row<'_>) -> rusqlite::Result<TaskWorktree> {
    Ok(TaskWorktree {
        task_id: get_id(row, "task_id")?,
        project_id: get_id(row, "project_id")?,
        path: row.get("path")?,
        branch: row.get("branch")?,
        base_branch: row.get("base_branch")?,
        base_commit: row.get("base_commit")?,
        status: get_enum(row, "status")?,
        pr_url: row.get("pr_url")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        cleaned_at: row.get("cleaned_at")?,
    })
}
