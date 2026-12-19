//! Install-wide command catalogs and server-resolved slash invocations.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AdapterKind, AgentId, CompanyId, SkillConnectorStatus, SkillScope, StandaloneChatId,
    StandaloneChatMessage, StandaloneChatSummary, TaskId, TeamId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SlashSurface {
    Chat,
    Assistants,
    Tasks,
    HomeDock,
    Bridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SlashKind {
    ModelCommand,
    SessionCommand,
    HarnessCommand,
    Skill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SlashExecutionMode {
    ControlPlane,
    SkillExpansion,
    NativePassthrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HarnessCommandSource {
    Builtin,
    Disk,
    Passive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessCommandEntry {
    pub name: String,
    pub description: String,
    pub source: HarnessCommandSource,
    pub execution_mode: SlashExecutionMode,
    pub chat_safe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct HarnessCommands {
    pub harness: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_at: Option<i64>,
    pub commands: Vec<HarnessCommandEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct HarnessCommandsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<AdapterKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessCommandsResult {
    pub catalogs: Vec<HarnessCommands>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SlashEntry {
    // Both names omit the leading slash.
    pub name: String,
    pub qualified_name: String,
    pub requires_qualification: bool,
    pub kind: SlashKind,
    pub execution_mode: SlashExecutionMode,
    pub label: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_scope: Option<SkillScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
    pub connector_statuses: Vec<SkillConnectorStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<AdapterKind>,
    pub runs_without_args: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SlashInvocation {
    pub kind: SlashKind,
    pub execution_mode: SlashExecutionMode,
    pub command: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<SlashSurface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_scope: Option<SkillScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<AdapterKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SlashCatalogParams {
    pub surface: SlashSurface,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<StandaloneChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SlashCatalogResult {
    pub entries: Vec<SlashEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, optional_fields)]
pub struct SlashExecuteParams {
    pub surface: SlashSurface,
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<StandaloneChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_agent_update: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum SlashOutcome {
    ControlNotice {
        notice: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        updated_chat: Option<Box<StandaloneChatSummary>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        message: Option<Box<StandaloneChatMessage>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        created_thread_id: Option<TaskId>,
    },
    ConfirmRequired {
        summary: String,
        action_payload: SlashExecuteParams,
    },
    DispatchReady {
        // Absent for literal text, which must bypass native command parsing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        invocation: Option<SlashInvocation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expanded_prompt_preview: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SlashExecuteResult {
    pub outcome: SlashOutcome,
}
