//! Drawing for Spending (Milestone 7): budgets, costs and subscription usage.
//!
//! `DESIGN.md`: amber only for what needs the owner (a spend fault, a budget over its limit that
//! holds agents, a full window that holds agents). No red, green or blue, no water. A state is
//! always written in words as well as drawn. Server text goes through `clean`.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use zerohead_core::Agent;
use zerohead_core::governance::{AgentHold, Budget, BudgetScope, CostSummaryRow, SpendFault};

use crate::memory_ui::{
    amber_style, bold, clean, fit, fit_spans, into_view, muted_line, muted_style, paint,
    secondary_style, text_line, text_style, wrap_plain,
};
use crate::spending::{
    BudgetLevel, Period, SpendTab, budget_status, flat_windows, format_pct, format_tokens,
    format_utc, format_utc_date, group_windows, incident_amounts, incident_budget_label,
    incident_label, month_label, total_costs, utc_month_start, window_exhausted,
    window_hold_capped, window_hold_end, window_label,
};
use crate::state::{AppState, ConnectionStatus, ago_words, format_money_e7};
use crate::theme::Palette;

/// A pinned head over a body that scrolls.
pub(crate) fn paint_split(
    frame: &mut Frame,
    area: Rect,
    head: Vec<Line<'static>>,
    body: Vec<Line<'static>>,
    scroll: u16,
    palette: &Palette,
) {
    let head_h = u16::try_from(head.len())
        .unwrap_or(u16::MAX)
        .min(area.height);
    paint(
        frame,
        Rect::new(area.x, area.y, area.width, head_h),
        head,
        0,
        palette,
    );
    let rest = Rect::new(area.x, area.y + head_h, area.width, area.height - head_h);
    if rest.height > 0 {
        paint(frame, rest, body, scroll, palette);
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if !app.company_data.loaded {
        let lines = if matches!(app.connection, ConnectionStatus::Connected) {
            vec![
                bold("One moment.", palette),
                Line::raw(""),
                muted_line("Loading spending.", palette),
            ]
        } else {
            vec![
                bold("Spending", palette),
                Line::raw(""),
                muted_line(
                    "Not connected to zerohead yet, so there is nothing to show.",
                    palette,
                ),
            ]
        };
        paint(frame, area, lines, 0, palette);
        return;
    }
    let width = usize::from(area.width);
    let sp = &app.spending;
    let subtitle = match sp.tab {
        SpendTab::Budgets => format!(
            "{}, UTC. Resets {}.",
            month_label(now_ms),
            format_utc_date(utc_month_start(now_ms, 1))
        ),
        SpendTab::Costs => {
            "What agents spent, by agent and by day. Days and months are UTC.".into()
        }
        SpendTab::Usage => {
            "How full each agent type's subscription windows are, as last reported by a run.".into()
        }
    };
    let mut head = vec![
        bold("Spending", palette),
        muted_line(fit(&subtitle, width), palette),
        tabs_line(sp.tab, palette),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        head.push(text_line(fit(&clean(notice), width), palette));
    }
    head.push(Line::raw(""));
    // What needs the owner stays in view, whatever is selected.
    if sp.tab == SpendTab::Budgets
        && let Some(fault) = app.company_data.budgets.fault.as_ref()
    {
        head.extend(fault_lines(fault, width, palette));
    }

    let (body, selected_at, selected_rows) = match sp.tab {
        SpendTab::Budgets => budgets_body(app, width, palette),
        SpendTab::Costs => (costs_body(app, width, palette), 0, 1),
        SpendTab::Usage => usage_body(app, width, now_ms, palette),
    };

    // The title and tabs stay put. Costs scrolls by hand; the other tabs keep the selected
    // row in view.
    let body_height = area
        .height
        .saturating_sub(u16::try_from(head.len()).unwrap_or(u16::MAX));
    let scroll = if sp.tab == SpendTab::Costs {
        let max = body.len().saturating_sub(usize::from(body_height));
        u16::try_from(sp.cost_scroll.min(max)).unwrap_or(u16::MAX)
    } else {
        into_view(selected_at, body_height, selected_rows)
    };
    paint_split(frame, area, head, body, scroll, palette);

    if let Some(confirm) = sp.overlay.as_ref() {
        crate::confirm::render(frame, confirm, palette);
    }
}

pub fn keybar(app: &AppState) -> String {
    let sp = &app.spending;
    if sp.overlay.is_some() {
        return "Tab Move  Enter Press  Esc Go back".into();
    }
    let rest = match sp.tab {
        SpendTab::Budgets => {
            let fault = app.company_data.budgets.fault.is_some();
            format!(
                "Enter Set  x Remove{}  L Older",
                if fault { "  K Acknowledge" } else { "" }
            )
        }
        SpendTab::Costs => "f Period  j/k Scroll".into(),
        SpendTab::Usage => {
            let has_cooldowns = app.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL
                && !app.spending.cooldowns.is_empty();
            if has_cooldowns {
                "x Clear limit  c Clear cooldown".into()
            } else {
                "x Clear limit".into()
            }
        }
    };
    format!("b Budgets  o Costs  u Usage  {rest}")
}

fn tabs_line(active: SpendTab, palette: &Palette) -> Line<'static> {
    let tab = |key: &str, label: &str, on: bool| {
        let style = if on {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            secondary_style(palette)
        };
        Span::styled(format!(" {key} {label} "), style)
    };
    Line::from(vec![
        tab("b", "Budgets", active == SpendTab::Budgets),
        tab("o", "Costs", active == SpendTab::Costs),
        tab("u", "Usage", active == SpendTab::Usage),
    ])
}

fn row_line(selected: bool, label: String, palette: &Palette) -> Line<'static> {
    let style = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mark = if selected { "▸ " } else { "  " };
    Line::from(vec![Span::styled(format!("{mark}{label}"), style)])
}

fn bar(percent: i64) -> String {
    let filled = usize::try_from(percent.clamp(0, 100) / 10).unwrap_or(0);
    format!("[{}{}]", "█".repeat(filled), "░".repeat(10 - filled))
}

/// "$3.00 priced of $5.00", "no priced usage (budget $5.00)" and the like (`BudgetsPage`).
fn spent_words(
    priced: i64,
    estimated: i64,
    unpriced_tokens: i64,
    budget: Option<&Budget>,
) -> String {
    let limit = budget.map(|b| format_money_e7(b.limit_e7));
    if priced == 0 && estimated == 0 && unpriced_tokens > 0 {
        return match limit {
            Some(l) => format!("no priced usage (budget {l})"),
            None => "no priced usage".into(),
        };
    }
    let lead = if priced == 0 && unpriced_tokens > 0 {
        "no priced usage".to_owned()
    } else {
        format!("{} priced", format_money_e7(priced))
    };
    match limit {
        Some(l) => format!("{lead} of {l}"),
        None => lead,
    }
}

fn budget_lines(
    budget: Option<&Budget>,
    counted: i64,
    none_text: &str,
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let Some(budget) = budget else {
        return vec![muted_line(fit(&format!("    {none_text}"), width), palette)];
    };
    let status = budget_status(budget, counted);
    // Amber only when the budget holds agents: over the limit with hard stop on.
    let holds = status.level == BudgetLevel::Over && budget.hard_stop;
    let style = if holds {
        amber_style(palette)
    } else {
        secondary_style(palette)
    };
    let stop = if budget.hard_stop {
        "stops runs"
    } else {
        "warns only"
    };
    let mut text = format!(
        "    {} {}%  {}  ·  warns at {}%, {stop}",
        bar(status.percent),
        status.percent,
        status.level.label(),
        budget.warn_percent
    );
    if status.blocks_new_runs {
        text.push_str("  ·  no room for a new run");
    }
    vec![Line::from(Span::styled(fit(&text, width), style))]
}

fn spending_hold(agent: &Agent) -> Option<&'static str> {
    agent.holds.iter().find_map(|hold| match hold {
        AgentHold::BudgetReached { .. } => Some("Held: the monthly limit is reached."),
        AgentHold::BudgetReserved { .. } => Some("Waiting for a running run to finish."),
        AgentHold::SpendFault => Some("Held: spend could not be recorded."),
        _ => None,
    })
}

fn fault_lines(fault: &SpendFault, width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        "▲ Spend could not be recorded",
        amber_style(palette).add_modifier(Modifier::BOLD),
    ))];
    for row in wrap_plain(
        &format!(
            "No new run starts in this company until you acknowledge this. Missing spend is not reconstructed. {}",
            clean(&fault.detail)
        ),
        width.saturating_sub(2),
    ) {
        lines.push(text_line(format!("  {row}"), palette));
    }
    lines.push(muted_line(
        format!("  Raised {}  ·  K Acknowledge", format_utc(fault.raised_at)),
        palette,
    ));
    lines.push(Line::raw(""));
    lines
}

fn budgets_body(
    app: &AppState,
    width: usize,
    palette: &Palette,
) -> (Vec<Line<'static>>, usize, usize) {
    let data = &app.company_data;
    let sp = &app.spending;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let rows: &[CostSummaryRow] = data.costs.as_deref().unwrap_or(&[]);
    let totals = total_costs(rows);
    if data.costs.is_none() {
        lines.push(muted_line("Costs could not be loaded.", palette));
        lines.push(Line::raw(""));
    }
    if totals.has_unpriced {
        for row in wrap_plain(
            &format!(
                "Some usage has no price reported: {} input and {} output tokens this month. It is shown as tokens, with no price, and is not counted in any dollar total or budget below.",
                format_tokens(totals.unpriced_input),
                format_tokens(totals.unpriced_output)
            ),
            width,
        ) {
            lines.push(text_line(row, palette));
        }
        lines.push(Line::raw(""));
    }
    if totals.has_estimated {
        for row in wrap_plain(
            &format!(
                "Estimates ({}) come from runs that ended without reporting usage. They are shown apart from priced spend and counted against budgets below.",
                format_money_e7(totals.estimated_e7)
            ),
            width,
        ) {
            lines.push(text_line(row, palette));
        }
        lines.push(Line::raw(""));
    }

    let company_budget = data
        .budgets
        .budgets
        .iter()
        .find(|b| b.scope == BudgetScope::Company);
    let mut selected_at = 0;
    let mut selected_rows = 1;

    lines.push(bold("Company, this month", palette));
    if sp.index == 0 {
        selected_at = lines.len();
        selected_rows = 3;
    }
    lines.push(row_line(
        sp.index == 0,
        spent_words(
            totals.priced_e7,
            totals.estimated_e7,
            totals.unpriced_input + totals.unpriced_output,
            company_budget,
        ),
        palette,
    ));
    if totals.has_estimated {
        lines.push(muted_line(
            format!(
                "    + {} estimated ({} counted against budget)",
                format_money_e7(totals.estimated_e7),
                format_money_e7(totals.counted_e7)
            ),
            palette,
        ));
    }
    lines.extend(budget_lines(
        company_budget,
        totals.counted_e7,
        "No company budget: nothing stops runs on total spend. Press Enter to set one.",
        width,
        palette,
    ));
    lines.push(Line::raw(""));

    lines.push(bold("By agent", palette));
    if app.company_data.agents.is_empty() {
        lines.push(muted_line(
            "No agents yet. Each agent can have its own monthly budget.",
            palette,
        ));
    }
    for (i, agent) in data.agents.iter().enumerate() {
        let selected = sp.index == i + 1;
        let row = rows.iter().find(|r| r.agent_id.as_ref() == Some(&agent.id));
        let budget = data
            .budgets
            .budgets
            .iter()
            .find(|b| b.scope == BudgetScope::Agent && b.agent_id.as_ref() == Some(&agent.id));
        let priced = row.map_or(0, |r| r.cost_e7);
        let estimated = row.map_or(0, |r| r.estimated_cost_e7);
        let tin = row.map_or(0, |r| r.unpriced_input_tokens);
        let tout = row.map_or(0, |r| r.unpriced_output_tokens);
        let before = lines.len();
        lines.push(row_line(
            selected,
            fit(
                &format!(
                    "{}  {}",
                    clean(&agent.name),
                    spent_words(priced, estimated, tin + tout, budget)
                ),
                width.saturating_sub(2),
            ),
            palette,
        ));
        if estimated > 0 {
            lines.push(muted_line(
                format!("    + {} estimated", format_money_e7(estimated)),
                palette,
            ));
        }
        if tin + tout > 0 {
            lines.push(muted_line(
                fit(
                    &format!(
                        "    no price reported: {} in / {} out tokens",
                        format_tokens(tin),
                        format_tokens(tout)
                    ),
                    width,
                ),
                palette,
            ));
        }
        lines.extend(budget_lines(
            budget,
            priced.saturating_add(estimated),
            if company_budget.is_some() {
                "No budget of its own. The company budget still applies."
            } else {
                "No budget of its own."
            },
            width,
            palette,
        ));
        if let Some(hold) = spending_hold(agent) {
            lines.push(Line::from(Span::styled(
                format!("    {hold}"),
                amber_style(palette),
            )));
        }
        if selected {
            selected_at = before;
            selected_rows = lines.len() - before;
        }
    }
    lines.push(Line::raw(""));

    let teams = crate::spending::budget_teams(app.api_level, &data.teams);
    if !teams.is_empty() {
        lines.push(bold("By team", palette));
        for (i, team) in teams.iter().enumerate() {
            let selected = sp.index == 1 + data.agents.len() + i;
            let people = crate::spending::team_people(&team.id, &data.agents, &data.teams);
            let (mut priced, mut estimated, mut unpriced) = (0i64, 0i64, 0i64);
            for person in &people {
                if let Some(r) = rows
                    .iter()
                    .find(|r| r.agent_id.as_ref() == Some(&person.id))
                {
                    priced = priced.saturating_add(r.cost_e7);
                    estimated = estimated.saturating_add(r.estimated_cost_e7);
                    unpriced = unpriced
                        .saturating_add(r.unpriced_input_tokens)
                        .saturating_add(r.unpriced_output_tokens);
                }
            }
            let budget = data
                .budgets
                .budgets
                .iter()
                .find(|b| b.scope == BudgetScope::Team && b.team_id.as_ref() == Some(&team.id));
            let before = lines.len();
            let count = if people.len() == 1 {
                "1 agent".to_owned()
            } else {
                format!("{} agents", people.len())
            };
            lines.push(row_line(
                selected,
                fit(
                    &format!(
                        "{} ({count})  {}",
                        clean(&team.name),
                        spent_words(priced, estimated, unpriced, budget)
                    ),
                    width.saturating_sub(2),
                ),
                palette,
            ));
            lines.extend(budget_lines(
                budget,
                priced.saturating_add(estimated),
                "No team budget. Its people's own budgets and the company's still apply.",
                width,
                palette,
            ));
            if selected {
                selected_at = before;
                selected_rows = lines.len() - before;
            }
        }
        lines.push(Line::raw(""));
    }

    lines.push(bold("Budget incidents", palette));
    if let Some(error) = sp.incidents_error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
    } else if sp.incidents_loading && sp.incidents.is_empty() {
        lines.push(muted_line("Loading incidents…", palette));
    } else if sp.incidents.is_empty() {
        for row in wrap_plain(
            "No warnings or stops yet. One is recorded when spend reaches a warning point or a limit.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    for (i, incident) in sp.incidents.iter().enumerate() {
        let selected = sp.index == 1 + data.agents.len() + teams.len() + i;
        let before = lines.len();
        lines.push(row_line(
            selected,
            incident_label(incident.kind).into(),
            palette,
        ));
        lines.push(muted_line(
            fit(&format!("    {}", incident_amounts(incident)), width),
            palette,
        ));
        let held = if incident.kind == zerohead_core::governance::BudgetIncidentKind::Blocked {
            incident
                .agent_id
                .as_ref()
                .map(|id| {
                    let name = data
                        .known()
                        .find(|a| &a.id == id)
                        .map_or("an agent".to_owned(), |a| clean(&a.name));
                    format!(" · {name} held")
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        lines.push(muted_line(
            fit(
                &format!(
                    "    {} · {} · {}{held}",
                    incident_budget_label(incident, &data.known_agents(), &data.teams),
                    incident.month,
                    format_utc(incident.created_at)
                ),
                width,
            ),
            palette,
        ));
        if selected {
            selected_at = before;
            selected_rows = 3;
        }
    }
    if sp.incidents_next.is_some() {
        lines.push(muted_line(
            if sp.incidents_loading {
                "Loading older incidents…"
            } else {
                "L Load older incidents"
            },
            palette,
        ));
    }
    (lines, selected_at, selected_rows)
}

fn priced_cell(row: &CostSummaryRow) -> String {
    let unpriced = row.unpriced_input_tokens + row.unpriced_output_tokens > 0;
    // Only unpriced usage or an estimate: no priced spend, so a dash, never $0.00.
    if row.cost_e7 == 0 && (unpriced || row.estimated_cost_e7 > 0) {
        "—".into()
    } else {
        format_money_e7(row.cost_e7)
    }
}

fn cost_table(
    title: &str,
    entries: Vec<(String, &CostSummaryRow)>,
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let mut lines = vec![bold(title, palette)];
    for (name, row) in entries {
        let priced = priced_cell(row);
        let gap = width
            .saturating_sub(Span::raw(name.as_str()).width() + Span::raw(priced.as_str()).width())
            .max(1);
        lines.push(fit_spans(
            vec![
                Span::styled(format!("  {name}"), text_style(palette)),
                Span::raw(" ".repeat(gap.saturating_sub(2))),
                Span::styled(priced, text_style(palette)),
            ],
            width,
        ));
        let mut extra = Vec::new();
        if row.estimated_cost_e7 > 0 {
            extra.push(format!(
                "+ {} estimated",
                format_money_e7(row.estimated_cost_e7)
            ));
        }
        if row.unpriced_input_tokens + row.unpriced_output_tokens > 0 {
            extra.push(format!(
                "no price reported: {} in / {} out tokens",
                format_tokens(row.unpriced_input_tokens),
                format_tokens(row.unpriced_output_tokens)
            ));
        }
        if !extra.is_empty() {
            lines.push(muted_line(
                fit(&format!("    {}", extra.join(" · ")), width),
                palette,
            ));
        }
    }
    lines.push(Line::raw(""));
    lines
}

fn costs_body(app: &AppState, width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let sp = &app.spending;
    let mut lines = vec![Line::from(vec![
        Span::styled("  f Period: ", muted_style(palette)),
        Span::styled(
            sp.period.label(),
            text_style(palette).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "  ({} / {} / {})",
                Period::ThisMonth.label(),
                Period::LastMonth.label(),
                Period::Last7Days.label()
            ),
            muted_style(palette),
        ),
    ])];
    lines.push(Line::raw(""));
    if let Some(error) = sp.costs_error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
        return lines;
    }
    if sp.costs_for != Some(sp.period) {
        lines.push(muted_line("Loading costs…", palette));
        return lines;
    }
    let totals = total_costs(&sp.by_agent);
    if sp.by_agent.is_empty() {
        lines.push(bold("No usage in this period", palette));
        lines.push(muted_line(
            "Costs appear here once agents run. Press f for another period.",
            palette,
        ));
        return lines;
    }
    let no_priced = totals.priced_e7 == 0 && (totals.has_unpriced || totals.has_estimated);
    lines.push(Line::from(vec![
        Span::styled("Priced total  ", muted_style(palette)),
        Span::styled(
            if no_priced {
                "no priced usage".to_owned()
            } else {
                format_money_e7(totals.priced_e7)
            },
            text_style(palette).add_modifier(Modifier::BOLD),
        ),
    ]));
    if totals.has_estimated {
        lines.push(Line::from(vec![
            Span::styled("Estimated total  ", muted_style(palette)),
            Span::styled(
                format_money_e7(totals.estimated_e7),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
        ]));
        for row in wrap_plain(
            "Estimates come from runs that ended without reporting usage. They are counted against budgets and kept apart from priced spend.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    if totals.has_unpriced {
        for row in wrap_plain(
            &format!(
                "Some usage has no price reported ({} input / {} output tokens). It appears as tokens and is not part of the dollar total.",
                format_tokens(totals.unpriced_input),
                format_tokens(totals.unpriced_output)
            ),
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
    }
    lines.push(Line::raw(""));

    let agent_entries = sp
        .by_agent
        .iter()
        .map(|row| {
            let name = match &row.agent_id {
                Some(id) => app.company_data.known().find(|a| &a.id == id).map_or_else(
                    || format!("Agent {}", id.as_str().chars().take(8).collect::<String>()),
                    |a| clean(&a.name),
                ),
                None => "No agent".into(),
            };
            (name, row)
        })
        .collect();
    lines.extend(cost_table("By agent", agent_entries, width, palette));

    let mut days: Vec<&CostSummaryRow> = sp.by_day.iter().collect();
    days.sort_by(|a, b| b.day.cmp(&a.day));
    let day_entries = days
        .into_iter()
        .map(|row| (row.day.clone().unwrap_or_else(|| "Unknown day".into()), row))
        .collect();
    lines.extend(cost_table("By day (UTC)", day_entries, width, palette));
    lines
}

fn usage_body(
    app: &AppState,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) -> (Vec<Line<'static>>, usize, usize) {
    let sp = &app.spending;
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(error) = sp.windows_error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
        return (lines, 0, 1);
    }
    let Some(windows) = sp.windows.as_ref() else {
        lines.push(muted_line("Loading usage…", palette));
        return (lines, 0, 1);
    };
    if sp.windows_stale {
        lines.push(muted_line(
            "Usage changed since it was read. Press r to reload.",
            palette,
        ));
        lines.push(Line::raw(""));
    }
    if windows.is_empty() {
        lines.push(bold("No usage windows reported yet", palette));
        for row in wrap_plain(
            "Agent types that report subscription usage (for example Claude Code, with its five-hour and seven-day windows) appear here after one of their runs reports it.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
        append_cooldowns_section(app, &mut lines, width, now_ms, palette);
        return (lines, 0, 1);
    }
    let flat = flat_windows(windows);
    let (mut selected_at, mut selected_rows) = (0, 1);
    for (adapter, list) in group_windows(windows) {
        let exhausted = list.iter().any(|w| window_exhausted(w, now_ms));
        lines.push(Line::from(vec![
            Span::styled(
                crate::team::adapter_label(adapter),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if exhausted {
                    "  held"
                } else {
                    "  running normally"
                },
                if exhausted {
                    amber_style(palette)
                } else {
                    muted_style(palette)
                },
            ),
        ]));
        for w in list {
            let selected = flat
                .get(sp.window_index)
                .is_some_and(|sel| std::ptr::eq(*sel, w));
            let before = lines.len();
            let full = window_exhausted(w, now_ms);
            let fill = w.used_pct.clamp(0.0, 100.0) as i64;
            lines.push(row_line(
                selected,
                format!(
                    "{}  {}  {}",
                    fit(&window_label(&w.label), 22),
                    bar(fill),
                    format_pct(w.used_pct)
                ),
                palette,
            ));
            let resets = match w.resets_at {
                Some(at) => format!(
                    "{} {}",
                    if at > now_ms {
                        "Resets"
                    } else {
                        "Reset time was"
                    },
                    format_utc(at)
                ),
                None => "No reset time reported".into(),
            };
            lines.push(muted_line(
                fit(
                    &format!(
                        "    {resets} · last observed {}",
                        ago_words(w.observed_at, now_ms)
                    ),
                    width,
                ),
                palette,
            ));
            if full && let Some(end) = window_hold_end(w) {
                let tail = if w.resets_at.is_none() {
                    " (no reset time was reported, so they are held for one hour from when it was seen)"
                } else if window_hold_capped(w) {
                    " (capped at 8 days from when it was seen)"
                } else {
                    ""
                };
                for row in wrap_plain(
                    &format!(
                        "This window is full. Agents of this type are held until it resets at {}{tail}. x Clear this limit",
                        format_utc(end)
                    ),
                    width.saturating_sub(4),
                ) {
                    lines.push(Line::from(Span::styled(
                        format!("    {row}"),
                        amber_style(palette),
                    )));
                }
            } else if w.used_pct >= 100.0 {
                lines.push(muted_line(
                    fit("    It was full when last seen, but its reset time has passed, so nothing is held for it now.", width),
                    palette,
                ));
            }
            if selected {
                selected_at = before;
                selected_rows = lines.len() - before;
            }
        }
        let held: Vec<String> = app
            .company_data
            .agents
            .iter()
            .filter(|a| a.adapter == adapter && a.usage_limited_until.is_some_and(|t| t > now_ms))
            .map(|a| clean(&a.name))
            .collect();
        if !held.is_empty() {
            lines.push(muted_line(
                fit(
                    &format!("  Held in this company: {}.", held.join(", ")),
                    width,
                ),
                palette,
            ));
        }
        lines.push(Line::raw(""));
    }
    append_cooldowns_section(app, &mut lines, width, now_ms, palette);
    (lines, selected_at, selected_rows)
}

fn append_cooldowns_section(
    app: &AppState,
    lines: &mut Vec<Line<'static>>,
    width: usize,
    now_ms: i64,
    palette: &Palette,
) {
    if app.api_level < crate::fallback::FALLBACK_MODELS_API_LEVEL {
        return;
    }
    let active: Vec<_> = app
        .spending
        .cooldowns
        .iter()
        .filter(|c| c.until_at > now_ms)
        .collect();
    if active.is_empty() {
        return;
    }
    lines.push(Line::raw(""));
    lines.push(bold("Active fallback cooldowns", palette));
    lines.push(muted_line(
        fit(
            "Tools on cooldown are skipped while a fallback covers. Press c to clear.",
            width,
        ),
        palette,
    ));
    for (idx, cd) in active.iter().enumerate() {
        let adapter_name = crate::team::adapter_label(cd.adapter);
        let target = if cd.model_key.is_empty() {
            adapter_name.to_owned()
        } else {
            format!("{adapter_name} ({})", cd.model_key)
        };
        let reason = crate::fallback::format_cooldown_reason(cd.reason);
        let selected = app.spending.windows.as_deref().unwrap_or(&[]).is_empty()
            && idx
                == app
                    .spending
                    .cooldown_index
                    .min(active.len().saturating_sub(1));
        lines.push(row_line(
            selected,
            fit(
                &format!("{target}  {reason} · until {}", format_utc(cd.until_at)),
                width,
            ),
            palette,
        ));
    }
}
