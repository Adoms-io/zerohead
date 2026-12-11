//! The owner's Inbox (`plan/29`, API level 31): one list of everything that wants the owner's
//! eyes, with read/unread and open/done states, plus the types for `flag_for_owner` and
//! `report_up`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    AgentId, ApprovalId, CompanyId, ConnectorId, InboxItemId, RoutineId, RunId, TaskId,
};
use crate::model::{Task, TaskComment};

/// Most characters in an Inbox item's title.
pub const INBOX_TITLE_CHARS: usize = 120;
/// Most characters in an Inbox item's Markdown body.
pub const INBOX_BODY_CHARS: usize = 4_000;
/// Most unread agent-made Inbox items one agent may have open toward the owner at a time.
pub const INBOX_MAX_UNREAD_PER_AGENT: usize = 5;
/// Most open reports one employee may have to its manager at a time.
pub const REPORT_UP_MAX_OPEN_PER_AGENT: usize = 5;
/// How long read/done items stay under Earlier (30 days, in milliseconds).
pub const INBOX_READ_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Decision options bounds.
pub const INBOX_MIN_OPTIONS: usize = 2;
pub const INBOX_MAX_OPTIONS: usize = 4;

/// What kind of thing is in the Inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InboxItemKind {
    /// A question for the owner (from a blocked task or `flag_for_owner`).
    Question,
    /// A choice with 2 to 4 options (from `flag_for_owner`).
    Decision,
    /// Work to check before it goes on (from `flag_for_owner`).
    Review,
    /// Something the owner should know (from `flag_for_owner`; never pushes).
    Note,
    /// A pending approval request.
    Approval,
    /// A team task waiting for the owner to pick an agent.
    TeamTask,
    /// A task an agent moved to In review.
    InReview,
    /// A run that failed or timed out.
    FailedRun,
    /// A routine's task that finished.
    RoutineResult,
    /// A routine that paused itself because its agent was archived or deleted.
    RoutinePaused,
    /// A Composio account an agent needs expired.
    ExpiredAccount,
    /// A low-trust or approval-gated skill proposal waiting for the owner (`plan/33`).
    SkillProposal,
}

impl InboxItemKind {
    /// Items that need an answer or a decision stay open under **Needs you** until answered,
    /// even after they are read. Everything else is done once read.
    pub fn needs_answer(self) -> bool {
        matches!(
            self,
            Self::Question | Self::Decision | Self::Approval | Self::TeamTask | Self::SkillProposal
        )
    }
}

/// Who made an Inbox item: zerohead itself, an agent calling `flag_for_owner` / `report_up`,
/// or a skill proposal waiting for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InboxItemSource {
    System,
    Agent,
    SkillProposal,
}

/// The four kinds an agent may pass to `flag_for_owner` or `report_up`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentFlagKind {
    Question,
    Decision,
    Review,
    Note,
}

impl From<AgentFlagKind> for InboxItemKind {
    fn from(kind: AgentFlagKind) -> Self {
        match kind {
            AgentFlagKind::Question => Self::Question,
            AgentFlagKind::Decision => Self::Decision,
            AgentFlagKind::Review => Self::Review,
            AgentFlagKind::Note => Self::Note,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxItem {
    pub id: InboxItemId,
    pub kind: InboxItemKind,
    pub source: InboxItemSource,
    pub title: String,
    pub body: String,
    /// Choices for a `decision` item (2 to 4). Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<RoutineId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<ApprovalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
    /// Memory proposal ID for `kind = "skill_proposal"` (`plan/33`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// When the owner opened the item (or its task/run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    /// When the item closed (read for to-read items; answered/decided/resolved for needs-you items).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxListParams {
    pub company_id: CompanyId,
    /// Include read/done items from the last 30 days (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_earlier: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxListResult {
    pub items: Vec<InboxItem>,
    /// Count of unread items (`read_at` unset and `done_at` unset).
    pub unread_count: u32,
    /// Count of open items under **Needs you** (`done_at` unset and `kind.needs_answer()`).
    pub needs_count: u32,
}

/// Marks one Inbox item read — or every unread item linked to `task_id` or `run_id` when opening
/// that page. Pass at least one of `item_id`, `task_id` or `run_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxMarkReadParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<InboxItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkReadResult {
    pub items: Vec<InboxItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkAllReadParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkAllReadResult {
    pub marked: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxAnswerParams {
    pub company_id: CompanyId,
    pub item_id: InboxItemId,
    /// For a `decision` item: one of its `options`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    /// Free-text answer (or extra note alongside `choice`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxAnswerResult {
    pub item: InboxItem,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<TaskComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_split_into_needs_answer_and_to_read() {
        for kind in [
            InboxItemKind::Question,
            InboxItemKind::Decision,
            InboxItemKind::Approval,
            InboxItemKind::TeamTask,
        ] {
            assert!(kind.needs_answer(), "{kind:?} should need an answer");
        }
        for kind in [
            InboxItemKind::Review,
            InboxItemKind::Note,
            InboxItemKind::InReview,
            InboxItemKind::FailedRun,
            InboxItemKind::RoutineResult,
            InboxItemKind::RoutinePaused,
            InboxItemKind::ExpiredAccount,
        ] {
            assert!(!kind.needs_answer(), "{kind:?} should be to-read");
        }
    }
}
