//! Connectors, their grants and the record of every call. A credential is kept sealed, as the
//! text `zerohead-connectors` produced; this crate never opens it and never returns it in a
//! [`Connector`], only in a [`StoredConnector`] that nothing sends to a client.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};
use zerohead_core::{
    Activity, ActivityId, Actor, AgentId, ComposioAccountStatus, Connector, ConnectorApproval,
    ConnectorAuth, ConnectorCall, ConnectorCallId, ConnectorCallStatus, ConnectorComposio,
    ConnectorGrant, ConnectorGrantScope, ConnectorId, ConnectorKind, RunId, enum_str, now_ms,
};

use super::CompanyDb;
use crate::db::{bad_value, get_enum, get_id, get_opt_id};
use crate::{Result, StoreError};

/// A connector and its sealed credential. Only the server's own code uses this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredConnector {
    pub connector: Connector,
    pub sealed: Option<String>,
    pub composio_auth_config_id: Option<String>,
}

/// What `create_composio_connector` needs.
#[derive(Debug, Clone)]
pub struct NewComposioConnector {
    pub id: ConnectorId,
    pub slug: String,
    pub name: String,
    pub toolkit: String,
    pub version: String,
    pub account_id: Option<String>,
    pub account_status: ComposioAccountStatus,
    pub auth_config_id: Option<String>,
    pub user_id: Option<String>,
    pub imported: bool,
    pub approval: ConnectorApproval,
}

/// Composio-specific fields updated when signing in, expiring, disconnecting, or updating version.
#[derive(Debug, Clone, Default)]
pub struct ComposioConnectorPatch {
    pub version: Option<String>,
    pub account_id: Option<Option<String>>,
    pub account_status: Option<ComposioAccountStatus>,
    pub auth_config_id: Option<Option<String>>,
    pub user_id: Option<Option<String>>,
    pub imported: Option<bool>,
    pub retire_approvals: bool,
}

/// What `create_connector` needs. The ID is made first because the credential is sealed under
/// it.
#[derive(Debug, Clone)]
pub struct NewConnector {
    pub id: ConnectorId,
    pub slug: String,
    pub name: String,
    pub url: String,
    pub auth: ConnectorAuth,
    pub headers: BTreeMap<String, String>,
    pub enabled: bool,
    pub approval: ConnectorApproval,
    pub preset: Option<String>,
    pub sealed: Option<String>,
}

/// What to change. `None` leaves a field alone. `sealed: Some(None)` removes the credential.
#[derive(Debug, Clone, Default)]
pub struct ConnectorPatch {
    pub name: Option<String>,
    pub url: Option<String>,
    pub auth: Option<ConnectorAuth>,
    pub headers: Option<BTreeMap<String, String>>,
    pub enabled: Option<bool>,
    pub approval: Option<ConnectorApproval>,
    pub disabled_tools: Option<BTreeSet<String>>,
    pub sealed: Option<Option<String>>,
    /// The address, the credential or the authentication changes: an approval given for one
    /// server must not run against another, so every unused approval of this connector is
    /// spent in the same transaction.
    pub retire_approvals: bool,
}

/// What `record_connector_call` stores.
#[derive(Debug, Clone)]
pub struct NewConnectorCall {
    pub run_id: Option<RunId>,
    pub agent_id: AgentId,
    pub exposed_name: String,
    pub connector_id: Option<ConnectorId>,
    pub tool: Option<String>,
    pub started_at: i64,
    pub duration_ms: i64,
    pub status: ConnectorCallStatus,
    pub detail: Option<String>,
    pub approved: bool,
    pub approval_id: Option<zerohead_core::ApprovalId>,
    pub arguments_digest: String,
    pub arguments_summary: String,
    pub result_summary: Option<String>,
    pub result_bytes: Option<i64>,
}

fn json_error(error: serde_json::Error) -> StoreError {
    StoreError::Conflict(format!("could not store a connector setting: {error}"))
}

impl CompanyDb {
    pub fn create_connector(&self, new: NewConnector) -> Result<Connector> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM connectors WHERE slug = ?1)",
            [&new.slug],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::Conflict(format!(
                "another connector already uses the short name `{}`",
                new.slug
            )));
        }
        tx.execute(
            "INSERT INTO connectors (id, slug, name, url, auth, credential_sealed, headers,
                 enabled, approval, preset, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                new.id.as_str(),
                new.slug,
                new.name,
                new.url,
                serde_json::to_string(&new.auth).map_err(json_error)?,
                new.sealed,
                serde_json::to_string(&new.headers).map_err(json_error)?,
                i64::from(new.enabled),
                serde_json::to_string(&new.approval).map_err(json_error)?,
                new.preset,
                now,
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_connector(&new.id)
    }

    pub fn create_composio_connector(&self, new: NewComposioConnector) -> Result<Connector> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(account_id) = new.account_id.as_deref() {
            let account_taken: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM connectors WHERE kind = 'composio' AND composio_account_id = ?1)",
                [account_id],
                |row| row.get(0),
            )?;
            if account_taken {
                return Err(StoreError::Conflict(format!(
                    "this company already has a connector for Composio account `{account_id}`",
                )));
            }
        }
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM connectors WHERE slug = ?1)",
            [&new.slug],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StoreError::Conflict(format!(
                "another connector already uses the short name `{}`",
                new.slug
            )));
        }
        tx.execute(
            "INSERT INTO connectors (
                 id, kind, slug, name, url, auth, credential_sealed, headers, enabled, approval,
                 preset, composio_toolkit, composio_version, composio_account_id,
                 composio_account_status, composio_auth_config_id, composio_user_id,
                 composio_imported, created_at, updated_at
             )
             VALUES (?1, 'composio', ?2, ?3, '', ?4, NULL, '{}', 1, ?5, NULL, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                new.id.as_str(),
                new.slug,
                new.name,
                serde_json::to_string(&ConnectorAuth::None).map_err(json_error)?,
                serde_json::to_string(&new.approval).map_err(json_error)?,
                new.toolkit,
                new.version,
                new.account_id,
                enum_str(&new.account_status),
                new.auth_config_id,
                new.user_id,
                i64::from(new.imported),
                now,
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_connector(&new.id)
    }

    /// Finds zerohead's own (non-imported) Composio connector for a toolkit, if any.
    pub fn find_composio_connector_by_toolkit(
        &self,
        toolkit: &str,
    ) -> Result<Option<StoredConnector>> {
        self.conn()
            .query_row(
                "SELECT * FROM connectors
                 WHERE kind = 'composio' AND composio_toolkit = ?1 AND composio_imported = 0
                 ORDER BY id LIMIT 1",
                [toolkit],
                stored_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    /// True if this company already stores a Composio connector for `account_id`.
    pub fn has_composio_account(&self, account_id: &str) -> Result<bool> {
        self.conn()
            .query_row(
                "SELECT EXISTS (
                     SELECT 1 FROM connectors WHERE kind = 'composio' AND composio_account_id = ?1
                 )",
                [account_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub fn update_composio_connector(
        &self,
        id: &ConnectorId,
        patch: ComposioConnectorPatch,
    ) -> Result<Connector> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored = tx
            .query_row(
                "SELECT * FROM connectors WHERE id = ?1 AND kind = 'composio'",
                [id.as_str()],
                stored_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("composio connector {id}")))?;
        let Some(mut comp) = stored.connector.composio.clone() else {
            return Err(StoreError::NotFound(format!("composio connector {id}")));
        };
        let mut auth_config_id = stored.composio_auth_config_id;
        if let Some(version) = patch.version {
            comp.version = version;
        }
        if let Some(account_id) = patch.account_id {
            comp.account_id = account_id;
        }
        if let Some(status) = patch.account_status {
            comp.account_status = status;
        }
        if let Some(ac) = patch.auth_config_id {
            auth_config_id = ac;
        }
        if let Some(user_id) = patch.user_id {
            comp.user_id = user_id;
        }
        if let Some(imported) = patch.imported {
            comp.imported = imported;
        }
        tx.execute(
            "UPDATE connectors
             SET composio_version = ?2,
                 composio_account_id = ?3,
                 composio_account_status = ?4,
                 composio_auth_config_id = ?5,
                 composio_user_id = ?6,
                 composio_imported = ?7,
                 updated_at = ?8
             WHERE id = ?1",
            params![
                id.as_str(),
                comp.version,
                comp.account_id,
                enum_str(&comp.account_status),
                auth_config_id,
                comp.user_id,
                i64::from(comp.imported),
                now,
            ],
        )?;
        if patch.retire_approvals {
            retire_approvals(&tx, id, now)?;
        }
        match comp.account_status {
            zerohead_core::ComposioAccountStatus::Expired => {
                super::inbox::record_expired_account_inbox(&tx, id, &stored.connector.name, now)?;
            }
            zerohead_core::ComposioAccountStatus::Active => {
                super::inbox::close_expired_account_inbox(&tx, id, now)?;
            }
            _ => {}
        }
        tx.commit()?;
        drop(conn);
        self.get_connector(id)
    }

    /// Increments the company's Composio tool execution count for `month` (`YYYY-MM`, UTC).
    pub fn increment_composio_usage(&self, month: &str) -> Result<i64> {
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO composio_usage (month, call_count, updated_at)
             VALUES (?1, 1, ?2)
             ON CONFLICT (month) DO UPDATE SET
                 call_count = call_count + 1,
                 updated_at = excluded.updated_at",
            params![month, now],
        )?;
        let count: i64 = conn.query_row(
            "SELECT call_count FROM composio_usage WHERE month = ?1",
            [month],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// Reads the company's Composio tool execution count for `month` (`YYYY-MM`, UTC).
    pub fn get_composio_usage(&self, month: &str) -> Result<i64> {
        let count: Option<i64> = self
            .conn()
            .query_row(
                "SELECT call_count FROM composio_usage WHERE month = ?1",
                [month],
                |row| row.get(0),
            )
            .optional()?;
        Ok(count.unwrap_or(0))
    }

    pub fn get_connector(&self, id: &ConnectorId) -> Result<Connector> {
        Ok(self.get_stored_connector(id)?.connector)
    }

    pub fn get_stored_connector(&self, id: &ConnectorId) -> Result<StoredConnector> {
        self.conn()
            .query_row(
                "SELECT * FROM connectors WHERE id = ?1",
                [id.as_str()],
                stored_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("connector {id}")))
    }

    /// Oldest first.
    pub fn list_connectors(&self) -> Result<Vec<Connector>> {
        Ok(self
            .list_stored_connectors()?
            .into_iter()
            .map(|stored| stored.connector)
            .collect())
    }

    pub fn list_stored_connectors(&self) -> Result<Vec<StoredConnector>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM connectors ORDER BY id")?;
        let rows = statement.query_map([], stored_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn update_connector(&self, id: &ConnectorId, patch: ConnectorPatch) -> Result<Connector> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut stored = tx
            .query_row(
                "SELECT * FROM connectors WHERE id = ?1",
                [id.as_str()],
                stored_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("connector {id}")))?;
        let connector = &mut stored.connector;
        if let Some(name) = patch.name {
            connector.name = name;
        }
        if let Some(url) = patch.url {
            connector.url = url;
        }
        if let Some(auth) = patch.auth {
            connector.auth = auth;
        }
        if let Some(headers) = patch.headers {
            connector.headers = headers;
        }
        if let Some(enabled) = patch.enabled {
            connector.enabled = enabled;
        }
        if let Some(approval) = patch.approval {
            connector.approval = approval;
        }
        if let Some(disabled_tools) = patch.disabled_tools {
            connector.disabled_tools = disabled_tools;
        }
        if let Some(sealed) = patch.sealed {
            stored.sealed = sealed;
        }
        let connector = &stored.connector;
        tx.execute(
            "UPDATE connectors SET name = ?2, url = ?3, auth = ?4, credential_sealed = ?5,
                 headers = ?6, enabled = ?7, approval = ?8, disabled_tools_json = ?9, updated_at = ?10
             WHERE id = ?1",
            params![
                id.as_str(),
                connector.name,
                connector.url,
                serde_json::to_string(&connector.auth).map_err(json_error)?,
                stored.sealed,
                serde_json::to_string(&connector.headers).map_err(json_error)?,
                i64::from(connector.enabled),
                serde_json::to_string(&connector.approval).map_err(json_error)?,
                serde_json::to_string(&connector.disabled_tools).map_err(json_error)?,
                now,
            ],
        )?;
        if patch.retire_approvals {
            retire_approvals(&tx, id, now)?;
        }
        tx.commit()?;
        drop(conn);
        self.get_connector(id)
    }

    /// Removes the connector with its credential and its grants, and spends every unused
    /// approval for it. The record of its calls stays.
    pub fn delete_connector(&self, id: &ConnectorId) -> Result<()> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        retire_approvals(&tx, id, now)?;
        tx.execute(
            "DELETE FROM connector_grants WHERE connector_id = ?1",
            [id.as_str()],
        )?;
        let removed = tx.execute("DELETE FROM connectors WHERE id = ?1", [id.as_str()])?;
        if removed == 0 {
            return Err(StoreError::NotFound(format!("connector {id}")));
        }
        super::inbox::close_expired_account_inbox(&tx, id, now)?;
        tx.commit()?;
        Ok(())
    }

    // Grants

    /// Gives the agent a grant on the connector, or replaces the one it has.
    pub fn set_connector_grant(
        &self,
        agent_id: &AgentId,
        connector_id: &ConnectorId,
        scope: &ConnectorGrantScope,
    ) -> Result<ConnectorGrant> {
        write_grant(&self.conn(), agent_id, connector_id, scope)
    }

    /// Changes a subordinate's grant and records the action under the same authorization.
    pub fn change_connector_grant_by(
        &self,
        caller: &AgentId,
        agent_id: &AgentId,
        connector_id: &ConnectorId,
        grant: Option<&ConnectorGrantScope>,
    ) -> Result<Option<ConnectorGrant>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reach = super::teams::full_control_reach(&tx, caller)?;
        let agent = reach
            .agents
            .iter()
            .find(|agent| &agent.id == agent_id)
            .ok_or_else(|| {
                StoreError::Invalid(format!(
                    "agent {agent_id} is not you or a live agent below you"
                ))
            })?;
        let connector = tx
            .query_row(
                "SELECT * FROM connectors WHERE id = ?1",
                [connector_id.as_str()],
                stored_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("connector {connector_id}")))?
            .connector;

        let (action, result, details) = if let Some(scope) = grant {
            if !connector.enabled {
                return Err(StoreError::Invalid(format!(
                    "connector {} is disabled",
                    connector.slug
                )));
            }
            if let ConnectorGrantScope::Tools(tools) = scope
                && let Some(tool) = tools
                    .iter()
                    .find(|tool| connector.disabled_tools.contains(*tool))
            {
                return Err(StoreError::Invalid(format!(
                    "tool `{tool}` is disabled on connector {}",
                    connector.slug
                )));
            }
            let saved = write_grant(&tx, agent_id, connector_id, scope)?;
            let scope = match scope {
                ConnectorGrantScope::Connector => serde_json::json!("connector"),
                ConnectorGrantScope::Tools(tools) => serde_json::json!({"tools": tools}),
            };
            (
                "connector.granted",
                Some(saved),
                serde_json::json!({"agent_id": agent_id, "slug": connector.slug, "scope": scope}),
            )
        } else {
            let existing = tx
                .query_row(
                    "SELECT * FROM connector_grants WHERE agent_id = ?1 AND connector_id = ?2",
                    params![agent_id.as_str(), connector_id.as_str()],
                    grant_from_row,
                )
                .optional()?
                .ok_or_else(|| {
                    StoreError::Invalid(format!(
                        "{} holds no grant on connector {}",
                        agent.name, connector.slug
                    ))
                })?;
            let settings = super::company_settings(&tx)?;
            if matches!(existing.scope, ConnectorGrantScope::Tools(_))
                && agent
                    .use_all_connectors
                    .unwrap_or(settings.agents_use_all_connectors)
            {
                return Err(StoreError::Invalid(format!(
                    "Revoking this grant would widen inherited access to connector {}. Ask the owner to turn off inherited access first.",
                    connector.slug
                )));
            }
            tx.execute(
                "DELETE FROM connector_grants WHERE agent_id = ?1 AND connector_id = ?2",
                params![agent_id.as_str(), connector_id.as_str()],
            )?;
            (
                "connector.revoked",
                None,
                serde_json::json!({"agent_id": agent_id, "slug": connector.slug}),
            )
        };
        super::tasks::insert_activity(
            &tx,
            &Actor::Agent(caller.clone()),
            action,
            "connector",
            connector_id.as_str(),
            details,
            now_ms(),
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub fn get_connector_grant(
        &self,
        agent_id: &AgentId,
        connector_id: &ConnectorId,
    ) -> Result<Option<ConnectorGrant>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT * FROM connector_grants WHERE agent_id = ?1 AND connector_id = ?2",
                params![agent_id.as_str(), connector_id.as_str()],
                grant_from_row,
            )
            .optional()?)
    }

    /// Whether there was a grant to remove.
    pub fn delete_connector_grant(
        &self,
        agent_id: &AgentId,
        connector_id: &ConnectorId,
    ) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM connector_grants WHERE agent_id = ?1 AND connector_id = ?2",
            params![agent_id.as_str(), connector_id.as_str()],
        )? > 0)
    }

    pub fn list_connector_grants(
        &self,
        connector_id: Option<&ConnectorId>,
        agent_id: Option<&AgentId>,
    ) -> Result<Vec<ConnectorGrant>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM connector_grants
             WHERE (?1 IS NULL OR connector_id = ?1) AND (?2 IS NULL OR agent_id = ?2)
             ORDER BY connector_id, agent_id",
        )?;
        let grants = statement.query_map(
            params![
                connector_id.map(ConnectorId::as_str),
                agent_id.map(AgentId::as_str)
            ],
            grant_from_row,
        )?;
        Ok(grants.collect::<rusqlite::Result<_>>()?)
    }

    /// Every grant that decides what live agents may see and call:
    /// - When `granular_connector_access` is off (default), every live agent receives a
    ///   whole-connector grant for every enabled connector; stored explicit grants and per-agent
    ///   overrides are ignored (preserved untouched in SQLite).
    /// - When `granular_connector_access` is on, explicit grants for live agents apply, plus when
    ///   `agents_use_all_connectors` is effectively on for an agent, a whole-connector grant for
    ///   every enabled connector that agent has no explicit grant on (an explicit grant, which may
    ///   be narrower, wins for that connector).
    ///
    /// Archived and deleted agents receive nothing.
    pub fn effective_connector_grants(
        &self,
        agent_id: Option<&AgentId>,
    ) -> Result<Vec<ConnectorGrant>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let settings = super::company_settings(&tx)?;
        let agents: Vec<(AgentId, Option<bool>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, use_all_connectors FROM agents
                 WHERE archived_at IS NULL AND deleted_at IS NULL
                   AND (?1 IS NULL OR id = ?1)
                 ORDER BY id",
            )?;
            let rows = stmt.query_map([agent_id.map(AgentId::as_str)], |row| {
                Ok((
                    get_id(row, "id")?,
                    row.get::<_, Option<i64>>("use_all_connectors")?
                        .map(|v| v != 0),
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if agents.is_empty() {
            return Ok(Vec::new());
        }
        if !settings.granular_connector_access {
            let enabled_connectors: Vec<(ConnectorId, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, created_at FROM connectors WHERE enabled = 1 ORDER BY id",
                )?;
                let rows =
                    stmt.query_map([], |row| Ok((get_id(row, "id")?, row.get("created_at")?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            let mut grants = Vec::with_capacity(agents.len() * enabled_connectors.len());
            for (agent_id, _) in &agents {
                for (connector_id, created_at) in &enabled_connectors {
                    grants.push(ConnectorGrant {
                        agent_id: agent_id.clone(),
                        connector_id: connector_id.clone(),
                        scope: ConnectorGrantScope::Connector,
                        created_at: *created_at,
                    });
                }
            }
            return Ok(grants);
        }
        let company_on = settings.agents_use_all_connectors;
        let mut grants: Vec<ConnectorGrant> = {
            let mut stmt = tx.prepare(
                "SELECT g.* FROM connector_grants g
                 JOIN agents a ON a.id = g.agent_id
                 JOIN connectors c ON c.id = g.connector_id
                 WHERE a.archived_at IS NULL AND a.deleted_at IS NULL
                   AND c.enabled = 1
                   AND (?1 IS NULL OR g.agent_id = ?1)
                 ORDER BY g.connector_id, g.agent_id",
            )?;
            let rows = stmt.query_map([agent_id.map(AgentId::as_str)], grant_from_row)?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let explicit: std::collections::HashSet<(String, String)> = grants
            .iter()
            .map(|g| (g.agent_id.to_string(), g.connector_id.to_string()))
            .collect();
        if agents.iter().any(|(_, own)| own.unwrap_or(company_on)) {
            let enabled_connectors: Vec<(ConnectorId, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, created_at FROM connectors WHERE enabled = 1 ORDER BY id",
                )?;
                let rows =
                    stmt.query_map([], |row| Ok((get_id(row, "id")?, row.get("created_at")?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (agent_id, own) in &agents {
                if !own.unwrap_or(company_on) {
                    continue;
                }
                for (connector_id, created_at) in &enabled_connectors {
                    if !explicit.contains(&(agent_id.to_string(), connector_id.to_string())) {
                        grants.push(ConnectorGrant {
                            agent_id: agent_id.clone(),
                            connector_id: connector_id.clone(),
                            scope: ConnectorGrantScope::Connector,
                            created_at: *created_at,
                        });
                    }
                }
            }
        }
        Ok(grants)
    }

    // Calls

    /// Writes the record of a call and its `tool.<name>` activity row together.
    pub fn record_connector_call(
        &self,
        new: NewConnectorCall,
        activity: Option<(&Actor, &str, serde_json::Value)>,
    ) -> Result<(ConnectorCall, Option<Activity>)> {
        let now = now_ms();
        let id = ConnectorCallId::new();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO connector_calls (id, run_id, agent_id, exposed_name, connector_id, tool,
                 started_at, duration_ms, status, detail, approved, approval_id,
                 arguments_digest, arguments_summary, result_summary, result_bytes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                id.as_str(),
                new.run_id.as_ref().map(RunId::as_str),
                new.agent_id.as_str(),
                new.exposed_name,
                new.connector_id.as_ref().map(ConnectorId::as_str),
                new.tool,
                new.started_at,
                new.duration_ms.max(0),
                enum_str(&new.status),
                new.detail,
                i64::from(new.approved),
                new.approval_id.as_ref().map(|id| id.as_str()),
                new.arguments_digest,
                new.arguments_summary,
                new.result_summary,
                new.result_bytes,
                now,
            ],
        )?;
        let activity = match activity {
            Some((actor, action, details)) => {
                let entity_id = new
                    .connector_id
                    .as_ref()
                    .map_or_else(|| new.agent_id.to_string(), ToString::to_string);
                let activity = Activity {
                    id: ActivityId::new(),
                    actor: actor.clone(),
                    action: action.to_owned(),
                    entity_type: "connector".to_owned(),
                    entity_id,
                    details,
                    created_at: now,
                };
                tx.execute(
                    "INSERT INTO activity (id, actor, action, entity_type, entity_id, details,
                         created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        activity.id.as_str(),
                        activity.actor.to_string(),
                        activity.action,
                        activity.entity_type,
                        activity.entity_id,
                        activity.details.to_string(),
                        activity.created_at,
                    ],
                )?;
                Some(activity)
            }
            None => None,
        };
        tx.commit()?;
        drop(conn);
        Ok((self.get_connector_call(&id)?, activity))
    }

    pub fn get_connector_call(&self, id: &ConnectorCallId) -> Result<ConnectorCall> {
        self.conn()
            .query_row(
                "SELECT * FROM connector_calls WHERE id = ?1",
                [id.as_str()],
                call_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("connector call {id}")))
    }

    /// Newest first, strictly older than `before` when it is given.
    pub fn list_connector_calls(
        &self,
        connector_id: Option<&ConnectorId>,
        agent_id: Option<&AgentId>,
        limit: u32,
        before: Option<&ConnectorCallId>,
    ) -> Result<Vec<ConnectorCall>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM connector_calls
             WHERE (?1 IS NULL OR connector_id = ?1) AND (?2 IS NULL OR agent_id = ?2)
               AND (?3 IS NULL OR id < ?3)
             ORDER BY id DESC LIMIT ?4",
        )?;
        let calls = statement.query_map(
            params![
                connector_id.map(ConnectorId::as_str),
                agent_id.map(AgentId::as_str),
                before.map(ConnectorCallId::as_str),
                limit
            ],
            call_from_row,
        )?;
        Ok(calls.collect::<rusqlite::Result<_>>()?)
    }
}

/// Spends every approval of this connector that has not been used: approved ones can no longer
/// be claimed, and pending ones can still be decided but authorise nothing.
fn retire_approvals(tx: &Transaction<'_>, connector_id: &ConnectorId, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE approvals SET used_at = ?2, updated_at = ?2
         WHERE external_connector_id = ?1 AND external IS NOT NULL AND used_at IS NULL
           AND status IN ('pending', 'approved')",
        params![connector_id.as_str(), now],
    )?;
    Ok(())
}

fn json_column<T: serde::de::DeserializeOwned>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|_| bad_value(column, "not valid JSON"))
}

fn stored_from_row(row: &Row<'_>) -> rusqlite::Result<StoredConnector> {
    let sealed: Option<String> = row.get("credential_sealed")?;
    let kind: ConnectorKind = get_enum(row, "kind")?;
    let composio = if kind == ConnectorKind::Composio {
        let toolkit: String = row.get("composio_toolkit")?;
        let version: String = row.get("composio_version")?;
        let account_id: Option<String> = row.get("composio_account_id")?;
        let status_str: Option<String> = row.get("composio_account_status")?;
        let account_status = match status_str.as_deref() {
            Some(s) => zerohead_core::parse_enum(s)
                .ok_or_else(|| bad_value("composio_account_status", s))?,
            None => ComposioAccountStatus::Disconnected,
        };
        let user_id: Option<String> = row.get("composio_user_id")?;
        let imported = row.get::<_, i64>("composio_imported")? != 0;
        Some(ConnectorComposio {
            toolkit,
            version,
            account_id,
            account_status,
            user_id,
            imported,
        })
    } else {
        None
    };
    let composio_auth_config_id: Option<String> = row.get("composio_auth_config_id")?;
    Ok(StoredConnector {
        connector: Connector {
            id: get_id(row, "id")?,
            kind,
            slug: row.get("slug")?,
            name: row.get("name")?,
            url: row.get("url")?,
            auth: json_column(row, "auth")?,
            headers: json_column(row, "headers")?,
            enabled: row.get::<_, i64>("enabled")? != 0,
            approval: json_column(row, "approval")?,
            disabled_tools: json_column(row, "disabled_tools_json")?,
            preset: row.get("preset")?,
            credential_set: sealed.is_some(),
            composio,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        },
        sealed,
        composio_auth_config_id,
    })
}

fn write_grant(
    conn: &rusqlite::Connection,
    agent_id: &AgentId,
    connector_id: &ConnectorId,
    scope: &ConnectorGrantScope,
) -> Result<ConnectorGrant> {
    Ok(conn.query_row(
        "INSERT INTO connector_grants (agent_id, connector_id, scope, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (agent_id, connector_id) DO UPDATE SET scope = excluded.scope
         RETURNING *",
        params![
            agent_id.as_str(),
            connector_id.as_str(),
            serde_json::to_string(scope).map_err(json_error)?,
            now_ms(),
        ],
        grant_from_row,
    )?)
}

fn grant_from_row(row: &Row<'_>) -> rusqlite::Result<ConnectorGrant> {
    Ok(ConnectorGrant {
        agent_id: get_id(row, "agent_id")?,
        connector_id: get_id(row, "connector_id")?,
        scope: json_column(row, "scope")?,
        created_at: row.get("created_at")?,
    })
}

fn call_from_row(row: &Row<'_>) -> rusqlite::Result<ConnectorCall> {
    Ok(ConnectorCall {
        id: get_id(row, "id")?,
        run_id: get_opt_id(row, "run_id")?,
        agent_id: get_id(row, "agent_id")?,
        exposed_name: row.get("exposed_name")?,
        connector_id: get_opt_id(row, "connector_id")?,
        tool: row.get("tool")?,
        started_at: row.get("started_at")?,
        duration_ms: row.get("duration_ms")?,
        status: get_enum(row, "status")?,
        detail: row.get("detail")?,
        approved: row.get::<_, i64>("approved")? != 0,
        approval_id: get_opt_id(row, "approval_id")?,
        arguments_digest: row.get("arguments_digest")?,
        arguments_summary: row.get("arguments_summary")?,
        result_summary: row.get("result_summary")?,
        result_bytes: row.get("result_bytes")?,
        created_at: row.get("created_at")?,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zerohead_core::{ApprovalDecision, ApprovalStatus, WakeReason};

    use super::*;
    use crate::company::ApprovalRequest;
    use crate::company::ExternalRequest;
    use crate::company::tests::{company_db, new_agent};

    fn new_connector(slug: &str) -> NewConnector {
        NewConnector {
            id: ConnectorId::new(),
            slug: slug.into(),
            name: format!("{slug} server"),
            url: "http://127.0.0.1:9/mcp".into(),
            auth: ConnectorAuth::Bearer,
            headers: BTreeMap::new(),
            enabled: true,
            approval: ConnectorApproval::Always,
            preset: None,
            sealed: Some("v1.sealed-text".into()),
        }
    }

    fn external(connector: &Connector, agent: &AgentId, args: &str) -> ExternalRequest {
        ExternalRequest {
            agent_id: agent.to_string(),
            connector_id: connector.id.to_string(),
            connector_name: connector.name.clone(),
            tool: "echo".into(),
            exposed_name: format!("x_{}_echo", connector.slug),
            arguments: serde_json::json!({"text": args}),
            arguments_digest: format!("digest-{args}"),
            arguments_summary: format!("text: {args}"),
        }
    }

    /// An agent with a run, which an approval needs.
    fn agent_with_run(db: &CompanyDb) -> (AgentId, RunId) {
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        db.add_wakeup(&agent.id, None, WakeReason::Manual).unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        (agent.id, run.id)
    }

    fn ask(
        db: &CompanyDb,
        agent: &AgentId,
        run: &RunId,
        ext: &ExternalRequest,
    ) -> (zerohead_core::Approval, bool) {
        db.request_external_approval(
            &ApprovalRequest {
                kind: "external_action".into(),
                title: "Run echo".into(),
                details: ext.arguments_summary.clone(),
                agent_id: agent.clone(),
                run_id: run.clone(),
                task_id: None,
                actor: Actor::Agent(agent.clone()).to_string(),
            },
            ext,
        )
        .unwrap()
    }

    fn decide(db: &CompanyDb, id: &zerohead_core::ApprovalId, decision: ApprovalDecision) {
        db.decide_approval(id, decision, None, "user", None)
            .unwrap();
    }

    #[test]
    fn a_connector_is_created_changed_and_listed_without_its_credential() {
        let (_dir, db) = company_db();
        let created = db.create_connector(new_connector("gh")).unwrap();
        assert!(created.credential_set);
        let text = serde_json::to_string(&created).unwrap();
        assert!(!text.contains("sealed"), "{text}");
        assert!(matches!(
            db.create_connector(new_connector("gh")),
            Err(StoreError::Conflict(_))
        ));
        let changed = db
            .update_connector(
                &created.id,
                ConnectorPatch {
                    name: Some("GitHub".into()),
                    enabled: Some(false),
                    approval: Some(ConnectorApproval::Never),
                    ..ConnectorPatch::default()
                },
            )
            .unwrap();
        assert_eq!(changed.name, "GitHub");
        assert!(!changed.enabled);
        assert_eq!(changed.approval, ConnectorApproval::Never);
        assert_eq!(db.list_connectors().unwrap(), vec![changed]);
        // The credential is only handed out with the stored form.
        let stored = db.get_stored_connector(&created.id).unwrap();
        assert_eq!(stored.sealed.as_deref(), Some("v1.sealed-text"));
        let cleared = db
            .update_connector(
                &created.id,
                ConnectorPatch {
                    sealed: Some(None),
                    ..ConnectorPatch::default()
                },
            )
            .unwrap();
        assert!(!cleared.credential_set);
        assert!(matches!(
            db.get_connector(&ConnectorId::from("nope")),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn removing_a_connector_removes_its_credential_and_grants_and_keeps_the_record() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let connector = db.create_connector(new_connector("gh")).unwrap();
        db.set_connector_grant(&agent.id, &connector.id, &ConnectorGrantScope::Connector)
            .unwrap();
        let (call, _) = db
            .record_connector_call(
                NewConnectorCall {
                    run_id: None,
                    agent_id: agent.id.clone(),
                    exposed_name: "x_gh_echo".into(),
                    connector_id: Some(connector.id.clone()),
                    tool: Some("echo".into()),
                    started_at: 1,
                    duration_ms: 2,
                    status: ConnectorCallStatus::Ok,
                    detail: None,
                    approved: false,
                    approval_id: None,
                    arguments_digest: "d".into(),
                    arguments_summary: "s".into(),
                    result_summary: Some("r".into()),
                    result_bytes: Some(1),
                },
                None,
            )
            .unwrap();
        db.delete_connector(&connector.id).unwrap();
        assert!(db.list_connectors().unwrap().is_empty());
        assert!(db.list_connector_grants(None, None).unwrap().is_empty());
        let credentials: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM connectors WHERE credential_sealed IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(credentials, 0);
        assert_eq!(
            db.get_connector_call(&call.id).unwrap().exposed_name,
            "x_gh_echo"
        );
        assert!(matches!(
            db.delete_connector(&connector.id),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn grants_are_set_replaced_listed_and_removed() {
        let (_dir, db) = company_db();
        let a = db.create_agent(new_agent("A", None)).unwrap();
        let b = db.create_agent(new_agent("B", None)).unwrap();
        let one = db.create_connector(new_connector("one")).unwrap();
        let two = db.create_connector(new_connector("two")).unwrap();
        let tools = ConnectorGrantScope::Tools(["echo".to_owned()].into());
        db.set_connector_grant(&a.id, &one.id, &ConnectorGrantScope::Connector)
            .unwrap();
        db.set_connector_grant(&a.id, &two.id, &tools).unwrap();
        db.set_connector_grant(&b.id, &one.id, &tools).unwrap();
        // Setting it again replaces the scope.
        let replaced = db.set_connector_grant(&a.id, &one.id, &tools).unwrap();
        assert_eq!(replaced.scope, tools);
        assert_eq!(db.list_connector_grants(None, None).unwrap().len(), 3);
        assert_eq!(
            db.list_connector_grants(Some(&one.id), None).unwrap().len(),
            2
        );
        assert_eq!(
            db.list_connector_grants(None, Some(&a.id)).unwrap().len(),
            2
        );
        assert!(db.delete_connector_grant(&a.id, &one.id).unwrap());
        assert!(!db.delete_connector_grant(&a.id, &one.id).unwrap());
        assert_eq!(
            db.list_connector_grants(None, Some(&a.id)).unwrap().len(),
            1
        );
    }

    #[test]
    fn calls_page_newest_first_and_each_can_carry_its_activity_row() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let mut ids = Vec::new();
        for n in 0..5 {
            let (call, activity) = db
                .record_connector_call(
                    NewConnectorCall {
                        run_id: None,
                        agent_id: agent.id.clone(),
                        exposed_name: format!("x_gh_t{n}"),
                        connector_id: None,
                        tool: None,
                        started_at: n,
                        duration_ms: 0,
                        status: ConnectorCallStatus::Denied,
                        detail: Some("no".into()),
                        approved: false,
                        approval_id: None,
                        arguments_digest: String::new(),
                        arguments_summary: String::new(),
                        result_summary: None,
                        result_bytes: None,
                    },
                    Some((
                        &Actor::Agent(agent.id.clone()),
                        &format!("tool.x_gh_t{n}"),
                        serde_json::json!({"ok": false}),
                    )),
                )
                .unwrap();
            assert!(activity.is_some());
            ids.push(call.id);
        }
        let first = db.list_connector_calls(None, None, 2, None).unwrap();
        assert_eq!(
            first.iter().map(|c| &c.id).collect::<Vec<_>>(),
            [&ids[4], &ids[3]]
        );
        let next = db
            .list_connector_calls(None, None, 10, Some(&ids[3]))
            .unwrap();
        assert_eq!(next.len(), 3);
        assert_eq!(
            db.list_connector_calls(None, Some(&AgentId::from("other")), 10, None)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(db.list_activity(50).unwrap().len(), 5);
    }

    #[test]
    fn an_approval_is_matched_by_agent_connector_tool_and_arguments_and_spent_once() {
        let (_dir, db) = company_db();
        let (agent, run) = agent_with_run(&db);
        let connector = db.create_connector(new_connector("gh")).unwrap();
        let ext = external(&connector, &agent, "a");
        let (pending, created) = ask(&db, &agent, &run, &ext);
        assert!(created);
        assert_eq!(pending.external.as_ref().unwrap().exposed_name, "x_gh_echo");
        // Asking again returns the same one, and the cap is not touched.
        let (again, created) = ask(&db, &agent, &run, &ext);
        assert!(!created && again.id == pending.id);
        // Pending, it authorises nothing, and nothing can claim it.
        let find = |digest: &str| {
            db.usable_external_approval(&agent, connector.id.as_str(), "echo", digest)
                .unwrap()
        };
        assert!(find(&ext.arguments_digest).is_none());
        assert!(!db.claim_external_approval(&pending.id, &agent).unwrap());

        decide(&db, &pending.id, ApprovalDecision::Approved);
        assert!(
            find("digest-other").is_none(),
            "other arguments do not match"
        );
        let (found, stored) = find(&ext.arguments_digest).unwrap();
        assert_eq!(found, pending.id);
        assert_eq!(stored, ext);
        assert!(
            db.usable_external_approval(
                &AgentId::from("someone else"),
                connector.id.as_str(),
                "echo",
                &ext.arguments_digest
            )
            .unwrap()
            .is_none()
        );
        // Another agent cannot spend it, and trying leaves it usable.
        assert!(
            !db.claim_external_approval(&found, &AgentId::from("someone else"))
                .unwrap()
        );
        assert!(find(&ext.arguments_digest).is_some());
        assert!(db.claim_external_approval(&found, &agent).unwrap());
        assert!(!db.claim_external_approval(&found, &agent).unwrap());
        assert!(find(&ext.arguments_digest).is_none(), "spent");
        let spent = db.get_approval(&found).unwrap();
        assert!(spent.external.unwrap().used_at.is_some());

        // The same call can be asked for again, as a new approval.
        let (fresh, created) = ask(&db, &agent, &run, &ext);
        assert!(created && fresh.id != pending.id);
    }

    #[test]
    fn a_rejected_or_expired_or_retired_approval_authorises_nothing() {
        let (_dir, db) = company_db();
        let (agent, run) = agent_with_run(&db);
        let connector = db.create_connector(new_connector("gh")).unwrap();
        let rejected = ask(&db, &agent, &run, &external(&connector, &agent, "r")).0;
        decide(&db, &rejected.id, ApprovalDecision::Rejected);
        assert_eq!(
            db.get_approval(&rejected.id).unwrap().status,
            ApprovalStatus::Rejected
        );
        assert!(!db.claim_external_approval(&rejected.id, &agent).unwrap());

        let expired = ask(&db, &agent, &run, &external(&connector, &agent, "e")).0;
        decide(&db, &expired.id, ApprovalDecision::Approved);
        db.conn()
            .execute(
                "UPDATE approvals SET decided_at = decided_at - ?2 WHERE id = ?1",
                params![
                    expired.id.as_str(),
                    zerohead_core::EXTERNAL_APPROVAL_TTL_MS + 1
                ],
            )
            .unwrap();
        assert!(!db.claim_external_approval(&expired.id, &agent).unwrap());
        assert!(
            db.usable_external_approval(&agent, connector.id.as_str(), "echo", "digest-e")
                .unwrap()
                .is_none()
        );

        let retired = ask(&db, &agent, &run, &external(&connector, &agent, "x")).0;
        decide(&db, &retired.id, ApprovalDecision::Approved);
        db.update_connector(
            &connector.id,
            ConnectorPatch {
                url: Some("http://127.0.0.1:10/mcp".into()),
                retire_approvals: true,
                ..ConnectorPatch::default()
            },
        )
        .unwrap();
        assert!(!db.claim_external_approval(&retired.id, &agent).unwrap());

        // A pending one is retired too, and a fresh request is a new approval.
        let pending = ask(&db, &agent, &run, &external(&connector, &agent, "p")).0;
        db.delete_connector(&connector.id).unwrap();
        decide(&db, &pending.id, ApprovalDecision::Approved);
        assert!(!db.claim_external_approval(&pending.id, &agent).unwrap());
    }

    #[test]
    fn two_callers_racing_for_one_approval_see_exactly_one_win() {
        let (_dir, db) = company_db();
        let db = Arc::new(db);
        let (agent, run) = agent_with_run(&db);
        let connector = db.create_connector(new_connector("gh")).unwrap();
        for round in 0..25 {
            let approval = ask(
                &db,
                &agent,
                &run,
                &external(&connector, &agent, &format!("r{round}")),
            )
            .0;
            decide(&db, &approval.id, ApprovalDecision::Approved);
            let winners: usize = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..8)
                    .map(|_| {
                        let db = db.clone();
                        let id = approval.id.clone();
                        let agent = agent.clone();
                        scope.spawn(move || db.claim_external_approval(&id, &agent).unwrap())
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| usize::from(handle.join().unwrap()))
                    .sum()
            });
            assert_eq!(winners, 1, "round {round}");
        }
    }

    #[test]
    fn five_pending_approvals_is_the_cap_and_a_repeat_is_not_a_sixth() {
        let (_dir, db) = company_db();
        let (agent, run) = agent_with_run(&db);
        let connector = db.create_connector(new_connector("gh")).unwrap();
        for n in 0..5 {
            ask(
                &db,
                &agent,
                &run,
                &external(&connector, &agent, &format!("n{n}")),
            );
        }
        // The same call asked again is the same approval, not a sixth.
        let (_, created) = ask(&db, &agent, &run, &external(&connector, &agent, "n0"));
        assert!(!created);
        let sixth = db.request_external_approval(
            &ApprovalRequest {
                kind: "external_action".into(),
                title: "t".into(),
                details: "d".into(),
                agent_id: agent.clone(),
                run_id: run.clone(),
                task_id: None,
                actor: "agent".into(),
            },
            &external(&connector, &agent, "n5"),
        );
        assert!(matches!(sixth, Err(StoreError::Conflict(_))));
    }

    #[test]
    fn composio_connectors_and_monthly_usage_round_trip() {
        let (_dir, db) = company_db();
        let (agent, run) = agent_with_run(&db);
        let c = db
            .create_composio_connector(NewComposioConnector {
                id: ConnectorId::new(),
                slug: "gmail".into(),
                name: "Gmail".into(),
                toolkit: "gmail".into(),
                version: "20260101_00".into(),
                account_id: Some("ca_1".into()),
                account_status: ComposioAccountStatus::Pending,
                auth_config_id: Some("ac_1".into()),
                user_id: None,
                imported: false,
                approval: ConnectorApproval::Always,
            })
            .unwrap();
        assert_eq!(c.kind, ConnectorKind::Composio);
        assert_eq!(c.composio.as_ref().unwrap().toolkit, "gmail");
        assert_eq!(
            c.composio.as_ref().unwrap().account_status,
            ComposioAccountStatus::Pending
        );

        // Multiple accounts of one toolkit are allowed, but the same account ID cannot repeat.
        let dup_account = db.create_composio_connector(NewComposioConnector {
            id: ConnectorId::new(),
            slug: "gmail2".into(),
            name: "Gmail (second)".into(),
            toolkit: "gmail".into(),
            version: "20260101_00".into(),
            account_id: Some("ca_1".into()),
            account_status: ComposioAccountStatus::Active,
            auth_config_id: None,
            user_id: Some("owner-work".into()),
            imported: true,
            approval: ConnectorApproval::Always,
        });
        assert!(matches!(dup_account, Err(StoreError::Conflict(_))));
        let second = db
            .create_composio_connector(NewComposioConnector {
                id: ConnectorId::new(),
                slug: "gmail2".into(),
                name: "Gmail (second)".into(),
                toolkit: "gmail".into(),
                version: "20260101_00".into(),
                account_id: Some("ca_2".into()),
                account_status: ComposioAccountStatus::Active,
                auth_config_id: None,
                user_id: Some("owner-work".into()),
                imported: true,
                approval: ConnectorApproval::Always,
            })
            .unwrap();
        assert!(second.composio.as_ref().unwrap().imported);

        // Updating version with retire_approvals spends unused approvals.
        let (approval, _) = ask(&db, &agent, &run, &external(&c, &agent, "a"));
        decide(&db, &approval.id, ApprovalDecision::Approved);
        let updated = db
            .update_composio_connector(
                &c.id,
                ComposioConnectorPatch {
                    version: Some("20260201_00".into()),
                    account_status: Some(ComposioAccountStatus::Active),
                    retire_approvals: true,
                    ..ComposioConnectorPatch::default()
                },
            )
            .unwrap();
        assert_eq!(updated.composio.as_ref().unwrap().version, "20260201_00");
        assert!(!db.claim_external_approval(&approval.id, &agent).unwrap());

        // Monthly usage increments atomically.
        assert_eq!(db.get_composio_usage("2026-12").unwrap(), 0);
        assert_eq!(db.increment_composio_usage("2026-12").unwrap(), 1);
        assert_eq!(db.increment_composio_usage("2026-12").unwrap(), 2);
        assert_eq!(db.get_composio_usage("2026-12").unwrap(), 2);
        assert_eq!(db.get_composio_usage("2026-11").unwrap(), 0);
    }

    #[test]
    fn effective_grants_follow_company_setting_agent_override_explicit_grants_and_live_state() {
        let (_dir, db) = company_db();
        let settings = db.company_settings().unwrap();
        assert!(settings.agents_use_all_connectors);
        assert!(!settings.granular_connector_access);

        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let mut bob = db.create_agent(new_agent("Bob", None)).unwrap();
        bob.use_all_connectors = Some(false);
        let bob = db.save_agent(&bob).unwrap();
        let mut dan = db.create_agent(new_agent("Dan", None)).unwrap();
        dan.use_all_connectors = Some(true);
        let dan = db.save_agent(&dan).unwrap();
        let carol = db.create_agent(new_agent("Carol", None)).unwrap();

        let one = db.create_connector(new_connector("one")).unwrap();
        let two = db.create_connector(new_connector("two")).unwrap();
        let off = db
            .create_connector(NewConnector {
                enabled: false,
                ..new_connector("off")
            })
            .unwrap();

        let echo_only = ConnectorGrantScope::Tools(["echo".to_owned()].into());
        let read_only = ConnectorGrantScope::Tools(["read".to_owned()].into());
        db.set_connector_grant(&ada.id, &one.id, &echo_only)
            .unwrap();
        db.set_connector_grant(&bob.id, &two.id, &read_only)
            .unwrap();
        db.set_connector_grant(&carol.id, &one.id, &ConnectorGrantScope::Connector)
            .unwrap();
        db.archive_agent(&carol.id).unwrap();

        let scope_of = |grants: &[ConnectorGrant], agent: &AgentId, conn: &ConnectorId| {
            grants
                .iter()
                .find(|g| &g.agent_id == agent && &g.connector_id == conn)
                .map(|g| g.scope.clone())
        };

        // With granular_connector_access OFF (default): every live agent gets whole-connector
        // access to every enabled connector, ignoring explicit grants and per-agent overrides;
        // archived agents still get nothing and disabled connectors stay off.
        let default_all = db.effective_connector_grants(None).unwrap();
        for agent in [&ada, &bob, &dan] {
            assert_eq!(
                scope_of(&default_all, &agent.id, &one.id),
                Some(ConnectorGrantScope::Connector)
            );
            assert_eq!(
                scope_of(&default_all, &agent.id, &two.id),
                Some(ConnectorGrantScope::Connector)
            );
            assert_eq!(scope_of(&default_all, &agent.id, &off.id), None);
        }
        assert!(
            db.effective_connector_grants(Some(&carol.id))
                .unwrap()
                .is_empty()
        );

        // Turn granular_connector_access ON: stored grants & per-agent overrides take effect
        // non-destructively.
        db.update_company_settings_ext(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(true),
            None,
        )
        .unwrap();

        // With company setting on: Ada gets narrower explicit on `one` + full on `two` (not `off`);
        // Bob (off) gets only explicit on `two`; Dan gets full on `one` and `two`; Carol (archived) gets none.
        let all = db.effective_connector_grants(None).unwrap();
        assert_eq!(scope_of(&all, &ada.id, &one.id), Some(echo_only.clone()));
        assert_eq!(
            scope_of(&all, &ada.id, &two.id),
            Some(ConnectorGrantScope::Connector)
        );
        assert_eq!(scope_of(&all, &ada.id, &off.id), None);
        assert_eq!(scope_of(&all, &bob.id, &one.id), None);
        assert_eq!(scope_of(&all, &bob.id, &two.id), Some(read_only.clone()));
        assert_eq!(
            scope_of(&all, &dan.id, &one.id),
            Some(ConnectorGrantScope::Connector)
        );
        assert_eq!(
            scope_of(&all, &dan.id, &two.id),
            Some(ConnectorGrantScope::Connector)
        );
        assert!(
            db.effective_connector_grants(Some(&carol.id))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            db.effective_connector_grants(Some(&bob.id)).unwrap().len(),
            1
        );

        // Turn company setting off: Ada keeps only explicit `one`, Bob keeps `two`, Dan (explicitly true) keeps `one` and `two`.
        db.update_company_settings(None, None, Some(false), None, None, None, None)
            .unwrap();
        let all = db.effective_connector_grants(None).unwrap();
        assert_eq!(scope_of(&all, &ada.id, &one.id), Some(echo_only));
        assert_eq!(scope_of(&all, &ada.id, &two.id), None);
        assert_eq!(scope_of(&all, &bob.id, &two.id), Some(read_only));
        assert_eq!(
            scope_of(&all, &dan.id, &one.id),
            Some(ConnectorGrantScope::Connector)
        );
        assert_eq!(
            scope_of(&all, &dan.id, &two.id),
            Some(ConnectorGrantScope::Connector)
        );
        // `list_connector_grants` still returns only explicit grants.
        assert_eq!(db.list_connector_grants(None, None).unwrap().len(), 3);

        // Turning granular_connector_access back OFF restores default full access without
        // deleting stored grants.
        db.update_company_settings_ext(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(false),
            None,
        )
        .unwrap();
        let restored = db.effective_connector_grants(Some(&bob.id)).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(db.list_connector_grants(None, None).unwrap().len(), 3);
    }

    #[test]
    fn connector_disabled_tools_persists_and_clears() {
        let (_dir, db) = company_db();
        let conn = db.create_connector(new_connector("gh")).unwrap();
        assert!(conn.disabled_tools.is_empty());

        let updated = db
            .update_connector(
                &conn.id,
                ConnectorPatch {
                    disabled_tools: Some(
                        ["delete_repo".to_owned(), "force_push".to_owned()].into(),
                    ),
                    ..ConnectorPatch::default()
                },
            )
            .unwrap();
        assert_eq!(
            updated.disabled_tools,
            ["delete_repo".to_owned(), "force_push".to_owned()].into()
        );
        let reloaded = db.get_connector(&conn.id).unwrap();
        assert_eq!(reloaded.disabled_tools, updated.disabled_tools);

        // Updating another field leaves disabled_tools intact.
        let renamed = db
            .update_connector(
                &conn.id,
                ConnectorPatch {
                    name: Some("GitHub Renamed".into()),
                    ..ConnectorPatch::default()
                },
            )
            .unwrap();
        assert_eq!(renamed.disabled_tools, updated.disabled_tools);

        // Clearing disabled_tools persists an empty set.
        let cleared = db
            .update_connector(
                &conn.id,
                ConnectorPatch {
                    disabled_tools: Some(BTreeSet::new()),
                    ..ConnectorPatch::default()
                },
            )
            .unwrap();
        assert!(cleared.disabled_tools.is_empty());
    }

    #[test]
    fn effective_grants_exclude_disabled_connectors_with_explicit_grants_and_deleted_agents() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bob = db.create_agent(new_agent("Bob", None)).unwrap();
        let off = db
            .create_connector(NewConnector {
                enabled: false,
                ..new_connector("off")
            })
            .unwrap();
        let on = db.create_connector(new_connector("on")).unwrap();

        db.set_connector_grant(&ada.id, &off.id, &ConnectorGrantScope::Connector)
            .unwrap();
        db.set_connector_grant(&bob.id, &on.id, &ConnectorGrantScope::Connector)
            .unwrap();
        db.archive_agent(&bob.id).unwrap();
        db.delete_agent(&bob.id).unwrap();

        // Explicit grant on disabled connector is never effective.
        let ada_grants = db.effective_connector_grants(Some(&ada.id)).unwrap();
        assert!(
            !ada_grants.iter().any(|g| g.connector_id == off.id),
            "disabled connector returned in effective grants: {ada_grants:?}"
        );
        let all = db.effective_connector_grants(None).unwrap();
        assert!(
            !all.iter().any(|g| g.connector_id == off.id),
            "disabled connector returned in all effective grants: {all:?}"
        );
        // Deleted agent gets nothing.
        assert!(
            db.effective_connector_grants(Some(&bob.id))
                .unwrap()
                .is_empty()
        );
        assert!(!all.iter().any(|g| g.agent_id == bob.id));
        // `list_connector_grants` still keeps Ada's explicit grant on the disabled connector (Bob's was removed on delete).
        assert_eq!(db.list_connector_grants(None, None).unwrap().len(), 1);
    }
}
