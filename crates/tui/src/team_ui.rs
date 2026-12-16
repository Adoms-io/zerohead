//! Ratatui rendering for Team (org tree, agent detail, onboarding, full agent form,
//! pause/resume, Run now) and Projects (list, create/edit).
//! Follows `DESIGN.md`: stone surfaces, water only for running dots, amber only for what needs you.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::Value;
use zerohead_core::governance::BudgetScope;
use zerohead_core::{Actor, AdapterKind, Agent, AgentStatus, AgentTrust, Run, RunStatus};

use crate::memory_ui::{clean, popup_block};

use crate::state::{
    AgentLineContext, AppState, ConnectionStatus, FaceRing, Screen, agent_line, ago_words,
    format_money_e7, held_by_company_budget, held_by_own_budget, held_by_spend_fault,
    pending_by_agent, short_ago, waiting_for_harness,
};
use crate::team::{
    self, AdapterChangeConfirm, AgentFormDialog, AgentFormField, AgentOnboardDialog,
    AgentRunNowConfirm, FolderPickerDialog, OnboardFocus, OnboardStep, PauseConfirm,
    ProjectFormDialog, ProjectFormFocus, SecretEditField, SettingInputKind, TeamOverlay,
    adapter_label, connect_first_notice, format_heartbeat, is_short_secret, spec_for, tool_line,
};
use crate::theme::Palette;

const MONTHS: [&str; 12] = [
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

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if app.screen == Screen::Projects {
        render_projects(frame, area, app, now_ms, palette);
    } else {
        render_team(frame, area, app, now_ms, palette);
    }
    if let Some(overlay) = app.team.overlay.as_ref() {
        render_overlay(frame, app, overlay, palette);
    }
}

pub fn keybar(app: &AppState) -> String {
    if let Some(overlay) = app.team.overlay.as_ref() {
        return match overlay {
            TeamOverlay::Onboard(d) if d.created.is_some() => {
                "Tab Switch  Enter Confirm  Esc Close".into()
            }
            TeamOverlay::Onboard(_) => {
                "Tab to a button, Enter presses it  ←→/↑↓ Pick  Esc Close".into()
            }
            TeamOverlay::AgentForm(f) if f.confirm_adapter.is_some() => {
                "Tab Move  Enter Confirm  Esc Keep current".into()
            }
            TeamOverlay::AgentForm(_) => {
                "Tab to Save  ←→/Space Change  r Replace  x Remove  Esc Close".into()
            }
            TeamOverlay::RunNow(_) | TeamOverlay::Pause(_) => {
                "Tab Move  Enter Confirm  Esc Go back".into()
            }
            TeamOverlay::ProjectForm(f) if f.can_browse => {
                "Tab Move  Ctrl+B Browse  Enter Next/Press  Esc Cancel".into()
            }
            TeamOverlay::ProjectForm(_) => "Tab to Save  Enter Next field  Esc Cancel".into(),
            TeamOverlay::FolderPicker(p) if p.creating_dir.is_some() => {
                "Enter Create folder  Esc Cancel".into()
            }
            TeamOverlay::FolderPicker(_) => {
                "↑/↓ Move  Enter Open  ← Up  h Hidden  r Root  n New  s Select  Esc Back".into()
            }
            TeamOverlay::Lifecycle(_) => "Tab Move  Enter Confirm  Esc Go back".into(),
            TeamOverlay::Move(d) if d.confirm.is_some() => {
                "Tab Move  Enter Confirm  Esc Go back".into()
            }
            TeamOverlay::Move(_) => "j/k Pick  Enter Choose  Esc Close".into(),
            TeamOverlay::Fallback(_) => {
                "←/→ Mode  a Add tool  d Remove  Enter Save  Esc Cancel".into()
            }
        };
    }
    if app.screen == Screen::Projects {
        "n New project  e Edit  j/k Move".into()
    } else if let Some(id) = app.team.open_agent.as_deref() {
        if app
            .company_data
            .archived_agents
            .iter()
            .any(|a| a.id.as_str() == id)
        {
            "u Restore  d Delete now  Esc Back".into()
        } else if app.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL {
            "e Edit  f Fallback  p Pause/Resume  R Run now  n New task  m Move  a Archive  Esc Back"
                .into()
        } else if app.api_level >= crate::teams::TEAMS_API_LEVEL {
            "e Edit  p Pause/Resume  R Run now  n New task  m Move  a Archive  Esc Back".into()
        } else if app.api_level >= team::ARCHIVE_API_LEVEL {
            "e Edit  p Pause/Resume  R Run now  n New task  a Archive  Esc Back".into()
        } else {
            "e Edit  p Pause/Resume  R Run now  n New task  Esc Back".into()
        }
    } else {
        "n New agent  R Run now  Enter Open  j/k Move".into()
    }
}

fn render_team(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if let Some(id) = app.team.open_agent.as_deref()
        && let Some(agent) = app.company_data.agents.iter().find(|a| a.id.as_str() == id)
    {
        render_agent_detail(frame, area, app, agent, now_ms, palette);
        return;
    }
    if let Some(id) = app.team.open_agent.as_deref()
        && let Some(agent) = app
            .company_data
            .archived_agents
            .iter()
            .find(|a| a.id.as_str() == id)
    {
        render_archived_agent(frame, area, app, agent, palette);
        return;
    }

    let mut lines = Vec::new();
    if !app.company_data.loaded {
        if matches!(app.connection, ConnectionStatus::Connected) {
            lines.push(bold("One moment.", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line("Loading team.", palette));
        } else {
            lines.push(bold("Team", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "Not connected to zerohead yet, so there is nothing to show.",
                palette,
            ));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let tree = crate::teams::team_tree(&app.company_data.agents, &app.company_data.teams);
    let rows = crate::teams::tree_agents(&tree);
    let n = rows.len();
    let unit = if n == 1 { "agent" } else { "agents" };
    lines.push(bold("Team", palette));
    lines.push(muted_line(format!("{n} {unit} in the org tree"), palette));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));

    let archived = &app.company_data.archived_agents;
    if rows.is_empty() {
        lines.push(bold("No agents yet", palette));
        lines.push(muted_line(
            "Hire your first AI agent to pick up tasks and run heartbeat sessions. Press n to create one.",
            palette,
        ));
        if archived.is_empty() {
            paint(frame, area, lines, 0, palette);
            return;
        }
    }

    let tasks_by_id: HashMap<&str, &str> = app
        .company_data
        .tasks
        .iter()
        .map(|t| (t.id.as_str(), t.title.as_str()))
        .collect();
    let mut running_by_agent: HashMap<&str, &Run> = HashMap::new();
    for run in &app.company_data.runs {
        if run.status == RunStatus::Running {
            running_by_agent.entry(run.agent_id.as_str()).or_insert(run);
        }
    }

    let selected_index = app
        .team
        .agent_index
        .min((rows.len() + archived.len()).saturating_sub(1));
    let mut selected_at = 0usize;

    let mut next_agent = 0usize;
    for tree_row in &tree {
        let row = match tree_row {
            crate::teams::TreeRow::Team {
                team: t,
                depth,
                members,
            } => {
                let indent = "  ".repeat((*depth).min(4));
                let branch = if *depth > 0 { "└ " } else { "" };
                lines.push(Line::from(vec![
                    Span::styled(format!("{indent}{branch}"), muted_style(palette)),
                    Span::styled(
                        format!("Team {}", t.name),
                        secondary_style(palette).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            "  {}",
                            crate::teams::team_line(
                                t,
                                *members,
                                &app.company_data.teams,
                                &app.company_data.agents
                            )
                        ),
                        muted_style(palette),
                    ),
                ]));
                continue;
            }
            crate::teams::TreeRow::Agent(row) => row,
        };
        let idx = next_agent;
        next_agent += 1;
        let agent = row.agent;
        let selected = idx == selected_index;
        if selected {
            selected_at = lines.len();
        }
        let running_run = running_by_agent.get(agent.id.as_str()).copied();
        let task_title = running_run
            .and_then(|r| r.task_id.as_ref())
            .and_then(|tid| tasks_by_id.get(tid.as_str()).copied());
        let waiting = if agent.status == AgentStatus::Active {
            waiting_for_harness(agent, app.harnesses.as_deref())
        } else {
            None
        };
        let state_line = agent_line(
            agent,
            &AgentLineContext {
                running_run,
                task_title,
                pending_approvals: pending_by_agent(&app.company_data.approvals, agent.id.as_str()),
                now_ms,
                waiting_for: waiting,
                zone: &app.local_zone,
            },
        );

        let indent = "  ".repeat(row.depth.min(4));
        let branch = if row.depth > 0 { "└ " } else { "" };
        let (dot, dot_style) = match state_line.ring {
            Some(FaceRing::Working) => ("● ", water_style(palette)),
            Some(FaceRing::You) => ("● ", amber_style(palette)),
            None => ("○ ", muted_style(palette)),
        };

        let (uses_or, raw_model) =
            crate::models::config_model_for_catalog(agent.adapter, &agent.adapter_config);
        let adapter_text = match (uses_or, raw_model) {
            (true, Some(slug)) => {
                let label = crate::models::openrouter_display_label(
                    &app.model_catalogs.openrouter_models(),
                    slug,
                );
                crate::openrouter::line(adapter_label(agent.adapter), &label)
            }
            (true, None) => crate::openrouter::line(adapter_label(agent.adapter), ""),
            (false, Some(m)) => {
                let catalog = app.model_catalogs.harness_catalog(agent.adapter);
                let label = crate::models::model_display_label(agent.adapter, &catalog.models, m);
                format!("{} · {label}", adapter_label(agent.adapter))
            }
            (false, None) => adapter_label(agent.adapter).to_owned(),
        };
        let status_word = match agent.status {
            AgentStatus::Active => "Active",
            AgentStatus::Paused => "Paused",
        };
        let reports_text = if row.direct_reports > 0 {
            let w = if row.direct_reports == 1 {
                "direct report"
            } else {
                "direct reports"
            };
            format!(" · {} {w}", row.direct_reports)
        } else {
            String::new()
        };

        let row_style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette).add_modifier(Modifier::BOLD)
        };
        let title_style = if selected {
            row_style
        } else {
            secondary_style(palette)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{indent}{branch}"), muted_style(palette)),
            Span::styled(dot, dot_style),
            Span::styled(agent.name.clone(), row_style),
            Span::styled(format!("  {}  [{status_word}]", agent.title), title_style),
        ]));

        let state_style = if state_line.needs_you {
            amber_style(palette)
        } else {
            muted_style(palette)
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{indent}{}  ", if row.depth > 0 { "  " } else { "" }),
                muted_style(palette),
            ),
            Span::styled(state_line.text, state_style),
            Span::styled(
                format!(
                    "  ·  {adapter_text}  ·  {}{reports_text}",
                    format_heartbeat(agent.heartbeat_interval_s)
                ),
                muted_style(palette),
            ),
        ]));

        if let Some(tool) = waiting {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{indent}{}  ", if row.depth > 0 { "  " } else { "" }),
                    muted_style(palette),
                ),
                Span::styled(
                    connect_first_notice(&tool.label, &agent.name),
                    secondary_style(palette),
                ),
            ]));
        }
    }

    // The archive, after the tree: each agent and the day it is deleted for good.
    if !archived.is_empty() {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            format!("Archived ({})", archived.len()),
            palette,
        ));
        for (offset, agent) in archived.iter().enumerate() {
            let selected = rows.len() + offset == selected_index;
            if selected {
                selected_at = lines.len();
            }
            let name_style = if selected {
                text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                secondary_style(palette)
            };
            let when = agent
                .archived_at
                .map(|at| team::deleted_on(at, Some(&app.local_zone)))
                .unwrap_or_default();
            lines.push(Line::from(vec![
                Span::styled("○ ", muted_style(palette)),
                Span::styled(agent.name.clone(), name_style),
                Span::styled(
                    format!("  {}  ·  Deleted for good on {when}", agent.title),
                    muted_style(palette),
                ),
            ]));
        }
    }

    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height),
        palette,
    );
}

/// An archived agent's page: who it was and when it goes. Nothing here runs it.
fn render_archived_agent(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    agent: &Agent,
    palette: &Palette,
) {
    let mut lines: Vec<Line<'static>> = vec![
        muted_line(format!("Team / {} (archived)", agent.name), palette),
        Line::from(vec![
            Span::styled("○ ", muted_style(palette)),
            Span::styled(
                agent.name.clone(),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {}", agent.title), secondary_style(palette)),
        ]),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));
    let when = agent
        .archived_at
        .map(|at| team::deleted_on(at, Some(&app.local_zone)))
        .unwrap_or_default();
    lines.push(text_line(
        format!("Archived. Deleted for good on {when}."),
        palette,
    ));
    lines.push(muted_line(
        "It does not work, and nothing wakes it. Press u to restore it, paused, or d to delete it now.",
        palette,
    ));
    paint(frame, area, lines, 0, palette);
}

fn render_agent_detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    agent: &Agent,
    now_ms: i64,
    palette: &Palette,
) {
    let running_run = app
        .company_data
        .runs
        .iter()
        .find(|r| r.agent_id == agent.id && r.status == RunStatus::Running);
    let task_title = running_run
        .and_then(|r| r.task_id.as_ref())
        .and_then(|tid| app.company_data.tasks.iter().find(|t| &t.id == tid))
        .map(|t| t.title.as_str());
    let waiting = if agent.status == AgentStatus::Active {
        waiting_for_harness(agent, app.harnesses.as_deref())
    } else {
        None
    };
    let state_line = agent_line(
        agent,
        &AgentLineContext {
            running_run,
            task_title,
            pending_approvals: pending_by_agent(&app.company_data.approvals, agent.id.as_str()),
            now_ms,
            waiting_for: waiting,
            zone: &app.local_zone,
        },
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(muted_line(format!("Team / {}", agent.name), palette));

    let (dot, dot_style) = match state_line.ring {
        Some(FaceRing::Working) => ("● ", water_style(palette)),
        Some(FaceRing::You) => ("● ", amber_style(palette)),
        None => ("○ ", muted_style(palette)),
    };
    let status_word = match agent.status {
        AgentStatus::Active => "Active",
        AgentStatus::Paused => "Paused",
    };
    let trust_word = match agent.trust {
        AgentTrust::Trusted => "Trusted (writes directly)",
        AgentTrust::Low => "Low (waits for approval)",
    };

    lines.push(Line::from(vec![
        Span::styled(dot, dot_style),
        Span::styled(
            agent.name.clone(),
            text_style(palette).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}  [{status_word}]", agent.title),
            secondary_style(palette),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        state_line.text,
        if state_line.needs_you {
            amber_style(palette)
        } else {
            secondary_style(palette)
        },
    )));

    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    if let Some(tool) = waiting {
        lines.push(text_line(
            connect_first_notice(&tool.label, &agent.name),
            palette,
        ));
    }
    if agent.status == AgentStatus::Active
        && app.company_data.openrouter_key_set == Some(false)
        && crate::openrouter::needs_install_key(agent.adapter, &agent.adapter_config)
    {
        lines.push(text_line(
            format!(
                "Waiting for an OpenRouter key. {} starts no run until you add one in Settings → OpenRouter.",
                agent.name
            ),
            palette,
        ));
    }
    if held_by_spend_fault(agent) {
        lines.push(Line::from(Span::styled(
            "Held: spend could not be recorded for this company.",
            amber_style(palette),
        )));
    } else if held_by_company_budget(agent) {
        lines.push(Line::from(Span::styled(
            "Held: the company's monthly budget is spent.",
            amber_style(palette),
        )));
    } else if crate::state::held_by_team_budget(agent) {
        lines.push(Line::from(Span::styled(
            "Held: its team's monthly budget is spent.",
            amber_style(palette),
        )));
    } else if held_by_own_budget(agent) {
        lines.push(Line::from(Span::styled(
            "Held: this agent's monthly budget is spent.",
            amber_style(palette),
        )));
    }

    lines.push(Line::raw(""));

    // Metadata
    let (uses_or, raw_model) =
        crate::models::config_model_for_catalog(agent.adapter, &agent.adapter_config);
    let adapter_text = match (uses_or, raw_model) {
        (true, Some(slug)) => {
            let label = crate::models::openrouter_display_label(
                &app.model_catalogs.openrouter_models(),
                slug,
            );
            crate::openrouter::line(adapter_label(agent.adapter), &label)
        }
        (true, None) => crate::openrouter::line(adapter_label(agent.adapter), ""),
        (false, Some(m)) => {
            let catalog = app.model_catalogs.harness_catalog(agent.adapter);
            let label = crate::models::model_display_label(agent.adapter, &catalog.models, m);
            format!("{} ({label})", adapter_label(agent.adapter))
        }
        (false, None) => adapter_label(agent.adapter).to_owned(),
    };
    let manager_name = agent
        .reports_to
        .as_ref()
        .and_then(|mid| app.company_data.agents.iter().find(|a| &a.id == mid))
        .map(|m| m.name.as_str())
        .unwrap_or("Top of org");
    let direct_reports: Vec<&str> = app
        .company_data
        .agents
        .iter()
        .filter(|other| other.reports_to.as_ref() == Some(&agent.id))
        .map(|other| other.name.as_str())
        .collect();

    lines.push(meta_pair("Adapter", &adapter_text, palette));
    if app.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL
        && crate::fallback::is_harness_adapter(agent.adapter)
    {
        let fb_summary = crate::fallback::summarize_agent_fallback(
            agent,
            &app.company_data.default_fallback_chain,
        );
        lines.push(meta_pair("Fallback", &fb_summary, palette));
    }
    lines.push(meta_pair("Memory trust", trust_word, palette));
    lines.push(meta_pair(
        "Heartbeat",
        &format_heartbeat(agent.heartbeat_interval_s),
        palette,
    ));
    lines.push(meta_pair("Reports to", manager_name, palette));
    if app.api_level >= crate::team::AGENT_PROJECTS_API_LEVEL {
        // The projects the agent is attached to, and the one a task without its own joins.
        let attached: Vec<&str> = agent
            .project_ids
            .iter()
            .filter_map(|id| {
                app.company_data
                    .projects
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.name.as_str())
            })
            .collect();
        let word = if attached.is_empty() {
            "None".to_owned()
        } else if let Some(default) = agent
            .default_project_id
            .as_ref()
            .and_then(|id| app.company_data.projects.iter().find(|p| &p.id == id))
        {
            format!("{}, default: {}", attached.join(", "), default.name)
        } else {
            attached.join(", ")
        };
        lines.push(meta_pair("Projects", &word, palette));
    }
    if agent.independent {
        // Its memory is read in the app (`plan/14`).
        lines.push(meta_pair(
            "Works",
            "Works on its own, with its own memory (read it in the app)",
            palette,
        ));
    }
    if !direct_reports.is_empty() {
        lines.push(meta_pair(
            "Direct reports",
            &direct_reports.join(", "),
            palette,
        ));
    }
    let show_use_all_connectors = app.api_level
        < crate::connectors::CONNECTOR_TOOL_CONTROLS_API_LEVEL
        || app.company_data.granular_connector_access_company == Some(true);
    if show_use_all_connectors && let Some(company) = app.company_data.use_all_connectors_company {
        lines.push(meta_pair(
            "Uses every connector",
            &own_instructions_words(agent.use_all_connectors, company),
            palette,
        ));
    }
    if app.api_level >= crate::team::SUBAGENT_CONTROL_API_LEVEL
        && !agent.independent
        && let Some(company) = app.company_data.full_subagent_control_company
    {
        let value = if agent.trust == zerohead_core::AgentTrust::Low {
            "Unavailable (low trust)".to_owned()
        } else {
            own_instructions_words(agent.full_subagent_control, company)
        };
        lines.push(meta_pair("Full sub-agent control", &value, palette));
    }

    // Budget
    lines.push(Line::raw(""));
    lines.push(bold("Budget", palette));
    let agent_budget = app
        .company_data
        .budgets
        .budgets
        .iter()
        .find(|b| b.scope == BudgetScope::Agent && b.agent_id.as_ref() == Some(&agent.id));
    let spend_row = app
        .company_data
        .costs
        .as_ref()
        .and_then(|rows| rows.iter().find(|r| r.agent_id.as_ref() == Some(&agent.id)));
    let spend_text = match spend_row {
        Some(r) => {
            let counted = r.cost_e7.saturating_add(r.estimated_cost_e7);
            let unpriced = r.unpriced_input_tokens > 0 || r.unpriced_output_tokens > 0;
            if counted == 0 && unpriced {
                "Unpriced usage this month".to_owned()
            } else if unpriced {
                format!("{} this month, some unpriced", format_money_e7(counted))
            } else {
                format!("{} this month", format_money_e7(counted))
            }
        }
        None => "No recorded spend this month".to_owned(),
    };
    if let Some(budget) = agent_budget {
        let stop_word = if budget.hard_stop {
            "stops runs at limit"
        } else {
            "warns only"
        };
        lines.push(text_line(
            format!(
                "Monthly limit {} ({stop_word}, warns at {}%, reserves {}). {spend_text}.",
                format_money_e7(budget.limit_e7),
                budget.warn_percent,
                format_money_e7(budget.reservation_e7),
            ),
            palette,
        ));
    } else {
        lines.push(muted_line(
            format!("No agent budget set. {spend_text}."),
            palette,
        ));
    }

    // Adapter settings (secrets strictly shown as [set], never revealed)
    lines.push(Line::raw(""));
    lines.push(bold("Adapter settings", palette));
    let spec = spec_for(agent.adapter);
    let mut any_setting = false;
    for field in spec.fields {
        let val = if field.key == "effort" && agent.adapter == AdapterKind::Pi {
            agent
                .adapter_config
                .get("effort")
                .or_else(|| agent.adapter_config.get("thinking"))
        } else {
            agent.adapter_config.get(field.key)
        };
        let Some(val) = val else {
            continue;
        };
        let display = match val {
            Value::Bool(b) => if *b { "On" } else { "Off" }.to_owned(),
            Value::String(s) if !s.is_empty() => {
                if field.key == "model" {
                    let (uses_or, slug_or_id) = crate::models::config_model_for_catalog(
                        agent.adapter,
                        &agent.adapter_config,
                    );
                    if uses_or {
                        let slug = slug_or_id.unwrap_or("");
                        crate::models::openrouter_display_label(
                            &app.model_catalogs.openrouter_models(),
                            slug,
                        )
                    } else {
                        let catalog = app.model_catalogs.harness_catalog(agent.adapter);
                        crate::models::model_display_label(agent.adapter, &catalog.models, s)
                    }
                } else if field.key == "effort" {
                    crate::models::effort_str_label(s)
                        .map(str::to_owned)
                        .unwrap_or_else(|| s.clone())
                } else {
                    s.clone()
                }
            }
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        any_setting = true;
        lines.push(meta_pair(field.label, &display, palette));
    }
    let secret_rows = team::rows_from_config(&agent.adapter_config, spec.list.key);
    if !secret_rows.is_empty() {
        any_setting = true;
        lines.push(muted_line(spec.list.label, palette));
        for row in secret_rows {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(row.name, text_style(palette)),
                Span::styled("  [set]", muted_style(palette)),
            ]));
        }
    }
    if !any_setting {
        lines.push(muted_line(
            "No settings: this agent uses the defaults.",
            palette,
        ));
    }

    // Instructions
    lines.push(Line::raw(""));
    lines.push(bold("Instructions", palette));
    if let Some(company) = app.company_data.own_instructions_company {
        lines.push(meta_pair(
            "Can change its own instructions",
            &own_instructions_words(agent.can_edit_own_instructions, company),
            palette,
        ));
    }
    if agent.instructions.trim().is_empty() {
        lines.push(muted_line("No instructions yet.", palette));
    } else {
        if let Some(byline) =
            instructions_byline(agent, &app.company_data.known_agents(), &app.local_zone)
        {
            lines.push(muted_line(byline, palette));
        }
        for line in agent.instructions.lines() {
            lines.push(Line::from(Span::styled(
                line.to_owned(),
                secondary_style(palette),
            )));
        }
    }

    // Recent runs (read-only; never marks runs seen)
    lines.push(Line::raw(""));
    lines.push(bold("Recent runs", palette));
    let mut agent_runs: Vec<&Run> = app
        .company_data
        .runs
        .iter()
        .filter(|r| r.agent_id == agent.id)
        .collect();
    agent_runs.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    if agent_runs.is_empty() {
        lines.push(muted_line("No runs yet.", palette));
    } else {
        for run in agent_runs.into_iter().take(10) {
            let task_words = run
                .task_id
                .as_ref()
                .and_then(|tid| app.company_data.tasks.iter().find(|t| &t.id == tid))
                .map(|t| format!("#{} {}", t.number, t.title))
                .unwrap_or_else(|| "Heartbeat".into());
            let ago = short_ago(run.finished_at.unwrap_or(run.created_at), now_ms);
            let mut spans = Vec::new();
            match run.status {
                RunStatus::Running => spans.push(Span::styled("● ", water_style(palette))),
                RunStatus::Failed | RunStatus::TimedOut => {
                    spans.push(Span::styled("▲ ", text_style(palette)));
                }
                _ => spans.push(Span::styled("○ ", muted_style(palette))),
            }
            spans.push(Span::styled(
                format!("{}  {task_words}", run_status_word(run.status)),
                text_style(palette),
            ));
            spans.push(Span::styled(format!("  ({ago})"), muted_style(palette)));
            if let Some(cost) = run.cost_e7 {
                spans.push(Span::styled(
                    format!("  {}", format_money_e7(cost)),
                    muted_style(palette),
                ));
            }
            lines.push(Line::from(spans));
        }
    }

    let offset = crate::state::log_offset(app, wrapped_rows(&lines, area.width), area.height);
    paint(frame, area, lines, offset, palette);
}

/// The effective value, and where it comes from: "Company setting (Off)", "On" or "Off".
fn own_instructions_words(own: Option<bool>, company: bool) -> String {
    match own {
        None => format!("Company setting ({})", if company { "On" } else { "Off" }),
        Some(true) => "On".into(),
        Some(false) => "Off".into(),
    }
}

fn instructions_byline(agent: &Agent, agents: &[Agent], zone: &TimeZone) -> Option<String> {
    if agent.instructions.is_empty() {
        return None;
    }
    let author = agent.instructions_author.as_ref()?;
    let Actor::Agent(id) = author else {
        return None;
    };
    let author_name = if id == &agent.id {
        agent.name.as_str()
    } else {
        agents
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.name.as_str())
            .unwrap_or(agent.name.as_str())
    };
    let at = agent.instructions_updated_at.unwrap_or(agent.updated_at);
    let date = format_long_date(at, zone);
    Some(format!("Written by {author_name} on {date}"))
}

fn format_long_date(ms: i64, zone: &TimeZone) -> String {
    if let Ok(ts) = jiff::Timestamp::from_millisecond(ms) {
        let dt = ts.to_zoned_datetime(zone.clone());
        let month = (dt.month() as usize).saturating_sub(1).min(11);
        return format!("{} {} {}", dt.day(), MONTHS[month], dt.year());
    }
    "unknown date".into()
}

fn render_projects(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    let mut lines = Vec::new();
    if !app.company_data.loaded {
        if matches!(app.connection, ConnectionStatus::Connected) {
            lines.push(bold("One moment.", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line("Loading projects.", palette));
        } else {
            lines.push(bold("Projects", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "Not connected to zerohead yet, so there is nothing to show.",
                palette,
            ));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    lines.push(bold("Projects", palette));
    lines.push(muted_line(
        "Working folders on this machine where agents run tasks.",
        palette,
    ));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));

    let projects = &app.company_data.projects;
    if projects.is_empty() {
        lines.push(bold("No projects yet", palette));
        lines.push(muted_line(
            "Add a working folder so tasks can run inside your repository. Press n to create one.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }

    let selected_index = app.team.project_index.min(projects.len() - 1);
    let mut selected_at = 0usize;
    for (idx, project) in projects.iter().enumerate() {
        let selected = idx == selected_index;
        if selected {
            selected_at = lines.len();
        }
        let head_style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette).add_modifier(Modifier::BOLD)
        };
        lines.push(Line::from(vec![
            Span::styled(project.name.clone(), head_style),
            Span::styled(
                format!("  [{}]", project.environment),
                if selected {
                    head_style
                } else {
                    muted_style(palette)
                },
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled(format!("  {}", project.path), secondary_style(palette)),
            Span::styled(
                format!("  ·  Updated {}", ago_words(project.updated_at, now_ms)),
                muted_style(palette),
            ),
        ]));
    }
    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height),
        palette,
    );
}

// ---- Overlays --------------------------------------------------------------

fn render_overlay(frame: &mut Frame, app: &AppState, overlay: &TeamOverlay, palette: &Palette) {
    match overlay {
        TeamOverlay::Onboard(d) => render_onboard(frame, d, palette),
        TeamOverlay::AgentForm(f) => render_agent_form(frame, app, f, palette),
        TeamOverlay::RunNow(c) => render_run_now(frame, c, palette),
        TeamOverlay::Pause(c) => render_pause(frame, c, palette),
        TeamOverlay::ProjectForm(f) => render_project_form(frame, f, palette),
        TeamOverlay::FolderPicker(p) => render_folder_picker(frame, p, palette),
        TeamOverlay::Lifecycle(c) => crate::confirm::render(frame, c, palette),
        TeamOverlay::Move(d) => render_move(frame, d, palette),
        TeamOverlay::Fallback(d) => render_fallback_dialog(frame, d, palette),
    }
}

fn render_fallback_dialog(
    frame: &mut Frame,
    d: &crate::fallback::FallbackDialog,
    palette: &Palette,
) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(64);
    let h = (d.chain.len() as u16 + 11).min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" Fallback models · {} ", d.agent_name))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        Line::from(vec![
            Span::styled("Mode: ", muted_style(palette)),
            Span::styled(
                format!("< {} >", crate::fallback::mode_label(d.mode)),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::raw(""),
    ];
    if d.mode == zerohead_core::FallbackMode::Off {
        lines.push(muted_line(
            "Fallback is off. This agent will wait for its primary model.",
            palette,
        ));
    } else if d.chain.is_empty() {
        lines.push(muted_line(
            if d.mode == zerohead_core::FallbackMode::Inherit {
                "No custom list — follows company default. Press a to add a tool."
            } else {
                "No fallback models yet. Press a to add a connected tool."
            },
            palette,
        ));
    } else {
        for (i, target) in d.chain.iter().enumerate() {
            lines.push(text_line(
                format!(
                    "  {}. {}",
                    i + 1,
                    crate::fallback::format_fallback_target(target)
                ),
                palette,
            ));
        }
    }
    if let Some(err) = d.error.as_deref() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("▲ {err}"),
            amber_style(palette),
        )));
    }
    lines.push(Line::raw(""));
    lines.push(muted_line(
        if d.submitting {
            "Saving…"
        } else {
            "←/→ Mode  a Add tool  d Remove  Enter Save  Esc Cancel"
        },
        palette,
    ));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// `m`: the teams to move an agent to, then the shared confirmation.
fn render_move(frame: &mut Frame, d: &crate::teams::MoveDialog, palette: &Palette) {
    if let Some(confirm) = d.confirm.as_ref() {
        crate::confirm::render(frame, confirm, palette);
        return;
    }
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(62);
    let h = (d.choices.len() as u16 + 6).min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" Move {} ", d.agent_name))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        bold(&format!("Which team is {} in?", d.agent_name), palette),
        muted_line("It reports to the agent above its team.", palette),
        Line::raw(""),
    ];
    for (i, (id, path, above)) in d.choices.iter().enumerate() {
        let mark = if id == &d.from { "  (now)" } else { "" };
        let style = if i == d.index {
            text_style(palette).add_modifier(Modifier::REVERSED)
        } else {
            text_style(palette)
        };
        let under = if id.is_some() {
            format!("  under {above}")
        } else {
            String::new()
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {path} "), style),
            Span::styled(format!("{under}{mark}"), muted_style(palette)),
        ]));
    }
    let at = 3 + d.index;
    paint_on(
        frame,
        inner,
        lines,
        at.saturating_sub(inner.height as usize - 1) as u16,
        palette.raised_bg,
    );
}

fn render_onboard(frame: &mut Frame, d: &AgentOnboardDialog, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(72);
    let h = area.height.saturating_sub(2).clamp(14, 24);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);

    let step_label = if d.created.is_some() {
        " New agent · Ready ".to_owned()
    } else {
        format!(" New agent · {} of {} ", d.step_index + 1, d.steps.len())
    };
    let block = Block::default()
        .title(step_label)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(agent) = d.created.as_ref() {
        lines.push(Line::from(vec![
            Span::styled("● ", water_style(palette)),
            Span::styled(
                format!("Meet {}", agent.name),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
        ]));
        lines.push(muted_line(
            "It starts by reading your company's memory and writing its own instructions.",
            palette,
        ));
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![
            button(
                &format!("Open {}", agent.name),
                d.focus == OnboardFocus::MeetOpen,
                palette,
            ),
            Span::raw("  "),
            button("Done", d.focus == OnboardFocus::MeetDone, palette),
        ]));
        paint_on(frame, inner, lines, 0, palette.raised_bg);
        return;
    }

    let (title, subtitle) = match d.current_step() {
        OnboardStep::Role => (
            "What should it do?",
            "Give it a name and one line so you and the team know what to hand it.",
        ),
        OnboardStep::Tool => (
            "Which tool runs it?",
            "Each run uses the command-line tool you connected on this computer.",
        ),
        OnboardStep::Manager => (
            "Who does it report to?",
            "It can see tasks assigned to itself and anyone below it in the tree.",
        ),
    };
    lines.push(bold(title, palette));
    lines.push(muted_line(subtitle, palette));
    lines.push(Line::raw(""));
    // The row of the chosen option, so a long list scrolls to keep it in view.
    let mut choice_row = 0;

    match d.current_step() {
        OnboardStep::Role => {
            lines.push(field_label("Name", d.focus == OnboardFocus::Name, palette));
            lines.push(input_value(
                &d.name,
                "Ada",
                d.focus == OnboardFocus::Name,
                palette,
            ));
            lines.push(Line::raw(""));
            lines.push(field_label(
                "What it does",
                d.focus == OnboardFocus::Role,
                palette,
            ));
            lines.push(input_value(
                &d.role,
                "Builds and tests changes in the main repo",
                d.focus == OnboardFocus::Role,
                palette,
            ));
        }
        OnboardStep::Tool => {
            if !d.harnesses_known {
                lines.push(muted_line("Checking connected agent tools…", palette));
            } else if d.connected_tools.is_empty() {
                lines.push(text_line(
                    "No agent tool is connected yet. Connect one first so this agent can run.",
                    palette,
                ));
                lines.push(muted_line(
                    "Or choose More settings on step 1 for HTTP or Process agents.",
                    palette,
                ));
            } else {
                for (i, tool) in d.connected_tools.iter().enumerate() {
                    let chosen = i == d.tool_index;
                    if chosen {
                        choice_row = lines.len();
                    }
                    let mark = if chosen { "◉ " } else { "○ " };
                    let focused = d.focus == OnboardFocus::Choice && chosen;
                    lines.push(Line::from(Span::styled(
                        format!("{mark}{}", tool.label),
                        if focused {
                            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
                        } else if chosen {
                            text_style(palette).add_modifier(Modifier::BOLD)
                        } else {
                            secondary_style(palette)
                        },
                    )));
                }
                if let Some(info) = d.connected_tools.get(d.tool_index) {
                    lines.push(Line::raw(""));
                    lines.push(muted_line(tool_line(info), palette));
                }
            }
        }
        OnboardStep::Manager => {
            for (i, (_, label)) in d.manager_options.iter().enumerate() {
                let chosen = i == d.manager_index;
                if chosen {
                    choice_row = lines.len();
                }
                let mark = if chosen { "◉ " } else { "○ " };
                let focused = d.focus == OnboardFocus::Choice && chosen;
                lines.push(Line::from(Span::styled(
                    format!("{mark}{label}"),
                    if focused {
                        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else if chosen {
                        text_style(palette).add_modifier(Modifier::BOLD)
                    } else {
                        secondary_style(palette)
                    },
                )));
            }
        }
    }

    // Everything from here is pinned below the list: the wake sentence and the buttons stay in
    // view however many agents there are.
    let body_len = lines.len();
    if d.is_last_step() && !d.no_tool_available() {
        lines.push(Line::raw(""));
        lines.push(text_line(
            "It starts by reading your company's memory and writing its own instructions. Creating wakes it once.",
            palette,
        ));
    }

    if let Some(err) = d.error.as_deref() {
        lines.push(Line::raw(""));
        lines.push(text_line(format!("▲ {err}"), palette));
    } else if d.submitting {
        lines.push(Line::raw(""));
        lines.push(muted_line("Creating…", palette));
    }

    lines.push(Line::raw(""));
    let mut actions: Vec<Span<'static>> = Vec::new();
    if d.step_index == 0 {
        actions.push(button(
            "More settings",
            d.focus == OnboardFocus::MoreSettings,
            palette,
        ));
    } else {
        actions.push(button("Back", d.focus == OnboardFocus::Secondary, palette));
    }
    if !(d.current_step() == OnboardStep::Tool && d.no_tool_available())
        && !(d.is_last_step() && d.no_tool_available())
    {
        actions.push(Span::raw("  "));
        let primary_label = if d.submitting {
            "Creating…"
        } else if d.is_last_step() {
            "Create agent"
        } else {
            "Continue"
        };
        actions.push(button(
            primary_label,
            d.focus == OnboardFocus::Primary,
            palette,
        ));
    }
    lines.push(Line::from(actions));
    let foot = lines.split_off(body_len);
    let foot_h = u16::try_from(wrapped_rows(&foot, inner.width)).unwrap_or(u16::MAX);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(foot_h.min(inner.height.saturating_sub(1))),
        ])
        .split(inner);
    // `choice_row` counts lines, and a long label wraps to more than one row.
    let choice_row = wrapped_rows(&lines[..choice_row.min(lines.len())], parts[0].width);
    let scroll = into_view(choice_row, parts[0].height);
    paint_on(frame, parts[0], lines, scroll, palette.raised_bg);
    paint_on(frame, parts[1], foot, 0, palette.raised_bg);
}

fn render_agent_form(frame: &mut Frame, app: &AppState, form: &AgentFormDialog, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(76);
    let h = area.height.saturating_sub(2).clamp(14, 34);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);

    let title = if form.editing_id.is_some() {
        format!(" Edit {} ", form.name.trim())
    } else {
        " New agent ".to_owned()
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let focused = form.focused();
    let spec = spec_for(form.adapter);

    let mut body: Vec<Line<'static>> = Vec::new();
    let mut focus_row = 0usize;

    let push_field = |is_focused: bool,
                      label: &str,
                      value_line: Line<'static>,
                      body: &mut Vec<Line<'static>>,
                      focus_row: &mut usize| {
        if is_focused {
            *focus_row = body.len();
        }
        body.push(field_label(label, is_focused, palette));
        body.push(value_line);
    };

    push_field(
        focused == AgentFormField::Name,
        "Name",
        input_value(&form.name, "Ada", focused == AgentFormField::Name, palette),
        &mut body,
        &mut focus_row,
    );
    push_field(
        focused == AgentFormField::Title,
        "Title",
        input_value(
            &form.title,
            "Staff Engineer",
            focused == AgentFormField::Title,
            palette,
        ),
        &mut body,
        &mut focus_row,
    );
    push_field(
        focused == AgentFormField::ReportsTo,
        "Reports to",
        picker_value(
            form.manager_label(),
            focused == AgentFormField::ReportsTo,
            palette,
        ),
        &mut body,
        &mut focus_row,
    );
    if form.fields().contains(&AgentFormField::Independent) {
        let word = if form.independent {
            "Yes: outside the team, with its own memory"
        } else {
            "No: on the team, with company memory"
        };
        push_field(
            focused == AgentFormField::Independent,
            "Works on its own",
            picker_value(word, focused == AgentFormField::Independent, palette),
            &mut body,
            &mut focus_row,
        );
    }
    if form.fields().contains(&AgentFormField::Projects) {
        let is_focused = focused == AgentFormField::Projects;
        if is_focused {
            focus_row = body.len();
        }
        body.push(field_label("Projects", is_focused, palette));
        // One line per project: a tick for the attachment, a star for the default, the picker
        // on the line Space works on.
        for (i, project) in form.projects.iter().enumerate() {
            let attached = form.project_ids.iter().any(|id| id == &project.id);
            let is_default = attached && form.default_project.as_ref() == Some(&project.id);
            let mark = if attached {
                if is_default { " [x] * " } else { " [x]   " }
            } else {
                " [ ]   "
            };
            let on_line = is_focused && i == form.project_index;
            let style = if on_line {
                text_style(palette).add_modifier(Modifier::REVERSED)
            } else {
                text_style(palette)
            };
            let line = Line::from(Span::styled(format!(" {mark}{}", project.name), style));
            body.push(line);
        }
        let hint = if form.project_ids.len() > 1 {
            "Space attaches  h/l picks the default"
        } else if form.project_ids.len() == 1 {
            "Space attaches"
        } else {
            "Space attaches the first project"
        };
        body.push(muted_line(hint, palette));
    }
    if form.fields().contains(&AgentFormField::SubagentControl) {
        let word = match form.full_subagent_control {
            None => format!(
                "Company setting ({})",
                if form.full_subagent_control_company.unwrap_or(false) {
                    "On"
                } else {
                    "Off"
                }
            ),
            Some(true) => "On".into(),
            Some(false) => "Off".into(),
        };
        push_field(
            focused == AgentFormField::SubagentControl,
            "Has full control of its sub-agents",
            picker_value(&word, focused == AgentFormField::SubagentControl, palette),
            &mut body,
            &mut focus_row,
        );
    }
    push_field(
        focused == AgentFormField::Adapter,
        "Adapter",
        picker_value(
            adapter_label(form.adapter),
            focused == AgentFormField::Adapter,
            palette,
        ),
        &mut body,
        &mut focus_row,
    );
    if let Some(tool) = app.harnesses.as_deref().and_then(|hs| {
        if crate::state::is_harness_adapter(form.adapter) {
            hs.iter().find(|h| {
                h.harness == form.adapter
                    && h.state != zerohead_core::harness::HarnessState::Connected
            })
        } else {
            None
        }
    }) {
        let who = if form.name.trim().is_empty() {
            "This agent"
        } else {
            form.name.trim()
        };
        body.push(muted_line(connect_first_notice(&tool.label, who), palette));
    }

    // OpenRouter (plan/15): the switch, how it is counted, and the key when none is set.
    if form.fields().contains(&AgentFormField::OpenRouter) {
        let on = form.uses_openrouter();
        push_field(
            focused == AgentFormField::OpenRouter,
            "Use OpenRouter",
            picker_value(
                if on { "Yes" } else { "No" },
                focused == AgentFormField::OpenRouter,
                palette,
            ),
            &mut body,
            &mut focus_row,
        );
        if on {
            body.push(muted_line(
                crate::openrouter::limit_words(form.adapter),
                palette,
            ));
            let own_key = form
                .secret_rows
                .iter()
                .any(|row| row.name.trim() == crate::openrouter::KEY_VAR);
            if !own_key && app.company_data.openrouter_key_set == Some(false) {
                body.push(muted_line(
                    "No OpenRouter key is set, so this agent will wait. Add it in Settings → OpenRouter.",
                    palette,
                ));
            }
        }
    }

    // Adapter settings
    for (idx, field) in spec.fields.iter().enumerate() {
        if !form.shows(field) {
            continue;
        }
        let is_f = focused == AgentFormField::Setting(idx);
        if field.key == "model"
            && form.can_model_catalog
            && crate::state::is_harness_adapter(form.adapter)
        {
            let cur = form
                .text_values
                .get("model")
                .map(String::as_str)
                .unwrap_or("");
            if form.custom_model {
                push_field(
                    is_f,
                    field.label,
                    input_value(cur, field.placeholder, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
                body.push(muted_line(
                    "  Custom model ID (Esc to pick from list)",
                    palette,
                ));
            } else {
                let display = form.model_display_label();
                push_field(
                    is_f,
                    field.label,
                    picker_value(&display, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
                if form.uses_openrouter() {
                    let note = match form.model_catalogs.openrouter.as_ref().map(|r| r.source) {
                        Some(zerohead_core::harness::ModelSource::Discovered) => {
                            "  From OpenRouter"
                        }
                        _ => "  Using built-in list",
                    };
                    body.push(muted_line(note, palette));
                } else {
                    let catalog = form.model_catalogs.harness_catalog(form.adapter);
                    let note = match (catalog.account_note.as_deref(), catalog.source) {
                        (Some(plan), _) if !plan.trim().is_empty() => {
                            format!("  From your {} plan", clean(plan))
                        }
                        (_, zerohead_core::harness::ModelSource::Discovered) => {
                            "  From your installed tool".to_owned()
                        }
                        _ => "  Using built-in list".to_owned(),
                    };
                    body.push(muted_line(note, palette));
                }
                if is_f {
                    body.push(muted_line("  ←/→ cycle · / or Space for list", palette));
                }
            }
            continue;
        }
        if field.key == "effort" {
            if form.can_model_catalog {
                let shown = form.effort_display_label();
                push_field(
                    is_f,
                    field.label,
                    picker_value(&shown, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
                if let Some(note) = form.effort_reset_note.as_deref() {
                    body.push(muted_line(format!("  {}", clean(note)), palette));
                }
            } else {
                let cur = form
                    .text_values
                    .get("effort")
                    .map(String::as_str)
                    .unwrap_or("");
                let shown = if cur.is_empty() { "Pi's default" } else { cur };
                push_field(
                    is_f,
                    "Thinking level",
                    picker_value(shown, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
            }
            continue;
        }
        match field.kind {
            SettingInputKind::Checkbox { default_value } => {
                let checked = form
                    .bool_values
                    .get(field.key)
                    .copied()
                    .unwrap_or(default_value);
                let mark = if checked { "[x]" } else { "[ ]" };
                if is_f {
                    focus_row = body.len();
                }
                body.push(Line::from(Span::styled(
                    format!("{mark} {}", field.label),
                    if is_f {
                        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        text_style(palette)
                    },
                )));
            }
            SettingInputKind::Select { default_label, .. } => {
                let cur = form
                    .text_values
                    .get(field.key)
                    .map(String::as_str)
                    .unwrap_or("");
                let shown = if cur.is_empty() { default_label } else { cur };
                push_field(
                    is_f,
                    field.label,
                    picker_value(shown, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
            }
            SettingInputKind::Text { .. } => {
                let cur = form
                    .text_values
                    .get(field.key)
                    .map(String::as_str)
                    .unwrap_or("");
                push_field(
                    is_f,
                    field.label,
                    input_value(cur, field.placeholder, is_f, palette),
                    &mut body,
                    &mut focus_row,
                );
            }
        }
    }

    // Secret list (NEVER echo any secret value!)
    body.push(muted_line(
        format!("{} (saved values are never shown again)", spec.list.label),
        palette,
    ));
    if form.secret_rows.is_empty() {
        body.push(muted_line("  None yet.", palette));
    }
    for (idx, row) in form.secret_rows.iter().enumerate() {
        let is_f = focused == AgentFormField::SecretRow(idx);
        if is_f {
            focus_row = body.len();
        }
        let masked_val = if row.value.is_empty() {
            "(empty)".to_owned()
        } else {
            "•".repeat(row.value.chars().count().min(24))
        };
        let line_text = if row.saved && !row.replacing {
            format!("  {}  [set]   (r Replace  x Remove)", row.name)
        } else if row.saved && row.replacing {
            let edit_mark = if is_f && form.secret_edit == Some(SecretEditField::Value) {
                "_"
            } else {
                ""
            };
            format!(
                "  {}  [new: {masked_val}{edit_mark}]   (r Keep saved  x Remove)",
                row.name
            )
        } else {
            let n_mark = if is_f && form.secret_edit == Some(SecretEditField::Name) {
                "_"
            } else {
                ""
            };
            let v_mark = if is_f && form.secret_edit == Some(SecretEditField::Value) {
                "_"
            } else {
                ""
            };
            let name_disp = if row.name.is_empty() {
                spec.list.name_placeholder
            } else {
                row.name.as_str()
            };
            format!("  {name_disp}{n_mark} = {masked_val}{v_mark}   (x Remove)")
        };
        body.push(Line::from(Span::styled(
            line_text,
            if is_f {
                text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                text_style(palette)
            },
        )));
        if is_short_secret(&row.value) {
            body.push(muted_line(
                "  Shorter than 8 chars: zerohead cannot redact it from agent output.",
                palette,
            ));
        }
    }
    if focused == AgentFormField::SecretAdd {
        focus_row = body.len();
    }
    body.push(Line::from(button(
        &format!("+ {}", spec.list.add_label),
        focused == AgentFormField::SecretAdd,
        palette,
    )));

    // Trust, Heartbeat, Status, Instructions
    let trust_str = match form.trust {
        AgentTrust::Trusted => "Trusted — writes to memory directly",
        AgentTrust::Low => "Low — its changes wait for your approval",
    };
    push_field(
        focused == AgentFormField::Trust,
        "Memory trust",
        picker_value(trust_str, focused == AgentFormField::Trust, palette),
        &mut body,
        &mut focus_row,
    );
    push_field(
        focused == AgentFormField::Heartbeat,
        "Heartbeat interval (seconds)",
        input_value(
            &form.heartbeat,
            "Only when woken",
            focused == AgentFormField::Heartbeat,
            palette,
        ),
        &mut body,
        &mut focus_row,
    );
    if form.editing_id.is_some() {
        let st = match form.status {
            AgentStatus::Active => "Active",
            AgentStatus::Paused => "Paused",
        };
        push_field(
            focused == AgentFormField::Status,
            "Status",
            picker_value(st, focused == AgentFormField::Status, palette),
            &mut body,
            &mut focus_row,
        );
    }
    if focused == AgentFormField::Instructions {
        focus_row = body.len();
    }
    body.push(field_label(
        "Instructions (Enter adds newline, Tab moves on)",
        focused == AgentFormField::Instructions,
        palette,
    ));
    if form.instructions.is_empty() {
        body.push(input_value(
            "",
            "Focus on clean, tested changes…",
            focused == AgentFormField::Instructions,
            palette,
        ));
    } else {
        let instr_lines: Vec<&str> = form.instructions.split('\n').collect();
        for (i, line) in instr_lines.iter().enumerate() {
            let suffix = if focused == AgentFormField::Instructions && i + 1 == instr_lines.len() {
                "_"
            } else {
                ""
            };
            body.push(Line::from(Span::styled(
                format!("> {line}{suffix}"),
                if focused == AgentFormField::Instructions {
                    text_style(palette)
                } else {
                    secondary_style(palette)
                },
            )));
        }
        if focused == AgentFormField::Instructions {
            focus_row = body.len().saturating_sub(1);
        }
    }

    // Pinned footer with error/status + Save / Cancel
    let mut foot: Vec<Line<'static>> = Vec::new();
    if let Some(err) = form.error.as_deref() {
        foot.push(text_line(format!("▲ {err}"), palette));
    } else if form.submitting {
        foot.push(muted_line("Saving…", palette));
    }
    let save_label = if form.submitting {
        "Saving…"
    } else if form.editing_id.is_some() {
        "Save changes"
    } else {
        "Create agent"
    };
    foot.push(Line::from(vec![
        button(save_label, focused == AgentFormField::Save, palette),
        Span::raw("  "),
        button("Cancel", focused == AgentFormField::Cancel, palette),
    ]));

    let foot_h = (foot.len() as u16).min(inner.height.saturating_sub(1));
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(foot_h)])
        .split(inner);

    let scroll = into_view(focus_row, split[0].height);
    paint_on(frame, split[0], body, scroll, palette.raised_bg);
    paint_on(frame, split[1], foot, 0, palette.raised_bg);

    if let Some(confirm) = form.confirm_adapter.as_ref() {
        render_adapter_confirm(frame, form, confirm, palette);
    }
    if let Some(picker) = form.model_picker.as_ref() {
        render_model_picker(frame, form, picker, palette);
    }
}

fn render_model_picker(
    frame: &mut Frame,
    form: &AgentFormDialog,
    picker: &team::ModelPickerState,
    palette: &Palette,
) {
    let area = frame.area();
    let w = area.width.saturating_sub(8).clamp(36, 66);
    let h = area.height.saturating_sub(6).clamp(10, 22);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);

    let block = popup_block(" Model ".to_owned(), palette);
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let items = form.model_picker_items(&picker.filter, picker.show_secondary);
    let selected = picker.index.min(items.len().saturating_sub(1));
    let current_id = form.active_model_id();

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(input_value(
        &picker.filter,
        "Type to filter models…",
        true,
        palette,
    ));
    lines.push(Line::raw(""));
    let mut focus_row = 0usize;
    for (i, item) in items.iter().enumerate() {
        let is_sel = i == selected;
        if is_sel {
            focus_row = lines.len();
        }
        let (label, active) = match item {
            team::ModelPickerItem::Default { label } => (label.clone(), current_id.is_empty()),
            team::ModelPickerItem::Model {
                id,
                label,
                secondary,
                ..
            } => {
                let text = if *secondary {
                    format!("{label} (older)")
                } else {
                    label.clone()
                };
                (text, id == current_id)
            }
            team::ModelPickerItem::ToggleSecondary { hidden_count } => {
                let text = if picker.show_secondary {
                    "Hide older models".to_owned()
                } else {
                    format!("Show older models ({hidden_count})")
                };
                (text, false)
            }
            team::ModelPickerItem::OtherModel => ("Other model…".to_owned(), form.custom_model),
        };
        let mark = if active { "● " } else { "  " };
        let style = if is_sel {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette)
        };
        lines.push(Line::from(Span::styled(
            format!("{mark}{}", clean(&label)),
            style,
        )));
    }
    let foot = vec![muted_line("↑/↓ move · Enter pick · Esc close", palette)];
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    let scroll = into_view(focus_row, split[0].height);
    paint_on(frame, split[0], lines, scroll, palette.raised_bg);
    paint_on(frame, split[1], foot, 0, palette.raised_bg);
}

fn render_adapter_confirm(
    frame: &mut Frame,
    form: &AgentFormDialog,
    confirm: &AdapterChangeConfirm,
    palette: &Palette,
) {
    let area = frame.area();
    let w = area.width.saturating_sub(6).min(64);
    let h = 11.min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Change the adapter? ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let who = if form.name.trim().is_empty() {
        "this agent"
    } else {
        form.name.trim()
    };
    let lines = vec![
        bold("Change the adapter?", palette),
        muted_line(
            format!(
                "Settings do not carry over to another adapter. Changing {who} to {} clears its command, model, environment and the other settings of {}. Nothing changes until you save.",
                adapter_label(confirm.next_kind),
                adapter_label(form.adapter),
            ),
            palette,
        ),
        Line::raw(""),
        Line::from(vec![
            button("Keep current", !confirm.focus_confirm, palette),
            Span::raw("  "),
            button("Change adapter", confirm.focus_confirm, palette),
        ]),
    ];
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

fn render_run_now(frame: &mut Frame, confirm: &AgentRunNowConfirm, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(62);
    let h = 9.min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" Run {} now? ", confirm.agent_name))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        bold(&format!("Run {} now?", confirm.agent_name), palette),
        muted_line(
            "This starts one run so the agent can check its tasks. It will not retry on its own.",
            palette,
        ),
        Line::raw(""),
    ];
    if let Some(err) = confirm.error.as_deref() {
        lines.push(text_line(format!("▲ {err}"), palette));
    } else if confirm.submitting {
        lines.push(muted_line("Starting…", palette));
    }
    lines.push(Line::from(vec![
        button("Cancel", !confirm.focus_confirm, palette),
        Span::raw("  "),
        button("Run now", confirm.focus_confirm, palette),
    ]));
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

fn render_pause(frame: &mut Frame, confirm: &PauseConfirm, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(62);
    let h = 9.min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let (verb, desc) = if confirm.next_status == AgentStatus::Paused {
        (
            "Pause",
            "Paused agents do not start new runs until you resume them.",
        )
    } else {
        (
            "Resume",
            "This marks the agent active again so tasks and heartbeats can wake it.",
        )
    };
    let block = Block::default()
        .title(format!(" {verb} {}? ", confirm.agent_name))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        bold(&format!("{verb} {}?", confirm.agent_name), palette),
        muted_line(desc, palette),
        Line::raw(""),
    ];
    if let Some(err) = confirm.error.as_deref() {
        lines.push(text_line(format!("▲ {err}"), palette));
    } else if confirm.submitting {
        lines.push(muted_line("Saving…", palette));
    }
    lines.push(Line::from(vec![
        button("Go back", !confirm.focus_confirm, palette),
        Span::raw("  "),
        button(verb, confirm.focus_confirm, palette),
    ]));
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

fn render_project_form(frame: &mut Frame, form: &ProjectFormDialog, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(68);
    let h = (if form.can_browse { 16 } else { 14 }).min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let title = match form.editing_name.as_deref() {
        Some(name) => format!(" Edit {name} "),
        None => " New project ".to_owned(),
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines = vec![
        muted_line(
            "Agents run inside this folder whenever a task belongs to the project.",
            palette,
        ),
        Line::raw(""),
        field_label("Name", form.focus == ProjectFormFocus::Name, palette),
        input_value(
            &form.name,
            "Web app",
            form.focus == ProjectFormFocus::Name,
            palette,
        ),
        Line::raw(""),
        field_label(
            "Working folder",
            form.focus == ProjectFormFocus::Path,
            palette,
        ),
        input_value(
            &form.path,
            "/home/user/projects/my-app",
            form.focus == ProjectFormFocus::Path,
            palette,
        ),
    ];
    if form.can_browse {
        lines.push(Line::from(vec![
            button("Browse…", form.focus == ProjectFormFocus::Browse, palette),
            Span::raw("  "),
            Span::styled("(Ctrl+B from Working folder)", muted_style(palette)),
        ]));
    }
    if let Some(err) = form.error.as_deref() {
        lines.push(text_line(format!("▲ {err}"), palette));
    } else if form.submitting {
        lines.push(muted_line("Saving…", palette));
    }
    lines.push(Line::raw(""));
    let save_label = if form.submitting {
        "Saving…"
    } else if form.editing_id.is_some() {
        "Save project"
    } else {
        "Create project"
    };
    lines.push(Line::from(vec![
        button(save_label, form.focus == ProjectFormFocus::Save, palette),
        Span::raw("  "),
        button("Cancel", form.focus == ProjectFormFocus::Cancel, palette),
    ]));
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

fn clean_picker_text(raw: &str) -> String {
    let stripped = crate::updates::strip_ansi_sequences(raw);
    crate::memory_ui::clean(&stripped.replace(['\n', '\r'], " "))
}

fn render_folder_picker(frame: &mut Frame, picker: &FolderPickerDialog, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(78);
    let h = area.height.saturating_sub(4).clamp(14, 24);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Choose a folder ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut header_spans = vec![Span::styled(
        if picker.current.is_empty() {
            "Loading…".to_owned()
        } else {
            clean_picker_text(&picker.current)
        },
        text_style(palette).add_modifier(Modifier::BOLD),
    )];
    if picker.current_is_git_repo {
        header_spans.push(Span::raw("  "));
        header_spans.push(Span::styled("[Git]", secondary_style(palette)));
    }
    if picker.show_hidden {
        header_spans.push(Span::raw("  "));
        header_spans.push(Span::styled("(hidden shown)", muted_style(palette)));
    }

    let mut lines = vec![Line::from(header_spans)];
    if let Some(notice) = picker.notice.as_deref() {
        lines.push(Line::styled(
            clean_picker_text(notice),
            secondary_style(palette),
        ));
    }
    if let Some(err) = picker.error.as_deref() {
        lines.push(text_line(format!("▲ {}", clean_picker_text(err)), palette));
    }
    if let Some(new_name) = picker.creating_dir.as_deref() {
        lines.push(Line::raw(""));
        lines.push(field_label("New subfolder name", true, palette));
        lines.push(input_value(new_name, "my-project", true, palette));
        if picker.creating_submitting {
            lines.push(muted_line("Creating…", palette));
        }
    }
    lines.push(Line::raw(""));

    let mut footer_lines = Vec::new();
    if picker.truncated {
        footer_lines.push(muted_line("Showing first 500 folders.", palette));
    }
    footer_lines.push(muted_line(
        if picker.creating_dir.is_some() {
            "Enter Create  Esc Cancel"
        } else {
            "s Select this folder  Enter Open  ← Up  h Hidden  r Root  n New  Esc Back"
        },
        palette,
    ));

    let header_rows = crate::screens::wrapped_line_count(&lines, inner.width);
    let footer_rows = crate::screens::wrapped_line_count(&footer_lines, inner.width);
    let list_budget = usize::from(inner.height).saturating_sub(header_rows + footer_rows);

    if list_budget > 0 {
        if picker.loading && picker.entries.is_empty() {
            lines.push(muted_line("Loading folders…", palette));
        } else if picker.entries.is_empty() {
            lines.push(muted_line("No subfolders here.", palette));
        } else {
            let total = picker.entries.len();
            let cursor = picker.cursor.min(total.saturating_sub(1));
            let start = if cursor >= list_budget {
                (cursor + 1).saturating_sub(list_budget)
            } else {
                0
            };
            let end = (start + list_budget).min(total);
            for (idx, entry) in picker.entries[start..end].iter().enumerate() {
                let abs_idx = start + idx;
                let selected = abs_idx == cursor;
                let marker = if selected { "▸ " } else { "  " };
                let style = if selected {
                    Style::default()
                        .bg(palette.current_bg)
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD)
                } else if entry.hidden {
                    muted_style(palette)
                } else {
                    text_style(palette)
                };
                let clean_name = clean_picker_text(&entry.name);
                let suffix_w = (if entry.is_git_repo { 7 } else { 0 })
                    + (if entry.has_children { 3 } else { 0 });
                let max_name_w = usize::from(inner.width).saturating_sub(2 + suffix_w).max(1);
                let shown_name = crate::memory_ui::fit(&clean_name, max_name_w);
                let mut spans = vec![Span::styled(format!("{marker}{shown_name}"), style)];
                if entry.is_git_repo {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled("[Git]", secondary_style(palette)));
                }
                if entry.has_children {
                    spans.push(Span::styled("  ›", muted_style(palette)));
                }
                lines.push(Line::from(spans));
            }
        }
    }

    lines.extend(footer_lines);

    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

// ---- Style & layout helpers ------------------------------------------------

fn run_status_word(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "Queued",
        RunStatus::Running => "Running",
        RunStatus::Succeeded => "Succeeded",
        RunStatus::Failed => "Failed",
        RunStatus::Cancelled => "Cancelled",
        RunStatus::TimedOut => "Timed out",
    }
}

fn text_style(palette: &Palette) -> Style {
    Style::default().fg(palette.text)
}

fn secondary_style(palette: &Palette) -> Style {
    Style::default().fg(palette.text_secondary)
}

fn muted_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(palette.text_muted)
    }
}

fn water_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.water)
    }
}

fn amber_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(palette.light)
    }
}

fn bold(text: &str, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(
        text.to_owned(),
        text_style(palette).add_modifier(Modifier::BOLD),
    ))
}

fn text_line(text: impl Into<String>, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(text.into(), text_style(palette)))
}

fn muted_line(text: impl Into<String>, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(text.into(), muted_style(palette)))
}

fn meta_pair(label: &str, value: &str, palette: &Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), muted_style(palette)),
        Span::styled(value.to_owned(), text_style(palette)),
    ])
}

fn field_label(label: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let style = if focused {
        text_style(palette).add_modifier(Modifier::BOLD)
    } else {
        muted_style(palette)
    };
    Line::from(Span::styled(label.to_owned(), style))
}

fn input_value(value: &str, placeholder: &str, focused: bool, palette: &Palette) -> Line<'static> {
    if value.is_empty() && !focused {
        return Line::from(Span::styled(
            format!("  {placeholder}"),
            muted_style(palette),
        ));
    }
    let prefix = if focused { "> " } else { "  " };
    let cursor = if focused { "_" } else { "" };
    let style = if focused {
        text_style(palette).add_modifier(Modifier::BOLD)
    } else {
        secondary_style(palette)
    };
    Line::from(Span::styled(format!("{prefix}{value}{cursor}"), style))
}

fn picker_value(value: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let text = if focused {
        format!("▸ < {value} >")
    } else {
        format!("  {value}")
    };
    let style = if focused {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        secondary_style(palette)
    };
    Line::from(Span::styled(text, style))
}

fn button(label: &str, focused: bool, palette: &Palette) -> Span<'static> {
    if focused {
        Span::styled(
            format!("▸ [ {label} ]"),
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
    } else {
        Span::styled(format!("[ {label} ]"), secondary_style(palette))
    }
}

fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

fn inset(rect: Rect) -> Rect {
    Rect::new(
        rect.x.saturating_add(1),
        rect.y.saturating_add(1),
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    )
}

fn into_view(row: usize, height: u16) -> u16 {
    let h = usize::from(height);
    if h == 0 || row + 2 < h {
        0
    } else {
        u16::try_from(row + 3 - h).unwrap_or(u16::MAX)
    }
}

fn wrapped_rows(lines: &[Line<'_>], width: u16) -> usize {
    let w = usize::from(width.max(1));
    lines
        .iter()
        .map(|line| {
            let n = line.width();
            if n == 0 { 1 } else { n.div_ceil(w) }
        })
        .sum()
}

fn paint(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>, scroll: u16, palette: &Palette) {
    paint_on(frame, area, lines, scroll, palette.page_bg);
}

fn paint_on(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>, scroll: u16, bg: Color) {
    let p = Paragraph::new(lines)
        .style(Style::default().bg(bg))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(p, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team::ProjectFormDialog;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohead_core::FsDirEntry;

    #[test]
    fn clean_picker_text_strips_ansi_control_and_bidi_chars() {
        assert_eq!(
            clean_picker_text("\x1b[31mred\x1b[0m\x1b]0;evil\x07folder\u{202e}name\nline2"),
            "redfoldername line2"
        );
        assert_eq!(
            clean_picker_text("\x1b]8;;https://evil\x1b\\link\x1b]8;;\x1b\\"),
            "link"
        );
    }

    #[test]
    fn render_folder_picker_sanitizes_fields_and_keeps_keybar_on_long_wrapped_paths() {
        let (mut picker, _) = FolderPickerDialog::new(ProjectFormDialog::new_create(
            zerohead_core::CompanyId::new(),
        ));
        picker.loading = false;
        picker.current = format!("/srv/\x1b[31m{}\x1b[0m", "very-long-segment-".repeat(6));
        picker.notice = Some("Notice\x1b]0;bad\x07 text".into());
        picker.error = Some(format!("Err\u{202e}: {}", "detail ".repeat(16)));
        picker.entries = (0..20)
            .map(|i| FsDirEntry {
                name: format!("dir-{i:02}-\x1b[32msafe\x1b[0m\x07"),
                path: format!("/srv/dir-{i:02}"),
                is_git_repo: false,
                has_children: false,
                hidden: false,
            })
            .collect();

        let backend = TestBackend::new(60, 22);
        let mut terminal = Terminal::new(backend).unwrap();
        let palette = crate::theme::Palette::for_state(crate::theme::ColorMode::Plain, None);
        terminal
            .draw(|frame| {
                render_folder_picker(frame, &picker, &palette);
            })
            .unwrap();

        let buf = terminal.backend().buffer();
        let mut all_text = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                all_text.push_str(buf[(x, y)].symbol());
            }
            all_text.push('\n');
        }
        assert!(!all_text.contains('\x1b'));
        assert!(!all_text.contains("[31m"));
        assert!(!all_text.contains("[32m"));
        assert!(!all_text.contains('\u{202e}'));
        assert!(all_text.contains("dir-00-safe"));
        assert!(all_text.contains("Esc Back"));
    }
}
