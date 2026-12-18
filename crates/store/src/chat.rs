//! Chat-app bridge storage in `instance.sqlite` (`plan/35`, API level 40).
//!
//! Secrets (`secrets_sealed`, `voice_api_key_sealed`) are stored only in their sealed form;
//! this crate never opens or prints them. Pairing codes are stored only as SHA-256 hex hashes
//! and compared in constant time.

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use zerohead_core::{
    ApprovalId, ChatBridgeConfig, ChatBridgeStatus, ChatChannelStatus, ChatConnectionState,
    ChatPlatform, CompanyId, InboxItemId, TaskId, now_ms,
};

use crate::{Result, Store, StoreError};

/// How long a chat pairing code is valid (10 minutes, matching `connect/PROTOCOL.md` §10.4).
pub const CHAT_PAIR_CODE_LIFETIME_MS: i64 = 10 * 60 * 1000;
/// Delivery history retention (30 days, matching `INBOX_READ_RETENTION_MS`).
pub const CHAT_DELIVERY_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Callback token and inbound event deduplication retention (7 days).
pub const CHAT_CALLBACK_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Rolling window for chat-created task rate limiting (1 hour).
pub const CHAT_RATE_LIMIT_WINDOW_MS: i64 = 60 * 60 * 1000;

/// Stored bridge row (internal; never sent directly to clients).
#[derive(Debug, Clone)]
pub struct StoredChatBridge {
    pub platform: ChatPlatform,
    pub enabled: bool,
    pub config: ChatBridgeConfig,
    pub secrets_sealed: Option<String>,
    pub bot_label: Option<String>,
    pub paired_chat_id: Option<String>,
    pub paired_user_id: Option<String>,
    pub paired_label: Option<String>,
    pub paired_at: Option<i64>,
    pub pair_code_hash: Option<String>,
    pub pair_code_expires_at: Option<i64>,
    pub cursor: Option<String>,
    pub hook_url: Option<String>,
    pub voice_api_key_sealed: Option<String>,
    pub last_connected_at: Option<i64>,
    pub last_error: Option<String>,
    pub updated_at: i64,
}

impl StoredChatBridge {
    pub fn to_status(&self, now: i64) -> ChatChannelStatus {
        let token_set = self.secrets_sealed.is_some();
        let paired = self.paired_chat_id.is_some() && self.paired_user_id.is_some();
        let active_pair_expires = self
            .pair_code_hash
            .as_ref()
            .and(self.pair_code_expires_at)
            .filter(|exp| *exp > now);
        let state = if !token_set {
            ChatConnectionState::Disconnected
        } else if self.last_error.is_some() {
            ChatConnectionState::Error
        } else if !paired {
            ChatConnectionState::AwaitingPair
        } else if !self.enabled || !self.config.enabled {
            ChatConnectionState::Disconnected
        } else {
            ChatConnectionState::Connected
        };
        ChatChannelStatus {
            platform: self.platform,
            state,
            token_set,
            bot_label: self.bot_label.clone(),
            paired,
            paired_label: self.paired_label.clone(),
            pairing_expires_at: active_pair_expires,
            config: self.config.clone(),
            last_connected_at: self.last_connected_at,
            last_error: self.last_error.clone(),
            hook_url: self.hook_url.clone(),
            voice_api_key_set: self.voice_api_key_sealed.is_some(),
        }
    }
}

/// One mirrored message in `chat_deliveries`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChatDelivery {
    pub id: String,
    pub platform: ChatPlatform,
    pub company_id: CompanyId,
    pub inbox_item_id: Option<InboxItemId>,
    pub task_id: Option<TaskId>,
    pub approval_id: Option<ApprovalId>,
    pub kind: String,
    pub external_chat_id: String,
    pub external_message_id: String,
    pub text_snapshot: String,
    pub resolved_at: Option<i64>,
    pub created_at: i64,
}

/// Parameters for recording a new outbound chat delivery.
#[derive(Debug, Clone)]
pub struct NewChatDelivery {
    pub platform: ChatPlatform,
    pub company_id: CompanyId,
    pub inbox_item_id: Option<InboxItemId>,
    pub task_id: Option<TaskId>,
    pub approval_id: Option<ApprovalId>,
    pub kind: String,
    pub external_chat_id: String,
    pub external_message_id: String,
    pub text_snapshot: String,
}

/// One opaque single-use callback token in `chat_callbacks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChatCallback {
    pub token: String,
    pub platform: ChatPlatform,
    pub company_id: CompanyId,
    pub action_kind: String,
    pub target_id: String,
    pub payload_json: String,
    pub expires_at: i64,
    pub consumed_at: Option<i64>,
    pub created_at: i64,
}

/// Parameters for creating an opaque callback token.
#[derive(Debug, Clone)]
pub struct NewChatCallback {
    pub token: String,
    pub platform: ChatPlatform,
    pub company_id: CompanyId,
    pub action_kind: String,
    pub target_id: String,
    pub payload_json: String,
    pub expires_at: i64,
}

/// Result of attempting to consume a callback token atomically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumeCallbackOutcome {
    Consumed(StoredChatCallback),
    AlreadyConsumed,
    Expired,
    NotFound,
}

fn hash_code(code: &str) -> String {
    let normalized = code.trim().to_ascii_uppercase().replace('-', "");
    let digest = Sha256::digest(normalized.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates a 10-character pairing code from an unambiguous alphabet (no 0/O/1/I/L),
/// formatted as `XXXXX-XXXXX`.
pub fn generate_chat_pair_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).expect("OS RNG unavailable");
    let mut out = String::with_capacity(11);
    for (i, b) in bytes.iter().enumerate() {
        if i == 5 {
            out.push('-');
        }
        out.push(ALPHABET[(*b as usize) % ALPHABET.len()] as char);
    }
    out
}

/// Generates a short opaque callback token (`cb:<16 base64url chars>`).
pub fn generate_callback_token() -> String {
    const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS RNG unavailable");
    let mut out = String::with_capacity(19);
    out.push_str("cb:");
    for b in bytes {
        out.push(URL_SAFE[usize::from(b) % 64] as char);
    }
    out
}

fn bridge_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredChatBridge> {
    let platform_str: String = row.get(0)?;
    let platform = ChatPlatform::from_str_name(&platform_str).unwrap_or(ChatPlatform::Telegram);
    let enabled: i64 = row.get(1)?;
    let config_json: String = row.get(2)?;
    let mut config: ChatBridgeConfig = serde_json::from_str(&config_json).unwrap_or_default();
    config.clamp();
    Ok(StoredChatBridge {
        platform,
        enabled: enabled != 0,
        config,
        secrets_sealed: row.get(3)?,
        bot_label: row.get(4)?,
        paired_chat_id: row.get(5)?,
        paired_user_id: row.get(6)?,
        paired_label: row.get(7)?,
        paired_at: row.get(8)?,
        pair_code_hash: row.get(9)?,
        pair_code_expires_at: row.get(10)?,
        cursor: row.get(11)?,
        hook_url: row.get(12)?,
        voice_api_key_sealed: row.get(13)?,
        last_connected_at: row.get(14)?,
        last_error: row.get(15)?,
        updated_at: row.get(16)?,
    })
}

fn delivery_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredChatDelivery> {
    let platform_str: String = row.get(1)?;
    let platform = ChatPlatform::from_str_name(&platform_str).unwrap_or(ChatPlatform::Telegram);
    Ok(StoredChatDelivery {
        id: row.get(0)?,
        platform,
        company_id: CompanyId::from(row.get::<_, String>(2)?),
        inbox_item_id: row.get::<_, Option<String>>(3)?.map(InboxItemId::from),
        task_id: row.get::<_, Option<String>>(4)?.map(TaskId::from),
        approval_id: row.get::<_, Option<String>>(5)?.map(ApprovalId::from),
        kind: row.get(6)?,
        external_chat_id: row.get(7)?,
        external_message_id: row.get(8)?,
        text_snapshot: row.get(9)?,
        resolved_at: row.get(10)?,
        created_at: row.get(11)?,
    })
}

impl Store {
    pub fn get_chat_bridge(&self, platform: ChatPlatform) -> Result<Option<StoredChatBridge>> {
        let row = self
            .conn()
            .query_row(
                "SELECT platform, enabled, config_json, secrets_sealed, bot_label,
                        paired_chat_id, paired_user_id, paired_label, paired_at,
                        pair_code_hash, pair_code_expires_at, cursor, hook_url,
                        voice_api_key_sealed, last_connected_at, last_error, updated_at
                 FROM chat_bridges WHERE platform = ?1",
                [platform.as_str()],
                bridge_from_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn chat_bridge_status(&self) -> Result<ChatBridgeStatus> {
        let now = now_ms();
        let mut channels = Vec::with_capacity(ChatPlatform::ALL.len());
        for platform in ChatPlatform::ALL {
            match self.get_chat_bridge(platform)? {
                Some(row) => channels.push(row.to_status(now)),
                None => channels.push(ChatChannelStatus::disconnected(platform)),
            }
        }
        Ok(ChatBridgeStatus { channels })
    }

    /// Saves or updates sealed credentials and metadata for a platform.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_chat_bridge_credentials(
        &self,
        platform: ChatPlatform,
        secrets_sealed: Option<&str>,
        bot_label: Option<&str>,
        hook_url: Option<&str>,
        voice_api_key_sealed: Option<&str>,
        config: Option<&ChatBridgeConfig>,
    ) -> Result<StoredChatBridge> {
        self.writable()?;
        let now = now_ms();
        let existing = self.get_chat_bridge(platform)?;
        let mut merged_config = config
            .cloned()
            .or_else(|| existing.as_ref().map(|r| r.config.clone()))
            .unwrap_or_default();
        merged_config.clamp();
        let enabled = i64::from(merged_config.enabled);
        let config_json = serde_json::to_string(&merged_config)
            .map_err(|e| StoreError::Invalid(e.to_string()))?;
        let final_secrets = secrets_sealed
            .map(ToOwned::to_owned)
            .or_else(|| existing.as_ref().and_then(|r| r.secrets_sealed.clone()));
        let final_bot_label = bot_label
            .map(ToOwned::to_owned)
            .or_else(|| existing.as_ref().and_then(|r| r.bot_label.clone()));
        let final_hook_url = hook_url
            .map(ToOwned::to_owned)
            .or_else(|| existing.as_ref().and_then(|r| r.hook_url.clone()));
        let final_voice_key = voice_api_key_sealed.map(ToOwned::to_owned).or_else(|| {
            existing
                .as_ref()
                .and_then(|r| r.voice_api_key_sealed.clone())
        });

        let replacing_credentials = secrets_sealed.is_some();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if replacing_credentials {
            tx.execute(
                "INSERT INTO chat_bridges (
                    platform, enabled, config_json, secrets_sealed, bot_label,
                    paired_chat_id, paired_user_id, paired_label, paired_at,
                    pair_code_hash, pair_code_expires_at, cursor,
                    hook_url, voice_api_key_sealed, last_connected_at, last_error, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, NULL, NULL, NULL, NULL, ?6, ?7, NULL, NULL, ?8)
                 ON CONFLICT (platform) DO UPDATE SET
                    enabled = excluded.enabled,
                    config_json = excluded.config_json,
                    secrets_sealed = excluded.secrets_sealed,
                    bot_label = excluded.bot_label,
                    paired_chat_id = NULL,
                    paired_user_id = NULL,
                    paired_label = NULL,
                    paired_at = NULL,
                    pair_code_hash = NULL,
                    pair_code_expires_at = NULL,
                    cursor = NULL,
                    hook_url = excluded.hook_url,
                    voice_api_key_sealed = excluded.voice_api_key_sealed,
                    last_connected_at = NULL,
                    last_error = NULL,
                    updated_at = excluded.updated_at",
                params![
                    platform.as_str(),
                    enabled,
                    config_json,
                    final_secrets,
                    final_bot_label,
                    final_hook_url,
                    final_voice_key,
                    now,
                ],
            )?;
            tx.execute(
                "DELETE FROM chat_deliveries WHERE platform = ?1",
                [platform.as_str()],
            )?;
            tx.execute(
                "DELETE FROM chat_inbound_seen WHERE platform = ?1",
                [platform.as_str()],
            )?;
            tx.execute(
                "DELETE FROM chat_callbacks WHERE platform = ?1",
                [platform.as_str()],
            )?;
        } else {
            tx.execute(
                "INSERT INTO chat_bridges (
                    platform, enabled, config_json, secrets_sealed, bot_label,
                    hook_url, voice_api_key_sealed, last_error, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)
                 ON CONFLICT (platform) DO UPDATE SET
                    enabled = excluded.enabled,
                    config_json = excluded.config_json,
                    secrets_sealed = excluded.secrets_sealed,
                    bot_label = excluded.bot_label,
                    hook_url = excluded.hook_url,
                    voice_api_key_sealed = excluded.voice_api_key_sealed,
                    last_error = NULL,
                    updated_at = excluded.updated_at",
                params![
                    platform.as_str(),
                    enabled,
                    config_json,
                    final_secrets,
                    final_bot_label,
                    final_hook_url,
                    final_voice_key,
                    now,
                ],
            )?;
        }
        tx.commit()?;
        drop(conn);
        self.get_chat_bridge(platform)?
            .ok_or_else(|| StoreError::NotFound(format!("chat bridge {}", platform.as_str())))
    }

    pub fn set_chat_bridge_options(
        &self,
        platform: ChatPlatform,
        mut config: ChatBridgeConfig,
    ) -> Result<StoredChatBridge> {
        self.writable()?;
        config.clamp();
        let now = now_ms();
        let enabled = i64::from(config.enabled);
        let config_json =
            serde_json::to_string(&config).map_err(|e| StoreError::Invalid(e.to_string()))?;
        self.conn().execute(
            "INSERT INTO chat_bridges (platform, enabled, config_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (platform) DO UPDATE SET
                enabled = excluded.enabled,
                config_json = excluded.config_json,
                updated_at = excluded.updated_at",
            params![platform.as_str(), enabled, config_json, now],
        )?;
        self.get_chat_bridge(platform)?
            .ok_or_else(|| StoreError::NotFound(format!("chat bridge {}", platform.as_str())))
    }

    pub fn set_chat_bridge_pair_code(
        &self,
        platform: ChatPlatform,
        code: &str,
        expires_at: i64,
    ) -> Result<()> {
        self.writable()?;
        let hash = hash_code(code);
        let changed = self.conn().execute(
            "UPDATE chat_bridges
             SET pair_code_hash = ?2, pair_code_expires_at = ?3, updated_at = ?4
             WHERE platform = ?1",
            params![platform.as_str(), hash, expires_at, now_ms()],
        )?;
        if changed == 0 {
            return Err(StoreError::Conflict(format!(
                "Configure {} credentials first.",
                platform.display_name()
            )));
        }
        Ok(())
    }

    pub fn cancel_chat_bridge_pair_code(&self, platform: ChatPlatform) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "UPDATE chat_bridges
             SET pair_code_hash = NULL, pair_code_expires_at = NULL, updated_at = ?2
             WHERE platform = ?1",
            params![platform.as_str(), now_ms()],
        )?;
        Ok(())
    }

    /// Verifies a `/pair <CODE>` attempt in constant time and binds `(chat_id, user_id, label)`
    /// as the sole allowed peer on success.
    pub fn redeem_chat_pair_code(
        &self,
        platform: ChatPlatform,
        code: &str,
        chat_id: &str,
        user_id: &str,
        label: &str,
        now: i64,
    ) -> Result<bool> {
        self.writable()?;
        let candidate_hash = hash_code(code);
        let conn = self.conn();
        let row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT pair_code_hash, pair_code_expires_at FROM chat_bridges WHERE platform = ?1",
                [platform.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((Some(stored_hash), Some(expires_at))) = row else {
            return Ok(false);
        };
        if expires_at <= now || !ct_eq(stored_hash.as_bytes(), candidate_hash.as_bytes()) {
            return Ok(false);
        }
        conn.execute(
            "UPDATE chat_bridges
             SET paired_chat_id = ?2,
                 paired_user_id = ?3,
                 paired_label = ?4,
                 paired_at = ?5,
                 pair_code_hash = NULL,
                 pair_code_expires_at = NULL,
                 last_connected_at = ?5,
                 last_error = NULL,
                 updated_at = ?5
             WHERE platform = ?1",
            params![platform.as_str(), chat_id, user_id, label, now],
        )?;
        Ok(true)
    }

    pub fn unpair_chat_bridge(&self, platform: ChatPlatform) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "UPDATE chat_bridges
             SET paired_chat_id = NULL,
                 paired_user_id = NULL,
                 paired_label = NULL,
                 paired_at = NULL,
                 pair_code_hash = NULL,
                 pair_code_expires_at = NULL,
                 updated_at = ?2
             WHERE platform = ?1",
            params![platform.as_str(), now_ms()],
        )?;
        Ok(())
    }

    pub fn remove_chat_bridge(&self, platform: ChatPlatform) -> Result<()> {
        self.writable()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM chat_bridges WHERE platform = ?1",
            [platform.as_str()],
        )?;
        tx.execute(
            "DELETE FROM chat_deliveries WHERE platform = ?1",
            [platform.as_str()],
        )?;
        tx.execute(
            "DELETE FROM chat_inbound_seen WHERE platform = ?1",
            [platform.as_str()],
        )?;
        tx.execute(
            "DELETE FROM chat_callbacks WHERE platform = ?1",
            [platform.as_str()],
        )?;
        tx.execute(
            "DELETE FROM chat_rate_limits WHERE platform = ?1",
            [platform.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_chat_bridge_cursor(&self, platform: ChatPlatform, cursor: &str) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "UPDATE chat_bridges SET cursor = ?2, updated_at = ?3 WHERE platform = ?1",
            params![platform.as_str(), cursor, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_chat_bridge_health(
        &self,
        platform: ChatPlatform,
        connected_at: Option<i64>,
        error: Option<&str>,
    ) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "UPDATE chat_bridges
             SET last_connected_at = COALESCE(?2, last_connected_at),
                 last_error = ?3,
                 updated_at = ?4
             WHERE platform = ?1",
            params![platform.as_str(), connected_at, error, now_ms()],
        )?;
        Ok(())
    }

    // Deliveries

    pub fn record_chat_delivery(&self, new: NewChatDelivery) -> Result<StoredChatDelivery> {
        self.writable()?;
        let id = crate::secret::new_token();
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO chat_deliveries (
                id, platform, company_id, inbox_item_id, task_id, approval_id,
                kind, external_chat_id, external_message_id, text_snapshot,
                resolved_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11)",
            params![
                id,
                new.platform.as_str(),
                new.company_id.as_str(),
                new.inbox_item_id.as_ref().map(InboxItemId::as_str),
                new.task_id.as_ref().map(TaskId::as_str),
                new.approval_id.as_ref().map(ApprovalId::as_str),
                new.kind,
                new.external_chat_id,
                new.external_message_id,
                new.text_snapshot,
                now,
            ],
        )?;
        Ok(StoredChatDelivery {
            id,
            platform: new.platform,
            company_id: new.company_id,
            inbox_item_id: new.inbox_item_id,
            task_id: new.task_id,
            approval_id: new.approval_id,
            kind: new.kind,
            external_chat_id: new.external_chat_id,
            external_message_id: new.external_message_id,
            text_snapshot: new.text_snapshot,
            resolved_at: None,
            created_at: now,
        })
    }

    pub fn find_chat_delivery_by_inbox(
        &self,
        platform: ChatPlatform,
        company_id: &CompanyId,
        inbox_item_id: &InboxItemId,
    ) -> Result<Option<StoredChatDelivery>> {
        let row = self
            .conn()
            .query_row(
                "SELECT id, platform, company_id, inbox_item_id, task_id, approval_id,
                        kind, external_chat_id, external_message_id, text_snapshot,
                        resolved_at, created_at
                 FROM chat_deliveries
                 WHERE platform = ?1 AND company_id = ?2 AND inbox_item_id = ?3
                 ORDER BY created_at DESC LIMIT 1",
                params![
                    platform.as_str(),
                    company_id.as_str(),
                    inbox_item_id.as_str()
                ],
                delivery_from_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn find_chat_delivery_by_approval(
        &self,
        platform: ChatPlatform,
        company_id: &CompanyId,
        approval_id: &ApprovalId,
    ) -> Result<Option<StoredChatDelivery>> {
        let row = self
            .conn()
            .query_row(
                "SELECT id, platform, company_id, inbox_item_id, task_id, approval_id,
                        kind, external_chat_id, external_message_id, text_snapshot,
                        resolved_at, created_at
                 FROM chat_deliveries
                 WHERE platform = ?1 AND company_id = ?2 AND approval_id = ?3
                 ORDER BY created_at DESC LIMIT 1",
                params![platform.as_str(), company_id.as_str(), approval_id.as_str()],
                delivery_from_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn find_chat_delivery_by_message(
        &self,
        platform: ChatPlatform,
        external_chat_id: &str,
        external_message_id: &str,
    ) -> Result<Option<StoredChatDelivery>> {
        let row = self
            .conn()
            .query_row(
                "SELECT id, platform, company_id, inbox_item_id, task_id, approval_id,
                        kind, external_chat_id, external_message_id, text_snapshot,
                        resolved_at, created_at
                 FROM chat_deliveries
                 WHERE platform = ?1 AND external_chat_id = ?2 AND external_message_id = ?3
                 ORDER BY created_at DESC LIMIT 1",
                params![platform.as_str(), external_chat_id, external_message_id],
                delivery_from_row,
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_open_chat_deliveries_for_company(
        &self,
        platform: ChatPlatform,
        company_id: &CompanyId,
    ) -> Result<Vec<StoredChatDelivery>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, platform, company_id, inbox_item_id, task_id, approval_id,
                    kind, external_chat_id, external_message_id, text_snapshot,
                    resolved_at, created_at
             FROM chat_deliveries
             WHERE platform = ?1 AND company_id = ?2
               AND resolved_at IS NULL AND inbox_item_id IS NOT NULL
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(
                params![platform.as_str(), company_id.as_str()],
                delivery_from_row,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_chat_delivery_resolved(&self, id: &str, resolved_at: i64) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "UPDATE chat_deliveries SET resolved_at = ?2 WHERE id = ?1 AND resolved_at IS NULL",
            params![id, resolved_at],
        )?;
        Ok(())
    }

    // Callbacks

    pub fn create_chat_callback(&self, new: NewChatCallback) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "INSERT INTO chat_callbacks (
                token, platform, company_id, action_kind, target_id,
                payload_json, expires_at, consumed_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)",
            params![
                new.token,
                new.platform.as_str(),
                new.company_id.as_str(),
                new.action_kind,
                new.target_id,
                new.payload_json,
                new.expires_at,
                now_ms(),
            ],
        )?;
        Ok(())
    }

    /// Atomically consumes a callback token in one `IMMEDIATE` transaction.
    pub fn consume_chat_callback(
        &self,
        platform: ChatPlatform,
        token: &str,
        now: i64,
    ) -> Result<ConsumeCallbackOutcome> {
        self.writable()?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row: Option<StoredChatCallback> = tx
            .query_row(
                "SELECT token, platform, company_id, action_kind, target_id,
                        payload_json, expires_at, consumed_at, created_at
                 FROM chat_callbacks
                 WHERE token = ?1 AND platform = ?2",
                params![token, platform.as_str()],
                |r| {
                    let plat: String = r.get(1)?;
                    Ok(StoredChatCallback {
                        token: r.get(0)?,
                        platform: ChatPlatform::from_str_name(&plat).unwrap_or(platform),
                        company_id: CompanyId::from(r.get::<_, String>(2)?),
                        action_kind: r.get(3)?,
                        target_id: r.get(4)?,
                        payload_json: r.get(5)?,
                        expires_at: r.get(6)?,
                        consumed_at: r.get(7)?,
                        created_at: r.get(8)?,
                    })
                },
            )
            .optional()?;
        let Some(mut cb) = row else {
            return Ok(ConsumeCallbackOutcome::NotFound);
        };
        if cb.consumed_at.is_some() {
            return Ok(ConsumeCallbackOutcome::AlreadyConsumed);
        }
        if cb.expires_at <= now {
            return Ok(ConsumeCallbackOutcome::Expired);
        }
        let changed = tx.execute(
            "UPDATE chat_callbacks SET consumed_at = ?2 WHERE token = ?1 AND consumed_at IS NULL",
            params![token, now],
        )?;
        if changed == 0 {
            tx.commit()?;
            return Ok(ConsumeCallbackOutcome::AlreadyConsumed);
        }
        // Atomically invalidate sibling callback tokens for the same action group (e.g.
        // approve/reject, voice_confirm/voice_save_note/voice_cancel, team_pick options,
        // decision options) so tapping one button prevents double-execution on any sibling button.
        tx.execute(
            "UPDATE chat_callbacks
             SET consumed_at = ?2
             WHERE platform = ?1
               AND company_id = ?3
               AND target_id = ?4
               AND consumed_at IS NULL
               AND (
                 action_kind = ?5
                 OR (?5 IN ('approve', 'reject') AND action_kind IN ('approve', 'reject'))
                 OR (?5 IN ('voice_confirm', 'voice_save_note', 'voice_cancel') AND action_kind IN ('voice_confirm', 'voice_save_note', 'voice_cancel'))
               )",
            params![
                platform.as_str(),
                now,
                cb.company_id.as_str(),
                cb.target_id,
                cb.action_kind,
            ],
        )?;
        tx.commit()?;
        cb.consumed_at = Some(now);
        Ok(ConsumeCallbackOutcome::Consumed(cb))
    }

    // Inbound deduplication & rate limiting

    /// Records `external_event_id` for `platform`. Returns `true` if this is the first time
    /// seeing it, or `false` if it was already processed.
    pub fn mark_chat_inbound_seen(
        &self,
        platform: ChatPlatform,
        external_event_id: &str,
        now: i64,
    ) -> Result<bool> {
        self.writable()?;
        let changed = self.conn().execute(
            "INSERT OR IGNORE INTO chat_inbound_seen (platform, external_event_id, created_at)
             VALUES (?1, ?2, ?3)",
            params![platform.as_str(), external_event_id, now],
        )?;
        Ok(changed > 0)
    }

    /// Checks whether a new chat-created task is within the rolling 1-hour cap, and if so,
    /// records it atomically. Returns `true` if allowed, `false` if rate-limited.
    pub fn take_chat_task_rate_slot(
        &self,
        platform: ChatPlatform,
        max_per_hour: u32,
        now: i64,
    ) -> Result<bool> {
        self.writable()?;
        let cutoff = now.saturating_sub(CHAT_RATE_LIMIT_WINDOW_MS);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM chat_rate_limits WHERE platform = ?1 AND created_at < ?2",
            params![platform.as_str(), cutoff],
        )?;
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM chat_rate_limits WHERE platform = ?1 AND created_at >= ?2",
            params![platform.as_str(), cutoff],
            |r| r.get(0),
        )?;
        if count >= i64::from(max_per_hour.clamp(1, 30)) {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO chat_rate_limits (platform, created_at) VALUES (?1, ?2)",
            params![platform.as_str(), now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Prunes expired deliveries (30d), callbacks (7d), inbound dedupe rows (7d), and old rate
    /// limit entries (1h).
    pub fn prune_chat_bridge_state(&self, now: i64) -> Result<()> {
        self.writable()?;
        let conn = self.conn();
        conn.execute(
            "DELETE FROM chat_deliveries WHERE created_at < ?1",
            [now.saturating_sub(CHAT_DELIVERY_RETENTION_MS)],
        )?;
        conn.execute(
            "DELETE FROM chat_callbacks WHERE created_at < ?1",
            [now.saturating_sub(CHAT_CALLBACK_RETENTION_MS)],
        )?;
        conn.execute(
            "DELETE FROM chat_inbound_seen WHERE created_at < ?1",
            [now.saturating_sub(CHAT_CALLBACK_RETENTION_MS)],
        )?;
        conn.execute(
            "DELETE FROM chat_rate_limits WHERE created_at < ?1",
            [now.saturating_sub(CHAT_RATE_LIMIT_WINDOW_MS)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_deliveries_callbacks_and_rate_limits_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        // Initially all three platforms are disconnected.
        let status = store.chat_bridge_status().unwrap();
        assert_eq!(status.channels.len(), 3);
        assert!(status.channels.iter().all(|c| !c.token_set && !c.paired));

        // Configure credentials.
        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                Some("v1.sealed"),
                Some("@my_bot"),
                None,
                None,
                None,
            )
            .unwrap();
        let code = generate_chat_pair_code();
        let now = now_ms();
        store
            .set_chat_bridge_pair_code(
                ChatPlatform::Telegram,
                &code,
                now + CHAT_PAIR_CODE_LIFETIME_MS,
            )
            .unwrap();

        // Wrong code fails.
        assert!(
            !store
                .redeem_chat_pair_code(ChatPlatform::Telegram, "WRONG-CODE", "11", "22", "@u", now)
                .unwrap()
        );
        // Right code succeeds and consumes itself.
        assert!(
            store
                .redeem_chat_pair_code(ChatPlatform::Telegram, &code, "11", "22", "@alice", now)
                .unwrap()
        );
        assert!(
            !store
                .redeem_chat_pair_code(ChatPlatform::Telegram, &code, "99", "88", "@eve", now)
                .unwrap()
        );

        let row = store
            .get_chat_bridge(ChatPlatform::Telegram)
            .unwrap()
            .unwrap();
        assert_eq!(row.paired_chat_id.as_deref(), Some("11"));
        assert_eq!(row.paired_user_id.as_deref(), Some("22"));
        assert_eq!(row.paired_label.as_deref(), Some("@alice"));

        // Callback is single-use.
        let token = generate_callback_token();
        store
            .create_chat_callback(NewChatCallback {
                token: token.clone(),
                platform: ChatPlatform::Telegram,
                company_id: CompanyId::from("c1"),
                action_kind: "approve".into(),
                target_id: "ap1".into(),
                payload_json: "{}".into(),
                expires_at: now + 60_000,
            })
            .unwrap();
        assert!(matches!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &token, now)
                .unwrap(),
            ConsumeCallbackOutcome::Consumed(_)
        ));
        assert_eq!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &token, now)
                .unwrap(),
            ConsumeCallbackOutcome::AlreadyConsumed
        );

        // Rate limit enforces cap.
        for _ in 0..2 {
            assert!(
                store
                    .take_chat_task_rate_slot(ChatPlatform::Telegram, 2, now)
                    .unwrap()
            );
        }
        assert!(
            !store
                .take_chat_task_rate_slot(ChatPlatform::Telegram, 2, now)
                .unwrap()
        );
        // After an hour, slot opens again.
        assert!(
            store
                .take_chat_task_rate_slot(
                    ChatPlatform::Telegram,
                    2,
                    now + CHAT_RATE_LIMIT_WINDOW_MS + 1,
                )
                .unwrap()
        );

        // Inbound dedupe.
        assert!(
            store
                .mark_chat_inbound_seen(ChatPlatform::Telegram, "upd:100", now)
                .unwrap()
        );
        assert!(
            !store
                .mark_chat_inbound_seen(ChatPlatform::Telegram, "upd:100", now)
                .unwrap()
        );
    }

    #[test]
    fn sibling_callbacks_are_invalidated_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = now_ms();

        // voice_save_note invalidates voice_confirm and voice_cancel for the same prompt,
        // not a different one.
        let confirm = generate_callback_token();
        let save_note = generate_callback_token();
        let cancel = generate_callback_token();
        let other_confirm = generate_callback_token();
        for (tok, kind, target) in [
            (&confirm, "voice_confirm", "voice:msg1"),
            (&save_note, "voice_save_note", "voice:msg1"),
            (&cancel, "voice_cancel", "voice:msg1"),
            (&other_confirm, "voice_confirm", "voice:msg2"),
        ] {
            store
                .create_chat_callback(NewChatCallback {
                    token: tok.clone(),
                    platform: ChatPlatform::Telegram,
                    company_id: CompanyId::from("c1"),
                    action_kind: kind.into(),
                    target_id: target.into(),
                    payload_json: "{}".into(),
                    expires_at: now + 60_000,
                })
                .unwrap();
        }
        assert!(matches!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &save_note, now)
                .unwrap(),
            ConsumeCallbackOutcome::Consumed(_)
        ));
        assert_eq!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &confirm, now)
                .unwrap(),
            ConsumeCallbackOutcome::AlreadyConsumed
        );
        assert_eq!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &cancel, now)
                .unwrap(),
            ConsumeCallbackOutcome::AlreadyConsumed
        );
        assert!(matches!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &other_confirm, now)
                .unwrap(),
            ConsumeCallbackOutcome::Consumed(_)
        ));

        // team_pick invalidates all other team_pick options for the same task.
        let pick_a = generate_callback_token();
        let pick_b = generate_callback_token();
        for tok in [&pick_a, &pick_b] {
            store
                .create_chat_callback(NewChatCallback {
                    token: tok.clone(),
                    platform: ChatPlatform::Telegram,
                    company_id: CompanyId::from("c1"),
                    action_kind: "team_pick".into(),
                    target_id: "task-1".into(),
                    payload_json: "{}".into(),
                    expires_at: now + 60_000,
                })
                .unwrap();
        }
        assert!(matches!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &pick_a, now)
                .unwrap(),
            ConsumeCallbackOutcome::Consumed(_)
        ));
        assert_eq!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &pick_b, now)
                .unwrap(),
            ConsumeCallbackOutcome::AlreadyConsumed
        );
    }

    #[test]
    fn remove_and_credential_replacement_clear_stale_state_and_scope_message_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = now_ms();

        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                Some("v1.old"),
                Some("@old_bot"),
                None,
                None,
                None,
            )
            .unwrap();
        store
            .set_chat_bridge_cursor(ChatPlatform::Telegram, "999")
            .unwrap();
        let code = generate_chat_pair_code();
        store
            .set_chat_bridge_pair_code(ChatPlatform::Telegram, &code, now + 60_000)
            .unwrap();
        assert!(
            store
                .redeem_chat_pair_code(ChatPlatform::Telegram, &code, "chat-1", "u-1", "@me", now)
                .unwrap()
        );
        store
            .record_chat_delivery(NewChatDelivery {
                platform: ChatPlatform::Telegram,
                company_id: CompanyId::from("c1"),
                inbox_item_id: None,
                task_id: Some(TaskId::from("t1")),
                approval_id: None,
                kind: "task_created".into(),
                external_chat_id: "chat-1".into(),
                external_message_id: "42".into(),
                text_snapshot: "hi".into(),
            })
            .unwrap();
        // Scoped by (platform, external_chat_id, external_message_id).
        assert!(
            store
                .find_chat_delivery_by_message(ChatPlatform::Telegram, "chat-1", "42")
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .find_chat_delivery_by_message(ChatPlatform::Telegram, "chat-2", "42")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .mark_chat_inbound_seen(ChatPlatform::Telegram, "tg:1", now)
                .unwrap()
        );
        let tok = generate_callback_token();
        store
            .create_chat_callback(NewChatCallback {
                token: tok.clone(),
                platform: ChatPlatform::Telegram,
                company_id: CompanyId::from("c1"),
                action_kind: "mark_read".into(),
                target_id: "in-1".into(),
                payload_json: "{}".into(),
                expires_at: now + 60_000,
            })
            .unwrap();

        // Replacing credentials resets cursor, pairing, deliveries, seen events, and callbacks.
        let replaced = store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                Some("v1.new"),
                Some("@new_bot"),
                None,
                None,
                None,
            )
            .unwrap();
        assert!(replaced.cursor.is_none());
        assert!(replaced.paired_chat_id.is_none());
        assert!(replaced.paired_user_id.is_none());
        assert!(
            store
                .find_chat_delivery_by_message(ChatPlatform::Telegram, "chat-1", "42")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .mark_chat_inbound_seen(ChatPlatform::Telegram, "tg:1", now)
                .unwrap(),
            "seen table should be cleared on credential replacement"
        );
        assert_eq!(
            store
                .consume_chat_callback(ChatPlatform::Telegram, &tok, now)
                .unwrap(),
            ConsumeCallbackOutcome::NotFound
        );

        // Record new state, then remove_chat_bridge clears everything.
        store
            .record_chat_delivery(NewChatDelivery {
                platform: ChatPlatform::Telegram,
                company_id: CompanyId::from("c1"),
                inbox_item_id: None,
                task_id: Some(TaskId::from("t2")),
                approval_id: None,
                kind: "task_created".into(),
                external_chat_id: "chat-2".into(),
                external_message_id: "99".into(),
                text_snapshot: "hi".into(),
            })
            .unwrap();
        store.remove_chat_bridge(ChatPlatform::Telegram).unwrap();
        assert!(
            store
                .get_chat_bridge(ChatPlatform::Telegram)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .find_chat_delivery_by_message(ChatPlatform::Telegram, "chat-2", "99")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .mark_chat_inbound_seen(ChatPlatform::Telegram, "tg:1", now)
                .unwrap(),
            "seen table should be cleared on remove_chat_bridge"
        );
    }
}
