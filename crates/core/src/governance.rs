//! Costs, budgets, subscription usage windows, approvals and push subscriptions.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::*;
use crate::model::AdapterKind;

/// $0.50, held back before a run starts so a run cannot slip past the limit by its own price.
pub const DEFAULT_RESERVATION_E7: i64 = 5_000_000;

/// How many approvals one agent may leave waiting.
pub const MAX_PENDING_APPROVALS: i64 = 5;

/// The kind of an approval raised by the tool `hire_agent`. Only that tool raises it.
pub const HIRE_AGENT_KIND: &str = "hire_agent";

/// The kind of an approval raised by the tool `delete_agent` (`plan/23`). Only that tool raises
/// it.
pub const DELETE_AGENT_KIND: &str = "delete_agent";

/// The agent an approval of kind `delete_agent` asks to delete for good, as it was when asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DeleteRequest {
    pub agent_id: AgentId,
    pub name: String,
    pub title: String,
}

/// The agent an approval of kind `hire_agent` asks to hire. Nothing is created until the owner
/// approves it; then the agent is made paused, reporting to the agent that asked, with an
/// introduction that waits for the owner to resume it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HireRequest {
    pub name: String,
    pub title: String,
    pub adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Adapter settings (`adapter_config`), with secrets masked as `{"set": true}` on clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub adapter_config: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub heartbeat_interval_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust: Option<crate::model::AgentTrust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_edit_own_instructions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub use_all_connectors: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<TeamId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_name: Option<String>,
    /// The projects to attach to the new agent (API level 50), the default first. Left out when
    /// empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub project_ids: Vec<ProjectId>,
    /// The project the new agent's work tasks without an explicit project belong to (API level
    /// 50). Left out when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_project_id: Option<ProjectId>,
    /// Ordered fallback models for the new agent (`plan/32`, API level 51). Left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub fallback_chain: Vec<crate::fallback::FallbackTarget>,
    /// Fallback mode for the new agent (`inherit`, `custom`, `off`; `plan/32`, API level 51).
    /// Left out when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_mode: Option<crate::fallback::FallbackMode>,
    /// Per-agent workspace mode override for the new agent (`plan/34`, API level 51). Left out
    /// when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_mode: Option<crate::worktrees::WorkspaceMode>,
    /// `true` starts the new agent paused even when the company hires without approval
    /// (`plan/49`, API level 51). Left out when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paused: Option<bool>,
    /// The first draft of the new agent's instructions.
    pub instructions: String,
    /// Why the agent that asked needs it.
    pub reason: String,
    /// The agent made when the owner approved. Left out until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BudgetScope {
    Company,
    Agent,
    /// The agents in a team and in the teams inside it, as they are now (`plan/22` §6).
    Team,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Budget {
    pub id: BudgetId,
    pub scope: BudgetScope,
    pub agent_id: Option<AgentId>,
    /// The team of a `team` budget. Left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub team_id: Option<TeamId>,
    /// Monthly limit in units of $0.0000001.
    pub limit_e7: i64,
    /// Warn once the month's priced spend reaches this percent of the limit.
    pub warn_percent: i64,
    /// When set, crossing the limit blocks further runs. The run that crosses it finishes.
    pub hard_stop: bool,
    /// Priced spend plus this amount must fit under the limit before a run starts.
    pub reservation_e7: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BudgetIncidentKind {
    Warning,
    Stop,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BudgetIncident {
    pub id: IncidentId,
    pub budget_id: BudgetId,
    pub budget_scope: BudgetScope,
    pub budget_agent_id: Option<AgentId>,
    /// The team of a `team` budget. Left out otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub budget_team_id: Option<TeamId>,
    pub agent_id: Option<AgentId>,
    pub kind: BudgetIncidentKind,
    /// UTC calendar month, `YYYY-MM`.
    pub month: String,
    /// Month's counted spend (priced + estimated) when the incident happened.
    pub spend_e7: i64,
    /// The budget's monthly limit when the incident happened.
    pub limit_e7: i64,
    /// The budget's per-run reservation when the incident happened.
    pub reservation_e7: i64,
    pub created_at: i64,
}

/// One typed reason an agent is not starting runs right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentHold {
    /// A monthly budget with hard stop on leaves no room for a run.
    BudgetReached {
        budget_id: BudgetId,
        scope: BudgetScope,
    },
    /// Room exists for one run alone, but not beside the reservations of runs still going.
    /// No action is needed from the owner; the run starts when one of them finishes.
    BudgetReserved {
        budget_id: BudgetId,
        scope: BudgetScope,
    },
    /// Spend could not be recorded for this company; the owner must acknowledge it.
    SpendFault,
    /// One of the adapter's subscription usage windows is full until `resets_at`.
    UsageExhausted {
        adapter: AdapterKind,
        label: String,
        resets_at: i64,
    },
    /// Primary and every configured fallback target are unavailable until `earliest_retry_at`.
    FallbackExhausted {
        earliest_retry_at: i64,
        reasons: Vec<String>,
    },
    /// The company requires a container or SSH sandbox for low-trust agents (`plan/34`).
    SandboxRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CostGroup {
    #[default]
    Agent,
    Day,
}

/// One row of `costs.summary`. Priced cost and unpriced tokens are never mixed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CostSummaryRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// UTC day `YYYY-MM-DD` when grouped by day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    /// Priced spend reported by the agents.
    pub cost_e7: i64,
    /// What runs that ended without any usage report were charged, at the largest reservation
    /// that applied to them. Counted toward budgets exactly like `cost_e7`, but kept apart.
    pub estimated_cost_e7: i64,
    pub unpriced_input_tokens: i64,
    pub unpriced_output_tokens: i64,
}

/// What one task has cost so far, over all its runs (`costs.by_task`). A task with no usage
/// report at all has no row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskCostRow {
    pub task_id: TaskId,
    /// The priced spend of its runs, added up. `None` when no run of the task reported a price:
    /// an unknown price is never $0.
    pub cost_e7: Option<i64>,
    /// Some usage of the task has no price: a report without one (Codex, Cursor), or a run
    /// that ended without any report and was charged an estimate.
    pub unpriced: bool,
}

/// Spend that could not be recorded for a company. While it is set no run starts in that company.
/// Only the owner clears it (`budgets.acknowledge_fault`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SpendFault {
    pub raised_at: i64,
    /// The run whose spend could not be recorded, when one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    pub detail: String,
}

/// The reason an agent shows while its company has a [`SpendFault`].
pub const SPEND_FAULT_HOLD_REASON: &str =
    "spend could not be recorded; the owner must acknowledge it";

/// The latest observation of one subscription usage window, for the whole install.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageWindow {
    pub adapter: AdapterKind,
    pub label: String,
    pub used_pct: f32,
    pub resets_at: Option<i64>,
    pub observed_at: i64,
}

/// What the install last decided about an adapter's usage limit. Not sent to clients.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageLimitState {
    pub limited: bool,
    pub label: Option<String>,
    pub used_pct: Option<f32>,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ApprovalDecision {
    Approved,
    Rejected,
}

impl ApprovalDecision {
    pub fn status(self) -> ApprovalStatus {
        match self {
            Self::Approved => ApprovalStatus::Approved,
            Self::Rejected => ApprovalStatus::Rejected,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Approval {
    pub id: ApprovalId,
    pub kind: String,
    pub title: String,
    pub details: String,
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub task_id: Option<TaskId>,
    /// The request moved its task to `blocked`, so deciding it may move the task back to `todo`.
    pub blocked_task: bool,
    pub status: ApprovalStatus,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    pub reason: Option<String>,
    /// Set for an approval of kind `external_action`: the outside call it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external: Option<crate::connectors::ExternalAction>,
    /// Set for an approval of kind `hire_agent`: the agent it asks to hire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hire: Option<HireRequest>,
    /// Set for an approval of kind `delete_agent`: the agent it asks to delete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delete: Option<Box<DeleteRequest>>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A browser push subscription, as the Push API reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushSubscription {
    pub endpoint: String,
    pub keys: PushSubscriptionKeys,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

// Client method params. They live with the records they carry.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CostsSummaryParams {
    pub company_id: CompanyId,
    /// Inclusive start, Unix milliseconds. Defaults to the start of the current UTC month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<i64>,
    /// Exclusive end, Unix milliseconds. Defaults to the start of the next UTC month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<i64>,
    #[serde(default)]
    pub group_by: CostGroup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CostsSummaryResult {
    pub rows: Vec<CostSummaryRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CostsByTaskParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CostsByTaskResult {
    /// One row per task that has any usage, in task ID order. Every month, not only this one.
    pub rows: Vec<TaskCostRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BudgetsListParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BudgetsListResult {
    pub budgets: Vec<Budget>,
    /// Set while spend could not be recorded for this company.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<SpendFault>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BudgetsAcknowledgeFaultParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BudgetsIncidentsParams {
    pub company_id: CompanyId,
    /// Newest first. Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Return incidents strictly older than this incident ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<IncidentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BudgetsIncidentsResult {
    pub incidents: Vec<BudgetIncident>,
    /// Pass as `before` to load the next page; omitted when there are no older incidents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before: Option<IncidentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageClearParams {
    pub adapter: AdapterKind,
    /// The window's label as `usage.windows` shows it.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BudgetsSetParams {
    pub company_id: CompanyId,
    pub scope: BudgetScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// The team of a `team` budget (API level 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
    pub limit_e7: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_percent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard_stop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation_e7: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BudgetResult {
    pub budget: Budget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BudgetsDeleteParams {
    pub company_id: CompanyId,
    pub budget_id: BudgetId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageWindowsResult {
    pub windows: Vec<UsageWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ApprovalsListParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ApprovalStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApprovalsListResult {
    pub approvals: Vec<Approval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApprovalsGetParams {
    pub company_id: CompanyId,
    pub approval_id: ApprovalId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApprovalResult {
    pub approval: Approval,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ApprovalsDecideParams {
    pub company_id: CompanyId,
    pub approval_id: ApprovalId,
    pub decision: ApprovalDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushPublicKeyResult {
    /// Uncompressed VAPID public key, base64url without padding. This is `applicationServerKey`.
    pub public_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct PushSubscribeParams {
    pub subscription: PushSubscription,
    /// Whether this device shows the live notification (`plan/27`). Left out, the stored choice
    /// stays; a new subscription is off until `push.set_live`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
}

/// `push.set_live`, and the answer of `push.subscribe`: whether this device shows the live
/// notification. Alerts are not affected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushLiveResult {
    pub live: bool,
}

/// `push.set_live`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PushSetLiveParams {
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct PushUnsubscribeParams {
    /// Drops this endpoint. Without one, drops every subscription of this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}
