//! Company-scoped media attachments (`plan/44`, API level 44): covers both Tasks and
//! Personal Assistants (`TaskKind::Chat`).

use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use zerohead_core::{
    AgentId, Attachment, AttachmentId, AttachmentKind, CommentId, MediaSourceKind, RunId, TaskId,
    TaskKind, enum_str, now_ms,
};

use crate::company::CompanyDb;
use crate::db::{get_enum, get_id, get_opt_id};
use crate::{MediaLibraryQuery, Result, StoreError};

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

/// A prepared owner upload with its file already in the company attachments directory.
pub struct OwnerUpload {
    pub id: AttachmentId,
    pub kind: AttachmentKind,
    pub title: String,
    pub caption: Option<String>,
    pub mime_type: String,
    pub file_name: String,
    pub bytes: u64,
    pub sha256: String,
}

impl OwnerUpload {
    pub fn for_task(
        &self,
        task_id: &TaskId,
        comment_id: Option<&CommentId>,
    ) -> NewCompanyAttachment {
        NewCompanyAttachment {
            id: self.id.clone(),
            task_id: task_id.clone(),
            comment_id: comment_id.cloned(),
            run_id: None,
            agent_id: None,
            kind: self.kind,
            title: self.title.clone(),
            caption: self.caption.clone(),
            mime_type: Some(self.mime_type.clone()),
            file_name: Some(self.file_name.clone()),
            bytes: Some(self.bytes),
            sha256: Some(self.sha256.clone()),
            url: None,
        }
    }
}

pub(super) fn insert_owner_uploads(
    conn: &rusqlite::Connection,
    uploads: &[OwnerUpload],
    task_id: &TaskId,
    comment_id: Option<&CommentId>,
) -> Result<Vec<Attachment>> {
    uploads
        .iter()
        .map(|upload| {
            let input = upload.for_task(task_id, comment_id);
            let bytes = i64::try_from(upload.bytes)
                .map_err(|_| StoreError::Invalid("file too large".into()))?;
            Ok(
                insert_attachment_row(conn, &input, &enum_str(&input.kind), Some(bytes), now_ms())?
                    .attachment,
            )
        })
        .collect()
}

/// Per-run attachment count and total media bytes already stored for `run_id`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunAttachmentUsage {
    pub count: usize,
    pub media_bytes: u64,
}

/// One company attachment joined with its task and, when present, the agent who attached it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyLibraryRow {
    pub stored: StoredAttachment,
    pub task_number: i64,
    pub task_title: String,
    pub task_kind: TaskKind,
    pub assignee_agent_id: Option<AgentId>,
    pub agent_name: Option<String>,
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
        insert_attachment_row(&conn, &input, &kind_str, bytes_i64, now)
    }

    /// Atomically verifies per-run attachment count and media byte limits inside an `IMMEDIATE`
    /// transaction before inserting the new attachment row. Prevents TOCTOU races when an agent
    /// issues concurrent `attach_media` calls in the same run.
    pub fn insert_attachment_within_limits(
        &self,
        input: NewCompanyAttachment,
        max_count: usize,
        max_media_bytes: u64,
    ) -> Result<StoredAttachment> {
        let now = now_ms();
        let kind_str = enum_str(&input.kind);
        let bytes_i64 = input
            .bytes
            .map(|b| i64::try_from(b).map_err(|_| StoreError::Invalid("file too large".into())))
            .transpose()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(ref run_id) = input.run_id {
            let (count, media_bytes): (i64, i64) = tx.query_row(
                "SELECT COUNT(*), COALESCE(SUM(COALESCE(bytes, 0)), 0)
                 FROM attachments
                 WHERE run_id = ?1",
                params![run_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let count = count.max(0) as usize;
            let media_bytes = media_bytes.max(0) as u64;
            if count >= max_count {
                return Err(StoreError::Invalid(format!(
                    "per-run attachment limit reached (max {max_count} attachments per run)"
                )));
            }
            let incoming_bytes = input.bytes.unwrap_or(0);
            if media_bytes.saturating_add(incoming_bytes) > max_media_bytes {
                return Err(StoreError::Invalid(
                    "attachment would exceed the per-run 100 MiB media limit".into(),
                ));
            }
        }
        let stored = insert_attachment_row(&tx, &input, &kind_str, bytes_i64, now)?;
        tx.commit()?;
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

    /// A filtered page of attachments on tasks and Personal Assistant threads.
    pub fn list_company_attachments(
        &self,
        query: &MediaLibraryQuery<'_>,
    ) -> Result<(Vec<CompanyLibraryRow>, u64)> {
        let params = query.params;
        let mut filters = Vec::new();
        match params.source {
            Some(MediaSourceKind::StandaloneChat) => return Ok((Vec::new(), 0)),
            Some(source) => filters.push((
                " AND (t.kind = 'chat') = ?",
                (source == MediaSourceKind::Assistant).into(),
            )),
            None => {}
        }
        if let Some(agent) = &params.agent_id {
            filters.push((" AND a.agent_id = ?", agent.to_string().into()));
        }
        filters.push((
            " AND (? = 0 OR a.agent_id IS NULL)",
            params.owner_only.unwrap_or(false).into(),
        ));
        query.page(
            &self.conn(),
            "a.*, t.number AS task_number, t.title AS task_title, t.kind AS task_kind,
                t.assignee_agent_id, ag.name AS agent_name",
            "FROM attachments a INNER JOIN tasks t ON t.id = a.task_id
                LEFT JOIN agents ag ON ag.id = a.agent_id",
            "t.title",
            &filters,
            read_company_library_row,
        )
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

fn insert_attachment_row(
    conn: &rusqlite::Connection,
    input: &NewCompanyAttachment,
    kind_str: &str,
    bytes_i64: Option<i64>,
    now: i64,
) -> Result<StoredAttachment> {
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

fn read_company_library_row(row: &Row<'_>) -> rusqlite::Result<CompanyLibraryRow> {
    Ok(CompanyLibraryRow {
        stored: read_stored_attachment(row)?,
        task_number: row.get("task_number")?,
        task_title: row.get("task_title")?,
        task_kind: get_enum(row, "task_kind")?,
        assignee_agent_id: get_opt_id(row, "assignee_agent_id")?,
        agent_name: row.get("agent_name")?,
    })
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
                inherit_default_project: false,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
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

    #[test]
    fn insert_attachment_within_limits_enforces_count_and_byte_caps_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(crate::NewAgent {
                name: "Ada".into(),
                title: "Analyst".into(),
                adapter: zerohead_core::AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                independent: false,
                trust: zerohead_core::AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let task = db
            .create_task(NewTask {
                title: "Cap test".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                priority: TaskPriority::Medium,
                kind: TaskKind::Work,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_wakeup(
            &agent.id,
            Some(&task.id),
            zerohead_core::WakeReason::Assignment,
        )
        .unwrap();
        let w1 = db
            .pending_wakeups()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id.as_ref() == Some(&task.id))
            .unwrap();
        let run1 = db.claim_wakeup(&w1).unwrap().unwrap();

        // Insert 10 link attachments -> all succeed; 11th fails.
        for i in 0..10 {
            db.insert_attachment_within_limits(
                NewCompanyAttachment {
                    id: AttachmentId::new(),
                    task_id: task.id.clone(),
                    run_id: Some(run1.id.clone()),
                    comment_id: None,
                    agent_id: Some(agent.id.clone()),
                    kind: AttachmentKind::Link,
                    title: format!("Link {i}"),
                    caption: None,
                    mime_type: None,
                    file_name: None,
                    bytes: None,
                    sha256: None,
                    url: Some(format!("https://example.com/{i}")),
                },
                10,
                100 * 1024 * 1024,
            )
            .unwrap();
        }
        let eleventh = db.insert_attachment_within_limits(
            NewCompanyAttachment {
                id: AttachmentId::new(),
                task_id: task.id.clone(),
                run_id: Some(run1.id.clone()),
                comment_id: None,
                agent_id: Some(agent.id.clone()),
                kind: AttachmentKind::Link,
                title: "Link 11".into(),
                caption: None,
                mime_type: None,
                file_name: None,
                bytes: None,
                sha256: None,
                url: Some("https://example.com/11".into()),
            },
            10,
            100 * 1024 * 1024,
        );
        assert!(eleventh.is_err());

        // Separate run tests 100 MiB cap atomically.
        let task2 = db
            .create_task(NewTask {
                title: "Cap test 2".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                priority: TaskPriority::Medium,
                kind: TaskKind::Work,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_wakeup(
            &agent.id,
            Some(&task2.id),
            zerohead_core::WakeReason::Assignment,
        )
        .unwrap();
        let w2 = db
            .pending_wakeups()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id.as_ref() == Some(&task2.id))
            .unwrap();
        let run2 = db.claim_wakeup(&w2).unwrap().unwrap();
        let sixty_mib = 60 * 1024 * 1024;
        db.insert_attachment_within_limits(
            NewCompanyAttachment {
                id: AttachmentId::new(),
                task_id: task.id.clone(),
                run_id: Some(run2.id.clone()),
                comment_id: None,
                agent_id: Some(agent.id.clone()),
                kind: AttachmentKind::Video,
                title: "Vid 1".into(),
                caption: None,
                mime_type: Some("video/mp4".into()),
                file_name: Some("v1.mp4".into()),
                bytes: Some(sixty_mib),
                sha256: Some("aaa".into()),
                url: None,
            },
            10,
            100 * 1024 * 1024,
        )
        .unwrap();
        let over_cap = db.insert_attachment_within_limits(
            NewCompanyAttachment {
                id: AttachmentId::new(),
                task_id: task.id.clone(),
                run_id: Some(run2.id.clone()),
                comment_id: None,
                agent_id: Some(agent.id.clone()),
                kind: AttachmentKind::Video,
                title: "Vid 2".into(),
                caption: None,
                mime_type: Some("video/mp4".into()),
                file_name: Some("v2.mp4".into()),
                bytes: Some(sixty_mib),
                sha256: Some("bbb".into()),
                url: None,
            },
            10,
            100 * 1024 * 1024,
        );
        assert!(over_cap.is_err());
    }

    #[test]
    fn list_company_attachments_joins_task_and_agent_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(crate::NewAgent {
                name: "Ada".into(),
                title: "Analyst".into(),
                adapter: zerohead_core::AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                independent: true,
                trust: zerohead_core::AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                paused: false,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let work = db
            .create_task(NewTask {
                title: "Generate report".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                priority: TaskPriority::Medium,
                kind: TaskKind::Work,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let chat = db
            .create_task(NewTask {
                title: "Weekly planning".into(),
                description: String::new(),
                status: TaskStatus::InProgress,
                priority: TaskPriority::Medium,
                kind: TaskKind::Chat,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.insert_attachment(NewCompanyAttachment {
            id: AttachmentId::new(),
            task_id: work.id.clone(),
            run_id: None,
            comment_id: None,
            agent_id: None,
            kind: AttachmentKind::Image,
            title: "Owner chart".into(),
            caption: Some("Q4".into()),
            mime_type: Some("image/png".into()),
            file_name: Some("chart.png".into()),
            bytes: Some(32),
            sha256: Some("abc".into()),
            url: None,
        })
        .unwrap();
        db.insert_attachment(NewCompanyAttachment {
            id: AttachmentId::new(),
            task_id: chat.id.clone(),
            run_id: None,
            comment_id: None,
            agent_id: Some(agent.id.clone()),
            kind: AttachmentKind::Link,
            title: "Ada notes".into(),
            caption: None,
            mime_type: None,
            file_name: None,
            bytes: None,
            sha256: None,
            url: Some("https://example.com/notes".into()),
        })
        .unwrap();

        let (rows, total) = db
            .list_company_attachments(&MediaLibraryQuery {
                params: &zerohead_core::AttachmentsListCompanyParams {
                    company_id: company.id,
                    kind: None,
                    media_only: None,
                    source: None,
                    agent_id: None,
                    owner_only: None,
                    query: None,
                    from_ts: None,
                    to_ts: None,
                    cursor: None,
                    limit: None,
                },
                cursor: None,
                limit: 48,
            })
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].task_kind, TaskKind::Chat);
        assert_eq!(rows[0].task_title, "Weekly planning");
        assert_eq!(rows[0].agent_name.as_deref(), Some("Ada"));
        assert_eq!(rows[0].stored.attachment.agent_id.as_ref(), Some(&agent.id));
        assert_eq!(rows[1].task_kind, TaskKind::Work);
        assert_eq!(rows[1].task_title, "Generate report");
        assert_eq!(rows[1].task_number, work.number);
        assert!(rows[1].agent_name.is_none());
        assert!(rows[1].stored.attachment.agent_id.is_none());
        assert!(rows[0].stored.attachment.created_at >= rows[1].stored.attachment.created_at);
    }
}
