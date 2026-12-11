//! Personal Assistants (`plan/31`, API level 33): chat-first ongoing conversations with
//! independent agents (`Agent.independent = true`), backed by `TaskKind::Chat`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{AgentId, CompanyId, ProjectId, TaskId, TeamId};
use crate::model::{Task, TaskComment, TaskPriority, TaskStatus};

/// Summary of one chat thread in an assistant's thread list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatThreadSummary {
    pub id: TaskId,
    pub agent_id: AgentId,
    pub title: String,
    pub status: TaskStatus,
    pub last_message_at: i64,
    pub last_preview: String,
    pub has_running_run: bool,
    pub pending_approvals: u32,
    pub unseen_failed: bool,
    pub cost_e7: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AssistantsListThreadsParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantsListThreadsResult {
    pub threads: Vec<ChatThreadSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AssistantsCreateThreadParams {
    pub company_id: CompanyId,
    pub agent_id: AgentId,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantsCreateThreadResult {
    pub thread: Task,
    pub comment: TaskComment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantsSendMessageParams {
    pub company_id: CompanyId,
    pub thread_id: TaskId,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantsSendMessageResult {
    pub comment: TaskComment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AssistantsUpdateThreadParams {
    pub company_id: CompanyId,
    pub thread_id: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantsUpdateThreadResult {
    pub thread: Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AssistantsPromoteToTaskParams {
    pub company_id: CompanyId,
    pub thread_id: TaskId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_team_id: Option<TeamId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<TaskPriority>,
}
