//! Monthly dollar budgets and cost records.
//!
//! A check that cannot be made refuses the run. Unpriced usage never counts toward a budget.

use zerohead_core::{
    Agent, AgentId, Budget, BudgetId, BudgetIncidentKind, BudgetScope, BudgetsSetParams, CompanyId,
    CostSummaryRow, CostsSummaryParams, DEFAULT_RESERVATION_E7, Event, RunId,
};
use zerohead_store::CompanyDb;

use crate::{Engine, EngineError, Result, lock};

const DAY_MS: i64 = 86_400_000;

/// UTC month containing `at`: `(YYYY-MM, start inclusive, end exclusive)` in Unix milliseconds.
pub(super) fn month_bounds(at: i64) -> (String, i64, i64) {
    let days = at.div_euclid(DAY_MS);
    let (year, month, _) = civil_from_days(days);
    let start = days_from_civil(year, month, 1) * DAY_MS;
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = days_from_civil(next_year, next_month, 1) * DAY_MS;
    (format!("{year:04}-{month:02}"), start, end)
}

/// `YYYY-MM-DD HH:MM:SS UTC`.
pub(super) fn format_utc(ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let (year, month, day) = civil_from_days(days);
    let time = ms.rem_euclid(DAY_MS);
    let hour = time / 3_600_000;
    let minute = (time % 3_600_000) / 60_000;
    let second = (time % 60_000) / 1_000;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// Howard Hinnant's `civil_from_days`. `z` is a Unix day.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year_of_era = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year_of_era + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400) as u32;
    let month_offset = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * month_offset + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + i64::from(doe) - 719_468
}

fn model_name(config: &serde_json::Value) -> Option<&str> {
    config
        .get("model")
        .and_then(|value| value.as_str())
        .filter(|model| !model.is_empty())
}

fn as_i64_tokens(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

/// Tokens and price from one `Usage` event.
pub(super) struct UsageReport {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_e7: Option<i64>,
}

/// `true` when this budget refuses a new run: priced spend plus the reservation would pass the
/// limit, or the limit is already reached. A budget with hard stop off only warns.
fn start_refused(budget: &Budget, spend: i64) -> bool {
    let spend = i128::from(spend);
    let limit = i128::from(budget.limit_e7);
    let reservation = i128::from(budget.reservation_e7);
    budget.hard_stop && (spend + reservation > limit || spend >= limit)
}

fn warning_reached(budget: &Budget, spend: i64) -> bool {
    i128::from(spend) * 100 >= i128::from(budget.limit_e7) * i128::from(budget.warn_percent)
}

fn hold_reason(budget_blocked: bool, usage_limited: bool) -> Option<&'static str> {
    match (budget_blocked, usage_limited) {
        (true, true) => Some("monthly budget reached; subscription usage is full"),
        (true, false) => Some("monthly budget reached"),
        (false, true) => Some("subscription usage is full"),
        (false, false) => None,
    }
}

fn applicable<'a>(budgets: &'a [Budget], agent_id: &AgentId) -> impl Iterator<Item = &'a Budget> {
    budgets.iter().filter(move |budget| match budget.scope {
        BudgetScope::Company => true,
        BudgetScope::Agent => budget.agent_id.as_ref() == Some(agent_id),
    })
}

fn spend_for(
    db: &CompanyDb,
    budget: &Budget,
    agent_id: &AgentId,
    from: i64,
    to: i64,
) -> Result<i64> {
    let agent = match budget.scope {
        BudgetScope::Company => None,
        BudgetScope::Agent => Some(agent_id),
    };
    Ok(db.priced_spend(agent, from, to)?)
}

impl Engine {
    pub fn list_budgets(&self, company_id: &CompanyId) -> Result<Vec<Budget>> {
        Ok(self.inner.store.company(company_id)?.list_budgets()?)
    }

    pub fn set_budget(&self, company_id: &CompanyId, params: BudgetsSetParams) -> Result<Budget> {
        if params.limit_e7 < 0 {
            return Err(EngineError::Invalid("limit_e7 must be zero or more".into()));
        }
        let warn_percent = params.warn_percent.unwrap_or(80);
        if !(1..=100).contains(&warn_percent) {
            return Err(EngineError::Invalid(
                "warn_percent must be from 1 to 100".into(),
            ));
        }
        let hard_stop = params.hard_stop.unwrap_or(true);
        let reservation_e7 = params.reservation_e7.unwrap_or(DEFAULT_RESERVATION_E7);
        if reservation_e7 < 0 {
            return Err(EngineError::Invalid(
                "reservation_e7 must be zero or more".into(),
            ));
        }
        let db = self.inner.store.company(company_id)?;
        let agent_id = match params.scope {
            BudgetScope::Company => {
                if params.agent_id.is_some() {
                    return Err(EngineError::Invalid("a company budget has no agent".into()));
                }
                None
            }
            BudgetScope::Agent => {
                let agent_id = params
                    .agent_id
                    .as_ref()
                    .ok_or_else(|| EngineError::Invalid("an agent budget needs an agent".into()))?;
                db.get_agent(agent_id)?;
                Some(agent_id)
            }
        };
        let budget = db.upsert_budget(
            params.scope,
            agent_id,
            params.limit_e7,
            warn_percent,
            hard_stop,
            reservation_e7,
        )?;
        if let Err(error) = self.refresh_holds(company_id, &db, zerohead_core::now_ms()) {
            tracing::error!(%error, "could not refresh budget holds after saving a budget");
        }
        Ok(budget)
    }

    pub fn delete_budget(&self, company_id: &CompanyId, budget_id: &BudgetId) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        db.delete_budget(budget_id)?;
        if let Err(error) = self.refresh_holds(company_id, &db, zerohead_core::now_ms()) {
            tracing::error!(%error, "could not refresh budget holds after deleting a budget");
        }
        Ok(())
    }

    pub fn cost_summary(
        &self,
        company_id: &CompanyId,
        params: &CostsSummaryParams,
    ) -> Result<Vec<CostSummaryRow>> {
        let (_, start, end) = month_bounds(zerohead_core::now_ms());
        let from = params.from.unwrap_or(start);
        let to = params.to.unwrap_or(end);
        if from >= to {
            return Err(EngineError::Invalid("from must be earlier than to".into()));
        }
        Ok(self
            .inner
            .store
            .company(company_id)?
            .cost_summary(from, to, params.group_by)?)
    }

    /// `true` when every applicable budget currently refuses a new run.
    pub(super) fn budget_blocks_agent(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        now: i64,
    ) -> Result<bool> {
        let budgets = db.list_budgets()?;
        let (_, from, to) = month_bounds(now);
        for budget in applicable(&budgets, agent_id) {
            if start_refused(budget, spend_for(db, budget, agent_id, from, to)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Writes the three hold columns when they differ from `agent`, and publishes `agent.updated`
    /// only then.
    pub(super) fn apply_holds(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
        now: i64,
    ) -> Result<Agent> {
        let budget_blocked = self.budget_blocks_agent(db, &agent.id, now)?;
        let usage_limited_until = self.usage_hold_until(agent.adapter, now)?;
        let reason = hold_reason(budget_blocked, usage_limited_until.is_some());
        if agent.budget_blocked == budget_blocked
            && agent.usage_limited_until == usage_limited_until
            && agent.hold_reason.as_deref() == reason
        {
            return Ok(agent.clone());
        }
        let updated = db.set_agent_holds(&agent.id, budget_blocked, usage_limited_until, reason)?;
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: updated.clone(),
            },
        );
        Ok(updated)
    }

    fn refresh_holds(&self, company_id: &CompanyId, db: &CompanyDb, now: i64) -> Result<()> {
        for agent in db.list_agents()? {
            self.apply_holds(company_id, db, &agent, now)?;
        }
        Ok(())
    }

    /// One blocked incident per refusing budget, once per agent per month.
    pub(super) fn note_budget_blocks(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
        now: i64,
    ) -> Result<()> {
        let budgets = db.list_budgets()?;
        let (month, from, to) = month_bounds(now);
        for budget in applicable(&budgets, &agent.id) {
            if start_refused(budget, spend_for(db, budget, &agent.id, from, to)?) {
                self.record_incident(
                    company_id,
                    db,
                    budget,
                    Some(&agent.id),
                    BudgetIncidentKind::Blocked,
                    &month,
                )?;
            }
        }
        Ok(())
    }

    /// A `Usage` event: the run's totals, a cost row, then the budget checks. When the cost cannot
    /// be recorded the agent is blocked, and when even that fails nothing starts.
    pub(super) fn record_usage(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        run_id: &RunId,
        agent_id: &AgentId,
        (input_tokens, output_tokens, cost_e7): (u64, u64, Option<i64>),
    ) -> Result<()> {
        db.set_run_usage(
            run_id,
            as_i64_tokens(input_tokens),
            as_i64_tokens(output_tokens),
            cost_e7,
        )?;
        let usage = UsageReport {
            input_tokens,
            output_tokens,
            cost_e7,
        };
        if let Err(error) = self.note_usage(company_id, db, agent_id, run_id, usage) {
            tracing::error!(run = %run_id, %error, "could not record usage; blocking further runs");
            if let Err(block_error) = self.fail_closed_budget(company_id, db, agent_id) {
                tracing::error!(%block_error, "could not mark the agent budget-blocked");
                self.set_budget_fault();
            }
        }
        Ok(())
    }

    /// Stores one cost row, then warns or hard-stops. A failure here must not be treated as
    /// success: the caller blocks further runs, and a cost row that could not be written stops
    /// every run until the server restarts.
    pub(super) fn note_usage(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent_id: &AgentId,
        run_id: &RunId,
        usage: UsageReport,
    ) -> Result<()> {
        // Spend that cannot be recorded is spend nobody can count. Nothing starts until restart.
        let recorded = db.get_agent(agent_id).and_then(|agent| {
            let model = model_name(&agent.adapter_config).map(str::to_owned);
            db.insert_cost(&zerohead_store::NewCost {
                run_id,
                agent_id,
                adapter: agent.adapter,
                model: model.as_deref(),
                input_tokens: as_i64_tokens(usage.input_tokens),
                output_tokens: as_i64_tokens(usage.output_tokens),
                cost_e7: usage.cost_e7,
            })?;
            Ok(agent)
        });
        let agent = match recorded {
            Ok(agent) => agent,
            Err(error) => {
                self.set_budget_fault();
                return Err(error.into());
            }
        };
        if usage.cost_e7.is_none() {
            return Ok(());
        }
        if let Err(error) = self.evaluate_budgets(company_id, db, &agent) {
            tracing::error!(%error, agent = %agent_id, "could not evaluate budgets");
            self.fail_closed_budget(company_id, db, agent_id)?;
        }
        Ok(())
    }

    /// Marks the agent budget-blocked so nothing else starts. Sets the in-memory latch when the
    /// write itself fails; the caller does that.
    pub(super) fn fail_closed_budget(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent_id: &AgentId,
    ) -> Result<()> {
        let agent = db.get_agent(agent_id)?;
        let reason = hold_reason(true, agent.usage_limited_until.is_some());
        if agent.budget_blocked && agent.hold_reason.as_deref() == reason {
            return Ok(());
        }
        let updated = db.set_agent_holds(agent_id, true, agent.usage_limited_until, reason)?;
        self.publish(company_id, Event::AgentUpdated { agent: updated });
        Ok(())
    }

    /// The process-wide latch. `plan` starts nothing while this is set.
    pub(super) fn set_budget_fault(&self) {
        *lock(&self.inner.budget_fault) = true;
    }

    pub(super) fn budget_faulted(&self) -> bool {
        *lock(&self.inner.budget_fault)
    }

    fn evaluate_budgets(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
    ) -> Result<()> {
        let now = zerohead_core::now_ms();
        let budgets = db.list_budgets()?;
        let (month, from, to) = month_bounds(now);
        let mut hard_stopped = false;
        for budget in applicable(&budgets, &agent.id) {
            let spend = spend_for(db, budget, &agent.id, from, to)?;
            // Crossing the limit says more than crossing the warning line, so it says only that.
            let (kind, reached) =
                if budget.hard_stop && i128::from(spend) >= i128::from(budget.limit_e7) {
                    (BudgetIncidentKind::Stop, true)
                } else {
                    (BudgetIncidentKind::Warning, warning_reached(budget, spend))
                };
            if reached {
                self.record_incident(company_id, db, budget, Some(&agent.id), kind, &month)?;
            }
            hard_stopped |= kind == BudgetIncidentKind::Stop && reached;
        }
        if hard_stopped {
            self.fail_closed_budget(company_id, db, &agent.id)?;
        }
        Ok(())
    }

    fn record_incident(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        budget: &Budget,
        agent_id: Option<&AgentId>,
        kind: BudgetIncidentKind,
        month: &str,
    ) -> Result<bool> {
        match db.insert_incident(&budget.id, agent_id, kind, month)? {
            Some(incident) => {
                self.publish(company_id, Event::BudgetIncident { incident });
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_bounds_follow_utc_calendar_months() {
        let january = 1_767_225_600_000;
        let mid_january = 1_768_435_200_000;
        let february = 1_769_904_000_000;
        assert_eq!(month_bounds(january), ("2026-01".into(), january, february));
        assert_eq!(month_bounds(mid_january).0, "2026-01");
        assert_eq!(month_bounds(mid_january).1, january);
        assert_eq!(month_bounds(february).0, "2026-02");
        assert_eq!(month_bounds(february - 1).0, "2026-01");
        assert_eq!(format_utc(january), "2026-01-01 00:00:00 UTC");
    }

    #[test]
    fn december_ends_at_the_next_january_and_leap_days_count() {
        // 2027-12-31 23:59:59.999 UTC, then 2024-02-29 12:00 UTC.
        assert_eq!(
            month_bounds(1_830_297_599_999),
            ("2027-12".into(), 1_827_619_200_000, 1_830_297_600_000)
        );
        let (month, start, end) = month_bounds(1_709_208_000_000);
        assert_eq!(month, "2024-02");
        assert_eq!((end - start) / DAY_MS, 29);
    }
}
