//! Spending (Milestone 7): Budgets, Costs and Usage. Pure state, rules and key handling, with
//! the calls it asks for. No drawing (`spending_ui.rs`). Every call is one the web app makes,
//! with the same arguments (`web/src/pages/BudgetsPage.tsx`, `CostsPage.tsx`, `UsagePage.tsx`).
//!
//! Money is whole units of $0.0000001, never floating point. Usage with no price is shown as
//! tokens and never as $0.00, and it never counts toward a dollar total or budget.

use crossterm::event::{KeyCode, KeyEvent};
use zerohead_core::governance::{
    Budget, BudgetIncident, BudgetIncidentKind, BudgetScope, BudgetsDeleteParams,
    BudgetsIncidentsParams, BudgetsIncidentsResult, CostGroup, CostSummaryRow, CostsSummaryParams,
    CostsSummaryResult, SpendFault, UsageClearParams, UsageWindow, UsageWindowsResult,
};
use zerohead_core::rpc::Empty;
use zerohead_core::{
    AdapterCooldown, AdapterKind, Agent, BudgetId, CompanyId, ErrorCode,
    FallbackClearCooldownParams, FallbackCooldownsResult, IncidentId, Team, TeamId,
};

use crate::client::RpcClient;
use crate::confirm::{Confirm, ConfirmKey};
use crate::state::civil_from_days;

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// No window holds agents longer than this after it was seen.
const MAX_HOLD_MS: i64 = 8 * DAY_MS;
/// The incidents page size of the app.
pub const INCIDENT_PAGE: u32 = 25;
/// From this level a budget can cover a team (`plan/22` milestone 2).
pub const TEAM_BUDGET_API_LEVEL: u32 = 20;

/// The teams Budgets draws a row for: every team at `TEAM_BUDGET_API_LEVEL`, else none.
pub fn budget_teams(api_level: u32, teams: &[Team]) -> &[Team] {
    if api_level >= TEAM_BUDGET_API_LEVEL {
        teams
    } else {
        &[]
    }
}

/// The agents a team's budget counts: those in it and in the teams inside it, as they are now.
pub fn team_people<'a>(team: &TeamId, agents: &'a [Agent], teams: &[Team]) -> Vec<&'a Agent> {
    let mut inside = vec![team.clone()];
    let mut grew = true;
    while grew {
        grew = false;
        for t in teams {
            if t.parent_team_id
                .as_ref()
                .is_some_and(|p| inside.contains(p))
                && !inside.contains(&t.id)
            {
                inside.push(t.id.clone());
                grew = true;
            }
        }
    }
    agents
        .iter()
        .filter(|a| a.team_id.as_ref().is_some_and(|t| inside.contains(t)))
        .collect()
}

// ---- Time ------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// First instant of the UTC month `offset` months from the one holding `ms`.
pub fn utc_month_start(ms: i64, offset: i64) -> i64 {
    let (year, month, _) = civil_from_days(ms.div_euclid(DAY_MS));
    let index = i64::from(month) - 1 + offset;
    let year = year + index.div_euclid(12);
    days_from_civil(year, index.rem_euclid(12) + 1, 1) * DAY_MS
}

/// "2026-06-01 14:30 UTC", as `formatUtc` in the app.
pub fn format_utc(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    let secs = ms.rem_euclid(DAY_MS) / 1000;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// "2026-06-01", the date part of [`format_utc`].
pub fn format_utc_date(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

/// "June 2026".
pub fn month_label(ms: i64) -> String {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let (y, m, _) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{} {y}", NAMES[(m as usize).saturating_sub(1).min(11)])
}

// ---- Periods ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Period {
    #[default]
    ThisMonth,
    LastMonth,
    Last7Days,
}

impl Period {
    pub fn label(self) -> &'static str {
        match self {
            Period::ThisMonth => "This month",
            Period::LastMonth => "Last month",
            Period::Last7Days => "Last 7 days",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Period::ThisMonth => Period::LastMonth,
            Period::LastMonth => Period::Last7Days,
            Period::Last7Days => Period::ThisMonth,
        }
    }

    /// `from` inclusive, `to` exclusive, both on UTC boundaries (`periodRange`).
    pub fn range(self, now_ms: i64) -> (i64, i64) {
        match self {
            Period::ThisMonth => (utc_month_start(now_ms, 0), utc_month_start(now_ms, 1)),
            Period::LastMonth => (utc_month_start(now_ms, -1), utc_month_start(now_ms, 0)),
            Period::Last7Days => {
                let today = now_ms.div_euclid(DAY_MS) * DAY_MS;
                (today - 6 * DAY_MS, today + DAY_MS)
            }
        }
    }
}

// ---- Costs -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CostTotals {
    pub priced_e7: i64,
    pub estimated_e7: i64,
    pub counted_e7: i64,
    pub unpriced_input: i64,
    pub unpriced_output: i64,
    pub has_unpriced: bool,
    pub has_estimated: bool,
}

pub fn total_costs(rows: &[CostSummaryRow]) -> CostTotals {
    let priced_e7 = rows.iter().fold(0i64, |n, r| n.saturating_add(r.cost_e7));
    let estimated_e7 = rows
        .iter()
        .fold(0i64, |n, r| n.saturating_add(r.estimated_cost_e7));
    let unpriced_input = rows
        .iter()
        .fold(0i64, |n, r| n.saturating_add(r.unpriced_input_tokens));
    let unpriced_output = rows
        .iter()
        .fold(0i64, |n, r| n.saturating_add(r.unpriced_output_tokens));
    CostTotals {
        priced_e7,
        estimated_e7,
        counted_e7: priced_e7.saturating_add(estimated_e7),
        unpriced_input,
        unpriced_output,
        has_unpriced: unpriced_input > 0 || unpriced_output > 0,
        has_estimated: estimated_e7 > 0,
    }
}

/// "12,345", as `formatTokenCount`.
pub fn format_tokens(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

// ---- Budgets ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetLevel {
    Ok,
    Warning,
    Over,
}

impl BudgetLevel {
    pub fn label(self) -> &'static str {
        match self {
            BudgetLevel::Ok => "Within budget",
            BudgetLevel::Warning => "Warning point reached",
            BudgetLevel::Over => "Over the limit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetStatus {
    /// Rounded down, may be above 100.
    pub percent: i64,
    pub level: BudgetLevel,
    /// Under the limit, but spend plus the amount held back per run would pass it, so with hard
    /// stop on no new run starts.
    pub blocks_new_runs: bool,
    pub remaining_e7: i64,
}

/// All integer arithmetic (`budgetStatus`).
pub fn budget_status(budget: &Budget, spent_e7: i64) -> BudgetStatus {
    let spent = i128::from(spent_e7.max(0));
    let limit = i128::from(budget.limit_e7.max(0));
    let reservation = i128::from(budget.reservation_e7.max(0));
    let percent = if limit == 0 {
        i64::from(spent > 0) * 100
    } else {
        i64::try_from(spent * 100 / limit).unwrap_or(i64::MAX)
    };
    let over = spent >= limit;
    let warned = spent * 100 >= limit * i128::from(budget.warn_percent);
    BudgetStatus {
        percent,
        level: if over {
            BudgetLevel::Over
        } else if warned {
            BudgetLevel::Warning
        } else {
            BudgetLevel::Ok
        },
        blocks_new_runs: budget.hard_stop && !over && spent + reservation > limit,
        remaining_e7: if over {
            0
        } else {
            i64::try_from(limit - spent).unwrap_or(i64::MAX)
        },
    }
}

pub fn incident_label(kind: BudgetIncidentKind) -> &'static str {
    match kind {
        BudgetIncidentKind::Warning => "Warning point reached",
        BudgetIncidentKind::Stop => "Limit reached: runs stopped",
        BudgetIncidentKind::Blocked => "Run blocked by the budget",
    }
}

/// "$12.50 of $25.00 limit", with the amount held back per run for a blocked run.
pub fn incident_amounts(incident: &BudgetIncident) -> String {
    use crate::state::format_money_e7;
    let base = format!(
        "{} of {} limit",
        format_money_e7(incident.spend_e7),
        format_money_e7(incident.limit_e7)
    );
    if incident.kind == BudgetIncidentKind::Blocked && incident.reservation_e7 > 0 {
        format!(
            "{base} ({} held back per run)",
            format_money_e7(incident.reservation_e7)
        )
    } else {
        base
    }
}

pub fn incident_budget_label(
    incident: &BudgetIncident,
    agents: &[Agent],
    teams: &[Team],
) -> String {
    if incident.budget_scope == BudgetScope::Company {
        return "Company budget".into();
    }
    if incident.budget_scope == BudgetScope::Team {
        return match incident
            .budget_team_id
            .as_ref()
            .and_then(|id| teams.iter().find(|t| &t.id == id))
        {
            Some(team) => format!("{}'s budget", team.name),
            None => "A team budget".into(),
        };
    }
    match incident
        .budget_agent_id
        .as_ref()
        .and_then(|id| agents.iter().find(|a| &a.id == id))
    {
        Some(agent) => format!("{}'s budget", agent.name),
        None => "An agent budget".into(),
    }
}

// ---- Usage windows ---------------------------------------------------------

/// When a full window stops holding agents. A window with no reset time holds an hour, and no
/// hold lasts longer than 8 days after it was seen.
pub fn window_hold_end(w: &UsageWindow) -> Option<i64> {
    if w.used_pct < 100.0 {
        return None;
    }
    let reported = w.resets_at.unwrap_or(w.observed_at + HOUR_MS);
    Some(reported.min(w.observed_at + MAX_HOLD_MS))
}

pub fn window_hold_capped(w: &UsageWindow) -> bool {
    w.used_pct >= 100.0 && w.resets_at.is_some_and(|r| r > w.observed_at + MAX_HOLD_MS)
}

pub fn window_exhausted(w: &UsageWindow, now_ms: i64) -> bool {
    window_hold_end(w).is_some_and(|end| end > now_ms)
}

/// "five_hour" becomes "Five-hour window".
pub fn window_label(label: &str) -> String {
    match label {
        "five_hour" => "Five-hour window".into(),
        "seven_day" => "Seven-day window".into(),
        other => other.replace('_', " "),
    }
}

/// "42%" or "42.5%".
pub fn format_pct(value: f32) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded - rounded.trunc()).abs() < f32::EPSILON {
        format!("{}%", rounded as i64)
    } else {
        format!("{rounded:.1}%")
    }
}

/// Windows grouped by agent type, types sorted by name and windows by label.
pub fn group_windows(windows: &[UsageWindow]) -> Vec<(AdapterKind, Vec<&UsageWindow>)> {
    let mut groups: Vec<(AdapterKind, Vec<&UsageWindow>)> = Vec::new();
    for w in windows {
        match groups.iter_mut().find(|(adapter, _)| *adapter == w.adapter) {
            Some((_, list)) => list.push(w),
            None => groups.push((w.adapter, vec![w])),
        }
    }
    for (_, list) in &mut groups {
        list.sort_by(|a, b| a.label.cmp(&b.label));
    }
    groups.sort_by_key(|(adapter, _)| crate::team::adapter_label(*adapter));
    groups
}

/// The windows in the order the screen lists them.
pub fn flat_windows(windows: &[UsageWindow]) -> Vec<&UsageWindow> {
    group_windows(windows)
        .into_iter()
        .flat_map(|(_, list)| list)
        .collect()
}

// ---- State -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpendTab {
    #[default]
    Budgets,
    Costs,
    Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpendConfirm {
    DeleteBudget {
        budget_id: BudgetId,
    },
    ClearWindow {
        adapter: AdapterKind,
        label: String,
    },
    ClearCooldown {
        adapter: AdapterKind,
        model_key: Option<String>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Spending {
    pub tab: SpendTab,
    /// Budgets tab: the company row, each agent's row, then the incidents.
    pub index: usize,
    pub incidents: Vec<BudgetIncident>,
    pub incidents_loaded: bool,
    pub incidents_loading: bool,
    pub incidents_error: Option<String>,
    pub incidents_next: Option<IncidentId>,
    pub period: Period,
    /// The period the loaded rows are for.
    pub costs_for: Option<Period>,
    pub costs_loading: bool,
    pub costs_error: Option<String>,
    pub by_agent: Vec<CostSummaryRow>,
    pub by_day: Vec<CostSummaryRow>,
    /// Costs tab: the first row on screen.
    pub cost_scroll: usize,
    pub windows: Option<Vec<UsageWindow>>,
    pub windows_loading: bool,
    pub windows_error: Option<String>,
    /// A usage event arrived after the windows were read.
    pub windows_stale: bool,
    pub window_index: usize,
    /// Active install-wide fallback cooldowns (`plan/32`, API level 34).
    pub cooldowns: Vec<AdapterCooldown>,
    pub cooldown_index: usize,
    pub overlay: Option<Confirm<SpendConfirm>>,
    /// A call was sent by an Enter or Space (here or from a form opened from this screen). Those
    /// keys do nothing until another key arrives, so a held key cannot open the next thing.
    pub held: bool,
}

impl Spending {
    pub fn is_capturing(&self) -> bool {
        self.overlay.is_some()
    }

    /// One call for the newest incidents, once per company snapshot.
    pub fn ensure_incidents(&mut self, company_id: &CompanyId) -> Vec<SpendCall> {
        if self.incidents_loaded || self.incidents_loading {
            return Vec::new();
        }
        self.incidents_loading = true;
        self.incidents_error = None;
        vec![SpendCall::Incidents(incidents_params(company_id, None))]
    }

    fn ensure_costs(&mut self, company_id: &CompanyId, now_ms: i64) -> Vec<SpendCall> {
        if self.costs_for == Some(self.period) || self.costs_loading {
            return Vec::new();
        }
        self.costs_loading = true;
        self.costs_error = None;
        let (from, to) = self.period.range(now_ms);
        let params = |group_by| CostsSummaryParams {
            company_id: company_id.clone(),
            from: Some(from),
            to: Some(to),
            group_by,
        };
        vec![SpendCall::Costs {
            period: self.period,
            by_agent: params(CostGroup::Agent),
            by_day: params(CostGroup::Day),
        }]
    }

    fn ensure_windows(&mut self, api_level: u32) -> Vec<SpendCall> {
        if (self.windows.is_some() && !self.windows_stale) || self.windows_loading {
            return Vec::new();
        }
        self.windows_loading = true;
        self.windows_error = None;
        vec![SpendCall::Usage {
            include_cooldowns: api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL,
        }]
    }

    /// Calls the open tab needs.
    pub fn ensure_tab(
        &mut self,
        company_id: &CompanyId,
        now_ms: i64,
        api_level: u32,
    ) -> Vec<SpendCall> {
        match self.tab {
            SpendTab::Budgets => self.ensure_incidents(company_id),
            SpendTab::Costs => self.ensure_costs(company_id, now_ms),
            SpendTab::Usage => self.ensure_windows(api_level),
        }
    }

    /// `r`: ask again for what the open tab shows.
    pub fn reload_tab(
        &mut self,
        company_id: &CompanyId,
        now_ms: i64,
        api_level: u32,
    ) -> Vec<SpendCall> {
        match self.tab {
            SpendTab::Budgets => {
                self.incidents_loaded = false;
                self.incidents_loading = false;
            }
            SpendTab::Costs => {
                self.costs_for = None;
                self.costs_loading = false;
            }
            SpendTab::Usage => {
                self.windows_loading = false;
                self.windows_stale = true;
            }
        }
        self.ensure_tab(company_id, now_ms, api_level)
    }

    /// A `budget.incident` event: show it at the top of a loaded list.
    pub fn note_incident(&mut self, incident: &BudgetIncident) {
        if self.incidents_loaded && !self.incidents.iter().any(|i| i.id == incident.id) {
            self.incidents.insert(0, incident.clone());
        }
    }

    /// A `usage.limited` or `usage.cleared` event: the windows are out of date.
    pub fn note_usage_changed(&mut self) {
        if self.windows.is_some() {
            self.windows_stale = true;
        }
    }

    /// The company, each agent, each team, then the incidents.
    pub fn row_count(&self, agents: usize, teams: usize) -> usize {
        1 + agents + teams + self.incidents.len()
    }
}

fn incidents_params(company_id: &CompanyId, before: Option<IncidentId>) -> BudgetsIncidentsParams {
    BudgetsIncidentsParams {
        company_id: company_id.clone(),
        limit: Some(INCIDENT_PAGE),
        before,
    }
}

// ---- Calls and their answers -------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum SpendCall {
    Incidents(BudgetsIncidentsParams),
    DeleteBudget(BudgetsDeleteParams),
    Costs {
        period: Period,
        by_agent: CostsSummaryParams,
        by_day: CostsSummaryParams,
    },
    Usage {
        include_cooldowns: bool,
    },
    ClearWindow(UsageClearParams),
    ClearCooldown(FallbackClearCooldownParams),
}

type Coded = (Option<ErrorCode>, String);

#[derive(Debug, Clone)]
pub enum SpendResult {
    Incidents {
        append: bool,
        result: Result<BudgetsIncidentsResult, String>,
    },
    BudgetDeleted {
        budget_id: BudgetId,
        result: Result<(), Coded>,
    },
    Costs {
        period: Period,
        result: Result<(Vec<CostSummaryRow>, Vec<CostSummaryRow>), String>,
    },
    Usage {
        windows: Result<Vec<UsageWindow>, String>,
        cooldowns: Option<Vec<AdapterCooldown>>,
    },
    WindowCleared(Result<Vec<UsageWindow>, Coded>),
    CooldownCleared(Result<Vec<AdapterCooldown>, Coded>),
}

/// Runs one call against the server. Never retries.
pub async fn execute(client: &RpcClient, call: SpendCall) -> SpendResult {
    use crate::{format_tui_error, rpc_code_and_message};
    match call {
        SpendCall::Incidents(params) => SpendResult::Incidents {
            append: params.before.is_some(),
            result: client
                .call("budgets.incidents", &params)
                .await
                .map_err(format_tui_error),
        },
        SpendCall::DeleteBudget(params) => SpendResult::BudgetDeleted {
            budget_id: params.budget_id.clone(),
            result: client
                .call::<_, Empty>("budgets.delete", &params)
                .await
                .map(|_| ())
                .map_err(rpc_code_and_message),
        },
        SpendCall::Costs {
            period,
            by_agent,
            by_day,
        } => {
            let (agent, day) = tokio::join!(
                client.call::<_, CostsSummaryResult>("costs.summary", &by_agent),
                client.call::<_, CostsSummaryResult>("costs.summary", &by_day),
            );
            SpendResult::Costs {
                period,
                result: match (agent, day) {
                    (Ok(a), Ok(d)) => Ok((a.rows, d.rows)),
                    (Err(e), _) | (_, Err(e)) => Err(format_tui_error(e)),
                },
            }
        }
        SpendCall::Usage { include_cooldowns } => {
            let windows = client
                .call::<_, UsageWindowsResult>("usage.windows", &Empty {})
                .await
                .map(|r| r.windows)
                .map_err(format_tui_error);
            let cooldowns = if include_cooldowns {
                client
                    .call::<_, FallbackCooldownsResult>("fallback.cooldowns", &Empty {})
                    .await
                    .ok()
                    .map(|r| r.cooldowns)
            } else {
                None
            };
            SpendResult::Usage { windows, cooldowns }
        }
        SpendCall::ClearWindow(params) => SpendResult::WindowCleared(
            client
                .call::<_, UsageWindowsResult>("usage.clear", &params)
                .await
                .map(|r| r.windows)
                .map_err(rpc_code_and_message),
        ),
        SpendCall::ClearCooldown(params) => SpendResult::CooldownCleared(
            client
                .call::<_, FallbackCooldownsResult>("fallback.clear_cooldown", &params)
                .await
                .map(|r| r.cooldowns)
                .map_err(rpc_code_and_message),
        ),
    }
}

/// What the app should do after an answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub notice: Option<String>,
    /// The company's budgets changed on the server: ask for the summary again.
    pub refresh: bool,
    /// A budget was removed: drop it from the company's list now.
    pub removed_budget: Option<BudgetId>,
    /// The windows changed install-wide, which can release agents: ask again for the agents.
    pub agents_changed: bool,
}

pub fn apply(spending: &mut Spending, result: SpendResult) -> Applied {
    let mut applied = Applied::default();
    match result {
        SpendResult::Incidents { append, result } => {
            spending.incidents_loading = false;
            match result {
                Ok(page) => {
                    if append {
                        for incident in page.incidents {
                            if !spending.incidents.iter().any(|i| i.id == incident.id) {
                                spending.incidents.push(incident);
                            }
                        }
                    } else {
                        spending.incidents = page.incidents;
                    }
                    spending.incidents_next = page.next_before;
                    spending.incidents_loaded = true;
                    spending.incidents_error = None;
                }
                Err(message) => {
                    spending.incidents_error =
                        Some(message_or(&message, "Could not load budget incidents."));
                }
            }
        }
        SpendResult::BudgetDeleted { budget_id, result } => match result {
            Ok(()) => {
                if matches!(
                    spending.overlay.as_ref().map(|c| &c.kind),
                    Some(SpendConfirm::DeleteBudget { budget_id: id }) if *id == budget_id
                ) {
                    spending.overlay = None;
                }
                applied.notice =
                    Some("Budget removed. Nothing stops runs on that limit now.".into());
                applied.refresh = true;
                applied.removed_budget = Some(budget_id);
            }
            Err((code, message)) => {
                if let Some(confirm) = spending.overlay.as_mut() {
                    confirm.fail(&if code == Some(ErrorCode::NotFound) {
                        "This budget was already removed.".to_owned()
                    } else {
                        format!(
                            "{} The budget is unchanged.",
                            message_or(&message, "Could not remove the budget.")
                        )
                    });
                }
            }
        },
        SpendResult::Costs { period, result } => {
            if period != spending.period {
                return applied;
            }
            spending.costs_loading = false;
            match result {
                Ok((by_agent, by_day)) => {
                    spending.by_agent = by_agent;
                    spending.by_day = by_day;
                    spending.costs_for = Some(period);
                    spending.costs_error = None;
                    spending.cost_scroll = 0;
                }
                Err(message) => {
                    spending.costs_error = Some(message_or(&message, "Could not load costs."));
                }
            }
        }
        SpendResult::Usage { windows, cooldowns } => {
            spending.windows_loading = false;
            if let Some(cds) = cooldowns {
                spending.cooldowns = cds;
                clamp(&mut spending.cooldown_index, spending.cooldowns.len());
            }
            match windows {
                Ok(windows) => {
                    spending.windows = Some(windows);
                    spending.windows_stale = false;
                    spending.windows_error = None;
                    clamp(
                        &mut spending.window_index,
                        spending.windows.as_ref().map_or(0, |w| w.len()),
                    );
                }
                Err(message) => {
                    spending.windows_error =
                        Some(message_or(&message, "Could not load usage windows."));
                }
            }
        }
        SpendResult::WindowCleared(result) => match result {
            Ok(windows) => {
                spending.overlay = None;
                clamp(&mut spending.window_index, windows.len());
                spending.windows = Some(windows);
                spending.windows_stale = false;
                applied.notice =
                    Some("Limit cleared. Agents of that type can start runs again.".into());
                applied.agents_changed = true;
            }
            Err((code, message)) => {
                if let Some(confirm) = spending.overlay.as_mut() {
                    confirm.fail(&if code == Some(ErrorCode::NotFound) {
                        "This limit was already cleared.".to_owned()
                    } else {
                        message_or(&message, "Could not clear this limit.")
                    });
                }
            }
        },
        SpendResult::CooldownCleared(result) => match result {
            Ok(cooldowns) => {
                spending.overlay = None;
                spending.cooldowns = cooldowns;
                clamp(&mut spending.cooldown_index, spending.cooldowns.len());
                applied.notice =
                    Some("Fallback cooldown cleared. Primary model will be tried next.".into());
                applied.agents_changed = true;
            }
            Err((_, message)) => {
                if let Some(confirm) = spending.overlay.as_mut() {
                    confirm.fail(&message_or(&message, "Could not clear this cooldown."));
                }
            }
        },
    }
    applied
}

fn message_or(message: &str, fallback: &str) -> String {
    if message.trim().is_empty() {
        fallback.to_owned()
    } else {
        message.trim().to_owned()
    }
}

fn clamp(index: &mut usize, len: usize) {
    *index = (*index).min(len.saturating_sub(1));
}

// ---- Keys ------------------------------------------------------------------

pub struct SpendView<'a> {
    pub company_id: &'a CompanyId,
    pub agents: &'a [Agent],
    /// The teams with a budget row: empty below `TEAM_BUDGET_API_LEVEL`.
    pub teams: &'a [Team],
    pub budgets: &'a [Budget],
    pub fault: Option<&'a SpendFault>,
    pub now_ms: i64,
    pub api_level: u32,
}

/// Whom a budget row is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BudgetOwner<'a> {
    Company,
    Agent(&'a Agent),
    Team(&'a Team),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpendEffect {
    Handled,
    Notice(String),
    Calls(Vec<SpendCall>),
    /// `r`: reload the company snapshot and these.
    Reload(Vec<SpendCall>),
    /// Open the budget form for the company (`None`) or an agent. The app owns that dialog.
    OpenBudget(Option<zerohead_core::AgentId>),
    /// Open the budget form for a team.
    OpenTeamBudget(TeamId),
    /// Open the Acknowledge confirmation. The app owns that dialog.
    Acknowledge,
}

/// The budget the selected row is about, and its owner. `None` for an incident row.
pub fn selected_budget<'a>(
    index: usize,
    view: &SpendView<'a>,
) -> Option<(BudgetOwner<'a>, Option<&'a Budget>)> {
    let budgets = view.budgets;
    if index == 0 {
        let budget = budgets.iter().find(|b| b.scope == BudgetScope::Company);
        return Some((BudgetOwner::Company, budget));
    }
    if let Some(agent) = view.agents.get(index - 1) {
        let budget = budgets
            .iter()
            .find(|b| b.scope == BudgetScope::Agent && b.agent_id.as_ref() == Some(&agent.id));
        return Some((BudgetOwner::Agent(agent), budget));
    }
    let team = view.teams.get(index - 1 - view.agents.len())?;
    let budget = budgets
        .iter()
        .find(|b| b.scope == BudgetScope::Team && b.team_id.as_ref() == Some(&team.id));
    Some((BudgetOwner::Team(team), budget))
}

pub fn on_key(sp: &mut Spending, key: KeyEvent, view: &SpendView<'_>) -> Option<SpendEffect> {
    if crate::keys::held_confirm(&mut sp.held, key.code) {
        return Some(SpendEffect::Handled);
    }
    if let Some(mut confirm) = sp.overlay.take() {
        return Some(match confirm.key(key) {
            ConfirmKey::Stay => {
                sp.overlay = Some(confirm);
                SpendEffect::Handled
            }
            ConfirmKey::Close => SpendEffect::Handled,
            ConfirmKey::Send => {
                let call = match &confirm.kind {
                    SpendConfirm::DeleteBudget { budget_id } => {
                        SpendCall::DeleteBudget(BudgetsDeleteParams {
                            company_id: view.company_id.clone(),
                            budget_id: budget_id.clone(),
                        })
                    }
                    SpendConfirm::ClearWindow { adapter, label } => {
                        SpendCall::ClearWindow(UsageClearParams {
                            adapter: *adapter,
                            label: label.clone(),
                        })
                    }
                    SpendConfirm::ClearCooldown { adapter, model_key } => {
                        SpendCall::ClearCooldown(FallbackClearCooldownParams {
                            adapter: *adapter,
                            model_key: model_key.clone(),
                        })
                    }
                };
                sp.overlay = Some(confirm);
                sp.held = true;
                SpendEffect::Calls(vec![call])
            }
        });
    }

    // Tabs. Digits stay with the global navigation, so the tabs have letters.
    let next_tab = |tab: SpendTab, forward: bool| match (tab, forward) {
        (SpendTab::Budgets, true) | (SpendTab::Usage, false) => SpendTab::Costs,
        (SpendTab::Costs, true) => SpendTab::Usage,
        (SpendTab::Usage, true) | (SpendTab::Costs, false) => SpendTab::Budgets,
        (SpendTab::Budgets, false) => SpendTab::Usage,
    };
    let target = match key.code {
        KeyCode::Char('b') => Some(SpendTab::Budgets),
        KeyCode::Char('o') => Some(SpendTab::Costs),
        KeyCode::Char('u') => Some(SpendTab::Usage),
        KeyCode::Tab | KeyCode::Right => Some(next_tab(sp.tab, true)),
        KeyCode::BackTab | KeyCode::Left => Some(next_tab(sp.tab, false)),
        _ => None,
    };
    if let Some(tab) = target {
        sp.tab = tab;
        let calls = sp.ensure_tab(view.company_id, view.now_ms, view.api_level);
        return Some(if calls.is_empty() {
            SpendEffect::Handled
        } else {
            SpendEffect::Calls(calls)
        });
    }
    if key.code == KeyCode::Char('r') {
        return Some(SpendEffect::Reload(sp.reload_tab(
            view.company_id,
            view.now_ms,
            view.api_level,
        )));
    }

    match sp.tab {
        SpendTab::Budgets => budgets_key(sp, key, view),
        SpendTab::Costs => costs_key(sp, key, view),
        SpendTab::Usage => usage_key(sp, key, view),
    }
}

fn budgets_key(sp: &mut Spending, key: KeyEvent, view: &SpendView<'_>) -> Option<SpendEffect> {
    let rows = sp.row_count(view.agents.len(), view.teams.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            sp.index = (sp.index + 1).min(rows - 1);
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            // At the top, `k` is the Acknowledge key of Home (decision 8): it moves first.
            if sp.index == 0 && key.code == KeyCode::Char('k') && view.fault.is_some() {
                return Some(SpendEffect::Acknowledge);
            }
            sp.index = sp.index.saturating_sub(1);
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('K') => Some(if view.fault.is_some() {
            SpendEffect::Acknowledge
        } else {
            SpendEffect::Notice("No spend fault to acknowledge.".into())
        }),
        KeyCode::Enter => Some(match selected_budget(sp.index, view)?.0 {
            BudgetOwner::Company => SpendEffect::OpenBudget(None),
            BudgetOwner::Agent(agent) => SpendEffect::OpenBudget(Some(agent.id.clone())),
            BudgetOwner::Team(team) => SpendEffect::OpenTeamBudget(team.id.clone()),
        }),
        KeyCode::Char('x') => {
            let Some((owner, budget)) = selected_budget(sp.index, view) else {
                return Some(SpendEffect::Handled);
            };
            let Some(budget) = budget else {
                return Some(SpendEffect::Notice(
                    "There is no budget here to remove.".into(),
                ));
            };
            let subject = match owner {
                BudgetOwner::Company => "the company".to_owned(),
                BudgetOwner::Agent(agent) => agent.name.clone(),
                BudgetOwner::Team(team) => team.name.clone(),
            };
            sp.overlay = Some(Confirm::new(
                SpendConfirm::DeleteBudget {
                    budget_id: budget.id.clone(),
                },
                "Remove this budget?",
                format!(
                    "This removes the monthly budget of {subject}. Nothing stops its runs on spend after that, and an agent held by this budget is released."
                ),
                "Remove budget",
                "Removing…",
            ));
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('L') => {
            let Some(next) = sp.incidents_next.clone() else {
                return Some(SpendEffect::Handled);
            };
            if sp.incidents_loading {
                return Some(SpendEffect::Handled);
            }
            sp.incidents_loading = true;
            Some(SpendEffect::Calls(vec![SpendCall::Incidents(
                incidents_params(view.company_id, Some(next)),
            )]))
        }
        _ => None,
    }
}

fn costs_key(sp: &mut Spending, key: KeyEvent, view: &SpendView<'_>) -> Option<SpendEffect> {
    match key.code {
        KeyCode::Char('f') => {
            sp.period = sp.period.next();
            sp.costs_for = None;
            sp.costs_loading = false;
            sp.costs_error = None;
            let calls = sp.ensure_costs(view.company_id, view.now_ms);
            Some(SpendEffect::Calls(calls))
        }
        KeyCode::Char('j') | KeyCode::Down => {
            sp.cost_scroll = sp.cost_scroll.saturating_add(1);
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            sp.cost_scroll = sp.cost_scroll.saturating_sub(1);
            Some(SpendEffect::Handled)
        }
        _ => None,
    }
}

fn usage_key(sp: &mut Spending, key: KeyEvent, view: &SpendView<'_>) -> Option<SpendEffect> {
    let windows = sp.windows.as_deref().unwrap_or(&[]);
    let count = windows.len();
    let active_cooldowns: Vec<&AdapterCooldown> = sp
        .cooldowns
        .iter()
        .filter(|c| c.until_at > view.now_ms)
        .collect();
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if count > 0 {
                sp.window_index = (sp.window_index + 1).min(count.saturating_sub(1));
            } else if !active_cooldowns.is_empty() {
                sp.cooldown_index =
                    (sp.cooldown_index + 1).min(active_cooldowns.len().saturating_sub(1));
            }
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            if count > 0 {
                sp.window_index = sp.window_index.saturating_sub(1);
            } else {
                sp.cooldown_index = sp.cooldown_index.saturating_sub(1);
            }
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('c') if view.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL => {
            if active_cooldowns.is_empty() {
                return Some(SpendEffect::Notice(
                    "No active fallback cooldowns to clear.".into(),
                ));
            }
            let flat = flat_windows(windows);
            let chosen = flat
                .get(sp.window_index)
                .and_then(|w| active_cooldowns.iter().find(|c| c.adapter == w.adapter))
                .copied()
                .or_else(|| {
                    active_cooldowns
                        .get(
                            sp.cooldown_index
                                .min(active_cooldowns.len().saturating_sub(1)),
                        )
                        .copied()
                });
            let Some(cd) = chosen else {
                return Some(SpendEffect::Handled);
            };
            let adapter_name = crate::team::adapter_label(cd.adapter);
            let target_desc = if cd.model_key.is_empty() {
                adapter_name.to_owned()
            } else {
                format!("{adapter_name} ({})", cd.model_key)
            };
            sp.overlay = Some(Confirm::new(
                SpendConfirm::ClearCooldown {
                    adapter: cd.adapter,
                    model_key: if cd.model_key.is_empty() {
                        None
                    } else {
                        Some(cd.model_key.clone())
                    },
                },
                "Clear fallback cooldown?",
                format!(
                    "Clear the {} cooldown for {target_desc}? The primary model will be tried again on the next run.",
                    crate::fallback::format_cooldown_reason(cd.reason).to_lowercase()
                ),
                "Clear cooldown",
                "Clearing…",
            ));
            Some(SpendEffect::Handled)
        }
        KeyCode::Char('x') => {
            let flat = flat_windows(windows);
            let Some(window) = flat.get(sp.window_index) else {
                return Some(SpendEffect::Handled);
            };
            if !window_exhausted(window, view.now_ms) {
                return Some(SpendEffect::Notice(
                    "Only a full window can be cleared; nothing is held for this one.".into(),
                ));
            }
            let name = window_label(&window.label);
            sp.overlay = Some(Confirm::new(
                SpendConfirm::ClearWindow {
                    adapter: window.adapter,
                    label: window.label.clone(),
                },
                "Clear this limit?",
                format!(
                    "Clear the {} limit for {}? Use this when the reported reset time was wrong. If a later run still sees this window full, the hold returns.",
                    name.to_lowercase(),
                    crate::team::adapter_label(window.adapter)
                ),
                "Clear limit",
                "Clearing…",
            ));
            Some(SpendEffect::Handled)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::{AgentId, AgentStatus, AgentTrust};

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn agent(id: &str, name: &str) -> Agent {
        Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from(id),
            name: name.into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: serde_json::json!({}),
            status: AgentStatus::Active,
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            limited_until: None,
            budget_blocked: false,
            usage_limited_until: None,
            hold_reason: None,
            holds: vec![],
            instructions: String::new(),
            instructions_author: None,
            instructions_updated_at: None,
            independent: false,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            archived_at: None,
            deleted_at: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn budget(id: &str, scope: BudgetScope, agent: Option<&str>, limit: i64) -> Budget {
        Budget {
            id: BudgetId::from(id),
            scope,
            agent_id: agent.map(AgentId::from),
            team_id: None,
            limit_e7: limit,
            warn_percent: 80,
            hard_stop: true,
            reservation_e7: 5_000_000,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn window(adapter: AdapterKind, label: &str, pct: f32, resets: Option<i64>) -> UsageWindow {
        UsageWindow {
            adapter,
            label: label.into(),
            used_pct: pct,
            resets_at: resets,
            observed_at: 1_000_000,
        }
    }

    fn row(cost: i64, estimated: i64, tin: i64, tout: i64) -> CostSummaryRow {
        CostSummaryRow {
            agent_id: None,
            day: None,
            cost_e7: cost,
            estimated_cost_e7: estimated,
            unpriced_input_tokens: tin,
            unpriced_output_tokens: tout,
        }
    }

    #[test]
    fn utc_months_and_periods_use_calendar_boundaries() {
        // 2026-12-06 12:00 UTC
        let now = 1_796_558_400_000;
        assert_eq!(format_utc(utc_month_start(now, 0)), "2026-12-01 00:00 UTC");
        assert_eq!(format_utc(utc_month_start(now, 1)), "2027-01-01 00:00 UTC");
        assert_eq!(format_utc(utc_month_start(now, -1)), "2026-11-01 00:00 UTC");
        assert_eq!(month_label(now), "December 2026");
        let (from, to) = Period::Last7Days.range(now);
        assert_eq!(format_utc(from), "2026-11-30 00:00 UTC");
        assert_eq!(format_utc(to), "2026-12-07 00:00 UTC");
        assert_eq!(Period::ThisMonth.next().next().next(), Period::ThisMonth);
    }

    #[test]
    fn totals_keep_priced_estimated_and_unpriced_apart() {
        let totals = total_costs(&[row(125_000_000, 5_000_000, 1200, 0), row(0, 0, 0, 300)]);
        assert_eq!(totals.priced_e7, 125_000_000);
        assert_eq!(totals.estimated_e7, 5_000_000);
        assert_eq!(totals.counted_e7, 130_000_000);
        assert!(totals.has_unpriced && totals.has_estimated);
        assert_eq!((totals.unpriced_input, totals.unpriced_output), (1200, 300));
        let none = total_costs(&[row(0, 0, 0, 0)]);
        assert!(!none.has_unpriced && !none.has_estimated);
        assert_eq!(format_tokens(1_234_567), "1,234,567");
        assert_eq!(format_tokens(12), "12");
    }

    #[test]
    fn a_budget_status_uses_integers_and_the_apps_labels() {
        let b = budget("b1", BudgetScope::Company, None, 250_000_000);
        let ok = budget_status(&b, 100_000_000);
        assert_eq!((ok.percent, ok.level), (40, BudgetLevel::Ok));
        assert!(!ok.blocks_new_runs);
        let warn = budget_status(&b, 200_000_000);
        assert_eq!((warn.percent, warn.level), (80, BudgetLevel::Warning));
        // $24.60 + $0.50 held back passes $25.00 with hard stop on.
        let tight = budget_status(&b, 246_000_000);
        assert!(tight.blocks_new_runs);
        let over = budget_status(&b, 250_000_000);
        assert_eq!(over.level, BudgetLevel::Over);
        assert_eq!(over.remaining_e7, 0);
        assert_eq!(BudgetLevel::Over.label(), "Over the limit");
        // A zero limit with any spend is over, and never divides by zero.
        let zero = budget("b2", BudgetScope::Company, None, 0);
        assert_eq!(budget_status(&zero, 1).percent, 100);
        assert_eq!(budget_status(&zero, 0).percent, 0);
    }

    #[test]
    fn a_full_window_holds_until_its_reset_and_never_past_eight_days() {
        let now = 1_500_000;
        let full = window(AdapterKind::ClaudeCode, "five_hour", 100.0, Some(2_000_000));
        assert!(window_exhausted(&full, now));
        assert!(!window_exhausted(&full, 2_000_001));
        // No reset time: an hour from when it was seen.
        let unknown = window(AdapterKind::ClaudeCode, "five_hour", 100.0, None);
        assert_eq!(window_hold_end(&unknown), Some(1_000_000 + HOUR_MS));
        // Capped at eight days.
        let far = window(
            AdapterKind::ClaudeCode,
            "seven_day",
            100.0,
            Some(1_000_000 + 20 * DAY_MS),
        );
        assert_eq!(window_hold_end(&far), Some(1_000_000 + MAX_HOLD_MS));
        assert!(window_hold_capped(&far));
        let partly = window(AdapterKind::ClaudeCode, "five_hour", 99.9, Some(2_000_000));
        assert!(!window_exhausted(&partly, now));
        assert_eq!(window_label("five_hour"), "Five-hour window");
        assert_eq!(window_label("custom_window"), "custom window");
        assert_eq!(format_pct(42.0), "42%");
        assert_eq!(format_pct(42.54), "42.5%");
    }

    fn view<'a>(
        company: &'a CompanyId,
        agents: &'a [Agent],
        budgets: &'a [Budget],
        fault: Option<&'a SpendFault>,
    ) -> SpendView<'a> {
        SpendView {
            company_id: company,
            agents,
            teams: &[],
            budgets,
            fault,
            now_ms: 1_796_558_400_000,
            api_level: crate::fallback::FALLBACK_MODELS_API_LEVEL,
        }
    }

    #[test]
    fn a_team_has_a_budget_row_after_the_agents_at_level_20() {
        let company = CompanyId::from("c1");
        let mut kit = agent("a2", "Kit");
        kit.team_id = Some(TeamId::from("t2"));
        let agents = [agent("a1", "Ada"), kit];
        let teams = [
            Team {
                id: TeamId::from("t1"),
                name: "Design".into(),
                parent_agent_id: Some(zerohead_core::AgentId::from("a1")),
                parent_team_id: None,
                created_at: 1,
                updated_at: 1,
            },
            Team {
                id: TeamId::from("t2"),
                name: "Web".into(),
                parent_agent_id: None,
                parent_team_id: Some(TeamId::from("t1")),
                created_at: 2,
                updated_at: 2,
            },
        ];
        assert!(budget_teams(TEAM_BUDGET_API_LEVEL - 1, &teams).is_empty());
        let names: Vec<_> = team_people(&TeamId::from("t1"), &agents, &teams)
            .iter()
            .map(|a| a.name.clone())
            .collect();
        assert_eq!(
            names,
            ["Kit"],
            "a team counts the people of the teams inside it"
        );
        let mut v = view(&company, &agents, &[], None);
        v.teams = budget_teams(TEAM_BUDGET_API_LEVEL, &teams);
        let mut sp = Spending {
            index: 3, // Design, after the company and two agents
            ..Spending::default()
        };
        assert_eq!(sp.row_count(2, 2), 5);
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::OpenTeamBudget(TeamId::from("t1")))
        );
        let incident_of = |id: &str| BudgetIncident {
            id: IncidentId::from(id),
            budget_id: BudgetId::from("b"),
            budget_scope: BudgetScope::Team,
            budget_agent_id: None,
            budget_team_id: Some(TeamId::from("t2")),
            agent_id: None,
            kind: BudgetIncidentKind::Stop,
            month: "2026-12".into(),
            spend_e7: 1,
            limit_e7: 1,
            reservation_e7: 0,
            created_at: 1,
        };
        assert_eq!(
            incident_budget_label(&incident_of("i"), &agents, &teams),
            "Web's budget"
        );
    }

    #[test]
    fn removing_a_budget_asks_first_and_sends_one_delete_per_press() {
        let company = CompanyId::from("c1");
        let agents = [agent("a1", "Ada")];
        let budgets = [budget("b1", BudgetScope::Agent, Some("a1"), 100_000_000)];
        let mut sp = Spending {
            index: 1, // Ada
            ..Spending::default()
        };
        let v = view(&company, &agents, &budgets, None);

        // `x` only opens the confirmation. Nothing is sent.
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('x')), &v),
            Some(SpendEffect::Handled)
        );
        assert!(sp.overlay.is_some());
        // Enter on Go back closes without sending.
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::Handled)
        );
        assert!(sp.overlay.is_none());

        on_key(&mut sp, press(KeyCode::Char('x')), &v);
        on_key(&mut sp, press(KeyCode::Tab), &v);
        let sent = on_key(&mut sp, press(KeyCode::Enter), &v);
        assert_eq!(
            sent,
            Some(SpendEffect::Calls(vec![SpendCall::DeleteBudget(
                BudgetsDeleteParams {
                    company_id: company.clone(),
                    budget_id: BudgetId::from("b1"),
                }
            )]))
        );
        // Held Enter and Space send nothing more, in flight or after a failure.
        for code in [KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter] {
            assert_eq!(on_key(&mut sp, press(code), &v), Some(SpendEffect::Handled));
        }
        let applied = apply(
            &mut sp,
            SpendResult::BudgetDeleted {
                budget_id: BudgetId::from("b1"),
                result: Err((None, "The server said no.".into())),
            },
        );
        assert_eq!(applied, Applied::default());
        let confirm = sp
            .overlay
            .as_ref()
            .expect("the dialog stays after a failure");
        assert!(
            confirm
                .error
                .as_deref()
                .unwrap()
                .contains("The budget is unchanged.")
        );
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::Handled)
        );
        // One other key, then a fresh press sends again.
        on_key(&mut sp, press(KeyCode::Char('z')), &v);
        assert!(matches!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::Calls(_))
        ));
        // Success closes the dialog and asks the app to drop the budget.
        let applied = apply(
            &mut sp,
            SpendResult::BudgetDeleted {
                budget_id: BudgetId::from("b1"),
                result: Ok(()),
            },
        );
        assert!(sp.overlay.is_none());
        assert_eq!(applied.removed_budget, Some(BudgetId::from("b1")));
        assert!(applied.refresh);
    }

    #[test]
    fn x_without_a_budget_says_so_and_opens_nothing() {
        let company = CompanyId::from("c1");
        let agents = [agent("a1", "Ada")];
        let mut sp = Spending::default();
        let v = view(&company, &agents, &[], None);
        let effect = on_key(&mut sp, press(KeyCode::Char('x')), &v);
        assert!(matches!(effect, Some(SpendEffect::Notice(_))));
        assert!(sp.overlay.is_none());
    }

    #[test]
    fn clearing_a_window_needs_a_full_window_and_a_confirmation() {
        let company = CompanyId::from("c1");
        // observed_at is 1_000_000; "now" in the view is far later, so a reset in the past is
        // not held.
        let mut sp = Spending {
            tab: SpendTab::Usage,
            windows: Some(vec![
                window(AdapterKind::ClaudeCode, "five_hour", 40.0, Some(2_000_000)),
                window(
                    AdapterKind::ClaudeCode,
                    "seven_day",
                    100.0,
                    Some(1_796_558_400_000 + HOUR_MS),
                ),
            ]),
            ..Spending::default()
        };
        // The full window was seen just now, so its hold has not been capped away.
        sp.windows.as_mut().unwrap()[1].observed_at = 1_796_558_400_000;
        let v = view(&company, &[], &[], None);
        // Row 0 is the five-hour window: not full, so it cannot be cleared.
        assert!(matches!(
            on_key(&mut sp, press(KeyCode::Char('x')), &v),
            Some(SpendEffect::Notice(_))
        ));
        assert!(sp.overlay.is_none());
        on_key(&mut sp, press(KeyCode::Char('j')), &v);
        on_key(&mut sp, press(KeyCode::Char('x')), &v);
        assert!(sp.overlay.is_some());
        on_key(&mut sp, press(KeyCode::Tab), &v);
        let sent = on_key(&mut sp, press(KeyCode::Enter), &v);
        assert_eq!(
            sent,
            Some(SpendEffect::Calls(vec![SpendCall::ClearWindow(
                UsageClearParams {
                    adapter: AdapterKind::ClaudeCode,
                    label: "seven_day".into(),
                }
            )]))
        );
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::Handled)
        );
        let applied = apply(&mut sp, SpendResult::WindowCleared(Ok(vec![])));
        assert!(sp.overlay.is_none());
        assert!(applied.agents_changed);
    }

    #[test]
    fn tabs_load_what_they_show_once_and_a_late_period_answer_is_dropped() {
        let company = CompanyId::from("c1");
        let mut sp = Spending::default();
        let v = view(&company, &[], &[], None);
        // Costs: one call for both groupings.
        let first = on_key(&mut sp, press(KeyCode::Char('o')), &v);
        let Some(SpendEffect::Calls(calls)) = first else {
            panic!("costs should load");
        };
        assert_eq!(calls.len(), 1);
        let SpendCall::Costs {
            period,
            by_agent,
            by_day,
        } = &calls[0]
        else {
            panic!("expected costs");
        };
        assert_eq!(*period, Period::ThisMonth);
        assert_eq!(by_agent.group_by, CostGroup::Agent);
        assert_eq!(by_day.group_by, CostGroup::Day);
        assert_eq!(by_agent.from, Some(utc_month_start(v.now_ms, 0)));
        assert_eq!(by_agent.to, Some(utc_month_start(v.now_ms, 1)));
        // Pressing the tab again while loading asks for nothing more.
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('o')), &v),
            Some(SpendEffect::Handled)
        );
        // The owner picks another period; the first period's answer is dropped.
        on_key(&mut sp, press(KeyCode::Char('f')), &v);
        assert_eq!(sp.period, Period::LastMonth);
        apply(
            &mut sp,
            SpendResult::Costs {
                period: Period::ThisMonth,
                result: Ok((vec![row(1, 0, 0, 0)], vec![])),
            },
        );
        assert!(sp.by_agent.is_empty() && sp.costs_for.is_none());
        apply(
            &mut sp,
            SpendResult::Costs {
                period: Period::LastMonth,
                result: Ok((vec![row(2, 0, 0, 0)], vec![])),
            },
        );
        assert_eq!(sp.by_agent.len(), 1);
        assert_eq!(sp.costs_for, Some(Period::LastMonth));
        // Loaded: the tab asks for nothing more.
        on_key(&mut sp, press(KeyCode::Char('b')), &v);
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('o')), &v),
            Some(SpendEffect::Handled)
        );
    }

    #[test]
    fn incidents_page_with_before_and_stay_unique() {
        let company = CompanyId::from("c1");
        let mut sp = Spending::default();
        let v = view(&company, &[], &[], None);
        let calls = sp.ensure_incidents(&company);
        assert_eq!(
            calls,
            vec![SpendCall::Incidents(BudgetsIncidentsParams {
                company_id: company.clone(),
                limit: Some(25),
                before: None,
            })]
        );
        assert!(sp.ensure_incidents(&company).is_empty());
        let incident = |id: &str| BudgetIncident {
            id: IncidentId::from(id),
            budget_id: BudgetId::from("b1"),
            budget_scope: BudgetScope::Company,
            budget_agent_id: None,
            budget_team_id: None,
            agent_id: None,
            kind: BudgetIncidentKind::Warning,
            month: "2026-12".into(),
            spend_e7: 1,
            limit_e7: 2,
            reservation_e7: 0,
            created_at: 1,
        };
        apply(
            &mut sp,
            SpendResult::Incidents {
                append: false,
                result: Ok(BudgetsIncidentsResult {
                    incidents: vec![incident("i2")],
                    next_before: Some(IncidentId::from("i2")),
                }),
            },
        );
        let older = on_key(&mut sp, press(KeyCode::Char('L')), &v);
        assert_eq!(
            older,
            Some(SpendEffect::Calls(vec![SpendCall::Incidents(
                BudgetsIncidentsParams {
                    company_id: company.clone(),
                    limit: Some(25),
                    before: Some(IncidentId::from("i2")),
                }
            )]))
        );
        // A second L while that page loads sends nothing.
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('L')), &v),
            Some(SpendEffect::Handled)
        );
        apply(
            &mut sp,
            SpendResult::Incidents {
                append: true,
                result: Ok(BudgetsIncidentsResult {
                    incidents: vec![incident("i2"), incident("i1")],
                    next_before: None,
                }),
            },
        );
        assert_eq!(
            sp.incidents.len(),
            2,
            "a repeated incident is not listed twice"
        );
        assert!(sp.incidents_next.is_none());
        // A live incident goes to the top once.
        sp.note_incident(&incident("i3"));
        sp.note_incident(&incident("i3"));
        assert_eq!(sp.incidents.len(), 3);
        assert_eq!(sp.incidents[0].id, IncidentId::from("i3"));
    }

    #[test]
    fn k_at_the_top_acknowledges_only_while_there_is_a_fault() {
        let company = CompanyId::from("c1");
        let fault = SpendFault {
            raised_at: 1,
            run_id: None,
            detail: "disk full".into(),
        };
        let mut sp = Spending::default();
        let with = view(&company, &[], &[], Some(&fault));
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('k')), &with),
            Some(SpendEffect::Acknowledge)
        );
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('K')), &with),
            Some(SpendEffect::Acknowledge)
        );
        let without = view(&company, &[], &[], None);
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('k')), &without),
            Some(SpendEffect::Handled)
        );
        assert!(matches!(
            on_key(&mut sp, press(KeyCode::Char('K')), &without),
            Some(SpendEffect::Notice(_))
        ));
    }

    #[test]
    fn c_on_usage_tab_confirms_and_clears_active_fallback_cooldown() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[], None);
        let mut sp = Spending {
            tab: SpendTab::Usage,
            windows: Some(vec![]),
            cooldowns: vec![AdapterCooldown {
                adapter: AdapterKind::ClaudeCode,
                model_key: String::new(),
                reason: zerohead_core::FallbackReason::AuthExpired,
                detail: "signed out".into(),
                until_at: v.now_ms + 3_600_000,
                created_at: v.now_ms,
            }],
            ..Spending::default()
        };

        // Press 'c' -> opens confirmation overlay (focus on Go back).
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Char('c')), &v),
            Some(SpendEffect::Handled)
        );
        assert!(matches!(
            sp.overlay.as_ref().map(|c| &c.kind),
            Some(SpendConfirm::ClearCooldown {
                adapter: AdapterKind::ClaudeCode,
                model_key: None,
            })
        ));

        // Tab to confirm button, then Enter -> sends SpendCall::ClearCooldown.
        on_key(&mut sp, press(KeyCode::Tab), &v);
        assert_eq!(
            on_key(&mut sp, press(KeyCode::Enter), &v),
            Some(SpendEffect::Calls(vec![SpendCall::ClearCooldown(
                FallbackClearCooldownParams {
                    adapter: AdapterKind::ClaudeCode,
                    model_key: None,
                }
            )]))
        );

        // Applying CooldownCleared empties cooldowns and closes the overlay.
        let applied = apply(&mut sp, SpendResult::CooldownCleared(Ok(vec![])));
        assert!(sp.overlay.is_none());
        assert!(sp.cooldowns.is_empty());
        assert!(applied.agents_changed);
        assert!(applied.notice.is_some());
    }
}
