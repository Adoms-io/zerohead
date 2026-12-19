//! Standalone continuous chat storage in `instance.sqlite` (`plan/42`, API level 42).

use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use zerohead_core::{
    AdapterKind, CompanyId, EffortLevel, SlashInvocation, StandaloneChat, StandaloneChatId,
    StandaloneChatMessage, StandaloneChatMessageId, StandaloneChatMessageKind,
    StandaloneChatMessageStatus, StandaloneChatRole, StandaloneChatSummary, enum_str, now_ms,
    parse_enum,
};

use crate::{Result, Store, StoreError};

/// Default title when a chat is created without an explicit title or initial message.
pub const DEFAULT_STANDALONE_CHAT_TITLE: &str = "New chat";
/// Maximum derived title length in Unicode scalar values.
const MAX_DERIVED_TITLE_CHARS: usize = 60;
/// Maximum preview length in Unicode scalar values.
const MAX_PREVIEW_CHARS: usize = 120;

/// Internal standalone chat row including server-only session and compaction fields.
#[derive(Debug, Clone)]
pub struct StoredStandaloneChat {
    pub chat: StandaloneChat,
    pub harness_session_id: Option<String>,
    pub company_name: Option<String>,
    pub compaction_summary: Option<String>,
    pub compacted_up_to_message_id: Option<StandaloneChatMessageId>,
    pub context_reset_before_message_id: Option<StandaloneChatMessageId>,
}

/// Cumulative usage and pricing counts for a standalone chat.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StandaloneChatCost {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_e7: i64,
    pub priced_count: u64,
    pub unpriced_count: u64,
}

/// Parameters for creating a new standalone chat.
#[derive(Debug, Clone)]
pub struct NewStandaloneChat {
    pub title: String,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub company_id: Option<CompanyId>,
}

/// Patch for updating an existing standalone chat.
#[derive(Debug, Clone, Default)]
pub struct StandaloneChatPatch {
    pub title: Option<String>,
    pub adapter: Option<AdapterKind>,
    pub model: Option<Option<String>>,
    pub effort: Option<Option<EffortLevel>>,
    pub company_id: Option<Option<CompanyId>>,
    pub archived: Option<bool>,
}

/// Final state written when an assistant turn finishes, fails, or is cancelled.
#[derive(Debug, Clone)]
pub struct StandaloneChatFinish {
    pub content: String,
    pub status: StandaloneChatMessageStatus,
    pub error: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_e7: Option<i64>,
}

/// Expected runtime config checked atomically inside [`Store::begin_standalone_chat_turn`]
/// to prevent TOCTOU races with concurrent `standalone_chat.update` or `/company` calls.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedStandaloneChatConfig<'a> {
    pub adapter: AdapterKind,
    pub model: Option<&'a str>,
    pub effort: Option<EffortLevel>,
    pub company_id: Option<&'a CompanyId>,
}

/// Expected snapshot state checked atomically when reserving a `/compact` turn so a concurrent
/// `/new`, `/company` switch, settings change, or new message invalidates a stale compaction.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedStandaloneChatCompaction<'a> {
    pub config: ExpectedStandaloneChatConfig<'a>,
    pub context_reset_before_message_id: Option<&'a StandaloneChatMessageId>,
    pub compacted_up_to_message_id: Option<&'a StandaloneChatMessageId>,
    pub latest_message_id: Option<&'a StandaloneChatMessageId>,
}

fn is_safe_chat_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Derives a clean one-line title from the first non-empty line of a message.
pub fn derive_standalone_chat_title(message: &str) -> String {
    let Some(first_line) = message.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return DEFAULT_STANDALONE_CHAT_TITLE.to_owned();
    };
    let collapsed: String = first_line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return DEFAULT_STANDALONE_CHAT_TITLE.to_owned();
    }
    truncate_with_ellipsis(&collapsed, MAX_DERIVED_TITLE_CHARS)
}

fn trim_preview(content: &str) -> Option<String> {
    let first_line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let collapsed: String = first_line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(truncate_with_ellipsis(&collapsed, MAX_PREVIEW_CHARS))
    }
}

fn truncate_with_ellipsis(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let mut out: String = taken.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    } else {
        taken
    }
}

fn parse_adapter(raw: &str) -> rusqlite::Result<AdapterKind> {
    parse_enum(raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("invalid adapter kind: {raw}").into(),
        )
    })
}

fn parse_effort(raw: Option<String>) -> rusqlite::Result<Option<EffortLevel>> {
    raw.map(|value| {
        parse_enum(&value).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                format!("invalid effort level: {value}").into(),
            )
        })
    })
    .transpose()
}

fn parse_role(raw: &str) -> rusqlite::Result<StandaloneChatRole> {
    parse_enum(raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("invalid standalone chat role: {raw}").into(),
        )
    })
}

fn parse_status(raw: &str) -> rusqlite::Result<StandaloneChatMessageStatus> {
    parse_enum(raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("invalid standalone chat message status: {raw}").into(),
        )
    })
}

fn read_stored_chat(row: &Row<'_>) -> rusqlite::Result<StoredStandaloneChat> {
    let id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let adapter_raw: String = row.get(2)?;
    let model: Option<String> = row.get(3)?;
    let effort_raw: Option<String> = row.get(4)?;
    let company_id: Option<String> = row.get(5)?;
    let harness_session_id: Option<String> = row.get(6)?;
    let archived_at: Option<i64> = row.get(7)?;
    let created_at: i64 = row.get(8)?;
    let updated_at: i64 = row.get(9)?;
    let last_message_at: i64 = row.get(10)?;
    let company_name: Option<String> = row.get(11)?;
    let compaction_summary: Option<String> = row.get(12)?;
    let compacted_up_to: Option<String> = row.get(13)?;
    let context_reset_before: Option<String> = row.get(14)?;

    Ok(StoredStandaloneChat {
        chat: StandaloneChat {
            id: StandaloneChatId::from(id),
            title,
            adapter: parse_adapter(&adapter_raw)?,
            model,
            effort: parse_effort(effort_raw)?,
            company_id: company_id.map(CompanyId::from),
            archived_at,
            created_at,
            updated_at,
            last_message_at,
        },
        harness_session_id,
        company_name,
        compaction_summary,
        compacted_up_to_message_id: compacted_up_to.map(StandaloneChatMessageId::from),
        context_reset_before_message_id: context_reset_before.map(StandaloneChatMessageId::from),
    })
}

fn read_summary(row: &Row<'_>) -> rusqlite::Result<StandaloneChatSummary> {
    let id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let adapter_raw: String = row.get(2)?;
    let model: Option<String> = row.get(3)?;
    let effort_raw: Option<String> = row.get(4)?;
    let company_id: Option<String> = row.get(5)?;
    let archived_at: Option<i64> = row.get(6)?;
    let created_at: i64 = row.get(7)?;
    let updated_at: i64 = row.get(8)?;
    let last_message_at: i64 = row.get(9)?;
    let company_name: Option<String> = row.get(10)?;
    let last_content: Option<String> = row.get(11)?;
    let is_running: i64 = row.get(12)?;

    Ok(StandaloneChatSummary {
        id: StandaloneChatId::from(id),
        title,
        adapter: parse_adapter(&adapter_raw)?,
        model,
        effort: parse_effort(effort_raw)?,
        company_id: company_id.map(CompanyId::from),
        archived_at,
        created_at,
        updated_at,
        last_message_at,
        last_preview: last_content.as_deref().and_then(trim_preview),
        is_running: is_running != 0,
        company_name,
    })
}

fn parse_invocation(raw: Option<String>) -> rusqlite::Result<Option<SlashInvocation>> {
    raw.map(|json| {
        serde_json::from_str::<SlashInvocation>(&json).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                format!("invalid slash invocation json: {err}").into(),
            )
        })
    })
    .transpose()
}

fn serialize_invocation(invocation: Option<&SlashInvocation>) -> Result<Option<String>> {
    invocation
        .map(serde_json::to_string)
        .transpose()
        .map_err(|err| StoreError::Invalid(format!("could not serialize slash invocation: {err}")))
}

fn derive_message_kind(
    role: StandaloneChatRole,
    invocation: &Option<SlashInvocation>,
) -> Option<StandaloneChatMessageKind> {
    if role == StandaloneChatRole::Assistant && invocation.is_some() {
        Some(StandaloneChatMessageKind::CommandNotice)
    } else {
        None
    }
}

const MESSAGE_COLUMNS: &str = "id, chat_id, role, content, status, error, adapter, model, effort,
    input_tokens, output_tokens, cost_e7, created_at, finished_at, invocation_json";

fn read_message(row: &Row<'_>) -> rusqlite::Result<StandaloneChatMessage> {
    let id: String = row.get(0)?;
    let chat_id: String = row.get(1)?;
    let role_raw: String = row.get(2)?;
    let content: String = row.get(3)?;
    let status_raw: String = row.get(4)?;
    let error: Option<String> = row.get(5)?;
    let adapter_raw: Option<String> = row.get(6)?;
    let model: Option<String> = row.get(7)?;
    let effort_raw: Option<String> = row.get(8)?;
    let input_tokens: Option<i64> = row.get(9)?;
    let output_tokens: Option<i64> = row.get(10)?;
    let cost_e7: Option<i64> = row.get(11)?;
    let created_at: i64 = row.get(12)?;
    let finished_at: Option<i64> = row.get(13)?;
    let invocation = parse_invocation(row.get(14)?)?;
    let role = parse_role(&role_raw)?;
    let message_kind = derive_message_kind(role, &invocation);

    Ok(StandaloneChatMessage {
        id: StandaloneChatMessageId::from(id),
        chat_id: StandaloneChatId::from(chat_id),
        role,
        content,
        status: parse_status(&status_raw)?,
        error,
        adapter: adapter_raw.as_deref().map(parse_adapter).transpose()?,
        model,
        effort: parse_effort(effort_raw)?,
        input_tokens: input_tokens.map(|v| v.max(0) as u64),
        output_tokens: output_tokens.map(|v| v.max(0) as u64),
        cost_e7,
        message_kind,
        invocation,
        created_at,
        finished_at,
    })
}

const SUMMARY_SELECT: &str = "
    SELECT c.id,
           c.title,
           c.adapter,
           c.model,
           c.effort,
           c.company_id,
           c.archived_at,
           c.created_at,
           c.updated_at,
           c.last_message_at,
           co.name AS company_name,
           (SELECT m.content
              FROM standalone_chat_messages m
             WHERE m.chat_id = c.id
               AND trim(m.content) != ''
             ORDER BY m.created_at DESC, m.id DESC
             LIMIT 1) AS last_content,
           EXISTS(
               SELECT 1
                 FROM standalone_chat_messages m
                WHERE m.chat_id = c.id
                  AND m.role = 'assistant'
                  AND m.status = 'running'
           ) AS is_running
      FROM standalone_chats c
      LEFT JOIN companies co ON co.id = c.company_id
";

fn query_summary(conn: &Connection, id: &StandaloneChatId) -> Result<StandaloneChatSummary> {
    let sql = format!("{SUMMARY_SELECT} WHERE c.id = ?1");
    conn.query_row(&sql, params![id.as_str()], read_summary)
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("standalone chat {}", id.as_str())))
}

fn query_stored(conn: &Connection, id: &StandaloneChatId) -> Result<StoredStandaloneChat> {
    conn.query_row(
        "SELECT c.id, c.title, c.adapter, c.model, c.effort, c.company_id,
                c.harness_session_id, c.archived_at, c.created_at, c.updated_at,
                c.last_message_at, co.name,
                c.compaction_summary, c.compacted_up_to_message_id, c.context_reset_before_message_id
           FROM standalone_chats c
           LEFT JOIN companies co ON co.id = c.company_id
          WHERE c.id = ?1",
        params![id.as_str()],
        read_stored_chat,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("standalone chat {}", id.as_str())))
}

fn ensure_company_exists(conn: &Connection, company_id: &CompanyId) -> Result<()> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM companies WHERE id = ?1",
            params![company_id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::NotFound(format!(
            "company {}",
            company_id.as_str()
        )));
    }
    Ok(())
}

fn has_running_turn(conn: &Connection, chat_id: &StandaloneChatId) -> Result<bool> {
    let running: i64 = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM standalone_chat_messages
              WHERE chat_id = ?1 AND role = 'assistant' AND status = 'running'
         )",
        params![chat_id.as_str()],
        |r| r.get(0),
    )?;
    Ok(running != 0)
}

fn query_messages(
    conn: &Connection,
    chat_id: &StandaloneChatId,
    limit: u32,
    before_message_id: Option<&StandaloneChatMessageId>,
) -> Result<(Vec<StandaloneChatMessage>, bool)> {
    let limit = limit.clamp(1, 200) as i64;
    let fetch_limit = limit + 1;

    let mut rows = if let Some(before_id) = before_message_id {
        let anchor: Option<(i64, String)> = conn
            .query_row(
                "SELECT created_at, id FROM standalone_chat_messages
                  WHERE id = ?1 AND chat_id = ?2",
                params![before_id.as_str(), chat_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((anchor_ts, anchor_id)) = anchor else {
            return Err(StoreError::NotFound(format!(
                "standalone chat message {}",
                before_id.as_str()
            )));
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS}
               FROM standalone_chat_messages
              WHERE chat_id = ?1
                AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
              ORDER BY created_at DESC, id DESC
              LIMIT ?4"
        ))?;
        stmt.query_map(
            params![chat_id.as_str(), anchor_ts, anchor_id, fetch_limit],
            read_message,
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?
    } else {
        let mut stmt = conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS}
               FROM standalone_chat_messages
              WHERE chat_id = ?1
              ORDER BY created_at DESC, id DESC
              LIMIT ?2"
        ))?;
        stmt.query_map(params![chat_id.as_str(), fetch_limit], read_message)?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    rows.reverse();
    Ok((rows, has_more))
}

impl Store {
    /// Isolated working directory for a standalone chat: `<data dir>/chats/<chat-id>/`.
    /// Rejects malformed IDs containing path separators or traversal characters.
    pub fn standalone_chat_dir(&self, id: &StandaloneChatId) -> Result<PathBuf> {
        let raw = id.as_str();
        if !is_safe_chat_id(raw) {
            return Err(StoreError::Invalid(format!(
                "invalid standalone chat id: {raw}"
            )));
        }
        Ok(self.root().join("chats").join(raw))
    }

    pub fn create_standalone_chat(&self, new: NewStandaloneChat) -> Result<StandaloneChatSummary> {
        self.writable()?;
        let conn = self.conn();
        if let Some(ref company_id) = new.company_id {
            ensure_company_exists(&conn, company_id)?;
        }
        let id = StandaloneChatId::new();
        let now = now_ms();
        let adapter = enum_str(&new.adapter);
        let effort = new.effort.as_ref().map(enum_str);
        conn.execute(
            "INSERT INTO standalone_chats (
                 id, title, adapter, model, effort, company_id, harness_session_id,
                 archived_at, created_at, updated_at, last_message_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7, ?7, ?7)",
            params![
                id.as_str(),
                new.title,
                adapter,
                new.model,
                effort,
                new.company_id.as_ref().map(CompanyId::as_str),
                now,
            ],
        )?;
        query_summary(&conn, &id)
    }

    pub fn get_standalone_chat_internal(
        &self,
        id: &StandaloneChatId,
    ) -> Result<StoredStandaloneChat> {
        let conn = self.conn();
        query_stored(&conn, id)
    }

    pub fn get_standalone_chat_summary(
        &self,
        id: &StandaloneChatId,
    ) -> Result<StandaloneChatSummary> {
        let conn = self.conn();
        query_summary(&conn, id)
    }

    pub fn list_standalone_chats(
        &self,
        include_archived: bool,
        company_id: Option<&CompanyId>,
        only_independent: bool,
    ) -> Result<Vec<StandaloneChatSummary>> {
        let conn = self.conn();
        let mut clauses: Vec<String> = Vec::new();
        if !include_archived {
            clauses.push("c.archived_at IS NULL".to_owned());
        }
        if only_independent {
            clauses.push("c.company_id IS NULL".to_owned());
        } else if company_id.is_some() {
            clauses.push("c.company_id = ?1".to_owned());
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        let sql = format!("{SUMMARY_SELECT}{where_sql} ORDER BY c.last_message_at DESC, c.id DESC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = if !only_independent && let Some(cid) = company_id {
            stmt.query_map(params![cid.as_str()], read_summary)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            stmt.query_map([], read_summary)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    /// Reads both the chat summary and a chronological page of messages in one read transaction.
    pub fn get_standalone_chat_with_messages(
        &self,
        chat_id: &StandaloneChatId,
        limit: u32,
        before_message_id: Option<&StandaloneChatMessageId>,
    ) -> Result<(StandaloneChatSummary, Vec<StandaloneChatMessage>, bool)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let summary = query_summary(&tx, chat_id)?;
        let (messages, has_more) = query_messages(&tx, chat_id, limit, before_message_id)?;
        Ok((summary, messages, has_more))
    }

    /// Returns messages in chronological order (`created_at ASC, id ASC`), along with `has_more`
    /// indicating whether older messages exist before the returned page.
    pub fn list_standalone_chat_messages(
        &self,
        chat_id: &StandaloneChatId,
        limit: u32,
        before_message_id: Option<&StandaloneChatMessageId>,
    ) -> Result<(Vec<StandaloneChatMessage>, bool)> {
        let conn = self.conn();
        // Ensure the chat exists.
        let _ = query_stored(&conn, chat_id)?;
        query_messages(&conn, chat_id, limit, before_message_id)
    }

    /// Returns up to `limit` completed/cancelled conversational messages prior to `before_message_id`
    /// in chronological order, used to assemble a bounded conversational transcript.
    ///
    /// Skips `command_notice` rows (`role = 'assistant' AND invocation_json IS NOT NULL`) and any
    /// message at or before the chat's `context_reset_before_message_id` or `compacted_up_to_message_id`.
    pub fn recent_standalone_chat_messages(
        &self,
        chat_id: &StandaloneChatId,
        before_message_id: &StandaloneChatMessageId,
        limit: u32,
    ) -> Result<Vec<StandaloneChatMessage>> {
        let conn = self.conn();
        let anchor: Option<(i64, String)> = conn
            .query_row(
                "SELECT created_at, id FROM standalone_chat_messages
                  WHERE id = ?1 AND chat_id = ?2",
                params![before_message_id.as_str(), chat_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((anchor_ts, anchor_id)) = anchor else {
            return Ok(Vec::new());
        };
        let boundary = context_boundary(&conn, chat_id)?;
        let mut rows = if let Some((after_ts, after_id)) = boundary {
            let mut stmt = conn.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS}
                   FROM standalone_chat_messages
                  WHERE chat_id = ?1
                    AND status IN ('complete', 'cancelled')
                    AND NOT (role = 'assistant' AND invocation_json IS NOT NULL)
                    AND NOT (
                        role = 'user'
                        AND invocation_json IS NOT NULL
                        AND json_extract(invocation_json, '$.execution_mode') = 'control_plane'
                    )
                    AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
                    AND (created_at > ?4 OR (created_at = ?4 AND id > ?5))
                  ORDER BY created_at DESC, id DESC
                  LIMIT ?6"
            ))?;
            stmt.query_map(
                params![
                    chat_id.as_str(),
                    anchor_ts,
                    anchor_id,
                    after_ts,
                    after_id,
                    limit as i64
                ],
                read_message,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS}
                   FROM standalone_chat_messages
                  WHERE chat_id = ?1
                    AND status IN ('complete', 'cancelled')
                    AND NOT (role = 'assistant' AND invocation_json IS NOT NULL)
                    AND NOT (
                        role = 'user'
                        AND invocation_json IS NOT NULL
                        AND json_extract(invocation_json, '$.execution_mode') = 'control_plane'
                    )
                    AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
                  ORDER BY created_at DESC, id DESC
                  LIMIT ?4"
            ))?;
            stmt.query_map(
                params![chat_id.as_str(), anchor_ts, anchor_id, limit as i64],
                read_message,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        rows.reverse();
        Ok(rows)
    }

    /// Reads a consistent snapshot of the chat, the oldest `limit` completed/cancelled
    /// conversational messages strictly after the chat's context reset / compaction boundary
    /// (in chronological order), and the chat's latest message ID, for `/compact`.
    pub fn standalone_chat_compaction_snapshot(
        &self,
        chat_id: &StandaloneChatId,
        limit: u32,
    ) -> Result<(
        StoredStandaloneChat,
        Vec<StandaloneChatMessage>,
        Option<StandaloneChatMessageId>,
    )> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let stored = query_stored(&tx, chat_id)?;
        let latest_id = latest_message_id(&tx, chat_id)?;
        let boundary = context_boundary(&tx, chat_id)?;
        let rows = if let Some((after_ts, after_id)) = boundary {
            let mut stmt = tx.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS}
                   FROM standalone_chat_messages
                  WHERE chat_id = ?1
                    AND status IN ('complete', 'cancelled')
                    AND NOT (role = 'assistant' AND invocation_json IS NOT NULL)
                    AND NOT (
                        role = 'user'
                        AND invocation_json IS NOT NULL
                        AND json_extract(invocation_json, '$.execution_mode') = 'control_plane'
                    )
                    AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))
                  ORDER BY created_at ASC, id ASC
                  LIMIT ?4"
            ))?;
            stmt.query_map(
                params![chat_id.as_str(), after_ts, after_id, limit as i64],
                read_message,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            let mut stmt = tx.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS}
                   FROM standalone_chat_messages
                  WHERE chat_id = ?1
                    AND status IN ('complete', 'cancelled')
                    AND NOT (role = 'assistant' AND invocation_json IS NOT NULL)
                    AND NOT (
                        role = 'user'
                        AND invocation_json IS NOT NULL
                        AND json_extract(invocation_json, '$.execution_mode') = 'control_plane'
                    )
                  ORDER BY created_at ASC, id ASC
                  LIMIT ?2"
            ))?;
            stmt.query_map(params![chat_id.as_str(), limit as i64], read_message)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok((stored, rows, latest_id))
    }

    /// Returns up to `limit` oldest completed/cancelled conversational messages strictly after
    /// the chat's context reset / compaction boundary, in chronological order, for `/compact`.
    pub fn standalone_chat_messages_to_compact(
        &self,
        chat_id: &StandaloneChatId,
        limit: u32,
    ) -> Result<Vec<StandaloneChatMessage>> {
        let (_, rows, _) = self.standalone_chat_compaction_snapshot(chat_id, limit)?;
        Ok(rows)
    }

    /// Atomically begins one user → assistant turn for `chat_id`.
    /// Rejects archived chats, chats that already have an in-flight assistant turn, or chats
    /// whose runtime config changed since pre-flight validation (when `expected` is provided).
    pub fn begin_standalone_chat_turn(
        &self,
        chat_id: &StandaloneChatId,
        user_content: &str,
        expected: Option<ExpectedStandaloneChatConfig<'_>>,
    ) -> Result<(
        StandaloneChatSummary,
        StandaloneChatMessage,
        StandaloneChatMessage,
        StoredStandaloneChat,
    )> {
        self.begin_standalone_chat_turn_inner(chat_id, user_content, None, expected, None)
    }

    /// Like [`Self::begin_standalone_chat_turn`], optionally persisting `invocation` on the user message.
    pub fn begin_standalone_chat_turn_with_invocation(
        &self,
        chat_id: &StandaloneChatId,
        user_content: &str,
        user_invocation: Option<&SlashInvocation>,
        expected: Option<ExpectedStandaloneChatConfig<'_>>,
    ) -> Result<(
        StandaloneChatSummary,
        StandaloneChatMessage,
        StandaloneChatMessage,
        StoredStandaloneChat,
    )> {
        self.begin_standalone_chat_turn_inner(
            chat_id,
            user_content,
            user_invocation,
            expected,
            None,
        )
    }

    /// Atomically begins a `/compact` turn after verifying the compaction snapshot did not go
    /// stale (concurrent `/new`, `/company` change, settings edit, or new message).
    pub fn begin_standalone_chat_compaction_turn(
        &self,
        chat_id: &StandaloneChatId,
        user_content: &str,
        user_invocation: &SlashInvocation,
        expected: ExpectedStandaloneChatCompaction<'_>,
    ) -> Result<(
        StandaloneChatSummary,
        StandaloneChatMessage,
        StandaloneChatMessage,
        StoredStandaloneChat,
    )> {
        self.begin_standalone_chat_turn_inner(
            chat_id,
            user_content,
            Some(user_invocation),
            None,
            Some(expected),
        )
    }

    fn begin_standalone_chat_turn_inner(
        &self,
        chat_id: &StandaloneChatId,
        user_content: &str,
        user_invocation: Option<&SlashInvocation>,
        expected: Option<ExpectedStandaloneChatConfig<'_>>,
        expected_compaction: Option<ExpectedStandaloneChatCompaction<'_>>,
    ) -> Result<(
        StandaloneChatSummary,
        StandaloneChatMessage,
        StandaloneChatMessage,
        StoredStandaloneChat,
    )> {
        self.writable()?;
        let invocation_json = serialize_invocation(user_invocation)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored = query_stored(&tx, chat_id)?;
        if let Some(exp) = expected
            && (stored.chat.adapter != exp.adapter
                || stored.chat.model.as_deref() != exp.model
                || stored.chat.effort != exp.effort
                || stored.chat.company_id.as_ref() != exp.company_id)
        {
            return Err(StoreError::Conflict(
                "Chat settings changed while starting your message. Send again.".to_owned(),
            ));
        }
        if let Some(exp) = expected_compaction {
            let current_latest = latest_message_id(&tx, chat_id)?;
            if stored.chat.adapter != exp.config.adapter
                || stored.chat.model.as_deref() != exp.config.model
                || stored.chat.effort != exp.config.effort
                || stored.chat.company_id.as_ref() != exp.config.company_id
                || stored.context_reset_before_message_id.as_ref()
                    != exp.context_reset_before_message_id
                || stored.compacted_up_to_message_id.as_ref() != exp.compacted_up_to_message_id
                || current_latest.as_ref() != exp.latest_message_id
            {
                return Err(StoreError::Conflict(
                    "Chat changed while preparing compaction; try /compact again.".to_owned(),
                ));
            }
        }
        if stored.chat.archived_at.is_some() {
            return Err(StoreError::Conflict(
                "This chat is archived. Unarchive it before sending a message.".to_owned(),
            ));
        }
        if has_running_turn(&tx, chat_id)? {
            return Err(StoreError::Conflict(
                "This chat is already replying. Wait for it to finish or stop it first.".to_owned(),
            ));
        }

        let prior_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM standalone_chat_messages WHERE chat_id = ?1",
            params![chat_id.as_str()],
            |r| r.get(0),
        )?;
        let latest_ts: Option<i64> = tx.query_row(
            "SELECT MAX(created_at) FROM standalone_chat_messages WHERE chat_id = ?1",
            params![chat_id.as_str()],
            |r| r.get(0),
        )?;

        let user_ts = now_ms().max(latest_ts.map_or(0, |ts| ts.saturating_add(1)));
        let assistant_ts = user_ts + 1;

        if prior_count == 0 && stored.chat.title == DEFAULT_STANDALONE_CHAT_TITLE {
            let derived = derive_standalone_chat_title(user_content);
            tx.execute(
                "UPDATE standalone_chats SET title = ?1, updated_at = ?2 WHERE id = ?3",
                params![derived, assistant_ts, chat_id.as_str()],
            )?;
        }

        let user_id = StandaloneChatMessageId::new();
        tx.execute(
            "INSERT INTO standalone_chat_messages (
                 id, chat_id, role, content, status, error, adapter, model, effort,
                 input_tokens, output_tokens, cost_e7, created_at, finished_at, invocation_json
             ) VALUES (?1, ?2, 'user', ?3, 'complete', NULL, NULL, NULL, NULL, NULL, NULL, NULL, ?4, ?4, ?5)",
            params![
                user_id.as_str(),
                chat_id.as_str(),
                user_content,
                user_ts,
                invocation_json,
            ],
        )?;

        let assistant_id = StandaloneChatMessageId::new();
        let adapter_str = enum_str(&stored.chat.adapter);
        let effort_str = stored.chat.effort.as_ref().map(enum_str);
        let insert_res = tx.execute(
            "INSERT INTO standalone_chat_messages (
                 id, chat_id, role, content, status, error, adapter, model, effort,
                 input_tokens, output_tokens, cost_e7, created_at, finished_at, invocation_json
             ) VALUES (?1, ?2, 'assistant', '', 'running', NULL, ?3, ?4, ?5, NULL, NULL, NULL, ?6, NULL, NULL)",
            params![
                assistant_id.as_str(),
                chat_id.as_str(),
                adapter_str,
                stored.chat.model,
                effort_str,
                assistant_ts,
            ],
        );
        if let Err(err) = insert_res {
            if is_unique_constraint(&err) {
                return Err(StoreError::Conflict(
                    "This chat is already replying. Wait for it to finish or stop it first."
                        .to_owned(),
                ));
            }
            return Err(err.into());
        }

        tx.execute(
            "UPDATE standalone_chats
                SET last_message_at = MAX(last_message_at, ?1),
                    updated_at = MAX(updated_at, ?1)
              WHERE id = ?2",
            params![assistant_ts, chat_id.as_str()],
        )?;

        let user_message = StandaloneChatMessage {
            id: user_id,
            chat_id: chat_id.clone(),
            role: StandaloneChatRole::User,
            content: user_content.to_owned(),
            status: StandaloneChatMessageStatus::Complete,
            error: None,
            adapter: None,
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            message_kind: None,
            invocation: user_invocation.cloned(),
            created_at: user_ts,
            finished_at: Some(user_ts),
        };
        let assistant_message = StandaloneChatMessage {
            id: assistant_id,
            chat_id: chat_id.clone(),
            role: StandaloneChatRole::Assistant,
            content: String::new(),
            status: StandaloneChatMessageStatus::Running,
            error: None,
            adapter: Some(stored.chat.adapter),
            model: stored.chat.model.clone(),
            effort: stored.chat.effort,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            message_kind: None,
            invocation: None,
            created_at: assistant_ts,
            finished_at: None,
        };
        let updated_stored = query_stored(&tx, chat_id)?;
        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok((summary, user_message, assistant_message, updated_stored))
    }

    /// Appends a completed `command_notice` row (`role = 'assistant'`, `status = 'complete'`,
    /// `adapter = NULL`, `invocation_json` populated). Never collides with the partial unique
    /// running-assistant index and is excluded from prompt transcript history.
    pub fn append_standalone_chat_notice(
        &self,
        chat_id: &StandaloneChatId,
        content: &str,
        invocation: &SlashInvocation,
    ) -> Result<(StandaloneChatSummary, StandaloneChatMessage)> {
        self.writable()?;
        let invocation_json = serialize_invocation(Some(invocation))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = query_stored(&tx, chat_id)?;
        let latest_ts: Option<i64> = tx.query_row(
            "SELECT MAX(created_at) FROM standalone_chat_messages WHERE chat_id = ?1",
            params![chat_id.as_str()],
            |r| r.get(0),
        )?;
        let now = now_ms().max(latest_ts.map_or(0, |ts| ts.saturating_add(1)));
        let id = StandaloneChatMessageId::new();
        tx.execute(
            "INSERT INTO standalone_chat_messages (
                 id, chat_id, role, content, status, error, adapter, model, effort,
                 input_tokens, output_tokens, cost_e7, created_at, finished_at, invocation_json
             ) VALUES (?1, ?2, 'assistant', ?3, 'complete', NULL, NULL, NULL, NULL, NULL, NULL, NULL, ?4, ?4, ?5)",
            params![id.as_str(), chat_id.as_str(), content, now, invocation_json],
        )?;
        tx.execute(
            "UPDATE standalone_chats
                SET last_message_at = MAX(last_message_at, ?1),
                    updated_at = MAX(updated_at, ?1)
              WHERE id = ?2",
            params![now, chat_id.as_str()],
        )?;
        let message = StandaloneChatMessage {
            id,
            chat_id: chat_id.clone(),
            role: StandaloneChatRole::Assistant,
            content: content.to_owned(),
            status: StandaloneChatMessageStatus::Complete,
            error: None,
            adapter: None,
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            message_kind: Some(StandaloneChatMessageKind::CommandNotice),
            invocation: Some(invocation.clone()),
            created_at: now,
            finished_at: Some(now),
        };
        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok((summary, message))
    }

    /// Resets the chat's active context boundary (`/new`): clears `harness_session_id` and any
    /// prior compaction summary, and records the latest message ID as `context_reset_before_message_id`.
    pub fn reset_standalone_chat_context(
        &self,
        chat_id: &StandaloneChatId,
    ) -> Result<StandaloneChatSummary> {
        self.writable()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = query_stored(&tx, chat_id)?;
        if has_running_turn(&tx, chat_id)? {
            return Err(StoreError::Conflict(
                "Stop the reply before starting a new context.".to_owned(),
            ));
        }
        let latest_id: Option<String> = tx
            .query_row(
                "SELECT id FROM standalone_chat_messages
                  WHERE chat_id = ?1
                  ORDER BY created_at DESC, id DESC
                  LIMIT 1",
                params![chat_id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "UPDATE standalone_chats
                SET harness_session_id = NULL,
                    compaction_summary = NULL,
                    compacted_up_to_message_id = NULL,
                    context_reset_before_message_id = ?1,
                    updated_at = ?2
              WHERE id = ?3",
            params![latest_id, now_ms(), chat_id.as_str()],
        )?;
        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok(summary)
    }

    /// Atomically persists a `/compact` summary checkpoint, clears `harness_session_id`, and
    /// finishes the running assistant row as a completed `command_notice`.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_standalone_chat_compaction(
        &self,
        chat_id: &StandaloneChatId,
        message_id: &StandaloneChatMessageId,
        compaction_summary: &str,
        compacted_up_to_message_id: &StandaloneChatMessageId,
        notice_content: &str,
        invocation: &SlashInvocation,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cost_e7: Option<i64>,
    ) -> Result<(StandaloneChatSummary, StandaloneChatMessage)> {
        self.writable()?;
        let invocation_json = serialize_invocation(Some(invocation))?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let updated = tx.execute(
            "UPDATE standalone_chat_messages
                SET content = ?1,
                    status = 'complete',
                    error = NULL,
                    input_tokens = ?2,
                    output_tokens = ?3,
                    cost_e7 = ?4,
                    finished_at = ?5,
                    invocation_json = ?6
              WHERE id = ?7 AND chat_id = ?8 AND status = 'running'",
            params![
                notice_content,
                input_tokens.map(|v| v.min(i64::MAX as u64) as i64),
                output_tokens.map(|v| v.min(i64::MAX as u64) as i64),
                cost_e7,
                now,
                invocation_json,
                message_id.as_str(),
                chat_id.as_str(),
            ],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!(
                "standalone chat message {}",
                message_id.as_str()
            )));
        }
        tx.execute(
            "UPDATE standalone_chats
                SET compaction_summary = ?1,
                    compacted_up_to_message_id = ?2,
                    harness_session_id = NULL,
                    last_message_at = MAX(last_message_at, ?3),
                    updated_at = MAX(updated_at, ?3)
              WHERE id = ?4",
            params![
                compaction_summary,
                compacted_up_to_message_id.as_str(),
                now,
                chat_id.as_str(),
            ],
        )?;
        let message = tx.query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM standalone_chat_messages WHERE id = ?1"),
            params![message_id.as_str()],
            read_message,
        )?;
        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok((summary, message))
    }

    /// Returns cumulative input tokens, output tokens, cost (`cost_e7`), and priced/unpriced turn
    /// counts across all messages in a standalone chat.
    pub fn standalone_chat_cost(&self, chat_id: &StandaloneChatId) -> Result<StandaloneChatCost> {
        let conn = self.conn();
        let _ = query_stored(&conn, chat_id)?;
        let (inp, out, cost, priced, unpriced): (i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cost_e7), 0),
                    COALESCE(SUM(CASE WHEN cost_e7 IS NOT NULL THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE
                        WHEN cost_e7 IS NULL AND (
                            input_tokens IS NOT NULL
                            OR output_tokens IS NOT NULL
                            OR (role = 'assistant' AND status != 'running' AND adapter IS NOT NULL)
                        ) THEN 1 ELSE 0 END), 0)
               FROM standalone_chat_messages
              WHERE chat_id = ?1",
            params![chat_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        Ok(StandaloneChatCost {
            input_tokens: inp.max(0) as u64,
            output_tokens: out.max(0) as u64,
            cost_e7: cost,
            priced_count: priced.max(0) as u64,
            unpriced_count: unpriced.max(0) as u64,
        })
    }

    pub fn set_standalone_chat_session(
        &self,
        chat_id: &StandaloneChatId,
        session_id: Option<&str>,
    ) -> Result<()> {
        self.writable()?;
        let conn = self.conn();
        conn.execute(
            "UPDATE standalone_chats SET harness_session_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![session_id, now_ms(), chat_id.as_str()],
        )?;
        Ok(())
    }

    pub fn finish_standalone_chat_turn(
        &self,
        chat_id: &StandaloneChatId,
        message_id: &StandaloneChatMessageId,
        finish: StandaloneChatFinish,
    ) -> Result<(StandaloneChatSummary, StandaloneChatMessage)> {
        self.writable()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let status_str = enum_str(&finish.status);
        let updated = tx.execute(
            "UPDATE standalone_chat_messages
                SET content = ?1,
                    status = ?2,
                    error = ?3,
                    input_tokens = ?4,
                    output_tokens = ?5,
                    cost_e7 = ?6,
                    finished_at = ?7
              WHERE id = ?8 AND chat_id = ?9 AND status = 'running'",
            params![
                finish.content,
                status_str,
                finish.error,
                finish.input_tokens.map(|v| v.min(i64::MAX as u64) as i64),
                finish.output_tokens.map(|v| v.min(i64::MAX as u64) as i64),
                finish.cost_e7,
                now,
                message_id.as_str(),
                chat_id.as_str(),
            ],
        )?;
        if updated == 0 {
            return Err(StoreError::NotFound(format!(
                "standalone chat message {}",
                message_id.as_str()
            )));
        }
        tx.execute(
            "UPDATE standalone_chats
                SET last_message_at = MAX(last_message_at, ?1),
                    updated_at = MAX(updated_at, ?1)
              WHERE id = ?2",
            params![now, chat_id.as_str()],
        )?;
        let message = tx.query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM standalone_chat_messages WHERE id = ?1"),
            params![message_id.as_str()],
            read_message,
        )?;
        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok((summary, message))
    }

    /// Updates a standalone chat. Changing `adapter`, `model`, `effort`, or `company_id` is
    /// refused while a turn is running and atomically clears `harness_session_id = NULL`.
    pub fn update_standalone_chat(
        &self,
        chat_id: &StandaloneChatId,
        patch: StandaloneChatPatch,
    ) -> Result<StandaloneChatSummary> {
        self.writable()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = query_stored(&tx, chat_id)?;

        let new_title = patch.title.unwrap_or_else(|| existing.chat.title.clone());
        let new_adapter = patch.adapter.unwrap_or(existing.chat.adapter);
        let new_model = match patch.model {
            Some(m) => m,
            None => existing.chat.model.clone(),
        };
        let new_effort = match patch.effort {
            Some(e) => e,
            None => existing.chat.effort,
        };
        let new_company_id = match patch.company_id {
            Some(c) => c,
            None => existing.chat.company_id.clone(),
        };

        let runtime_config_changed = new_adapter != existing.chat.adapter
            || new_model != existing.chat.model
            || new_effort != existing.chat.effort
            || new_company_id != existing.chat.company_id;

        if runtime_config_changed && has_running_turn(&tx, chat_id)? {
            return Err(StoreError::Conflict(
                "Stop the reply before changing the model or company context.".to_owned(),
            ));
        }

        if let Some(ref cid) = new_company_id {
            ensure_company_exists(&tx, cid)?;
        }

        let now = now_ms();
        let new_archived_at = match patch.archived {
            Some(true) => Some(existing.chat.archived_at.unwrap_or(now)),
            Some(false) => None,
            None => existing.chat.archived_at,
        };

        let new_session_id = if runtime_config_changed {
            None
        } else {
            existing.harness_session_id
        };

        tx.execute(
            "UPDATE standalone_chats
                SET title = ?1,
                    adapter = ?2,
                    model = ?3,
                    effort = ?4,
                    company_id = ?5,
                    harness_session_id = ?6,
                    archived_at = ?7,
                    updated_at = ?8
              WHERE id = ?9",
            params![
                new_title,
                enum_str(&new_adapter),
                new_model,
                new_effort.as_ref().map(enum_str),
                new_company_id.as_ref().map(CompanyId::as_str),
                new_session_id,
                new_archived_at,
                now,
                chat_id.as_str(),
            ],
        )?;

        let summary = query_summary(&tx, chat_id)?;
        tx.commit()?;
        Ok(summary)
    }

    pub fn delete_standalone_chat(&self, chat_id: &StandaloneChatId) -> Result<bool> {
        self.writable()?;
        let conn = self.conn();
        let deleted = conn.execute(
            "DELETE FROM standalone_chats WHERE id = ?1",
            params![chat_id.as_str()],
        )?;
        Ok(deleted > 0)
    }

    /// Marks any `running` standalone chat assistant messages as `failed` on server startup.
    pub fn recover_orphaned_standalone_chats(&self) -> Result<usize> {
        self.writable()?;
        let conn = self.conn();
        let now = now_ms();
        let count = conn.execute(
            "UPDATE standalone_chat_messages
                SET status = 'failed',
                    error = 'Interrupted because zerohead restarted.',
                    finished_at = ?1
              WHERE status = 'running'",
            params![now],
        )?;
        Ok(count)
    }
}

fn latest_message_id(
    conn: &Connection,
    chat_id: &StandaloneChatId,
) -> Result<Option<StandaloneChatMessageId>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT id FROM standalone_chat_messages
              WHERE chat_id = ?1
              ORDER BY created_at DESC, id DESC
              LIMIT 1",
            params![chat_id.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(latest.map(StandaloneChatMessageId::from))
}

fn context_boundary(
    conn: &Connection,
    chat_id: &StandaloneChatId,
) -> Result<Option<(i64, String)>> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT context_reset_before_message_id, compacted_up_to_message_id
               FROM standalone_chats
              WHERE id = ?1",
            params![chat_id.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((reset_id, compact_id)) = row else {
        return Ok(None);
    };
    let mut best: Option<(i64, String)> = None;
    for candidate_id in [reset_id, compact_id].into_iter().flatten() {
        let pos: Option<(i64, String)> = conn
            .query_row(
                "SELECT created_at, id FROM standalone_chat_messages
                  WHERE id = ?1 AND chat_id = ?2",
                params![candidate_id, chat_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some(pos) = pos
            && best.as_ref().is_none_or(|cur| pos > *cur)
        {
            best = Some(pos);
        }
    }
    Ok(best)
}

fn is_unique_constraint(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(e, _)
            if e.code == rusqlite::ErrorCode::ConstraintViolation
                && (e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                    || e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn crud_and_one_running_turn_invariant() {
        let dir = tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let created = store
            .create_standalone_chat(NewStandaloneChat {
                title: DEFAULT_STANDALONE_CHAT_TITLE.into(),
                adapter: AdapterKind::ClaudeCode,
                model: Some("sonnet".into()),
                effort: Some(EffortLevel::Medium),
                company_id: None,
            })
            .unwrap();
        assert_eq!(created.title, "New chat");
        assert!(created.company_id.is_none());
        assert!(!created.is_running);

        let (summary, user_msg, asst_msg, stored) = store
            .begin_standalone_chat_turn(&created.id, "Hello world\nsecond line", None)
            .unwrap();
        assert_eq!(summary.title, "Hello world");
        assert!(summary.is_running);
        assert_eq!(user_msg.role, StandaloneChatRole::User);
        assert_eq!(asst_msg.status, StandaloneChatMessageStatus::Running);
        assert!(stored.harness_session_id.is_none());

        // Second concurrent turn must fail with Conflict.
        let conflict = store.begin_standalone_chat_turn(&created.id, "Another", None);
        assert!(matches!(conflict, Err(StoreError::Conflict(_))));

        // Updating model while running must also fail with Conflict.
        let patch_err = store.update_standalone_chat(
            &created.id,
            StandaloneChatPatch {
                model: Some(Some("opus".into())),
                ..Default::default()
            },
        );
        assert!(matches!(patch_err, Err(StoreError::Conflict(_))));

        // Finishing the turn succeeds and clears is_running.
        let (done_summary, done_msg) = store
            .finish_standalone_chat_turn(
                &created.id,
                &asst_msg.id,
                StandaloneChatFinish {
                    content: "Hi there!".into(),
                    status: StandaloneChatMessageStatus::Complete,
                    error: None,
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                    cost_e7: Some(123),
                },
            )
            .unwrap();
        assert!(!done_summary.is_running);
        assert_eq!(done_summary.last_preview.as_deref(), Some("Hi there!"));
        assert_eq!(done_msg.status, StandaloneChatMessageStatus::Complete);
        assert_eq!(done_msg.cost_e7, Some(123));

        let (messages, has_more) = store
            .list_standalone_chat_messages(&created.id, 50, None)
            .unwrap();
        assert!(!has_more);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].id, user_msg.id);
        assert_eq!(messages[1].id, asst_msg.id);
    }

    #[test]
    fn session_clears_on_config_or_company_change_and_company_delete() {
        let dir = tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let co = store.create_company("Acme").unwrap();

        let chat = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Research".into(),
                adapter: AdapterKind::ClaudeCode,
                model: Some("sonnet".into()),
                effort: Some(EffortLevel::Medium),
                company_id: Some(co.id.clone()),
            })
            .unwrap();
        assert_eq!(chat.company_name.as_deref(), Some("Acme"));

        store
            .set_standalone_chat_session(&chat.id, Some("sess-1"))
            .unwrap();
        assert_eq!(
            store
                .get_standalone_chat_internal(&chat.id)
                .unwrap()
                .harness_session_id
                .as_deref(),
            Some("sess-1")
        );

        // Title-only update keeps session.
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    title: Some("Renamed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            store
                .get_standalone_chat_internal(&chat.id)
                .unwrap()
                .harness_session_id
                .as_deref(),
            Some("sess-1")
        );

        // Model change clears session.
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    model: Some(Some("opus".into())),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            store
                .get_standalone_chat_internal(&chat.id)
                .unwrap()
                .harness_session_id
                .is_none()
        );

        // Set session again, then disconnect company -> clears session & company_id.
        store
            .set_standalone_chat_session(&chat.id, Some("sess-2"))
            .unwrap();
        let detached = store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    company_id: Some(None),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(detached.company_id.is_none());
        assert!(detached.company_name.is_none());
        assert!(
            store
                .get_standalone_chat_internal(&chat.id)
                .unwrap()
                .harness_session_id
                .is_none()
        );

        // Re-attach company, set session, then delete company directly in SQLite -> trigger detaches and wipes session without deleting chat.
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    company_id: Some(Some(co.id.clone())),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .set_standalone_chat_session(&chat.id, Some("sess-3"))
            .unwrap();
        {
            let conn = store.conn();
            conn.execute(
                "DELETE FROM companies WHERE id = ?1",
                params![co.id.as_str()],
            )
            .unwrap();
        }
        let after_delete = store.get_standalone_chat_internal(&chat.id).unwrap();
        assert!(after_delete.chat.company_id.is_none());
        assert!(after_delete.harness_session_id.is_none());
    }

    #[test]
    fn recover_orphaned_standalone_chats_marks_running_failed() {
        let dir = tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let chat = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Orphan".into(),
                adapter: AdapterKind::Codex,
                model: None,
                effort: None,
                company_id: None,
            })
            .unwrap();
        let (_, _, asst, _) = store
            .begin_standalone_chat_turn(&chat.id, "Ping", None)
            .unwrap();
        assert_eq!(asst.status, StandaloneChatMessageStatus::Running);

        let recovered = store.recover_orphaned_standalone_chats().unwrap();
        assert_eq!(recovered, 1);

        let summary = store.get_standalone_chat_summary(&chat.id).unwrap();
        assert!(!summary.is_running);
        let (msgs, _) = store
            .list_standalone_chat_messages(&chat.id, 10, None)
            .unwrap();
        assert_eq!(msgs[1].status, StandaloneChatMessageStatus::Failed);
        assert_eq!(
            msgs[1].error.as_deref(),
            Some("Interrupted because zerohead restarted.")
        );
    }

    #[test]
    fn dir_rejects_traversal_and_expected_config_blocks_toctou() {
        let dir = tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        assert!(
            store
                .standalone_chat_dir(&StandaloneChatId::from("../escape".to_owned()))
                .is_err()
        );
        assert!(
            store
                .standalone_chat_dir(&StandaloneChatId::from("a/b".to_owned()))
                .is_err()
        );

        let chat = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Check".into(),
                adapter: AdapterKind::ClaudeCode,
                model: Some("sonnet".into()),
                effort: None,
                company_id: None,
            })
            .unwrap();
        assert!(store.standalone_chat_dir(&chat.id).is_ok());

        let mismatch = store.begin_standalone_chat_turn(
            &chat.id,
            "Hi",
            Some(ExpectedStandaloneChatConfig {
                adapter: AdapterKind::ClaudeCode,
                model: Some("opus"),
                effort: None,
                company_id: None,
            }),
        );
        assert!(matches!(mismatch, Err(StoreError::Conflict(_))));

        // Company change between resolution snapshot and turn reservation must fail with Conflict.
        let co = store.create_company("Acme").unwrap();
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    company_id: Some(Some(co.id.clone())),
                    ..Default::default()
                },
            )
            .unwrap();
        let company_mismatch = store.begin_standalone_chat_turn(
            &chat.id,
            "Hi",
            Some(ExpectedStandaloneChatConfig {
                adapter: AdapterKind::ClaudeCode,
                model: Some("sonnet"),
                effort: None,
                company_id: None,
            }),
        );
        assert!(matches!(company_mismatch, Err(StoreError::Conflict(_))));
    }

    #[test]
    fn compaction_snapshot_rejects_concurrent_new_and_company_changes() {
        let dir = tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let co = store.create_company("Acme").unwrap();
        let chat = store
            .create_standalone_chat(NewStandaloneChat {
                title: "Compact race".into(),
                adapter: AdapterKind::ClaudeCode,
                model: Some("sonnet".into()),
                effort: None,
                company_id: None,
            })
            .unwrap();
        let (_, _, a1, _) = store
            .begin_standalone_chat_turn(&chat.id, "Turn 1", None)
            .unwrap();
        store
            .finish_standalone_chat_turn(
                &chat.id,
                &a1.id,
                StandaloneChatFinish {
                    content: "Reply 1".into(),
                    status: StandaloneChatMessageStatus::Complete,
                    error: None,
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                    cost_e7: None,
                },
            )
            .unwrap();

        let compact_inv = zerohead_core::SlashInvocation {
            kind: zerohead_core::SlashKind::SessionCommand,
            execution_mode: zerohead_core::SlashExecutionMode::ControlPlane,
            command: "/compact".into(),
            label: "compact".into(),
            surface: Some(zerohead_core::SlashSurface::Chat),
            args: None,
            skill_path: None,
            skill_scope: None,
            scope_agent_id: None,
            harness: None,
        };

        // Snapshot taken before `/new` must fail with Conflict after `/new`.
        let (snap_chat, snap_msgs, snap_latest) = store
            .standalone_chat_compaction_snapshot(&chat.id, 200)
            .unwrap();
        assert_eq!(snap_msgs.len(), 2);
        store.reset_standalone_chat_context(&chat.id).unwrap();
        let err = store.begin_standalone_chat_compaction_turn(
            &chat.id,
            "/compact",
            &compact_inv,
            ExpectedStandaloneChatCompaction {
                config: ExpectedStandaloneChatConfig {
                    adapter: snap_chat.chat.adapter,
                    model: snap_chat.chat.model.as_deref(),
                    effort: snap_chat.chat.effort,
                    company_id: snap_chat.chat.company_id.as_ref(),
                },
                context_reset_before_message_id: snap_chat.context_reset_before_message_id.as_ref(),
                compacted_up_to_message_id: snap_chat.compacted_up_to_message_id.as_ref(),
                latest_message_id: snap_latest.as_ref(),
            },
        );
        assert!(matches!(err, Err(StoreError::Conflict(_))));

        // Snapshot taken before `/company` switch must fail with Conflict after `/company`.
        let (snap2, _, latest2) = store
            .standalone_chat_compaction_snapshot(&chat.id, 200)
            .unwrap();
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    company_id: Some(Some(co.id.clone())),
                    ..Default::default()
                },
            )
            .unwrap();
        let err2 = store.begin_standalone_chat_compaction_turn(
            &chat.id,
            "/compact",
            &compact_inv,
            ExpectedStandaloneChatCompaction {
                config: ExpectedStandaloneChatConfig {
                    adapter: snap2.chat.adapter,
                    model: snap2.chat.model.as_deref(),
                    effort: snap2.chat.effort,
                    company_id: snap2.chat.company_id.as_ref(),
                },
                context_reset_before_message_id: snap2.context_reset_before_message_id.as_ref(),
                compacted_up_to_message_id: snap2.compacted_up_to_message_id.as_ref(),
                latest_message_id: latest2.as_ref(),
            },
        );
        assert!(matches!(err2, Err(StoreError::Conflict(_))));

        // Unpriced assistant turn is counted in unpriced_count (not treated as $0.0000).
        let cost = store.standalone_chat_cost(&chat.id).unwrap();
        assert_eq!(cost.priced_count, 0);
        assert_eq!(cost.unpriced_count, 1);

        // Completed model-backed compaction with no token/cost telemetry preserves adapter and
        // increments unpriced_count.
        let (snap3, _, latest3) = store
            .standalone_chat_compaction_snapshot(&chat.id, 200)
            .unwrap();
        let (_, _, comp_asst, _) = store
            .begin_standalone_chat_compaction_turn(
                &chat.id,
                "/compact",
                &compact_inv,
                ExpectedStandaloneChatCompaction {
                    config: ExpectedStandaloneChatConfig {
                        adapter: snap3.chat.adapter,
                        model: snap3.chat.model.as_deref(),
                        effort: snap3.chat.effort,
                        company_id: snap3.chat.company_id.as_ref(),
                    },
                    context_reset_before_message_id: snap3.context_reset_before_message_id.as_ref(),
                    compacted_up_to_message_id: snap3.compacted_up_to_message_id.as_ref(),
                    latest_message_id: latest3.as_ref(),
                },
            )
            .unwrap();
        let (_, done_comp) = store
            .finish_standalone_chat_compaction(
                &chat.id,
                &comp_asst.id,
                "Summary",
                &a1.id,
                "Compacted 1 earlier message into a summary checkpoint.",
                &compact_inv,
                None,
                None,
                None,
            )
            .unwrap();
        assert_eq!(done_comp.adapter, Some(AdapterKind::ClaudeCode));
        assert_eq!(
            done_comp.message_kind,
            Some(StandaloneChatMessageKind::CommandNotice)
        );
        let cost_after = store.standalone_chat_cost(&chat.id).unwrap();
        assert_eq!(cost_after.priced_count, 0);
        assert_eq!(cost_after.unpriced_count, 2);

        // Adapter change between compaction planning and reservation must fail with Conflict.
        let (snap4, _, latest4) = store
            .standalone_chat_compaction_snapshot(&chat.id, 200)
            .unwrap();
        store
            .update_standalone_chat(
                &chat.id,
                StandaloneChatPatch {
                    adapter: Some(AdapterKind::Opencode),
                    model: Some(None),
                    ..Default::default()
                },
            )
            .unwrap();
        let err4 = store.begin_standalone_chat_compaction_turn(
            &chat.id,
            "/compact",
            &compact_inv,
            ExpectedStandaloneChatCompaction {
                config: ExpectedStandaloneChatConfig {
                    adapter: snap4.chat.adapter,
                    model: snap4.chat.model.as_deref(),
                    effort: snap4.chat.effort,
                    company_id: snap4.chat.company_id.as_ref(),
                },
                context_reset_before_message_id: snap4.context_reset_before_message_id.as_ref(),
                compacted_up_to_message_id: snap4.compacted_up_to_message_id.as_ref(),
                latest_message_id: latest4.as_ref(),
            },
        );
        assert!(matches!(err4, Err(StoreError::Conflict(_))));
    }
}
