//! Managers manage their part of the tree (`plan/23`): the teams below them, archiving and
//! restoring the agents below them, and asking the owner to delete one. Every change here is the
//! owner's matching change with the agent as the actor, announced the same way. Nothing here
//! starts, wakes or retries a run; deciding a delete wakes the asker once, as every approval does.

use zerohead_core::{
    Agent, AgentId, Approval, CompanyId, DELETE_AGENT_KIND, Event, RunId, Team, TeamId, TeamPlace,
};

use crate::approvals::{ApprovalAsk, checked_request};
use crate::{Engine, EngineError, Result};

/// Requests to delete an agent one asker may leave waiting for the owner.
pub const MAX_PENDING_DELETES: i64 = 3;

const MAX_REASON_CHARS: usize = 2000;

/// A reason in the activity log or an approval: trimmed, not empty, capped, no hidden
/// characters (newline and tab are kept).
pub fn checked_reason(reason: &str) -> Result<String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(EngineError::Invalid("reason must not be empty".into()));
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(EngineError::Invalid(format!(
            "reason must be at most {MAX_REASON_CHARS} characters"
        )));
    }
    if reason.chars().any(|ch| {
        (ch.is_control() && ch != '\n' && ch != '\t')
            || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    }) {
        return Err(EngineError::Invalid(
            "reason must not contain control characters other than newline and tab".into(),
        ));
    }
    Ok(reason.to_owned())
}

/// What an agent asks for with `delete_agent`.
pub struct DeleteAsk {
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub target: AgentId,
    pub reason: String,
}

impl Engine {
    /// The owner's `teams.create`, or an agent's `team_create` when `by` is set.
    pub fn create_team(
        &self,
        company_id: &CompanyId,
        by: Option<&AgentId>,
        name: &str,
        place: Option<&TeamPlace>,
    ) -> Result<Team> {
        let db = self.inner.store.company(company_id)?;
        let team = match by {
            Some(caller) => db.create_team_by(caller, name, place)?,
            None => db.create_team(name, &place.cloned().unwrap_or_default())?,
        };
        self.publish(company_id, Event::TeamUpdated { team: team.clone() });
        Ok(team)
    }

    /// The owner's `teams.update`, or an agent's `team_update` when `by` is set.
    pub fn update_team(
        &self,
        company_id: &CompanyId,
        by: Option<&AgentId>,
        team_id: &TeamId,
        name: Option<&str>,
        place: Option<&TeamPlace>,
    ) -> Result<Team> {
        let db = self.inner.store.company(company_id)?;
        let changed = match by {
            Some(caller) => db.update_team_by(caller, team_id, name, place)?,
            None => db.update_team(team_id, name, place)?,
        };
        let team = changed.team.clone().expect("an updated team");
        self.announce_teams(company_id, changed);
        Ok(team)
    }

    /// The owner's `teams.delete`, or an agent's `team_delete` when `by` is set. Its budget goes
    /// with it and is said to every device.
    pub fn delete_team(
        &self,
        company_id: &CompanyId,
        by: Option<&AgentId>,
        team_id: &TeamId,
    ) -> Result<Team> {
        let db = self.inner.store.company(company_id)?;
        let team = db.get_team(team_id)?;
        let budget = db
            .list_budgets()?
            .into_iter()
            .find(|b| b.team_id.as_ref() == Some(team_id));
        let changed = match by {
            Some(caller) => db.delete_team_by(caller, team_id)?,
            None => db.delete_team(team_id)?,
        };
        if let Some(budget) = budget {
            self.publish(
                company_id,
                Event::BudgetDeleted {
                    budget_id: budget.id,
                },
            );
        }
        self.publish(
            company_id,
            Event::TeamDeleted {
                team_id: team_id.clone(),
            },
        );
        self.announce_teams(company_id, changed);
        Ok(team)
    }

    /// `agent_archive`: `caller` archives an agent below it, with its reason in the log.
    pub fn archive_agent_by(
        &self,
        company_id: &CompanyId,
        caller: &AgentId,
        target: &AgentId,
        reason: &str,
    ) -> Result<Agent> {
        let reason = checked_reason(reason)?;
        let db = self.inner.store.company(company_id)?;
        let archived = db.archive_agent_by(caller, target, &reason)?;
        Ok(self.announce_archived(company_id, &db, archived))
    }

    /// `agent_restore`: `caller` restores an archived agent of its own, paused. Wakes nothing.
    pub fn restore_agent_by(
        &self,
        company_id: &CompanyId,
        caller: &AgentId,
        target: &AgentId,
    ) -> Result<Agent> {
        let agent = self
            .inner
            .store
            .company(company_id)?
            .restore_agent_by(caller, target)?;
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: agent.clone(),
            },
        );
        Ok(agent)
    }

    /// `delete_agent`: records an approval of kind `delete_agent` that waits for the owner. It
    /// has no task, so it blocks none. Refusals record nothing.
    pub fn request_delete(&self, company_id: &CompanyId, ask: DeleteAsk) -> Result<Approval> {
        let reason = checked_reason(&ask.reason)?;
        let db = self.inner.store.company(company_id)?;
        let name = db
            .get_agent(&ask.target)
            .ok()
            .filter(|a| a.deleted_at.is_none())
            .map_or_else(|| ask.target.to_string(), |a| a.name);
        let request = checked_request(ApprovalAsk {
            agent_id: ask.agent_id,
            run_id: ask.run_id,
            task_id: None,
            title: format!("Delete {name}"),
            details: reason,
            kind: Some(DELETE_AGENT_KIND.to_owned()),
        })?;
        let approval = db.request_delete(&request, &ask.target, MAX_PENDING_DELETES)?;
        self.announce_requested(company_id, &db, &approval);
        Ok(approval)
    }

    /// The sentence the tool returns after a delete is asked for.
    pub fn delete_wait_message(approval: &Approval) -> String {
        let name = approval
            .delete
            .as_ref()
            .map_or("the agent", |d| d.name.as_str());
        format!(
            "Your request to delete {name} waits for the owner's approval. You do not need to \
             wait: carry on with your work. You are run again when the owner decides.\n\
             Approval ID: {}",
            approval.id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_checked() {
        assert_eq!(checked_reason("  done  ").unwrap(), "done");
        assert!(checked_reason(" ").is_err());
        assert!(checked_reason("a\u{202E}b").is_err());
        assert!(checked_reason(&"x".repeat(2001)).is_err());
        assert_eq!(checked_reason("a\nb").unwrap(), "a\nb");
    }
}
