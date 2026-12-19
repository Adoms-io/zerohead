//! Ratatui rendering for the shell and Home screen (`DESIGN.md` & `plan/09-terminal-ui.md`).

use std::collections::HashMap;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::governance::{ApprovalDecision, Budget, BudgetScope};
use zerohead_core::harness::HarnessState;
use zerohead_core::{AgentId, Run, RunStatus, Task};

use crate::actions::{
    AcknowledgeDialog, ApproveDialog, ApproveFocus, BudgetDialog, BudgetFocus, ConfirmFocus,
    Dialog, EXTERNAL_ONCE_ONLY, TaskCreateDialog, TaskCreateFocus, task_kind_label,
    task_priority_label, task_status_label,
};
use crate::state::{
    AgentLineContext, AgentsState, AgentsStateResult, AppState, ConnectionStatus, FaceRing,
    NEEDS_SHOWN, NeedItem, Screen, agent_line, ago_words, as_sentence, finished_today,
    format_money_e7, home_sentence, latest_step, next_month_reset_utc, pending_by_agent,
    proposal_title, short_ago, short_duration, visible_needs, waiting_for_harness, waiting_words,
};
use crate::theme::{ColorMode, Palette};

const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 12;
const SIDEBAR_MIN_WIDTH: u16 = 72;
const WIDE_THRESHOLD: u16 = 96;
const MAX_MAIN_COLUMN: u16 = 84;

pub fn render(frame: &mut Frame, app: &AppState, now_ms: i64, mode: ColorMode) {
    let area = frame.area();
    let agents_state = app.agents_state();
    let state_kind = agents_state.as_ref().map(|r| r.state);
    let palette = Palette::for_state(mode, state_kind);

    // Paint base page surface.
    let base = Block::default().style(Style::default().bg(palette.page_bg).fg(palette.text));
    frame.render_widget(base, area);

    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = Paragraph::new("Terminal too small (need at least 40x12)")
            .style(Style::default().fg(palette.text_secondary))
            .wrap(Wrap { trim: true });
        let y = area.y + area.height / 2;
        frame.render_widget(msg, Rect::new(area.x, y, area.width, 1));
        return;
    }

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    let body_area = vertical[0];
    let keybar_area = vertical[1];

    // No sidebar until a company exists (`plan/09` §4).
    if app.is_first_company() {
        render_first_company(frame, body_area, app, &palette);
        render_first_company_keybar(frame, keybar_area, app, &palette);
        crate::computers::render_picker(frame, area, &app.computers, &palette);
        return;
    }

    if body_area.width < SIDEBAR_MIN_WIDTH {
        render_narrow(
            frame,
            body_area,
            app,
            agents_state.as_ref(),
            now_ms,
            &palette,
        );
    } else {
        let side_w = if body_area.width >= WIDE_THRESHOLD {
            26
        } else {
            22
        };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(side_w),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(body_area);
        render_sidebar(frame, cols[0], app, agents_state.as_ref(), now_ms, &palette);
        render_running_line_vertical(frame, cols[1], app, agents_state.as_ref(), &palette);
        render_main(frame, cols[2], app, agents_state.as_ref(), now_ms, &palette);
    }

    render_keybar(frame, keybar_area, app, agents_state.as_ref(), &palette);

    if let Some(dialog) = app.dialog.as_ref() {
        render_dialog(frame, area, dialog, now_ms, &palette);
    } else if app.more_open {
        render_more_overlay(frame, area, app, &palette);
    } else if app.computers.picker.is_some() {
        crate::computers::render_picker(frame, area, &app.computers, &palette);
    } else if app.new_company_open {
        render_new_company_overlay(frame, area, app, &palette);
    } else if app.company_picker_open {
        render_company_picker(frame, area, app, &palette);
    } else if app.help_open {
        render_help_overlay(frame, area, &palette);
    } else if let Some(popup) = app.home_notes_popup.as_ref() {
        crate::updates::render_notes_popup(frame, popup, &palette);
    }
    if let Some(confirm) = app.slash.pending_confirm.as_ref() {
        crate::confirm::render(frame, confirm, &palette);
    }
}

fn render_narrow(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    now_ms: i64,
    palette: &Palette,
) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(area);

    let any_running = result.is_some_and(|r| !r.running.is_empty());
    let needs_count = result.map(|r| r.needs.len()).unwrap_or(0);
    let amber = matches!(
        result.map(|r| r.state),
        Some(AgentsState::Needs | AgentsState::Stopped)
    );

    let mut spans = vec![
        Span::styled(
            "zerohead",
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if any_running { " ● " } else { " · " },
            if any_running {
                water_glyph_style(palette)
            } else {
                Style::default().fg(palette.text_muted)
            },
        ),
    ];
    if app.computers.is_remote() {
        spans.push(Span::styled(
            format!("@{} ", truncate(&app.computers.active_name(), 14)),
            Style::default().fg(palette.text_secondary),
        ));
    }
    for screen in [Screen::Home, Screen::Tasks, Screen::Team, Screen::Memory] {
        let active = app.screen == screen;
        let style = nav_style(palette, active);
        spans.push(Span::styled(
            format!("{}:{}", screen.shortcut(), screen.label()),
            style,
        ));
        if screen == Screen::Home && needs_count > 0 {
            spans.push(Span::styled(
                format!("({needs_count})"),
                amber_text_style(palette),
            ));
        }
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        "m:More",
        nav_style(palette, app.screen.is_more()),
    ));

    let bar = Paragraph::new(Line::from(spans)).style(Style::default().bg(palette.side_bg));
    frame.render_widget(bar, rows[0]);

    // Horizontal running line (no moving segment in narrow/phone layout, matching DESIGN.md).
    let line_str = "─".repeat(rows[1].width as usize);
    let line_style = if amber {
        Style::default().fg(palette.light).bg(palette.page_bg)
    } else if palette.is_plain {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(palette.line).bg(palette.page_bg)
    };
    frame.render_widget(Paragraph::new(line_str).style(line_style), rows[1]);

    render_main(frame, rows[2], app, result, now_ms, palette);
}

/// The computer's line in the sidebar: its name, and the key that switches once there is
/// something to switch to.
fn computer_line(app: &AppState) -> String {
    if app.computers.switcher_visible() {
        format!("{} [C]", app.computers.active_name())
    } else {
        app.computer_label.clone()
    }
}

fn render_sidebar(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    now_ms: i64,
    palette: &Palette,
) {
    let side_block = Block::default().style(Style::default().bg(palette.side_bg).fg(palette.text));
    frame.render_widget(side_block, area);

    let inner = Rect::new(
        area.x.saturating_add(1),
        area.y,
        area.width.saturating_sub(2),
        area.height,
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let any_running = result.is_some_and(|r| !r.running.is_empty());
    let needs_count = result.map(|r| r.needs.len()).unwrap_or(0);
    let open_tasks = app.open_task_count();
    let agent_count = if app.company_data.loaded {
        Some(app.company_data.agents.len())
    } else {
        None
    };
    let page_count = if app.company_data.loaded {
        Some(app.company_data.memory_pages.len())
    } else {
        None
    };

    let spend = app.spend_line();
    let foot_height: u16 = if spend.is_some() { 3 } else { 2 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4), // brand + computer + company
            Constraint::Length(5), // 4 nav items + spacer
            Constraint::Min(1),    // agents list
            Constraint::Length(foot_height),
        ])
        .split(inner);

    // Header: mark + name, computer slot, company name.
    let dot_style = if any_running {
        water_glyph_style(palette)
    } else {
        Style::default().fg(palette.text_muted)
    };
    let company_name = app
        .active_company()
        .map(|c| c.name.as_str())
        .unwrap_or("No company");
    let company_hint = if app.companies.len() > 1 { " [c]" } else { "" };
    let header_lines = vec![
        Line::from(vec![
            Span::styled("/\\ ", Style::default().fg(palette.text_secondary)),
            Span::styled("●", dot_style),
            Span::styled(
                " zerohead",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            truncate(&computer_line(app), inner.width as usize),
            Style::default().fg(palette.text_muted),
        )),
        Line::from(Span::styled(
            truncate(
                &format!("{company_name}{company_hint}"),
                inner.width as usize,
            ),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        )),
    ];
    frame.render_widget(
        Paragraph::new(header_lines).style(Style::default().bg(palette.side_bg)),
        chunks[0],
    );

    // Main 4 navigation items.
    let nav_items: [(Screen, Option<usize>, bool); 4] = [
        (
            Screen::Home,
            (needs_count > 0).then_some(needs_count),
            needs_count > 0,
        ),
        (Screen::Tasks, open_tasks, false),
        (Screen::Team, agent_count, false),
        (Screen::Memory, page_count, false),
    ];
    let mut nav_lines = Vec::with_capacity(4);
    for (screen, count, is_amber) in nav_items {
        let active = app.screen == screen;
        let base_style = nav_style(palette, active);
        let left = format!("{} {}", screen.shortcut(), screen.label());
        let right = count.map(|n| n.to_string()).unwrap_or_default();
        let pad = (inner.width as usize)
            .saturating_sub(left.chars().count() + right.chars().count())
            .max(1);
        let count_style = if is_amber {
            amber_text_style(palette).bg(if active && !palette.is_plain {
                palette.current_bg
            } else {
                palette.side_bg
            })
        } else {
            Style::default()
                .fg(palette.text_muted)
                .bg(if active && !palette.is_plain {
                    palette.current_bg
                } else {
                    palette.side_bg
                })
        };
        nav_lines.push(Line::from(vec![
            Span::styled(left, base_style),
            Span::styled(" ".repeat(pad), base_style),
            Span::styled(right, count_style),
        ]));
    }
    frame.render_widget(
        Paragraph::new(nav_lines).style(Style::default().bg(palette.side_bg)),
        chunks[1],
    );

    // Agents section.
    let mut agent_lines = vec![Line::from(Span::styled(
        "Agents",
        Style::default().fg(palette.text_muted),
    ))];
    if app.company_data.agents.is_empty() {
        let label = if app.company_data.loaded {
            "No agents yet."
        } else {
            "Loading…"
        };
        agent_lines.push(Line::from(Span::styled(
            label,
            Style::default().fg(palette.text_muted),
        )));
    } else {
        let tasks_by_id: HashMap<&str, &str> = app
            .company_data
            .tasks
            .iter()
            .map(|t| (t.id.as_str(), t.title.as_str()))
            .collect();
        let mut running_by_agent: HashMap<&str, &Run> = HashMap::new();
        if let Some(res) = result {
            for run in &res.running {
                running_by_agent.entry(run.agent_id.as_str()).or_insert(run);
            }
        }
        let avail_rows = chunks[2].height.saturating_sub(1) as usize;
        for agent in &app.company_data.agents {
            if agent_lines.len() > avail_rows {
                break;
            }
            let running_run = running_by_agent.get(agent.id.as_str()).copied();
            let task_title = running_run
                .and_then(|r| r.task_id.as_ref())
                .and_then(|tid| tasks_by_id.get(tid.as_str()).copied());
            let waiting = if agent.status == zerohead_core::AgentStatus::Active {
                waiting_for_harness(agent, app.harnesses.as_deref())
            } else {
                None
            };
            let line = agent_line(
                agent,
                &AgentLineContext {
                    running_run,
                    task_title,
                    pending_approvals: pending_by_agent(
                        &app.company_data.approvals,
                        agent.id.as_str(),
                    ),
                    now_ms,
                    waiting_for: waiting,
                    zone: &app.local_zone,
                },
            );
            let (glyph, glyph_style) = match line.ring {
                Some(FaceRing::Working) => ("● ", water_glyph_style(palette)),
                Some(FaceRing::You) => ("● ", amber_text_style(palette)),
                None => ("○ ", Style::default().fg(palette.text_muted)),
            };
            agent_lines.push(Line::from(vec![
                Span::styled(glyph, glyph_style),
                Span::styled(
                    truncate(&agent.name, (inner.width as usize).saturating_sub(2)),
                    Style::default().fg(palette.text),
                ),
            ]));
            if agent_lines.len() < avail_rows + 1 {
                let doing_style = if line.needs_you {
                    amber_text_style(palette)
                } else {
                    Style::default().fg(palette.text_muted)
                };
                agent_lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        truncate(&line.text, (inner.width as usize).saturating_sub(2)),
                        doing_style,
                    ),
                ]));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(agent_lines).style(Style::default().bg(palette.side_bg)),
        chunks[2],
    );

    // Footer: month spend + More.
    let mut foot_lines = Vec::new();
    if let Some(spend_text) = spend {
        foot_lines.push(Line::from(Span::styled(
            truncate(&spend_text, inner.width as usize),
            Style::default().fg(palette.text_muted),
        )));
    }
    let more_label = if app.screen.is_more() {
        format!("m More ({})", app.screen.label())
    } else {
        "m More".into()
    };
    foot_lines.push(Line::from(Span::styled(
        truncate(&more_label, inner.width as usize),
        nav_style(palette, app.screen.is_more() || app.more_open),
    )));
    frame.render_widget(
        Paragraph::new(foot_lines).style(Style::default().bg(palette.side_bg)),
        chunks[3],
    );
}

/// The signature 1-column running line on the right edge of the sidebar (`DESIGN.md`).
fn render_running_line_vertical(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    palette: &Palette,
) {
    let any_running = result.is_some_and(|r| !r.running.is_empty());
    let amber = matches!(
        result.map(|r| r.state),
        Some(AgentsState::Needs | AgentsState::Stopped)
    );
    let base_style = if amber {
        Style::default().fg(palette.light).bg(palette.page_bg)
    } else if palette.is_plain {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(palette.line).bg(palette.page_bg)
    };
    let water_style = water_glyph_style(palette).bg(palette.page_bg);

    let height = area.height as usize;
    let seg_len: usize = 2;
    let seg_pos = if any_running && height > 0 {
        if app.reduce_motion {
            Some(0)
        } else {
            Some((app.running_line_tick as usize) % (height + seg_len))
        }
    } else {
        None
    };

    let mut lines = Vec::with_capacity(height);
    for row in 0..height {
        let is_water = seg_pos.is_some_and(|pos| row >= pos && row < pos + seg_len);
        if is_water {
            lines.push(Line::from(Span::styled("┃", water_style)));
        } else {
            lines.push(Line::from(Span::styled("│", base_style)));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_main(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    now_ms: i64,
    palette: &Palette,
) {
    let pad_x = if area.width >= 60 { 2 } else { 1 };
    let max_w = area.width.saturating_sub(pad_x * 2).min(MAX_MAIN_COLUMN);
    let inner = Rect::new(
        area.x + pad_x,
        area.y.saturating_add(1),
        max_w,
        area.height.saturating_sub(1),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // A computer that is connecting, or has a problem, has no screens (`plan/08` §6.3).
    if app.computers.blocked() {
        crate::computers::render_blocked(frame, inner, app, palette);
        return;
    }
    if app.screen == Screen::Settings {
        crate::settings_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Tasks {
        crate::screens::render_tasks(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Runs || app.screen == Screen::Approvals {
        crate::follow_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Team || app.screen == Screen::Projects {
        crate::team_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Memory {
        crate::memory_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Spending {
        crate::spending_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Connectors {
        crate::connectors_ui::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Activity {
        crate::activity::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Inbox {
        crate::inbox::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Assistants {
        crate::assistants::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::StandaloneChat {
        crate::standalone_chat::render(frame, inner, app, now_ms, palette);
        return;
    }
    if app.screen == Screen::Skills {
        crate::skills_ui::render(frame, inner, app, now_ms, palette);
        return;
    }

    render_home(frame, inner, app, result, now_ms, palette);
}

fn render_home(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    now_ms: i64,
    palette: &Palette,
) {
    let mut lines: Vec<Line<'static>> = Vec::new();

    // Connection banner if not connected.
    match &app.connection {
        ConnectionStatus::Connected => {}
        ConnectionStatus::Connecting => {
            lines.push(Line::from(Span::styled(
                "Connecting to zerohead…",
                Style::default().fg(palette.text_muted),
            )));
            lines.push(Line::raw(""));
        }
        ConnectionStatus::Reconnecting => {
            lines.push(Line::from(Span::styled(
                "Connection lost. Reconnecting… Cached data may be out of date.",
                Style::default().fg(palette.text_secondary),
            )));
            lines.push(Line::raw(""));
        }
        ConnectionStatus::Disconnected(reason) => {
            lines.push(Line::from(Span::styled(
                format!("Disconnected: {reason}. Press r to retry."),
                Style::default().fg(palette.text_secondary),
            )));
            lines.push(Line::raw(""));
        }
    }

    if app.companies.is_empty() && matches!(app.connection, ConnectionStatus::Connected) {
        lines.push(Line::from(Span::styled(
            "No company yet.",
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            "Create a company in the web app (or in milestone 2 here) to get started.",
            Style::default().fg(palette.text_secondary),
        )));
        render_scrolled(frame, area, lines, app.scroll, palette);
        return;
    }

    // Names only: a record (a failed run) may name an archived or deleted agent.
    let agents_by_id: HashMap<&str, &zerohead_core::Agent> = app
        .company_data
        .known()
        .map(|a| (a.id.as_str(), a))
        .collect();
    let tasks_by_id: HashMap<&str, &Task> = app
        .company_data
        .tasks
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let name_of = |id: &AgentId| -> String {
        agents_by_id
            .get(id.as_str())
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "An agent".into())
    };

    // Title sentence & subtitle.
    match result {
        None => {
            lines.push(Line::from(Span::styled(
                "One moment.",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            )));
            let sub = if matches!(app.connection, ConnectionStatus::Connected) {
                "Looking at what your agents are doing."
            } else {
                "Not connected to zerohead yet, so there is nothing to show."
            };
            lines.push(Line::from(Span::styled(
                sub,
                Style::default().fg(palette.text_secondary),
            )));
        }
        Some(res) => {
            let sentence = home_sentence(res, name_of, now_ms);
            let title_style = Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD);
            let underlined_style = Style::default()
                .fg(palette.light)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);

            let mut title_spans = Vec::new();
            if !sentence.before.is_empty() {
                title_spans.push(Span::styled(sentence.before, title_style));
            }
            if !sentence.underlined.is_empty() {
                title_spans.push(Span::styled(sentence.underlined, underlined_style));
            }
            if !sentence.after.is_empty() {
                title_spans.push(Span::styled(sentence.after, title_style));
            }
            lines.push(Line::from(title_spans));

            let sub = if app.company_data.agents.is_empty() {
                "You have no agents yet. Add one on Team, then give it a task.".to_owned()
            } else {
                sentence.sub
            };
            lines.push(Line::from(Span::styled(
                sub,
                Style::default().fg(palette.text_secondary),
            )));

            if let Some(notice) = app.status_notice.as_deref() {
                lines.push(Line::from(Span::styled(
                    notice.to_owned(),
                    Style::default().fg(palette.text),
                )));
            }

            // New runs are held while an update waits for the ones going (`plan/10` §5). Plain
            // text: an update never needs the owner, and the agents' state is unchanged.
            if let Some(words) = app
                .settings
                .updates
                .data
                .as_ref()
                .and_then(crate::updates::holding_words)
            {
                lines.push(Line::from(Span::styled(
                    words,
                    Style::default().fg(palette.text_secondary),
                )));
            }

            if app.home_whats_new_visible()
                && let Some(status) = app.settings.updates.data.as_ref()
            {
                let clean_ver = crate::memory_ui::clean(&status.running);
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("Updated to {clean_ver}."),
                        Style::default().fg(palette.text),
                    ),
                    Span::styled(
                        "  w What's new  x Dismiss",
                        Style::default().fg(palette.text_secondary),
                    ),
                ]));
            }

            if app.company_data.outside_calls_need_approval_company == Some(false) {
                lines.push(Line::from(Span::styled(
                    "Outside tool calls run without asking you for approval.",
                    Style::default().fg(palette.text_secondary),
                )));
            }

            if app.company_data.partial_error {
                lines.push(Line::from(Span::styled(
                    "Part of this could not be loaded, so it may be incomplete. Press r to try again.",
                    Style::default().fg(palette.text_muted),
                )));
            }

            // What needs you (cards on raised surface).
            if !res.needs.is_empty() {
                lines.push(Line::raw(""));
                let shown = visible_needs(&res.needs, app.show_all_needs);
                let selected_idx = app.selected_need.min(shown.len().saturating_sub(1));
                for (idx, item) in shown.iter().enumerate() {
                    push_need_card(
                        &mut lines,
                        item,
                        idx == selected_idx,
                        app,
                        &name_of,
                        &tasks_by_id,
                        now_ms,
                        palette,
                    );
                }
                if res.needs.len() > NEEDS_SHOWN {
                    let toggle = if app.show_all_needs {
                        "[e] Show fewer".into()
                    } else {
                        format!("[e] Show all {}", res.needs.len())
                    };
                    lines.push(Line::from(Span::styled(
                        toggle,
                        Style::default().fg(palette.text_secondary),
                    )));
                }
            }

            // Running now.
            if !res.running.is_empty() {
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    "Running now",
                    Style::default().fg(palette.text_muted),
                )));
                for run in &res.running {
                    let name = name_of(&run.agent_id);
                    let task_part = run
                        .task_id
                        .as_ref()
                        .and_then(|tid| tasks_by_id.get(tid.as_str()))
                        .map(|t| format!(" on {}", t.title))
                        .unwrap_or_default();
                    let duration = short_duration(run.started_at.unwrap_or(run.created_at), now_ms);
                    let step = app
                        .company_data
                        .run_logs
                        .get(&run.id)
                        .map(|entries| latest_step(entries))
                        .unwrap_or_else(|| "Working.".into());
                    lines.push(Line::from(vec![
                        Span::styled("● ", water_glyph_style(palette)),
                        Span::styled(
                            name,
                            Style::default()
                                .fg(palette.text)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(" is working{task_part}"),
                            Style::default().fg(palette.text),
                        ),
                        Span::styled(
                            format!("  ({duration})"),
                            Style::default().fg(palette.text_muted),
                        ),
                    ]));
                    lines.push(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(step, Style::default().fg(palette.text_secondary)),
                    ]));
                }
            }

            // Finished today (shown when state != Needs, matching web HomePage).
            if res.state != AgentsState::Needs {
                lines.push(Line::raw(""));
                lines.push(Line::from(Span::styled(
                    "Finished today",
                    Style::default().fg(palette.text_muted),
                )));
                let done = finished_today(&app.company_data.runs, now_ms, 5, &app.local_zone);
                if done.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "Nothing has finished today.",
                        Style::default().fg(palette.text_muted),
                    )));
                } else {
                    for run in &done {
                        push_finished_row(&mut lines, run, &name_of, &tasks_by_id, now_ms, palette);
                    }
                }
            }

            // Docked task prompt line (mirrors HomePage's "Write a task for your company").
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled(
                    "[n] ",
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "Write a task for your company",
                    Style::default().fg(palette.text_secondary),
                ),
            ]));
        }
    }

    render_scrolled(frame, area, lines, app.scroll, palette);
}

#[allow(clippy::too_many_arguments)]
fn push_need_card(
    lines: &mut Vec<Line<'static>>,
    item: &NeedItem,
    selected: bool,
    app: &AppState,
    name_of: &impl Fn(&AgentId) -> String,
    tasks_by_id: &HashMap<&str, &Task>,
    now_ms: i64,
    palette: &Palette,
) {
    let card_bg = if selected && !palette.is_plain {
        palette.current_bg
    } else {
        palette.raised_bg
    };
    let strong = Style::default()
        .fg(palette.text)
        .bg(card_bg)
        .add_modifier(Modifier::BOLD);
    let body = Style::default().fg(palette.text).bg(card_bg);
    let meta = Style::default().fg(palette.text_secondary).bg(card_bg);
    let amber = amber_text_style(palette).bg(card_bg);
    let lead_first = if selected {
        Span::styled(
            "▸ ",
            Style::default()
                .fg(palette.text)
                .bg(card_bg)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled("  ", body)
    };
    let lead = Span::styled("  ", body);
    let action_style = if selected {
        nav_style(palette, true)
    } else {
        Style::default().fg(palette.text_secondary).bg(card_bg)
    };

    let action_hint: &'static str;
    match item {
        NeedItem::SpendFault { .. } => {
            action_hint = "[k] Acknowledge";
            lines.push(Line::from(vec![
                lead_first,
                Span::styled("Spend could not be recorded.", strong),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    "No run starts until you acknowledge it. The missing spend is not reconstructed.",
                    meta,
                ),
            ]));
        }
        NeedItem::CompanyBudget { .. } => {
            action_hint = "[b] Raise budget";
            let reset = next_month_reset_utc(now_ms);
            lines.push(Line::from(vec![
                lead_first,
                Span::styled("Raise the monthly budget to start again.", strong),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(format!("Or wait: it resets on {reset}."), meta),
            ]));
        }
        NeedItem::ToolNotConnected { tool, agents, runs } => {
            action_hint = "[Enter] Open Agent tools";
            let extra = if tool.state == HarnessState::NotInstalled {
                " Install it first, then connect it."
            } else {
                ""
            };
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(tool.label.clone(), strong),
                Span::styled(" is not connected.", body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    format!("{}{extra}", waiting_words(&tool.label, agents, runs)),
                    meta,
                ),
            ]));
        }
        NeedItem::OpenRouterKeyMissing { agents, runs } => {
            action_hint = "[Enter] Add key";
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(crate::openrouter::NEED_TITLE, strong),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(crate::state::openrouter_waiting_words(agents, runs), meta),
            ]));
        }
        NeedItem::ComposioExpired { connector } => {
            action_hint = "[Enter] Reconnect";
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(crate::memory_ui::clean(&connector.name), strong),
                Span::styled(" needs you to sign in again.", body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    "Calls to this app fail until you reconnect your account.",
                    meta,
                ),
            ]));
        }
        NeedItem::TriggerHeld { trigger, app_name } => {
            action_hint = "[Enter] Look";
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(
                    crate::memory_ui::clean(&crate::triggers::held_trigger_sentence(
                        trigger, app_name,
                    )),
                    strong,
                ),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(crate::triggers::held_trigger_meta(trigger), meta),
            ]));
        }
        NeedItem::Approval { approval } => {
            action_hint = "[a] Approve";
            let where_text = if let Some(ext) = &approval.external {
                format!("Calls {} on {}. ", ext.tool, ext.connector_name)
            } else if let Some(hire) = &approval.hire {
                format!(
                    "Wants to hire {}, {}, on {}. ",
                    crate::actions::clean_one_line(&hire.name),
                    crate::actions::clean_one_line(&hire.title),
                    crate::team::adapter_label(hire.adapter)
                )
            } else if let Some(gone) = &approval.delete {
                format!("{} ", crate::actions::delete_words(gone))
            } else if let Some(task) = approval
                .task_id
                .as_ref()
                .and_then(|id| tasks_by_id.get(id.as_str()))
            {
                format!("Task {}, {}. ", task.number, task.title)
            } else {
                String::new()
            };
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(name_of(&approval.agent_id), strong),
                Span::styled(format!(" asks: {}", as_sentence(&approval.title)), body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    format!(
                        "{where_text}Asked {}.",
                        ago_words(approval.created_at, now_ms)
                    ),
                    meta,
                ),
            ]));
        }
        NeedItem::HeldAgent { agent } => {
            action_hint = "[b] Raise budget";
            let budget: Option<&Budget> =
                app.company_data.budgets.budgets.iter().find(|b| {
                    b.scope == BudgetScope::Agent && b.agent_id.as_ref() == Some(&agent.id)
                });
            let spent = app
                .company_data
                .costs
                .as_ref()
                .and_then(|rows| rows.iter().find(|r| r.agent_id.as_ref() == Some(&agent.id)))
                .map(|r| r.cost_e7.saturating_add(r.estimated_cost_e7));
            let amounts = match (budget, spent) {
                (Some(b), Some(s)) => {
                    format!(
                        "{} of {} this month. ",
                        format_money_e7(s),
                        format_money_e7(b.limit_e7)
                    )
                }
                _ => String::new(),
            };
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(agent.name.clone(), strong),
                Span::styled(" has used up its budget and is held.", body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    format!(
                        "{amounts}No new run starts for it until you raise its budget or the month ends."
                    ),
                    meta,
                ),
            ]));
        }
        NeedItem::HeldTeam { team, budget } => {
            action_hint = "[b] Raise budget";
            let spent: i64 = crate::spending::team_people(
                &team.id,
                &app.company_data.agents,
                &app.company_data.teams,
            )
            .into_iter()
            .filter_map(|a| {
                app.company_data.costs.as_ref().and_then(|rows| {
                    rows.iter()
                        .find(|r| r.agent_id.as_ref() == Some(&a.id))
                        .map(|r| r.cost_e7.saturating_add(r.estimated_cost_e7))
                })
            })
            .sum();
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(team.name.clone(), strong),
                Span::styled(" has used up its budget, and its agents are held.", body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    format!(
                        "{} of {} this month. No new run starts for them until you raise {}'s budget or the month ends.",
                        format_money_e7(spent),
                        format_money_e7(budget.limit_e7),
                        team.name
                    ),
                    meta,
                ),
            ]));
        }
        NeedItem::Proposal { proposal } => {
            action_hint = "[Enter] Open Memory";
            let author = &proposal.author.name;
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(author.clone(), strong),
                Span::styled(
                    format!(" wrote a memory page, {}.", proposal_title(proposal)),
                    body,
                ),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled("It waits for your review before agents can read it.", meta),
            ]));
        }
        NeedItem::TeamTask { task, team } => {
            action_hint = "[Enter] Open the task";
            lines.push(Line::from(vec![
                lead_first,
                Span::styled("Pick an agent in ", body),
                Span::styled(team.name.clone(), strong),
                Span::styled(".", body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled(
                    format!(
                        "Task {}, {} was given to the team, and nobody above it can pick who does it.",
                        task.number, task.title
                    ),
                    meta,
                ),
            ]));
        }
        NeedItem::FailedRun { run } => {
            action_hint = "[Enter] Open Runs";
            let task_part = run
                .task_id
                .as_ref()
                .and_then(|id| tasks_by_id.get(id.as_str()))
                .map(|t| format!(" on {}", t.title))
                .unwrap_or_default();
            lines.push(Line::from(vec![
                lead_first,
                Span::styled(name_of(&run.agent_id), strong),
                Span::styled(format!("'s run{task_part} failed."), body),
            ]));
            lines.push(Line::from(vec![
                lead.clone(),
                Span::styled("Failed", amber),
                Span::styled(
                    format!(
                        " {}. Open it to see what happened.",
                        ago_words(run.finished_at.unwrap_or(run.updated_at), now_ms)
                    ),
                    meta,
                ),
            ]));
        }
    }
    lines.push(Line::from(vec![
        lead,
        Span::styled(action_hint, action_style),
    ]));
    lines.push(Line::raw(""));
}

fn push_finished_row(
    lines: &mut Vec<Line<'static>>,
    run: &Run,
    name_of: &impl Fn(&AgentId) -> String,
    tasks_by_id: &HashMap<&str, &Task>,
    now_ms: i64,
    palette: &Palette,
) {
    let name = name_of(&run.agent_id);
    let task = run
        .task_id
        .as_ref()
        .and_then(|id| tasks_by_id.get(id.as_str()).copied());
    let ended = match run.status {
        RunStatus::Failed => Some("failed"),
        RunStatus::Cancelled => Some("was cancelled"),
        RunStatus::TimedOut => Some("timed out"),
        _ => None,
    };
    let headline = match (ended, task) {
        (Some(word), Some(t)) => format!("'s run on {} {word}", t.title),
        (Some(word), None) => format!("'s run {word}"),
        (None, Some(t)) => format!(" worked on {}", t.title),
        (None, None) => " finished a run".into(),
    };
    let ago = short_ago(run.finished_at.unwrap_or(run.updated_at), now_ms);
    lines.push(Line::from(vec![
        Span::styled("○ ", Style::default().fg(palette.text_muted)),
        Span::styled(
            name,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(headline, Style::default().fg(palette.text)),
        Span::styled(
            format!("  ({ago})"),
            Style::default().fg(palette.text_muted),
        ),
    ]));

    let mut meta_parts = Vec::new();
    if run.status == RunStatus::Failed {
        meta_parts.push("▲ Failed.".into());
    } else if run.status == RunStatus::TimedOut {
        meta_parts.push("▲ Timed out.".into());
    }
    if let Some(t) = task {
        meta_parts.push(format!("Task #{}.", t.number));
    }
    if let Some(cost) = run.cost_e7 {
        meta_parts.push(format!("Cost {}.", format_money_e7(cost)));
    } else if let Some(est) = run.estimated_cost_e7 {
        meta_parts.push(format!("Estimated cost {}.", format_money_e7(est)));
    }
    if !meta_parts.is_empty() {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                meta_parts.join(" "),
                Style::default().fg(palette.text_secondary),
            ),
        ]));
    }
}

fn render_scrolled(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    scroll: u16,
    palette: &Palette,
) {
    let p = Paragraph::new(lines)
        .style(Style::default().bg(palette.page_bg))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(p, area);
}

fn render_first_company(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let has_templates = app.api_level >= crate::actions::TEMPLATES_API_LEVEL
        && !app.first_company.templates.is_empty();
    let card_w = area.width.saturating_sub(4).min(64);
    let extra = if has_templates {
        u16::try_from(app.first_company.templates.len() + 3).unwrap_or(8)
    } else {
        0
    };
    let card_h = area.height.saturating_sub(2).min(15 + extra);
    let container = centered_rect(card_w, card_h, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(1)])
        .split(container);

    let connected_as = match app.device_name.as_deref() {
        Some(name) if !name.trim().is_empty() => format!("Connected as {name}"),
        _ => "Connected".into(),
    };
    let brand_lines = vec![
        Line::from(vec![
            Span::styled("/\\ ", Style::default().fg(palette.text_secondary)),
            Span::styled("· ", Style::default().fg(palette.text_muted)),
            Span::styled(
                "Welcome to zerohead",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            connected_as,
            Style::default().fg(palette.text_muted),
        )),
    ];
    frame.render_widget(
        Paragraph::new(brand_lines).style(Style::default().bg(palette.page_bg)),
        rows[0],
    );

    render_company_form_card(
        frame,
        rows[1],
        " Create your first company ",
        "Organise your agents, tasks, projects and runs under one roof.",
        &app.first_company,
        has_templates,
        palette,
    );
}

fn render_new_company_overlay(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let has_templates = app.api_level >= crate::actions::TEMPLATES_API_LEVEL
        && !app.new_company.templates.is_empty();
    let card_w = area.width.saturating_sub(4).min(64);
    let extra = if has_templates {
        u16::try_from(app.new_company.templates.len() + 3).unwrap_or(8)
    } else {
        0
    };
    let card_h = area.height.saturating_sub(2).min(13 + extra);
    let popup = centered_rect(card_w, card_h, area);
    frame.render_widget(Clear, popup);
    let intro = if has_templates {
        "Start blank or clone an embedded starter template (agents start paused)."
    } else {
        "Create a new company."
    };
    render_company_form_card(
        frame,
        popup,
        " New company ",
        intro,
        &app.new_company,
        has_templates,
        palette,
    );
}

fn render_company_form_card(
    frame: &mut Frame,
    rect: Rect,
    title: &str,
    intro: &str,
    form: &crate::actions::FirstCompanyForm,
    has_templates: bool,
    palette: &Palette,
) {
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let padded = Rect::new(
        inner.x.saturating_add(1),
        inner.y.saturating_add(1),
        inner.width.saturating_sub(2),
        inner.height.saturating_sub(1),
    );
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let mut lines = vec![
        Line::from(Span::styled(
            intro,
            Style::default().fg(palette.text_secondary),
        )),
        Line::raw(""),
    ];
    if has_templates {
        lines.push(Line::from(Span::styled(
            "Starting point (Tab / ↑ / ↓)",
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        )));
        let blank_sel = form.selected_template.is_none();
        lines.push(Line::from(Span::styled(
            if blank_sel {
                "▸ Blank company"
            } else {
                "  Blank company"
            },
            nav_style(palette, blank_sel),
        )));
        for (i, tpl) in form.templates.iter().enumerate() {
            let sel = form.selected_template == Some(i);
            let marker = if sel { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{marker}{} ({} agents)", tpl.name, tpl.agent_count),
                nav_style(palette, sel),
            )));
        }
        lines.push(Line::raw(""));
    }
    lines.push(Line::from(Span::styled(
        "Company name",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &form.name,
        "Acme Labs",
        !form.submitting,
        palette,
    ));
    if let Some(err) = form.error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }
    lines.push(Line::raw(""));
    let btn_label = if form.submitting {
        " Creating… "
    } else if form.selected_template.is_some() {
        " Create from template "
    } else {
        " Create company "
    };
    lines.push(Line::from(Span::styled(
        format!("▸ [{btn_label}]"),
        nav_style(palette, true),
    )));

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(palette.raised_bg))
            .wrap(Wrap { trim: false }),
        padded,
    );
}

fn render_first_company_keybar(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let mut parts: Vec<&str> = Vec::new();
    if app.api_level >= crate::actions::TEMPLATES_API_LEVEL
        && !app.first_company.templates.is_empty()
    {
        parts.extend(["Tab/↑/↓ Template", "Enter Create"]);
    } else {
        parts.push("Enter Create company");
    }
    if app.api_level >= crate::standalone_chat::STANDALONE_CHAT_API_LEVEL {
        parts.push("Ctrl-H Chat");
    }
    if app.api_level >= crate::skills::PERSONAL_SKILLS_API_LEVEL {
        parts.push("Ctrl-K Skills");
    }
    parts.extend(["Ctrl-U Clear", "Ctrl-C Quit"]);
    let text = parts.join("  ");
    let bar = Paragraph::new(truncate(&text, area.width as usize))
        .style(Style::default().bg(palette.side_bg).fg(palette.text_muted));
    frame.render_widget(bar, area);
}

fn render_keybar(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    result: Option<&AgentsStateResult>,
    palette: &Palette,
) {
    let text = if app.slash.pending_confirm.is_some() {
        "←→ Choose  Enter Confirm  Esc Cancel".to_owned()
    } else if app.computers.picker.is_some() {
        "j/k Move  Enter Open  Esc Close".to_owned()
    } else if app.computers.blocked() {
        let mut parts = vec![];
        if matches!(&app.computers.phase, crate::computers::Phase::Problem(view) if view.problem.retry == crate::problems::Retry::Later)
        {
            parts.push("r Try again");
        }
        if app.computers.is_remote() {
            parts.push("s Back to This computer");
        }
        parts.extend(["C Computers", "q Quit"]);
        parts.join("  ")
    } else if app.dialog.is_some() {
        "Tab/↑↓ Move  ←→/Space Toggle  Enter Confirm/Next  Esc Cancel  Ctrl-C Quit".to_owned()
    } else if app.home_notes_popup.is_some() {
        "j/k Scroll  PgUp/PgDn Page  Esc Close".to_owned()
    } else if app.screen == Screen::Home {
        let mut parts = vec!["1-4 Nav"];
        if result.is_some_and(|r| {
            r.needs
                .iter()
                .any(|n| matches!(n, NeedItem::SpendFault { .. }))
        }) {
            parts.push("k Acknowledge");
        }
        if result.is_some_and(|r| {
            r.needs
                .iter()
                .any(|n| matches!(n, NeedItem::Approval { .. }))
        }) {
            parts.push("a Approve");
        }
        if result.is_some_and(|r| {
            r.needs.iter().any(|n| {
                matches!(
                    n,
                    NeedItem::CompanyBudget { .. }
                        | NeedItem::HeldAgent { .. }
                        | NeedItem::HeldTeam { .. }
                )
            })
        }) {
            parts.push("b Budget");
        }
        parts.push("n Task");
        if app.home_whats_new_visible() {
            parts.push("w What's new");
            parts.push("x Dismiss");
        }
        parts.push("m More");
        if app.companies.len() > 1 {
            parts.push("c Company");
        }
        if app.computers.switcher_visible() {
            parts.push("C Computers");
        }
        parts.push("? Help");
        parts.push("q Quit");
        parts.join("  ")
    } else if app.screen == Screen::Tasks {
        let bar = crate::screens::tasks_keybar(app);
        if app.browse.overlay.is_some()
            || app.browse.comment_armed
            || app.worktrees.is_open()
            || app.attachments_overlay.open
        {
            bar
        } else {
            format!("{bar}  r Refresh  q Quit")
        }
    } else if app.screen == Screen::Runs || app.screen == Screen::Approvals {
        let bar = crate::follow_ui::keybar(app);
        if app.follow.cancel.is_some() {
            bar
        } else {
            format!("{bar}  r Refresh  q Quit")
        }
    } else if app.screen == Screen::Team || app.screen == Screen::Projects {
        let bar = crate::team_ui::keybar(app);
        if app.team.overlay.is_some() {
            bar
        } else {
            format!("{bar}  r Refresh  q Quit")
        }
    } else if app.screen == Screen::Memory {
        let bar = crate::memory_ui::keybar(app);
        if app.memory.is_capturing_text() {
            bar
        } else {
            format!("{bar}  r Refresh  q Quit")
        }
    } else if app.screen == Screen::Spending {
        let bar = crate::spending_ui::keybar(app);
        if app.spending.is_capturing() {
            bar
        } else {
            format!("{bar}  r Refresh  q Quit")
        }
    } else if app.screen == Screen::Connectors {
        let bar = crate::connectors_ui::keybar(app);
        if app.connectors.is_capturing() {
            bar
        } else {
            format!("{bar}  q Quit")
        }
    } else if app.screen == Screen::Activity {
        format!("{}  q Quit", crate::activity::keybar(app))
    } else if app.screen == Screen::Inbox {
        if app.inbox.is_capturing_text() {
            crate::inbox::keybar(app)
        } else {
            format!("{}  q Quit", crate::inbox::keybar(app))
        }
    } else if app.screen == Screen::Assistants {
        if app.assistants.is_capturing_text() {
            crate::assistants::keybar(app).to_owned()
        } else {
            format!("{}  q Quit", crate::assistants::keybar(app))
        }
    } else if app.screen == Screen::StandaloneChat {
        if app.standalone_chat.is_capturing_text() {
            crate::standalone_chat::keybar(app).to_owned()
        } else {
            format!("{}  q Quit", crate::standalone_chat::keybar(app))
        }
    } else if app.screen == Screen::Skills {
        if app.skills.is_capturing_text() {
            crate::skills_ui::keybar(app)
        } else {
            format!("{}  q Quit", crate::skills_ui::keybar(app))
        }
    } else if app.screen == Screen::Settings {
        let bar = crate::settings_ui::keybar(app);
        if app.settings.is_capturing() {
            bar
        } else if app.computers.switcher_visible() {
            format!("{bar}  C Computers  q Quit")
        } else {
            format!("{bar}  q Quit")
        }
    } else {
        let mut parts = vec!["1-4 Nav", "m More"];
        if app.companies.len() > 1 {
            parts.push("c Company");
        }
        parts.extend(["j/k Scroll", "r Refresh", "? Help", "q Quit"]);
        parts.join("  ")
    };
    let bar = Paragraph::new(truncate(&text, area.width as usize))
        .style(Style::default().bg(palette.side_bg).fg(palette.text_muted));
    frame.render_widget(bar, area);
}

fn render_dialog(frame: &mut Frame, area: Rect, dialog: &Dialog, now_ms: i64, palette: &Palette) {
    match dialog {
        Dialog::Approve(d) => render_approve_dialog(frame, area, d, now_ms, palette),
        Dialog::AcknowledgeFault(d) => render_acknowledge_dialog(frame, area, d, palette),
        Dialog::Budget(d) => render_budget_dialog(frame, area, d, palette),
        Dialog::CreateTask(d) => render_task_create_dialog(frame, area, d, palette),
    }
}

/// One source row per visual row, so `body_scroll` moves through a long summary
/// instead of jumping past a single wrapped line.
fn push_text(lines: &mut Vec<Line<'static>>, text: &str, width: u16, style: Style) {
    let width = usize::from(width.max(1));
    if text.is_empty() {
        lines.push(Line::from(Span::styled(String::new(), style)));
        return;
    }
    for source in text.split('\n') {
        if source.is_empty() {
            lines.push(Line::from(Span::styled(String::new(), style)));
            continue;
        }
        let mut rest = source;
        while !rest.is_empty() {
            let mut end = 0;
            for (count, (index, ch)) in rest.char_indices().enumerate() {
                if count == width {
                    break;
                }
                end = index + ch.len_utf8();
            }
            let (chunk, next) = rest.split_at(end);
            lines.push(Line::from(Span::styled(chunk.to_owned(), style)));
            rest = next;
        }
    }
}

fn text_rows(text: &str, width: u16) -> u16 {
    let width = usize::from(width.max(1));
    text.split('\n')
        .map(|line| {
            let n = line.chars().count();
            if n == 0 {
                1
            } else {
                u16::try_from(n.div_ceil(width)).unwrap_or(u16::MAX)
            }
        })
        .sum::<u16>()
        .max(1)
}

fn render_approve_dialog(
    frame: &mut Frame,
    area: Rect,
    dialog: &ApproveDialog,
    now_ms: i64,
    palette: &Palette,
) {
    let w = area.width.saturating_sub(4).min(68);
    let h = area.height.saturating_sub(2).clamp(14, 36);
    let popup = centered_rect(w, h, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(" Approve this request? ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let padded = inset(inner);
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let mut body: Vec<Line<'static>> = vec![
        Line::from(Span::styled(
            format!(
                "{} asked {}.",
                dialog.agent_name,
                ago_words(dialog.approval.created_at, now_ms)
            ),
            Style::default().fg(palette.text_secondary),
        )),
        Line::from(Span::styled(
            dialog.approval.title.clone(),
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        )),
    ];

    if let Some(task_label) = dialog.task_label.as_deref() {
        body.push(Line::from(Span::styled(
            task_label.to_owned(),
            Style::default().fg(palette.text_muted),
        )));
    }

    // An outside call shows the arguments it is bound to, and not `details`.
    // The summary is the same text the app shows: already redacted, not cut further.
    if let Some(ext) = dialog.approval.external.as_ref() {
        push_text(
            &mut body,
            &format!("Calls {} on {}.", ext.tool, ext.connector_name),
            padded.width,
            Style::default().fg(palette.text_secondary),
        );
        push_text(
            &mut body,
            "Arguments, as the agent gave them (secrets removed, long values cut)",
            padded.width,
            Style::default().fg(palette.text_muted),
        );
        let summary = ext.arguments_summary.trim();
        let shown = if summary.is_empty() {
            "(no arguments)"
        } else {
            summary
        };
        push_text(
            &mut body,
            shown,
            padded.width,
            Style::default().fg(palette.text),
        );
    } else if let Some(hire) = &dialog.approval.hire {
        push_text(
            &mut body,
            &crate::actions::hire_approval_words(hire),
            padded.width,
            Style::default().fg(palette.text_secondary),
        );
    } else {
        if let Some(gone) = &dialog.approval.delete {
            push_text(
                &mut body,
                &crate::actions::delete_words(gone),
                padded.width,
                Style::default().fg(palette.text),
            );
        }
        let details = dialog.approval.details.trim();
        if details.is_empty() {
            body.push(Line::from(Span::styled(
                "The agent gave no details.",
                Style::default().fg(palette.text_muted),
            )));
        } else {
            push_text(
                &mut body,
                details,
                padded.width,
                Style::default().fg(palette.text_secondary),
            );
        }
    }

    let approve_active = dialog.decision == ApprovalDecision::Approved;
    let mut pinned: Vec<Line<'static>> = Vec::new();
    if dialog.approval.external.is_some() {
        pinned.push(Line::from(Span::styled(
            EXTERNAL_ONCE_ONLY,
            Style::default().fg(palette.text_muted),
        )));
    }
    if let Some(counted) = dialog.counted_decision_line() {
        pinned.push(Line::from(Span::styled(
            counted,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        )));
    }

    if let Some(stale) = dialog.stale.as_deref() {
        pinned.push(Line::from(Span::styled(
            format!("▲ {stale}"),
            Style::default().fg(palette.text),
        )));
        pinned.push(Line::raw(""));
        pinned.push(Line::from(Span::styled(
            "Press Esc to close.",
            Style::default().fg(palette.text_muted),
        )));
    } else {
        body.push(Line::raw(""));
        body.push(Line::from(vec![
            Span::styled(
                "Reason (optional)  ",
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} sees this next run", dialog.agent_name),
                Style::default().fg(palette.text_muted),
            ),
        ]));
        body.push(input_line(
            &dialog.reason,
            "Add a note for the agent",
            dialog.focus == ApproveFocus::Reason && !dialog.submitting,
            palette,
        ));

        let dec_focused = dialog.focus == ApproveFocus::Decision;
        let approve_tag = if approve_active {
            "[● Approve]"
        } else {
            "[  Approve]"
        };
        let reject_tag = if !approve_active {
            "[● Reject]"
        } else {
            "[  Reject]"
        };
        body.push(Line::from(vec![
            Span::styled(
                if dec_focused {
                    "▸ Decision: "
                } else {
                    "  Decision: "
                },
                if dec_focused {
                    nav_style(palette, true)
                } else {
                    Style::default().fg(palette.text_secondary)
                },
            ),
            Span::styled(
                approve_tag,
                if dec_focused && approve_active {
                    nav_style(palette, true)
                } else if approve_active {
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text_muted)
                },
            ),
            Span::raw("  "),
            Span::styled(
                reject_tag,
                if dec_focused && !approve_active {
                    nav_style(palette, true)
                } else if !approve_active {
                    Style::default()
                        .fg(palette.text)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text_muted)
                },
            ),
        ]));

        if let Some(err) = dialog.error.as_deref() {
            pinned.push(Line::from(Span::styled(
                format!("▲ {err}"),
                Style::default().fg(palette.text),
            )));
        }
        let verb = if approve_active { "Approve" } else { "Reject" };
        let wake = format!(
            "{verb} this request? {} will be woken once and told your decision.",
            dialog.agent_name
        );
        pinned.push(Line::from(Span::styled(
            wake,
            Style::default().fg(palette.text_secondary),
        )));
        pinned.push(Line::raw(""));
        let confirm_label = if dialog.submitting {
            "Saving…"
        } else if approve_active {
            "Confirm approval"
        } else {
            "Confirm rejection"
        };
        pinned.push(Line::from(vec![
            button_span(
                confirm_label,
                dialog.focus == ApproveFocus::Confirm && !dialog.submitting,
                palette,
            ),
            Span::raw("   "),
            button_span(
                "Cancel",
                dialog.focus == ApproveFocus::Cancel && !dialog.submitting,
                palette,
            ),
        ]));
    }

    let mut pinned_rows = 0u16;
    if dialog.approval.external.is_some() {
        pinned_rows = pinned_rows.saturating_add(text_rows(EXTERNAL_ONCE_ONLY, padded.width));
    }
    if dialog.counted_decision_line().is_some() {
        pinned_rows = pinned_rows.saturating_add(1);
    }
    if let Some(stale) = dialog.stale.as_deref() {
        pinned_rows = pinned_rows.saturating_add(text_rows(&format!("▲ {stale}"), padded.width));
        pinned_rows = pinned_rows.saturating_add(2);
    } else {
        if let Some(err) = dialog.error.as_deref() {
            pinned_rows = pinned_rows.saturating_add(text_rows(&format!("▲ {err}"), padded.width));
        }
        let verb = if approve_active { "Approve" } else { "Reject" };
        let wake = format!(
            "{verb} this request? {} will be woken once and told your decision.",
            dialog.agent_name
        );
        pinned_rows = pinned_rows.saturating_add(text_rows(&wake, padded.width));
        pinned_rows = pinned_rows.saturating_add(2);
    }
    let pinned_rows = pinned_rows.min(padded.height.saturating_sub(1)).max(1);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(padded.height.saturating_sub(pinned_rows)),
            Constraint::Length(pinned_rows),
        ])
        .split(padded);

    let surface = Style::default().bg(palette.raised_bg);
    frame.render_widget(
        Paragraph::new(body)
            .style(surface)
            .wrap(Wrap { trim: false })
            .scroll((dialog.body_scroll, 0)),
        chunks[0],
    );
    frame.render_widget(
        Paragraph::new(pinned)
            .style(surface)
            .wrap(Wrap { trim: false }),
        chunks[1],
    );
}

fn render_acknowledge_dialog(
    frame: &mut Frame,
    area: Rect,
    dialog: &AcknowledgeDialog,
    palette: &Palette,
) {
    let w = area.width.saturating_sub(4).min(68);
    let h = area.height.saturating_sub(2).min(13);
    let popup = centered_rect(w, h, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(" Acknowledge the spend fault? ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let padded = inset(inner);
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        "Spend could not be recorded for this company, so no run can start. Acknowledging lets runs start again. The spend that was not recorded is not reconstructed and stays missing from this month's total. Raising a budget does not clear this.",
        Style::default().fg(palette.text_secondary),
    ))];

    if !dialog.fault.detail.trim().is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![
            Span::styled("Detail: ", Style::default().fg(palette.text_muted)),
            Span::styled(
                dialog.fault.detail.clone(),
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    if let Some(err) = dialog.error.as_deref() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }

    lines.push(Line::raw(""));
    let confirm_label = if dialog.submitting {
        "Acknowledging…"
    } else {
        "Confirm acknowledge"
    };
    lines.push(Line::from(vec![
        button_span(
            "Cancel",
            dialog.focus == ConfirmFocus::Cancel && !dialog.submitting,
            palette,
        ),
        Span::raw("   "),
        button_span(
            confirm_label,
            dialog.focus == ConfirmFocus::Confirm && !dialog.submitting,
            palette,
        ),
    ]));

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(palette.raised_bg))
            .wrap(Wrap { trim: false }),
        padded,
    );
}

fn render_budget_dialog(frame: &mut Frame, area: Rect, dialog: &BudgetDialog, palette: &Palette) {
    let w = area.width.saturating_sub(4).min(68);
    let h = area.height.saturating_sub(2).clamp(16, 28);
    let popup = centered_rect(w, h, area);
    frame.render_widget(Clear, popup);

    let title = format!(" {} ", dialog.title());
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let padded = inset(inner);
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let now_part = dialog
        .existing_limit_e7
        .map(|e7| format!(" Now: {} a month.", format_money_e7(e7)))
        .unwrap_or_default();
    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        format!(
            "Monthly limit for {}. Months start at 00:00 UTC.{now_part}",
            dialog.subject
        ),
        Style::default().fg(palette.text_secondary),
    ))];

    if let Some(err) = dialog.form_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }
    lines.push(Line::raw(""));

    // Limit
    lines.push(Line::from(Span::styled(
        "Monthly limit (dollars)",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &dialog.limit,
        "25.00",
        dialog.focus == BudgetFocus::Limit && !dialog.submitting,
        palette,
    ));
    if let Some(err) = dialog.limit_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("  ▲ {err}"),
            Style::default().fg(palette.text),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Only priced usage counts.",
            Style::default().fg(palette.text_muted),
        )));
    }

    // Warn percent
    lines.push(Line::from(Span::styled(
        "Warn at (percent of the limit)",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &dialog.warn,
        "80",
        dialog.focus == BudgetFocus::Warn && !dialog.submitting,
        palette,
    ));
    if let Some(err) = dialog.warn_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("  ▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }

    // Hard stop checkbox
    let check = if dialog.hard_stop { "[x]" } else { "[ ]" };
    let hs_focused = dialog.focus == BudgetFocus::HardStop && !dialog.submitting;
    lines.push(Line::from(Span::styled(
        format!(
            "{}{check} Stop runs when the limit is reached",
            if hs_focused { "▸ " } else { "  " }
        ),
        if hs_focused {
            nav_style(palette, true)
        } else {
            Style::default().fg(palette.text)
        },
    )));
    lines.push(Line::from(Span::styled(
        if dialog.hard_stop {
            "Agents under this budget are held and start no new run until the month rolls over or you raise the limit. A run already going finishes."
        } else {
            "Off: reaching the limit only warns. Nothing is held."
        },
        Style::default().fg(palette.text_muted),
    )));

    // Reservation
    lines.push(Line::from(Span::styled(
        "Held back per run (dollars)",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &dialog.reservation,
        "0.50",
        dialog.focus == BudgetFocus::Reservation && !dialog.submitting,
        palette,
    ));
    if let Some(err) = dialog.reservation_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("  ▲ {err}"),
            Style::default().fg(palette.text),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Safety margin per run, not a charge.",
            Style::default().fg(palette.text_muted),
        )));
    }

    lines.push(Line::raw(""));
    let save_label = if dialog.submitting {
        "Saving…"
    } else if dialog.existing_limit_e7.is_some() {
        "Save budget"
    } else {
        "Set budget"
    };
    lines.push(Line::from(vec![
        button_span(
            save_label,
            dialog.focus == BudgetFocus::Save && !dialog.submitting,
            palette,
        ),
        Span::raw("   "),
        button_span(
            "Cancel",
            dialog.focus == BudgetFocus::Cancel && !dialog.submitting,
            palette,
        ),
    ]));

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(palette.raised_bg))
            .wrap(Wrap { trim: false }),
        padded,
    );
}

fn render_task_create_dialog(
    frame: &mut Frame,
    area: Rect,
    dialog: &TaskCreateDialog,
    palette: &Palette,
) {
    let w = area.width.saturating_sub(4).min(70);
    let height = if dialog.overrides_shown() { 22 } else { 19 };
    let h = area.height.saturating_sub(2).min(height);
    let popup = centered_rect(w, h, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(" New task ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let padded = inset(inner);
    if padded.width == 0 || padded.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        "Pick the agent and the project. Assigning an active agent starts a run.",
        Style::default().fg(palette.text_secondary),
    ))];
    if let Some(parent) = dialog.parent_label.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("Sub-task of {parent}"),
            Style::default().fg(palette.text),
        )));
    }
    if let Some(err) = dialog.form_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }
    lines.push(Line::raw(""));

    lines.push(Line::from(Span::styled(
        "Title",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &dialog.title,
        "Implement API health check",
        dialog.focus == TaskCreateFocus::Title && !dialog.submitting,
        palette,
    ));
    if let Some(err) = dialog.title_error.as_deref() {
        lines.push(Line::from(Span::styled(
            format!("  ▲ {err}"),
            Style::default().fg(palette.text),
        )));
    }

    lines.push(Line::from(Span::styled(
        "Description (optional)",
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(input_line(
        &dialog.description,
        "Context, acceptance criteria, links…",
        dialog.focus == TaskCreateFocus::Description && !dialog.submitting,
        palette,
    ));

    lines.push(selector_line(
        "Status",
        task_status_label(dialog.status),
        dialog.focus == TaskCreateFocus::Status && !dialog.submitting,
        palette,
    ));
    lines.push(selector_line(
        "Priority",
        task_priority_label(dialog.priority),
        dialog.focus == TaskCreateFocus::Priority && !dialog.submitting,
        palette,
    ));
    lines.push(selector_line(
        "Kind",
        task_kind_label(dialog.kind),
        dialog.focus == TaskCreateFocus::Kind && !dialog.submitting,
        palette,
    ));
    lines.push(selector_line(
        "Assignee",
        dialog.selected_assignee_label(),
        dialog.focus == TaskCreateFocus::Assignee && !dialog.submitting,
        palette,
    ));
    lines.push(Line::from(Span::styled(
        "  Assigning an active agent wakes it up.",
        Style::default().fg(palette.text_muted),
    )));
    lines.push(selector_line(
        "Project",
        dialog.selected_project_label(),
        dialog.focus == TaskCreateFocus::Project && !dialog.submitting,
        palette,
    ));
    if dialog.project_defaults {
        lines.push(Line::from(Span::styled(
            "  u sets No project (skips the agent's default).",
            Style::default().fg(palette.text_muted),
        )));
    }

    if dialog.overrides_shown() {
        lines.push(Line::raw("Model override"));
        lines.push(input_line(
            &dialog.model_override,
            "Follow the agent",
            dialog.focus == TaskCreateFocus::ModelOverride && !dialog.submitting,
            palette,
        ));
        lines.push(selector_line(
            "Effort override",
            dialog.selected_effort_label(),
            dialog.focus == TaskCreateFocus::EffortOverride && !dialog.submitting,
            palette,
        ));
    }

    lines.push(Line::raw(""));
    let create_label = if dialog.submitting {
        "Creating…"
    } else {
        "Create task"
    };
    lines.push(Line::from(vec![
        button_span(
            create_label,
            dialog.focus == TaskCreateFocus::Submit && !dialog.submitting,
            palette,
        ),
        Span::raw("   "),
        button_span(
            "Cancel",
            dialog.focus == TaskCreateFocus::Cancel && !dialog.submitting,
            palette,
        ),
    ]));

    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(palette.raised_bg))
            .wrap(Wrap { trim: false }),
        padded,
    );
}

fn inset(inner: Rect) -> Rect {
    Rect::new(
        inner.x.saturating_add(1),
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    )
}

fn input_line(value: &str, placeholder: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let prefix = if focused { "▸ " } else { "  " };
    if value.is_empty() {
        let cursor = if focused { "_" } else { "" };
        Line::from(vec![
            Span::styled(
                prefix,
                if focused {
                    nav_style(palette, true)
                } else {
                    Style::default().fg(palette.text_muted)
                },
            ),
            Span::styled(
                format!("{cursor}{placeholder}"),
                if focused {
                    Style::default()
                        .fg(palette.text_muted)
                        .bg(if palette.is_plain {
                            ratatui::style::Color::Reset
                        } else {
                            palette.current_bg
                        })
                } else {
                    Style::default().fg(palette.text_muted)
                },
            ),
        ])
    } else {
        let cursor = if focused { "_" } else { "" };
        Line::from(vec![
            Span::styled(
                prefix,
                if focused {
                    nav_style(palette, true)
                } else {
                    Style::default().fg(palette.text_muted)
                },
            ),
            Span::styled(
                format!("{value}{cursor}"),
                if focused {
                    nav_style(palette, true)
                } else {
                    Style::default().fg(palette.text)
                },
            ),
        ])
    }
}

fn selector_line(label: &str, value: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let prefix = if focused { "▸ " } else { "  " };
    let val_style = if focused {
        nav_style(palette, true)
    } else {
        Style::default().fg(palette.text)
    };
    Line::from(vec![
        Span::styled(
            format!("{prefix}{label:<10} "),
            if focused {
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.text_secondary)
            },
        ),
        Span::styled(format!("◄ {value} ►"), val_style),
    ])
}

fn button_span(label: &str, focused: bool, palette: &Palette) -> Span<'static> {
    if focused {
        Span::styled(format!("▸ [ {label} ]"), nav_style(palette, true))
    } else {
        Span::styled(
            format!("  [ {label} ]"),
            Style::default().fg(palette.text_secondary),
        )
    }
}

fn render_more_overlay(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let items = app.visible_more_screens();
    let height = (items.len() as u16 + 2).min(area.height);
    let popup = centered_rect(30, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" More ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let lines: Vec<Line<'static>> = items
        .iter()
        .enumerate()
        .map(|(i, screen)| {
            let selected = i == app.more_index;
            let marker = if selected { "▸ " } else { "  " };
            let style = if selected {
                nav_style(palette, true)
            } else {
                Style::default()
                    .fg(palette.text_secondary)
                    .bg(palette.raised_bg)
            };
            Line::from(Span::styled(
                format!("{marker}{} {}", screen.shortcut(), screen.label()),
                style,
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_company_picker(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let height = (app.companies.len() as u16 + 5).min(area.height.saturating_sub(2));
    let popup = centered_rect(38, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Switch company ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let mut lines: Vec<Line<'static>> = app
        .companies
        .iter()
        .enumerate()
        .map(|(i, company)| {
            let selected = i == app.company_picker_index;
            let current = app.active_company_id.as_ref() == Some(&company.id);
            let marker = if selected { "▸ " } else { "  " };
            let suffix = if current { " (current)" } else { "" };
            let style = if selected {
                nav_style(palette, true)
            } else {
                Style::default()
                    .fg(palette.text_secondary)
                    .bg(palette.raised_bg)
            };
            Line::from(Span::styled(
                format!("{marker}{}{suffix}", company.name),
                style,
            ))
        })
        .collect();
    if !lines.is_empty() && usize::from(inner.height) > lines.len() + 1 {
        lines.push(Line::raw(""));
    }
    if usize::from(inner.height) > lines.len() {
        let new_label = if app.api_level >= crate::actions::TEMPLATES_API_LEVEL {
            "  n  New company / template"
        } else {
            "  n  New company"
        };
        lines.push(Line::from(Span::styled(
            new_label,
            Style::default()
                .fg(palette.text_muted)
                .bg(palette.raised_bg),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_help_overlay(frame: &mut Frame, area: Rect, palette: &Palette) {
    let popup = centered_rect(58, 18, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Keys ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let lines = vec![
        Line::from("1 / 2 / 3 / 4   Home, Tasks, Team, Memory"),
        Line::from("m               More (Runs, Projects, Spending, ...)"),
        Line::from("5..0 ,          Jump directly to a More screen"),
        Line::from("a / b / k / n   Home: Approve, Budget, Ack fault, New task"),
        Line::from("Enter           Home: open or act on selected card"),
        Line::from("e               Expand / collapse Home needs"),
        Line::from("c               Switch company"),
        Line::from("C               Switch computer (when others are added)"),
        Line::from("j / k  ↑ / ↓    Select Home card or scroll"),
        Line::from("r               Refresh from server"),
        Line::from("? / Esc         Toggle or close help"),
        Line::from("q / Ctrl-C      Quit"),
    ];
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().fg(palette.text_secondary)),
        inner,
    );
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn nav_style(palette: &Palette, active: bool) -> Style {
    if !active {
        return Style::default().fg(palette.text_secondary);
    }
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default()
            .fg(palette.text)
            .bg(palette.current_bg)
            .add_modifier(Modifier::BOLD)
    }
}

fn amber_text_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(palette.light)
    }
}

/// Water is ONLY for running glyphs/indicators, never for text.
fn water_glyph_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.water)
    }
}

pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        text.to_owned()
    } else if max_chars == 1 {
        "…".into()
    } else {
        let cut: String = text.chars().take(max_chars - 1).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohead_core::governance::{Approval, ApprovalStatus, BudgetsListResult};
    use zerohead_core::{
        AdapterKind, Agent, AgentId, AgentStatus, AgentTrust, ApprovalId, Company, CompanyId, Run,
        RunId, RunStatus,
    };

    use crate::state::{CompanyData, ConnectionStatus, Screen};

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn sample_app() -> AppState {
        let company_id = CompanyId::from("c1");
        let ada = Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from("a1"),
            name: "Ada".into(),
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
            created_at: 1_000,
            updated_at: 1_000,
        };
        let approval = Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Run database migration".into(),
            details: String::new(),
            agent_id: ada.id.clone(),
            run_id: RunId::from("r1"),
            task_id: None,
            blocked_task: false,
            status: ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            reason: None,
            external: None,
            hire: None,
            delete: None,
            created_at: 1_000,
            updated_at: 1_000,
        };
        let running = Run {
            id: RunId::from("r2"),
            agent_id: ada.id.clone(),
            task_id: None,
            status: RunStatus::Running,
            started_at: Some(10_000),
            finished_at: None,
            exit_code: None,
            error: None,
            session_id: None,
            result_text: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            estimated_cost_e7: None,
            seen_at: None,
            effective_adapter: None,
            effective_model: None,
            effective_effort: None,
            model_source: None,
            fallback_reason: None,
            fallback_index: None,
            worktree_branch: None,
            created_at: 10_000,
            updated_at: 10_000,
        };
        AppState {
            computer_label: "This computer".into(),
            server_info: None,
            connection: ConnectionStatus::Connected,
            companies: vec![Company {
                id: company_id.clone(),
                name: "Acme".into(),
                created_at: 1_000,
                updated_at: 1_000,
            }],
            active_company_id: Some(company_id),
            company_data: CompanyData {
                loaded: true,
                agents: vec![ada],
                approvals: vec![approval],
                budgets: BudgetsListResult {
                    budgets: vec![],
                    fault: None,
                },
                runs: vec![running],
                ..CompanyData::default()
            },
            ..AppState::default()
        }
    }

    #[test]
    fn renders_home_at_80x24_and_120x40_and_placeholder_screens() {
        let mut app = sample_app();

        for (width, height) in [(80, 24), (120, 40)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|frame| render(frame, &app, 190_000, ColorMode::TrueColor))
                .unwrap();
            let text = buffer_text(&terminal);
            assert!(text.contains("zerohead"), "{width}x{height}:\n{text}");
            assert!(text.contains("Acme"), "{width}x{height}:\n{text}");
            assert!(
                text.contains("One thing needs you."),
                "{width}x{height}:\n{text}"
            );
            assert!(
                text.contains("Run database migration"),
                "{width}x{height}:\n{text}"
            );
            assert!(text.contains("Running now"), "{width}x{height}:\n{text}");
        }

        // Narrow terminal (< 72 cols) collapses sidebar without panicking.
        let mut narrow = Terminal::new(TestBackend::new(60, 20)).unwrap();
        narrow
            .draw(|frame| render(frame, &app, 190_000, ColorMode::Plain))
            .unwrap();
        let text = buffer_text(&narrow);
        assert!(text.contains("One thing needs you."), "60x20:\n{text}");

        // Settings is a real screen now (Milestone 8).
        app.screen = Screen::Settings;
        let mut tasks_term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        tasks_term
            .draw(|frame| render(frame, &app, 190_000, ColorMode::Ansi256))
            .unwrap();
        let text = buffer_text(&tasks_term);
        assert!(text.contains("Settings"), "{text}");
        assert!(!text.contains("Not built yet"), "{text}");
        assert!(text.contains("Paired devices"), "{text}");
    }

    #[test]
    fn water_is_never_text_and_plain_mode_emits_no_colours() {
        let app = sample_app();

        // In TrueColor, water (#9fcdc4) must never be used on any alphanumeric text cell.
        let mut tc = Terminal::new(TestBackend::new(120, 40)).unwrap();
        tc.draw(|frame| render(frame, &app, 190_000, ColorMode::TrueColor))
            .unwrap();
        let water = ratatui::style::Color::Rgb(0x9f, 0xcd, 0xc4);
        let buf = tc.backend().buffer();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                if cell.fg == water {
                    assert!(
                        !cell.symbol().chars().any(char::is_alphanumeric),
                        "water used on text cell {:?} at ({x},{y})",
                        cell.symbol()
                    );
                }
            }
        }

        // In Plain (NO_COLOR), every cell uses Color::Reset for fg and bg.
        let mut plain = Terminal::new(TestBackend::new(80, 24)).unwrap();
        plain
            .draw(|frame| render(frame, &app, 190_000, ColorMode::Plain))
            .unwrap();
        let buf = plain.backend().buffer();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                assert_eq!(cell.fg, ratatui::style::Color::Reset, "fg at ({x},{y})");
                assert_eq!(cell.bg, ratatui::style::Color::Reset, "bg at ({x},{y})");
            }
        }

        // Very small terminal shows a graceful message without panicking.
        let mut tiny = Terminal::new(TestBackend::new(30, 10)).unwrap();
        tiny.draw(|frame| render(frame, &app, 190_000, ColorMode::TrueColor))
            .unwrap();
        let text = buffer_text(&tiny);
        assert!(text.contains("Terminal too small"), "{text}");
    }

    fn maybe_write_snapshot(name: &str, text: &str) {
        if let Some(dir) = std::env::var_os("ZEROHEAD_WRITE_TUI_SNAPSHOTS") {
            let dir_path = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir_path).unwrap();
            std::fs::write(dir_path.join(name), text).unwrap();
        }
    }

    fn render_text(app: &AppState, width: u16, height: u16, mode: ColorMode) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, app, 190_000, mode))
            .unwrap();
        buffer_text(&terminal)
    }

    #[test]
    fn renders_first_company_without_sidebar_at_80x24_and_120x40() {
        let mut app = AppState {
            device_name: Some("Terminal (devbox)".into()),
            connection: ConnectionStatus::Connected,
            companies: vec![],
            ..AppState::default()
        };
        app.first_company.name = "Acme Labs".into();

        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("first-company-{w}x{h}.txt"), &text);
            assert!(text.contains("Welcome to zerohead"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Create your first company"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Acme Labs"), "{w}x{h}:\n{text}");
            assert!(text.contains("Create company"), "{w}x{h}:\n{text}");
            // Must NOT show the sidebar before a company exists.
            assert!(!text.contains("2 Tasks"), "{w}x{h}:\n{text}");
            assert!(!text.contains("m More"), "{w}x{h}:\n{text}");
        }
    }

    #[test]
    fn renders_home_and_all_m2_dialogs_at_80x24_and_120x40() {
        use crate::actions::{
            AcknowledgeDialog, ApproveDialog, BudgetDialog, Dialog, TaskCreateDialog,
        };
        use zerohead_core::governance::{Budget, SpendFault};
        use zerohead_core::{BudgetId, Project, ProjectId, TaskKind, TaskPriority, TaskStatus};

        let mut home = sample_app();
        home.company_data.tasks.push(Task {
            id: zerohead_core::TaskId::from("t1"),
            number: 14,
            title: "Apply auth schema update".into(),
            description: String::new(),
            status: TaskStatus::Blocked,
            kind: TaskKind::Work,
            priority: TaskPriority::High,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: zerohead_core::Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        });
        home.company_data.approvals[0].task_id = Some(zerohead_core::TaskId::from("t1"));
        home.company_data.approvals[0].details =
            "Runs migration 0042 to add the sessions index.".into();

        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&home, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("home-{w}x{h}.txt"), &text);
            assert!(text.contains("[a] Approve"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Write a task for your company"),
                "{w}x{h}:\n{text}"
            );
        }

        // Approve confirmation dialog
        let mut approve_app = home.clone();
        approve_app.dialog = Some(Dialog::Approve(Box::new(ApproveDialog::new(
            CompanyId::from("c1"),
            home.company_data.approvals[0].clone(),
            "Ada".into(),
            home.company_data.tasks.first(),
        ))));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&approve_app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("approve-dialog-{w}x{h}.txt"), &text);
            assert!(text.contains("Approve this request?"), "{w}x{h}:\n{text}");
            assert!(text.contains("Run database migration"), "{w}x{h}:\n{text}");
            assert!(text.contains("Confirm approval"), "{w}x{h}:\n{text}");
            assert!(text.contains("Cancel"), "{w}x{h}:\n{text}");
        }

        // Acknowledge spend fault confirmation dialog
        let fault = SpendFault {
            raised_at: 100_000,
            run_id: None,
            detail: "database disk image is full".into(),
        };
        let mut fault_app = home.clone();
        fault_app.company_data.budgets.fault = Some(fault.clone());
        fault_app.dialog = Some(Dialog::AcknowledgeFault(AcknowledgeDialog::new(
            CompanyId::from("c1"),
            fault,
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&fault_app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("acknowledge-fault-dialog-{w}x{h}.txt"), &text);
            assert!(
                text.contains("Acknowledge the spend fault?"),
                "{w}x{h}:\n{text}"
            );
            assert!(
                text.contains("database disk image is full"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Confirm acknowledge"), "{w}x{h}:\n{text}");
        }

        // Raise budget dialog
        let budget = Budget {
            id: BudgetId::from("b1"),
            scope: BudgetScope::Company,
            agent_id: None,
            team_id: None,
            limit_e7: 500_000_000,
            warn_percent: 80,
            hard_stop: true,
            reservation_e7: 5_000_000,
            created_at: 0,
            updated_at: 0,
        };
        let mut budget_app = home.clone();
        budget_app.dialog = Some(Dialog::Budget(BudgetDialog::new(
            CompanyId::from("c1"),
            BudgetScope::Company,
            None,
            Some(&budget),
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&budget_app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("raise-budget-dialog-{w}x{h}.txt"), &text);
            assert!(
                text.contains("Raise the company budget"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Monthly limit (dollars)"), "{w}x{h}:\n{text}");
            assert!(text.contains("Save budget"), "{w}x{h}:\n{text}");
        }

        // Create task dialog
        let project = Project {
            id: ProjectId::from("p1"),
            name: "API server".into(),
            path: "/srv/api".into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 0,
            updated_at: 0,
        };
        let mut task_app = home.clone();
        let mut task_dialog = TaskCreateDialog::new(
            CompanyId::from("c1"),
            &home.company_data.agents,
            &[project],
            true,
            49,
        );
        task_dialog.title = "Add health endpoint".into();
        task_dialog.assignee_index = 1;
        task_dialog.project_index = 1;
        task_app.dialog = Some(Dialog::CreateTask(task_dialog));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&task_app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("create-task-dialog-{w}x{h}.txt"), &text);
            assert!(text.contains("New task"), "{w}x{h}:\n{text}");
            assert!(text.contains("Add health endpoint"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Assigning an active agent wakes it up."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Create task"), "{w}x{h}:\n{text}");
        }

        // Plain (NO_COLOR) mode must keep every cell on Color::Reset across all M2 views too.
        let mut first_co = AppState {
            device_name: Some("Terminal".into()),
            connection: ConnectionStatus::Connected,
            companies: vec![],
            ..AppState::default()
        };
        first_co.first_company.name = "Acme".into();
        for view in [&first_co, &approve_app, &fault_app, &budget_app, &task_app] {
            let mut plain = Terminal::new(TestBackend::new(80, 24)).unwrap();
            plain
                .draw(|frame| render(frame, view, 190_000, ColorMode::Plain))
                .unwrap();
            let buf = plain.backend().buffer();
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    let cell = &buf[(x, y)];
                    assert_eq!(cell.fg, ratatui::style::Color::Reset, "fg at ({x},{y})");
                    assert_eq!(cell.bg, ratatui::style::Color::Reset, "bg at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn external_approve_shows_the_whole_summary_and_pins_confirm() {
        use zerohead_core::ConnectorId;
        use zerohead_core::connectors::ExternalAction;

        let mut app = sample_app();
        let mut approval = app.company_data.approvals[0].clone();
        approval.details = "HIDDEN_DETAILS_MUST_NOT_SHOW".into();
        let summary = format!("{}TAILMARK", "a".repeat(800));
        approval.external = Some(ExternalAction {
            connector_id: ConnectorId::from("conn-1"),
            connector_name: "GitHub".into(),
            tool: "create_issue".into(),
            exposed_name: "create_issue".into(),
            arguments_summary: summary,
            arguments_digest: "digest".into(),
            used_at: None,
            expires_at: None,
        });
        app.dialog = Some(Dialog::Approve(Box::new(ApproveDialog::new(
            CompanyId::from("c1"),
            approval,
            "Ada".into(),
            None,
        ))));

        let top = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            top.contains("once, with exactly these")
                && top.contains("any other arguments needs a new approval."),
            "once-only warning must stay on screen:\n{top}"
        );
        assert!(top.contains("Confirm approval"), "{top}");
        assert!(top.contains("Cancel"), "{top}");
        assert!(
            !top.contains("HIDDEN_DETAILS_MUST_NOT_SHOW"),
            "external approvals do not show details:\n{top}"
        );
        assert!(
            !top.contains("TAILMARK"),
            "the tail is below the fold until the body scrolls:\n{top}"
        );

        let Dialog::Approve(dialog) = app.dialog.as_mut().unwrap() else {
            panic!("approve dialog");
        };
        dialog.body_scroll = 8;
        let scrolled = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            scrolled.contains("TAILMARK"),
            "scrolling the body reveals the rest of the summary:\n{scrolled}"
        );
        assert!(scrolled.contains("Confirm approval"), "{scrolled}");
        assert!(
            scrolled.contains("once, with exactly these")
                && scrolled.contains("any other arguments needs a new approval."),
            "the warning stays pinned while the body scrolls:\n{scrolled}"
        );
        assert!(!scrolled.contains("HIDDEN_DETAILS_MUST_NOT_SHOW"));
    }

    #[test]
    fn approve_details_keep_a_command_after_earlier_lines() {
        let mut app = sample_app();
        let mut approval = app.company_data.approvals[0].clone();
        approval.details = "Why this is needed.\n\nThe command is cargo test -- --exact".into();
        app.dialog = Some(Dialog::Approve(Box::new(ApproveDialog::new(
            CompanyId::from("c1"),
            approval,
            "Ada".into(),
            None,
        ))));
        let text = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(text.contains("Why this is needed."), "{text}");
        assert!(
            text.contains("The command is cargo test -- --exact"),
            "{text}"
        );
        assert!(text.contains("Confirm approval"), "{text}");
    }

    #[test]
    fn conflict_shows_the_decision_that_counts() {
        use zerohead_core::governance::ApprovalStatus;

        let mut app = sample_app();
        let approval = app.company_data.approvals[0].clone();
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), approval.clone(), "Ada".into(), None);
        dialog.stale = Some(
            "This approval was already decided, maybe from another device. The decision shown below is the one that counts. Nothing was changed.".into(),
        );
        let mut decided = approval;
        decided.status = ApprovalStatus::Approved;
        decided.decided_by = Some("user".into());
        dialog.note_counted(&decided);
        app.dialog = Some(Dialog::Approve(Box::new(dialog)));

        let text = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            text.contains("The decision shown below is the one that counts."),
            "{text}"
        );
        assert!(text.contains("Approved by You."), "{text}");
        assert!(text.contains("Press Esc to close."), "{text}");
        assert!(!text.contains("Confirm approval"), "{text}");
    }

    fn assert_water_is_not_text(app: &AppState, width: u16, height: u16) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, app, 190_000, ColorMode::TrueColor))
            .unwrap();
        let water = ratatui::style::Color::Rgb(0x9f, 0xcd, 0xc4);
        let buf = terminal.backend().buffer();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                if cell.fg == water {
                    assert!(
                        !cell.symbol().chars().any(char::is_alphanumeric),
                        "water used on text {:?} at ({x},{y}) in {width}x{height}",
                        cell.symbol()
                    );
                }
            }
        }
    }

    #[test]
    fn renders_tasks_list_detail_comment_and_details_at_80x24_and_120x40() {
        use zerohead_core::governance::TaskCostRow;
        use zerohead_core::{Actor, Task, TaskId, TaskKind, TaskPriority, TaskStatus};

        use crate::browse::{DetailsDraft, DetailsFocus, Overlay};

        let mut app = sample_app();
        app.screen = Screen::Tasks;
        app.api_level = 3;
        app.company_data.loaded = true;
        app.company_data.projects_known = true;
        let task_id = TaskId::from("t-login");
        let description =
            "The login redirect loops when the session cookie has expired. Fix it and add a test.";
        app.company_data.tasks.push(Task {
            id: task_id.clone(),
            number: 7,
            title: "Fix the login redirect".into(),
            description: description.into(),
            status: TaskStatus::InProgress,
            kind: TaskKind::Work,
            priority: TaskPriority::High,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 2_000,
            invoked_skill_path: None,
            invocation: None,
        });
        app.company_data.approvals[0].task_id = Some(task_id.clone());
        app.company_data.task_costs = Some(vec![TaskCostRow {
            task_id: task_id.clone(),
            cost_e7: Some(3_800_000),
            unpriced: false,
        }]);

        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("tasks-{w}x{h}.txt"), &text);
            assert!(text.contains("waits on you"), "{w}x{h}:\n{text}");
            assert!(text.contains("Waiting on you"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("#7 Fix the login redirect"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("$0.38"), "{w}x{h}:\n{text}");
            assert!(text.contains("f Filter"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.browse.open_id = Some(task_id.to_string());
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("task-{w}x{h}.txt"), &text);
            assert!(text.contains("Tasks / 7"), "{w}x{h}:\n{text}");
            assert!(text.contains("What happened"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("You wrote: The login redirect loops"),
                "{w}x{h}:\n{text}"
            );
            assert!(
                text.contains("Asked you to approve: Run database migration."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Sending this wakes Ada."), "{w}x{h}:\n{text}");
            assert!(text.contains("asks:"), "{w}x{h}:\n{text}");
            assert!(text.contains("a Approve"), "{w}x{h}:\n{text}");
            assert!(text.contains("w Comment"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.browse.comment_armed = true;
        app.browse.comment_draft = "Look at the cookie expiry.".into();
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("task-comment-{w}x{h}.txt"), &text);
            assert!(
                text.contains("> Look at the cookie expiry."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Sending this wakes Ada."), "{w}x{h}:\n{text}");
            assert!(text.contains("Enter Send"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.browse.comment_armed = false;
        app.browse.comment_draft.clear();
        app.browse.overlay = Some(Overlay::Details(DetailsDraft {
            task_id: task_id.clone(),
            title: "Fix the login redirect".into(),
            description: description.into(),
            status: TaskStatus::InProgress,
            priority: TaskPriority::High,
            assignee_id: Some(AgentId::from("a1")),
            team_id: None,
            project_id: None,
            parent_id: None,
            blocked_by: vec![],
            blocker_at: 0,
            model_override: None,
            effort_override: None,
            focus: DetailsFocus::Save,
            submitting: false,
            held: false,
            error: None,
        }));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("task-details-{w}x{h}.txt"), &text);
            assert!(text.contains("Details"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Changes wait until Save."),
                "{w}x{h}:\n{text}"
            );
            assert!(
                text.contains("The login redirect loops"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Fix it and add a test."), "{w}x{h}:\n{text}");
            assert!(text.contains("[Save]"), "{w}x{h}:\n{text}");
            assert!(text.contains("Cancel"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }
    }

    #[test]
    fn renders_runs_and_approvals_at_80x24_and_120x40() {
        use zerohead_core::connectors::ExternalAction;
        use zerohead_core::{Actor, ConnectorId, Task, TaskId, TaskKind, TaskPriority, TaskStatus};

        use crate::actions::ApproveDialog;
        use crate::follow::CancelConfirm;

        let mut app = sample_app();
        app.company_data.loaded = true;
        let task_id = TaskId::from("t-login");
        app.company_data.tasks.push(Task {
            id: task_id.clone(),
            number: 7,
            title: "Fix the login redirect".into(),
            description: String::new(),
            status: TaskStatus::InProgress,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        });
        let mut failed = app.company_data.runs[0].clone();
        failed.id = RunId::from("r-fail");
        failed.status = RunStatus::Failed;
        failed.task_id = Some(task_id);
        failed.started_at = Some(20_000);
        failed.finished_at = Some(30_000);
        failed.error = None;
        failed.created_at = 20_000;
        app.company_data.runs.push(failed);
        app.company_data.approvals[0].external = Some(ExternalAction {
            connector_id: ConnectorId::from("conn-1"),
            connector_name: "GitHub".into(),
            tool: "create_issue".into(),
            exposed_name: "create_issue".into(),
            arguments_summary: "title: Fix the login redirect".into(),
            arguments_digest: "digest".into(),
            used_at: None,
            expires_at: None,
        });

        app.screen = Screen::Runs;
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("runs-{w}x{h}.txt"), &text);
            assert!(text.contains("Runs"), "{w}x{h}:\n{text}");
            assert!(text.contains("2 recent runs"), "{w}x{h}:\n{text}");
            assert!(text.contains("Running"), "{w}x{h}:\n{text}");
            assert!(text.contains("Failed"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("#7 Fix the login redirect"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("General wakeup"), "{w}x{h}:\n{text}");
            assert!(text.contains("f Status"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.follow.open_run = Some("r-fail".into());
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("run-{w}x{h}.txt"), &text);
            assert!(text.contains("Ada"), "{w}x{h}:\n{text}");
            assert!(text.contains("started working."), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Failed. It will not be retried automatically."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("g Raw log"), "{w}x{h}:\n{text}");
            assert!(!text.contains("x Cancel run"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.follow.open_run = Some("r2".into());
        app.follow.cancel = Some(CancelConfirm {
            run_id: RunId::from("r2"),
            focus_confirm: false,
            submitting: false,
            held: false,
            error: None,
        });
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("run-cancel-{w}x{h}.txt"), &text);
            assert!(text.contains("Cancel this run?"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("This stops the run. It will not start again on its own."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("[Go back]"), "{w}x{h}:\n{text}");
            assert!(text.contains("Cancel run"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.follow.cancel = None;
        app.follow.open_run = None;
        app.screen = Screen::Approvals;
        app.company_data.decided = Some(vec![]);
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("approvals-{w}x{h}.txt"), &text);
            assert!(text.contains("Waiting for you"), "{w}x{h}:\n{text}");
            assert!(text.contains("Run database migration"), "{w}x{h}:\n{text}");
            assert!(text.contains("Nothing decided yet."), "{w}x{h}:\n{text}");
            assert!(text.contains("are kept here."), "{w}x{h}:\n{text}");
            assert!(text.contains("a Approve"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }

        app.follow.open_approval = Some("ap1".into());
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("approval-{w}x{h}.txt"), &text);
            assert!(text.contains("Run database migration"), "{w}x{h}:\n{text}");
            assert!(text.contains("Waiting for you"), "{w}x{h}:\n{text}");
            assert!(text.contains("create_issue"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("title: Fix the login redirect"),
                "{w}x{h}:\n{text}"
            );
            assert!(
                text.contains("Approving lets this one call run, once"),
                "{w}x{h}:\n{text}"
            );
            assert_water_is_not_text(&app, w, h);
        }

        let approval = app.company_data.approvals[0].clone();
        let company_id = app.active_company_id.clone().unwrap();
        app.dialog = Some(crate::actions::Dialog::Approve(Box::new(
            ApproveDialog::new(company_id, approval, "Ada".into(), None),
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("approval-dialog-{w}x{h}.txt"), &text);
            assert!(text.contains("Run database migration"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Approving lets this one call run, once"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Confirm"), "{w}x{h}:\n{text}");
            assert_water_is_not_text(&app, w, h);
        }
    }

    #[test]
    fn task_detail_deduplicates_approvals_and_orders_no_runs_note_after_steps() {
        use zerohead_core::{Actor, Task, TaskId, TaskKind, TaskPriority, TaskStatus};

        let mut app = sample_app();
        app.company_data.loaded = true;
        let task_id = TaskId::from("t-1");
        app.company_data.tasks.push(Task {
            id: task_id.clone(),
            number: 1,
            title: "Fix redirect".into(),
            description: "Session cookie expired.".into(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        });
        app.company_data.runs.clear();
        app.company_data.approvals[0].task_id = Some(task_id);
        // Unfiltered approvals.list also contains the pending approval!
        let mut decided_ap = app.company_data.approvals[0].clone();
        decided_ap.id = zerohead_core::ApprovalId::from("ap2");
        decided_ap.title = "Earlier migration".into();
        decided_ap.status = ApprovalStatus::Approved;
        decided_ap.decided_by = Some("user".into());
        decided_ap.decided_at = Some(2_000);
        app.company_data.decided = Some(vec![app.company_data.approvals[0].clone(), decided_ap]);

        app.screen = Screen::Tasks;
        app.browse.open_id = Some("t-1".into());
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        let pending_count = text
            .matches("Asked you to approve: Run database migration.")
            .count();
        assert_eq!(pending_count, 1, "pending approval duplicated:\n{text}");
        assert!(
            text.contains("You approved it."),
            "decided approval missing:\n{text}"
        );
        let wrote_at = text.find("You wrote:").expect("You wrote missing");
        let no_run_at = text
            .find("No run has worked on this task yet.")
            .expect("no-runs note missing");
        assert!(
            no_run_at > wrote_at,
            "No run note should follow You wrote:\n{text}"
        );
    }

    #[test]
    fn tasks_list_empty_extra_filter_does_not_say_write_one_below() {
        use zerohead_core::{Actor, Task, TaskId, TaskKind, TaskPriority, TaskStatus};

        let mut app = sample_app();
        app.company_data.loaded = true;
        app.company_data.tasks.push(Task {
            id: TaskId::from("t-1"),
            number: 1,
            title: "Assigned task".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        });
        app.screen = Screen::Tasks;
        app.browse.extra.agent = crate::tasks_model::UNASSIGNED.into();
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("Nobody yet"), "{text}");
        assert!(text.contains("No task matches these filters."), "{text}");
        assert!(
            !text.contains("Write one below"),
            "must never reference a non-existent bottom box:\n{text}"
        );
    }

    #[test]
    fn wrapped_live_run_log_reaches_true_bottom_and_respects_scroll_up_and_g() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use zerohead_core::{RunEvent, RunLogEntry};

        let mut app = sample_app();
        app.company_data.loaded = true;
        app.screen = Screen::Runs;
        app.follow.open_run = Some("r2".into());
        app.tail_follow = true;
        // Create 18 long wrapped lines so logical count < viewport (22), yet wrapped visual lines
        // exceed the viewport at 80x24.
        let mut entries = Vec::new();
        for i in 1..=18u64 {
            entries.push(RunLogEntry {
                seq: i,
                at: 1_000 + i as i64 * 1_000,
                event: RunEvent::Text {
                    text: format!(
                        "Step {i:02} with plenty of words so this line wraps across multiple visual rows in eighty columns"
                    ),
                },
            });
        }
        app.company_data.run_logs.insert(RunId::from("r2"), entries);

        let bottom = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            bottom.contains("Step 18"),
            "tail_follow must reach the true wrapped bottom:\n{bottom}"
        );
        assert!(
            app.scroll_rows.get() > 0,
            "wrapped lines must produce non-zero max scroll"
        );

        // Scroll up pauses tail_follow; a new live event does not jump back to the bottom.
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(!app.tail_follow);
        app.apply_event(&zerohead_core::EventFrame {
            company_id: app.active_company_id.clone().unwrap(),
            seq: 99,
            event: zerohead_core::Event::RunEvent {
                run_id: RunId::from("r2"),
                entry: RunLogEntry {
                    seq: 19,
                    at: 20_000,
                    event: RunEvent::Text {
                        text: "Step 19 brand new live line".into(),
                    },
                },
            },
        });
        let paused = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            !paused.contains("Step 19"),
            "scrolled-up view should stay put on new live event:\n{paused}"
        );

        // Pressing G jumps to the end and resumes tail follow.
        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        assert!(app.tail_follow);
        let resumed = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(
            resumed.contains("Step 19"),
            "G must jump back to the bottom:\n{resumed}"
        );
    }

    #[test]
    fn details_with_long_description_pins_buttons_and_keeps_focused_tail_visible_on_raised_bg() {
        use zerohead_core::{Actor, Task, TaskId, TaskKind, TaskPriority, TaskStatus};

        use crate::browse::{DetailsDraft, DetailsFocus, Overlay};

        let mut app = sample_app();
        app.company_data.loaded = true;
        let task_id = TaskId::from("t-long");
        let long_desc = (1..=16)
            .map(|i| format!("Paragraph line {i:02} describing a detailed reproduction step."))
            .collect::<Vec<_>>()
            .join("\n");
        app.company_data.tasks.push(Task {
            id: task_id.clone(),
            number: 9,
            title: "Long details".into(),
            description: long_desc.clone(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: None,
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        });
        app.screen = Screen::Tasks;
        app.browse.open_id = Some("t-long".into());
        app.browse.overlay = Some(Overlay::Details(DetailsDraft {
            task_id,
            title: "Long details".into(),
            description: long_desc,
            status: TaskStatus::Todo,
            priority: TaskPriority::Medium,
            assignee_id: None,
            team_id: None,
            project_id: None,
            parent_id: None,
            blocked_by: vec![],
            blocker_at: 0,
            model_override: None,
            effort_override: None,
            focus: DetailsFocus::Description,
            submitting: false,
            held: false,
            error: None,
        }));

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &app, 190_000, ColorMode::TrueColor))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert!(text.contains("Save"), "Save clipped:\n{text}");
        assert!(text.contains("Cancel"), "Cancel clipped:\n{text}");
        assert!(
            text.contains("Paragraph line 16"),
            "focused description tail scrolled out of view:\n{text}"
        );
        // Keybar hides Refresh and Quit while Details is open.
        assert!(!text.contains("r Refresh"), "{text}");
        assert!(!text.contains("q Quit"), "{text}");
        // Interior cell of the centered Details popup uses palette.raised_bg.
        let palette = crate::theme::Palette::for_state(
            ColorMode::TrueColor,
            Some(app.agents_state().unwrap().state),
        );
        let cell = buffer.cell((40, 12)).unwrap();
        assert_eq!(
            cell.bg, palette.raised_bg,
            "Details interior should use raised_bg"
        );
    }

    #[test]
    fn approvals_list_clamps_stale_selection_index_and_decided_detail_names_actor_once() {
        let mut app = sample_app();
        app.company_data.loaded = true;
        let mut bo = app.company_data.agents[0].clone();
        bo.id = AgentId::from("a2");
        bo.name = "Bo".into();
        app.company_data.agents.push(bo);

        app.screen = Screen::Approvals;
        app.company_data.decided = Some(vec![]);
        app.follow.approval_index = 5;

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render(frame, &app, 190_000, ColorMode::TrueColor))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let has_reversed_row = (0..24u16).any(|y| {
            let line: String = (24..80u16)
                .map(|x| buffer.cell((x, y)).unwrap().symbol())
                .collect();
            line.contains("Run database migration")
                && (24..80u16).any(|x| {
                    buffer
                        .cell((x, y))
                        .unwrap()
                        .modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                })
        });
        assert!(
            has_reversed_row,
            "stale approval_index must clamp to highlight row 0"
        );

        // Decided approval detail: actor named from agents list once, keybar is Esc Back.
        let mut decided = app.company_data.approvals[0].clone();
        decided.id = zerohead_core::ApprovalId::from("ap-done");
        decided.status = ApprovalStatus::Approved;
        decided.decided_by = Some("agent:a2".into());
        decided.reason = Some("Looks safe.".into());
        app.company_data.decided = Some(vec![decided]);
        app.follow.open_approval = Some("ap-done".into());

        let text = render_text(&app, 80, 24, ColorMode::TrueColor);
        assert_eq!(
            text.matches("Approved by Bo").count(),
            1,
            "decided status should appear once with resolved agent name:\n{text}"
        );
        assert!(!text.contains("a Approve"), "{text}");
        assert!(!text.contains("d Reject"), "{text}");
        assert!(text.contains("Esc Back"), "{text}");
    }

    #[test]
    fn renders_the_archive_and_its_questions_at_80x24_and_120x40() {
        use crate::confirm::Confirm;
        use crate::team::{ARCHIVE_API_LEVEL, Lifecycle, LifecycleAsk, TeamOverlay};

        let mut app = sample_app();
        app.api_level = ARCHIVE_API_LEVEL;
        let mut dee = app.company_data.agents[0].clone();
        dee.id = AgentId::from("dee");
        dee.name = "Dee".into();
        dee.title = "Writer".into();
        dee.status = AgentStatus::Paused;
        // 1 Dec 2026 at noon UTC: deleted for good on 31 Dec.
        dee.archived_at = Some(1_796_126_400_000);
        app.company_data.archived_agents = vec![dee.clone()];
        app.screen = Screen::Team;

        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("team-archived-{w}x{h}.txt"), &text);
            assert!(text.contains("Archived (1)"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Deleted for good on 31 Dec"),
                "{w}x{h}:\n{text}"
            );
        }

        // An archived agent's page offers Restore and Delete now, never Run now.
        app.team.open_agent = Some("dee".into());
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-archived-{w}x{h}.txt"), &text);
            assert!(text.contains("Team / Dee (archived)"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("Archived. Deleted for good on 31 Dec."),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("u Restore  d Delete now"), "{w}x{h}:\n{text}");
            assert!(!text.contains("R Run now"), "{w}x{h}:\n{text}");
        }

        // The archive question, on a live agent.
        app.team.open_agent = Some("a1".into());
        let (title, body) = {
            let view = crate::team::TeamView {
                company_id: &CompanyId::from("c1"),
                api_level: ARCHIVE_API_LEVEL,
                agents: &app.company_data.agents,
                projects: &[],
                harnesses: None,
                archived: &app.company_data.archived_agents,
                teams: &app.company_data.teams,
                tasks: &app.company_data.tasks,
                zone: None,
                model_catalogs: None,
                full_subagent_control_company: None,
                is_remote: false,
            };
            crate::team::archive_question(&app.company_data.agents[0], &view, 1_796_126_400_000)
        };
        app.team.overlay = Some(TeamOverlay::Lifecycle(Confirm::new(
            LifecycleAsk {
                action: Lifecycle::Archive,
                agent_id: AgentId::from("a1"),
                agent_name: "Ada".into(),
            },
            title,
            body,
            "Archive",
            "Archiving…",
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-archive-question-{w}x{h}.txt"), &text);
            assert!(text.contains("Archive Ada?"), "{w}x{h}:\n{text}");
            assert!(text.contains("Go back"), "{w}x{h}:\n{text}");
        }

        // The restore question, on the archived agent.
        app.team.open_agent = Some("dee".into());
        app.team.overlay = Some(TeamOverlay::Lifecycle(Confirm::new(
            LifecycleAsk {
                action: Lifecycle::Restore,
                agent_id: dee.id.clone(),
                agent_name: dee.name.clone(),
            },
            "Restore Dee?",
            "Dee comes back paused. Nothing runs until you resume it.",
            "Restore",
            "Restoring…",
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-restore-question-{w}x{h}.txt"), &text);
            assert!(text.contains("Restore Dee?"), "{w}x{h}:\n{text}");
            assert!(text.contains("comes back paused"), "{w}x{h}:\n{text}");
        }

        let (title, body) = crate::team::delete_question(&dee);
        app.team.overlay = Some(TeamOverlay::Lifecycle(Confirm::new(
            LifecycleAsk {
                action: Lifecycle::Delete,
                agent_id: dee.id.clone(),
                agent_name: dee.name.clone(),
            },
            title,
            body,
            "Delete for good",
            "Deleting…",
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-delete-question-{w}x{h}.txt"), &text);
            assert!(text.contains("Delete Dee for good?"), "{w}x{h}:\n{text}");
            assert!(text.contains("Go back"), "{w}x{h}:\n{text}");
            assert!(text.contains("Delete for good"), "{w}x{h}:\n{text}");
        }

        // A live agent's page names Archive at level 9.
        app.team.overlay = None;
        app.team.open_agent = Some("a1".into());
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("a Archive"), "{text}");
    }

    #[test]
    fn renders_team_agent_detail_forms_and_projects_at_80x24_and_120x40() {
        use crate::team::{
            AgentFormDialog, AgentOnboardDialog, AgentRunNowConfirm, ProjectFormDialog, SecretRow,
            TeamOverlay,
        };
        use zerohead_core::governance::{Budget, BudgetScope, CostSummaryRow};
        use zerohead_core::harness::{HarnessInfo, HarnessInstall, HarnessState};
        use zerohead_core::{
            Actor, AdapterKind, Agent, AgentId, AgentStatus, AgentTrust, BudgetId, CompanyId,
            Project, ProjectId,
        };

        let mut app = sample_app();
        app.api_level = 6;
        // Make-up secret value built at run time so no literal looks like a real credential.
        let fake_secret = ["val", "ue", "99", "88", "77"].concat();
        app.company_data.agents[0].adapter_config = serde_json::json!({
            "model": "sonnet",
            "permission_mode": "acceptEdits",
            "env": {
                "SERVICE_KEY": { "set": true },
                "EXTRA_KEY": fake_secret.clone()
            }
        });
        app.company_data.agents[0].instructions =
            "Check memory before editing.\nRun unit tests before finishing.".into();
        app.company_data.agents[0].instructions_author = Some(Actor::Agent(AgentId::from("a1")));
        // 2026-12-02 10:00:00 UTC
        app.company_data.agents[0].instructions_updated_at = Some(1_796_205_600_000);

        let grace = Agent {
            project_ids: Vec::new(),

            default_project_id: None,
            id: AgentId::from("a2"),
            name: "Grace".into(),
            title: "Docs Engineer".into(),
            reports_to: Some(AgentId::from("a1")),
            adapter: AdapterKind::Codex,
            adapter_config: serde_json::json!({ "model": "gpt-5" }),
            status: AgentStatus::Active,
            trust: AgentTrust::Low,
            heartbeat_interval_s: Some(900),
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
            created_at: 2,
            updated_at: 2,
        };
        app.company_data.agents.push(grace);
        app.harnesses = Some(vec![
            HarnessInfo {
                harness: AdapterKind::ClaudeCode,
                label: "Claude Code".into(),
                program: "claude".into(),
                state: HarnessState::Connected,
                path: Some("/usr/local/bin/claude".into()),
                version: Some("1.2.3".into()),
                connected_at: Some(1),
                settings_file: None,
                check: None,
                missing: false,
                install: HarnessInstall {
                    supported: true,
                    command: String::new(),
                    vendor_url: String::new(),
                    run: None,
                },
            },
            HarnessInfo {
                harness: AdapterKind::Codex,
                label: "Codex".into(),
                program: "codex".into(),
                state: HarnessState::NotConnected,
                path: None,
                version: None,
                connected_at: None,
                settings_file: None,
                check: None,
                missing: false,
                install: HarnessInstall {
                    supported: true,
                    command: String::new(),
                    vendor_url: String::new(),
                    run: None,
                },
            },
        ]);
        app.company_data.budgets.budgets.push(Budget {
            id: BudgetId::from("b-ada"),
            scope: BudgetScope::Agent,
            agent_id: Some(AgentId::from("a1")),
            team_id: None,
            limit_e7: 250_000_000,
            warn_percent: 80,
            hard_stop: true,
            reservation_e7: 5_000_000,
            created_at: 1,
            updated_at: 1,
        });
        app.company_data.costs = Some(vec![CostSummaryRow {
            agent_id: Some(AgentId::from("a1")),
            day: None,
            cost_e7: 42_500_000,
            estimated_cost_e7: 0,
            unpriced_input_tokens: 0,
            unpriced_output_tokens: 0,
        }]);
        app.company_data.projects = vec![Project {
            id: ProjectId::from("p1"),
            name: "Web app".into(),
            path: "/workspace/web-app".into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 100_000,
            updated_at: 180_000,
        }];
        app.company_data.projects_known = true;

        // 1. Team list (org tree with state lines + unconnected tool notice)
        app.screen = Screen::Team;
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("team-{w}x{h}.txt"), &text);
            assert!(text.contains("Team"), "{w}x{h}:\n{text}");
            assert!(
                text.contains("2 agents in the org tree"),
                "{w}x{h}:\n{text}"
            );
            assert!(text.contains("Ada"), "{w}x{h}:\n{text}");
            assert!(text.contains("Grace"), "{w}x{h}:\n{text}");
            assert!(text.contains("Connect Codex first."), "{w}x{h}:\n{text}");
        }

        // 2. Agent detail (instructions with author + date, budget, [set] secrets, NO leaked value)
        app.team.open_agent = Some("a1".into());
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-detail-{w}x{h}.txt"), &text);
            assert!(text.contains("Team / Ada"), "{w}x{h}:\n{text}");
            assert!(text.contains("SERVICE_KEY"), "{w}x{h}:\n{text}");
            assert!(text.contains("[set]"), "{w}x{h}:\n{text}");
            assert!(
                !text.contains(&fake_secret),
                "secret must never be echoed on agent detail:\n{text}"
            );
            if h >= 40 {
                assert!(
                    text.contains("Written by Ada on 2 December 2026"),
                    "{w}x{h}:\n{text}"
                );
                assert!(text.contains("Monthly limit $25.00"), "{w}x{h}:\n{text}");
            }
        }

        // An agent that works on its own says so on its page (plan/14).
        assert!(!render_text(&app, 120, 40, ColorMode::TrueColor).contains("Works on its own"));
        if let Some(ada) = app
            .company_data
            .agents
            .iter_mut()
            .find(|a| a.id.as_str() == "a1")
        {
            ada.independent = true;
        }
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("Works on its own"), "{text}");
        if let Some(ada) = app
            .company_data
            .agents
            .iter_mut()
            .find(|a| a.id.as_str() == "a1")
        {
            ada.independent = false;
        }

        // 3. New agent onboarding dialog (API level 6)
        app.team.open_agent = None;
        let mut onboard = AgentOnboardDialog::new(
            CompanyId::from("c1"),
            &app.company_data.agents,
            app.harnesses.as_deref(),
        );
        onboard.name = "Lin".into();
        onboard.role = "Keeps docs up to date".into();
        app.team.overlay = Some(TeamOverlay::Onboard(Box::new(onboard)));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-onboard-{w}x{h}.txt"), &text);
            assert!(text.contains("What should it do?"), "{w}x{h}:\n{text}");
            assert!(text.contains("More settings"), "{w}x{h}:\n{text}");
        }

        // 4. Full AgentForm (edit mode) with saved secret & newly typed secret masked
        let mut form = AgentFormDialog::new_edit(
            CompanyId::from("c1"),
            &app.company_data.agents[0],
            &app.company_data.agents,
        );
        let typed_secret = ["typed", "sec", "ret", "4242"].concat();
        form.secret_rows.push(SecretRow {
            name: "NEW_TOKEN".into(),
            saved: false,
            replacing: false,
            value: typed_secret.clone(),
        });
        app.team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-form-{w}x{h}.txt"), &text);
            assert!(text.contains("Edit Ada"), "{w}x{h}:\n{text}");
            assert!(
                !text.contains(&fake_secret),
                "saved secret must never appear in form:\n{text}"
            );
            assert!(
                !text.contains(&typed_secret),
                "typed secret must be masked in form:\n{text}"
            );
        }

        // 5. Run now confirmation
        app.team.overlay = Some(TeamOverlay::RunNow(AgentRunNowConfirm {
            agent_id: AgentId::from("a1"),
            agent_name: "Ada".into(),
            focus_confirm: false,
            submitting: false,
            held: false,
            error: None,
        }));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-run-now-{w}x{h}.txt"), &text);
            assert!(text.contains("Run Ada now?"), "{w}x{h}:\n{text}");
        }

        // 6. Projects list & create/edit form
        app.team.overlay = None;
        app.screen = Screen::Projects;
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("projects-{w}x{h}.txt"), &text);
            assert!(text.contains("Projects"), "{w}x{h}:\n{text}");
            assert!(text.contains("Web app"), "{w}x{h}:\n{text}");
            assert!(text.contains("/workspace/web-app"), "{w}x{h}:\n{text}");
        }

        app.team.overlay = Some(TeamOverlay::ProjectForm(ProjectFormDialog::new_edit(
            CompanyId::from("c1"),
            &app.company_data.projects[0],
        )));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("project-form-{w}x{h}.txt"), &text);
            assert!(text.contains("Edit Web app"), "{w}x{h}:\n{text}");
            assert!(text.contains("Save project"), "{w}x{h}:\n{text}");
        }
    }

    #[test]
    fn renders_onboarding_steps_confirmations_and_a_long_manager_list_at_80x24_and_120x40() {
        use crate::team::{
            AdapterChangeConfirm, AgentFormDialog, AgentOnboardDialog, OnboardFocus, PauseConfirm,
            TeamOverlay,
        };
        use zerohead_core::harness::{HarnessInfo, HarnessInstall, HarnessState};
        use zerohead_core::{AdapterKind, Agent, AgentId, AgentStatus, CompanyId};

        let mut app = sample_app();
        app.api_level = 6;
        app.screen = Screen::Team;
        let template = app.company_data.agents[0].clone();
        // Twelve agents: more than the manager list's room at 80x24.
        for i in 0..12 {
            let mut agent: Agent = template.clone();
            agent.id = AgentId::from(format!("m{i}").as_str());
            agent.name = format!("Agent{i:02}");
            agent.title = "Engineer".into();
            app.company_data.agents.push(agent);
        }
        app.harnesses = Some(vec![HarnessInfo {
            harness: AdapterKind::ClaudeCode,
            label: "Claude Code".into(),
            program: "claude".into(),
            state: HarnessState::Connected,
            path: Some("/usr/local/bin/claude".into()),
            version: Some("1.2.3".into()),
            connected_at: Some(1),
            settings_file: None,
            check: None,
            missing: false,
            install: HarnessInstall {
                supported: true,
                command: String::new(),
                vendor_url: String::new(),
                run: None,
            },
        }]);

        // The last step lists every agent: the wake sentence and both buttons stay in view,
        // and the chosen option is scrolled into view.
        let mut onboard = AgentOnboardDialog::new(
            CompanyId::from("c1"),
            &app.company_data.agents,
            app.harnesses.as_deref(),
        );
        onboard.name = "Lin".into();
        onboard.role = "Keeps docs up to date".into();
        onboard.step_index = onboard.steps.len() - 1;
        onboard.focus = OnboardFocus::Choice;
        for chosen in [0, 6, onboard.manager_options.len() - 1] {
            onboard.manager_index = chosen;
            let label = onboard.manager_options[chosen].1.clone();
            let name = label.split(' ').next().unwrap().to_owned();
            app.team.overlay = Some(TeamOverlay::Onboard(Box::new(onboard.clone())));
            for (w, h) in [(80, 24), (120, 40)] {
                let text = render_text(&app, w, h, ColorMode::TrueColor);
                if chosen == 6 {
                    maybe_write_snapshot(&format!("agent-onboard-manager-{w}x{h}.txt"), &text);
                }
                assert!(text.contains("Creating wakes it once."), "{w}x{h}:\n{text}");
                assert!(text.contains("Create agent"), "{w}x{h}:\n{text}");
                assert!(text.contains("Back"), "{w}x{h}:\n{text}");
                assert!(
                    text.contains(&format!("◉ {name}")),
                    "the chosen option {name} is scrolled into view at {w}x{h}:\n{text}"
                );
            }
        }

        // Long one-sentence roles wrap to two rows each: the chosen option is still in view.
        let mut wordy = onboard.clone();
        wordy.manager_options = (0..12)
            .map(|i| {
                (
                    Some(AgentId::from(format!("w{i}").as_str())),
                    format!(
                        "Wordy{i:02} — Reads every incoming report, answers the routine ones and escalates the rest"
                    ),
                )
            })
            .collect();
        wordy.manager_index = 11;
        app.team.overlay = Some(TeamOverlay::Onboard(Box::new(wordy)));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-onboard-manager-wordy-{w}x{h}.txt"), &text);
            assert!(text.contains("◉ Wordy11"), "{w}x{h}:\n{text}");
            assert!(text.contains("Creating wakes it once."), "{w}x{h}:\n{text}");
            assert!(text.contains("Create agent"), "{w}x{h}:\n{text}");
        }

        // "Meet <name>" after the create.
        let mut met = onboard.clone();
        let mut lin = template.clone();
        lin.id = AgentId::from("lin");
        lin.name = "Lin".into();
        met.created = Some(lin);
        met.focus = OnboardFocus::MeetOpen;
        app.team.overlay = Some(TeamOverlay::Onboard(Box::new(met)));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-onboard-meet-{w}x{h}.txt"), &text);
            assert!(text.contains("Meet Lin"), "{w}x{h}:\n{text}");
            assert!(text.contains("Open Lin"), "{w}x{h}:\n{text}");
        }

        // Pause and Resume confirmations start on Go back.
        for (status, verb) in [
            (AgentStatus::Paused, "Pause"),
            (AgentStatus::Active, "Resume"),
        ] {
            app.team.overlay = Some(TeamOverlay::Pause(PauseConfirm {
                agent_id: AgentId::from("a1"),
                agent_name: "Ada".into(),
                next_status: status,
                focus_confirm: false,
                submitting: false,
                held: false,
                error: None,
            }));
            for (w, h) in [(80, 24), (120, 40)] {
                let text = render_text(&app, w, h, ColorMode::TrueColor);
                maybe_write_snapshot(&format!("agent-{}-{w}x{h}.txt", verb.to_lowercase()), &text);
                assert!(text.contains(&format!("{verb} Ada?")), "{w}x{h}:\n{text}");
                assert!(text.contains("Go back"), "{w}x{h}:\n{text}");
            }
        }

        // "Change the adapter?" inside the edit form.
        let mut form = AgentFormDialog::new_edit(
            CompanyId::from("c1"),
            &app.company_data.agents[0],
            &app.company_data.agents,
        );
        form.confirm_adapter = Some(AdapterChangeConfirm {
            next_kind: AdapterKind::Codex,
            focus_confirm: false,
        });
        app.team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        for (w, h) in [(80, 24), (120, 40)] {
            let text = render_text(&app, w, h, ColorMode::TrueColor);
            maybe_write_snapshot(&format!("agent-form-adapter-change-{w}x{h}.txt"), &text);
            assert!(text.contains("Change the adapter?"), "{w}x{h}:\n{text}");
            assert!(text.contains("Keep current"), "{w}x{h}:\n{text}");
        }
    }

    #[test]
    fn memory_changes_and_a_proposal_name_a_teams_folder_by_its_team() {
        use crate::memory::MemoryTab;
        use zerohead_core::{
            MemoryAuthor, MemoryChange, MemoryChangedPath, MemoryPathAction, MemoryProposal,
        };
        let mut app = sample_app();
        app.api_level = crate::teams::TEAM_MEMORY_API_LEVEL;
        app.company_data.teams = vec![zerohead_core::Team {
            id: zerohead_core::TeamId::from("team-7f3a"),
            name: "Design".into(),
            parent_agent_id: None,
            parent_team_id: None,
            created_at: 1,
            updated_at: 1,
        }];
        app.memory.changes = vec![MemoryChange {
            id: "1111111122223333".into(),
            author_name: "Ada".into(),
            author_id: "agent:a1".into(),
            message: "Brand notes".into(),
            changed_at: 170_000,
            paths: vec![MemoryChangedPath {
                path: "teams/team-7f3a/brand.md".into(),
                action: MemoryPathAction::Added,
            }],
            changed: true,
        }];
        app.memory.changes_loaded = true;
        app.memory
            .diffs_cache
            .insert("1111111122223333".into(), String::new());
        app.company_data.proposals = vec![MemoryProposal {
            id: "pr1".into(),
            path: "teams/team-7f3a/logo.md".into(),
            content: "# Logo".into(),
            author: MemoryAuthor {
                id: "agent:a1".into(),
                name: "Ada".into(),
            },
            message: "Logo rules".into(),
            created_at: 175_000,
        }];
        app.screen = Screen::Memory;
        app.memory.tab = MemoryTab::Changes;
        app.memory.open_change = Some("1111111122223333".into());
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("teams/Design/brand.md"), "{text}");
        assert!(!text.contains("team-7f3a"), "{text}");
        app.memory.open_change = None;
        app.memory.tab = MemoryTab::Proposals;
        app.memory.open_proposal = Some("pr1".into());
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("teams/Design/logo.md"), "{text}");
        assert!(!text.contains("team-7f3a"), "{text}");
    }

    #[test]
    fn renders_memory_screens_at_80x24_and_120x40() {
        use crate::memory::{
            DeletePageConfirm, EditorConflict, MemoryEditor, MemoryOverlay, MemoryTab,
            ProposalConfirmFocus, ProposalDecisionConfirm, UndoChangeConfirm,
        };
        use zerohead_core::{
            MemoryAuthor, MemoryChange, MemoryChangedPath, MemoryPage, MemoryPageInfo,
            MemoryPathAction, MemoryProposal, MemorySearchHit, MemorySnippetPart,
        };

        let mut app = sample_app();
        let author = |id: &str, name: &str| MemoryAuthor {
            id: id.into(),
            name: name.into(),
        };
        let info = |path: &str, title: &str, who: MemoryAuthor, at: i64| MemoryPageInfo {
            path: path.into(),
            title: title.into(),
            changed_at: Some(at),
            changed_by: Some(who),
        };
        app.company_data.memory_pages = vec![
            info(
                "decisions/stack.md",
                "Stack choices",
                author("user", "You"),
                100_000,
            ),
            info(
                "decisions/billing.md",
                "Billing provider",
                author("agent:a1", "Ada"),
                150_000,
            ),
            info(
                "skills/release.md",
                "How to cut a release",
                author("agent:a1", "Ada"),
                120_000,
            ),
            info(
                "knowledge/architecture.md",
                "Architecture of the server and the web app, with a very long title that has to be cut",
                author("user", "You"),
                90_000,
            ),
            info(
                "handoffs/task-12.md",
                "Handoff for task 12",
                author("system", "zerohead"),
                180_000,
            ),
        ];
        let hostile = format!(
            "# Stack choices\n\nWe use **Rust** and `axum`.\n\n- one\n  - nested\n1. first\n> quoted\n\nSee [the docs](https://example.com/docs){}\n\n```\nlet x = 1;\n```\n",
            "\u{1b}]0;owned\u{7}\u{1b}[31m"
        );
        app.memory.pages_cache.insert(
            "decisions/stack.md".into(),
            MemoryPage {
                path: "decisions/stack.md".into(),
                title: "Stack choices".into(),
                content: hostile,
                revision: "rev1".into(),
                changed_at: Some(100_000),
                changed_by: Some(author("user", "You")),
            },
        );
        let change = |id: &str, msg: &str, path: &str, action: MemoryPathAction| MemoryChange {
            id: id.into(),
            author_name: "Ada".into(),
            author_id: "agent:a1".into(),
            message: msg.into(),
            changed_at: 170_000,
            paths: vec![MemoryChangedPath {
                path: path.into(),
                action,
            }],
            changed: true,
        };
        app.memory.changes = vec![
            change(
                "1111111122223333",
                "Update stack choices",
                "decisions/stack.md",
                MemoryPathAction::Modified,
            ),
            change(
                "aaaaaaaabbbbcccc",
                "Add the release skill",
                "skills/release.md",
                MemoryPathAction::Added,
            ),
            change(
                "9999999988887777",
                "Remove an old note",
                "knowledge/old.md",
                MemoryPathAction::Deleted,
            ),
        ];
        app.memory.changes_loaded = true;
        app.memory.changes_next_before = Some("9999999988887777".into());
        app.memory.diffs_cache.insert(
            "1111111122223333".into(),
            "diff --git a/decisions/stack.md b/decisions/stack.md\n--- a/decisions/stack.md\n+++ b/decisions/stack.md\n@@ -1,2 +1,2 @@\n # Stack choices\n-We use Go.\n+We use Rust.\n".into(),
        );
        app.company_data.proposals = vec![
            MemoryProposal {
                id: "pr1".into(),
                path: "knowledge/deploy.md".into(),
                content: "# Deploying\n\nRun the release script, then check the site.".into(),
                author: author("agent:a1", "Ada"),
                message: "Add deployment notes".into(),
                created_at: 175_000,
            },
            MemoryProposal {
                id: "pr2".into(),
                path: "decisions/stack.md".into(),
                content: "# Stack choices\n\nWe use Rust.".into(),
                author: author("agent:a1", "Ada"),
                message: "Record the language choice".into(),
                created_at: 160_000,
            },
        ];
        app.screen = Screen::Memory;

        let sizes = [(80u16, 24u16), (120, 40)];
        let shot = |app: &AppState, name: &str, must: &[&str]| {
            for (w, h) in sizes {
                let text = render_text(app, w, h, ColorMode::TrueColor);
                maybe_write_snapshot(&format!("memory-{name}-{w}x{h}.txt"), &text);
                assert!(
                    !text.contains('\u{1b}'),
                    "{name} {w}x{h}: escape reached the screen"
                );
                for needle in must {
                    assert!(
                        text.contains(needle),
                        "{name} {w}x{h}: missing {needle:?}\n{text}"
                    );
                }
            }
        };

        // Pages list: grouped, one selected, long title cut, handoffs noted, proposals waiting.
        shot(
            &app,
            "pages",
            &[
                "Memory",
                "5 pages in company memory",
                "decisions/ (2)",
                "Stack choices",
                "Written by an older zerohead",
                "2 waiting",
                "n New",
            ],
        );

        // Readable page: Markdown drawn, a hostile escape sequence drawn as harmless text.
        app.memory.open_path = Some("decisions/stack.md".into());
        shot(
            &app,
            "page",
            &[
                "Memory / decisions/stack.md",
                "Stack choices",
                "Rust",
                "the docs (https://example.com/docs)",
                "e Edit",
            ],
        );
        app.memory.page_stale = true;
        shot(&app, "page-stale", &["Press r to reload."]);
        app.memory.page_stale = false;

        // Editor: new page (with Will be saved as), edit, edit with a conflict.
        let mut ed = MemoryEditor::new_create(CompanyId::from("c1"));
        ed.file_name = "release-notes".into();
        ed.content = "# Release notes\n\nWhat changed.".into();
        ed.cursor = ed.content.chars().count();
        ed.focus = crate::memory::EditorFocus::Content;
        app.memory.overlay = Some(MemoryOverlay::Editor(Box::new(ed.clone())));
        shot(
            &app,
            "editor-new",
            &[
                "New memory page",
                "Will be saved as decisions/release-notes.md",
                "Create page",
                "Change note",
            ],
        );

        let page = app.memory.pages_cache["decisions/stack.md"].clone();
        let mut edit = MemoryEditor::new_edit(CompanyId::from("c1"), &page);
        edit.esc_armed = true;
        app.memory.overlay = Some(MemoryOverlay::Editor(Box::new(edit.clone())));
        shot(
            &app,
            "editor-edit",
            &[
                "Edit decisions/stack.md",
                "Save page",
                "Press Esc again to discard",
            ],
        );
        edit.esc_armed = false;
        edit.conflict = Some(EditorConflict {
            deleted: false,
            latest: Some(page.clone()),
            fetching: false,
            fetch_error: None,
        });
        edit.focus = crate::memory::EditorFocus::SaveAnyway;
        app.memory.overlay = Some(MemoryOverlay::Editor(Box::new(edit.clone())));
        shot(
            &app,
            "editor-conflict",
            &[
                "changed while you were editing",
                "Load new version",
                "Keep editing",
                "Save anyway",
            ],
        );
        edit.confirm_load = Some(false);
        edit.focus = crate::memory::EditorFocus::LoadNew;
        app.memory.overlay = Some(MemoryOverlay::Editor(Box::new(edit.clone())));
        shot(
            &app,
            "editor-load-confirm",
            &[
                "Load the new version?",
                "replace your unsaved edits",
                "Keep editing",
                "Load new version",
            ],
        );
        edit.confirm_load = None;
        edit.conflict = None;
        edit.preview = true;
        app.memory.overlay = Some(MemoryOverlay::Editor(Box::new(edit)));
        shot(
            &app,
            "editor-preview",
            &["Preview (Ctrl-P to write)", "Rust"],
        );

        // Delete confirmation.
        app.memory.overlay = Some(MemoryOverlay::Delete(DeletePageConfirm {
            path: "decisions/stack.md".into(),
            base_revision: Some("rev1".into()),
            focus_confirm: false,
            submitting: false,
            held: false,
            error: Some(
                "This page changed since you opened it. Reload the page before deleting.".into(),
            ),
        }));
        shot(
            &app,
            "delete",
            &[
                "Delete memory page?",
                "Go back",
                "Delete page",
                "before deleting.",
            ],
        );
        app.memory.overlay = None;
        app.memory.open_path = None;

        // Search: typing, results, none found.
        app.memory.tab = MemoryTab::Search;
        app.memory.search_focused = true;
        app.memory.search_input = "stack".into();
        shot(&app, "search-typing", &["Search: stack_", "Enter Search"]);
        app.memory.search_focused = false;
        app.memory.search_query = "stack".into();
        app.memory.search_hits = vec![
            MemorySearchHit {
                path: "decisions/stack.md".into(),
                title: "Stack choices".into(),
                snippet: vec![
                    MemorySnippetPart {
                        text: "We use Rust and the ".into(),
                        matched: false,
                    },
                    MemorySnippetPart {
                        text: "stack".into(),
                        matched: true,
                    },
                    MemorySnippetPart {
                        text: " is small".into(),
                        matched: false,
                    },
                ],
                score: 1.0,
            },
            MemorySearchHit {
                path: "knowledge/architecture.md".into(),
                title: "Architecture".into(),
                snippet: vec![],
                score: 0.5,
            },
        ];
        shot(
            &app,
            "search-results",
            &[
                "2 results for \"stack\"",
                "decisions/stack.md",
                "Enter Open",
            ],
        );
        app.memory.search_hits.clear();
        shot(&app, "search-none", &["No matching pages"]);

        // Change feed, one change's diff, filtered by a page, and the Undo question.
        app.memory.tab = MemoryTab::Changes;
        shot(
            &app,
            "changes",
            &[
                "Every commit to company memory",
                "Update stack choices",
                "Press L to load older changes.",
                "Enter Diff",
            ],
        );
        app.memory.open_change = Some("1111111122223333".into());
        shot(
            &app,
            "change-diff",
            &[
                "Memory / Changes / 11111111",
                "-We use Go.",
                "+We use Rust.",
                "u Undo",
            ],
        );
        app.memory.overlay = Some(MemoryOverlay::Undo(UndoChangeConfirm {
            change_id: "1111111122223333".into(),
            message: "Update stack choices".into(),
            focus_confirm: true,
            submitting: false,
            held: false,
            error: None,
        }));
        shot(
            &app,
            "undo",
            &["Undo this change?", "Update stack choices", "Undo change"],
        );
        app.memory.overlay = None;
        app.memory.open_change = None;
        app.memory.changes_path_filter = Some("decisions/stack.md".into());
        shot(
            &app,
            "changes-filtered",
            &[
                "Showing changes touching decisions/stack.md",
                "x All changes",
            ],
        );
        app.memory.changes_path_filter = None;

        // Proposals: the list (amber for what waits), a proposal in full, both questions.
        app.memory.tab = MemoryTab::Proposals;
        shot(
            &app,
            "proposals",
            &[
                "Memory changes from low-trust agents",
                "knowledge/deploy.md",
                "New page",
                "Update",
                "a Approve",
            ],
        );
        app.memory.open_proposal = Some("pr1".into());
        shot(
            &app,
            "proposal",
            &[
                "Needs review",
                "Add deployment notes",
                "Proposed by Ada",
                "Deploying",
                "d Reject",
            ],
        );
        app.memory.proposal_raw = true;
        shot(&app, "proposal-raw", &["# Deploying", "View: Raw Markdown"]);
        app.memory.overlay = Some(MemoryOverlay::ProposalDecision(ProposalDecisionConfirm {
            proposal_id: "pr1".into(),
            path: "knowledge/deploy.md".into(),
            approve: true,
            focus: ProposalConfirmFocus::Cancel,
            submitting: false,
            held: false,
            error: None,
        }));
        shot(
            &app,
            "approve",
            &["Approve proposal?", "knowledge/deploy.md", "Go back"],
        );
        app.memory.overlay = Some(MemoryOverlay::ProposalDecision(ProposalDecisionConfirm {
            proposal_id: "pr1".into(),
            path: "knowledge/deploy.md".into(),
            approve: false,
            focus: ProposalConfirmFocus::Confirm,
            submitting: false,
            held: false,
            error: Some("This page changed after the proposal was made. Reject it and let the agent propose again.".into()),
        }));
        shot(
            &app,
            "reject",
            &[
                "Reject proposal?",
                "Reject proposal",
                "Go back",
                "propose again.",
            ],
        );
        app.memory.overlay = None;
        app.memory.open_proposal = None;

        // Empty states.
        app.company_data.proposals.clear();
        shot(&app, "proposals-empty", &["No pending proposals"]);
        app.company_data.memory_pages.clear();
        app.memory.tab = MemoryTab::Pages;
        shot(&app, "pages-empty", &["Company memory is empty", "Press n"]);
    }

    const NOW_2026: i64 = 1_796_558_400_000; // 2026-12-06 12:00 UTC

    fn render_text_at(app: &AppState, width: u16, height: u16, now_ms: i64) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| render(frame, app, now_ms, ColorMode::TrueColor))
            .unwrap();
        buffer_text(&terminal)
    }

    /// Renders at both sizes, writes the snapshots, and checks what must (and must not) show.
    fn m7_shot(app: &AppState, name: &str, must: &[&str], never: &[&str]) {
        for (w, h) in [(80u16, 24u16), (120, 40)] {
            let text = render_text_at(app, w, h, NOW_2026);
            maybe_write_snapshot(&format!("{name}-{w}x{h}.txt"), &text);
            assert!(!text.contains('\u{1b}'), "{name} {w}x{h}: escape on screen");
            for needle in must {
                assert!(
                    text.contains(needle),
                    "{name} {w}x{h}: missing {needle:?}\n{text}"
                );
            }
            for needle in never {
                assert!(
                    !text.contains(needle),
                    "{name} {w}x{h}: shows {needle:?}\n{text}"
                );
            }
        }
    }

    #[test]
    fn renders_spending_screens_at_80x24_and_120x40() {
        use crate::spending::SpendTab;
        use zerohead_core::governance::{
            Budget, BudgetIncident, BudgetIncidentKind, BudgetScope, CostSummaryRow, SpendFault,
            UsageWindow,
        };
        use zerohead_core::{BudgetId, IncidentId};

        let mut app = sample_app();
        app.screen = Screen::Spending;
        let mut bob = app.company_data.agents[0].clone();
        bob.id = AgentId::from("a2");
        bob.name = "Bob".into();
        app.company_data.agents.push(bob);
        app.company_data.budgets.budgets = vec![
            Budget {
                id: BudgetId::from("b1"),
                scope: BudgetScope::Company,
                agent_id: None,
                team_id: None,
                limit_e7: 250_000_000,
                warn_percent: 80,
                hard_stop: true,
                reservation_e7: 5_000_000,
                created_at: 1,
                updated_at: 1,
            },
            Budget {
                id: BudgetId::from("b2"),
                scope: BudgetScope::Agent,
                agent_id: Some(AgentId::from("a1")),
                team_id: None,
                limit_e7: 100_000_000,
                warn_percent: 80,
                hard_stop: true,
                reservation_e7: 5_000_000,
                created_at: 1,
                updated_at: 1,
            },
        ];
        app.company_data.budgets.fault = Some(SpendFault {
            raised_at: NOW_2026 - 3_600_000,
            run_id: None,
            detail: "The database was locked while recording a run.".into(),
        });
        let cost = |agent: Option<&str>, day: Option<&str>, c: i64, e: i64, tin: i64, tout: i64| {
            CostSummaryRow {
                agent_id: agent.map(AgentId::from),
                day: day.map(str::to_owned),
                cost_e7: c,
                estimated_cost_e7: e,
                unpriced_input_tokens: tin,
                unpriced_output_tokens: tout,
            }
        };
        // Ada: priced $8.50 and an estimate. Bob: only unpriced usage, never shown as $0.00.
        app.company_data.costs = Some(vec![
            cost(Some("a1"), None, 85_000_000, 5_000_000, 0, 0),
            cost(Some("a2"), None, 0, 0, 120_000, 4_500),
        ]);
        app.spending.incidents = vec![BudgetIncident {
            id: IncidentId::from("i1"),
            budget_id: BudgetId::from("b2"),
            budget_scope: BudgetScope::Agent,
            budget_agent_id: Some(AgentId::from("a1")),
            budget_team_id: None,
            agent_id: Some(AgentId::from("a1")),
            kind: BudgetIncidentKind::Warning,
            month: "2026-12".into(),
            spend_e7: 82_000_000,
            limit_e7: 100_000_000,
            reservation_e7: 5_000_000,
            created_at: NOW_2026 - 7_200_000,
        }];
        app.spending.incidents_loaded = true;

        m7_shot(
            &app,
            "spending-budgets",
            &[
                "Spending",
                "December 2026",
                "Spend could not be recorded",
                "K Acknowledge",
            ],
            &[],
        );
        // The full-size screen shows the unpriced agent without a dollar figure.
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(big.contains("no priced usage"), "{big}");
        assert!(big.contains("120,000 in / 4,500 out"), "{big}");
        assert!(big.contains("$8.50"), "{big}");
        assert!(
            !big.contains("$0.00"),
            "unpriced usage became $0.00:\n{big}"
        );
        assert!(big.contains("Warning") || big.contains("warns at"), "{big}");

        // A selected agent row scrolls into view on the small screen.
        app.spending.index = 2;
        m7_shot(&app, "spending-budgets-agent", &["Bob"], &["$0.00"]);

        // Costs.
        app.spending.tab = SpendTab::Costs;
        app.spending.costs_for = Some(app.spending.period);
        app.spending.by_agent = app.company_data.costs.clone().unwrap();
        app.spending.by_day = vec![
            cost(None, Some("2026-12-05"), 40_000_000, 0, 0, 0),
            cost(
                None,
                Some("2026-12-06"),
                45_000_000,
                5_000_000,
                120_000,
                4_500,
            ),
        ];
        m7_shot(
            &app,
            "spending-costs",
            &["Priced total", "By agent", "Ada", "Bob"],
            &["$0.00"],
        );
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(big.contains("By day"), "{big}");
        assert!(big.contains("2026-12-06"), "{big}");

        // Usage: one full window holds agents and says so; one is clear.
        app.spending.tab = SpendTab::Usage;
        app.spending.windows = Some(vec![
            UsageWindow {
                adapter: AdapterKind::ClaudeCode,
                label: "five_hour".into(),
                used_pct: 42.0,
                resets_at: Some(NOW_2026 + 3_600_000),
                observed_at: NOW_2026 - 60_000,
            },
            UsageWindow {
                adapter: AdapterKind::ClaudeCode,
                label: "seven_day".into(),
                used_pct: 100.0,
                resets_at: Some(NOW_2026 + 86_400_000),
                observed_at: NOW_2026 - 60_000,
            },
        ]);
        app.spending.window_index = 1;
        m7_shot(
            &app,
            "spending-usage",
            &[
                "Five-hour window",
                "Seven-day window",
                "This window is full",
                "x Clear",
            ],
            &[],
        );

        // Clear a window: the confirmation, starting on Go back.
        app.spending.overlay = Some(crate::confirm::Confirm::new(
            crate::spending::SpendConfirm::ClearWindow {
                adapter: AdapterKind::ClaudeCode,
                label: "seven_day".into(),
            },
            "Clear this limit?",
            "Clear the seven-day window limit for Claude Code?",
            "Clear limit",
            "Clearing…",
        ));
        m7_shot(
            &app,
            "spending-clear-confirm",
            &["Clear this limit?", "Go back", "Clear limit"],
            &[],
        );
        app.spending.overlay = None;

        // Empty states.
        app.spending.windows = Some(vec![]);
        m7_shot(
            &app,
            "spending-usage-empty",
            &["No usage windows reported yet"],
            &[],
        );
        app.spending.tab = SpendTab::Costs;
        app.spending.by_agent.clear();
        app.spending.by_day.clear();
        m7_shot(
            &app,
            "spending-costs-empty",
            &["No usage in this period"],
            &[],
        );
    }

    #[test]
    fn a_composio_connector_names_archived_and_deleted_agents_from_known() {
        // plan/11 with plan/12: a Composio toolkit's page names an archived agent's inert grant
        // by its name and a deleted agent's call as "Bo, deleted", through `known()`.
        use crate::connectors::CallLog;
        use zerohead_core::composio::{ComposioAccountStatus, ConnectorComposio};
        use zerohead_core::connectors::{
            ConnectorCall, ConnectorCallStatus, ConnectorGrant, ConnectorGrantScope,
        };
        use zerohead_core::{ConnectorCallId, ConnectorId};

        let mut app = sample_app();
        app.screen = Screen::Connectors;
        let template = app.company_data.agents[0].clone();
        let mut cy = template.clone();
        cy.id = AgentId::from("a3");
        cy.name = "Cy".into();
        cy.archived_at = Some(NOW_2026 - 60_000);
        let mut bo = template;
        bo.id = AgentId::from("a2");
        bo.name = "Bo".into();
        bo.archived_at = Some(NOW_2026 - 120_000);
        bo.deleted_at = Some(NOW_2026 - 60_000);
        app.company_data.archived_agents = vec![cy];
        app.company_data.deleted_agents = vec![crate::state::as_deleted(bo)];

        let mut gmail = m7_connector("k1", "Gmail");
        gmail.kind = zerohead_core::ConnectorKind::Composio;
        gmail.composio = Some(ConnectorComposio {
            toolkit: "gmail".into(),
            version: "20260101_00".into(),
            account_id: Some("ca-1".into()),
            account_status: ComposioAccountStatus::Active,
            user_id: None,
            imported: false,
        });
        app.connectors.list = Some(vec![gmail]);
        app.connectors.presets = Some(vec![]);
        app.connectors.grants = Some(vec![ConnectorGrant {
            agent_id: AgentId::from("a3"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        }]);
        app.connectors.open = Some(ConnectorId::from("k1"));
        app.connectors.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                items: vec![ConnectorCall {
                    id: ConnectorCallId::from("c1"),
                    run_id: None,
                    agent_id: AgentId::from("a2"),
                    exposed_name: "x_gmail_GMAIL_FETCH_EMAILS".into(),
                    connector_id: Some(ConnectorId::from("k1")),
                    tool: Some("GMAIL_FETCH_EMAILS".into()),
                    started_at: NOW_2026 - 3_600_000,
                    duration_ms: 90,
                    status: ConnectorCallStatus::Ok,
                    detail: None,
                    approved: false,
                    approval_id: None,
                    arguments_digest: "e".into(),
                    arguments_summary: String::new(),
                    result_summary: None,
                    result_bytes: None,
                    created_at: NOW_2026 - 3_600_000,
                }],
                next: None,
                loaded: true,
                loading: false,
                error: None,
            },
        );
        let text = render_text_at(&app, 120, 40, NOW_2026);
        assert!(text.contains("Cy  ·"), "{text}");
        assert!(text.contains("Bo, deleted  GMAIL_FETCH_EMAILS"), "{text}");
        assert!(!text.contains("Agent a2"), "{text}");
    }

    fn m7_connector(id: &str, name: &str) -> zerohead_core::connectors::Connector {
        use zerohead_core::connectors::{Connector, ConnectorApproval, ConnectorAuth};
        Connector {
            id: zerohead_core::ConnectorId::from(id),
            kind: zerohead_core::ConnectorKind::Mcp,
            slug: crate::connectors::suggest_slug(name),
            name: name.into(),
            url: "https://example.test/mcp/".into(),
            auth: ConnectorAuth::Bearer,
            headers: Default::default(),
            enabled: true,
            approval: ConnectorApproval::Always,
            disabled_tools: Default::default(),
            preset: None,
            credential_set: true,
            composio: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn m7_preset(id: &str, name: &str, ready: bool) -> zerohead_core::connectors::ConnectorPreset {
        use zerohead_core::connectors::{
            ConnectorAuth, ConnectorPreset, ConnectorPresetServer, ConnectorPresetStatus,
        };
        ConnectorPreset {
            id: id.into(),
            name: name.into(),
            status: if ready {
                ConnectorPresetStatus::Ready
            } else {
                ConnectorPresetStatus::WaitingOnOauth
            },
            status_note: "Works with a personal access token.".into(),
            servers: vec![ConnectorPresetServer {
                slug: id.into(),
                name: name.into(),
                url: "https://example.test/mcp/".into(),
            }],
            auth: ConnectorAuth::Bearer,
            credential: "A personal access token.".into(),
            headers: Default::default(),
            read_tools: vec![],
            write_tools: vec![],
            docs: vec![],
            unconfirmed: vec![],
        }
    }

    #[test]
    fn renders_connectors_screens_at_80x24_and_120x40_and_never_shows_a_credential() {
        use crate::connectors::{AddFocus, CallLog, ConnOverlay, TestState};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use zerohead_core::connectors::{
            ConnectorApproval, ConnectorCall, ConnectorCallStatus, ConnectorGrant,
            ConnectorGrantScope, ConnectorTestResult, ConnectorToolInfo,
        };
        use zerohead_core::{ConnectorCallId, ConnectorId};

        // Made up when the test runs, so no source line looks like a secret.
        let secret = ["made", "up", "9"].join("-");

        let mut app = sample_app();
        app.screen = Screen::Connectors;
        // Loading, then empty.
        m7_shot(&app, "connectors-loading", &["Loading connectors."], &[]);
        app.connectors.list = Some(vec![]);
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![
            m7_preset("github", "GitHub", true),
            m7_preset("slack", "Slack", false),
        ]);
        m7_shot(&app, "connectors-empty", &["No connectors yet", "n"], &[]);

        // A list of two.
        let mut tool_rule = m7_connector("k1", "GitHub");
        tool_rule.approval = ConnectorApproval::Always.with_tool("list_issues", false);
        let mut second = m7_connector("k2", "Docs search");
        second.credential_set = false;
        app.connectors.list = Some(vec![tool_rule, second]);
        app.connectors.grants = Some(vec![ConnectorGrant {
            agent_id: AgentId::from("a1"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        }]);
        m7_shot(
            &app,
            "connectors-list",
            &[
                "GitHub",
                "Docs search",
                "credential saved",
                "credential missing",
                "1 agent may use it",
            ],
            &[],
        );

        // One connector: tested, with tools, a grant and calls.
        app.connectors.open = Some(ConnectorId::from("k1"));
        app.connectors.tests.insert(
            ConnectorId::from("k1"),
            TestState::Done(Box::new(ConnectorTestResult {
                ok: true,
                error: None,
                tools: vec![
                    ConnectorToolInfo {
                        name: "list_issues".into(),
                        exposed_name: "x_github_list_issues".into(),
                        description: "Lists issues.\u{1b}[31m  Reads only.".into(),
                        needs_approval: false,
                        read_only: false,
                    },
                    ConnectorToolInfo {
                        name: "create_issue".into(),
                        exposed_name: "x_github_create_issue".into(),
                        description: "Opens an issue.".into(),
                        needs_approval: true,
                        read_only: false,
                    },
                ],
                skipped: vec![],
                skipped_total: 0,
            })),
        );
        app.connectors.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                items: vec![
                    ConnectorCall {
                        id: ConnectorCallId::from("c1"),
                        run_id: None,
                        agent_id: AgentId::from("a1"),
                        exposed_name: "x_github_create_issue".into(),
                        connector_id: Some(ConnectorId::from("k1")),
                        tool: Some("create_issue".into()),
                        started_at: NOW_2026 - 120_000,
                        duration_ms: 400,
                        status: ConnectorCallStatus::NeedsApproval,
                        detail: None,
                        approved: false,
                        approval_id: None,
                        arguments_digest: "d".into(),
                        arguments_summary: "title: Fix the build".into(),
                        result_summary: None,
                        result_bytes: None,
                        created_at: NOW_2026 - 120_000,
                    },
                    ConnectorCall {
                        id: ConnectorCallId::from("c0"),
                        run_id: None,
                        agent_id: AgentId::from("a1"),
                        exposed_name: "x_github_list_issues".into(),
                        connector_id: Some(ConnectorId::from("k1")),
                        tool: Some("list_issues".into()),
                        started_at: NOW_2026 - 3_600_000,
                        duration_ms: 90,
                        status: ConnectorCallStatus::Ok,
                        detail: None,
                        approved: false,
                        approval_id: None,
                        arguments_digest: "e".into(),
                        arguments_summary: "state: open".into(),
                        result_summary: Some("12 issues".into()),
                        result_bytes: Some(2048),
                        created_at: NOW_2026 - 3_600_000,
                    },
                ],
                next: Some(ConnectorCallId::from("c0")),
                loaded: true,
                loading: false,
                error: None,
            },
        );
        m7_shot(
            &app,
            "connectors-detail",
            &[
                "GitHub",
                "list_issues",
                "create_issue",
                "Who may use it",
                "Ada",
            ],
            &[],
        );
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(
            big.contains("no approval needed") && big.contains("asks you first"),
            "{big}"
        );
        assert!(big.contains("Waiting for your approval"), "{big}");
        assert!(big.contains("L Load older calls"), "{big}");

        // Test failures say why in words.
        app.connectors.tests.insert(
            ConnectorId::from("k1"),
            TestState::Done(Box::new(ConnectorTestResult {
                ok: false,
                error: Some(zerohead_core::connectors::ConnectorTestError {
                    kind: "unauthorized".into(),
                    stage: "connect".into(),
                    detail: "HTTP 401".into(),
                }),
                tools: vec![],
                skipped: vec![],
                skipped_total: 0,
            })),
        );
        m7_shot(
            &app,
            "connectors-test-failed",
            &["The server refused the credential."],
            &[],
        );
        app.connectors
            .tests
            .insert(ConnectorId::from("k1"), TestState::Running);
        m7_shot(&app, "connectors-testing", &["Testing"], &[]);
        app.connectors.tests.remove(&ConnectorId::from("k1"));
        app.connectors.open = None;

        // Add: choose, preset fields with a typed credential, custom fields.
        let company = app.active_company_id.clone().unwrap();
        let agents = app.company_data.agents.clone();
        let view = crate::connectors::ConnView {
            company_id: &company,
            agents: &agents,
            known: &agents,
            api_level: 13,
            composio: None,
            granular_connector_access: None,
            use_all_connectors: None,
        };
        let press = |c: &mut crate::connectors::Connectors, code: KeyCode| {
            crate::connectors::on_key(c, KeyEvent::new(code, KeyModifiers::NONE), &view)
        };
        press(&mut app.connectors, KeyCode::Char('n'));
        assert!(matches!(app.connectors.overlay, Some(ConnOverlay::Add(_))));
        m7_shot(
            &app,
            "connectors-add-choose",
            &["Add a connector", "GitHub", "Any other MCP server"],
            &[],
        );
        press(&mut app.connectors, KeyCode::Enter); // GitHub
        for ch in secret.chars() {
            press(&mut app.connectors, KeyCode::Char(ch));
        }
        m7_shot(
            &app,
            "connectors-add-preset",
            &["Credential", "•••", "Add connector"],
            &[secret.as_str()],
        );
        // Sent: the credential is out of the state and the frame says to type it again on failure.
        press(&mut app.connectors, KeyCode::Tab);
        let sent = press(&mut app.connectors, KeyCode::Enter);
        assert!(matches!(
            sent,
            Some(crate::connectors::ConnEffect::Calls(_))
        ));
        let frame = render_text_at(&app, 80, 24, NOW_2026);
        assert!(!frame.contains(&secret), "{frame}");
        assert!(!format!("{:?}", app.connectors).contains(&secret));
        crate::connectors::apply(
            &mut app.connectors,
            &view.page(),
            crate::connectors::ConnResult::Created(Err("That address was refused.".into())),
        );
        m7_shot(
            &app,
            "connectors-add-failed",
            &["type it again"],
            &[secret.as_str()],
        );
        // Back to Choose, then the custom form.
        press(&mut app.connectors, KeyCode::Esc);
        press(&mut app.connectors, KeyCode::Down);
        press(&mut app.connectors, KeyCode::Down);
        press(&mut app.connectors, KeyCode::Enter);
        m7_shot(
            &app,
            "connectors-add-custom",
            &["Short name", "Address", "Sign-in"],
            &[],
        );
        let _ = AddFocus::Add;
        app.connectors.overlay = None;

        // Confirmations.
        app.connectors.open = Some(ConnectorId::from("k1"));
        press(&mut app.connectors, KeyCode::Char('D'));
        m7_shot(
            &app,
            "connectors-remove-confirm",
            &["Remove this connector?", "Go back", "Remove connector"],
            &[],
        );
        app.connectors.overlay = None;
        // Grant form.
        press(&mut app.connectors, KeyCode::Char('g'));
        m7_shot(
            &app,
            "connectors-grant",
            &[
                "Give an agent access",
                "choose one",
                "Every tool",
                "Give access",
            ],
            &[],
        );
        app.connectors.overlay = None;
        // Replace the credential: masked, and never on screen.
        press(&mut app.connectors, KeyCode::Char('C'));
        for ch in secret.chars() {
            press(&mut app.connectors, KeyCode::Char(ch));
        }
        m7_shot(
            &app,
            "connectors-replace-credential",
            &["Replace the credential", "characters", "Save credential"],
            &[&secret],
        );
    }

    #[test]
    fn renders_activity_at_80x24_and_120x40() {
        use zerohead_core::{Activity, ActivityId, Actor};
        let mut app = sample_app();
        app.screen = Screen::Activity;
        m7_shot(&app, "activity-loading", &["Loading activity."], &[]);
        app.activity.loaded = true;
        app.activity.limit = 50;
        m7_shot(&app, "activity-empty", &["No activity yet"], &[]);
        let entry = |n: i64,
                     actor: Actor,
                     action: &str,
                     kind: &str,
                     id: &str,
                     details: serde_json::Value| Activity {
            id: ActivityId::from(format!("act{n}")),
            actor,
            action: action.into(),
            entity_type: kind.into(),
            entity_id: id.into(),
            details,
            created_at: NOW_2026 - n * 60_000,
        };
        app.activity.items = vec![
            entry(
                1,
                Actor::User,
                "task.created",
                "task",
                "t-unknown",
                serde_json::json!({"title": "Write the docs"}),
            ),
            entry(
                2,
                Actor::Agent(AgentId::from("a1")),
                "tool.task_comment",
                "task",
                "t-unknown",
                serde_json::json!({"empty": ""}),
            ),
            entry(
                3,
                Actor::System,
                "run.started",
                "run",
                "r2-long-identifier",
                serde_json::json!({}),
            ),
            entry(
                4,
                Actor::User,
                "memory.updated",
                "memory",
                "decisions/stack.md",
                serde_json::json!({"note": "ok\u{1b}[31m"}),
            ),
        ];
        m7_shot(
            &app,
            "activity-list",
            &[
                "Activity",
                "You",
                "Ada",
                "System",
                "tool.task_comment",
                "Run r2-long-",
                "decisions/stack.md",
            ],
            &[],
        );
        // Paging: a full page offers "Load more"; the first page is 50 entries.
        app.activity.items = (0..50)
            .map(|n| {
                entry(
                    n,
                    Actor::User,
                    "task.created",
                    "task",
                    "t",
                    serde_json::json!({}),
                )
            })
            .collect();
        m7_shot(&app, "activity-more", &["L Load more"], &[]);
        app.activity.index = 49;
        m7_shot(&app, "activity-more-bottom", &["Showing 50"], &[]);
    }

    // ---- Milestone 8: Settings, Agent tools, computers ---------------------------------

    fn m8_app() -> AppState {
        let mut app = sample_app();
        crate::settings::sample::load_into(&mut app, NOW_2026);
        app.screen = Screen::Settings;
        app
    }

    #[test]
    fn renders_openrouter_in_settings_and_on_home() {
        use crate::settings::Section;
        let mut app = m8_app();
        app.api_level = crate::openrouter::OPENROUTER_API_LEVEL;
        app.settings.section = Section::OpenRouter;
        app.settings
            .note_openrouter_status(&zerohead_core::OpenRouterStatus {
                key: zerohead_core::OpenRouterKeyState { set: false },
                verified_at: None,
                error: None,
            });
        m7_shot(
            &app,
            "settings-openrouter",
            &["OpenRouter", "Not set", "s  Add your key"],
            &["x  Remove"],
        );
        app.settings
            .note_openrouter_status(&zerohead_core::OpenRouterStatus {
                key: zerohead_core::OpenRouterKeyState { set: true },
                verified_at: Some(NOW_2026 - 60_000),
                error: Some("OpenRouter refused the saved key. Replace it in Settings.".into()),
            });
        m7_shot(
            &app,
            "settings-openrouter-set",
            &[
                "Set",
                "Last verified",
                "OpenRouter refused the saved key",
                "x  Remove key",
            ],
            &[],
        );

        // Home: the need, with Enter to add the key.
        let mut home = sample_app();
        home.screen = Screen::Home;
        home.company_data.approvals.clear();
        home.company_data.unseen_failed.clear();
        home.company_data.proposals.clear();
        let ada = &mut home.company_data.agents[0];
        ada.adapter = zerohead_core::AdapterKind::Pi;
        ada.adapter_config = serde_json::json!({"provider": "openrouter", "model": "a/b"});
        ada.status = zerohead_core::AgentStatus::Active;
        home.company_data.openrouter_key_set = Some(false);
        m7_shot(
            &home,
            "home-openrouter",
            &["OpenRouter key is not set", "Add key"],
            &[],
        );
    }

    #[test]
    fn renders_home_lines_for_an_expired_composio_app_and_a_held_trigger() {
        use crate::composio_app::tests::app_connector;
        use zerohead_core::composio::ComposioAccountStatus;
        let mut home = sample_app();
        home.api_level = crate::composio::TRIGGERS_API_LEVEL;
        home.screen = Screen::Home;
        home.company_data.approvals.clear();
        home.company_data.unseen_failed.clear();
        home.company_data.proposals.clear();
        home.company_data.connectors =
            vec![app_connector("k1", "Gmail", ComposioAccountStatus::Expired)];
        home.company_data.triggers = vec![crate::triggers::sample::trigger("t1", "k1")];
        m7_shot(
            &home,
            "home-composio",
            &[
                "Gmail needs you to sign in again.",
                "Calls to this app fail until you reconnect your",
                "[Enter] Reconnect",
                "Gmail: new email reached its limit of 30 tasks today",
                "It keeps recording events and creates no task until",
                "[Enter] Look",
                "Two things need you.",
            ],
            &[],
        );
    }

    /// The cells of the first place `needle` is drawn, on a line that also holds `on_line`.
    fn cells_of(app: &AppState, on_line: &str, needle: &str) -> Vec<ratatui::buffer::Cell> {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal
            .draw(|frame| render(frame, app, NOW_2026, ColorMode::TrueColor))
            .unwrap();
        let buf = terminal.backend().buffer();
        for y in 0..buf.area.height {
            let row: Vec<&ratatui::buffer::Cell> =
                (0..buf.area.width).map(|x| &buf[(x, y)]).collect();
            let text: String = row.iter().map(|c| c.symbol()).collect();
            if !text.contains(on_line) {
                continue;
            }
            if let Some(at) = text.find(needle) {
                let start = text[..at].chars().count();
                return row[start..start + needle.chars().count()]
                    .iter()
                    .map(|c| (*c).clone())
                    .collect();
            }
        }
        panic!("{needle:?} on a line with {on_line:?} is not drawn");
    }

    /// The Connectors list shows a Composio app as the app does (`ConnectorsPage.tsx`):
    /// "Composio", the account's state (amber only when expired), the toolkit and pinned
    /// version, who may use it, and the month's calls above the list.
    #[test]
    fn renders_composio_apps_on_the_connectors_list() {
        use crate::composio_app::Load;
        use crate::composio_app::tests::app_connector;
        use zerohead_core::composio::{ComposioAccountStatus, ComposioAccountsResult};
        let mut app = sample_app();
        app.api_level = crate::composio::COMPOSIO_API_LEVEL;
        app.screen = Screen::Connectors;
        let mut status = zerohead_core::ComposioStatus::default();
        status.key.set = true;
        app.settings.note_composio_status(&status);
        app.connectors.list = Some(vec![
            app_connector("k1", "Gmail", ComposioAccountStatus::Expired),
            app_connector("k2", "Notion", ComposioAccountStatus::Active),
        ]);
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![]);
        app.connectors.app.accounts = Some(Load::Done(ComposioAccountsResult {
            accounts: vec![],
            month: "2026-12".into(),
            calls_this_month: 1234,
        }));
        m7_shot(
            &app,
            "connectors-composio-list",
            &[
                "Composio  ·  Sign-in expired",
                "Composio  ·  Connected",
                "Toolkit gmail · pinned 20250101_00",
                "no agent may use it",
                "1,234 Composio calls this month",
            ],
            &["credential saved", "127.0.0.1:9"],
        );
        let light = ratatui::style::Color::Rgb(0xe9, 0xa4, 0x3e);
        let expired = cells_of(&app, "Composio  ·", "Sign-in expired");
        assert!(expired.iter().all(|c| c.fg == light), "{expired:?}");
        let connected = cells_of(&app, "Composio  ·  Connected", "Connected");
        assert!(connected.iter().all(|c| c.fg != light), "{connected:?}");
        // Below level 11 the list asks nothing of Composio and draws no count.
        app.api_level = crate::composio::COMPOSIO_API_LEVEL - 1;
        m7_shot(
            &app,
            "connectors-composio-list-old",
            &["Gmail"],
            &["Composio calls this month"],
        );
    }

    /// New connector before or after a failed `composio.status`, the MCP presets' heading, and
    /// an app's expired banner in plain text (the app's `InlineAlert`).
    #[test]
    fn renders_a_failed_composio_status_in_new_connector() {
        use crate::composio_app::tests::app_connector;
        use crate::connectors::ConnOverlay;
        use zerohead_core::ConnectorId;
        use zerohead_core::composio::ComposioAccountStatus;
        let mut app = sample_app();
        app.api_level = crate::composio::COMPOSIO_API_LEVEL;
        app.screen = Screen::Connectors;
        app.connectors.list = Some(vec![]);
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![m7_preset("github", "GitHub", true)]);
        app.connectors.overlay = Some(ConnOverlay::Add(Box::default()));
        app.settings.composio.error = Some("Composio could not be reached.".into());
        m7_shot(
            &app,
            "composio-add-status-failed",
            &[
                "Composio could not be reached.",
                "Press r to try again.",
                "MCP presets",
                "GitHub",
            ],
            &["Checking Composio key"],
        );
        // No presets: no heading over "Any other MCP server".
        app.connectors.presets = Some(vec![]);
        m7_shot(
            &app,
            "composio-add-no-presets",
            &["Any other MCP server"],
            &["MCP presets"],
        );

        app.connectors.overlay = None;
        app.connectors.list = Some(vec![app_connector(
            "k1",
            "Gmail",
            ComposioAccountStatus::Expired,
        )]);
        app.connectors.open = Some(ConnectorId::from("k1"));
        let light = ratatui::style::Color::Rgb(0xe9, 0xa4, 0x3e);
        let banner = cells_of(&app, "Your sign-in for Gmail", "Your sign-in");
        assert!(banner.iter().all(|c| c.fg != light), "{banner:?}");
    }

    #[test]
    fn renders_composio_in_settings_with_its_triggers() {
        use crate::settings::Section;
        let mut app = m8_app();
        app.api_level = crate::composio::TRIGGERS_API_LEVEL;
        app.settings.section = Section::Composio;
        let status = |set: bool, on: bool, linked: bool| zerohead_core::ComposioStatus {
            key: zerohead_core::ComposioKeyState { set },
            verified_at: set.then_some(NOW_2026 - 60_000),
            error: None,
            triggers: zerohead_core::TriggersStatus {
                on,
                linked,
                since: None,
            },
        };
        app.settings
            .note_composio_status(&status(false, false, false));
        m7_shot(
            &app,
            "settings-composio",
            &["Composio", "Not set", "s  Add your Composio API key"],
            &["x  Remove", "Triggers"],
        );
        app.settings
            .note_composio_status(&status(true, false, true));
        m7_shot(
            &app,
            "settings-composio-set",
            &[
                "Set",
                "Last verified",
                "x  Remove key",
                "Triggers are off.",
                "g  Turn on triggers",
            ],
            &[],
        );
        app.settings.note_composio_status(&status(true, true, true));
        m7_shot(
            &app,
            "settings-composio-triggers-on",
            &["Triggers are on.", "g  Turn off triggers"],
            &[],
        );
        // A remembered computer: the state, and no control.
        app.computers.active = Some(zerohead_core::RemoteId::from("rem1"));
        m7_shot(
            &app,
            "settings-composio-remote",
            &["Set", "Do this on the computer itself."],
            &["x  Remove key", "g  Turn"],
        );
    }

    #[test]
    fn renders_a_composio_app_its_link_whole_and_its_triggers() {
        use crate::composio::SignInLink;
        use crate::composio_app::Load;
        use crate::connectors::{ConnOverlay, GrantForm};
        use zerohead_core::composio::{
            ComposioAccountStatus, ComposioToolkit, ComposioToolkitToolsResult, ConnectorComposio,
        };
        use zerohead_core::connectors::ConnectorToolInfo;
        use zerohead_core::{ConnectorId, ConnectorKind};

        let mut app = sample_app();
        app.api_level = crate::composio::TRIGGERS_API_LEVEL;
        app.screen = Screen::Connectors;
        let mut status = zerohead_core::ComposioStatus::default();
        app.settings.note_composio_status(&status);
        app.connectors.list = Some(vec![]);
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![m7_preset("github", "GitHub", true)]);

        // New connector without a key: Settings first.
        app.connectors.overlay = Some(ConnOverlay::Add(Box::default()));
        m7_shot(
            &app,
            "composio-add-no-key",
            &["Composio apps", "Settings first.", "Open Settings"],
            &[],
        );
        // With a key: the featured apps.
        status.key.set = true;
        status.triggers.on = true;
        status.triggers.linked = true;
        app.settings.note_composio_status(&status);
        app.connectors.app.toolkits = Some(Load::Done(vec![ComposioToolkit {
            slug: "gmail".into(),
            name: "Gmail".into(),
            description: "Email.".into(),
            auth_schemes: vec!["OAUTH2".into()],
            managed_auth_schemes: vec!["OAUTH2".into()],
            latest_version: None,
            featured: true,
        }]));
        m7_shot(
            &app,
            "composio-add",
            &[
                "Search",
                "Connect Gmail",
                "MCP presets",
                "Any other MCP server",
            ],
            &[],
        );
        app.connectors.overlay = None;

        // The app's page, waiting for its sign-in: the link whole.
        let mut gmail = m7_connector("k1", "Gmail");
        gmail.kind = ConnectorKind::Composio;
        gmail.composio = Some(ConnectorComposio {
            toolkit: "gmail".into(),
            version: "20250101_00".into(),
            account_id: None,
            account_status: ComposioAccountStatus::Pending,
            user_id: None,
            imported: false,
        });
        app.connectors.list = Some(vec![gmail.clone()]);
        app.connectors.open = Some(ConnectorId::from("k1"));
        let link = [
            "https://",
            "connect.example.test/",
            "link/abcdefghijklmnopqrstuvwxyz0123456789",
        ]
        .concat();
        app.connectors.app.link = Some((ConnectorId::from("k1"), SignInLink::new(link.clone())));
        let tool = |name: &str, read_only: bool| ConnectorToolInfo {
            name: name.into(),
            exposed_name: format!("x_gmail_{name}"),
            description: "Does a thing.".into(),
            needs_approval: false,
            read_only,
        };
        app.connectors.app.tools.insert(
            ConnectorId::from("k1"),
            Load::Done(ComposioToolkitToolsResult {
                tools: vec![tool("list_emails", true), tool("send_email", false)],
                skipped: vec![],
                skipped_total: 0,
                pinned_version: "20250101_00".into(),
                latest_version: Some("20250601_00".into()),
            }),
        );
        app.connectors.app.triggers.insert(
            ConnectorId::from("k1"),
            Load::Done(vec![crate::triggers::sample::trigger("g1", "k1")]),
        );
        m7_shot(
            &app,
            "composio-app-pending",
            &[
                "Waiting for sign-in",
                "Composio",
                "Pinned version",
                "u Update to",
            ],
            &[],
        );
        // The link is drawn whole, even on a narrow terminal: its lines joined are the link.
        for width in [40u16, 80, 120] {
            let text = render_text_at(&app, width, 60, NOW_2026);
            // The working area only: the part of each line after the sidebar's rule.
            let flat: String = text
                .lines()
                .map(|l| l.rsplit(['│', '┃']).next().unwrap_or(l).trim())
                .collect();
            assert!(flat.contains(&link), "{width}: the link is cut\n{text}");
        }
        assert!(!format!("{:?}", app.connectors).contains(&link));

        // Expired, with its tools and a held trigger further down.
        let mut expired = gmail;
        expired.composio.as_mut().unwrap().account_status = ComposioAccountStatus::Expired;
        expired.composio.as_mut().unwrap().imported = true;
        app.company_data.outside_calls_need_approval_company = Some(false);
        app.connectors.list = Some(vec![expired]);
        app.connectors.app.link = None;
        let text = render_text_at(&app, 120, 60, NOW_2026);
        for needle in [
            "From your Composio project",
            "Outside tool calls run without asking you for approval.",
            "Sign-in expired",
            "Your sign-in for Gmail expired.",
            "i Reconnect",
            "Read tools",
            "list_emails",
            "Triggers",
            "New email",
            "Reached its limit of 30 tasks today.",
        ] {
            assert!(text.contains(needle), "missing {needle:?}\n{text}");
        }

        // The grant picker.
        let mut form = GrantForm::new(
            ConnectorId::from("k1"),
            true,
            Some(vec![tool("list_emails", true), tool("send_email", false)]),
        );
        form.picked.insert("list_emails".into());
        form.focus = crate::connectors::GrantFocus::Tools;
        app.connectors.overlay = Some(ConnOverlay::Grant(Box::new(form)));
        m7_shot(
            &app,
            "composio-grant-picker",
            &[
                "Only the tools I pick",
                "Pick tools (1 selected)",
                "[x] list_emails",
                "[ ] send_email",
            ],
            &[],
        );
    }

    #[test]
    fn renders_settings_screens_at_80x24_and_120x40() {
        use crate::settings::{Overlay, Section};
        let mut app = m8_app();
        m7_shot(
            &app,
            "settings-overview",
            &[
                "Settings",
                "Paired devices",
                "Remote access",
                "Agent tools",
                "Other computers",
                "1 of 3 connected",
            ],
            &["Not built yet"],
        );
        app.settings.section = Section::Device;
        m7_shot(
            &app,
            "settings-devices",
            &["Phone", "(this terminal)", "via Connect"],
            &[],
        );
        app.settings.section = Section::Access;
        m7_shot(
            &app,
            "settings-access",
            &["owner@example.com", "online", "Old laptop", "refused"],
            &[],
        );
        app.settings.section = Section::Pair;
        m7_shot(
            &app,
            "settings-pair-waiting",
            &["not shown again", "Take it back"],
            &[],
        );
        let code = ["ABCDE", "-", "FGHJK"].join("");
        app.settings.shown = Some(crate::settings::Shown {
            code: zerohead_core::connectors::Credential::new(code.clone()),
            expires_at: NOW_2026 + 540_000,
            service_url: "https://connect.example".into(),
        });
        m7_shot(
            &app,
            "settings-pair-code",
            &[
                code.as_str(),
                "Type it at https://connect.example",
                "9 more minutes",
            ],
            &[],
        );
        // The code is gone from the screen as soon as the owner leaves it.
        app.settings.forget_secrets();
        m7_shot(&app, "settings-pair-after", &[], &[code.as_str()]);
        app.settings.section = Section::Computers;
        m7_shot(
            &app,
            "settings-computers",
            &["This computer", "Home", "last opened"],
            &[],
        );
        app.settings.section = Section::Tools;
        app.settings.index = 1;
        m7_shot(
            &app,
            "settings-tools",
            &[
                "Claude Code",
                "Cursor",
                "not connected",
                "No agent runs through it",
                "Codex",
                "not installed",
            ],
            &[],
        );
        app.settings.index = 2;
        m7_shot(
            &app,
            "settings-tools-installing",
            &["Installing…", "downloading"],
            &[],
        );

        // Confirmations and forms.
        app.settings.section = Section::Device;
        app.settings.index = 1;
        app.settings.overlay = Some(Overlay::Confirm(crate::confirm::Confirm::new(
            crate::settings::ConfirmKind::Revoke {
                device_id: zerohead_core::DeviceId::from("dev2"),
                own: false,
            },
            "Revoke device?",
            "This removes Phone from this computer's paired devices.",
            "Confirm revoke",
            "Revoking…",
        )));
        m7_shot(
            &app,
            "settings-revoke-confirm",
            &["Revoke device?", "Go back", "Confirm revoke"],
            &[],
        );
        app.settings.section = Section::Computers;
        app.settings.overlay = Some(Overlay::Form(Box::new(crate::settings::add_form())));
        if let Some(Overlay::Form(form)) = app.settings.overlay.as_mut()
            && let Some(secret) = form.secret_mut(0)
        {
            for ch in ["XYZAB", "-", "12345"].join("").chars() {
                let _ = secret.push_for_test(ch);
            }
        }
        m7_shot(
            &app,
            "settings-add-computer",
            &["Add a computer", "Pairing code", "Add computer"],
            &[],
        );
        let password = ["hunter", "2", "-secret"].join("");
        app.settings.overlay = Some(Overlay::Form(Box::new(crate::settings::account_form(true))));
        if let Some(Overlay::Form(form)) = app.settings.overlay.as_mut()
            && let Some(secret) = form.secret_mut(3)
        {
            for ch in password.chars() {
                let _ = secret.push_for_test(ch);
            }
        }
        m7_shot(
            &app,
            "settings-account",
            &[
                "Sign in to Connect",
                "Password",
                "••••",
                "Email me news about zerohead",
                // Who sends the email and how to stop it, and the button still on the screen.
                "Resend",
                "confirm",
                "unsubscribe",
                "Sign in and link",
            ],
            &[password.as_str()],
        );
        // What the service answered is still on the screen under the longer form.
        if let Some(Overlay::Form(form)) = app.settings.overlay.as_mut() {
            form.error = Some("That email or password is not right.".into());
        }
        m7_shot(
            &app,
            "settings-account-refused",
            &["Sign in and link", "That email or password is not right."],
            &[password.as_str()],
        );
    }

    #[test]
    fn renders_the_switcher_and_the_computer_that_is_not_ready_at_80x24_and_120x40() {
        use crate::computers::{Phase, ProblemView};
        use crate::problems::{ProblemKind, problem_of};
        let mut app = m8_app();
        app.screen = Screen::Home;
        m7_shot(&app, "computers-sidebar", &["[C]"], &[]);
        app.computers.open_picker();
        m7_shot(
            &app,
            "computers-picker",
            &[
                "Switch computer",
                "This computer",
                "Home",
                "Add a computer",
                "Manage computers",
            ],
            &[],
        );
        app.computers.picker = None;
        app.computers.active = Some(zerohead_core::RemoteId::from("rem1"));
        app.computers.phase = Phase::Connecting("Home".into());
        m7_shot(
            &app,
            "computers-connecting",
            &["Connecting to Home", "Switch back"],
            &[],
        );
        app.computers.phase = Phase::Problem(Box::new(ProblemView {
            problem: problem_of(ProblemKind::Refused),
            name: "Home".into(),
            connect_device_id: Some("cdev1".into()),
        }));
        m7_shot(
            &app,
            "computers-refused",
            &[
                "Home",
                "refused",
                "zerohead connect allow cdev1",
                "Switch back",
            ],
            &["Try again"],
        );
        app.computers.phase = Phase::Problem(Box::new(ProblemView {
            problem: problem_of(ProblemKind::ComputerOffline),
            name: "Home".into(),
            connect_device_id: None,
        }));
        m7_shot(
            &app,
            "computers-offline",
            &["Your computer is offline", "r Try again"],
            &[],
        );
        // Nothing is shown while the switcher is hidden: no remembered computers, or level below 7.
        let mut quiet = m8_app();
        quiet.screen = Screen::Home;
        quiet.computers.remotes.clear();
        m7_shot(&quiet, "computers-hidden-no-remotes", &[], &["[C]"]);
        let mut old = m8_app();
        old.screen = Screen::Home;
        old.computers.local_api_level = 6;
        m7_shot(&old, "computers-hidden-below-7", &[], &["[C]"]);
    }

    // ---- Milestone 6b: Updates -------------------------------------------------------------

    fn update_app(change: impl FnOnce(&mut zerohead_core::update::UpdateStatus)) -> AppState {
        let mut app = m8_app();
        app.settings.section = crate::settings::Section::Updates;
        let mut status = crate::updates::sample::status();
        change(&mut status);
        app.settings.updates.data = Some(status);
        app
    }

    #[test]
    fn renders_the_updates_screen_in_every_state_at_80x24_and_120x40() {
        use zerohead_core::update::{UpdateMode, UpdatePhase};
        let waiting = |n| {
            update_app(|s| {
                s.phase = UpdatePhase::Waiting {
                    version: "0.2.0".into(),
                };
                s.runs_going = n;
            })
        };
        // The overview names it, at API level 8.
        let mut app = m8_app();
        m7_shot(
            &app,
            "updates-overview",
            &["Updates", "0.2.0 available"],
            &[],
        );
        app.settings.section = crate::settings::Section::Updates;
        m7_shot(
            &app,
            "updates-available",
            &[
                "0.2.0 is available.",
                "Mode",
                "Notify",
                "(current)",
                "c  Check now",
                "u  Update now",
            ],
            &[],
        );
        let up_to_date = update_app(|s| {
            s.available = None;
            s.result = Some("Up to date.".into());
            s.mode = UpdateMode::Auto;
            s.checked_at = Some(NOW_2026 - 2 * 3_600_000);
        });
        m7_shot(
            &up_to_date,
            "updates-up-to-date",
            &[
                "zerohead 0.1.4. Up to date, checked 2 hours ago.",
                "c  Check now",
            ],
            &["u  Update now"],
        );
        m7_shot(
            &waiting(1),
            "updates-waiting",
            &[
                "Updating to 0.2.0: waiting for 1 run to end.",
                "One moment.",
            ],
            &["u  Update now"],
        );
        m7_shot(
            &waiting(2),
            "updates-waiting-two",
            &["waiting for 2 runs to end."],
            &[],
        );
        m7_shot(
            &update_app(|s| {
                s.phase = UpdatePhase::Restarting {
                    version: "0.2.0".into(),
                }
            }),
            "updates-restarting",
            &["Restarting to finish the update to 0.2.0."],
            &[],
        );
        // A computer that never checked says so; it does not claim to be up to date.
        m7_shot(
            &update_app(|s| {
                s.available = None;
                s.checked_at = None;
                s.result = None;
            }),
            "updates-never-checked",
            &["zerohead 0.1.4. Not checked yet.", "c  Check now"],
            &["Up to date"],
        );
        m7_shot(
            &update_app(|s| {
                s.phase = UpdatePhase::Downloading {
                    version: "0.2.0".into(),
                }
            }),
            "updates-downloading",
            &["Downloading 0.2.0."],
            &[],
        );
        m7_shot(
            &update_app(|s| {
                s.running = "0.2.0".into();
                s.phase = UpdatePhase::Trial {
                    version: "0.2.0".into(),
                }
            }),
            "updates-trial",
            &["zerohead 0.2.0 has just started.", "Runs begin again"],
            &[],
        );
        m7_shot(
            &waiting(0),
            "updates-waiting-none",
            &["Updating to 0.2.0: no run is going, so it starts now."],
            &[],
        );
        m7_shot(
            &update_app(|s| {
                s.running = "0.2.0".into();
                s.available = None;
                s.result = Some("Updated to 0.2.0.".into());
                s.phase = UpdatePhase::Done {
                    version: "0.2.0".into(),
                };
            }),
            "updates-done",
            &["Updated to 0.2.0."],
            &["Updated to 0.2.0 on"],
        );
        // The computer sends when it ended: the date is in the device's time (UTC in a test).
        m7_shot(
            &update_app(|s| {
                s.running = "0.2.0".into();
                s.available = None;
                s.result = Some("Updated to 0.2.0.".into());
                s.finished_at = Some(NOW_2026 - 3_600_000);
                s.phase = UpdatePhase::Done {
                    version: "0.2.0".into(),
                };
            }),
            "updates-done-dated",
            &["Updated to 0.2.0 on 6 Dec."],
            &[],
        );
        m7_shot(
            &update_app(|s| {
                s.available = None;
                s.result = Some("0.2.0 did not start, so zerohead went back to 0.1.4.".into());
            }),
            "updates-went-back",
            &["0.2.0 did not start, so zerohead went back to 0.1.4."],
            &[],
        );
    }

    #[test]
    fn renders_update_changelog_in_settings_and_home_at_80x24_and_120x40() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use zerohead_core::update::{ReleaseNoteEntry, UpdatePhase};

        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);

        // Settings -> Updates with available_notes at API level 35, and sanitized popup.
        let mut app = update_app(|s| {
            s.available_notes = Some(vec![ReleaseNoteEntry {
                version: "0.2.0".into(),
                date: Some("2026-12-11".into()),
                notes: "- Added \x1b[31mred\x1b[0m fallback\x07\n- Fixed bug".into(),
            }]);
        });
        app.api_level = crate::updates::UPDATE_NOTES_API_LEVEL;
        m7_shot(
            &app,
            "updates-whats-new-row",
            &["w  What's new in 0.2.0", "w What's new"],
            &[],
        );

        app.handle_key(press(KeyCode::Char('w')));
        m7_shot(
            &app,
            "updates-whats-new-popup",
            &[
                "What's new in 0.2.0",
                "0.2.0 (2026-12-11)",
                "Added red fallback",
            ],
            &["\x1b["],
        );

        // Close popup, press 'u' to see confirmation preview.
        app.handle_key(press(KeyCode::Esc));
        app.handle_key(press(KeyCode::Char('u')));
        m7_shot(
            &app,
            "updates-confirm-preview",
            &[
                "Update zerohead to 0.2.0?",
                "What's new:",
                "Added red fallback",
            ],
            &[],
        );

        // Home post-update banner at level 35 (and hidden below level 35).
        let mut home = m8_app();
        home.screen = Screen::Home;
        home.api_level = crate::updates::UPDATE_NOTES_API_LEVEL;
        let mut post = crate::updates::sample::status();
        post.running = "0.2.0".into();
        post.available = None;
        post.phase = UpdatePhase::Done {
            version: "0.2.0".into(),
        };
        post.result = Some("Updated to 0.2.0.".into());
        post.whats_new_unseen = Some(true);
        post.installed_notes = Some(vec![ReleaseNoteEntry {
            version: "0.2.0".into(),
            date: Some("2026-12-11".into()),
            notes: "- Home release note".into(),
        }]);
        home.settings.updates.data = Some(post);
        m7_shot(
            &home,
            "home-whats-new-banner",
            &["Updated to 0.2.0.", "w What's new", "x Dismiss"],
            &[],
        );

        // Open Home popup with 'w', close with Esc.
        home.handle_key(press(KeyCode::Char('w')));
        m7_shot(
            &home,
            "home-whats-new-popup",
            &["What's new in 0.2.0", "Home release note"],
            &[],
        );
        home.handle_key(press(KeyCode::Esc));
        assert!(home.home_notes_popup.is_none());

        // Local 'x' asks the server to dismiss_notes.
        let action = home.handle_key(press(KeyCode::Char('x')));
        assert!(matches!(action, crate::state::KeyAction::Calls(_)));

        // Below level 35 Home banner stays hidden.
        home.api_level = 34;
        m7_shot(&home, "home-whats-new-hidden-34", &[], &["w What's new"]);
    }

    #[test]
    fn renders_updates_did_not_finish_cannot_and_confirm() {
        m7_shot(
            &update_app(|s| {
                s.available = None;
                s.result = Some("The update to 0.2.0 did not finish.".into());
            }),
            "updates-did-not-finish",
            &["The update to 0.2.0 did not finish."],
            &[],
        );
        m7_shot(
            &update_app(|s| {
                s.can_update = false;
                s.why_not = Some("zerohead is in a folder this user cannot change.".into());
            }),
            "updates-cannot",
            &[
                "zerohead is in a folder this user cannot change.",
                "c  Check now",
            ],
            &["u  Update now"],
        );
        // The confirmation.
        let mut confirm = update_app(|_| {});
        confirm.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('u'),
            crossterm::event::KeyModifiers::NONE,
        ));
        m7_shot(
            &confirm,
            "updates-confirm",
            &[
                "Update zerohead to 0.2.0?",
                "Go back",
                "Update now",
                "none is cut short",
            ],
            &[],
        );
        // A remembered computer: the state, and no buttons.
        let mut remote = update_app(|_| {});
        remote.computers.active = Some(zerohead_core::RemoteId::from("rem1"));
        m7_shot(
            &remote,
            "updates-remote",
            &["0.2.0 is available.", "Do this on the computer itself."],
            &["c  Check now", "u  Update now"],
        );
        // Below API level 8 nothing about updates is on the overview.
        let mut old = m8_app();
        old.api_level = 7;
        m7_shot(
            &old,
            "updates-level-7",
            &["Agent tools"],
            &["Updates", "available"],
        );
    }

    #[test]
    fn home_says_when_new_runs_are_held_and_only_then() {
        use zerohead_core::update::UpdatePhase;
        let held = |n| {
            let mut app = update_app(|s| {
                s.phase = UpdatePhase::Waiting {
                    version: "0.2.0".into(),
                };
                s.runs_going = n;
            });
            app.screen = Screen::Home;
            app
        };
        m7_shot(
            &held(1),
            "home-update-held-one",
            &["Holding new runs to update zerohead.", "1 run is still"],
            &[],
        );
        m7_shot(
            &held(3),
            "home-update-held-three",
            &["Holding new runs to update zerohead.", "3 runs are still"],
            &[],
        );
        // While zerohead restarts to update, and in the new version's first moments.
        let on_home = |phase: UpdatePhase| {
            let mut app = update_app(|s| {
                s.running = "0.2.0".into();
                s.phase = phase;
            });
            app.screen = Screen::Home;
            app
        };
        m7_shot(
            &on_home(UpdatePhase::Restarting {
                version: "0.2.0".into(),
            }),
            "home-update-restarting",
            &["Holding new runs while zerohead restarts to update."],
            &[],
        );
        m7_shot(
            &on_home(UpdatePhase::Trial {
                version: "0.2.0".into(),
            }),
            "home-update-trial",
            &["zerohead 0.2.0 has just started.", "New runs begin again"],
            &[],
        );
        // Not held (available, downloading, ready, done): no line.
        for quiet in [
            UpdatePhase::Checking,
            UpdatePhase::Downloading {
                version: "0.2.0".into(),
            },
            UpdatePhase::Ready {
                version: "0.2.0".into(),
            },
            UpdatePhase::Done {
                version: "0.2.0".into(),
            },
        ] {
            m7_shot(
                &on_home(quiet),
                "home-update-quiet-phase",
                &[],
                &["Holding new runs", "has just started"],
            );
        }
        let mut idle = update_app(|_| {});
        idle.screen = Screen::Home;
        m7_shot(&idle, "home-update-idle", &[], &["Holding new runs"]);
        // A computer of level 7 never loaded the state, so it says nothing.
        let mut old = m8_app();
        old.api_level = 7;
        old.settings.updates.data = None;
        old.screen = Screen::Home;
        m7_shot(&old, "home-update-level-7", &[], &["Holding new runs"]);
    }

    /// plan/12: the byline of an agent's instructions names their author after it is archived.
    #[test]
    fn an_instructions_byline_names_an_archived_author() {
        let mut app = sample_app();
        let mut cy = app.company_data.agents[0].clone();
        cy.id = AgentId::from("a3");
        cy.name = "Cy".into();
        cy.archived_at = Some(1_796_126_400_000);
        app.company_data.archived_agents = vec![cy];
        app.company_data.agents[0].instructions = "Check memory before editing.".into();
        app.company_data.agents[0].instructions_author =
            Some(zerohead_core::Actor::Agent(AgentId::from("a3")));
        // 2026-12-02 10:00:00 UTC
        app.company_data.agents[0].instructions_updated_at = Some(1_796_205_600_000);
        app.screen = Screen::Team;
        app.team.open_agent = Some("a1".into());
        let text = render_text(&app, 120, 40, ColorMode::TrueColor);
        assert!(text.contains("Written by Cy on 2 December 2026"), "{text}");
    }

    /// plan/12: a past record keeps a retired agent's name, "Bo, deleted" once it is deleted.
    /// Costs, budget incidents, a connector's grants and calls, Home and a task's Details.
    #[test]
    fn retired_agents_keep_their_names_on_every_record() {
        use crate::browse::{DetailsDraft, DetailsFocus, Overlay};
        use crate::connectors::CallLog;
        use crate::spending::SpendTab;
        use crate::state::as_deleted;
        use zerohead_core::connectors::{
            ConnectorCall, ConnectorCallStatus, ConnectorGrant, ConnectorGrantScope,
        };
        use zerohead_core::governance::{
            BudgetIncident, BudgetIncidentKind, BudgetScope, CostSummaryRow,
        };
        use zerohead_core::{Actor, TaskId, TaskKind, TaskPriority, TaskStatus};
        use zerohead_core::{BudgetId, ConnectorCallId, ConnectorId, IncidentId};

        let mut app = sample_app();
        app.api_level = crate::team::ARCHIVE_API_LEVEL;
        // Ada is archived and Bo deleted: neither is on the team any more.
        let mut ada = app.company_data.agents.remove(0);
        ada.status = AgentStatus::Paused;
        ada.archived_at = Some(NOW_2026 - 86_400_000);
        let mut bo = ada.clone();
        bo.id = AgentId::from("a2");
        bo.name = "Bo".into();
        bo.deleted_at = Some(NOW_2026 - 3_600_000);
        app.company_data.archived_agents = vec![ada];
        app.company_data.deleted_agents = vec![as_deleted(bo)];
        app.company_data.approvals.clear();

        // Home: the archived agent's failed run, not yet seen.
        let mut failed = app.company_data.runs.remove(0);
        failed.id = RunId::from("r-fail");
        failed.status = RunStatus::Failed;
        failed.finished_at = Some(NOW_2026 - 60_000);
        app.company_data.runs = vec![failed.clone()];
        app.company_data.unseen_failed = vec![failed];
        m7_shot(&app, "retired-home", &["Ada's run failed."], &["An agent"]);

        // Spending: costs by agent, and incidents of both.
        app.screen = Screen::Spending;
        let cost = |agent: &str| CostSummaryRow {
            agent_id: Some(AgentId::from(agent)),
            day: None,
            cost_e7: 10_000_000,
            estimated_cost_e7: 0,
            unpriced_input_tokens: 0,
            unpriced_output_tokens: 0,
        };
        app.spending.incidents = vec![BudgetIncident {
            id: IncidentId::from("i1"),
            budget_id: BudgetId::from("b2"),
            budget_scope: BudgetScope::Agent,
            budget_agent_id: Some(AgentId::from("a2")),
            budget_team_id: None,
            agent_id: Some(AgentId::from("a1")),
            kind: BudgetIncidentKind::Blocked,
            month: "2026-12".into(),
            spend_e7: 100_000_000,
            limit_e7: 100_000_000,
            reservation_e7: 5_000_000,
            created_at: NOW_2026 - 7_200_000,
        }];
        app.spending.incidents_loaded = true;
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(big.contains("Bo, deleted's budget"), "{big}");
        assert!(big.contains("Ada held"), "{big}");
        app.spending.tab = SpendTab::Costs;
        app.spending.costs_for = Some(app.spending.period);
        app.spending.by_agent = vec![cost("a1"), cost("a2")];
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(big.contains("Ada"), "{big}");
        assert!(big.contains("Bo, deleted"), "{big}");
        assert!(
            !big.contains("Agent a1") && !big.contains("Agent a2"),
            "{big}"
        );

        // Connectors: the archived agent's inert grant, and the deleted agent's call.
        app.screen = Screen::Connectors;
        app.connectors.list = Some(vec![m7_connector("k1", "GitHub")]);
        app.connectors.grants = Some(vec![ConnectorGrant {
            agent_id: AgentId::from("a1"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        }]);
        app.connectors.open = Some(ConnectorId::from("k1"));
        app.connectors.calls.insert(
            ConnectorId::from("k1"),
            CallLog {
                items: vec![ConnectorCall {
                    id: ConnectorCallId::from("c1"),
                    run_id: None,
                    agent_id: AgentId::from("a2"),
                    exposed_name: "x_github_list_issues".into(),
                    connector_id: Some(ConnectorId::from("k1")),
                    tool: Some("list_issues".into()),
                    started_at: NOW_2026 - 120_000,
                    duration_ms: 90,
                    status: ConnectorCallStatus::Ok,
                    detail: None,
                    approved: false,
                    approval_id: None,
                    arguments_digest: "d".into(),
                    arguments_summary: "state: open".into(),
                    result_summary: None,
                    result_bytes: None,
                    created_at: NOW_2026 - 120_000,
                }],
                next: None,
                loaded: true,
                loading: false,
                error: None,
            },
        );
        let big = render_text_at(&app, 120, 40, NOW_2026);
        assert!(big.contains("Ada"), "{big}");
        assert!(big.contains("Bo, deleted"), "{big}");

        // A finished task's Details: the assignee is the deleted agent, named.
        app.screen = Screen::Tasks;
        let task_id = TaskId::from("t-old");
        app.company_data.tasks = vec![Task {
            id: task_id.clone(),
            number: 3,
            title: "Write the old notes".into(),
            description: String::new(),
            status: TaskStatus::Done,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a2")),
            assignee_team_id: None,
            asked_agent_id: None,
            checkout_run_id: None,
            parent_task_id: None,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            status_version: 1,
            created_by: Actor::User,
            created_at: 1_000,
            updated_at: 1_000,
            invoked_skill_path: None,
            invocation: None,
        }];
        app.browse.open_id = Some(task_id.to_string());
        app.browse.overlay = Some(Overlay::Details(DetailsDraft {
            task_id,
            title: "Write the old notes".into(),
            description: String::new(),
            status: TaskStatus::Done,
            priority: TaskPriority::Medium,
            assignee_id: Some(AgentId::from("a2")),
            team_id: None,
            project_id: None,
            parent_id: None,
            blocked_by: vec![],
            blocker_at: 0,
            model_override: None,
            effort_override: None,
            focus: DetailsFocus::Save,
            submitting: false,
            held: false,
            error: None,
        }));
        let big = render_text_at(&app, 120, 40, NOW_2026);
        let assignee = big
            .lines()
            .find(|line| line.contains("Assignee"))
            .unwrap_or_default();
        assert!(assignee.contains("Bo, deleted"), "{big}");
    }

    #[test]
    fn more_overlay_shows_h_chat_at_api_42_and_hides_at_41() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            companies: vec![Company {
                id: CompanyId::from("c1"),
                name: "Acme".into(),
                created_at: 1,
                updated_at: 1,
            }],
            active_company_id: Some(CompanyId::from("c1")),
            more_open: true,
            ..AppState::default()
        };

        app.api_level = 42;
        let at_42 = render_text_at(&app, 100, 30, NOW_2026);
        assert!(
            at_42.contains("H Chat"),
            "expected `H Chat` to be visible in More overlay at API 42:\n{at_42}"
        );

        app.api_level = 41;
        let at_41 = render_text_at(&app, 100, 30, NOW_2026);
        assert!(
            !at_41.contains("H Chat"),
            "expected `H Chat` to be hidden in More overlay at API 41:\n{at_41}"
        );
    }
}
