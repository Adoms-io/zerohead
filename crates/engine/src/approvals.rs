//! Approval requests. Deciding one wakes the requesting agent and writes a decision page.
//! Nothing else in this module wakes an agent.

use std::fmt::Write as _;

use zerohead_core::{
    Actor, AgentId, Approval, ApprovalDecision, ApprovalId, ApprovalStatus, CompanyId, Event,
    RunId, TaskId, enum_str,
};
use zerohead_store::{ApprovalRequest, CompanyDb};

use crate::budgets::format_utc;
use crate::memory::{author_for_user, to_core_change};
use crate::{Engine, EngineError, Result};

const WAIT: &str = "Approval requested. Stop and wait for the owner. Do not continue until they decide.";

/// What an agent asks the owner to decide.
pub struct ApprovalAsk {
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub task_id: Option<TaskId>,
    pub title: String,
    pub details: String,
    pub kind: Option<String>,
}

impl Engine {
    pub fn list_approvals(
        &self,
        company_id: &CompanyId,
        status: Option<ApprovalStatus>,
        limit: u32,
    ) -> Result<Vec<Approval>> {
        Ok(self
            .inner
            .store
            .company(company_id)?
            .list_approvals(status, limit)?)
    }

    pub fn get_approval(&self, company_id: &CompanyId, id: &ApprovalId) -> Result<Approval> {
        Ok(self.inner.store.company(company_id)?.get_approval(id)?)
    }

    /// Records an approval for the run that asked, and blocks that run's task when it has one.
    pub fn request_approval(&self, company_id: &CompanyId, ask: ApprovalAsk) -> Result<Approval> {
        let title = ask.title.trim().to_owned();
        if title.is_empty() {
            return Err(EngineError::Invalid("an approval needs a title".into()));
        }
        let kind = ask
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|kind| !kind.is_empty())
            .unwrap_or("approval")
            .to_owned();
        let db = self.inner.store.company(company_id)?;
        let approval = db.request_approval(&ApprovalRequest {
            kind,
            title,
            details: ask.details,
            agent_id: ask.agent_id.clone(),
            run_id: ask.run_id,
            task_id: ask.task_id,
            actor: Actor::Agent(ask.agent_id).to_string(),
        })?;
        self.publish(
            company_id,
            Event::ApprovalRequested {
                approval: approval.clone(),
            },
        );
        if approval.blocked_task
            && let Some(task_id) = &approval.task_id
            && let Ok(task) = db.get_task(task_id)
        {
            self.publish(company_id, Event::TaskUpdated { task });
        }
        Ok(approval)
    }

    /// The sentence the tool returns to the agent after a request is recorded.
    pub fn approval_wait_message(approval: &Approval) -> String {
        format!("{WAIT}\nApproval ID: {}", approval.id)
    }

    /// The owner decides. The agent is woken once. A memory failure is logged and ignored.
    pub fn decide_approval(
        &self,
        company_id: &CompanyId,
        id: &ApprovalId,
        decision: ApprovalDecision,
        reason: Option<&str>,
    ) -> Result<Approval> {
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        let db = self.inner.store.company(company_id)?;
        let approval = db.decide_approval(id, decision, reason, &Actor::User.to_string())?;
        self.publish(
            company_id,
            Event::ApprovalDecided {
                approval: approval.clone(),
            },
        );
        if approval.blocked_task
            && let Some(task_id) = &approval.task_id
            && let Ok(task) = db.get_task(task_id)
        {
            self.publish(company_id, Event::TaskUpdated { task });
        }
        self.write_decision_page(company_id, &db, &approval);
        Ok(approval)
    }

    /// Text appended to a prompt when this run should see decisions. Empty when there are none.
    /// Marks the decisions as delivered.
    pub(super) fn approval_notes(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        task_id: Option<&TaskId>,
        run_id: &RunId,
    ) -> Result<String> {
        let notes = db.take_approval_notes(agent_id, task_id, run_id)?;
        Ok(format_approval_notes(&notes))
    }

    fn write_decision_page(&self, company_id: &CompanyId, db: &CompanyDb, approval: &Approval) {
        let repo = match self.memory(company_id) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    approval = %approval.id,
                    %error,
                    "could not open company memory for an approval decision"
                );
                return;
            }
        };
        let agent_name = match db.get_agent(&approval.agent_id) {
            Ok(agent) => agent.name,
            Err(error) => {
                tracing::warn!(%error, "could not name the agent on an approval decision page");
                "unknown".into()
            }
        };
        let path = format!("decisions/approval-{}.md", approval.id);
        let content = decision_page(approval, &agent_name);
        let message = format!(
            "Decide approval {}: {}",
            approval.id,
            enum_str(&approval.status)
        );
        match repo.write(&path, &content, &author_for_user(), &message) {
            Ok(change) => {
                if change.changed {
                    self.publish(
                        company_id,
                        Event::MemoryChanged {
                            change: to_core_change(change),
                        },
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    approval = %approval.id,
                    %error,
                    "could not write the approval decision page"
                );
            }
        }
    }
}

pub(super) fn format_approval_notes(notes: &[Approval]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Approval decisions\n\n");
    for approval in notes {
        let verb = match approval.status {
            ApprovalStatus::Approved => "approved",
            ApprovalStatus::Rejected => "rejected",
            ApprovalStatus::Pending => continue,
        };
        let _ = writeln!(
            out,
            "The owner {verb} \"{}\" ({}).",
            approval.title, approval.kind
        );
        match approval.reason.as_deref() {
            Some(reason) => {
                let _ = writeln!(out, "Reason: {reason}");
            }
            None => {
                let _ = writeln!(out, "Reason: No reason was given.");
            }
        }
        let _ = writeln!(out);
    }
    out.push_str("Follow these decisions. Do not request the same approval again.\n");
    out
}

fn decision_page(approval: &Approval, agent_name: &str) -> String {
    let task = approval
        .task_id
        .as_ref()
        .map(|id| id.to_string())
        .unwrap_or_else(|| "none".into());
    let decided = match approval.status {
        ApprovalStatus::Approved => "Approved",
        ApprovalStatus::Rejected => "Rejected",
        ApprovalStatus::Pending => "Pending",
    };
    let when = approval
        .decided_at
        .map(format_utc)
        .unwrap_or_else(|| "unknown".into());
    let reason = approval
        .reason
        .as_deref()
        .unwrap_or("No reason was given.");
    format!(
        "# {title}\n\
         \n\
         - Kind: {kind}\n\
         - Agent: {agent_name}\n\
         - Asked: {asked}\n\
         - Task: {task}\n\
         \n\
         {details}\n\
         \n\
         ## Decision\n\
         \n\
         {decided} at {when}.\n\
         \n\
         {reason}\n",
        title = approval.title,
        kind = approval.kind,
        asked = format_utc(approval.created_at),
        details = approval.details,
    )
}
