//! Standalone continuous chat (`plan/42`, API level 42): install-owned 1-on-1 conversations
//! that default to Independent (no company) and optionally attach read-only company context.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::harness::EffortLevel;
use crate::ids::{CompanyId, StandaloneChatId, StandaloneChatMessageId};
use crate::model::AdapterKind;
use crate::rpc::patch;
use crate::slash::SlashInvocation;

/// Who authored a message in a standalone chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StandaloneChatRole {
    User,
    Assistant,
}

/// Optional semantic kind of a standalone chat message (API level 56).
///
/// Notices are stored with `role = 'assistant'`, `status = 'complete'`, and `invocation_json`
/// populated so no `instance.sqlite` schema rebuild is required; `CommandNotice` is derived when
/// reading `role == Assistant && invocation.is_some()`. Synchronous control-plane notices persist
/// `adapter = NULL`, while model-backed `/compact` notices retain `adapter` (along with `model`
/// and `effort`) so unpriced compactions still count in `/cost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StandaloneChatMessageKind {
    Turn,
    CommandNotice,
}

/// Lifecycle status of a standalone chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StandaloneChatMessageStatus {
    Complete,
    Running,
    Failed,
    Cancelled,
}

/// One standalone chat record (never exposes server-internal `harness_session_id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChat {
    pub id: StandaloneChatId,
    pub title: String,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub company_id: Option<CompanyId>,
    pub archived_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_message_at: i64,
}

/// Summary of a standalone chat for list and header views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatSummary {
    pub id: StandaloneChatId,
    pub title: String,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub company_id: Option<CompanyId>,
    pub archived_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_message_at: i64,
    pub last_preview: Option<String>,
    pub is_running: bool,
    pub company_name: Option<String>,
}

/// One message in a standalone chat transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatMessage {
    pub id: StandaloneChatMessageId,
    pub chat_id: StandaloneChatId,
    pub role: StandaloneChatRole,
    pub content: String,
    pub status: StandaloneChatMessageStatus,
    pub error: Option<String>,
    pub adapter: Option<AdapterKind>,
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_e7: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_kind: Option<StandaloneChatMessageKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub invocation: Option<SlashInvocation>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_independent: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatListResult {
    pub chats: Vec<StandaloneChatSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatGetParams {
    pub chat_id: StandaloneChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_message_id: Option<StandaloneChatMessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatGetResult {
    pub chat: StandaloneChatSummary,
    pub messages: Vec<StandaloneChatMessage>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatCreateResult {
    pub chat: StandaloneChatSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_message: Option<StandaloneChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub assistant_message: Option<StandaloneChatMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatSendParams {
    pub chat_id: StandaloneChatId,
    pub content: String,
}

/// Result of `standalone_chat.send`.
///
/// For model turns (including `/compact`), `user_message` and `assistant_message` are distinct
/// rows. For zero-token control notices (such as `/cost` or `/skills`), both fields carry the
/// same `command_notice` row and clients should deduplicate by message `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatSendResult {
    pub user_message: StandaloneChatMessage,
    pub assistant_message: StandaloneChatMessage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatCancelParams {
    pub chat_id: StandaloneChatId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatCancelResult {
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<StandaloneChatMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatUpdateParams {
    pub chat_id: StandaloneChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterKind>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<EffortLevel>")]
    pub effort: Option<Option<EffortLevel>>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<CompanyId>")]
    pub company_id: Option<Option<CompanyId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatUpdateResult {
    pub chat: StandaloneChatSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatDeleteParams {
    pub chat_id: StandaloneChatId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatDeleteResult {
    pub deleted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn standalone_chat_update_distinguishes_missing_from_null() {
        let base = json!({ "chat_id": "chat-1" });
        let missing: StandaloneChatUpdateParams = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(missing.company_id, None);
        assert_eq!(missing.model, None);
        assert_eq!(missing.effort, None);

        let mut cleared = base.clone();
        cleared["company_id"] = json!(null);
        cleared["model"] = json!(null);
        cleared["effort"] = json!(null);
        let cleared: StandaloneChatUpdateParams = serde_json::from_value(cleared).unwrap();
        assert_eq!(cleared.company_id, Some(None));
        assert_eq!(cleared.model, Some(None));
        assert_eq!(cleared.effort, Some(None));

        let mut set = base;
        set["company_id"] = json!("co-1");
        set["model"] = json!("sonnet");
        set["effort"] = json!("high");
        let set: StandaloneChatUpdateParams = serde_json::from_value(set).unwrap();
        assert_eq!(set.company_id, Some(Some(CompanyId::from("co-1"))));
        assert_eq!(set.model, Some(Some("sonnet".into())));
        assert_eq!(set.effort, Some(Some(EffortLevel::High)));
    }
}
