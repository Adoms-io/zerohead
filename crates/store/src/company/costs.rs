//! One row per `Usage` event. A null `cost_e7` is unpriced and is not treated as zero.

use rusqlite::params;
use zerohead_core::{
    AdapterKind, AgentId, CostGroup, CostId, CostSummaryRow, RunId, enum_str, now_ms,
};

use super::CompanyDb;
use crate::db::get_opt_id;
use crate::Result;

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

    /// Priced spend in `[from, to)`. Unpriced rows are ignored. `agent_id` limits the sum to one
    /// agent; without it the sum is the whole company.
    pub fn priced_spend(&self, agent_id: Option<&AgentId>, from: i64, to: i64) -> Result<i64> {
        let spend = self.conn().query_row(
            "SELECT COALESCE(SUM(cost_e7), 0) FROM costs
             WHERE created_at >= ?1 AND created_at < ?2
               AND (?3 IS NULL OR agent_id = ?3)",
            params![from, to, agent_id.map(AgentId::as_str)],
            |row| row.get(0),
        )?;
        Ok(spend)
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
                        COALESCE(SUM(cost_e7), 0),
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
                        COALESCE(SUM(cost_e7), 0),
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
                unpriced_input_tokens: row.get(3)?,
                unpriced_output_tokens: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
