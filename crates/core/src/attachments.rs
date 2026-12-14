//! Agent media attachments (`plan/44`, API level 44): images, videos, and rich links
//! attached to company tasks/assistant runs or standalone chat messages.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    AgentId, AttachmentId, CommentId, CompanyId, RunId, StandaloneChatId, StandaloneChatMessageId,
    TaskId,
};

/// Maximum size for an image attachment (10 MiB).
pub const MAX_IMAGE_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
/// Maximum size for a video attachment (50 MiB).
pub const MAX_VIDEO_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum number of attachments created by one run or standalone chat turn.
pub const MAX_ATTACHMENTS_PER_RUN: usize = 10;
/// Maximum total media bytes attached by one run or standalone chat turn (100 MiB).
pub const MAX_MEDIA_BYTES_PER_RUN: u64 = 100 * 1024 * 1024;
/// Maximum raw bytes returned by a single `attachments.read` RPC chunk (512 KiB).
/// Base64 expansion (~699 KiB) stays comfortably under Connect's 1 MiB E2EE frame limit.
pub const MAX_ATTACHMENT_CHUNK_BYTES: u32 = 512 * 1024;
/// Maximum display title length in Unicode scalar values.
pub const MAX_ATTACHMENT_TITLE_CHARS: usize = 200;
/// Maximum caption length in Unicode scalar values.
pub const MAX_ATTACHMENT_CAPTION_CHARS: usize = 1_000;
/// Maximum link URL length in bytes.
pub const MAX_ATTACHMENT_URL_BYTES: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AttachmentKind {
    Image,
    Video,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct Attachment {
    pub id: AttachmentId,
    /// Present for company-scoped attachments (Assistants and Tasks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comment_id: Option<CommentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    /// Present for install-level Standalone Chat attachments (`plan/42`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_id: Option<StandaloneChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<StandaloneChatMessageId>,
    pub kind: AttachmentKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub caption: Option<String>,
    /// Canonical MIME type derived from magic-byte sniffing (`None` for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mime_type: Option<String>,
    /// Exact byte size on disk (`None` for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bytes: Option<u64>,
    /// Validated `http://` or `https://` URL (`Some` only for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Absolute local file path on disk (for local TUI viewer; `None` for `Link` or remote if hidden).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub local_path: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AttachmentsListParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AttachmentsListResult {
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AttachmentsReadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_id: Option<StandaloneChatId>,
    pub attachment_id: AttachmentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AttachmentsReadResult {
    pub data_base64: String,
    pub mime_type: String,
    pub offset: u64,
    pub bytes_read: u64,
    pub total_bytes: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AttachmentsDeleteParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_id: Option<StandaloneChatId>,
    pub attachment_id: AttachmentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AttachmentsDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct StandaloneChatAttachmentsParams {
    pub chat_id: StandaloneChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<StandaloneChatMessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StandaloneChatAttachmentsResult {
    pub attachments: Vec<Attachment>,
}
