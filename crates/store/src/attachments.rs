//! Standalone chat media attachments (`plan/44`, API level 44) stored in `instance.sqlite`.

use std::path::PathBuf;

use rusqlite::{OptionalExtension, Row, params};
use zerohead_core::{
    Attachment, AttachmentId, AttachmentKind, CompanyId, StandaloneChatId, StandaloneChatMessageId,
    enum_str, now_ms,
};

use crate::company::StoredAttachment;
use crate::db::{get_enum, get_id};
use crate::{Result, Store, StoreError};

/// A standalone-chat attachment joined with the chat's title, for the company media library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneLibraryAttachment {
    pub stored: StoredAttachment,
    pub chat_title: String,
}

/// Parameters for inserting a validated standalone chat attachment.
#[derive(Debug, Clone)]
pub struct NewStandaloneChatAttachment {
    pub id: AttachmentId,
    pub chat_id: StandaloneChatId,
    pub message_id: StandaloneChatMessageId,
    pub kind: AttachmentKind,
    pub title: String,
    pub caption: Option<String>,
    pub mime_type: Option<String>,
    pub file_name: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub url: Option<String>,
}

impl Store {
    /// `<company dir>/attachments/`.
    pub fn company_attachments_dir(&self, company_id: &CompanyId) -> PathBuf {
        self.company_dir(company_id).join("attachments")
    }

    /// `<data dir>/chats/<chat-id>/attachments/`.
    pub fn standalone_chat_attachments_dir(&self, chat_id: &StandaloneChatId) -> Result<PathBuf> {
        Ok(self.standalone_chat_dir(chat_id)?.join("attachments"))
    }

    /// Inserts a standalone chat attachment row.
    pub fn insert_standalone_chat_attachment(
        &self,
        input: NewStandaloneChatAttachment,
    ) -> Result<StoredAttachment> {
        self.writable()?;
        let now = now_ms();
        let kind_str = enum_str(&input.kind);
        let bytes_i64 = input
            .bytes
            .map(|b| i64::try_from(b).map_err(|_| StoreError::Invalid("file too large".into())))
            .transpose()?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO standalone_chat_attachments (
                id, chat_id, message_id, kind, title, caption,
                mime_type, file_name, bytes, sha256, url, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                input.id.as_str(),
                input.chat_id.as_str(),
                input.message_id.as_str(),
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
                "SELECT id, chat_id, message_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM standalone_chat_attachments
                 WHERE id = ?1",
                params![input.id.as_str()],
                read_standalone_attachment,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("attachment {}", input.id)))?;
        Ok(stored)
    }

    /// Looks up one standalone chat attachment by ID (and chat ID for scope safety).
    pub fn get_standalone_chat_attachment(
        &self,
        chat_id: &StandaloneChatId,
        id: &AttachmentId,
    ) -> Result<Option<StoredAttachment>> {
        let conn = self.conn();
        let row = conn
            .query_row(
                "SELECT id, chat_id, message_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM standalone_chat_attachments
                 WHERE chat_id = ?1 AND id = ?2",
                params![chat_id.as_str(), id.as_str()],
                read_standalone_attachment,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists standalone chat attachments for `chat_id`, optionally filtered to one `message_id`.
    pub fn list_standalone_chat_attachments(
        &self,
        chat_id: &StandaloneChatId,
        message_id: Option<&StandaloneChatMessageId>,
    ) -> Result<Vec<StoredAttachment>> {
        let conn = self.conn();
        let mut out = Vec::new();
        if let Some(message_id) = message_id {
            let mut stmt = conn.prepare(
                "SELECT id, chat_id, message_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM standalone_chat_attachments
                 WHERE chat_id = ?1 AND message_id = ?2
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(
                params![chat_id.as_str(), message_id.as_str()],
                read_standalone_attachment,
            )?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, chat_id, message_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM standalone_chat_attachments
                 WHERE chat_id = ?1
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![chat_id.as_str()], read_standalone_attachment)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// Deletes one standalone chat attachment row, returning it if it existed.
    pub fn delete_standalone_chat_attachment(
        &self,
        chat_id: &StandaloneChatId,
        id: &AttachmentId,
    ) -> Result<Option<StoredAttachment>> {
        self.writable()?;
        let conn = self.conn();
        let existing = conn
            .query_row(
                "SELECT id, chat_id, message_id, kind, title, caption,
                        mime_type, file_name, bytes, sha256, url, created_at
                 FROM standalone_chat_attachments
                 WHERE chat_id = ?1 AND id = ?2",
                params![chat_id.as_str(), id.as_str()],
                read_standalone_attachment,
            )
            .optional()?;
        if existing.is_some() {
            conn.execute(
                "DELETE FROM standalone_chat_attachments WHERE chat_id = ?1 AND id = ?2",
                params![chat_id.as_str(), id.as_str()],
            )?;
        }
        Ok(existing)
    }

    /// Attachments on standalone chats linked to `company_id`, newest first.
    pub fn list_standalone_chat_attachments_for_company(
        &self,
        company_id: &CompanyId,
    ) -> Result<Vec<StandaloneLibraryAttachment>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT a.id AS id, a.chat_id AS chat_id, a.message_id AS message_id,
                    a.kind AS kind, a.title AS title, a.caption AS caption,
                    a.mime_type AS mime_type, a.file_name AS file_name, a.bytes AS bytes,
                    a.sha256 AS sha256, a.url AS url, a.created_at AS created_at,
                    c.title AS chat_title
             FROM standalone_chat_attachments a
             INNER JOIN standalone_chats c ON c.id = a.chat_id
             WHERE c.company_id = ?1
             ORDER BY a.created_at DESC, a.id DESC",
        )?;
        let rows = stmt.query_map(params![company_id.as_str()], |row| {
            Ok(StandaloneLibraryAttachment {
                stored: read_standalone_attachment(row)?,
                chat_title: row.get("chat_title")?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

fn read_standalone_attachment(row: &Row<'_>) -> rusqlite::Result<StoredAttachment> {
    let bytes: Option<i64> = row.get("bytes")?;
    let attachment = Attachment {
        id: get_id(row, "id")?,
        task_id: None,
        run_id: None,
        comment_id: None,
        agent_id: None,
        chat_id: Some(get_id(row, "chat_id")?),
        message_id: Some(get_id(row, "message_id")?),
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
    use crate::{ExpectedStandaloneChatConfig, NewStandaloneChat};
    use zerohead_core::AdapterKind;

    #[test]
    fn standalone_chat_attachments_crud_and_cascade_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let chat = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Media test".into(),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: None,
                company_id: None,
            })
            .unwrap();
        let expected = ExpectedStandaloneChatConfig {
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
        };
        let (_summary, _user_msg, asst_msg, _stored) = store
            .begin_standalone_chat_turn(&chat.id, "Show me a chart", Some(expected))
            .unwrap();

        let att = store
            .insert_standalone_chat_attachment(NewStandaloneChatAttachment {
                id: AttachmentId::new(),
                chat_id: chat.id.clone(),
                message_id: asst_msg.id.clone(),
                kind: AttachmentKind::Image,
                title: "Chart".into(),
                caption: None,
                mime_type: Some("image/png".into()),
                file_name: Some("chart.png".into()),
                bytes: Some(512),
                sha256: Some("deadbeef".into()),
                url: None,
            })
            .unwrap();
        assert_eq!(att.attachment.chat_id.as_ref(), Some(&chat.id));
        assert_eq!(
            store
                .list_standalone_chat_attachments(&chat.id, None)
                .unwrap()
                .len(),
            1
        );

        // Cascade delete when chat is deleted
        store.delete_standalone_chat(&chat.id).unwrap();
        assert!(
            store
                .get_standalone_chat_attachment(&chat.id, &att.attachment.id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn list_standalone_chat_attachments_for_company_keeps_linked_chats_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let linked = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Linked notes".into(),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: None,
                company_id: Some(company.id.clone()),
            })
            .unwrap();
        let loose = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Independent".into(),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: None,
                company_id: None,
            })
            .unwrap();
        let (_summary, _user, assistant, _stored) = store
            .begin_standalone_chat_turn(&linked.id, "show the chart", None)
            .unwrap();
        let (_summary, _user, loose_assistant, _stored) = store
            .begin_standalone_chat_turn(&loose.id, "elsewhere", None)
            .unwrap();
        store
            .insert_standalone_chat_attachment(NewStandaloneChatAttachment {
                id: AttachmentId::new(),
                chat_id: linked.id.clone(),
                message_id: assistant.id,
                kind: AttachmentKind::Image,
                title: "Chart".into(),
                caption: Some("from chat".into()),
                mime_type: Some("image/png".into()),
                file_name: Some("chart.png".into()),
                bytes: Some(16),
                sha256: Some("abc".into()),
                url: None,
            })
            .unwrap();
        store
            .insert_standalone_chat_attachment(NewStandaloneChatAttachment {
                id: AttachmentId::new(),
                chat_id: loose.id.clone(),
                message_id: loose_assistant.id,
                kind: AttachmentKind::Image,
                title: "Other".into(),
                caption: None,
                mime_type: Some("image/png".into()),
                file_name: Some("other.png".into()),
                bytes: Some(16),
                sha256: Some("def".into()),
                url: None,
            })
            .unwrap();

        let rows = store
            .list_standalone_chat_attachments_for_company(&company.id)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].chat_title, "Linked notes");
        assert_eq!(rows[0].stored.attachment.title, "Chart");
        assert_eq!(rows[0].stored.attachment.chat_id.as_ref(), Some(&linked.id));
    }
}
