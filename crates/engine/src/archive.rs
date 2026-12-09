//! Archiving, restoring and deleting an agent, and the 30-day sweep (`plan/12`). None of it
//! starts, wakes or retries a run.

use std::path::Path;

use zerohead_core::{Actor, Agent, AgentId, CompanyId, Event};

use crate::{Engine, Result};

/// How long an archived agent is kept before the sweep deletes it.
pub const ARCHIVE_KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;

impl Engine {
    /// Archives the agent and announces every change: the agent, each agent that moved up, each
    /// task handed back with its comment, and each retired approval.
    pub fn archive_agent(&self, company_id: &CompanyId, agent_id: &AgentId) -> Result<Agent> {
        let db = self.inner.store.company(company_id)?;
        let archived = db.archive_agent(agent_id)?;
        Ok(self.announce_archived(company_id, &db, archived))
    }

    /// Announces everything archiving changed and returns the archived agent.
    pub(crate) fn announce_archived(
        &self,
        company_id: &CompanyId,
        db: &zerohead_store::CompanyDb,
        archived: zerohead_store::Archived,
    ) -> Agent {
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: archived.agent.clone(),
            },
        );
        for agent in archived.moved {
            self.publish(company_id, Event::AgentUpdated { agent });
        }
        for team in archived.teams {
            self.publish(company_id, Event::TeamUpdated { team });
        }
        for task in archived.tasks {
            self.publish(company_id, Event::TaskUpdated { task });
        }
        for comment in archived.comments {
            self.publish(company_id, Event::CommentCreated { comment });
        }
        for approval in archived.approvals {
            self.publish(company_id, Event::ApprovalDecided { approval });
        }
        self.announce_routines(company_id, db, &archived.routines);
        // The agent left its team, so a team budget may count less now: work the holds out
        // again, whether or not any team moved with it.
        self.refresh_team_holds(company_id);
        archived.agent
    }

    /// Takes the agent out of the archive, paused. Wakes nothing.
    pub fn restore_agent(&self, company_id: &CompanyId, agent_id: &AgentId) -> Result<Agent> {
        let agent = self
            .inner
            .store
            .company(company_id)?
            .restore_agent(agent_id)?;
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: agent.clone(),
            },
        );
        Ok(agent)
    }

    /// Deletes an archived agent for good, as the owner.
    pub fn delete_agent(&self, company_id: &CompanyId, agent_id: &AgentId) -> Result<()> {
        self.delete_agent_as(company_id, agent_id, &Actor::User)
    }

    fn delete_agent_as(
        &self,
        company_id: &CompanyId,
        agent_id: &AgentId,
        actor: &Actor,
    ) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        let budget = agent_budget(&db, agent_id)?;
        let deleted = db.delete_agent_as(agent_id, actor)?;
        self.announce_deleted(company_id, &db, deleted, budget);
        Ok(())
    }

    /// Announces a deletion and removes the agent's own folder. `budget` is the agent's budget
    /// as it was before, which went with it.
    pub(crate) fn announce_deleted(
        &self,
        company_id: &CompanyId,
        db: &zerohead_store::CompanyDb,
        deleted: zerohead_store::Deleted,
        budget: Option<zerohead_core::BudgetId>,
    ) {
        // Its budget goes with it: said to every device too (API level 23).
        if let Some(budget_id) = budget {
            self.publish(company_id, Event::BudgetDeleted { budget_id });
        }
        // Its own memory (`plan/14`) is in that folder: forgotten first, then removed with it.
        self.forget_agent_memory(company_id, &deleted.agent.id);
        remove_agent_folder(&self.inner.store.company_dir(company_id), &deleted.agent.id);
        self.announce_routines(company_id, db, &deleted.routines);
        for connector_id in deleted.grants {
            self.publish(
                company_id,
                Event::ConnectorRevoked {
                    connector_id,
                    agent_id: deleted.agent.id.clone(),
                },
            );
        }
        self.publish(
            company_id,
            Event::AgentDeleted {
                agent_id: deleted.agent.id,
            },
        );
    }

    /// Deletes every agent archived [`ARCHIVE_KEEP_MS`] or longer before `now`, in every
    /// company. It only deletes. A company that cannot be read is logged and skipped. Returns how
    /// many were deleted.
    pub fn sweep_archived_at(&self, now: i64) -> Result<usize> {
        let mut deleted = 0;
        for company in self.inner.store.list_companies()? {
            let due = match self
                .inner
                .store
                .company(&company.id)
                .and_then(|db| db.archived_by(now - ARCHIVE_KEEP_MS))
            {
                Ok(due) => due,
                Err(error) => {
                    tracing::error!(company = %company.id, %error, "could not read the archive");
                    continue;
                }
            };
            for agent_id in due {
                match self.delete_agent_as(&company.id, &agent_id, &Actor::System) {
                    Ok(()) => deleted += 1,
                    Err(error) => tracing::error!(
                        company = %company.id,
                        agent = %agent_id,
                        %error,
                        "could not delete an archived agent"
                    ),
                }
            }
        }
        Ok(deleted)
    }
}

impl Engine {
    /// Announces what a team change did (`plan/22`): the team, the teams that moved and every
    /// agent whose team or manager changed. Wakes nobody.
    pub fn announce_teams(&self, company_id: &CompanyId, changed: zerohead_store::TeamsChanged) {
        for team in changed.team.into_iter().chain(changed.teams) {
            self.publish(company_id, Event::TeamUpdated { team });
        }
        for agent in changed.agents {
            self.publish(company_id, Event::AgentUpdated { agent });
        }
        for task in changed.tasks {
            self.publish(company_id, Event::TaskUpdated { task });
        }
        // A team budget holds the team's people as they are now (`plan/22` §6): who is held may
        // have changed. Only reporting; the scheduler checks again before any run.
        self.refresh_team_holds(company_id);
    }

    /// Works out every agent's budget holds again, after a change of teams.
    pub(crate) fn refresh_team_holds(&self, company_id: &CompanyId) {
        let refreshed = self
            .inner
            .store
            .company(company_id)
            .map_err(crate::EngineError::from)
            .and_then(|db| self.refresh_holds(company_id, &db, zerohead_core::now_ms()));
        if let Err(error) = refreshed {
            tracing::error!(%error, "could not refresh budget holds after a change of teams");
        }
    }
}

/// The id of the agent's own budget, if it has one.
pub(crate) fn agent_budget(
    db: &zerohead_store::CompanyDb,
    agent_id: &AgentId,
) -> Result<Option<zerohead_core::BudgetId>> {
    Ok(db
        .list_budgets()?
        .into_iter()
        .find(|b| b.agent_id.as_ref() == Some(agent_id))
        .map(|b| b.id))
}

/// Removes `<company dir>/agents/<agent id>/`, the agent's own folder, and nothing else. A folder
/// that cannot be removed is logged and left; the agent stays deleted.
fn remove_agent_folder(company_dir: &Path, agent_id: &AgentId) {
    let id = agent_id.as_str();
    // The ID comes from the database; still, never a path made of anything but one plain name.
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        tracing::error!(agent = %agent_id, "not removing the folder of an agent with an odd ID");
        return;
    }
    let folder = company_dir.join("agents").join(id);
    match std::fs::remove_dir_all(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::error!(
            folder = %folder.display(),
            %error,
            "could not remove a deleted agent's folder; it is left"
        ),
    }
}
