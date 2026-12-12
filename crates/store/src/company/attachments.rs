//! Company-scoped media attachments (`plan/44`, API level 44): covers both Tasks and
//! Personal Assistants (`TaskKind::Chat`).

use rusqlite::{OptionalExtension, Row, params};
use zerohead_core::{
    AgentId, Attachment, AttachmentId, AttachmentKind, CommentId, RunId, TaskId, enum_str, now_ms,
};

use crate::company::CompanyDb;
use crate::db::{get_enum, get_id, get_opt_id};
use crate::{Result, StoreError};

/// Stored company attachment row including disk file name and content hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAttachment {
    pub attachment: Attachment,
    pub file_name: Option<String>,
    pub sha256: Option<String>,
}

/// Parameters for inserting a validated company attachment.
#[derive(Debug, Clone)]
pub struct NewCompanyAttachment {
    pub id: AttachmentId,
    pub task_id: TaskId,
    pub run_id: Option<RunId>,
    pub comment_id: Option<CommentId>,
    pub agent_id: Option<AgentId>,
    pub kind: AttachmentKind,
    pub title: String,
    pub caption: Option<String>,
    pub mime_type: Option<String>,
    pub file_name: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub url: Option<String>,
}

/// Per-run attachment count and total media bytes already stored for `run_id`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunAttachmentUsage {
    pub count: usize,
    pub media_bytes: u64,
}

impl CompanyDb {
    /// Returns the number of attachments and total media bytes already recorded for `run_id`.
    pub fn run_attachment_usage(&self, run_id: &RunId) -> Result<RunAttachmentUsage> {
        let conn = self.conn();
        let (count, media_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(COALESCE(bytes, 0)), 0)
             FROM attachments
             WHERE run_id = ?1",
            params![run_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(RunAttachmentUsage {
            count: count.max(0) as usize,
            media_bytes: media_bytes.max(0) as u64,
        })
    }

    /// Returns whether `comment_id` exists on `task_id`.
    pub fn comment_belongs_to_task(
        &self,
        comment_id: &CommentId,
        task_id: &TaskId,
    ) -> Result<bool> {
        let conn = self.conn();
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM task_comments WHERE id = ?1 AND task_id = ?2",
                params![comment_id.as_str(), task_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(exists.is_some())
    }

    /// Inserts a new attachment row and returns the stored record.
    pub fn insert_attachment(&self, input: NewCompanyAttachment) -> Result<StoredAttachment> {
        let now = now_ms();
        let kind_str = enum_str(&input.kind);
        let bytes_i64 = input
            .bytes
            .map(|b| i64::try_from(b).map_err(|_| StoreError::Invalid("file too large".into())))
            .transpose()?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO attachments (
                id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                mime_type, file_name, bytes, sha256, url, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                input.id.as_str(),
                input.task_id.as_str(),
                input.run_id.as_ref().map(RunId::as_str),
                input.comment_id.as_ref().map(CommentId::as_str),
                input.agent_id.as_ref().map(AgentId::as_str),
                kind_str,
                input.title,
                input.caption,
                input.mime_type,
                input.file_name,
                bytes_i64,
                input.sha256,
                input.url,
                now,
            ],
        )?;
        let stored = conn
            .query_row(
                "SELECT id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM attachments
                 WHERE id = ?1",
                params![input.id.as_str()],
                read_stored_attachment,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("attachment {}", input.id)))?;
        Ok(stored)
    }

    /// Looks up one attachment by ID.
    pub fn get_attachment(&self, id: &AttachmentId) -> Result<Option<StoredAttachment>> {
        let conn = self.conn();
        let row = conn
            .query_row(
                "SELECT id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM attachments
                 WHERE id = ?1",
                params![id.as_str()],
                read_stored_attachment,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists attachments on `task_id`, optionally filtered to one `run_id`, in creation order.
    pub fn list_attachments(
        &self,
        task_id: &TaskId,
        run_id: Option<&RunId>,
    ) -> Result<Vec<StoredAttachment>> {
        let conn = self.conn();
        let mut out = Vec::new();
        if let Some(run_id) = run_id {
            let mut stmt = conn.prepare(
                "SELECT id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM attachments
                 WHERE task_id = ?1 AND run_id = ?2
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(
                params![task_id.as_str(), run_id.as_str()],
                read_stored_attachment,
            )?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM attachments
                 WHERE task_id = ?1
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![task_id.as_str()], read_stored_attachment)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Deletes an attachment row, returning the deleted record if it existed.
    pub fn delete_attachment(&self, id: &AttachmentId) -> Result<Option<StoredAttachment>> {
        let conn = self.conn();
        let existing = conn
            .query_row(
                "SELECT id, task_id, run_id, comment_id, agent_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM attachments
                 WHERE id = ?1",
                params![id.as_str()],
                read_stored_attachment,
            )
            .optional()?;
        if existing.is_some() {
            conn.execute(
                "DELETE FROM attachments WHERE id = ?1",
                params![id.as_str()],
            )?;
        }
        Ok(existing)
    }
}

fn read_stored_attachment(row: &Row<'_>) -> rusqlite::Result<StoredAttachment> {
    let bytes: Option<i64> = row.get("bytes")?;
    let attachment = Attachment {
        id: get_id(row, "id")?,
        task_id: Some(get_id(row, "task_id")?),
        run_id: get_opt_id(row, "run_id")?,
        comment_id: get_opt_id(row, "comment_id")?,
        agent_id: get_opt_id(row, "agent_id")?,
        chat_id: None,
        message_id: None,
        kind: get_enum(row, "kind")?,
        title: row.get("title")?,
        caption: row.get("caption")?,
        mime_type: row.get("mime_type")?,
        bytes: bytes.map(|b| b.max(0) as u64),
        url: row.get("url")?,
        local_path: None,
        created_at: row.get("created_at")?,
    };
    Ok(StoredAttachment {
        attachment,
        file_name: row.get("file_name")?,
        sha256: row.get("sha256")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewTask, Store};
    use zerohead_core::{Actor, TaskKind, TaskPriority, TaskStatus};

    #[test]
    fn company_attachments_crud_constraints_and_cascades() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let task = db
            .create_task(NewTask {
                title: "Generate report".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                priority: TaskPriority::Medium,
                kind: TaskKind::Work,
                project_id: None,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
            })
            .unwrap();

        // Image attachment succeeds
        let img = db
            .insert_attachment(NewCompanyAttachment {
                id: AttachmentId::new(),
                task_id: task.id.clone(),
                run_id: None,
                comment_id: None,
                agent_id: None,
                kind: AttachmentKind::Image,
                title: "Revenue Chart".into(),
                caption: Some("Q4".into()),
                mime_type: Some("image/png".into()),
                file_name: Some("chart.png".into()),
                bytes: Some(1024),
                sha256: Some("abc".into()),
                url: None,
            })
            .unwrap();
        assert_eq!(img.attachment.kind, AttachmentKind::Image);
        assert_eq!(img.file_name.as_deref(), Some("chart.png"));

        // Link attachment succeeds
        let link = db
            .insert_attachment(NewCompanyAttachment {
                id: AttachmentId::new(),
                task_id: task.id.clone(),
                run_id: None,
                comment_id: None,
                agent_id: None,
                kind: AttachmentKind::Link,
                title: "Docs".into(),
                caption: None,
                mime_type: None,
                file_name: None,
                bytes: None,
                sha256: None,
                url: Some("https://example.com".into()),
            })
            .unwrap();
        assert_eq!(link.attachment.url.as_deref(), Some("https://example.com"));

        // CHECK constraint rejects link with bytes or image with url
        let bad_link = db.insert_attachment(NewCompanyAttachment {
            id: AttachmentId::new(),
            task_id: task.id.clone(),
            run_id: None,
            comment_id: None,
            agent_id: None,
            kind: AttachmentKind::Link,
            title: "Bad".into(),
            caption: None,
            mime_type: Some("text/html".into()),
            file_name: None,
            bytes: Some(10),
            sha256: None,
            url: Some("https://example.com".into()),
        });
        assert!(bad_link.is_err());

        let bad_img = db.insert_attachment(NewCompanyAttachment {
            id: AttachmentId::new(),
            task_id: task.id.clone(),
            run_id: None,
            comment_id: None,
            agent_id: None,
            kind: AttachmentKind::Image,
            title: "Zero".into(),
            caption: None,
            mime_type: Some("image/png".into()),
            file_name: Some("zero.png".into()),
            bytes: Some(0),
            sha256: None,
            url: None,
        });
        assert!(bad_img.is_err());

        let list = db.list_attachments(&task.id, None).unwrap();
        assert_eq!(list.len(), 2);

        let deleted = db.delete_attachment(&img.attachment.id).unwrap();
        assert!(deleted.is_some());
        assert_eq!(db.list_attachments(&task.id, None).unwrap().len(), 1);
    }
}
