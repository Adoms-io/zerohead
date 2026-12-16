//! Monthly dollar budgets, cost records and the spend fault.
//!
//! A check that cannot be made refuses the run. Unpriced usage never counts toward a budget.
//! A run that ends without any usage report is charged an estimate. Spend that cannot be recorded
//! is a fault: no run starts in that company until the owner acknowledges it.

use zerohead_core::{
    Actor, AdapterKind, Agent, AgentHold, AgentId, Budget, BudgetId, BudgetIncident,
    BudgetIncidentKind, BudgetScope, BudgetsSetParams, CompanyId, CostSummaryRow,
    CostsSummaryParams, DEFAULT_RESERVATION_E7, Event, IncidentId, RunId, SPEND_FAULT_HOLD_REASON,
    SpendFault, TaskCostRow,
};
use zerohead_store::{BudgetPosition, CompanyDb, NewCost, NewEstimate};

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
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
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

/// What a budget says about starting one more run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartCheck {
    Go,
    /// Spend alone leaves no room for this run: the agent is held and the owner is told.
    Blocked,
    /// Room for this run alone, but not while the runs already started each keep their
    /// reservation. The wakeup waits, with no hold and no notice, until one of them settles.
    Deferred,
}

/// A budget with hard stop off only warns, so it never holds a run.
fn judge(budget: &Budget, position: BudgetPosition) -> StartCheck {
    if !budget.hard_stop {
        return StartCheck::Go;
    }
    let spend = i128::from(position.spend_e7);
    let limit = i128::from(budget.limit_e7);
    let reservation = i128::from(budget.reservation_e7);
    if spend + reservation > limit || spend >= limit {
        StartCheck::Blocked
    } else if spend + reservation * (i128::from(position.unsettled_runs) + 1) > limit {
        StartCheck::Deferred
    } else {
        StartCheck::Go
    }
}

fn warning_reached(budget: &Budget, spend: i64) -> bool {
    i128::from(spend) * 100 >= i128::from(budget.limit_e7) * i128::from(budget.warn_percent)
}

fn hold_reason(
    fault: bool,
    budget_blocked: bool,
    budget_reserved: bool,
    usage_limited: bool,
    fallback_exhausted: bool,
    sandbox_required: bool,
) -> Option<String> {
    let mut reasons = Vec::new();
    if fault {
        reasons.push(SPEND_FAULT_HOLD_REASON);
    } else if budget_blocked {
        reasons.push("monthly budget reached");
    } else if budget_reserved {
        reasons.push("waiting for a running run to finish");
    }
    if fallback_exhausted {
        reasons.push("primary and fallback models are unavailable");
    } else if usage_limited {
        reasons.push("subscription usage is full");
    }
    if sandbox_required {
        reasons.push("sandbox required for low-trust agent");
    }
    (!reasons.is_empty()).then(|| reasons.join("; "))
}

/// The budgets that apply to an agent: the company's, its own, and those of the teams it is in
/// now. A team budget's people are read from the database; when they cannot be read this is an
/// error and the caller starts nothing.
fn applicable(db: &CompanyDb, budgets: &[Budget], agent_id: &AgentId) -> Result<Vec<Budget>> {
    let teams = if budgets.iter().any(|b| b.scope == BudgetScope::Team) {
        db.teams_of(&db.get_agent(agent_id)?)?
    } else {
        Vec::new()
    };
    Ok(budgets
        .iter()
        .filter(|budget| match budget.scope {
            BudgetScope::Company => true,
            BudgetScope::Agent => budget.agent_id.as_ref() == Some(agent_id),
            BudgetScope::Team => budget.team_id.as_ref().is_some_and(|t| teams.contains(t)),
        })
        .cloned()
        .collect())
}

/// Where a budget stands this month. A team budget counts the people in the team and in the
/// teams inside it as they are now.
fn position_of(db: &CompanyDb, budget: &Budget, from: i64, to: i64) -> Result<BudgetPosition> {
    match (budget.scope, &budget.agent_id, &budget.team_id) {
        (BudgetScope::Company, _, _) => Ok(db.budget_position(None, from, to)?),
        (BudgetScope::Agent, Some(agent), _) => {
            Ok(db.budget_position(Some(std::slice::from_ref(agent)), from, to)?)
        }
        (BudgetScope::Team, _, Some(team)) => {
            Ok(db.budget_position(Some(&db.team_people(team)?), from, to)?)
        }
        _ => Err(EngineError::Invalid(format!(
            "budget {} names nothing it covers",
            budget.id
        ))),
    }
}

fn fault_message() -> String {
    "spend could not be recorded for this company, so no run will start; \
     the owner must acknowledge the fault (budgets.acknowledge_fault)"
        .into()
}

impl Engine {
    pub fn list_budgets(&self, company_id: &CompanyId) -> Result<Vec<Budget>> {
        Ok(self.inner.store.company(company_id)?.list_budgets()?)
    }

    pub fn list_budget_incidents(
        &self,
        company_id: &CompanyId,
        limit: u32,
        before: Option<&IncidentId>,
    ) -> Result<(Vec<BudgetIncident>, Option<IncidentId>)> {
        Ok(self
            .inner
            .store
            .company(company_id)?
            .list_incidents_page(limit, before)?)
    }

    pub fn set_budget(&self, company_id: &CompanyId, params: BudgetsSetParams) -> Result<Budget> {
        self.set_budget_as(company_id, params, None)
    }

    pub fn set_budget_as(
        &self,
        company_id: &CompanyId,
        params: BudgetsSetParams,
        caller: Option<&AgentId>,
    ) -> Result<Budget> {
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
        let (agent_id, team_id) = match (params.scope, &params.agent_id, &params.team_id) {
            (BudgetScope::Company, None, None) => (None, None),
            (BudgetScope::Company, _, _) => {
                return Err(EngineError::Invalid(
                    "a company budget has no agent or team".into(),
                ));
            }
            (BudgetScope::Agent, Some(agent_id), None) => {
                db.get_working_agent(agent_id)?;
                (Some(agent_id), None)
            }
            (BudgetScope::Agent, _, _) => {
                return Err(EngineError::Invalid(
                    "an agent budget needs an agent and no team".into(),
                ));
            }
            (BudgetScope::Team, None, Some(team_id)) => {
                db.get_team(team_id)?;
                (None, Some(team_id))
            }
            (BudgetScope::Team, _, _) => {
                return Err(EngineError::Invalid(
                    "a team budget needs a team and no agent".into(),
                ));
            }
        };
        let before = db.list_budgets()?.into_iter().find(|budget| {
            budget.scope == params.scope
                && budget.agent_id.as_ref() == agent_id
                && budget.team_id.as_ref() == team_id
        });
        let budget = db.upsert_budget_as(
            params.scope,
            agent_id,
            team_id,
            params.limit_e7,
            warn_percent,
            hard_stop,
            reservation_e7,
            caller,
        )?;
        // Every device follows (API level 23).
        self.publish(
            company_id,
            Event::BudgetUpdated {
                budget: budget.clone(),
            },
        );
        // A new limit, warning point or hard-stop setting starts the month's notices over, so
        // crossing it is announced again.
        let now = zerohead_core::now_ms();
        let (month, from, to) = month_bounds(now);
        let changed = before.is_some_and(|before| {
            before.limit_e7 != budget.limit_e7
                || before.warn_percent != budget.warn_percent
                || before.hard_stop != budget.hard_stop
        });
        if changed {
            db.clear_incidents(&budget.id, &month)?;
        }
        // Setting a hard-stop limit at or below what is already spent announces the stop at once,
        // not only when the next run is refused.
        if budget.hard_stop {
            let position = position_of(&db, &budget, from, to)?;
            if i128::from(position.spend_e7) >= i128::from(budget.limit_e7) {
                self.record_incident(
                    company_id,
                    &db,
                    IncidentNote {
                        budget: &budget,
                        agent_id: budget.agent_id.as_ref(),
                        kind: BudgetIncidentKind::Stop,
                        month: &month,
                        spend_e7: position.spend_e7,
                    },
                )?;
            }
        }
        if let Err(error) = self.refresh_holds(company_id, &db, now) {
            tracing::error!(%error, "could not refresh budget holds after saving a budget");
        }
        Ok(budget)
    }

    pub fn delete_budget(&self, company_id: &CompanyId, budget_id: &BudgetId) -> Result<()> {
        self.delete_budget_as(company_id, budget_id, None)
    }

    pub fn delete_budget_as(
        &self,
        company_id: &CompanyId,
        budget_id: &BudgetId,
        caller: Option<&AgentId>,
    ) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        db.delete_budget_as(budget_id, caller)?;
        self.publish(
            company_id,
            Event::BudgetDeleted {
                budget_id: budget_id.clone(),
            },
        );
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

    /// What each task has cost so far (`costs.by_task`).
    pub fn task_costs(&self, company_id: &CompanyId) -> Result<Vec<TaskCostRow>> {
        Ok(self.inner.store.company(company_id)?.task_costs()?)
    }

    /// Each applicable budget, its position and what it says about starting one more run for `agent_id`.
    fn judgements(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        now: i64,
    ) -> Result<Vec<(Budget, BudgetPosition, StartCheck)>> {
        let budgets = db.list_budgets()?;
        let (_, from, to) = month_bounds(now);
        let mut judged = Vec::new();
        for budget in applicable(db, &budgets, agent_id)? {
            let position = position_of(db, &budget, from, to)?;
            let check = judge(&budget, position);
            judged.push((budget, position, check));
        }
        Ok(judged)
    }

    /// Whether one more run for the agent may start now. Runs already started keep their
    /// reservation until their cost is recorded or they end.
    pub(super) fn start_check(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        now: i64,
    ) -> Result<StartCheck> {
        let judged = self.judgements(db, agent_id, now)?;
        let mut result = StartCheck::Go;
        for (_, _, check) in judged {
            match check {
                StartCheck::Blocked => return Ok(StartCheck::Blocked),
                StartCheck::Deferred => result = StartCheck::Deferred,
                StartCheck::Go => {}
            }
        }
        Ok(result)
    }

    /// `true` when some applicable budget refuses a new run, counting recorded spend and this
    /// run's reservation but not other runs.
    pub(super) fn budget_blocks_agent(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        now: i64,
    ) -> Result<bool> {
        Ok(self
            .judgements(db, agent_id, now)?
            .iter()
            .any(|(_, _, check)| *check == StartCheck::Blocked))
    }

    /// Fail-closed check for `low_trust_requires_sandbox` (`plan/34` §4.2).
    /// Returns `true` when the agent is low-trust, the company requires sandboxes (or settings
    /// cannot be read), and the task has no project or a `Local` project.
    pub(super) fn sandbox_required_for_task(
        &self,
        db: &CompanyDb,
        agent: &Agent,
        task: Option<&zerohead_core::Task>,
    ) -> bool {
        if agent.trust != zerohead_core::AgentTrust::Low {
            return false;
        }
        let requires_sandbox = match db.company_settings() {
            Ok(s) => s.low_trust_requires_sandbox,
            Err(error) => {
                tracing::error!(
                    agent = %agent.id,
                    %error,
                    "could not read company settings for sandbox policy; failing closed"
                );
                true
            }
        };
        if !requires_sandbox {
            return false;
        }
        let sandboxed = task
            .and_then(|t| t.project_id.as_ref())
            .and_then(|pid| db.get_project(pid).ok())
            .is_some_and(|p| p.sandbox_mode != zerohead_core::SandboxMode::Local);
        !sandboxed
    }

    /// Writes the hold columns when they differ from `agent`, and publishes `agent.updated`
    /// only then.
    pub(super) fn apply_holds(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
        now: i64,
    ) -> Result<Agent> {
        let fault = self.fault_in(company_id, db)?.is_some();
        let usage_hold = self.usage_hold(agent.adapter, now)?;
        let settings = db.company_settings()?;
        let has_chain = !crate::fallback::effective_chain(agent, &settings).is_empty();
        let mut usage_limited_until = usage_hold.as_ref().map(|(_, until)| *until);
        let mut holds = Vec::new();
        let mut budget_blocked = false;
        if fault {
            budget_blocked = true;
            holds.push(AgentHold::SpendFault);
        } else {
            let has_active = db.has_active_run(&agent.id)?;
            for (budget, _, check) in self.judgements(db, &agent.id, now)? {
                match check {
                    StartCheck::Blocked => {
                        budget_blocked = true;
                        holds.push(AgentHold::BudgetReached {
                            budget_id: budget.id,
                            scope: budget.scope,
                        });
                    }
                    StartCheck::Deferred if !has_active => {
                        holds.push(AgentHold::BudgetReserved {
                            budget_id: budget.id,
                            scope: budget.scope,
                        });
                    }
                    StartCheck::Deferred | StartCheck::Go => {}
                }
            }
        }
        let mut fallback_exhausted = false;
        if has_chain {
            match self.resolve_target(db, agent, None, &[], now)? {
                crate::fallback::Resolution::Use(_) => {
                    // Primary or an available fallback can cover; do not hold on usage window.
                    usage_limited_until = None;
                }
                crate::fallback::Resolution::HoldUntil {
                    earliest_retry_at,
                    reasons,
                } => {
                    usage_limited_until = Some(earliest_retry_at);
                    fallback_exhausted = true;
                    holds.push(AgentHold::FallbackExhausted {
                        earliest_retry_at,
                        reasons,
                    });
                }
                crate::fallback::Resolution::PrimaryBlocked
                | crate::fallback::Resolution::Exhausted => {
                    if let Some((label, resets_at)) = usage_hold {
                        holds.push(AgentHold::UsageExhausted {
                            adapter: agent.adapter,
                            label,
                            resets_at,
                        });
                    }
                }
            }
        } else if let Some((label, resets_at)) = usage_hold {
            holds.push(AgentHold::UsageExhausted {
                adapter: agent.adapter,
                label,
                resets_at,
            });
        } else if crate::fallback::is_harness_adapter(agent.adapter) {
            let cooldowns = self.inner.store.list_adapter_cooldowns(now)?;
            let primary_model_key = crate::fallback::model_key_from_config(&agent.adapter_config);
            let primary_is_openrouter =
                crate::openrouter::uses_openrouter(agent.adapter, &agent.adapter_config);
            if let Some(cd) = crate::fallback::cooldown_covering(
                &cooldowns,
                agent.adapter,
                &primary_model_key,
                primary_is_openrouter,
                now,
            ) {
                let why = match cd.reason {
                    zerohead_core::FallbackReason::AuthExpired => "is signed out",
                    zerohead_core::FallbackReason::QuotaOverloaded => "is rate-limited",
                    zerohead_core::FallbackReason::UsageWindow => "usage window is full",
                };
                usage_limited_until = Some(cd.until_at);
                fallback_exhausted = true;
                holds.push(AgentHold::FallbackExhausted {
                    earliest_retry_at: cd.until_at,
                    reasons: vec![format!(
                        "{} {why}",
                        crate::fallback::adapter_display_name(agent.adapter)
                    )],
                });
            }
        }
        let sandbox_required = if agent.trust == zerohead_core::AgentTrust::Low
            && settings.low_trust_requires_sandbox
        {
            let projects = db.list_projects()?;
            let is_sandboxed_project = |pid: Option<&zerohead_core::ProjectId>| {
                pid.and_then(|id| projects.iter().find(|p| &p.id == id))
                    .is_some_and(|p| p.sandbox_mode != zerohead_core::SandboxMode::Local)
            };
            let tasks = db.list_tasks(&zerohead_store::TaskFilter {
                assignee_agent_id: Some(agent.id.clone()),
                ..Default::default()
            })?;
            let open_tasks: Vec<_> = tasks
                .iter()
                .filter(|t| {
                    matches!(
                        t.status,
                        zerohead_core::TaskStatus::Todo | zerohead_core::TaskStatus::InProgress
                    )
                })
                .collect();
            if open_tasks.is_empty() {
                !projects
                    .iter()
                    .any(|p| p.sandbox_mode != zerohead_core::SandboxMode::Local)
            } else {
                open_tasks
                    .iter()
                    .any(|t| !is_sandboxed_project(t.project_id.as_ref()))
            }
        } else {
            false
        };
        if sandbox_required {
            holds.push(AgentHold::SandboxRequired);
        }
        let budget_reserved = !budget_blocked
            && holds
                .iter()
                .any(|hold| matches!(hold, AgentHold::BudgetReserved { .. }));
        let reason = hold_reason(
            fault,
            budget_blocked,
            budget_reserved,
            usage_limited_until.is_some(),
            fallback_exhausted,
            sandbox_required,
        );
        if agent.budget_blocked == budget_blocked
            && agent.usage_limited_until == usage_limited_until
            && agent.hold_reason == reason
            && agent.holds == holds
        {
            return Ok(agent.clone());
        }
        let updated = db.set_agent_holds(
            &agent.id,
            budget_blocked,
            usage_limited_until,
            reason.as_deref(),
            &holds,
        )?;
        self.publish(
            company_id,
            Event::AgentUpdated {
                agent: updated.clone(),
            },
        );
        Ok(updated)
    }

    pub(super) fn refresh_holds(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        now: i64,
    ) -> Result<()> {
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
        let (month, _, _) = month_bounds(now);
        for (budget, position, check) in self.judgements(db, &agent.id, now)? {
            if check == StartCheck::Blocked {
                self.record_incident(
                    company_id,
                    db,
                    IncidentNote {
                        budget: &budget,
                        agent_id: Some(&agent.id),
                        kind: BudgetIncidentKind::Blocked,
                        month: &month,
                        spend_e7: position.spend_e7,
                    },
                )?;
            }
        }
        Ok(())
    }

    /// A `Usage` event. The cost record is written first and nothing here returns early: every
    /// failure ends in a spend fault, so spend that was reported is never lost without a trace.
    /// Attributes spend to the run's actual `(effective_adapter, effective_model)` (`plan/32`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_usage(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        run_id: &RunId,
        agent_id: &AgentId,
        effective_adapter: AdapterKind,
        effective_model: Option<&str>,
        (input_tokens, output_tokens, cost_e7): (u64, u64, Option<i64>),
    ) {
        // A negative price is not a price, and it must never lower spend.
        let cost_e7 = match cost_e7 {
            Some(cost) if cost < 0 => {
                tracing::warn!(run = %run_id, cost, "ignoring a negative price in a usage report");
                None
            }
            other => other,
        };
        let mut failure = None;
        let stored = db.get_agent(agent_id).and_then(|agent| {
            let model = effective_model
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    (effective_adapter == agent.adapter)
                        .then(|| model_name(&agent.adapter_config).map(str::to_owned))
                        .flatten()
                });
            db.insert_cost(&NewCost {
                run_id,
                agent_id,
                adapter: effective_adapter,
                model: model.as_deref(),
                input_tokens: as_i64_tokens(input_tokens),
                output_tokens: as_i64_tokens(output_tokens),
                cost_e7,
            })?;
            Ok(agent)
        });
        let agent = match stored {
            Ok(agent) => Some(agent),
            Err(error) => {
                tracing::error!(run = %run_id, %error, "could not record a cost");
                failure = Some(format!(
                    "could not record the cost of run {run_id}: {error}"
                ));
                None
            }
        };
        if let Err(error) = db.set_run_usage(
            run_id,
            as_i64_tokens(input_tokens),
            as_i64_tokens(output_tokens),
            cost_e7,
        ) {
            tracing::error!(run = %run_id, %error, "could not update a run's usage totals");
            failure.get_or_insert_with(|| {
                format!("could not update the usage totals of run {run_id}: {error}")
            });
        }
        if let (Some(agent), Some(_)) = (&agent, cost_e7)
            && let Err(detail) = self.check_after_spend(company_id, db, agent)
        {
            failure.get_or_insert(detail);
        }
        if let Some(detail) = failure {
            self.raise_spend_fault(company_id, db, Some(run_id), detail);
        }
    }

    /// Warns or hard-stops after spend was recorded. When that cannot be done the agent is held,
    /// and when even that cannot be done the caller raises a fault.
    fn check_after_spend(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
    ) -> std::result::Result<(), String> {
        if let Err(error) = self.evaluate_budgets(company_id, db, agent) {
            tracing::error!(%error, agent = %agent.id, "could not evaluate budgets");
            self.fail_closed_budget(company_id, db, &agent.id)
                .map_err(|block| {
                    format!(
                        "could not evaluate budgets ({error}) or hold agent {} ({block})",
                        agent.id
                    )
                })?;
        }
        Ok(())
    }

    /// A run that ended (or was lost in a crash) without any usage report is charged the largest
    /// reservation among the budgets that apply to it, marked as an estimate. Without a budget,
    /// or with a reservation of zero, nothing is written. A run that already has any cost row,
    /// including one reported without a price, is left as it is. At most one estimate per run.
    pub(super) fn estimate_unreported(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        run_id: &RunId,
        agent_id: &AgentId,
        effective_adapter: Option<AdapterKind>,
        effective_model: Option<&str>,
    ) {
        let written = (|| -> Result<Option<Agent>> {
            let agent = db.get_agent(agent_id)?;
            let budgets = db.list_budgets()?;
            let Some(reservation) = applicable(db, &budgets, agent_id)?
                .iter()
                .map(|budget| budget.reservation_e7)
                .max()
                .filter(|reservation| *reservation > 0)
            else {
                return Ok(None);
            };
            let adapter = effective_adapter.unwrap_or(agent.adapter);
            let model = effective_model
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    (adapter == agent.adapter)
                        .then(|| model_name(&agent.adapter_config).map(str::to_owned))
                        .flatten()
                });
            let inserted = db.insert_estimate_if_unreported(&NewEstimate {
                run_id,
                agent_id,
                adapter,
                model: model.as_deref(),
                cost_e7: reservation,
            })?;
            Ok(inserted.then_some(agent))
        })();
        match written {
            Ok(Some(agent)) => {
                if let Err(detail) = self.check_after_spend(company_id, db, &agent) {
                    self.raise_spend_fault(company_id, db, Some(run_id), detail);
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::error!(run = %run_id, %error, "could not charge an estimate");
                self.raise_spend_fault(
                    company_id,
                    db,
                    Some(run_id),
                    format!("could not charge an estimate for run {run_id}: {error}"),
                );
            }
        }
    }

    /// Marks the agent budget-blocked so nothing else starts.
    pub(super) fn fail_closed_budget(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent_id: &AgentId,
    ) -> Result<()> {
        let agent = db.get_agent(agent_id)?;
        // Unreadable counts as no fault here: the agent is being held either way.
        let fault = self
            .fault_in(company_id, db)
            .map(|fault| fault.is_some())
            .unwrap_or(false);
        let fallback_exhausted = agent
            .holds
            .iter()
            .any(|hold| matches!(hold, AgentHold::FallbackExhausted { .. }));
        let sandbox_required = agent
            .holds
            .iter()
            .any(|hold| matches!(hold, AgentHold::SandboxRequired));
        let reason = hold_reason(
            fault,
            true,
            false,
            agent.usage_limited_until.is_some(),
            fallback_exhausted,
            sandbox_required,
        );
        let mut holds: Vec<AgentHold> = agent
            .holds
            .iter()
            .filter(|hold| {
                matches!(
                    hold,
                    AgentHold::UsageExhausted { .. } | AgentHold::FallbackExhausted { .. }
                )
            })
            .cloned()
            .collect();
        if fault {
            holds.insert(0, AgentHold::SpendFault);
        }
        if agent.budget_blocked && agent.hold_reason == reason && agent.holds == holds {
            return Ok(());
        }
        let updated = db.set_agent_holds(
            agent_id,
            true,
            agent.usage_limited_until,
            reason.as_deref(),
            &holds,
        )?;
        self.publish(company_id, Event::AgentUpdated { agent: updated });
        Ok(())
    }

    /// The company's spend fault, if one is set.
    pub fn spend_fault(&self, company_id: &CompanyId) -> Result<Option<SpendFault>> {
        let db = self.inner.store.company(company_id)?;
        self.fault_in(company_id, &db)
    }

    /// Reads the in-memory fault first, so a fault that could not be stored still holds. An
    /// unreadable database is an error: the caller starts nothing.
    pub(super) fn fault_in(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
    ) -> Result<Option<SpendFault>> {
        if let Some(fault) = lock(&self.inner.spend_faults).get(company_id) {
            return Ok(Some(fault.clone()));
        }
        Ok(db.spend_fault()?)
    }

    /// Sets the company's fault. It is stored in the company's database; when that write fails
    /// the company is held in memory and the write is retried on every scheduler pass. The event
    /// and the push go out once, when the fault is first raised.
    pub(super) fn raise_spend_fault(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        run_id: Option<&RunId>,
        detail: String,
    ) {
        let fault = SpendFault {
            raised_at: zerohead_core::now_ms(),
            run_id: run_id.cloned(),
            detail,
        };
        let mut memory = lock(&self.inner.spend_faults);
        if memory.contains_key(company_id) {
            return;
        }
        let mut announced = lock(&self.inner.announced_faults);
        let first = match db.raise_spend_fault(&fault) {
            Ok(true) => announced.insert(company_id.clone()),
            Ok(false) => {
                announced.insert(company_id.clone());
                false
            }
            Err(error) => {
                // If a fault is already stored in SQLite, keep it as the single fault and do not
                // announce a second time.
                if matches!(db.spend_fault(), Ok(Some(_))) {
                    announced.insert(company_id.clone());
                    false
                } else {
                    tracing::error!(%error, company = %company_id, "could not store a spend fault; holding the company in memory");
                    memory.insert(company_id.clone(), fault.clone());
                    announced.insert(company_id.clone())
                }
            }
        };
        drop(announced);
        drop(memory);
        tracing::error!(company = %company_id, detail = %fault.detail, "spend could not be recorded; no run will start in this company");
        if first {
            self.publish(company_id, Event::BudgetFaultRaised { fault });
        }
        if let Err(error) = self.refresh_holds(company_id, db, zerohead_core::now_ms()) {
            tracing::error!(%error, "could not hold the agents of a company with a spend fault");
        }
    }

    /// Stores the faults that were held in memory, as soon as their company's database allows.
    /// The lock is held across each write, so an acknowledgement cannot slip in between.
    pub(super) fn store_pending_faults(&self) {
        let mut memory = lock(&self.inner.spend_faults);
        let stored: Vec<CompanyId> = memory
            .iter()
            .filter(|(company_id, fault)| {
                self.inner
                    .store
                    .company(company_id)
                    .and_then(|db| db.raise_spend_fault(fault))
                    .is_ok()
            })
            .map(|(company_id, _)| company_id.clone())
            .collect();
        for company_id in stored {
            memory.remove(&company_id);
        }
    }

    /// The owner acknowledges the fault: runs may start again. Who and when go in the activity
    /// log. Nothing else clears a fault, and a restart does not.
    pub fn acknowledge_spend_fault(&self, company_id: &CompanyId) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        let mut memory = lock(&self.inner.spend_faults);
        let unsaved = memory.get(company_id).cloned();
        let stored = db.clear_spend_fault(&Actor::User)?;
        match (&stored, &unsaved) {
            (None, None) => {
                return Err(EngineError::Conflict(
                    "there is no spend fault to acknowledge".into(),
                ));
            }
            (None, Some(fault)) => {
                db.add_activity(
                    &Actor::User,
                    "budget.fault_acknowledged",
                    "company",
                    "spend",
                    serde_json::json!({
                        "raised_at": fault.raised_at,
                        "run_id": fault.run_id,
                        "detail": fault.detail,
                    }),
                )?;
            }
            _ => {}
        }
        memory.remove(company_id);
        lock(&self.inner.announced_faults).remove(company_id);
        drop(memory);
        self.publish(company_id, Event::BudgetFaultCleared {});
        if let Err(error) = self.refresh_holds(company_id, &db, zerohead_core::now_ms()) {
            tracing::error!(%error, "could not release the agents after acknowledging a spend fault");
        }
        Ok(())
    }

    /// The error `run_now` gives while the company's spend is unknown.
    pub(super) fn spend_fault_error() -> EngineError {
        EngineError::SpendFault(fault_message())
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
        for budget in &applicable(db, &budgets, &agent.id)? {
            let spend = position_of(db, budget, from, to)?.spend_e7;
            // Crossing the limit says more than crossing the warning line, so it says only that.
            let (kind, reached) =
                if budget.hard_stop && i128::from(spend) >= i128::from(budget.limit_e7) {
                    (BudgetIncidentKind::Stop, true)
                } else {
                    (BudgetIncidentKind::Warning, warning_reached(budget, spend))
                };
            if reached {
                self.record_incident(
                    company_id,
                    db,
                    IncidentNote {
                        budget,
                        agent_id: Some(&agent.id),
                        kind,
                        month: &month,
                        spend_e7: spend,
                    },
                )?;
            }
        }
        self.refresh_holds(company_id, db, now)?;
        Ok(())
    }

    fn record_incident(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        note: IncidentNote<'_>,
    ) -> Result<bool> {
        match db.insert_incident(
            note.budget,
            note.agent_id,
            note.kind,
            note.month,
            note.spend_e7,
        )? {
            Some(incident) => {
                self.publish(company_id, Event::BudgetIncident { incident });
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

struct IncidentNote<'a> {
    budget: &'a Budget,
    agent_id: Option<&'a AgentId>,
    kind: BudgetIncidentKind,
    month: &'a str,
    spend_e7: i64,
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
