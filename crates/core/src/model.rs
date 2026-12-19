//! Enums and records of the domain model (design section 4).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::governance::AgentHold;
use crate::ids::*;
use crate::slash::SlashInvocation;
use crate::worktrees::{SandboxMode, TaskWorktree, WorkspaceMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskStatus {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Blocked,
    Done,
    Cancelled,
}

impl TaskStatus {
    /// Done or cancelled: the task no longer blocks others.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskKind {
    Work,
    Chat,
    RoutineRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskPriority {
    Low,
    Medium,
    High,
    Urgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AdapterKind {
    ClaudeCode,
    Codex,
    Opencode,
    Cursor,
    Pi,
    Antigravity,
    Http,
    Process,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentStatus {
    Active,
    Paused,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentTrust {
    #[default]
    Trusted,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WakeReason {
    Assignment,
    Comment,
    Schedule,
    Manual,
    Approval,
    Reopened,
    Unblocked,
    ChildrenDone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WakeupStatus {
    Pending,
    Claimed,
    Done,
}

/// Where a run's model and effort came from (`plan/49`, API level 49). The name `ModelSource`
/// already belongs to the catalog source in `harness`; this is a different type, exported under
/// its own name in TypeScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export, rename = "RunModelSource")]
pub enum ModelSource {
    /// The run ran the agent's own configured model.
    #[serde(rename = "agent_default")]
    AgentDefault,
    /// The task carried a model or effort override (`plan/49`).
    #[serde(rename = "task_override")]
    TaskOverride,
    /// The run ran a fallback target (`plan/32`).
    #[serde(rename = "fallback")]
    Fallback,
}

/// Who did something: the user, zerohead itself, or an agent. On the wire and in the database it
/// is the string `user`, `system` or `agent:<agent id>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(into = "String", try_from = "String")]
#[ts(export, type = "\"user\" | \"system\" | `agent:${string}`")]
pub enum Actor {
    User,
    System,
    Agent(AgentId),
}

impl Actor {
    /// The agent, when the actor is one.
    pub fn agent_id(&self) -> Option<&AgentId> {
        match self {
            Self::Agent(id) => Some(id),
            _ => None,
        }
    }
}

impl std::fmt::Display for Actor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::User => f.write_str("user"),
            Self::System => f.write_str("system"),
            Self::Agent(id) => write!(f, "agent:{id}"),
        }
    }
}

impl std::str::FromStr for Actor {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "user" => Ok(Self::User),
            "system" => Ok(Self::System),
            _ => match text.strip_prefix("agent:") {
                Some(id) if !id.is_empty() => Ok(Self::Agent(AgentId::from(id))),
                _ => Err(format!("unknown actor `{text}`")),
            },
        }
    }
}

impl From<Actor> for String {
    fn from(actor: Actor) -> Self {
        actor.to_string()
    }
}

impl TryFrom<String> for Actor {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Company {
    pub id: CompanyId,
    pub name: String,
    pub created_at: i64,
    pub updated_at: i64,
}

fn default_true() -> bool {
    true
}

fn default_workspace_mode() -> WorkspaceMode {
    WorkspaceMode::Worktree
}

/// A company's own settings, kept in its database (`companies.settings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompanySettings {
    /// Agents may change their own instructions in any run, not only during their
    /// introduction. Off by default; an agent's own `can_edit_own_instructions` wins.
    pub agents_edit_own_instructions: bool,
    /// Agents hire with `hire_agent` at once, without the owner's approval: the agent is made
    /// active and its introduction runs. Off by default (API level 25; an older computer leaves
    /// it out, which reads as off).
    #[serde(default)]
    pub agents_hire_without_approval: bool,
    /// Every agent may use every enabled connector without an explicit grant, unless the
    /// agent's own `use_all_connectors` turns it off (or an explicit grant narrows its scope).
    /// On by default in new companies (API level 26; an older computer leaves it out, which reads as off).
    #[serde(default)]
    pub agents_use_all_connectors: bool,
    /// Outside connector calls run only after approval when a tool rule asks for it.
    /// On by default (API level 27; an older computer leaves it out, which reads as on).
    #[serde(default = "default_true")]
    pub outside_calls_need_approval: bool,
    /// Managers delete agents below them with `delete_agent` at once, without the owner's
    /// approval. Off by default (API level 28; an older computer leaves it out, which reads as
    /// off).
    #[serde(default)]
    pub agents_delete_without_approval: bool,
    /// Company-wide default ordered fallback chain (`plan/32`, API level 34). Applies to agents
    /// whose `fallback_mode` is unset/`inherit` and whose own `fallback_chain` is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub default_fallback_chain: Vec<crate::fallback::FallbackTarget>,
    /// Trusted agents' writes to company-wide `skills/` route through `MemoryProposal` + Inbox
    /// for owner approval instead of committing directly. Off by default (API level 35, `plan/33`).
    #[serde(default)]
    pub company_skills_need_approval: bool,
    /// Default workspace mode for newly created git projects (`plan/34`, API level 39).
    /// Defaults to `worktree`.
    #[serde(default = "default_workspace_mode")]
    pub default_workspace_mode: WorkspaceMode,
    /// When on, low-trust agents assigned to a local project stay held until moved to a Docker
    /// or SSH sandbox (`plan/34`, API level 39). Off by default.
    #[serde(default)]
    pub low_trust_requires_sandbox: bool,
    /// When on, per-agent connector overrides (`agents_use_all_connectors`,
    /// `Agent.use_all_connectors`) and explicit `connector_grants` govern access.
    /// When off (default), every live agent can use every enabled connector and all its
    /// enabled tools (`plan/41`, API level 41).
    #[serde(default)]
    pub granular_connector_access: bool,
    /// When on, a managing agent has full control of the agents strictly below it in the org
    /// tree: the run, budget, connector-grant, reparent, fallback, workspace and run tools
    /// (`plan/49`, API level 51). An agent's own `full_subagent_control` wins. Off by default.
    #[serde(default)]
    pub agents_full_subagent_control: bool,
}

impl Default for CompanySettings {
    fn default() -> Self {
        Self {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: false,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            default_fallback_chain: Vec::new(),
            company_skills_need_approval: false,
            default_workspace_mode: WorkspaceMode::Worktree,
            low_trust_requires_sandbox: false,
            granular_connector_access: false,
            agents_full_subagent_control: false,
        }
    }
}

/// A paired device (a browser or phone holding a device token).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
    /// Set for a device that reaches this computer through zerohead Connect: its ID at the
    /// service. Absent for a paired device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connect_device_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// The working folder agents run in.
    pub path: String,
    /// Where agents run (`local`, `docker`, or `ssh`).
    pub environment: String,
    /// Whether runs use per-task git worktrees or run in place (`plan/34`, API level 34).
    #[serde(default)]
    #[ts(optional = nullable, as = "Option<WorkspaceMode>")]
    pub workspace_mode: WorkspaceMode,
    /// Base branch for per-task worktrees (optional; auto-detected when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    /// Typed execution environment matching `environment` (`local`, `docker`, or `ssh`).
    #[serde(default)]
    #[ts(optional = nullable, as = "Option<SandboxMode>")]
    pub sandbox_mode: SandboxMode,
    /// Optional environment-specific configuration (Docker or SSH settings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_config: Option<serde_json::Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Agent {
    pub id: AgentId,
    pub name: String,
    pub title: String,
    pub reports_to: Option<AgentId>,
    pub adapter: AdapterKind,
    /// Adapter-specific settings, such as a `command` override. Every value under `env` and
    /// `headers` is secret: a client is only shown `{"set": true}` in its place (design section 5).
    pub adapter_config: serde_json::Value,
    pub status: AgentStatus,
    pub trust: AgentTrust,
    /// `null` means the agent only runs when woken.
    pub heartbeat_interval_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limited_until: Option<i64>,
    /// Set when a monthly budget says this agent must not start another run. Left out when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable, type = "boolean")]
    pub budget_blocked: bool,
    /// While `now` is before this instant, the agent's subscription usage window is full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limited_until: Option<i64>,
    /// Why the agent is not starting runs, when `budget_blocked` or `usage_limited_until` says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_reason: Option<String>,
    /// Typed reasons this agent is not starting runs right now. Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub holds: Vec<AgentHold>,
    pub instructions: String,
    /// Who last wrote `instructions` (`user` or `agent:<id>`). Omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instructions_author: Option<Actor>,
    /// When `instructions` was last written (Unix ms). Omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instructions_updated_at: Option<i64>,
    /// The agent works on its own: it has no manager, nobody reports to it, and its memory
    /// tools and prompt use its own memory instead of the company's (`plan/14`).
    /// Left out when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable, type = "boolean")]
    pub independent: bool,
    /// Whether this agent may change its own instructions with `set_my_instructions` in any
    /// run: `true` or `false` for this agent, left out to follow the company's setting
    /// ([`CompanySettings::agents_edit_own_instructions`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_edit_own_instructions: Option<bool>,
    /// Whether this agent may use every enabled connector without an explicit grant: `true` or
    /// `false` for this agent, left out to follow the company's setting
    /// ([`CompanySettings::agents_use_all_connectors`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub use_all_connectors: Option<bool>,
    /// Whether this agent has full control of the agents strictly below it in the org tree:
    /// `true` or `false` for this agent, left out to follow the company's setting
    /// ([`CompanySettings::agents_full_subagent_control`], `plan/49`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub full_subagent_control: Option<bool>,
    /// The team the agent is in (`plan/22`). While it is in one, `reports_to` is the agent
    /// above that team, worked out by the computer. Left out when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<crate::ids::TeamId>,
    /// When the owner archived the agent (Unix ms). An archived agent starts nothing and is
    /// deleted for good 30 days later unless restored (`plan/12`). Omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archived_at: Option<i64>,
    /// When the agent was deleted for good (Unix ms). Only `agents.get` answers a deleted agent,
    /// so a past run can still show its name. Omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deleted_at: Option<i64>,
    /// Ordered fallback models tried when the primary hits a usage window, sign-out, or
    /// transient quota/overload error (`plan/32`, API level 33). Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub fallback_chain: Vec<crate::fallback::FallbackTarget>,
    /// How this agent resolves its fallback chain (`inherit`, `custom`, or `off`; `plan/32`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_mode: Option<crate::fallback::FallbackMode>,
    /// Optional per-agent workspace mode override (`plan/34`, API level 39).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_mode: Option<WorkspaceMode>,
    /// The projects attached to this agent (API level 50), the default first and then by
    /// `created_at`, `project_id`. Empty is left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub project_ids: Vec<ProjectId>,
    /// The project a work task without an explicit project belongs to (API level 50). Left out
    /// when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_project_id: Option<ProjectId>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Task {
    pub id: TaskId,
    /// 1, 2, 3 … per company.
    pub number: i64,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub kind: TaskKind,
    pub priority: TaskPriority,
    pub project_id: Option<ProjectId>,
    pub assignee_agent_id: Option<AgentId>,
    /// The team the task is given to (`plan/22` milestone 3), never beside an agent assignee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub assignee_team_id: Option<TeamId>,
    /// The agent above the team, woken once to pick a member. Cleared when its run on the task
    /// ends, or when the task leaves the team. A task with a team and no asked agent waits for
    /// the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asked_agent_id: Option<AgentId>,
    pub parent_task_id: Option<TaskId>,
    pub created_by: Actor,
    /// The run working on the task right now, if any.
    pub checkout_run_id: Option<RunId>,
    /// Goes up by one each time the status changes.
    pub status_version: i64,
    /// Tasks that must close before this one can be done.
    pub blocked_by: Vec<TaskId>,
    /// When a chat thread last had a message or assistant reply (Unix ms; `plan/31`, API level 33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_message_at: Option<i64>,
    /// Source chat thread when this work task was promoted from a chat (`plan/31`, API level 33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub promoted_from_task_id: Option<TaskId>,
    /// Optional per-task workspace mode override (`plan/34`, API level 34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_mode: Option<WorkspaceMode>,
    /// Per-task model override: the model slug the run uses instead of the agent's configured
    /// model (`plan/49`, API level 49).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_override: Option<String>,
    /// Per-task effort override: the reasoning effort the run uses instead of the agent's
    /// configured effort (`plan/49`, API level 49).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort_override: Option<String>,
    /// Who set the model or effort override last, or `None` when the task carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_override_set_by: Option<Actor>,
    /// Active or past git worktree for this task, when one exists (`plan/34`, API level 34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree: Option<TaskWorktree>,
    /// Skill path explicitly invoked when creating this task (API level 56).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub invoked_skill_path: Option<String>,
    /// Compact metadata for a `/` slash invocation on this task (API level 56).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub invocation: Option<SlashInvocation>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskComment {
    pub id: CommentId,
    pub task_id: TaskId,
    pub author: Actor,
    pub body: String,
    /// Compact metadata for a `/` slash invocation on this comment (API level 56).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub invocation: Option<SlashInvocation>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Wakeup {
    pub id: WakeupId,
    pub agent_id: AgentId,
    pub task_id: Option<TaskId>,
    pub reason: WakeReason,
    pub status: WakeupStatus,
    pub run_id: Option<RunId>,
    /// Target identity strings already tried on this wakeup (e.g. `"claude_code:claude-opus-4-6"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub attempted_fallbacks: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Run {
    pub id: RunId,
    pub agent_id: AgentId,
    pub task_id: Option<TaskId>,
    pub status: RunStatus,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub session_id: Option<String>,
    pub result_text: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    /// Cost in units of $0.0000001. `null` when the price is unknown.
    pub cost_e7: Option<i64>,
    /// Estimate charged when the run ended without any usage report. Counted toward budgets,
    /// kept apart from `cost_e7`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_e7: Option<i64>,
    /// When the owner first opened this run after it finished (`runs.mark_seen`). A failed run
    /// needs the owner until this is set. Omitted from the API while unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
    /// The adapter that actually ran when a fallback was used (`plan/32`, API level 33). Populated
    /// for every run: it is the agent's own adapter when no override or fallback changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective_adapter: Option<AdapterKind>,
    /// The model slug that actually ran, whatever the source: the agent's configured model, the
    /// task override, or the fallback target. Populated for every run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective_model: Option<String>,
    /// The reasoning/thinking effort that actually ran (`plan/32`). Populated for every run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective_effort: Option<String>,
    /// Where this run's model and effort came from: the agent's own configuration, a task
    /// override, or a fallback target (`plan/49`, API level 49).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_source: Option<ModelSource>,
    /// Why this run used a fallback instead of the agent's primary (`plan/32`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_reason: Option<crate::fallback::FallbackReason>,
    /// 1-based index in the effective fallback chain (`None` for primary runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_index: Option<i64>,
    /// Git branch used when this run executed in a per-task worktree (`plan/34`, API level 39).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree_branch: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Activity {
    pub id: ActivityId,
    pub actor: Actor,
    /// What happened, such as `task.created` or `tool.task_comment`.
    pub action: String,
    pub entity_type: String,
    pub entity_id: String,
    pub details: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryAuthor {
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryPage {
    pub path: String,
    pub title: String,
    pub content: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<MemoryAuthor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryPageInfo {
    pub path: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<MemoryAuthor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MemoryPathAction {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChangedPath {
    pub path: String,
    pub action: MemoryPathAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryChange {
    pub id: String,
    pub author_name: String,
    pub author_id: String,
    pub message: String,
    pub changed_at: i64,
    pub paths: Vec<MemoryChangedPath>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemorySnippetPart {
    pub text: String,
    pub matched: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemorySearchHit {
    pub path: String,
    pub title: String,
    pub snippet: Vec<MemorySnippetPart>,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemoryProposal {
    pub id: String,
    pub path: String,
    pub content: String,
    pub author: MemoryAuthor,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MemoryProposalResolution {
    Approved,
    Rejected,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{enum_str, parse_enum};

    #[test]
    fn enums_use_the_names_in_the_design() {
        let cases = [
            (enum_str(&TaskStatus::InProgress), "in_progress"),
            (enum_str(&TaskStatus::InReview), "in_review"),
            (enum_str(&TaskKind::RoutineRun), "routine_run"),
            (enum_str(&RunStatus::TimedOut), "timed_out"),
            (enum_str(&AdapterKind::ClaudeCode), "claude_code"),
            (enum_str(&AdapterKind::Opencode), "opencode"),
            (enum_str(&AdapterKind::Antigravity), "antigravity"),
            (enum_str(&AgentStatus::Paused), "paused"),
            (enum_str(&AgentTrust::Trusted), "trusted"),
            (enum_str(&AgentTrust::Low), "low"),
            (enum_str(&WakeReason::Assignment), "assignment"),
            (enum_str(&WakeReason::Unblocked), "unblocked"),
            (enum_str(&WakeReason::ChildrenDone), "children_done"),
        ];
        for (actual, expected) in cases {
            assert_eq!(actual, expected);
        }
        assert_eq!(
            parse_enum::<TaskStatus>("blocked"),
            Some(TaskStatus::Blocked)
        );
        assert_eq!(parse_enum::<TaskStatus>("nope"), None);
    }

    #[test]
    fn actor_round_trips_as_a_string() {
        let agent = Actor::Agent(AgentId::from("a1"));
        for (actor, text) in [
            (Actor::User, "user"),
            (Actor::System, "system"),
            (agent, "agent:a1"),
        ] {
            assert_eq!(actor.to_string(), text);
            assert_eq!(text.parse::<Actor>().unwrap(), actor);
            assert_eq!(serde_json::to_value(&actor).unwrap(), text);
        }
        assert!("agent:".parse::<Actor>().is_err());
        assert!(serde_json::from_str::<Actor>("\"robot\"").is_err());
    }
}
