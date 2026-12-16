//! Approval requests. The pending cap and the task block commit together.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use zerohead_core::{
    ActivityId, Actor, Agent, AgentId, Approval, ApprovalDecision, ApprovalId, ApprovalStatus,
    DELETE_AGENT_KIND, DeleteRequest, EXTERNAL_APPROVAL_TTL_MS, ExternalAction, HireRequest,
    MAX_PENDING_APPROVALS, RunId, Task, TaskId, WakeReason, enum_str, now_ms, parse_enum,
};

use super::archive::{Archived, Deleted, archive_in, delete_in_with_reason, name_or_id};
use super::teams::reach;
use super::{CompanyDb, NewAgent};
use crate::db::{bad_value, get_opt_id};
use crate::{Result, StoreError};

/// What [`CompanyDb::request_approval`] records.
pub struct ApprovalRequest {
    pub kind: String,
    pub title: String,
    pub details: String,
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub task_id: Option<TaskId>,
    /// `agent:<id>`.
    pub actor: String,
}

/// The outside call an approval of kind `external_action` is about, as stored. It holds the
/// exact arguments: approving means approving these and no others. The connector's gateway
/// takes it back as it is, to make the call. Its fields are the gateway's own
/// `ApprovalRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalRequest {
    pub agent_id: String,
    pub connector_id: String,
    pub connector_name: String,
    pub tool: String,
    pub exposed_name: String,
    pub arguments: serde_json::Value,
    pub arguments_digest: String,
    pub arguments_summary: String,
}

/// What deciding an approval of kind `hire_agent` needs from the engine.
pub struct HireDecision<'a> {
    /// Why the new agent's tool cannot run agents now, when it cannot.
    pub harness_block: Option<String>,
    pub intro_title: &'a str,
    pub intro_description: &'a str,
}

/// What deciding an approval did besides the decision.
pub struct Decided {
    pub approval: Approval,
    /// A hire approved: the agent made and its introduction task.
    pub hired: Option<(Agent, Task)>,
    /// A delete approved (`plan/23`): what archiving did, when the agent was not archived yet,
    /// and what deleting did.
    pub deleted: Option<(Option<Archived>, Deleted)>,
}

/// Archives `target` when it is not archived yet and then deletes it in the same transaction.
fn archive_and_delete_in(
    tx: &rusqlite::Transaction<'_>,
    target: &Agent,
    actor: &Actor,
    archive_reason: &str,
    delete_reason: Option<&str>,
    now: i64,
) -> Result<(Option<Archived>, Deleted)> {
    let archived = if target.archived_at.is_none() {
        Some(archive_in(
            tx,
            &target.id,
            actor,
            Some(archive_reason),
            now,
        )?)
    } else {
        None
    };
    let gone = delete_in_with_reason(tx, &target.id, actor, delete_reason, now)?;
    Ok((archived, gone))
}

/// Why `asker` may no longer have `target` deleted, in words, or `None` when it may: the agent
/// still exists, and the asker is live and still above it.
fn delete_refusal(
    tx: &rusqlite::Transaction<'_>,
    asker: &AgentId,
    target: &AgentId,
) -> Result<Option<String>> {
    let agent = super::read_agent_with_projects(tx, target)?;
    let Some(agent) = agent.filter(|a| a.deleted_at.is_none()) else {
        return Ok(Some("That agent was already deleted.".into()));
    };
    let reach = match reach(tx, asker) {
        Ok(reach) => reach,
        Err(StoreError::NotFound(_)) => {
            return Ok(Some("The agent that asked no longer exists.".into()));
        }
        Err(StoreError::Conflict(_)) => {
            return Ok(Some(format!("{} is archived now.", name_or_id(tx, asker))));
        }
        Err(error) => return Err(error),
    };
    if !reach.covers(&agent) {
        return Ok(Some(format!(
            "{} is no longer below {}.",
            agent.name, reach.caller.name
        )));
    }
    Ok(None)
}

/// Why `agent` may not hire, in words, or `None` when it may. An agent that works on its own
/// has no team (`plan/14`); an archived or deleted one does nothing.
fn hirer_refusal(conn: &rusqlite::Connection, agent_id: &AgentId) -> Result<Option<String>> {
    let agent = super::read_agent_with_projects(conn, agent_id)?;
    Ok(match agent {
        None => Some("The agent that asked no longer exists.".into()),
        Some(agent) if agent.deleted_at.is_some() => {
            Some(format!("{} was deleted, so it cannot hire.", agent.name))
        }
        Some(agent) if agent.archived_at.is_some() => {
            Some(format!("{} is archived, so it cannot hire.", agent.name))
        }
        Some(agent) if agent.independent => Some(format!(
            "{} works on its own, so it has no team to hire into.",
            agent.name
        )),
        Some(_) => None,
    })
}

/// Makes a hired agent inside the caller's transaction: it reports to `asker` (or is placed in
/// `request.team_id`, reporting to the agent above it), never more trusted with memory than the
/// asker, with the asker as the author of its first instructions and its introduction task (whose
/// wakeup waits while it is `paused`).
fn insert_hire(
    tx: &rusqlite::Transaction<'_>,
    asker: &AgentId,
    request: &HireRequest,
    intro_title: &str,
    intro_description: &str,
    paused: bool,
) -> Result<(Agent, Task)> {
    let adapter_config = match &request.adapter_config {
        Some(config) => config.clone(),
        None => match &request.model {
            Some(model) => serde_json::json!({"model": model}),
            None => serde_json::json!({}),
        },
    };
    let asker_trust = super::teams::read_agent(tx, asker)?.trust;
    let trust = request.trust.unwrap_or(asker_trust);
    let new = NewAgent {
        name: request.name.clone(),
        title: request.title.clone(),
        reports_to: Some(asker.clone()),
        adapter: request.adapter,
        adapter_config,
        trust,
        heartbeat_interval_s: request.heartbeat_interval_s,
        instructions: request.instructions.clone(),
        independent: false,
        paused,
        project_ids: request.project_ids.clone(),
        default_project_id: request.default_project_id.clone(),
        fallback_chain: request.fallback_chain.clone(),
        fallback_mode: request.fallback_mode,
        workspace_mode: request.workspace_mode,
        full_subagent_control: None,
    };
    let (mut agent, task) = super::insert_agent_with_introduction(
        tx,
        new,
        &Actor::Agent(asker.clone()),
        intro_title,
        intro_description,
    )?;
    if request.can_edit_own_instructions.is_some() || request.use_all_connectors.is_some() {
        tx.execute(
            "UPDATE agents
             SET can_edit_own_instructions = ?2,
                 use_all_connectors = ?3
             WHERE id = ?1",
            params![
                agent.id.as_str(),
                request.can_edit_own_instructions,
                request.use_all_connectors,
            ],
        )?;
    }
    if let Some(team_id) = &request.team_id {
        let now = now_ms();
        let actor = Actor::Agent(asker.clone());
        super::teams::set_team(tx, &actor, &agent.id, Some(team_id), now)?;
        super::teams::settle(tx, now, std::slice::from_ref(&agent.id))?;
    }
    agent = super::teams::read_agent(tx, &agent.id)?;
    Ok((agent, task))
}

/// Why a hire's settings (`trust` or `team_id`) are invalid for `asker`, or `None` when allowed.
fn hire_setting_error(
    tx: &rusqlite::Transaction<'_>,
    asker: &AgentId,
    hire: &HireRequest,
) -> Result<Option<String>> {
    let asker_agent = super::teams::read_agent(tx, asker)?;
    if (hire.fallback_mode.is_some()
        || !hire.fallback_chain.is_empty()
        || hire.workspace_mode.is_some()
        || hire.paused.is_some())
        && let Err(error) = super::teams::require_full_control(tx, &asker_agent)
    {
        return match error {
            StoreError::Conflict(reason) => Ok(Some(reason)),
            other => Err(other),
        };
    }
    if hire.trust == Some(zerohead_core::AgentTrust::Trusted)
        && asker_agent.trust != zerohead_core::AgentTrust::Trusted
    {
        return Ok(Some(format!(
            "{} has low trust, so it cannot hire a trusted agent.",
            asker_agent.name
        )));
    }
    if let Some(team_id) = &hire.team_id {
        let reach = reach(tx, asker)?;
        if !reach.has_team(team_id) {
            return Ok(Some(format!(
                "{team_id} is not a team below you. {}",
                reach.team_words()
            )));
        }
    }
    // Every requested project must exist, and a scoped manager may only attach projects
    // attached to it (API level 50); one with no attachments may attach any.
    for project_id in &hire.project_ids {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [project_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Some(format!("Project {project_id} does not exist.")));
        }
    }
    if !asker_agent.project_ids.is_empty() {
        for project_id in &hire.project_ids {
            if !asker_agent.project_ids.contains(project_id) {
                return Ok(Some(
                    "You can only attach projects that are attached to you.".into(),
                ));
            }
        }
    }
    Ok(None)
}

/// Drops secret values from `env` and `headers` in `hire.adapter_config` while keeping their
/// key names (`{"set": true}`), so no plaintext secret outlives a pending hire decision.
pub(super) fn scrub_hire_secrets(hire: &HireRequest) -> HireRequest {
    let mut scrubbed = hire.clone();
    if let Some(serde_json::Value::Object(config)) = scrubbed.adapter_config.as_mut() {
        for key in ["env", "headers"] {
            if let Some(value) = config.get_mut(key) {
                let masked = match value.as_object() {
                    Some(rows) => rows
                        .keys()
                        .map(|name| (name.clone(), serde_json::json!({"set": true})))
                        .collect(),
                    None => serde_json::Map::new(),
                };
                *value = serde_json::Value::Object(masked);
            }
        }
    }
    scrubbed
}

impl CompanyDb {
    /// Inserts a pending approval. At most five may wait per agent. When `task_id` names this
    /// run's task and that task is open and not already blocked, the task becomes `blocked`.
    pub fn request_approval(&self, request: &ApprovalRequest) -> Result<Approval> {
        Ok(self.insert_approval(request, None, None)?.0)
    }

    /// Hires at once, when the company lets agents hire without the owner's approval, in one
    /// transaction: the setting is on, the asker may hire, and the agent is made active with its
    /// introduction task, whose wakeup starts its first run. `None` when the setting is off, and
    /// nothing is made: the hire is then asked of the owner.
    pub fn hire_at_once(
        &self,
        asker: &AgentId,
        hire: &HireRequest,
        intro_title: &str,
        intro_description: &str,
    ) -> Result<Option<(Agent, Task)>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !super::company_settings(&tx)?.agents_hire_without_approval {
            return Ok(None);
        }
        if let Some(refusal) = hirer_refusal(&tx, asker)? {
            return Err(StoreError::Conflict(refusal));
        }
        if let Some(invalid) = hire_setting_error(&tx, asker, hire)? {
            return Err(StoreError::Invalid(invalid));
        }
        // `paused: true` on the request starts the hire paused even under hire-without-approval
        // (`plan/49`, API level 51); without it the hire is made active.
        let paused = hire.paused.unwrap_or(false);
        let made = insert_hire(&tx, asker, hire, intro_title, intro_description, paused)?;
        super::tasks::insert_activity(
            &tx,
            &Actor::Agent(asker.clone()),
            "agent.hired",
            "agent",
            made.0.id.as_str(),
            serde_json::json!({"without_approval": true}),
            now_ms(),
        )?;
        tx.commit()?;
        Ok(Some(made))
    }

    /// Records an approval of kind `hire_agent` carrying the agent to hire, in one transaction
    /// that checks the asker may hire (`plan/21`; the owner removed the caps on 2026-12-10, since
    /// every hire waits for the owner). A refusal is a `Conflict` in plain words and records
    /// nothing. The engine records it with no task, so no task is blocked by it.
    pub fn request_hire(&self, request: &ApprovalRequest, hire: &HireRequest) -> Result<Approval> {
        Ok(self.insert_approval(request, None, Some(hire))?.0)
    }

    /// Deletes `target` at once when the company lets managers delete without the owner's
    /// approval, in one transaction (archive if live, then delete), with `asker` as the actor.
    /// `None` when the setting is off, changing nothing.
    pub fn delete_at_once(
        &self,
        asker: &AgentId,
        target: &AgentId,
        reason: &str,
    ) -> Result<Option<(Option<Archived>, Deleted)>> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !super::company_settings(&tx)?.agents_delete_without_approval {
            return Ok(None);
        }
        if target == asker {
            return Err(StoreError::Invalid("You cannot delete yourself.".into()));
        }
        let reach = reach(&tx, asker)?;
        let agent = super::read_agent_with_projects(&tx, target)?.filter(|a| reach.covers(a));
        let Some(agent) = agent else {
            return Err(StoreError::Invalid(format!(
                "{} is not below you. {}",
                name_or_id(&tx, target),
                reach.agent_words()
            )));
        };
        let deleted = archive_and_delete_in(
            &tx,
            &agent,
            &Actor::Agent(asker.clone()),
            reason,
            Some(reason),
            now,
        )?;
        tx.commit()?;
        Ok(Some(deleted))
    }

    /// Records an approval of kind `delete_agent` (`plan/23`) for `target`, in one transaction:
    /// the target is the asker's (below it, or archived with a kept manager the asker reaches),
    /// it is not the asker, it has no delete request waiting already, and the asker has fewer
    /// than `max_pending` waiting. A refusal says what the asker can reach and records nothing.
    pub fn request_delete(
        &self,
        request: &ApprovalRequest,
        target: &AgentId,
        max_pending: i64,
    ) -> Result<Approval> {
        Ok(self
            .insert_approval_with(request, None, None, Some((target, max_pending)))?
            .0)
    }

    /// Like [`CompanyDb::request_approval`], for an outside call. When this agent already has a
    /// pending approval for the same connector, tool and arguments, that one is returned
    /// (with `false`) and nothing is added, so asking twice neither fills the five places nor
    /// makes the owner decide twice.
    pub fn request_external_approval(
        &self,
        request: &ApprovalRequest,
        external: &ExternalRequest,
    ) -> Result<(Approval, bool)> {
        self.insert_approval(request, Some(external), None)
    }

    fn insert_approval(
        &self,
        request: &ApprovalRequest,
        external: Option<&ExternalRequest>,
        hire: Option<&HireRequest>,
    ) -> Result<(Approval, bool)> {
        self.insert_approval_with(request, external, hire, None)
    }

    fn insert_approval_with(
        &self,
        request: &ApprovalRequest,
        external: Option<&ExternalRequest>,
        hire: Option<&HireRequest>,
        delete: Option<(&AgentId, i64)>,
    ) -> Result<(Approval, bool)> {
        let now = now_ms();
        let id = ApprovalId::new();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(external) = external {
            let existing = tx
                .query_row(
                    "SELECT * FROM approvals
                     WHERE agent_id = ?1 AND external_connector_id = ?2 AND external_tool = ?3
                       AND external_digest = ?4 AND external IS NOT NULL
                       AND status = 'pending' AND used_at IS NULL",
                    params![
                        request.agent_id.as_str(),
                        external.connector_id,
                        external.tool,
                        external.arguments_digest,
                    ],
                    approval_from_row,
                )
                .optional()?;
            if let Some(existing) = existing {
                return Ok((existing, false));
            }
        }
        if let Some(hire) = hire {
            if let Some(refusal) = hirer_refusal(&tx, &request.agent_id)? {
                return Err(StoreError::Conflict(refusal));
            }
            if let Some(invalid) = hire_setting_error(&tx, &request.agent_id, hire)? {
                return Err(StoreError::Invalid(invalid));
            }
        }
        let mut delete_json = None;
        if let Some((target, max_pending)) = delete {
            if target == &request.agent_id {
                return Err(StoreError::Invalid(
                    "You cannot ask to delete yourself.".into(),
                ));
            }
            let reach = reach(&tx, &request.agent_id)?;
            let agent = super::read_agent_with_projects(&tx, target)?.filter(|a| reach.covers(a));
            let Some(agent) = agent else {
                return Err(StoreError::Invalid(format!(
                    "{} is not below you. {}",
                    name_or_id(&tx, target),
                    reach.agent_words()
                )));
            };
            let waiting: i64 = tx.query_row(
                "SELECT COUNT(*) FROM approvals
                 WHERE kind = ?1 AND status = 'pending'
                   AND json_extract(delete_agent, '$.agent_id') = ?2",
                params![DELETE_AGENT_KIND, target.as_str()],
                |row| row.get(0),
            )?;
            if waiting > 0 {
                return Err(StoreError::Conflict(format!(
                    "A request to delete {} already waits for the owner.",
                    agent.name
                )));
            }
            let mine: i64 = tx.query_row(
                "SELECT COUNT(*) FROM approvals
                 WHERE kind = ?1 AND agent_id = ?2 AND status = 'pending'",
                params![DELETE_AGENT_KIND, request.agent_id.as_str()],
                |row| row.get(0),
            )?;
            if mine >= max_pending {
                return Err(StoreError::Conflict(format!(
                    "You already have {mine} requests to delete an agent waiting for the owner. \
                     Wait for the owner to decide them."
                )));
            }
            delete_json = Some(
                serde_json::to_string(&DeleteRequest {
                    agent_id: agent.id,
                    name: agent.name,
                    title: agent.title,
                })
                .map_err(|error| StoreError::Conflict(error.to_string()))?,
            );
        }
        let pending: i64 = tx.query_row(
            "SELECT COUNT(*) FROM approvals WHERE agent_id = ?1 AND status = 'pending'",
            [request.agent_id.as_str()],
            |row| row.get(0),
        )?;
        if pending >= MAX_PENDING_APPROVALS {
            return Err(StoreError::Conflict(
                "this agent already has 5 approvals waiting; wait for the owner to decide one"
                    .into(),
            ));
        }
        let blocked_task = match &request.task_id {
            Some(task_id) => {
                let updated = tx.execute(
                    "UPDATE tasks SET status = 'blocked',
                         status_version = status_version + 1, updated_at = ?2
                     WHERE id = ?1 AND status NOT IN ('done', 'cancelled', 'blocked')",
                    params![task_id.as_str(), now],
                )?;
                updated == 1
            }
            None => false,
        };
        let external_json = external
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| StoreError::Conflict(error.to_string()))?;
        let hire_json = hire
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| StoreError::Conflict(error.to_string()))?;
        tx.execute(
            "INSERT INTO approvals (id, kind, title, details, agent_id, run_id, task_id,
                 blocked_task, status, created_at, updated_at, external, external_connector_id,
                 external_tool, external_digest, hire, delete_agent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15)",
            params![
                id.as_str(),
                request.kind,
                request.title,
                request.details,
                request.agent_id.as_str(),
                request.run_id.as_str(),
                request.task_id.as_ref().map(TaskId::as_str),
                i64::from(blocked_task),
                now,
                external_json,
                external.map(|external| external.connector_id.as_str()),
                external.map(|external| external.tool.as_str()),
                external.map(|external| external.arguments_digest.as_str()),
                hire_json,
                delete_json,
            ],
        )?;
        let (entity_type, entity_id) = match &request.task_id {
            Some(task_id) => ("task", task_id.as_str()),
            None => ("agent", request.agent_id.as_str()),
        };
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, ?7, ?3, ?4, ?5, ?6)",
            params![
                ActivityId::new().as_str(),
                request.actor,
                entity_type,
                entity_id,
                serde_json::json!({
                    "run_id": request.run_id,
                    "ok": true,
                    "approval_id": id,
                })
                .to_string(),
                now,
                if hire.is_some() {
                    "tool.hire_agent"
                } else if delete.is_some() {
                    "tool.delete_agent"
                } else {
                    "tool.approval_request"
                },
            ],
        )?;
        let approval = tx.query_row(
            "SELECT * FROM approvals WHERE id = ?1",
            [id.as_str()],
            approval_from_row,
        )?;
        super::inbox::record_approval_inbox(&tx, &approval, now)?;
        tx.commit()?;
        Ok((approval, true))
    }

    /// The oldest approved, unused, unexpired approval of this agent for this connector, tool
    /// and arguments (by digest), with the call it was given for. Nothing else matches: a
    /// pending, rejected, used or expired approval authorises nothing.
    pub fn usable_external_approval(
        &self,
        agent_id: &AgentId,
        connector_id: &str,
        tool: &str,
        digest: &str,
    ) -> Result<Option<(ApprovalId, ExternalRequest)>> {
        let found = self
            .conn()
            .query_row(
                "SELECT id, external FROM approvals
                 WHERE agent_id = ?1 AND external_connector_id = ?2 AND external_tool = ?3
                   AND external_digest = ?4 AND external IS NOT NULL
                   AND status = 'approved' AND used_at IS NULL AND decided_at > ?5
                 ORDER BY decided_at, id LIMIT 1",
                params![
                    agent_id.as_str(),
                    connector_id,
                    tool,
                    digest,
                    now_ms() - EXTERNAL_APPROVAL_TTL_MS,
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        found
            .map(|(id, external)| {
                let external = serde_json::from_str(&external).map_err(|error| {
                    StoreError::Conflict(format!("approval {id} holds an unreadable call: {error}"))
                })?;
                Ok((ApprovalId::from(id), external))
            })
            .transpose()
    }

    /// The outside call this approval was raised for, as stored, whatever the approval's state.
    /// `None` when it is not an approval of an outside call.
    pub fn external_request(&self, id: &ApprovalId) -> Result<Option<ExternalRequest>> {
        let text: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT external FROM approvals WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(Some(text)) = text else {
            return Ok(None);
        };
        serde_json::from_str(&text).map(Some).map_err(|error| {
            StoreError::Conflict(format!("approval {id} holds an unreadable call: {error}"))
        })
    }

    /// Spends an approval, in one statement that succeeds for one caller only: it must be
    /// approved, not yet used, not expired, an outside call's, and the given agent's: the one step that spends an approval also proves whose it is. `true` when this caller
    /// spent it. Never "read, then write": two calls arriving together would both read
    /// "unused".
    pub fn claim_external_approval(&self, id: &ApprovalId, agent_id: &AgentId) -> Result<bool> {
        let now = now_ms();
        let changed = self.conn().execute(
            "UPDATE approvals SET used_at = ?2, updated_at = ?2
             WHERE id = ?1 AND status = 'approved' AND used_at IS NULL
               AND external IS NOT NULL AND decided_at > ?3 AND agent_id = ?4",
            params![
                id.as_str(),
                now,
                now - EXTERNAL_APPROVAL_TTL_MS,
                agent_id.as_str()
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn get_approval(&self, id: &ApprovalId) -> Result<Approval> {
        self.conn()
            .query_row(
                "SELECT * FROM approvals WHERE id = ?1",
                [id.as_str()],
                approval_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("approval {id}")))
    }

    /// Newest first. `status` limits the list; `limit` caps it.
    pub fn list_approvals(
        &self,
        status: Option<ApprovalStatus>,
        limit: u32,
    ) -> Result<Vec<Approval>> {
        let status = status.map(|status| enum_str(&status).to_owned());
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM approvals
             WHERE (?1 IS NULL OR status = ?1)
             ORDER BY id DESC
             LIMIT ?2",
        )?;
        let approvals = statement.query_map(params![status, limit], approval_from_row)?;
        Ok(approvals.collect::<rusqlite::Result<_>>()?)
    }

    /// Records the owner's decision, wakes the agent, and returns the task to `todo` when this
    /// request was what blocked it. A pending wakeup for the same agent and task is left as it is.
    ///
    /// An approval of kind `hire_agent` needs `hire`. Approving it checks again, in the same
    /// transaction, that the asker may hire, that the new agent's tool may run agents and that
    /// the company is under its cap; when one fails it is answered as rejected with the words
    /// why, and nothing is made. Otherwise the agent is made paused, reporting to the asker,
    /// with its introduction waiting, and returned. Either way the asker is woken once.
    pub fn decide_approval(
        &self,
        id: &ApprovalId,
        decision: ApprovalDecision,
        reason: Option<&str>,
        decided_by: &str,
        hire: Option<&HireDecision<'_>>,
    ) -> Result<Decided> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                "SELECT * FROM approvals WHERE id = ?1",
                [id.as_str()],
                approval_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("approval {id}")))?;
        if current.status != ApprovalStatus::Pending {
            return Err(StoreError::Conflict(format!(
                "approval {id} is already {}",
                enum_str(&current.status)
            )));
        }
        let mut status = decision.status();
        let mut reason = reason.map(str::to_owned);
        let mut hired = None;
        let mut hire_json = None;
        if let (Some(request), ApprovalStatus::Approved) = (&current.hire, status) {
            let Some(rules) = hire else {
                return Err(StoreError::Conflict(
                    "a hire is decided with its checks".into(),
                ));
            };
            let refusal = match hirer_refusal(&tx, &current.agent_id)? {
                Some(refusal) => Some(refusal),
                None => match &rules.harness_block {
                    Some(block) => Some(block.clone()),
                    None => hire_setting_error(&tx, &current.agent_id, request)?,
                },
            };
            match refusal {
                Some(words) => {
                    status = ApprovalStatus::Rejected;
                    // The owner's own reason is kept after the refusal, so the asker, woken
                    // by this decision, is shown both.
                    reason = Some(match reason.as_deref().map(str::trim) {
                        Some(own) if !own.is_empty() => {
                            format!("Not hired: {words} The owner's reason: {own}")
                        }
                        _ => format!("Not hired: {words}"),
                    });
                }
                None => {
                    let (agent, task) = insert_hire(
                        &tx,
                        &current.agent_id,
                        request,
                        rules.intro_title,
                        rules.intro_description,
                        true,
                    )?;
                    let mut stored = scrub_hire_secrets(request);
                    stored.agent_id = Some(agent.id.clone());
                    hire_json = Some(
                        serde_json::to_string(&stored)
                            .map_err(|error| StoreError::Conflict(error.to_string()))?,
                    );
                    hired = Some((agent, task));
                }
            }
        }
        if let Some(request) = &current.hire
            && hire_json.is_none()
        {
            let stored = scrub_hire_secrets(request);
            hire_json = Some(
                serde_json::to_string(&stored)
                    .map_err(|error| StoreError::Conflict(error.to_string()))?,
            );
        }
        // A delete approved is checked again here (`plan/23` §3): the agent still exists, and
        // the asker is live and still above it. A failed check is answered as rejected; the
        // asker is still woken once. A live agent is archived first, in this transaction. An
        // agent that is working refuses the whole decision, which stays pending.
        let mut deleted = None;
        if let (Some(request), ApprovalStatus::Approved) = (&current.delete, status) {
            match delete_refusal(&tx, &current.agent_id, &request.agent_id)? {
                Some(words) => {
                    status = ApprovalStatus::Rejected;
                    reason = Some(match reason.as_deref().map(str::trim) {
                        Some(own) if !own.is_empty() => {
                            format!("Not deleted: {words} The owner's reason: {own}")
                        }
                        _ => format!("Not deleted: {words}"),
                    });
                }
                None => {
                    let target = super::read_agent_with_projects(&tx, &request.agent_id)?.unwrap();
                    let why = format!(
                        "Deleted on {}'s request.",
                        name_or_id(&tx, &current.agent_id)
                    );
                    // A working agent cannot be archived. Said as `invalid`, not `conflict`,
                    // which the apps read as "already decided": the request still waits.
                    let result = archive_and_delete_in(&tx, &target, &Actor::User, &why, None, now)
                        .map_err(|error| match error {
                            StoreError::Conflict(words) => StoreError::Invalid(format!(
                                "{} Then approve again.",
                                words.replace(", then archive it.", ".")
                            )),
                            other => other,
                        })?;
                    deleted = Some(result);
                }
            }
        }
        tx.execute(
            "UPDATE approvals SET status = ?2, decided_by = ?3, decided_at = ?4, reason = ?5,
                 updated_at = ?4, hire = COALESCE(?6, hire)
             WHERE id = ?1 AND status = 'pending'",
            params![
                id.as_str(),
                enum_str(&status),
                decided_by,
                now,
                reason,
                hire_json,
            ],
        )?;
        if current.blocked_task
            && let Some(task_id) = &current.task_id
        {
            tx.execute(
                "UPDATE tasks SET status = 'todo',
                     status_version = status_version + 1, updated_at = ?2
                 WHERE id = ?1 AND status = 'blocked'",
                params![task_id.as_str(), now],
            )?;
        }
        super::tasks::insert_wakeup(
            &tx,
            &current.agent_id,
            current.task_id.as_ref(),
            WakeReason::Approval,
            now,
        )?;
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, 'approval.decided', 'approval', ?3, ?4, ?5)",
            params![
                ActivityId::new().as_str(),
                decided_by,
                id.as_str(),
                serde_json::json!({
                    "decision": status,
                    "reason": reason,
                    "agent_id": current.agent_id,
                    "task_id": current.task_id,
                    "hired_agent_id": hired.as_ref().map(|(agent, _)| agent.id.clone()),
                    "deleted_agent_id": deleted.as_ref().map(|(_, gone)| gone.agent.id.clone()),
                })
                .to_string(),
                now,
            ],
        )?;
        super::inbox::close_approval_inbox(&tx, id, now)?;
        tx.commit()?;
        drop(conn);
        Ok(Decided {
            approval: self.get_approval(id)?,
            hired,
            deleted,
        })
    }

    /// Decided approvals for this agent and task that no run has been shown yet.
    pub fn approval_notes(
        &self,
        agent_id: &AgentId,
        task_id: Option<&TaskId>,
    ) -> Result<Vec<Approval>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM approvals
             WHERE agent_id = ?1
               AND status IN ('approved', 'rejected')
               AND included_in_run_id IS NULL
               AND ((?2 IS NULL AND task_id IS NULL) OR task_id = ?2)
             ORDER BY id",
        )?;
        let notes = statement.query_map(
            params![agent_id.as_str(), task_id.map(TaskId::as_str)],
            approval_from_row,
        )?;
        Ok(notes.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks decisions as shown to `run_id`, all or none, so the next run does not repeat them.
    pub fn mark_approvals_included(&self, approvals: &[Approval], run_id: &RunId) -> Result<()> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for approval in approvals {
            let updated = tx.execute(
                "UPDATE approvals SET included_in_run_id = ?2, updated_at = ?3
                 WHERE id = ?1 AND included_in_run_id IS NULL",
                params![approval.id.as_str(), run_id.as_str(), now],
            )?;
            if updated != 1 {
                return Err(StoreError::Conflict(format!(
                    "approval {} was already included in a run",
                    approval.id
                )));
            }
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn approval_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
    let status: String = row.get("status")?;
    let status: ApprovalStatus = parse_enum(&status).ok_or_else(|| bad_value("status", &status))?;
    let decided_at: Option<i64> = row.get("decided_at")?;
    let external = match row.get::<_, Option<String>>("external")? {
        Some(text) => {
            let request: ExternalRequest =
                serde_json::from_str(&text).map_err(|_| bad_value("external", "not JSON"))?;
            Some(ExternalAction {
                connector_id: request.connector_id.into(),
                connector_name: request.connector_name,
                tool: request.tool,
                exposed_name: request.exposed_name,
                arguments_summary: request.arguments_summary,
                arguments_digest: request.arguments_digest,
                used_at: row.get("used_at")?,
                expires_at: (status == ApprovalStatus::Approved)
                    .then(|| decided_at.map(|at| at + EXTERNAL_APPROVAL_TTL_MS))
                    .flatten(),
            })
        }
        None => None,
    };
    Ok(Approval {
        id: row.get::<_, String>("id")?.into(),
        kind: row.get("kind")?,
        title: row.get("title")?,
        details: row.get("details")?,
        agent_id: row.get::<_, String>("agent_id")?.into(),
        run_id: row.get::<_, String>("run_id")?.into(),
        task_id: get_opt_id(row, "task_id")?,
        blocked_task: row.get::<_, i64>("blocked_task")? != 0,
        status,
        decided_by: row.get("decided_by")?,
        decided_at,
        reason: row.get("reason")?,
        external,
        hire: match row.get::<_, Option<String>>("hire")? {
            Some(text) => {
                Some(serde_json::from_str(&text).map_err(|_| bad_value("hire", "not JSON"))?)
            }
            None => None,
        },
        delete: match row.get::<_, Option<String>>("delete_agent")? {
            Some(text) => Some(
                serde_json::from_str(&text).map_err(|_| bad_value("delete_agent", "not JSON"))?,
            ),
            None => None,
        },
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company::RunFinish;
    use crate::company::tests::{company_db, new_agent};
    use zerohead_core::{AdapterKind, HIRE_AGENT_KIND, RunStatus, WakeReason};

    fn raw_hire_column(db: &CompanyDb, id: &ApprovalId) -> String {
        db.conn()
            .query_row(
                "SELECT hire FROM approvals WHERE id = ?1",
                [id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    }

    fn hire_request(secret: &str) -> HireRequest {
        HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::ClaudeCode,
            model: Some("opus".into()),
            adapter_config: Some(serde_json::json!({
                "model": "opus",
                "env": { "API_KEY": secret },
                "headers": { "Authorization": format!("Bearer {secret}") },
            })),
            heartbeat_interval_s: None,
            trust: None,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            team_name: None,
            project_ids: Vec::new(),
            default_project_id: None,
            instructions: "Test everything.".into(),
            reason: "Need tests.".into(),
            agent_id: None,
            fallback_mode: None,
            fallback_chain: Vec::new(),
            workspace_mode: None,
            paused: None,
        }
    }

    fn ask_hire(db: &CompanyDb, asker: &AgentId, run: &RunId, secret: &str) -> Approval {
        let req = ApprovalRequest {
            kind: HIRE_AGENT_KIND.into(),
            title: "Hire Bo".into(),
            details: "Name: Bo".into(),
            agent_id: asker.clone(),
            run_id: run.clone(),
            task_id: None,
            actor: Actor::Agent(asker.clone()).to_string(),
        };
        db.request_hire(&req, &hire_request(secret)).unwrap()
    }

    #[test]
    fn losing_full_control_blocks_gated_pending_and_automatic_hires() {
        let (_dir, db) = company_db();
        let mut ada = new_agent("Ada", None);
        ada.full_subagent_control = Some(true);
        let ada = db.create_agent(ada).unwrap();
        db.add_wakeup(&ada.id, None, WakeReason::Manual).unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        let request = ApprovalRequest {
            kind: HIRE_AGENT_KIND.into(),
            title: "Hire Bo".into(),
            details: "Name: Bo".into(),
            agent_id: ada.id.clone(),
            run_id: run.id,
            task_id: None,
            actor: Actor::Agent(ada.id.clone()).to_string(),
        };
        let mut hire = hire_request("");
        hire.adapter_config = Some(serde_json::json!({"model": "opus"}));
        hire.paused = Some(true);
        let pending = db.request_hire(&request, &hire).unwrap();

        db.conn()
            .execute(
                "UPDATE agents SET full_subagent_control = 0 WHERE id = ?1",
                [ada.id.as_str()],
            )
            .unwrap();
        let result = db
            .decide_approval(
                &pending.id,
                ApprovalDecision::Approved,
                None,
                "user",
                Some(&HireDecision {
                    harness_block: None,
                    intro_title: "Intro",
                    intro_description: "Welcome",
                }),
            )
            .unwrap();
        assert_eq!(result.approval.status, ApprovalStatus::Rejected);
        assert!(
            result
                .approval
                .reason
                .unwrap()
                .contains("Full sub-agent control is turned off")
        );
        assert!(result.hired.is_none());

        db.update_company_settings(None, Some(true), None, None, None, None, None)
            .unwrap();
        let error = db
            .hire_at_once(&ada.id, &hire, "Intro", "Welcome")
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Full sub-agent control is turned off")
        );
        assert_eq!(db.list_agents().unwrap().len(), 1);

        hire.paused = None;
        assert!(
            db.hire_at_once(&ada.id, &hire, "Intro", "Welcome")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn hire_secrets_are_dropped_from_approvals_after_reject_approve_and_archive_retire() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        db.add_wakeup(&ada.id, None, WakeReason::Manual).unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.finish_run(
            &run.id,
            RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: None,
            },
        )
        .unwrap();

        // 1. Reject: secret value gone from approvals.hire, name kept as {"set": true}.
        let secret_reject = ["made", "up", "reject", "secret", "111"].join("-");
        let ap_reject = ask_hire(&db, &ada.id, &run.id, &secret_reject);
        assert!(raw_hire_column(&db, &ap_reject.id).contains(&secret_reject));
        db.decide_approval(
            &ap_reject.id,
            ApprovalDecision::Rejected,
            Some("No thanks"),
            "user",
            None,
        )
        .unwrap();
        let raw_after_reject = raw_hire_column(&db, &ap_reject.id);
        assert!(
            !raw_after_reject.contains(&secret_reject),
            "rejected approval kept secret in db: {raw_after_reject}"
        );
        let parsed: HireRequest = serde_json::from_str(&raw_after_reject).unwrap();
        let cfg = parsed.adapter_config.unwrap();
        assert_eq!(cfg["env"]["API_KEY"], serde_json::json!({"set": true}));
        assert_eq!(
            cfg["headers"]["Authorization"],
            serde_json::json!({"set": true})
        );

        // 2. Approve: hired agent gets the secret, and approvals.hire drops the secret value.
        let secret_approve = ["made", "up", "approve", "secret", "222"].join("-");
        let ap_approve = ask_hire(&db, &ada.id, &run.id, &secret_approve);
        let decided = db
            .decide_approval(
                &ap_approve.id,
                ApprovalDecision::Approved,
                None,
                "user",
                Some(&HireDecision {
                    harness_block: None,
                    intro_title: "Intro",
                    intro_description: "Welcome",
                }),
            )
            .unwrap();
        let (hired_agent, _) = decided.hired.unwrap();
        assert_eq!(hired_agent.adapter_config["env"]["API_KEY"], secret_approve);
        let raw_after_approve = raw_hire_column(&db, &ap_approve.id);
        assert!(
            !raw_after_approve.contains(&secret_approve),
            "approved approval kept secret in db: {raw_after_approve}"
        );
        let parsed: HireRequest = serde_json::from_str(&raw_after_approve).unwrap();
        assert_eq!(parsed.agent_id, Some(hired_agent.id));
        assert_eq!(
            parsed.adapter_config.unwrap()["env"]["API_KEY"],
            serde_json::json!({"set": true})
        );

        // 3. Approve refused on re-check (becomes Rejected): secret value gone.
        let secret_recheck = ["made", "up", "recheck", "secret", "333"].join("-");
        let ap_recheck = ask_hire(&db, &ada.id, &run.id, &secret_recheck);
        let decided = db
            .decide_approval(
                &ap_recheck.id,
                ApprovalDecision::Approved,
                None,
                "user",
                Some(&HireDecision {
                    harness_block: Some("disconnected".into()),
                    intro_title: "Intro",
                    intro_description: "Welcome",
                }),
            )
            .unwrap();
        assert_eq!(decided.approval.status, ApprovalStatus::Rejected);
        let raw_after_recheck = raw_hire_column(&db, &ap_recheck.id);
        assert!(
            !raw_after_recheck.contains(&secret_recheck),
            "recheck-rejected approval kept secret in db: {raw_after_recheck}"
        );

        // 4. Archive-retire: archiving the asking agent retires its pending hire and drops secret.
        let secret_archive = ["made", "up", "archive", "secret", "444"].join("-");
        let ap_archive = ask_hire(&db, &ada.id, &run.id, &secret_archive);
        db.archive_agent(&ada.id).unwrap();
        let raw_after_archive = raw_hire_column(&db, &ap_archive.id);
        assert!(
            !raw_after_archive.contains(&secret_archive),
            "archive-retired approval kept secret in db: {raw_after_archive}"
        );
        let parsed: HireRequest = serde_json::from_str(&raw_after_archive).unwrap();
        assert_eq!(
            parsed.adapter_config.unwrap()["env"]["API_KEY"],
            serde_json::json!({"set": true})
        );
    }
}
