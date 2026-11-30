//! Approval requests. The pending cap and the task block commit together.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use zerohead_core::{
    ActivityId, AgentId, Approval, ApprovalDecision, ApprovalId, ApprovalStatus,
    EXTERNAL_APPROVAL_TTL_MS, ExternalAction, MAX_PENDING_APPROVALS, RunId, TaskId, WakeReason,
    WakeupId, enum_str, now_ms, parse_enum,
};

use super::CompanyDb;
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

impl CompanyDb {
    /// Inserts a pending approval. At most five may wait per agent. When `task_id` names this
    /// run's task and that task is open and not already blocked, the task becomes `blocked`.
    pub fn request_approval(&self, request: &ApprovalRequest) -> Result<Approval> {
        Ok(self.insert_approval(request, None)?.0)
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
        self.insert_approval(request, Some(external))
    }

    fn insert_approval(
        &self,
        request: &ApprovalRequest,
        external: Option<&ExternalRequest>,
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
        tx.execute(
            "INSERT INTO approvals (id, kind, title, details, agent_id, run_id, task_id,
                 blocked_task, status, created_at, updated_at, external, external_connector_id,
                 external_tool, external_digest)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9, ?10, ?11, ?12, ?13)",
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
            ],
        )?;
        let (entity_type, entity_id) = match &request.task_id {
            Some(task_id) => ("task", task_id.as_str()),
            None => ("agent", request.agent_id.as_str()),
        };
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, 'tool.approval_request', ?3, ?4, ?5, ?6)",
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
            ],
        )?;
        tx.commit()?;
        drop(conn);
        Ok((self.get_approval(&id)?, true))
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
    pub fn decide_approval(
        &self,
        id: &ApprovalId,
        decision: ApprovalDecision,
        reason: Option<&str>,
        decided_by: &str,
    ) -> Result<Approval> {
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
        tx.execute(
            "UPDATE approvals SET status = ?2, decided_by = ?3, decided_at = ?4, reason = ?5,
                 updated_at = ?4
             WHERE id = ?1 AND status = 'pending'",
            params![
                id.as_str(),
                enum_str(&decision.status()),
                decided_by,
                now,
                reason,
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
        tx.execute(
            "INSERT INTO wakeups (id, agent_id, task_id, reason, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5) ON CONFLICT DO NOTHING",
            params![
                WakeupId::new().as_str(),
                current.agent_id.as_str(),
                current.task_id.as_ref().map(TaskId::as_str),
                enum_str(&WakeReason::Approval),
                now,
            ],
        )?;
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, 'approval.decided', 'approval', ?3, ?4, ?5)",
            params![
                ActivityId::new().as_str(),
                decided_by,
                id.as_str(),
                serde_json::json!({
                    "decision": decision,
                    "reason": reason,
                    "agent_id": current.agent_id,
                    "task_id": current.task_id,
                })
                .to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_approval(id)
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

fn approval_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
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
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}
