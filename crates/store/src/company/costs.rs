//! One row per `Usage` event. A null `cost_e7` is unpriced and is not treated as zero.

use rusqlite::{TransactionBehavior, params};
use zerohead_core::{
    AdapterKind, AgentId, CostGroup, CostId, CostSummaryRow, RunId, TaskCostRow, TaskId, enum_str,
    now_ms,
};

use super::CompanyDb;
use crate::Result;
use crate::db::{get_id, get_opt_id};

/// `YYYY-MM-DD` for a UTC day's start in Unix ms, the same shape `strftime` gives the costs query.
fn format_utc_day(day_ms: i64) -> String {
    let days = day_ms.div_euclid(86_400_000);
    let (year, month, day) = days_to_civil(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days` (the engine keeps its own copy; this is the store's, so a
/// day label never needs a date library here).
fn days_to_civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year_of_era = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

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

/// Cumulative usage and pricing counts for one task, agent, or company across runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntityCostTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_e7: i64,
    pub priced_count: u64,
    pub unpriced_count: u64,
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
    /// is never missed or counted twice. `agents` limits both to those agents; without it they
    /// cover the whole company.
    pub fn budget_position(
        &self,
        agents: Option<&[AgentId]>,
        from: i64,
        to: i64,
    ) -> Result<BudgetPosition> {
        let agents = agents.map(|ids| {
            serde_json::Value::from(ids.iter().map(AgentId::as_str).collect::<Vec<_>>()).to_string()
        });
        let (spend_e7, unsettled_runs) = self.conn().query_row(
            "SELECT
                 (SELECT COALESCE(SUM(cost_e7), 0) FROM costs
                   WHERE created_at >= ?1 AND created_at < ?2
                     AND (?3 IS NULL OR agent_id IN (SELECT value FROM json_each(?3)))),
                 (SELECT COUNT(*) FROM runs
                   WHERE status IN ('queued', 'running')
                     AND (?3 IS NULL OR agent_id IN (SELECT value FROM json_each(?3)))
                     AND NOT EXISTS (SELECT 1 FROM costs
                                      WHERE costs.run_id = runs.id AND costs.cost_e7 IS NOT NULL))",
            params![from, to, agents],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(BudgetPosition {
            spend_e7,
            unsettled_runs,
        })
    }

    /// What each task has cost, over all its runs and all time: the priced rows added up, and
    /// whether any usage of the task has no price (a report without one, or an estimate charged
    /// to a run that ended without a report). A task with no cost row has no row here, and a
    /// task with no priced row has `cost_e7: None`, never 0.
    pub fn task_costs(&self) -> Result<Vec<TaskCostRow>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT runs.task_id,
                    SUM(CASE WHEN costs.estimate = 0 THEN costs.cost_e7 END),
                    MAX(costs.estimate = 1 OR costs.cost_e7 IS NULL)
             FROM costs JOIN runs ON runs.id = costs.run_id
             WHERE runs.task_id IS NOT NULL
             GROUP BY runs.task_id
             ORDER BY runs.task_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(TaskCostRow {
                task_id: get_id(row, "task_id")?,
                cost_e7: row.get(1)?,
                unpriced: row.get::<_, i64>(2)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Cumulative tokens, priced/estimated cost, and priced/unpriced row counts for one task,
    /// one agent, or the whole company across all runs.
    pub fn entity_cost_totals(
        &self,
        task_id: Option<&TaskId>,
        agent_id: Option<&AgentId>,
    ) -> Result<EntityCostTotals> {
        let conn = self.conn();
        let (inp, out, cost, priced, unpriced): (i64, i64, i64, i64, i64) =
            if let Some(tid) = task_id {
                conn.query_row(
                    "SELECT COALESCE(SUM(c.input_tokens), 0),
                            COALESCE(SUM(c.output_tokens), 0),
                            COALESCE(SUM(c.cost_e7), 0),
                            COALESCE(SUM(CASE WHEN c.cost_e7 IS NOT NULL THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN c.cost_e7 IS NULL THEN 1 ELSE 0 END), 0)
                     FROM costs c
                     JOIN runs r ON r.id = c.run_id
                     WHERE r.task_id = ?1",
                    params![tid.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?
            } else if let Some(aid) = agent_id {
                conn.query_row(
                    "SELECT COALESCE(SUM(input_tokens), 0),
                            COALESCE(SUM(output_tokens), 0),
                            COALESCE(SUM(cost_e7), 0),
                            COALESCE(SUM(CASE WHEN cost_e7 IS NOT NULL THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN 1 ELSE 0 END), 0)
                     FROM costs
                     WHERE agent_id = ?1",
                    params![aid.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?
            } else {
                conn.query_row(
                    "SELECT COALESCE(SUM(input_tokens), 0),
                            COALESCE(SUM(output_tokens), 0),
                            COALESCE(SUM(cost_e7), 0),
                            COALESCE(SUM(CASE WHEN cost_e7 IS NOT NULL THEN 1 ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN cost_e7 IS NULL THEN 1 ELSE 0 END), 0)
                     FROM costs",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?
            };
        Ok(EntityCostTotals {
            input_tokens: inp.max(0) as u64,
            output_tokens: out.max(0) as u64,
            cost_e7: cost,
            priced_count: priced.max(0) as u64,
            unpriced_count: unpriced.max(0) as u64,
        })
    }

    /// Spend per UTC day for one agent over the last `days` complete days, oldest first
    /// (zero for a day with no rows in it), the same spend budgets count (priced and estimated;
    /// unpriced never is), so a spike can be compared with its own recent average.
    pub fn daily_cost_history(
        &self,
        agent_id: &AgentId,
        days: u32,
        now: i64,
    ) -> Result<Vec<(String, i64)>> {
        let day_start = now.div_euclid(86_400_000) * 86_400_000;
        let window_start = day_start - i64::from(days) * 86_400_000;
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT strftime('%Y-%m-%d', created_at / 1000, 'unixepoch') AS day,
                    COALESCE(SUM(cost_e7), 0)
             FROM costs
             WHERE agent_id = ?1 AND created_at >= ?2 AND created_at < ?3
             GROUP BY day",
        )?;
        let rows = statement
            .query_map(params![agent_id.as_str(), window_start, day_start], |row| {
                Ok((row.get::<_, String>("day")?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let by_day: std::collections::HashMap<String, i64> = rows.into_iter().collect();
        // One entry per complete day, oldest first, zero where nothing was priced.
        let mut out = Vec::with_capacity(days as usize);
        for offset in (1..=days).rev() {
            let day_ms = day_start - i64::from(offset) * 86_400_000;
            let day = format_utc_day(day_ms);
            let spend = *by_day.get(&day).unwrap_or(&0);
            out.push((day, spend));
        }
        Ok(out)
    }

    /// Spend for one agent so far on `now`'s UTC day, from the day's start until `now` (the day
    /// being read). Priced rows and estimates count like budgets count them; unpriced usage never
    /// does.
    pub fn today_priced_spend(&self, agent_id: &AgentId, now: i64) -> Result<i64> {
        let day_start = now.div_euclid(86_400_000) * 86_400_000;
        let conn = self.conn();
        let spend: Option<i64> = conn.query_row(
            "SELECT SUM(CASE WHEN cost_e7 IS NOT NULL THEN cost_e7 END)
             FROM costs
             WHERE agent_id = ?1 AND created_at >= ?2 AND created_at <= ?3",
            params![agent_id.as_str(), day_start, now],
            |row| row.get(0),
        )?;
        Ok(spend.unwrap_or(0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunFinish;
    use crate::company::tasks::tests::new_task;
    use crate::company::tests::{company_db, new_agent};
    use zerohead_core::{AdapterKind, RunStatus, WakeReason};

    /// 2026-01-15 12:00 UTC: a day the history window and today can be pinned to.
    const NOW: i64 = 1_768_478_400_000;

    fn spend_on(db: &super::super::CompanyDb, agent: &AgentId, day: i64, cost_e7: Option<i64>) {
        let task = db.create_task(new_task("costs", Some(agent))).unwrap();
        db.add_wakeup(agent, Some(&task.id), WakeReason::Manual)
            .unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.finish_run(
            &run.id,
            RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: Some("done".into()),
            },
        )
        .unwrap();
        db.insert_cost(&NewCost {
            run_id: &run.id,
            agent_id: agent,
            adapter: AdapterKind::ClaudeCode,
            model: None,
            input_tokens: 10,
            output_tokens: 5,
            cost_e7,
        })
        .unwrap();
        db.conn()
            .execute(
                "UPDATE costs SET created_at = ?1 WHERE run_id = ?2",
                params![day, run.id.as_str()],
            )
            .unwrap();
    }

    #[test]
    fn daily_history_is_zero_filled_oldest_first_and_ignores_unpriced_rows() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let day = |offset: i64| NOW - offset * 86_400_000;
        // Three priced history days ($1, $2, $3), plus unpriced rows that must be ignored.
        for (offset, cost) in [(7, 10_000_000), (5, 20_000_000), (1, 30_000_000)] {
            spend_on(&db, &agent.id, day(offset), Some(cost));
        }
        spend_on(&db, &agent.id, day(3), Some(5_000_000)); // $0.50 priced
        spend_on(&db, &agent.id, day(3), None); // unpriced on the same day
        spend_on(&db, &agent.id, day(2), None); // unpriced-only day stays 0

        let history = db.daily_cost_history(&agent.id, 7, NOW).unwrap();
        assert_eq!(history.len(), 7);
        assert_eq!(history[0], (format_utc_day(day(7)), 10_000_000));
        assert_eq!(history[1], (format_utc_day(day(6)), 0));
        assert_eq!(history[2], (format_utc_day(day(5)), 20_000_000));
        assert_eq!(history[4], (format_utc_day(day(3)), 5_000_000));
        assert_eq!(history[5], (format_utc_day(day(2)), 0));
        assert_eq!(history[6], (format_utc_day(day(1)), 30_000_000));
        // Oldest first, and every label is a complete day before today.
        assert!(history[0].0 < history[6].0);
        assert!(history.iter().all(|(label, _)| label.len() == 10));
    }

    #[test]
    fn today_priced_spend_counts_estimates_but_never_unpriced_usage() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        assert_eq!(db.today_priced_spend(&agent.id, NOW).unwrap(), 0);

        let run_for = |title: &str| {
            let task = db.create_task(new_task(title, Some(&agent.id))).unwrap();
            db.add_wakeup(&agent.id, Some(&task.id), WakeReason::Manual)
                .unwrap();
            let wakeup = db.pending_wakeups().unwrap().remove(0);
            let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
            db.finish_run(
                &run.id,
                RunFinish {
                    status: RunStatus::Succeeded,
                    exit_code: Some(0),
                    error: None,
                    result_text: Some("done".into()),
                },
            )
            .unwrap();
            run
        };

        // Priced today: $1.50 (15_000_000 e7).
        spend_on(&db, &agent.id, NOW - 3_600_000, Some(15_000_000));
        // Priced at exact `NOW` timestamp: $0.25 (2_500_000 e7) — inclusive upper bound.
        spend_on(&db, &agent.id, NOW, Some(2_500_000));
        // Unpriced today: never counted.
        spend_on(&db, &agent.id, NOW - 2_000_000, None);
        // An estimate on a run with no usage report counts like priced spend ($0.50).
        let estimated = run_for("estimated");
        db.insert_estimate_if_unreported(&NewEstimate {
            run_id: &estimated.id,
            agent_id: &agent.id,
            adapter: AdapterKind::ClaudeCode,
            model: None,
            cost_e7: 5_000_000,
        })
        .unwrap();
        db.conn()
            .execute(
                "UPDATE costs SET created_at = ?1 WHERE run_id = ?2",
                params![NOW - 1_800_000, estimated.id.as_str()],
            )
            .unwrap();

        assert_eq!(db.today_priced_spend(&agent.id, NOW).unwrap(), 22_500_000);
        // Yesterday is not in today's figure.
        assert_eq!(
            db.today_priced_spend(&agent.id, NOW - 86_400_000).unwrap(),
            0
        );
    }
}
