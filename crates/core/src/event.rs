//! Events pushed to subscribed clients (design section 3).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::connectors::{Connector, ConnectorCall, ConnectorGrant};
use crate::governance::{Approval, BudgetIncident, SpendFault};
use crate::ids::*;
use crate::model::*;
use crate::run_event::RunLogEntry;

/// One event with its payload: `{"event":"task.updated","data":{"task":{…}}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data")]
#[ts(export)]
pub enum Event {
    #[serde(rename = "company.created")]
    CompanyCreated { company: Company },
    #[serde(rename = "company.updated")]
    CompanyUpdated { company: Company },
    /// The company's own settings changed (`companies.update_settings`).
    #[serde(rename = "company.settings_updated")]
    CompanySettingsUpdated { settings: CompanySettings },
    #[serde(rename = "project.created")]
    ProjectCreated { project: Project },
    #[serde(rename = "project.updated")]
    ProjectUpdated { project: Project },
    #[serde(rename = "agent.created")]
    AgentCreated { agent: Agent },
    #[serde(rename = "agent.updated")]
    AgentUpdated { agent: Agent },
    /// The agent was deleted for good (`agents.delete` or the 30-day sweep). Its row stays for
    /// past runs and costs; it is no longer listed.
    #[serde(rename = "agent.deleted")]
    AgentDeleted { agent_id: AgentId },
    #[serde(rename = "task.created")]
    TaskCreated { task: Task },
    #[serde(rename = "task.updated")]
    TaskUpdated { task: Task },
    #[serde(rename = "comment.created")]
    CommentCreated { comment: TaskComment },
    #[serde(rename = "run.started")]
    RunStarted { run: Run },
    /// A finished run changed without running again, such as the owner opening it
    /// (`runs.mark_seen`). Never sent for a run's own start or end, and never sends a push.
    #[serde(rename = "run.updated")]
    RunUpdated { run: Run },
    #[serde(rename = "run.event")]
    RunEvent { run_id: RunId, entry: RunLogEntry },
    #[serde(rename = "run.finished")]
    RunFinished { run: Run },
    /// `agent_id` is set when the change is in that agent's own memory (an agent that works on
    /// its own), and left out for company memory. The same holds for the two events below.
    #[serde(rename = "memory.changed")]
    MemoryChanged {
        change: MemoryChange,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        agent_id: Option<AgentId>,
    },
    #[serde(rename = "memory.proposal_created")]
    MemoryProposalCreated {
        proposal: MemoryProposal,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        agent_id: Option<AgentId>,
    },
    #[serde(rename = "memory.proposal_resolved")]
    MemoryProposalResolved {
        proposal_id: String,
        resolution: MemoryProposalResolution,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        agent_id: Option<AgentId>,
    },
    #[serde(rename = "budget.incident")]
    BudgetIncident { incident: BudgetIncident },
    /// A budget was set or changed, in any scope (API level 23).
    #[serde(rename = "budget.updated")]
    BudgetUpdated { budget: crate::governance::Budget },
    /// A budget was removed (API level 23). A team's budget removed with its team is said too.
    #[serde(rename = "budget.deleted")]
    BudgetDeleted { budget_id: crate::ids::BudgetId },
    #[serde(rename = "budget.fault_raised")]
    BudgetFaultRaised { fault: SpendFault },
    #[serde(rename = "budget.fault_cleared")]
    BudgetFaultCleared {},
    #[serde(rename = "usage.limited")]
    UsageLimited {
        adapter: AdapterKind,
        label: String,
        used_pct: f32,
        resets_at: Option<i64>,
    },
    #[serde(rename = "usage.cleared")]
    UsageCleared { adapter: AdapterKind },
    #[serde(rename = "approval.requested")]
    ApprovalRequested { approval: Approval },
    #[serde(rename = "approval.decided")]
    ApprovalDecided { approval: Approval },
    #[serde(rename = "connector.created")]
    ConnectorCreated { connector: Connector },
    #[serde(rename = "connector.updated")]
    ConnectorUpdated { connector: Connector },
    #[serde(rename = "connector.deleted")]
    ConnectorDeleted { connector_id: ConnectorId },
    #[serde(rename = "connector.granted")]
    ConnectorGranted { grant: ConnectorGrant },
    #[serde(rename = "connector.revoked")]
    ConnectorRevoked {
        connector_id: ConnectorId,
        agent_id: AgentId,
    },
    #[serde(rename = "connector.call")]
    ConnectorCall { call: ConnectorCall },
    /// A trigger's event was recorded (API level 12), with what became of it.
    #[serde(rename = "trigger.event")]
    TriggerEvent {
        event: Box<crate::triggers::TriggerEvent>,
    },
    /// A trigger was made, changed (paused, held, released, its count) or removed.
    #[serde(rename = "trigger.updated")]
    TriggerUpdated {
        trigger: Box<crate::triggers::Trigger>,
    },
    #[serde(rename = "trigger.deleted")]
    TriggerDeleted { trigger_id: TriggerId },
    /// A routine was made or changed: its lines, paused or resumed, what it did when it was due
    /// (API level 17).
    #[serde(rename = "routine.updated")]
    RoutineUpdated {
        routine: Box<crate::routines::Routine>,
    },
    #[serde(rename = "routine.deleted")]
    RoutineDeleted { routine_id: RoutineId },
    /// A team was made, renamed or placed (API level 19, `plan/22`).
    #[serde(rename = "team.updated")]
    TeamUpdated { team: crate::teams::Team },
    #[serde(rename = "team.deleted")]
    TeamDeleted { team_id: crate::ids::TeamId },
    /// An Inbox item was created, updated, marked read or closed (API level 31, `plan/29`).
    #[serde(rename = "inbox.updated")]
    InboxUpdated { item: Box<crate::inbox::InboxItem> },
    /// Every unread Inbox item was marked read (`inbox.mark_all_read`, API level 31).
    #[serde(rename = "inbox.bulk_read")]
    InboxBulkRead { read_at: i64 },
    /// A harness's cached model catalog was refreshed (`plan/30`, API level 32).
    #[serde(rename = "harness.models_updated")]
    HarnessModelsUpdated { harness: AdapterKind },
    /// The cached OpenRouter model catalog was refreshed (`plan/30`, API level 32).
    #[serde(rename = "openrouter.models_updated")]
    OpenRouterModelsUpdated {},
    /// An install-wide adapter cooldown was set or cleared (`plan/32`, API level 34).
    #[serde(rename = "fallback.changed")]
    FallbackChanged {
        cooldowns: Vec<crate::fallback::AdapterCooldown>,
    },
    /// Owner recorded or updated feedback on a run (`plan/33`, API level 35).
    #[serde(rename = "skill.feedback_updated")]
    SkillFeedbackUpdated {
        feedback: Box<crate::skills::RunFeedback>,
    },
    /// Linked external skill folders were added, removed, or synced (`plan/33`, API level 35).
    #[serde(rename = "skill.sources_updated")]
    SkillSourcesUpdated {},
    /// A task's git worktree was created, merged, discarded, or had its PR URL updated (`plan/34`, API level 39).
    #[serde(rename = "task.worktree_updated")]
    WorktreeUpdated {
        task_id: TaskId,
        worktree: crate::worktrees::TaskWorktree,
    },
    /// An agent attached an image, video, or link to a task or assistant turn (`plan/44`, API level 44).
    #[serde(rename = "attachment.created")]
    AttachmentCreated {
        attachment: Box<crate::attachments::Attachment>,
    },
    /// An attachment was deleted from a task or assistant turn (`plan/44`, API level 44).
    #[serde(rename = "attachment.deleted")]
    AttachmentDeleted {
        attachment_id: AttachmentId,
        task_id: TaskId,
    },
}

impl Event {
    /// Company events reach every signed-in connection; the rest only reach subscribers of the
    /// company.
    pub fn is_company_level(&self) -> bool {
        matches!(
            self,
            Self::CompanyCreated { .. }
                | Self::CompanyUpdated { .. }
                | Self::HarnessModelsUpdated { .. }
                | Self::OpenRouterModelsUpdated {}
                | Self::FallbackChanged { .. }
        )
    }
}

/// An event as sent to a client:
/// `{"event":"task.updated","company_id":"…","seq":42,"data":{…}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EventFrame {
    pub company_id: CompanyId,
    /// Goes up by one per event on a connection.
    pub seq: u64,
    #[serde(flatten)]
    pub event: Event,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_match_the_envelope_in_the_design() {
        let company = Company {
            id: CompanyId::from("c1"),
            name: "Acme".into(),
            created_at: 1,
            updated_at: 2,
        };
        let frame = EventFrame {
            company_id: company.id.clone(),
            seq: 42,
            event: Event::CompanyUpdated { company },
        };
        let json = serde_json::to_value(&frame).unwrap();
        assert_eq!(
            json,
            json!({
                "event": "company.updated",
                "company_id": "c1",
                "seq": 42,
                "data": {"company": {"id": "c1", "name": "Acme", "created_at": 1, "updated_at": 2}}
            })
        );
        assert_eq!(serde_json::from_value::<EventFrame>(json).unwrap(), frame);
    }
}
