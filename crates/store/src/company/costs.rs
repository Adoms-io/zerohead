//! One row per `Usage` event. A null `cost_e7` is unpriced and is not treated as zero.

use rusqlite::{TransactionBehavior, params};
use zerohead_core::{
    AdapterKind, AgentId, CostGroup, CostId, CostSummaryRow, RunId, enum_str, now_ms,
};

use super::CompanyDb;
use crate::Result;
use crate::db::get_opt_id;

/// One `Usage` event to store. A null `cost_e7` is unpriced.
pub struct NewCost<'a> {
    pub run_id: &'a RunId,
    pub agent_id: &'a AgentId,
    pub adapter: AdapterKind,
    pub model: Option<&'a str>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_e7: Option<i64>,
}

/// What a run is charged when it ends without any usage report.
pub struct NewEstimate<'a> {
    pub run_id: &'a RunId,
    pub agent_id: &'a AgentId,
    pub adapter: AdapterKind,
    pub model: Option<&'a str>,
    pub cost_e7: i64,
}

/// Spend and unfinished runs at one moment, read together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetPosition {
    /// Priced and estimated spend in the month.
    pub spend_e7: i64,
    /// Runs that have been claimed and not finished, and whose cost has not been recorded.
    /// Each still holds its reservation.
    pub unsettled_runs: i64,
}

impl CompanyDb {
    pub fn insert_cost(&self, cost: &NewCost<'_>) -> Result<()> {
        self.conn().execute(
            "INSERT INTO costs (id, run_id, agent_id, adapter, model, input_tokens, output_tokens,
                 cost_e7, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                CostId::new().as_str(),
                cost.run_id.as_str(),
                cost.agent_id.as_str(),
                enum_str(&cost.adapter),
                cost.model,
                cost.input_tokens,
                cost.output_tokens,
                cost.cost_e7,
                now_ms(),
            ],
        )?;
        Ok(())
    }

    /// Charges `run_id` the estimate, unless the run already has any cost row (a usage report or
    /// an earlier estimate). `true` when a row was written. One transaction, so two callers cannot
    /// both write one, and the run's `estimated_cost_e7` stays in step with the cost row.
    pub fn insert_estimate_if_unreported(&self, estimate: &NewEstimate<'_>) -> Result<bool> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO costs (id, run_id, agent_id, adapter, model, input_tokens, output_tokens,
                 cost_e7, estimate, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, 0, 0, ?6, 1, ?7
             WHERE NOT EXISTS (SELECT 1 FROM costs WHERE run_id = ?2)",
            params![
                CostId::new().as_str(),
                estimate.run_id.as_str(),
                estimate.agent_id.as_str(),
                enum_str(&estimate.adapter),
                estimate.model,
                estimate.cost_e7,
                now,
            ],
        )?;
        if inserted == 1 {
            tx.execute(
                "UPDATE runs SET estimated_cost_e7 = ?2, updated_at = ?3 WHERE id = ?1",
                params![estimate.run_id.as_str(), estimate.cost_e7, now],
            )?;
        }
        tx.commit()?;
        Ok(inserted == 1)
    }

    /// Spend in `[from, to)` that counts toward a budget (priced and estimated; unpriced rows
    /// are ignored) and the unfinished runs, both in one statement so a cost recorded meanwhile
    /// is never missed or counted twice. `agent_id` limits both to one agent; without it they
    /// cover the whole company.
    pub fn budget_position(
        &self,
        agent_id: Option<&AgentId>,
        from: i64,
        to: i64,
    ) -> Result<BudgetPosition> {
        let (spend_e7, unsettled_runs) = self.conn().query_row(
            "SELECT
                 (SELECT COALESCE(SUM(cost_e7), 0) FROM costs
                   WHERE created_at >= ?1 AND created_at < ?2
                     AND (?3 IS NULL OR agent_id = ?3)),
                 (SELECT COUNT(*) FROM runs
                   WHERE status IN ('queued', 'running')
                     AND (?3 IS NULL OR agent_id = ?3)
                     AND NOT EXISTS (SELECT 1 FROM costs
                                      WHERE costs.run_id = runs.id AND costs.cost_e7 IS NOT NULL))",
            params![from, to, agent_id.map(AgentId::as_str)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(BudgetPosition {
            spend_e7,
            unsettled_runs,
        })
    }

    /// `to` is exclusive. Priced cost and unpriced tokens stay in separate columns.
    pub fn cost_summary(
        &self,
        from: i64,
        to: i64,
        group: CostGroup,
    ) -> Result<Vec<CostSummaryRow>> {
        let (sql, by_day) = match group {
            CostGroup::Agent => (
                "SELECT agent_id, NULL AS day,
                        COALESCE(SUM(CASE WHEN estimate = 0 THEN cost_e7 END), 0),
                        COALESCE(SUM(CASE WHEN estimate = 1 THEN cost_e7 END), 0),
                        COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN input_tokens ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN output_tokens ELSE 0 END), 0)
                 FROM costs
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY agent_id
                 ORDER BY agent_id",
                false,
            ),
            CostGroup::Day => (
                "SELECT NULL AS agent_id,
                        strftime('%Y-%m-%d', created_at / 1000, 'unixepoch') AS day,
                        COALESCE(SUM(CASE WHEN estimate = 0 THEN cost_e7 END), 0),
                        COALESCE(SUM(CASE WHEN estimate = 1 THEN cost_e7 END), 0),
                        COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN input_tokens ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN output_tokens ELSE 0 END), 0)
                 FROM costs
                 WHERE created_at >= ?1 AND created_at < ?2
                 GROUP BY day
                 ORDER BY day",
                true,
            ),
        };
        let conn = self.conn();
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map(params![from, to], |row| {
            Ok(CostSummaryRow {
                agent_id: if by_day {
                    None
                } else {
                    get_opt_id(row, "agent_id")?
                },
                day: if by_day { row.get("day")? } else { None },
                cost_e7: row.get(2)?,
                estimated_cost_e7: row.get(3)?,
                unpriced_input_tokens: row.get(4)?,
                unpriced_output_tokens: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
