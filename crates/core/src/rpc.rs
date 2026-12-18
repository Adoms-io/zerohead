//! The client protocol (design section 3): the envelope, error codes, and a params struct and a
//! result struct for every method.

use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::attachments::*;
use crate::chat::*;
use crate::composio::*;
use crate::connect::{ConnectStatus, RemoteBinding, RemoteComputer};
use crate::connectors::*;
use crate::fs::*;
use crate::governance::*;
use crate::harness::{
    HarnessInfo, HarnessModelsParams, HarnessModelsResult, OpenRouterModelsParams,
    OpenRouterModelsResult,
};
use crate::ids::*;
use crate::model::*;
use crate::openrouter::*;
use crate::run_event::RunLogEntry;
use crate::slash::*;
use crate::standalone_chat::*;
use crate::update::{UpdateDismissNotesParams, UpdateSetModeParams, UpdateStatus};
use crate::worktrees::*;

/// `{"id":"7","method":"tasks.create","params":{…}}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Request {
    pub id: String,
    pub method: String,
    #[serde(default)]
    #[ts(optional)]
    pub params: Option<serde_json::Value>,
}

/// `{"id":"7","ok":true,"result":{…}}` or `{"id":"7","ok":false,"error":{…}}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
#[ts(export)]
pub enum Response {
    Success {
        id: String,
        #[ts(type = "true")]
        ok: bool,
        result: serde_json::Value,
    },
    Failure {
        id: String,
        #[ts(type = "false")]
        ok: bool,
        error: RpcError,
    },
}

impl Response {
    pub fn success(id: String, result: serde_json::Value) -> Self {
        Self::Success {
            id,
            ok: true,
            result,
        }
    }

    pub fn failure(id: String, error: RpcError) -> Self {
        Self::Failure {
            id,
            ok: false,
            error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    Unauthenticated,
    Forbidden,
    NotFound,
    Invalid,
    Conflict,
    BudgetExceeded,
    /// Spend could not be recorded for the company; the owner must acknowledge it.
    BudgetFault,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, thiserror::Error)]
#[error("{message}")]
#[ts(export)]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn unauthenticated(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unauthenticated, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Forbidden, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Invalid, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    pub fn budget_exceeded(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BudgetExceeded, message)
    }

    pub fn budget_fault(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BudgetFault, message)
    }
}

/// Every method name, in the order of the design's table.
pub const METHODS: [&str; 206] = [
    "auth.login",
    "events.subscribe",
    "events.unsubscribe",
    "devices.list",
    "devices.revoke",
    "companies.list",
    "companies.create",
    "companies.get",
    "companies.update",
    "companies.settings",
    "companies.update_settings",
    "projects.list",
    "projects.create",
    "projects.update",
    "projects.inspect_git",
    "agents.list",
    "agents.get",
    "agents.create",
    "agents.update",
    "agents.run_now",
    "tasks.list",
    "tasks.get",
    "tasks.create",
    "tasks.update",
    "tasks.comment",
    "tasks.comments",
    "runs.list",
    "runs.get",
    "runs.log",
    "runs.cancel",
    "runs.mark_seen",
    "activity.list",
    "memory.list",
    "memory.read",
    "memory.write",
    "memory.delete",
    "memory.search",
    "memory.changes",
    "memory.change_diff",
    "memory.undo",
    "memory.proposals",
    "memory.approve",
    "memory.reject",
    "costs.summary",
    "costs.by_task",
    "budgets.list",
    "budgets.set",
    "budgets.delete",
    "budgets.incidents",
    "budgets.acknowledge_fault",
    "usage.windows",
    "usage.clear",
    "approvals.list",
    "approvals.get",
    "approvals.decide",
    "connectors.presets",
    "connectors.list",
    "connectors.create",
    "connectors.update",
    "connectors.set_credential",
    "connectors.delete",
    "connectors.test",
    "connectors.set_tool_approval",
    "connectors.grant",
    "connectors.revoke",
    "connectors.grants",
    "connectors.calls",
    "push.public_key",
    "push.subscribe",
    "push.unsubscribe",
    "push.test",
    "push.set_live",
    "connect.status",
    "connect.refuse",
    "connect.allow",
    "connect.account",
    "connect.pair_start",
    "connect.pair_cancel",
    "connect.remove_device",
    "remotes.list",
    "remotes.add_by_code",
    "remotes.rename",
    "remotes.remove",
    "harness.list",
    "harness.check",
    "harness.connect",
    "harness.disconnect",
    "harness.install",
    "harness.waiting",
    "harness.models",
    "harness.commands",
    "slash.catalog",
    "slash.execute",
    "openrouter.models",
    "composio.status",
    "composio.set_key",
    "composio.remove_key",
    "composio.test_key",
    "composio.toolkits",
    "composio.connect",
    "composio.import",
    "composio.accounts",
    "composio.disconnect",
    "composio.toolkit_tools",
    "composio.update_version",
    "composio.set_triggers",
    "composio.cli_status",
    "composio.cli_login",
    "composio.cli_logout",
    "composio.cli_install",
    "triggers.list",
    "triggers.types",
    "triggers.create",
    "triggers.update",
    "triggers.delete",
    "triggers.events",
    "routines.list",
    "routines.create",
    "routines.update",
    "routines.pause",
    "routines.resume",
    "routines.delete",
    "routines.run_now",
    "teams.list",
    "teams.create",
    "teams.update",
    "teams.delete",
    "inbox.list",
    "inbox.mark_read",
    "inbox.mark_all_read",
    "inbox.answer",
    "assistants.list_threads",
    "assistants.create_thread",
    "assistants.send_message",
    "assistants.update_thread",
    "assistants.promote_to_task",
    "fallback.cooldowns",
    "fallback.clear_cooldown",
    "personal_skills.list",
    "personal_skills.get",
    "personal_skills.save",
    "personal_skills.delete",
    "personal_skills.undo",
    "personal_skills.scan",
    "personal_skills.import",
    "personal_skills.sources.list",
    "personal_skills.sources.add",
    "personal_skills.sources.remove",
    "personal_skills.sources.sync",
    "skills.list",
    "skills.get",
    "skills.save",
    "skills.feedback",
    "skills.run_context",
    "skills.scan",
    "skills.import",
    "skills.sources.list",
    "skills.sources.add",
    "skills.sources.remove",
    "skills.sources.sync",
    "update.dismiss_notes",
    "templates.list",
    "companies.export",
    "companies.import_preview",
    "companies.import",
    "tasks.worktree_diff",
    "tasks.worktree_file_diff",
    "tasks.worktree_merge",
    "tasks.worktree_open_pr",
    "tasks.worktree_discard",
    "environments.check",
    "chat.status",
    "chat.configure",
    "chat.remove",
    "chat.pair_start",
    "chat.pair_cancel",
    "chat.unpair",
    "chat.set_options",
    "chat.test",
    "standalone_chat.list",
    "standalone_chat.get",
    "standalone_chat.create",
    "standalone_chat.send",
    "standalone_chat.cancel",
    "standalone_chat.update",
    "standalone_chat.delete",
    "fs.list_dirs",
    "fs.create_dir",
    "attachments.list",
    "attachments.read",
    "attachments.delete",
    "attachments.upload_start",
    "attachments.upload_chunk",
    "attachments.upload_finish",
    "attachments.upload_abort",
    "attachments.list_company",
    "standalone_chat.attachments",
    "voice.status",
    "voice.configure",
    "voice.test",
    "capture.audio_start",
    "capture.audio_chunk",
    "capture.audio_finish",
    "capture.audio_abort",
    "capture.create",
    "people.resolve",
];

// Plain HTTP: the routes a WebSocket can't serve.

/// `GET /api/health`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Health {
    #[ts(type = "true")]
    pub ok: bool,
    pub version: String,
}

/// Body of `POST /api/pair`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairRequest {
    /// The one-time code printed by `zerohead pair`.
    pub code: String,
    /// What to call this device in the device list.
    pub device_name: String,
}

/// Answer of `POST /api/pair`. The token is shown once and is what `auth.login` takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairResponse {
    pub token: String,
    pub device_id: DeviceId,
}

/// Body of a failed HTTP request: `{"error":{"code":"…","message":"…"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ErrorBody {
    pub error: RpcError,
}

/// For update params where a field can be left alone, cleared or set: a missing field is
/// `None`, `null` is `Some(None)` and a value is `Some(Some(value))`.
pub(crate) fn patch<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Params or result with nothing in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Empty {}

// Session

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthLoginParams {
    /// The device token returned by `POST /api/pair`.
    pub token: String,
    /// Binds this connection to a remembered computer. Omitted: this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote_id: Option<RemoteId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuthLoginResult {
    pub device: Device,
    /// The server's version and levels. Always sent; optional for clients, which count a
    /// missing one as level 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server: Option<crate::connect::ServerInfo>,
    /// Set when this connection is bound to a remembered computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote: Option<RemoteBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EventsSubscribeParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EventsUnsubscribeParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DevicesListResult {
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DevicesRevokeParams {
    pub device_id: DeviceId,
}

// Companies

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompaniesListResult {
    pub companies: Vec<Company>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompaniesCreateParams {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompaniesGetParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompaniesUpdateParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompanyResult {
    pub company: Company,
}

// Projects

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectsListParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectsListResult {
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ProjectsCreateParams {
    pub company_id: CompanyId,
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<SandboxMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_config: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ProjectsUpdateParams {
    pub company_id: CompanyId,
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "string | null")]
    pub base_branch: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<SandboxMode>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<serde_json::Value>")]
    pub environment_config: Option<Option<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectResult {
    pub project: Project,
}

// Agents

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentsListParams {
    pub company_id: CompanyId,
    /// `true` lists only archived agents. Without it, active and paused agents as before.
    /// (API level 9.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    /// `true` lists only deleted agents, their settings emptied, so past runs, costs and activity
    /// can still name them. Wins over `archived`. (API level 9.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentsListResult {
    pub agents: Vec<Agent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentsGetParams {
    pub company_id: CompanyId,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentsCreateParams {
    pub company_id: CompanyId,
    pub name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports_to: Option<AgentId>,
    pub adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_config: Option<serde_json::Value>,
    /// Defaults to `trusted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<AgentTrust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_interval_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// When true, create an introduction task assigned to the new agent and wake it once so it
    /// can read company memory and write its own instructions. Defaults to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduce: Option<bool>,
    /// The agent works on its own (`plan/14`). Only with no `reports_to`. Defaults to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub independent: Option<bool>,
    /// When true, the agent is created paused (`plan/16`): with `introduce`, its introduction
    /// task and wakeup are made and wait until the owner resumes it. Defaults to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// The projects to attach to the agent (API level 50). The default project, when set, must
    /// be in this list; with exactly one project it becomes the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_ids: Option<Vec<ProjectId>>,
    /// The project a work task without an explicit project belongs to (API level 50). It must be
    /// in `project_ids` when that is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_project_id: Option<ProjectId>,
    /// `true` or `false` for this agent; `null` or left out follows the company's setting
    /// (`plan/49`, API level 51).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_subagent_control: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentsUpdateParams {
    pub company_id: CompanyId,
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `null` moves the agent to the top of the tree.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "AgentId | null")]
    pub reports_to: Option<Option<AgentId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter_config: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<AgentTrust>,
    /// `null` turns the heartbeat off.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "number | null")]
    pub heartbeat_interval_s: Option<Option<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Turns working on its own on or off. On only with no manager (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub independent: Option<bool>,
    /// `true` or `false` for this agent; `null` follows the company's setting.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "boolean | null")]
    pub can_edit_own_instructions: Option<Option<bool>>,
    /// `true` or `false` for this agent; `null` follows the company's setting.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "boolean | null")]
    pub use_all_connectors: Option<Option<bool>>,
    /// Puts the agent in a team, or `null` takes it out (`plan/22`, API level 19).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<crate::ids::TeamId>")]
    pub team_id: Option<Option<crate::ids::TeamId>>,
    /// Ordered fallback models for this agent (`plan/32`, API level 33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_chain: Option<Vec<crate::fallback::FallbackTarget>>,
    /// Fallback mode (`inherit`, `custom`, `off`), or `null` to reset to `inherit` (`plan/32`).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<crate::fallback::FallbackMode>")]
    pub fallback_mode: Option<Option<crate::fallback::FallbackMode>>,
    /// Per-agent workspace mode override, or `null` to follow the project (`plan/34`, API level 39).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<WorkspaceMode>")]
    pub workspace_mode: Option<Option<WorkspaceMode>>,
    /// Replaces the whole set of attached projects (API level 50); an empty list detaches all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_ids: Option<Vec<ProjectId>>,
    /// The project a work task without an explicit project belongs to (API level 50); `null`
    /// clears it. When set it must be in the attached set.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<ProjectId>")]
    pub default_project_id: Option<Option<ProjectId>>,
    /// `true` or `false` for this agent; `null` follows the company's setting (`plan/49`,
    /// API level 51).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, type = "boolean | null")]
    pub full_subagent_control: Option<Option<bool>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompanySettingsParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompanySettingsUpdateParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_edit_own_instructions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_hire_without_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_use_all_connectors: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_calls_need_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_delete_without_approval: Option<bool>,
    /// Company-wide default ordered fallback chain (`plan/32`, API level 34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_fallback_chain: Option<Vec<crate::fallback::FallbackTarget>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_skills_need_approval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace_mode: Option<WorkspaceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_trust_requires_sandbox: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granular_connector_access: Option<bool>,
    /// Full sub-agent control for managing agents by default (`plan/49`, API level 51).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_full_subagent_control: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompanySettingsResult {
    pub settings: CompanySettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentsRunNowParams {
    pub company_id: CompanyId,
    pub agent_id: AgentId,
    /// The task to work on. Without one the agent looks at its own task list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentResult {
    pub agent: Agent,
}

// Tasks

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TasksListParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TaskStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    /// Only the tasks this routine made (API level 17).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<RoutineId>,
    /// Filter by task kind (API level 33). Omitted excludes `chat` unless `include_chat` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TaskKind>,
    /// Include `chat` threads when `kind` is omitted (API level 33; default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_chat: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksListResult {
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksGetParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TasksCreateParams {
    pub company_id: CompanyId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Defaults to `todo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TaskStatus>,
    /// Defaults to `work`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TaskKind>,
    /// Defaults to `medium`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<TaskPriority>,
    /// The project this task belongs to (API level 50): omitted, a work task inherits its
    /// assignee's `default_project_id`; an explicit `null` makes it projectless; an id sets it.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<ProjectId>")]
    pub project_id: Option<Option<ProjectId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_agent_id: Option<AgentId>,
    /// Gives the task to a team instead of an agent (API level 21).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_team_id: Option<TeamId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<Vec<TaskId>>,
    /// Optional per-task workspace mode override (`plan/34`, API level 34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    /// Per-task model override (`plan/49`, API level 49).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    /// Per-task effort override (`plan/49`, API level 49).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub staged_upload_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TasksUpdateParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TaskStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<TaskPriority>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub project_id: Option<Option<ProjectId>>,
    /// `null` unassigns the task.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub assignee_agent_id: Option<Option<AgentId>>,
    /// Gives the task to a team (API level 21); `null` takes it from its team. An agent
    /// assignee and a team are never both set: setting one clears the other.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub assignee_team_id: Option<Option<TeamId>>,
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub parent_task_id: Option<Option<TaskId>>,
    /// Replaces the whole list of blockers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<Vec<TaskId>>,
    /// Per-task workspace mode override, or `null` to follow the agent/project (`plan/34`).
    /// Locked once a worktree is created.
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<WorkspaceMode>")]
    pub workspace_mode: Option<Option<WorkspaceMode>>,
    /// Per-task model override, or `null` to follow the agent (`plan/49`).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub model_override: Option<Option<String>>,
    /// Per-task effort override, or `null` to follow the agent (`plan/49`).
    #[serde(
        default,
        deserialize_with = "patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub effort_override: Option<Option<String>>,
    /// When `true` alongside `status: "done"`, atomically marks all open non-chat descendant
    /// subtasks `done` in the same transaction (API level 48). Defaults to `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable, type = "boolean")]
    pub include_subtasks: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskResult {
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksCommentParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub staged_upload_ids: Option<Vec<String>>,
    pub company_id: CompanyId,
    pub task_id: TaskId,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CommentResult {
    pub comment: TaskComment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksCommentsParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksCommentsResult {
    pub comments: Vec<TaskComment>,
}

// Runs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RunsListParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Only the failed runs the owner has not opened yet (`seen_at` unset): the failed runs
    /// that need the owner (`plan/07` §2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen_failed: Option<bool>,
    /// Newest first. Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunsListResult {
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunsGetParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunResult {
    pub run: Run,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RunsLogParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
    /// Only entries after this `seq`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunsLogResult {
    pub entries: Vec<RunLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunsCancelParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunsMarkSeenParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
}

// Activity

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ActivityListParams {
    pub company_id: CompanyId,
    /// Newest first. Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActivityListResult {
    pub activity: Vec<Activity>,
}

// Memory

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemoryListParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryListResult {
    pub pages: Vec<MemoryPageInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryReadParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryPageResult {
    pub page: MemoryPage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemoryWriteParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub path: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Expected current revision of the page, or `"absent"` when creating a new page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemoryDeleteParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Expected current revision of the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryWriteResult {
    pub change: MemoryChange,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChangeResult {
    pub change: MemoryChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemorySearchParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub query: String,
    /// Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemorySearchResult {
    pub hits: Vec<MemorySearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemoryChangesParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    /// Newest first. Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Return changes strictly older than this change ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Return only changes that touched this page path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChangesResult {
    pub changes: Vec<MemoryChange>,
    /// Pass as `before` to load the next page; omitted when there are no older changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChangeDiffParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub change_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChangeDiffResult {
    pub change_id: String,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryUndoParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub change_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryProposalsParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryProposalsResult {
    pub proposals: Vec<MemoryProposal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryApproveParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub proposal_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct MemoryRejectParams {
    pub company_id: CompanyId,
    /// Work on this agent's own memory instead of the company's (`plan/14`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    pub proposal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

// zerohead Connect

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectStatusResult {
    pub status: ConnectStatus,
    /// The server's version and levels. Always sent; optional for clients, which count a
    /// missing one as level 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server: Option<crate::connect::ServerInfo>,
    /// The Connect service this computer offers to link to when it is not linked yet (level 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_service_url: Option<String>,
}

/// `connect.refuse` and `connect.allow`: one device, by its ID at the Connect service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectDeviceParams {
    pub connect_device_id: String,
}

// Agent harnesses

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessesResult {
    pub harnesses: Vec<HarnessInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessResult {
    pub harness: HarnessInfo,
    /// Something the owner should know about what was done, in words. `harness.disconnect` says
    /// here what it left behind when it could not remove zerohead's entry from a settings file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub notice: Option<String>,
}

/// `harness.disconnect`: one harness. Only `claude_code`, `codex`,
/// `opencode`, `cursor` and `pi` are harnesses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessParams {
    pub harness: AdapterKind,
}

/// `harness.install`. `confirm` must be the exact command the app showed (`install.command` of
/// the harness's row): the app sends it only from its second press, and the server refuses an
/// install without it. A device that is paired may install, through Connect too: the owner
/// controls the computer from it on purpose (`plan/05` §5, "Harnesses").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct HarnessInstallParams {
    pub harness: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

/// `harness.waiting`: the agents of a company whose harness is not connected and how many wake-ups
/// each has waiting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessWaitingParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessWaiting {
    pub agent_id: AgentId,
    pub harness: AdapterKind,
    /// Wake-ups pending for the agent. They run when the owner connects the harness, except
    /// those older than seven days, which are dropped then.
    pub runs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessWaitingResult {
    pub agents: Vec<HarnessWaiting>,
}

/// `harness.check` and `harness.connect`. `path` names the program when it is not on `PATH`
/// (a full path to the file); without it zerohead looks on `PATH` and in the folders the vendors'
/// installers use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct HarnessConnectParams {
    pub harness: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `connect.account`: signs in to the Connect service for the owner and links this computer to
/// that account, as `zerohead connect` does (level 5). The service is the one this computer is
/// set to offer (`default_service_url`), never one the request names.
///
/// The server reads `password` apart from the rest (it takes it out before the other fields are
/// parsed, so no error can quote it), never stores it and never logs it. It is a field here only
/// so the web app's type for the call is complete; the server's own copy of this type has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectAccountParams {
    pub mode: ConnectAccountMode,
    pub email: String,
    pub password: String,
    /// The owner's name, for a new account (`sign_up`).
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    /// "Email me news about zerohead", for a new account (`sign_up`). Left out or `false`, the
    /// account is not opted in. `true` only asks: the service sends the address a confirmation
    /// email, and nobody is opted in before its link is pressed. An app sends it only to a
    /// computer of API level 15 or newer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub marketing_opt_in: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectAccountMode {
    SignIn,
    SignUp,
}

/// `remotes.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemotesListResult {
    pub remotes: Vec<RemoteComputer>,
    /// This computer's own name (`ZEROHEAD_COMPUTER_NAME`, else `COMPUTERNAME`, else `HOSTNAME`,
    /// else "This computer").
    pub local_name: String,
}

/// `remotes.add_by_code`. `code` is read apart from the other fields before they are parsed, so
/// an error cannot quote it. It is a field here so the web app's type for the call is complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RemotesAddByCodeParams {
    pub code: String,
    /// The name to show. Omitted: the other computer's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `remotes.add_by_code` and `remotes.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemoteResult {
    pub remote: RemoteComputer,
}

/// `remotes.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemotesRenameParams {
    pub remote_id: RemoteId,
    pub name: String,
}

/// `remotes.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemotesRemoveParams {
    pub remote_id: RemoteId,
}

/// What `connect.pair_start` returns: the code, once, and where to enter it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectPairStartResult {
    /// `ABCDE-FGHJK`. Only this answer carries it.
    pub code: String,
    pub expires_at: i64,
    /// The service's address, as the person types it.
    pub service_url: String,
    /// The same service with the code filled in (`<service>/#code=ABCDE-FGHJK`, a fragment, so the browser never sends the code to the service).
    pub link_url: String,
    pub status: ConnectStatus,
}

/// The params and result types of one method. Only used to give the web app a typed method
/// table; see [`Methods`].
#[derive(TS)]
#[ts(export)]
pub struct MethodDef<P, R> {
    pub params: P,
    pub result: R,
}

/// Every method with its params and result types, exported so the web app can type its client
/// from the method name. Never built in Rust.
#[derive(TS)]
#[ts(export)]
pub struct Methods {
    #[ts(rename = "auth.login")]
    pub auth_login: MethodDef<AuthLoginParams, AuthLoginResult>,
    #[ts(rename = "events.subscribe")]
    pub events_subscribe: MethodDef<EventsSubscribeParams, Empty>,
    #[ts(rename = "events.unsubscribe")]
    pub events_unsubscribe: MethodDef<EventsUnsubscribeParams, Empty>,
    #[ts(rename = "devices.list")]
    pub devices_list: MethodDef<Empty, DevicesListResult>,
    #[ts(rename = "devices.revoke")]
    pub devices_revoke: MethodDef<DevicesRevokeParams, Empty>,
    #[ts(rename = "companies.list")]
    pub companies_list: MethodDef<Empty, CompaniesListResult>,
    #[ts(rename = "companies.create")]
    pub companies_create: MethodDef<CompaniesCreateParams, CompanyResult>,
    #[ts(rename = "companies.get")]
    pub companies_get: MethodDef<CompaniesGetParams, CompanyResult>,
    #[ts(rename = "companies.update")]
    pub companies_update: MethodDef<CompaniesUpdateParams, CompanyResult>,
    #[ts(rename = "companies.settings")]
    pub companies_settings: MethodDef<CompanySettingsParams, CompanySettingsResult>,
    #[ts(rename = "companies.update_settings")]
    pub companies_update_settings: MethodDef<CompanySettingsUpdateParams, CompanySettingsResult>,
    #[ts(rename = "projects.list")]
    pub projects_list: MethodDef<ProjectsListParams, ProjectsListResult>,
    #[ts(rename = "projects.create")]
    pub projects_create: MethodDef<ProjectsCreateParams, ProjectResult>,
    #[ts(rename = "projects.update")]
    pub projects_update: MethodDef<ProjectsUpdateParams, ProjectResult>,
    #[ts(rename = "agents.list")]
    pub agents_list: MethodDef<AgentsListParams, AgentsListResult>,
    #[ts(rename = "agents.get")]
    pub agents_get: MethodDef<AgentsGetParams, AgentResult>,
    #[ts(rename = "agents.create")]
    pub agents_create: MethodDef<AgentsCreateParams, AgentResult>,
    #[ts(rename = "agents.update")]
    pub agents_update: MethodDef<AgentsUpdateParams, AgentResult>,
    #[ts(rename = "agents.run_now")]
    pub agents_run_now: MethodDef<AgentsRunNowParams, Empty>,
    #[ts(rename = "agents.archive")]
    pub agents_archive: MethodDef<AgentsGetParams, AgentResult>,
    #[ts(rename = "agents.restore")]
    pub agents_restore: MethodDef<AgentsGetParams, AgentResult>,
    #[ts(rename = "agents.delete")]
    pub agents_delete: MethodDef<AgentsGetParams, Empty>,
    #[ts(rename = "tasks.list")]
    pub tasks_list: MethodDef<TasksListParams, TasksListResult>,
    #[ts(rename = "tasks.get")]
    pub tasks_get: MethodDef<TasksGetParams, TaskResult>,
    #[ts(rename = "tasks.create")]
    pub tasks_create: MethodDef<TasksCreateParams, TaskResult>,
    #[ts(rename = "tasks.update")]
    pub tasks_update: MethodDef<TasksUpdateParams, TaskResult>,
    #[ts(rename = "tasks.comment")]
    pub tasks_comment: MethodDef<TasksCommentParams, CommentResult>,
    #[ts(rename = "tasks.comments")]
    pub tasks_comments: MethodDef<TasksCommentsParams, TasksCommentsResult>,
    #[ts(rename = "runs.list")]
    pub runs_list: MethodDef<RunsListParams, RunsListResult>,
    #[ts(rename = "runs.get")]
    pub runs_get: MethodDef<RunsGetParams, RunResult>,
    #[ts(rename = "runs.log")]
    pub runs_log: MethodDef<RunsLogParams, RunsLogResult>,
    #[ts(rename = "runs.cancel")]
    pub runs_cancel: MethodDef<RunsCancelParams, Empty>,
    #[ts(rename = "runs.mark_seen")]
    pub runs_mark_seen: MethodDef<RunsMarkSeenParams, RunResult>,
    #[ts(rename = "activity.list")]
    pub activity_list: MethodDef<ActivityListParams, ActivityListResult>,
    #[ts(rename = "memory.list")]
    pub memory_list: MethodDef<MemoryListParams, MemoryListResult>,
    #[ts(rename = "memory.read")]
    pub memory_read: MethodDef<MemoryReadParams, MemoryPageResult>,
    #[ts(rename = "memory.write")]
    pub memory_write: MethodDef<MemoryWriteParams, MemoryWriteResult>,
    #[ts(rename = "memory.delete")]
    pub memory_delete: MethodDef<MemoryDeleteParams, MemoryChangeResult>,
    #[ts(rename = "memory.search")]
    pub memory_search: MethodDef<MemorySearchParams, MemorySearchResult>,
    #[ts(rename = "memory.changes")]
    pub memory_changes: MethodDef<MemoryChangesParams, MemoryChangesResult>,
    #[ts(rename = "memory.change_diff")]
    pub memory_change_diff: MethodDef<MemoryChangeDiffParams, MemoryChangeDiffResult>,
    #[ts(rename = "memory.undo")]
    pub memory_undo: MethodDef<MemoryUndoParams, MemoryChangeResult>,
    #[ts(rename = "memory.proposals")]
    pub memory_proposals: MethodDef<MemoryProposalsParams, MemoryProposalsResult>,
    #[ts(rename = "memory.approve")]
    pub memory_approve: MethodDef<MemoryApproveParams, MemoryChangeResult>,
    #[ts(rename = "memory.reject")]
    pub memory_reject: MethodDef<MemoryRejectParams, Empty>,
    #[ts(rename = "costs.summary")]
    pub costs_summary: MethodDef<CostsSummaryParams, CostsSummaryResult>,
    #[ts(rename = "costs.by_task")]
    pub costs_by_task: MethodDef<CostsByTaskParams, CostsByTaskResult>,
    #[ts(rename = "budgets.list")]
    pub budgets_list: MethodDef<BudgetsListParams, BudgetsListResult>,
    #[ts(rename = "budgets.set")]
    pub budgets_set: MethodDef<BudgetsSetParams, BudgetResult>,
    #[ts(rename = "budgets.delete")]
    pub budgets_delete: MethodDef<BudgetsDeleteParams, Empty>,
    #[ts(rename = "budgets.incidents")]
    pub budgets_incidents: MethodDef<BudgetsIncidentsParams, BudgetsIncidentsResult>,
    #[ts(rename = "budgets.acknowledge_fault")]
    pub budgets_acknowledge_fault: MethodDef<BudgetsAcknowledgeFaultParams, Empty>,
    #[ts(rename = "usage.windows")]
    pub usage_windows: MethodDef<Empty, UsageWindowsResult>,
    #[ts(rename = "usage.clear")]
    pub usage_clear: MethodDef<UsageClearParams, UsageWindowsResult>,
    #[ts(rename = "approvals.list")]
    pub approvals_list: MethodDef<ApprovalsListParams, ApprovalsListResult>,
    #[ts(rename = "approvals.get")]
    pub approvals_get: MethodDef<ApprovalsGetParams, ApprovalResult>,
    #[ts(rename = "approvals.decide")]
    pub approvals_decide: MethodDef<ApprovalsDecideParams, ApprovalResult>,
    #[ts(rename = "connectors.presets")]
    pub connectors_presets: MethodDef<Empty, ConnectorsPresetsResult>,
    #[ts(rename = "connectors.list")]
    pub connectors_list: MethodDef<ConnectorsListParams, ConnectorsListResult>,
    #[ts(rename = "connectors.create")]
    pub connectors_create: MethodDef<ConnectorsCreateParams, ConnectorResult>,
    #[ts(rename = "connectors.update")]
    pub connectors_update: MethodDef<ConnectorsUpdateParams, ConnectorResult>,
    #[ts(rename = "connectors.set_credential")]
    pub connectors_set_credential: MethodDef<ConnectorsSetCredentialParams, ConnectorResult>,
    #[ts(rename = "connectors.delete")]
    pub connectors_delete: MethodDef<ConnectorsDeleteParams, Empty>,
    #[ts(rename = "connectors.test")]
    pub connectors_test: MethodDef<ConnectorsTestParams, ConnectorTestResult>,
    #[ts(rename = "connectors.set_tool_approval")]
    pub connectors_set_tool_approval: MethodDef<ConnectorsSetToolApprovalParams, ConnectorResult>,
    #[ts(rename = "connectors.grant")]
    pub connectors_grant: MethodDef<ConnectorsGrantParams, ConnectorGrantResult>,
    #[ts(rename = "connectors.revoke")]
    pub connectors_revoke: MethodDef<ConnectorsRevokeParams, Empty>,
    #[ts(rename = "connectors.grants")]
    pub connectors_grants: MethodDef<ConnectorsGrantsParams, ConnectorsGrantsResult>,
    #[ts(rename = "connectors.calls")]
    pub connectors_calls: MethodDef<ConnectorsCallsParams, ConnectorsCallsResult>,
    #[ts(rename = "push.public_key")]
    pub push_public_key: MethodDef<Empty, PushPublicKeyResult>,
    #[ts(rename = "push.subscribe")]
    pub push_subscribe: MethodDef<PushSubscribeParams, PushLiveResult>,
    #[ts(rename = "push.unsubscribe")]
    pub push_unsubscribe: MethodDef<PushUnsubscribeParams, Empty>,
    #[ts(rename = "push.test")]
    pub push_test: MethodDef<Empty, Empty>,
    #[ts(rename = "push.set_live")]
    pub push_set_live: MethodDef<PushSetLiveParams, PushLiveResult>,
    #[ts(rename = "connect.status")]
    pub connect_status: MethodDef<Empty, ConnectStatusResult>,
    #[ts(rename = "connect.refuse")]
    pub connect_refuse: MethodDef<ConnectDeviceParams, ConnectStatusResult>,
    #[ts(rename = "connect.allow")]
    pub connect_allow: MethodDef<ConnectDeviceParams, ConnectStatusResult>,
    #[ts(rename = "connect.account")]
    pub connect_account: MethodDef<ConnectAccountParams, ConnectStatusResult>,
    #[ts(rename = "connect.pair_start")]
    pub connect_pair_start: MethodDef<Empty, ConnectPairStartResult>,
    #[ts(rename = "connect.pair_cancel")]
    pub connect_pair_cancel: MethodDef<Empty, ConnectStatusResult>,
    #[ts(rename = "connect.remove_device")]
    pub connect_remove_device: MethodDef<ConnectDeviceParams, ConnectStatusResult>,
    #[ts(rename = "remotes.list")]
    pub remotes_list: MethodDef<Empty, RemotesListResult>,
    #[ts(rename = "remotes.add_by_code")]
    pub remotes_add_by_code: MethodDef<RemotesAddByCodeParams, RemoteResult>,
    #[ts(rename = "remotes.rename")]
    pub remotes_rename: MethodDef<RemotesRenameParams, RemoteResult>,
    #[ts(rename = "remotes.remove")]
    pub remotes_remove: MethodDef<RemotesRemoveParams, Empty>,
    #[ts(rename = "harness.list")]
    pub harness_list: MethodDef<Empty, HarnessesResult>,
    #[ts(rename = "harness.check")]
    pub harness_check: MethodDef<HarnessConnectParams, HarnessResult>,
    #[ts(rename = "harness.connect")]
    pub harness_connect: MethodDef<HarnessConnectParams, HarnessResult>,
    #[ts(rename = "harness.disconnect")]
    pub harness_disconnect: MethodDef<HarnessParams, HarnessResult>,
    #[ts(rename = "harness.install")]
    pub harness_install: MethodDef<HarnessInstallParams, HarnessResult>,
    #[ts(rename = "harness.waiting")]
    pub harness_waiting: MethodDef<HarnessWaitingParams, HarnessWaitingResult>,
    #[ts(rename = "harness.commands")]
    pub harness_commands: MethodDef<HarnessCommandsParams, HarnessCommandsResult>,
    #[ts(rename = "slash.catalog")]
    pub slash_catalog: MethodDef<SlashCatalogParams, SlashCatalogResult>,
    #[ts(rename = "slash.execute")]
    pub slash_execute: MethodDef<SlashExecuteParams, SlashExecuteResult>,
    #[ts(rename = "harness.models")]
    pub harness_models: MethodDef<HarnessModelsParams, HarnessModelsResult>,
    #[ts(rename = "update.status")]
    pub update_status: MethodDef<Empty, UpdateStatus>,
    #[ts(rename = "update.check")]
    pub update_check: MethodDef<Empty, UpdateStatus>,
    #[ts(rename = "update.apply")]
    pub update_apply: MethodDef<Empty, UpdateStatus>,
    #[ts(rename = "update.set_mode")]
    pub update_set_mode: MethodDef<UpdateSetModeParams, UpdateStatus>,
    #[ts(rename = "update.dismiss_notes")]
    pub update_dismiss_notes: MethodDef<UpdateDismissNotesParams, UpdateStatus>,
    #[ts(rename = "composio.status")]
    pub composio_status: MethodDef<Empty, ComposioStatus>,
    #[ts(rename = "composio.set_key")]
    pub composio_set_key: MethodDef<ComposioSetKeyParams, ComposioSetKeyResult>,
    #[ts(rename = "composio.remove_key")]
    pub composio_remove_key: MethodDef<Empty, ComposioStatus>,
    #[ts(rename = "composio.test_key")]
    pub composio_test_key: MethodDef<Empty, ComposioTestKeyResult>,
    #[ts(rename = "composio.toolkits")]
    pub composio_toolkits: MethodDef<ComposioToolkitsParams, ComposioToolkitsResult>,
    #[ts(rename = "composio.connect")]
    pub composio_connect: MethodDef<ComposioConnectParams, ComposioConnectResult>,
    #[ts(rename = "composio.import")]
    pub composio_import: MethodDef<ComposioImportParams, ComposioImportResult>,
    #[ts(rename = "composio.accounts")]
    pub composio_accounts: MethodDef<ComposioAccountsParams, ComposioAccountsResult>,
    #[ts(rename = "composio.disconnect")]
    pub composio_disconnect: MethodDef<ComposioDisconnectParams, ConnectorResult>,
    #[ts(rename = "composio.toolkit_tools")]
    pub composio_toolkit_tools: MethodDef<ComposioToolkitToolsParams, ComposioToolkitToolsResult>,
    #[ts(rename = "composio.update_version")]
    pub composio_update_version: MethodDef<ComposioUpdateVersionParams, ConnectorResult>,
    #[ts(rename = "composio.set_triggers")]
    pub composio_set_triggers: MethodDef<crate::triggers::TriggersSetParams, ComposioStatus>,
    #[ts(rename = "composio.cli_status")]
    pub composio_cli_status: MethodDef<Empty, crate::composio::ComposioCliStatus>,
    #[ts(rename = "composio.cli_login")]
    pub composio_cli_login: MethodDef<Empty, crate::composio::ComposioCliStatus>,
    #[ts(rename = "composio.cli_logout")]
    pub composio_cli_logout: MethodDef<Empty, crate::composio::ComposioCliStatus>,
    #[ts(rename = "composio.cli_install")]
    pub composio_cli_install:
        MethodDef<crate::composio::ComposioCliInstallParams, crate::composio::ComposioCliStatus>,
    #[ts(rename = "triggers.list")]
    pub triggers_list:
        MethodDef<crate::triggers::TriggersListParams, crate::triggers::TriggersListResult>,
    #[ts(rename = "triggers.types")]
    pub triggers_types:
        MethodDef<crate::triggers::TriggersTypesParams, crate::triggers::TriggersTypesResult>,
    #[ts(rename = "triggers.create")]
    pub triggers_create:
        MethodDef<crate::triggers::TriggersCreateParams, crate::triggers::TriggerResult>,
    #[ts(rename = "triggers.update")]
    pub triggers_update:
        MethodDef<crate::triggers::TriggersUpdateParams, crate::triggers::TriggerResult>,
    #[ts(rename = "triggers.delete")]
    pub triggers_delete: MethodDef<crate::triggers::TriggersDeleteParams, Empty>,
    #[ts(rename = "triggers.events")]
    pub triggers_events:
        MethodDef<crate::triggers::TriggersEventsParams, crate::triggers::TriggersEventsResult>,
    #[ts(rename = "routines.list")]
    pub routines_list:
        MethodDef<crate::routines::RoutinesListParams, crate::routines::RoutinesListResult>,
    #[ts(rename = "routines.create")]
    pub routines_create:
        MethodDef<crate::routines::RoutinesCreateParams, crate::routines::RoutineResult>,
    #[ts(rename = "routines.update")]
    pub routines_update:
        MethodDef<crate::routines::RoutinesUpdateParams, crate::routines::RoutineResult>,
    #[ts(rename = "routines.pause")]
    pub routines_pause: MethodDef<crate::routines::RoutineParams, crate::routines::RoutineResult>,
    #[ts(rename = "routines.resume")]
    pub routines_resume: MethodDef<crate::routines::RoutineParams, crate::routines::RoutineResult>,
    #[ts(rename = "routines.delete")]
    pub routines_delete: MethodDef<crate::routines::RoutineParams, Empty>,
    #[ts(rename = "routines.run_now")]
    pub routines_run_now:
        MethodDef<crate::routines::RoutineParams, crate::routines::RoutineRunNowResult>,
    #[ts(rename = "teams.list")]
    pub teams_list: MethodDef<crate::teams::TeamsListParams, crate::teams::TeamsListResult>,
    #[ts(rename = "teams.create")]
    pub teams_create: MethodDef<crate::teams::TeamsCreateParams, crate::teams::TeamResult>,
    #[ts(rename = "teams.update")]
    pub teams_update: MethodDef<crate::teams::TeamsUpdateParams, crate::teams::TeamResult>,
    #[ts(rename = "teams.delete")]
    pub teams_delete: MethodDef<crate::teams::TeamParams, Empty>,
    #[ts(rename = "openrouter.status")]
    pub openrouter_status: MethodDef<Empty, OpenRouterStatus>,
    #[ts(rename = "openrouter.set_key")]
    pub openrouter_set_key: MethodDef<OpenRouterSetKeyParams, OpenRouterSetKeyResult>,
    #[ts(rename = "openrouter.remove_key")]
    pub openrouter_remove_key: MethodDef<Empty, OpenRouterStatus>,
    #[ts(rename = "openrouter.test_key")]
    pub openrouter_test_key: MethodDef<Empty, OpenRouterTestKeyResult>,
    #[ts(rename = "openrouter.waiting")]
    pub openrouter_waiting: MethodDef<OpenRouterWaitingParams, OpenRouterWaitingResult>,
    #[ts(rename = "openrouter.models")]
    pub openrouter_models: MethodDef<OpenRouterModelsParams, OpenRouterModelsResult>,
    #[ts(rename = "inbox.list")]
    pub inbox_list: MethodDef<crate::inbox::InboxListParams, crate::inbox::InboxListResult>,
    #[ts(rename = "inbox.mark_read")]
    pub inbox_mark_read:
        MethodDef<crate::inbox::InboxMarkReadParams, crate::inbox::InboxMarkReadResult>,
    #[ts(rename = "inbox.mark_all_read")]
    pub inbox_mark_all_read:
        MethodDef<crate::inbox::InboxMarkAllReadParams, crate::inbox::InboxMarkAllReadResult>,
    #[ts(rename = "inbox.answer")]
    pub inbox_answer: MethodDef<crate::inbox::InboxAnswerParams, crate::inbox::InboxAnswerResult>,
    #[ts(rename = "assistants.list_threads")]
    pub assistants_list_threads: MethodDef<
        crate::assistants::AssistantsListThreadsParams,
        crate::assistants::AssistantsListThreadsResult,
    >,
    #[ts(rename = "assistants.create_thread")]
    pub assistants_create_thread: MethodDef<
        crate::assistants::AssistantsCreateThreadParams,
        crate::assistants::AssistantsCreateThreadResult,
    >,
    #[ts(rename = "assistants.send_message")]
    pub assistants_send_message: MethodDef<
        crate::assistants::AssistantsSendMessageParams,
        crate::assistants::AssistantsSendMessageResult,
    >,
    #[ts(rename = "assistants.update_thread")]
    pub assistants_update_thread: MethodDef<
        crate::assistants::AssistantsUpdateThreadParams,
        crate::assistants::AssistantsUpdateThreadResult,
    >,
    #[ts(rename = "assistants.promote_to_task")]
    pub assistants_promote_to_task:
        MethodDef<crate::assistants::AssistantsPromoteToTaskParams, TaskResult>,
    #[ts(rename = "fallback.cooldowns")]
    pub fallback_cooldowns: MethodDef<Empty, crate::fallback::FallbackCooldownsResult>,
    #[ts(rename = "fallback.clear_cooldown")]
    pub fallback_clear_cooldown: MethodDef<
        crate::fallback::FallbackClearCooldownParams,
        crate::fallback::FallbackCooldownsResult,
    >,
    #[ts(rename = "personal_skills.list")]
    pub personal_skills_list:
        MethodDef<crate::skills::PersonalSkillsListParams, crate::skills::SkillsListResult>,
    #[ts(rename = "personal_skills.get")]
    pub personal_skills_get:
        MethodDef<crate::skills::PersonalSkillsGetParams, crate::skills::SkillsGetResult>,
    #[ts(rename = "personal_skills.save")]
    pub personal_skills_save:
        MethodDef<crate::skills::PersonalSkillsSaveParams, crate::skills::SkillsSaveResult>,
    #[ts(rename = "personal_skills.delete")]
    pub personal_skills_delete:
        MethodDef<crate::skills::PersonalSkillsDeleteParams, MemoryChangeResult>,
    #[ts(rename = "personal_skills.undo")]
    pub personal_skills_undo:
        MethodDef<crate::skills::PersonalSkillsUndoParams, MemoryChangeResult>,
    #[ts(rename = "personal_skills.scan")]
    pub personal_skills_scan:
        MethodDef<crate::skills::PersonalSkillsScanParams, crate::skills::SkillsScanResult>,
    #[ts(rename = "personal_skills.import")]
    pub personal_skills_import:
        MethodDef<crate::skills::PersonalSkillsImportParams, crate::skills::SkillsImportResult>,
    #[ts(rename = "personal_skills.sources.list")]
    pub personal_skills_sources_list: MethodDef<Empty, crate::skills::SkillSourcesListResult>,
    #[ts(rename = "personal_skills.sources.add")]
    pub personal_skills_sources_add: MethodDef<
        crate::skills::PersonalSkillsSourcesAddParams,
        crate::skills::SkillSourcesAddResult,
    >,
    #[ts(rename = "personal_skills.sources.remove")]
    pub personal_skills_sources_remove: MethodDef<crate::skills::PersonalSkillsSourceParams, Empty>,
    #[ts(rename = "personal_skills.sources.sync")]
    pub personal_skills_sources_sync:
        MethodDef<crate::skills::PersonalSkillsSourceParams, crate::skills::SkillSourcesSyncResult>,
    #[ts(rename = "skills.list")]
    pub skills_list: MethodDef<crate::skills::SkillsListParams, crate::skills::SkillsListResult>,
    #[ts(rename = "skills.get")]
    pub skills_get: MethodDef<crate::skills::SkillsGetParams, crate::skills::SkillsGetResult>,
    #[ts(rename = "skills.save")]
    pub skills_save: MethodDef<crate::skills::SkillsSaveParams, crate::skills::SkillsSaveResult>,
    #[ts(rename = "skills.feedback")]
    pub skills_feedback:
        MethodDef<crate::skills::SkillsFeedbackParams, crate::skills::SkillsFeedbackResult>,
    #[ts(rename = "skills.run_context")]
    pub skills_run_context:
        MethodDef<crate::skills::SkillsRunContextParams, crate::skills::SkillsRunContextResult>,
    #[ts(rename = "skills.scan")]
    pub skills_scan: MethodDef<crate::skills::SkillsScanParams, crate::skills::SkillsScanResult>,
    #[ts(rename = "skills.import")]
    pub skills_import:
        MethodDef<crate::skills::SkillsImportParams, crate::skills::SkillsImportResult>,
    #[ts(rename = "skills.sources.list")]
    pub skills_sources_list:
        MethodDef<crate::skills::SkillSourcesListParams, crate::skills::SkillSourcesListResult>,
    #[ts(rename = "skills.sources.add")]
    pub skills_sources_add:
        MethodDef<crate::skills::SkillSourcesAddParams, crate::skills::SkillSourcesAddResult>,
    #[ts(rename = "skills.sources.remove")]
    pub skills_sources_remove: MethodDef<crate::skills::SkillSourcesRemoveParams, Empty>,
    #[ts(rename = "skills.sources.sync")]
    pub skills_sources_sync:
        MethodDef<crate::skills::SkillSourcesSyncParams, crate::skills::SkillSourcesSyncResult>,
    #[ts(rename = "templates.list")]
    pub templates_list: MethodDef<Empty, crate::templates::TemplatesListResult>,
    #[ts(rename = "companies.export")]
    pub companies_export:
        MethodDef<crate::templates::CompaniesExportParams, crate::templates::CompaniesExportResult>,
    #[ts(rename = "companies.import_preview")]
    pub companies_import_preview: MethodDef<
        crate::templates::CompaniesImportPreviewParams,
        crate::templates::CompaniesImportPreviewResult,
    >,
    #[ts(rename = "companies.import")]
    pub companies_import:
        MethodDef<crate::templates::CompaniesImportParams, crate::templates::ImportResult>,
    #[ts(rename = "projects.inspect_git")]
    pub projects_inspect_git: MethodDef<ProjectsInspectGitParams, ProjectsInspectGitResult>,
    #[ts(rename = "tasks.worktree_diff")]
    pub tasks_worktree_diff: MethodDef<TasksWorktreeDiffParams, TasksWorktreeDiffResult>,
    #[ts(rename = "tasks.worktree_file_diff")]
    pub tasks_worktree_file_diff:
        MethodDef<TasksWorktreeFileDiffParams, TasksWorktreeFileDiffResult>,
    #[ts(rename = "tasks.worktree_merge")]
    pub tasks_worktree_merge: MethodDef<TasksWorktreeMergeParams, WorktreeMergeResult>,
    #[ts(rename = "tasks.worktree_open_pr")]
    pub tasks_worktree_open_pr: MethodDef<TasksWorktreeOpenPrParams, TasksWorktreeOpenPrResult>,
    #[ts(rename = "tasks.worktree_discard")]
    pub tasks_worktree_discard: MethodDef<TasksWorktreeDiscardParams, TasksWorktreeDiscardResult>,
    #[ts(rename = "environments.check")]
    pub environments_check: MethodDef<EnvironmentsCheckParams, EnvironmentsCheckResult>,
    #[ts(rename = "chat.status")]
    pub chat_status: MethodDef<Empty, ChatBridgeStatus>,
    #[ts(rename = "chat.configure")]
    pub chat_configure: MethodDef<ChatConfigureParams, ChatBridgeStatus>,
    #[ts(rename = "chat.remove")]
    pub chat_remove: MethodDef<ChatPlatformParams, ChatBridgeStatus>,
    #[ts(rename = "chat.pair_start")]
    pub chat_pair_start: MethodDef<ChatPlatformParams, ChatPairStartResult>,
    #[ts(rename = "chat.pair_cancel")]
    pub chat_pair_cancel: MethodDef<ChatPlatformParams, ChatBridgeStatus>,
    #[ts(rename = "chat.unpair")]
    pub chat_unpair: MethodDef<ChatPlatformParams, ChatBridgeStatus>,
    #[ts(rename = "chat.set_options")]
    pub chat_set_options: MethodDef<ChatSetOptionsParams, ChatBridgeStatus>,
    #[ts(rename = "chat.test")]
    pub chat_test: MethodDef<ChatPlatformParams, ChatTestResult>,
    #[ts(rename = "standalone_chat.list")]
    pub standalone_chat_list: MethodDef<StandaloneChatListParams, StandaloneChatListResult>,
    #[ts(rename = "standalone_chat.get")]
    pub standalone_chat_get: MethodDef<StandaloneChatGetParams, StandaloneChatGetResult>,
    #[ts(rename = "standalone_chat.create")]
    pub standalone_chat_create: MethodDef<StandaloneChatCreateParams, StandaloneChatCreateResult>,
    #[ts(rename = "standalone_chat.send")]
    pub standalone_chat_send: MethodDef<StandaloneChatSendParams, StandaloneChatSendResult>,
    #[ts(rename = "standalone_chat.cancel")]
    pub standalone_chat_cancel: MethodDef<StandaloneChatCancelParams, StandaloneChatCancelResult>,
    #[ts(rename = "standalone_chat.update")]
    pub standalone_chat_update: MethodDef<StandaloneChatUpdateParams, StandaloneChatUpdateResult>,
    #[ts(rename = "standalone_chat.delete")]
    pub standalone_chat_delete: MethodDef<StandaloneChatDeleteParams, StandaloneChatDeleteResult>,
    #[ts(rename = "fs.list_dirs")]
    pub fs_list_dirs: MethodDef<FsListDirsParams, FsListDirsResult>,
    #[ts(rename = "fs.create_dir")]
    pub fs_create_dir: MethodDef<FsCreateDirParams, FsCreateDirResult>,
    #[ts(rename = "attachments.list")]
    pub attachments_list: MethodDef<AttachmentsListParams, AttachmentsListResult>,
    #[ts(rename = "attachments.read")]
    pub attachments_read: MethodDef<AttachmentsReadParams, AttachmentsReadResult>,
    #[ts(rename = "attachments.delete")]
    pub attachments_delete: MethodDef<AttachmentsDeleteParams, AttachmentsDeleteResult>,
    #[ts(rename = "attachments.upload_start")]
    pub attachments_upload_start:
        MethodDef<AttachmentsUploadStartParams, AttachmentsUploadStartResult>,
    #[ts(rename = "attachments.upload_chunk")]
    pub attachments_upload_chunk:
        MethodDef<AttachmentsUploadChunkParams, AttachmentsUploadChunkResult>,
    #[ts(rename = "attachments.upload_finish")]
    pub attachments_upload_finish:
        MethodDef<AttachmentsUploadFinishParams, AttachmentsUploadFinishResult>,
    #[ts(rename = "attachments.upload_abort")]
    pub attachments_upload_abort:
        MethodDef<AttachmentsUploadAbortParams, AttachmentsUploadAbortResult>,
    #[ts(rename = "attachments.list_company")]
    pub attachments_list_company:
        MethodDef<AttachmentsListCompanyParams, AttachmentsListCompanyResult>,
    #[ts(rename = "standalone_chat.attachments")]
    pub standalone_chat_attachments:
        MethodDef<StandaloneChatAttachmentsParams, StandaloneChatAttachmentsResult>,
    #[ts(rename = "voice.status")]
    pub voice_status: MethodDef<Empty, crate::capture::VoiceStatus>,
    #[ts(rename = "voice.configure")]
    pub voice_configure:
        MethodDef<crate::capture::VoiceConfigureParams, crate::capture::VoiceStatus>,
    #[ts(rename = "voice.test")]
    pub voice_test: MethodDef<Empty, crate::capture::VoiceTestResult>,
    #[ts(rename = "capture.audio_start")]
    pub capture_audio_start:
        MethodDef<crate::capture::CaptureAudioStartParams, crate::capture::CaptureAudioStartResult>,
    #[ts(rename = "capture.audio_chunk")]
    pub capture_audio_chunk:
        MethodDef<crate::capture::CaptureAudioChunkParams, crate::capture::CaptureAudioChunkResult>,
    #[ts(rename = "capture.audio_finish")]
    pub capture_audio_finish: MethodDef<
        crate::capture::CaptureAudioFinishParams,
        crate::capture::CaptureAudioFinishResult,
    >,
    #[ts(rename = "capture.audio_abort")]
    pub capture_audio_abort:
        MethodDef<crate::capture::CaptureAudioAbortParams, crate::capture::CaptureAudioAbortResult>,
    #[ts(rename = "capture.create")]
    pub capture_create:
        MethodDef<crate::capture::CaptureCreateParams, crate::capture::CaptureCreateResult>,
    #[ts(rename = "people.resolve")]
    pub people_resolve:
        MethodDef<crate::capture::PeopleResolveParams, crate::capture::PeopleResolveResult>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn responses_match_the_envelope_in_the_design() {
        let success = Response::success("7".into(), json!({"a": 1}));
        assert_eq!(
            serde_json::to_value(&success).unwrap(),
            json!({"id": "7", "ok": true, "result": {"a": 1}})
        );
        let failure = Response::failure("7".into(), RpcError::not_found("no such task"));
        assert_eq!(
            serde_json::to_value(&failure).unwrap(),
            json!({"id": "7", "ok": false, "error": {"code": "not_found", "message": "no such task"}})
        );
        let request: Request = serde_json::from_value(json!({"id": "1", "method": "x"})).unwrap();
        assert_eq!(request.params, None);
    }

    #[test]
    fn update_params_tell_missing_from_null() {
        let base = json!({"company_id": "c", "task_id": "t"});
        let missing: TasksUpdateParams = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(missing.assignee_agent_id, None);

        let mut cleared = base.clone();
        cleared["assignee_agent_id"] = json!(null);
        let cleared: TasksUpdateParams = serde_json::from_value(cleared).unwrap();
        assert_eq!(cleared.assignee_agent_id, Some(None));

        let mut set = base.clone();
        set["assignee_agent_id"] = json!("a");
        let set: TasksUpdateParams = serde_json::from_value(set).unwrap();
        assert_eq!(set.assignee_agent_id, Some(Some(AgentId::from("a"))));
        assert!(!missing.include_subtasks);
        assert!(
            serde_json::to_value(&missing)
                .unwrap()
                .get("include_subtasks")
                .is_none(),
            "false include_subtasks is omitted for backward compatibility"
        );

        let mut cascade = base;
        cascade["status"] = json!("done");
        cascade["include_subtasks"] = json!(true);
        let cascade: TasksUpdateParams = serde_json::from_value(cascade).unwrap();
        assert!(cascade.include_subtasks);
        assert_eq!(
            serde_json::to_value(&cascade).unwrap()["include_subtasks"],
            json!(true)
        );

        // and all forms survive a round trip
        for params in [missing, cleared, set, cascade] {
            let json = serde_json::to_value(&params).unwrap();
            assert_eq!(
                serde_json::from_value::<TasksUpdateParams>(json).unwrap(),
                params
            );
        }
    }

    #[test]
    fn method_list_has_no_duplicates() {
        let mut names = METHODS.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), METHODS.len());
    }
}
