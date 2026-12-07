//! Composio triggers (`plan/11` §6, milestones 5–6, API level 12): a trigger instance at Composio
//! plus the owner's rule for what each event does, and the events it recorded.
//!
//! No type here carries the webhook signing secret or the hook address: they stay on the server.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::ids::{AgentId, CompanyId, ConnectorId, TaskId, TriggerEventId, TriggerId};

/// Most tasks one trigger may ever create in a day, whatever the owner sets (`plan/11` §6).
pub const TRIGGER_MAX_PER_DAY: u32 = 60;
/// The defaults: 6 tasks an hour and 30 a day.
pub const TRIGGER_DEFAULT_PER_HOUR: u32 = 6;
pub const TRIGGER_DEFAULT_PER_DAY: u32 = 30;

/// What an event does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerRule {
    /// It is listed and nothing wakes (the default).
    #[default]
    Record,
    /// It makes one task for the chosen agent, under every limit of `plan/11` §6.
    CreateTask,
}

/// How a trigger held at its cap starts again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerResume {
    /// Only when the owner says so (the default).
    #[default]
    Owner,
    /// By itself when the window that was full has room again: the next hour for the hourly
    /// cap, the next UTC day for the daily one.
    Auto,
}

/// Which cap holds a trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerCap {
    Hour,
    Day,
}

/// A trigger that reached a cap: it records events and creates no task until it resumes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggerHold {
    pub cap: TriggerCap,
    /// The cap it reached (tasks per hour or per day).
    pub limit: u32,
    /// Unix ms.
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct Trigger {
    pub id: TriggerId,
    pub connector_id: ConnectorId,
    pub toolkit: String,
    /// Composio's trigger type, such as `GMAIL_NEW_GMAIL_MESSAGE`.
    pub slug: String,
    /// The type's name, as Composio gives it.
    pub name: String,
    /// What the owner filled in on the type's config form.
    #[ts(type = "Record<string, unknown>")]
    pub config: Value,
    pub rule: TriggerRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// The task title, with `{field}` for a field of the event's data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    pub per_hour: u32,
    pub per_day: u32,
    pub resume: TriggerResume,
    /// Paused by the owner: Composio stops it and nothing is recorded.
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<TriggerHold>,
    /// Tasks it created since the UTC day began.
    pub tasks_today: u32,
    /// The task it created that is still open, which later events are added to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// What became of one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerOutcome {
    /// Listed; nothing else (a trigger that records, or a lifecycle event).
    Recorded,
    /// Added as a note to the trigger's open task. Wakes nobody.
    AddedToTask,
    /// Made a task, which wakes its agent the usual way.
    CreatedTask,
    /// The trigger is at its cap: listed, no task.
    HeldByCap,
    /// Its data names something zerohead itself made a few minutes before: listed, no task.
    OwnAction,
    /// A check could not be made, or what it needs is gone: listed, nothing started. `detail`
    /// says why.
    NotHandled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggerEvent {
    pub id: TriggerEventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<TriggerId>,
    /// Composio's `type`, such as `composio.trigger.message`.
    pub event_type: String,
    /// When Connect received it (Unix ms).
    pub received_at: i64,
    /// One line about it.
    pub summary: String,
    pub outcome: TriggerOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The event as it came, cut to 64 KiB.
    #[ts(type = "unknown")]
    pub payload: Value,
}

/// One trigger type a toolkit offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggerType {
    pub slug: String,
    pub name: String,
    pub description: String,
    /// The JSON schema of its config form.
    #[ts(type = "Record<string, unknown>")]
    pub config: Value,
}

/// Whether this computer can take trigger events.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggersStatus {
    /// Events are set to reach this computer (Composio has its address).
    pub on: bool,
    /// The computer is linked to zerohead Connect, which events need.
    pub linked: bool,
    /// When `on` was last set (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersSetParams {
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggersListParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersListResult {
    pub triggers: Vec<Trigger>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersTypesParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersTypesResult {
    pub types: Vec<TriggerType>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggersCreateParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    pub slug: String,
    #[serde(default)]
    #[ts(type = "Record<string, unknown>")]
    pub config: Value,
    #[serde(default)]
    pub rule: TriggerRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_hour: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_day: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<TriggerResume>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggersUpdateParams {
    pub company_id: CompanyId,
    pub trigger_id: TriggerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<TriggerRule>,
    /// `null` clears it.
    #[serde(
        default,
        deserialize_with = "crate::rpc::patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<AgentId>")]
    pub agent_id: Option<Option<AgentId>>,
    #[serde(
        default,
        deserialize_with = "crate::rpc::patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub template: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_hour: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_day: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<TriggerResume>,
    /// The owner lets a held trigger create tasks again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggerResult {
    pub trigger: Trigger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersDeleteParams {
    pub company_id: CompanyId,
    pub trigger_id: TriggerId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TriggersEventsParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<TriggerId>,
    /// At most 200; 50 when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TriggersEventsResult {
    pub events: Vec<TriggerEvent>,
}
