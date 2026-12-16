//! Managers manage their part of the tree (`plan/23`): the teams below them, archiving and
//! restoring the agents below them, and asking the owner to delete one. Every change here is the
//! owner's matching change with the agent as the actor, announced the same way. Nothing here
//! starts, wakes or retries a run; deciding a delete wakes the asker once, as every approval does.

use serde_json::Value;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentId, AgentStatus, AgentTrust, Approval, CompanyId,
    DELETE_AGENT_KIND, Event, FallbackMode, FallbackTarget, ProjectId, RunId, TaskId, Team, TeamId,
    TeamPlace, WorkspaceMode, now_ms,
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
    if crate::hiring::has_disallowed_control_chars(reason) {
        return Err(EngineError::Invalid(
            "reason must not contain control characters other than newline and tab".into(),
        ));
    }
    Ok(reason.to_owned())
}

/// What a managing agent asks to change on an agent below it with `agent_update`.
pub struct AgentUpdate {
    pub caller: AgentId,
    pub run_id: RunId,
    pub target: AgentId,
    pub name: Option<String>,
    pub title: Option<String>,
    pub instructions: Option<String>,
    pub adapter: Option<AdapterKind>,
    pub adapter_config: Option<Value>,
    pub heartbeat_interval_s: Option<Option<i64>>,
    pub trust: Option<AgentTrust>,
    pub can_edit_own_instructions: Option<Option<bool>>,
    pub use_all_connectors: Option<Option<bool>>,
    /// Replaces the whole set of attached projects (API level 50); an empty list detaches all.
    pub project_ids: Option<Vec<ProjectId>>,
    /// The project a work task without an explicit project belongs to; `None` clears it. When
    /// set it must be in the attached set.
    pub default_project_id: Option<Option<ProjectId>>,
    /// Reparents the target (`plan/49`, API level 51): `Some(None)` means the agent leaves its
    /// manager's subtree — refused today — and `Some(Some(id))` moves it under a new manager.
    pub reports_to: Option<Option<AgentId>>,
    /// Moves the target into a team (`plan/49`): `Some(Some(id))` joins a team below the caller,
    /// `Some(None)` takes it out of its team.
    pub team_id: Option<Option<TeamId>>,
    /// The fallback mode (`plan/49`); `Some(None)` clears it.
    pub fallback_mode: Option<Option<FallbackMode>>,
    /// The fallback chain (`plan/49`).
    pub fallback_chain: Option<Vec<FallbackTarget>>,
    /// The run workspace mode (`plan/49`); `Some(None)` clears it back to the company default.
    pub workspace_mode: Option<Option<WorkspaceMode>>,
}
/// What a manager's `delete_agent` call did.
#[allow(clippy::large_enum_variant)]
pub enum DeleteOutcome {
    /// The company lets managers delete without approval: the agent was deleted at once.
    Now(Agent),
    /// The delete waits for the owner's approval.
    Asked(Approval),
}

/// What an agent asks for with `delete_agent`.
pub struct DeleteAsk {
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub target: AgentId,
    pub reason: String,
}

impl Engine {
    /// `agent_update`: `caller` updates an agent below it (never itself, never status, never
    /// trust higher than `caller`'s), in one transaction, with the same checks as the owner's
    /// `agents.update`. Wakes nobody.
    pub fn update_agent_by(&self, company_id: &CompanyId, ask: AgentUpdate) -> Result<Agent> {
        for field in [&ask.name, &ask.title, &ask.instructions]
            .into_iter()
            .flatten()
        {
            if crate::hiring::has_disallowed_control_chars(field) {
                return Err(EngineError::Invalid(
                    "the update must not contain control characters other than newline and tab"
                        .into(),
                ));
            }
        }
        let name = ask
            .name
            .as_deref()
            .map(|text| crate::hiring::one_line(text, "name", crate::hiring::MAX_NAME_CHARS))
            .transpose()?;
        let title = ask
            .title
            .as_deref()
            .map(|text| crate::hiring::one_line(text, "title", crate::hiring::MAX_TITLE_CHARS))
            .transpose()?;
        let instructions = ask
            .instructions
            .as_deref()
            .map(|value| {
                crate::hiring::text(value, "instructions", crate::hiring::MAX_INSTRUCTIONS_CHARS)
            })
            .transpose()?;
        if let Some(config) = &ask.adapter_config {
            crate::agent_config::check_delegated(config).map_err(EngineError::Invalid)?;
        }
        if let Some(Some(seconds)) = ask.heartbeat_interval_s
            && seconds <= 0
        {
            return Err(EngineError::Invalid(
                "heartbeat_interval_s must be more than 0".into(),
            ));
        }
        if let Some(adapter) = ask.adapter
            && matches!(adapter, AdapterKind::Http | AdapterKind::Process)
        {
            return Err(EngineError::Conflict(format!(
                "You cannot move {} onto {} or process: an agent you manage runs on a tool, not a \
                 program.",
                ask.target,
                match adapter {
                    AdapterKind::Http => "http",
                    _ => "process",
                }
            )));
        }
        if let Some(adapter) = ask.adapter
            && let Some(block) = self.hire_tool_block(adapter)?
        {
            return Err(EngineError::Conflict(block));
        }
        let non_harness_block = if ask.adapter.is_none() && ask.adapter_config.is_some() {
            Some((
                self.hire_tool_block(AdapterKind::Http)?,
                self.hire_tool_block(AdapterKind::Process)?,
            ))
        } else {
            None
        };
        // The plan/49 fields (reparent, team, fallback, workspace) unlock only with full
        // sub-agent control on for the caller; every other field works without it.
        let db = self.inner.store.company(company_id)?;
        let reparenting = ask.reports_to.is_some()
            || ask.team_id.is_some()
            || ask.fallback_mode.is_some()
            || ask.fallback_chain.is_some()
            || ask.workspace_mode.is_some();
        let control_reader = reparenting
            .then(|| db.delegated_control_reader())
            .transpose()?;
        let reports_to_ref = ask.reports_to.as_ref().map(|opt| opt.as_ref());
        let team_id_ref = ask.team_id.as_ref().map(|opt| opt.as_ref());
        let (updated, others) = db.update_agent_by(
            &ask.caller,
            &ask.target,
            &ask.run_id,
            reports_to_ref,
            team_id_ref,
            |caller, agent| {
                if let Some(check) = control_reader {
                    check(&caller.id)?;
                }
                if let Some((http_block, process_block)) = &non_harness_block {
                    match agent.adapter {
                        AdapterKind::Http => {
                            if let Some(block) = http_block {
                                return Err(EngineError::Conflict(block.clone()));
                            }
                        }
                        AdapterKind::Process => {
                            if let Some(block) = process_block {
                                return Err(EngineError::Conflict(block.clone()));
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(trust) = ask.trust {
                    if trust == AgentTrust::Trusted && caller.trust != AgentTrust::Trusted {
                        return Err(EngineError::Invalid(
                        "You have low trust, so you cannot give an agent trusted memory access."
                            .into(),
                    ));
                    }
                    agent.trust = trust;
                }
                if let Some(name) = &name {
                    agent.name = name.clone();
                }
                if let Some(title) = &title {
                    agent.title = title.clone();
                }
                if let Some(config) = crate::agent_config::for_delegated_update(
                    agent.adapter,
                    &agent.adapter_config,
                    ask.adapter,
                    ask.adapter_config.as_ref(),
                )
                .map_err(EngineError::Invalid)?
                {
                    agent.adapter_config = config;
                }
                if let Some(adapter) = ask.adapter {
                    agent.adapter = adapter;
                }
                if let Some(heartbeat) = ask.heartbeat_interval_s {
                    agent.heartbeat_interval_s = heartbeat;
                }
                if let Some(instructions) = &instructions
                    && instructions != &agent.instructions
                {
                    agent.instructions = instructions.clone();
                    agent.instructions_author = Some(Actor::Agent(caller.id.clone()));
                    agent.instructions_updated_at = Some(now_ms());
                }
                if let Some(own) = ask.can_edit_own_instructions {
                    agent.can_edit_own_instructions = own;
                }
                if let Some(all) = ask.use_all_connectors {
                    agent.use_all_connectors = all;
                }
                if ask.project_ids.is_some() || ask.default_project_id.is_some() {
                    let (project_ids, default_project_id) =
                        zerohead_store::normalize_agent_projects(
                            ask.project_ids.clone(),
                            ask.default_project_id.clone(),
                            &agent.project_ids,
                            agent.default_project_id.as_ref(),
                        )
                        .map_err(|error| match error {
                            zerohead_store::StoreError::Invalid(message) => {
                                EngineError::Invalid(message)
                            }
                            other => EngineError::Store(other),
                        })?;
                    // A manager may only attach projects attached to it (API level 50); one
                    // with no attachments may attach any. Check both explicitly named projects
                    // (`project_ids` and `default_project_id`) and any newly added attachment.
                    if !caller.project_ids.is_empty() {
                        let named_outside = ask
                            .project_ids
                            .iter()
                            .flatten()
                            .chain(ask.default_project_id.as_ref().and_then(|d| d.as_ref()))
                            .any(|id| !caller.project_ids.contains(id));
                        let added_outside = project_ids.iter().any(|id| {
                            !agent.project_ids.contains(id) && !caller.project_ids.contains(id)
                        });
                        if named_outside || added_outside {
                            return Err(EngineError::Conflict(
                                "You can only attach projects that are attached to you.".into(),
                            ));
                        }
                    }
                    agent.project_ids = project_ids;
                    agent.default_project_id = default_project_id;
                }
                if let Some(mode) = ask.fallback_mode {
                    agent.fallback_mode = mode;
                }
                if let Some(chain) = ask.fallback_chain.clone() {
                    let primary = (agent.adapter, &agent.adapter_config);
                    agent.fallback_chain = self.validate_fallback_chain(Some(primary), &chain)?;
                }
                if let Some(mode) = ask.workspace_mode {
                    agent.workspace_mode = mode;
                }
                Ok(())
            },
        )?;
        Ok(self.announce_agent_updated(company_id, updated, others))
    }

    /// Requests a subordinate run with the usual run admission checks. Authorization and
    /// task assignment are checked again in the same transaction that queues the wakeup.
    pub fn run_now_by(
        &self,
        company_id: &CompanyId,
        caller: &AgentId,
        agent_id: &AgentId,
        task_id: Option<&TaskId>,
    ) -> Result<()> {
        // Held for the whole request: an update cannot start its hold between this check and the
        // wakeup below.
        let _not_held = self.run_gate()?;
        let db = self.inner.store.company(company_id)?;
        // An archived agent is a conflict, a deleted one is not found.
        let agent = db.get_working_agent(agent_id)?;
        if agent.status == AgentStatus::Paused {
            return Err(EngineError::Conflict(format!(
                "{} is paused; resume the agent before running it",
                agent.name
            )));
        }
        if let Some(words) = self.harness_block(agent.adapter)? {
            return Err(EngineError::Conflict(words));
        }
        let task = match task_id {
            Some(task_id) => {
                let t = db.get_task(task_id)?;
                if t.assignee_agent_id.as_ref() != Some(agent_id) {
                    return Err(EngineError::Invalid(format!(
                        "the task is not assigned to {}",
                        agent.name
                    )));
                }
                Some(t)
            }
            None => None,
        };
        let (config, _) = crate::fallback::overlay_task_overrides(&agent, task.as_ref());
        if let Some(words) = self.openrouter_block_for_config(agent.adapter, &config)? {
            return Err(EngineError::Conflict(words));
        }
        let now = now_ms();
        if self.sandbox_required_for_task(&db, &agent, task.as_ref()) {
            let _ = self.apply_holds(company_id, &db, &agent, now);
            return Err(EngineError::Conflict(format!(
                "{} is a low-trust agent and this company requires a Docker or SSH sandbox. Assign the task to a sandboxed project or turn off the low-trust sandbox rule in Settings.",
                agent.name
            )));
        }
        // Never answers success for a run that cannot start.
        if self.fault_in(company_id, &db)?.is_some() {
            return Err(Self::spend_fault_error());
        }
        match self.budget_blocks_agent(&db, agent_id, now) {
            Ok(true) => {
                if let Err(error) = self.apply_holds(company_id, &db, &agent, now).or_else(|_| {
                    self.fail_closed_budget(company_id, &db, agent_id)
                        .map(|()| agent.clone())
                }) {
                    tracing::error!(%error, "could not mark the agent budget-blocked");
                }
                return Err(EngineError::BudgetExceeded("monthly budget reached".into()));
            }
            Ok(false) => {
                if let Err(error) = self.apply_holds(company_id, &db, &agent, now) {
                    tracing::error!(%error, "could not refresh holds; the run will not start");
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
        db.request_run_by(caller, agent_id, task_id)?;
        Ok(())
    }

    /// Announces an updated agent (with secrets masked) and any team/manager/hold changes.
    pub fn announce_agent_updated(
        &self,
        company_id: &CompanyId,
        agent: Agent,
        others: zerohead_store::TeamsChanged,
    ) -> Agent {
        let masked = crate::agent_config::mask_agent(agent);
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: masked.clone(),
            },
        );
        self.announce_teams(company_id, others);
        masked
    }

    /// Changes an agent's status (`paused` or `active`) as the owner, sharing the status-change
    /// path with manager `agent_pause` / `agent_resume`.
    pub fn set_agent_status(
        &self,
        company_id: &CompanyId,
        target: &AgentId,
        status: AgentStatus,
    ) -> Result<Agent> {
        self.set_agent_status_as(company_id, None, target, status, None)
    }

    /// `agent_pause` / `agent_resume`: `caller` pauses or resumes a live agent below it (never
    /// itself), optionally with a reason in the activity log. Shares the owner's status-change
    /// and announcement path.
    pub fn set_agent_status_by(
        &self,
        company_id: &CompanyId,
        caller: &AgentId,
        run_id: &RunId,
        target: &AgentId,
        status: AgentStatus,
        reason: Option<&str>,
    ) -> Result<Agent> {
        self.set_agent_status_as(company_id, Some((caller, run_id)), target, status, reason)
    }

    fn set_agent_status_as(
        &self,
        company_id: &CompanyId,
        by: Option<(&AgentId, &RunId)>,
        target: &AgentId,
        status: AgentStatus,
        reason: Option<&str>,
    ) -> Result<Agent> {
        let reason = reason.map(checked_reason).transpose()?;
        let db = self.inner.store.company(company_id)?;
        let updated = db.set_agent_status_as(by, target, status, reason.as_deref())?;
        Ok(self.announce_agent_updated(
            company_id,
            updated,
            zerohead_store::TeamsChanged::default(),
        ))
    }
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
        let mut changed = match by {
            Some(caller) => db.delete_team_by(caller, team_id)?,
            None => db.delete_team(team_id)?,
        };
        let (team, budget) = changed.deleted.take().expect("a deleted team");
        if let Some(budget_id) = budget {
            self.publish(company_id, Event::BudgetDeleted { budget_id });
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

    /// `delete_agent`: deletes at once when `agents_delete_without_approval` is on (archive if live
    /// then delete in one transaction), otherwise records an approval of kind `delete_agent` that
    /// waits for the owner. Refusals record nothing.
    pub fn request_delete(&self, company_id: &CompanyId, ask: DeleteAsk) -> Result<DeleteOutcome> {
        let reason = checked_reason(&ask.reason)?;
        let db = self.inner.store.company(company_id)?;
        let budget = crate::archive::agent_budget(&db, &ask.target)?;
        if let Some((archived, deleted)) = db.delete_at_once(&ask.agent_id, &ask.target, &reason)? {
            let agent = crate::agent_config::mask_agent(deleted.agent.clone());
            if let Some(archived) = archived {
                self.announce_archived(company_id, &db, archived);
            }
            self.announce_deleted(company_id, &db, deleted, budget);
            return Ok(DeleteOutcome::Now(agent));
        }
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
        Ok(DeleteOutcome::Asked(approval))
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
