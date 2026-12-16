//! Monthly dollar budgets and the incidents they raise.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use zerohead_core::{
    AgentHold, AgentId, Budget, BudgetId, BudgetIncident, BudgetIncidentKind, BudgetScope,
    IncidentId, TeamId, enum_str, now_ms, parse_enum,
};

use super::CompanyDb;
use crate::db::{bad_value, get_opt_id};
use crate::{Result, StoreError};

impl CompanyDb {
    pub fn list_budgets(&self) -> Result<Vec<Budget>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM budgets ORDER BY id")?;
        let budgets = statement.query_map([], budget_from_row)?;
        Ok(budgets.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_budget(&self, id: &BudgetId) -> Result<Budget> {
        get_budget(&self.conn(), id)
    }

    /// Inserts or replaces the one budget for this scope: one for the company, one per agent,
    /// one per team.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_budget(
        &self,
        scope: BudgetScope,
        agent_id: Option<&AgentId>,
        team_id: Option<&TeamId>,
        limit_e7: i64,
        warn_percent: i64,
        hard_stop: bool,
        reservation_e7: i64,
    ) -> Result<Budget> {
        self.upsert_budget_as(
            scope,
            agent_id,
            team_id,
            limit_e7,
            warn_percent,
            hard_stop,
            reservation_e7,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_budget_as(
        &self,
        scope: BudgetScope,
        agent_id: Option<&AgentId>,
        team_id: Option<&TeamId>,
        limit_e7: i64,
        warn_percent: i64,
        hard_stop: bool,
        reservation_e7: i64,
        caller: Option<&AgentId>,
    ) -> Result<Budget> {
        let now = now_ms();
        let id = BudgetId::new();
        let conflict = match scope {
            BudgetScope::Company => "(scope) WHERE scope = 'company'",
            BudgetScope::Agent => "(agent_id) WHERE scope = 'agent'",
            BudgetScope::Team => "(team_id) WHERE scope = 'team'",
        };
        let sql = format!(
            "INSERT INTO budgets (id, scope, agent_id, team_id, limit_e7, warn_percent, hard_stop,
                 reservation_e7, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT {conflict} DO UPDATE SET
                 limit_e7 = excluded.limit_e7,
                 warn_percent = excluded.warn_percent,
                 hard_stop = excluded.hard_stop,
                 reservation_e7 = excluded.reservation_e7,
                 updated_at = excluded.updated_at
             RETURNING *"
        );
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(caller) = caller {
            check_budget_scope(&tx, caller, scope, agent_id, team_id)?;
        }
        let budget = tx.query_row(
            &sql,
            params![
                id.as_str(),
                enum_str(&scope),
                agent_id.map(AgentId::as_str),
                team_id.map(TeamId::as_str),
                limit_e7,
                warn_percent,
                i64::from(hard_stop),
                reservation_e7,
                now,
            ],
            budget_from_row,
        )?;
        tx.commit()?;
        Ok(budget)
    }

    pub fn delete_budget(&self, id: &BudgetId) -> Result<()> {
        self.delete_budget_as(id, None)
    }

    pub fn delete_budget_as(&self, id: &BudgetId, caller: Option<&AgentId>) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(caller) = caller {
            let budget = get_budget(&tx, id)?;
            check_budget_scope(
                &tx,
                caller,
                budget.scope,
                budget.agent_id.as_ref(),
                budget.team_id.as_ref(),
            )?;
        }
        let deleted = tx.execute("DELETE FROM budgets WHERE id = ?1", [id.as_str()])?;
        if deleted != 1 {
            return Err(StoreError::NotFound(format!("budget {id}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// Records the incident unless this budget already recorded that kind for the month.
    /// `None` means it was already recorded.
    pub fn insert_incident(
        &self,
        budget: &Budget,
        agent_id: Option<&AgentId>,
        kind: BudgetIncidentKind,
        month: &str,
        spend_e7: i64,
    ) -> Result<Option<BudgetIncident>> {
        let now = now_ms();
        let incident = BudgetIncident {
            id: IncidentId::new(),
            budget_id: budget.id.clone(),
            budget_scope: budget.scope,
            budget_agent_id: budget.agent_id.clone(),
            budget_team_id: budget.team_id.clone(),
            agent_id: agent_id.cloned(),
            kind,
            month: month.to_owned(),
            spend_e7,
            limit_e7: budget.limit_e7,
            reservation_e7: budget.reservation_e7,
            created_at: now,
        };
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO budget_incidents (id, budget_id, budget_scope, budget_agent_id,
                 budget_team_id, agent_id, kind, month, spend_e7, limit_e7, reservation_e7,
                 created_at)
             VALUES (?1, ?2, ?3, ?4, ?12, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                incident.id.as_str(),
                budget.id.as_str(),
                enum_str(&budget.scope),
                budget.agent_id.as_ref().map(AgentId::as_str),
                agent_id.map(AgentId::as_str),
                enum_str(&kind),
                month,
                spend_e7,
                budget.limit_e7,
                budget.reservation_e7,
                now,
                budget.team_id.as_ref().map(TeamId::as_str),
            ],
        );
        match inserted {
            Ok(1) => {}
            Ok(_) => return Ok(None),
            Err(error) if unique_constraint(&error) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, 'system', 'budget.incident', 'budget', ?2, ?3, ?4)",
            params![
                zerohead_core::ActivityId::new().as_str(),
                budget.id.as_str(),
                serde_json::json!({
                    "incident_id": incident.id,
                    "budget_scope": budget.scope,
                    "budget_agent_id": budget.agent_id,
                    "budget_team_id": budget.team_id,
                    "kind": kind,
                    "month": month,
                    "agent_id": agent_id,
                    "spend_e7": spend_e7,
                    "limit_e7": budget.limit_e7,
                    "reservation_e7": budget.reservation_e7,
                })
                .to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        Ok(Some(incident))
    }

    /// Forgets this budget's incidents for `month`, so crossing a new limit raises new ones.
    pub fn clear_incidents(&self, budget_id: &BudgetId, month: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM budget_incidents WHERE budget_id = ?1 AND month = ?2",
            params![budget_id.as_str(), month],
        )?;
        Ok(())
    }

    pub fn list_incidents(&self) -> Result<Vec<BudgetIncident>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM budget_incidents ORDER BY id")?;
        let incidents = statement.query_map([], incident_from_row)?;
        Ok(incidents.collect::<rusqlite::Result<_>>()?)
    }

    /// Newest first, paged with `before` (strictly older incident ID). Returns the page and the
    /// cursor for the next older page when more rows exist.
    pub fn list_incidents_page(
        &self,
        limit: u32,
        before: Option<&IncidentId>,
    ) -> Result<(Vec<BudgetIncident>, Option<IncidentId>)> {
        let page_size = limit as usize;
        let fetch = i64::from(limit) + 1;
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM budget_incidents
             WHERE (?1 IS NULL OR id < ?1)
             ORDER BY id DESC
             LIMIT ?2",
        )?;
        let rows = statement.query_map(
            params![before.map(IncidentId::as_str), fetch],
            incident_from_row,
        )?;
        let mut incidents: Vec<BudgetIncident> = rows.collect::<rusqlite::Result<_>>()?;
        let next_before = if incidents.len() > page_size {
            incidents.truncate(page_size);
            incidents.last().map(|incident| incident.id.clone())
        } else {
            None
        };
        Ok((incidents, next_before))
    }

    /// Writes the hold columns together. The caller publishes `agent.updated` when they change.
    pub fn set_agent_holds(
        &self,
        id: &AgentId,
        budget_blocked: bool,
        usage_limited_until: Option<i64>,
        hold_reason: Option<&str>,
        holds: &[AgentHold],
    ) -> Result<zerohead_core::Agent> {
        let holds_json = serde_json::json!(holds).to_string();
        let updated = self.conn().execute(
            "UPDATE agents SET budget_blocked = ?2, usage_limited_until = ?3, hold_reason = ?4,
                 holds = ?5, updated_at = ?6
             WHERE id = ?1",
            params![
                id.as_str(),
                i64::from(budget_blocked),
                usage_limited_until,
                hold_reason,
                holds_json,
                now_ms(),
            ],
        )?;
        if updated != 1 {
            return Err(StoreError::NotFound(format!("agent {id}")));
        }
        self.get_agent(id)
    }
}

fn get_budget(conn: &Connection, id: &BudgetId) -> Result<Budget> {
    conn.query_row(
        "SELECT * FROM budgets WHERE id = ?1",
        [id.as_str()],
        budget_from_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("budget {id}")))
}

fn check_budget_scope(
    conn: &Connection,
    caller: &AgentId,
    scope: BudgetScope,
    agent_id: Option<&AgentId>,
    team_id: Option<&TeamId>,
) -> Result<()> {
    let reach = super::teams::full_control_reach(conn, caller)?;
    match (scope, agent_id, team_id) {
        (BudgetScope::Agent, Some(agent_id), None) => {
            super::teams::require_subordinate(&reach, agent_id)
        }
        (BudgetScope::Team, None, Some(team_id)) if reach.has_team(team_id) => Ok(()),
        (BudgetScope::Team, None, Some(team_id)) => Err(StoreError::Invalid(format!(
            "team {team_id} is not below you"
        ))),
        _ => Err(StoreError::Invalid(
            "only budgets for agents or teams below you can be changed here".into(),
        )),
    }
}

fn budget_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Budget> {
    let scope: String = row.get("scope")?;
    Ok(Budget {
        id: row.get::<_, String>("id")?.into(),
        scope: parse_enum(&scope).ok_or_else(|| bad_value("scope", &scope))?,
        agent_id: get_opt_id(row, "agent_id")?,
        team_id: get_opt_id(row, "team_id")?,
        limit_e7: row.get("limit_e7")?,
        warn_percent: row.get("warn_percent")?,
        hard_stop: row.get::<_, i64>("hard_stop")? != 0,
        reservation_e7: row.get("reservation_e7")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn incident_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BudgetIncident> {
    let scope: String = row.get("budget_scope")?;
    let kind: String = row.get("kind")?;
    Ok(BudgetIncident {
        id: row.get::<_, String>("id")?.into(),
        budget_id: row.get::<_, String>("budget_id")?.into(),
        budget_scope: parse_enum(&scope).ok_or_else(|| bad_value("budget_scope", &scope))?,
        budget_agent_id: get_opt_id(row, "budget_agent_id")?,
        budget_team_id: get_opt_id(row, "budget_team_id")?,
        agent_id: get_opt_id(row, "agent_id")?,
        kind: parse_enum(&kind).ok_or_else(|| bad_value("kind", &kind))?,
        month: row.get("month")?,
        spend_e7: row.get("spend_e7")?,
        limit_e7: row.get("limit_e7")?,
        reservation_e7: row.get("reservation_e7")?,
        created_at: row.get("created_at")?,
    })
}

pub(super) fn unique_constraint(error: &rusqlite::Error) -> bool {
    // 2067 is SQLITE_CONSTRAINT_UNIQUE, 1555 is SQLITE_CONSTRAINT_PRIMARYKEY.
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if code.extended_code == 2067 || code.extended_code == 1555
    )
}
