//! Runs and Approvals. Words match the app. Water is only the running mark.

use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::governance::ApprovalStatus;
use zerohead_core::{Agent, Approval, Run, RunStatus};

use crate::actions::EXTERNAL_ONCE_ONLY;
use crate::follow::{self, CancelConfirm};
use crate::screens;
use crate::state::{AppState, ConnectionStatus, Screen, clock_time};
use crate::theme::Palette;
use crate::what_happened::{self, ConnectorName, Part, SayContext, Step, StepTone};

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if app.screen == Screen::Approvals {
        render_approvals(frame, area, app, palette);
    } else {
        render_runs(frame, area, app, now_ms, palette);
    }
    if let Some(confirm) = &app.follow.cancel {
        render_cancel(frame, confirm, palette);
    }
}

pub fn keybar(app: &AppState) -> String {
    if app.follow.cancel.is_some() {
        return "Tab Move  Enter Confirm  Esc Go back".into();
    }
    if app.screen == Screen::Runs {
        if app.follow.open_run.is_some() {
            let running = open_run(app).is_some_and(|run| run.status == RunStatus::Running);
            if running {
                "g Raw log  s All  x Cancel run  Esc Back".into()
            } else {
                "g Raw log  s All  Esc Back".into()
            }
        } else {
            "f Status  F Agent and task  Enter Open  j/k Move".into()
        }
    } else if open_approval(app).is_some_and(|approval| approval.status == ApprovalStatus::Pending)
    {
        "a Approve  d Reject  Esc Back".into()
    } else if app.follow.open_approval.is_some() {
        "Esc Back".into()
    } else {
        "a Approve  d Reject  Enter Open  j/k Move".into()
    }
}

fn render_runs(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if let Some(run) = open_run(app) {
        render_run(frame, area, app, run, now_ms, palette);
        return;
    }
    let mut lines = Vec::new();
    if !app.company_data.loaded {
        if matches!(app.connection, ConnectionStatus::Connected) {
            lines.push(bold("One moment.", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line("Loading runs.", palette));
        } else {
            lines.push(bold("Runs", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "Not connected to zerohead yet, so there is nothing to show.",
                palette,
            ));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }
    let shown = shown_runs(app);
    let n = shown.len();
    let word = if n == 1 { "run" } else { "runs" };
    lines.push(bold("Runs", palette));
    lines.push(muted_line(format!("{n} recent {word}"), palette));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));
    lines.push(filter_line(app, palette));
    if app.follow.extra_open {
        lines.push(extra_line(app, palette));
    }
    lines.push(Line::raw(""));
    if shown.is_empty() {
        let empty = if app.company_data.runs.is_empty() {
            "No runs yet"
        } else {
            "No matching runs"
        };
        lines.push(muted_line(empty, palette));
        paint(frame, area, lines, 0, palette);
        return;
    }
    let header = lines.len();
    let selected_index = app.follow.run_index.min(shown.len() - 1);
    for (index, run) in shown.iter().enumerate() {
        lines.extend(run_row(app, run, index == selected_index, palette));
    }
    let row_at = header + selected_index.saturating_mul(2);
    paint(frame, area, lines, into_view(row_at, area.height), palette);
}

fn render_run(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    run: &Run,
    now_ms: i64,
    palette: &Palette,
) {
    let agent = agent_of(app, &run.agent_id);
    let name = agent.map(|item| item.name.as_str()).unwrap_or("An agent");
    let mut lines = vec![
        bold("Runs", palette),
        Line::raw(""),
        status_line(run.status, palette),
        text_line(name, palette),
        muted_line(task_words(app, run), palette),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));
    if app.follow.raw {
        lines.push(text_line("Raw log", palette));
        match app.company_data.run_logs.get(&run.id) {
            Some(entries) if !entries.is_empty() => {
                for entry in entries {
                    lines.push(text_line(screens::raw_entry(entry), palette));
                }
            }
            _ => lines.push(muted_line("The raw log is not loaded yet.", palette)),
        }
    } else {
        let entries = app.company_data.run_logs.get(&run.id).map(Vec::as_slice);
        let pages = &app.company_data.memory_pages;
        let page_title = |path: &str| -> Option<String> {
            let page = pages.iter().find(|page| page.path == path)?;
            let title = page.title.trim();
            (!title.is_empty()).then(|| title.to_owned())
        };
        let project_path = run.task_id.as_ref().and_then(|task_id| {
            let task = app
                .company_data
                .tasks
                .iter()
                .find(|task| &task.id == task_id)?;
            app.company_data
                .projects
                .iter()
                .find(|project| Some(&project.id) == task.project_id.as_ref())
                .map(|project| project.path.clone())
        });
        let context = SayContext {
            adapter: None,
            connectors: connector_names(app),
            page_title: Some(&page_title),
            project_path,
        };
        let steps = what_happened::run_page_steps(
            run,
            name,
            agent.map(|item| item.adapter),
            entries,
            &context,
        );
        for step in &steps {
            lines.push(step_line(
                step,
                now_ms,
                &app.local_zone,
                app.follow.show_full,
                palette,
            ));
        }
    }
    paint_log(frame, area, lines, app, palette);
}

fn render_cancel(frame: &mut Frame, confirm: &CancelConfirm, palette: &Palette) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(62);
    let height = 9.min(area.height);
    let popup = centered(width, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Cancel this run? ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        bold("Cancel this run?", palette),
        muted_line(
            "This stops the run. It will not start again on its own.",
            palette,
        ),
        Line::raw(""),
    ];
    if let Some(error) = confirm.error.as_deref() {
        lines.push(text_line(format!("▲ {error}"), palette));
    } else if confirm.submitting {
        lines.push(muted_line("Cancelling…", palette));
    }
    lines.push(Line::from(vec![
        button("Go back", !confirm.focus_confirm, palette),
        Span::raw("  "),
        button("Cancel run", confirm.focus_confirm, palette),
    ]));
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

fn render_approvals(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    if let Some(approval) = open_approval(app) {
        render_approval(frame, area, app, approval, palette);
        return;
    }
    let mut lines = Vec::new();
    if !app.company_data.loaded {
        if matches!(app.connection, ConnectionStatus::Connected) {
            lines.push(bold("One moment.", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line("Loading approvals.", palette));
        } else {
            lines.push(bold("Approvals", palette));
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "Not connected to zerohead yet, so there is nothing to show.",
                palette,
            ));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }
    lines.push(bold("Approvals", palette));
    lines.push(muted_line(
        "Agents ask here before doing something you want to decide yourself.",
        palette,
    ));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(notice, palette));
    }
    lines.push(Line::raw(""));
    let rows = approval_rows(app);
    lines.push(bold("Waiting for you", palette));
    let pending: Vec<_> = rows.iter().filter(|row| row.pending).collect();
    if pending.is_empty() {
        lines.push(muted_line("Nothing is waiting for you.", palette));
    }
    let selected_index = if rows.is_empty() {
        0
    } else {
        app.follow.approval_index.min(rows.len() - 1)
    };
    let mut seen = 0usize;
    let mut selected_at = 0usize;
    for row in pending {
        if seen == selected_index {
            selected_at = lines.len();
        }
        lines.push(approval_line(
            app,
            row.approval,
            true,
            seen == selected_index,
            palette,
        ));
        seen += 1;
    }
    lines.push(Line::raw(""));
    lines.push(bold("Decided", palette));
    let words = follow::decided_words(
        app.company_data.decided.as_deref(),
        app.company_data.decided_failed,
    );
    if !words.is_empty() {
        lines.push(muted_line(words, palette));
    }
    for row in rows.iter().filter(|row| !row.pending) {
        if seen == selected_index {
            selected_at = lines.len();
        }
        lines.push(approval_line(
            app,
            row.approval,
            false,
            seen == selected_index,
            palette,
        ));
        seen += 1;
    }
    let scroll = if rows.is_empty() {
        0
    } else {
        into_view(selected_at, area.height)
    };
    paint(frame, area, lines, scroll, palette);
}

fn render_approval(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    approval: &Approval,
    palette: &Palette,
) {
    let name = agent_name(app, approval.agent_id.as_str());
    let mut lines = vec![
        bold("Approvals", palette),
        Line::raw(""),
        text_line(approval.kind.clone(), palette),
        approval_status_line(app, approval, palette),
        bold(&approval.title, palette),
        text_line(name, palette),
    ];
    if let Some(task_id) = approval.task_id.as_ref() {
        let label = app
            .company_data
            .tasks
            .iter()
            .find(|task| &task.id == task_id)
            .map(|task| format!("#{} {}", task.number, task.title))
            .unwrap_or_else(|| format!("Task {}", short_id(task_id.as_str())));
        lines.push(muted_line(label, palette));
    }
    lines.push(muted_line("The run that asked", palette));
    lines.push(Line::raw(""));
    if let Some(external) = &approval.external {
        lines.push(text_line(
            format!("Calls {} on {}.", external.tool, external.connector_name),
            palette,
        ));
        lines.push(text_line(external.arguments_summary.clone(), palette));
        lines.push(text_line(EXTERNAL_ONCE_ONLY, palette));
    } else if let Some(hire) = &approval.hire {
        for line in crate::actions::hire_approval_words(hire).split('\n') {
            lines.push(text_line(line, palette));
        }
    } else if let Some(gone) = &approval.delete {
        lines.push(text_line(crate::actions::delete_words(gone), palette));
        lines.push(text_line(
            format!("Why: {}", approval.details.trim()),
            palette,
        ));
    } else if approval.details.trim().is_empty() {
        lines.push(muted_line("The agent gave no details.", palette));
    } else {
        lines.push(text_line("Details written by the agent", palette));
        lines.push(text_line(approval.details.clone(), palette));
    }
    if approval.status != ApprovalStatus::Pending {
        if let Some(reason) = approval
            .reason
            .as_deref()
            .filter(|reason| !reason.trim().is_empty())
        {
            lines.push(muted_line(format!("Reason: {reason}"), palette));
        } else {
            lines.push(muted_line("No reason given.", palette));
        }
    }
    paint_log(frame, area, lines, app, palette);
}

fn run_row(app: &AppState, run: &Run, selected: bool, palette: &Palette) -> Vec<Line<'static>> {
    let style = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mut spans = Vec::new();
    match run.status {
        RunStatus::Running => spans.push(Span::styled("● ", water(palette))),
        RunStatus::Failed => spans.push(Span::styled("▲ ", text_style(palette))),
        _ => {}
    }
    spans.push(Span::styled(
        format!(
            "{}  {}  {}",
            run_status_word(run.status),
            agent_name(app, run.agent_id.as_str()),
            task_words(app, run)
        ),
        style,
    ));
    let detail = run
        .error
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .or(run
            .result_text
            .as_deref()
            .filter(|text| !text.trim().is_empty()))
        .unwrap_or("");
    vec![
        Line::from(spans),
        if detail.is_empty() {
            Line::raw("")
        } else {
            muted_line(detail, palette)
        },
    ]
}

fn approval_line(
    app: &AppState,
    approval: &Approval,
    pending: bool,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let style = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let name = agent_name(app, approval.agent_id.as_str());
    let text = if pending {
        format!("{name}  {}  {}", approval.kind, approval.title)
    } else {
        let actor = approval.decided_by.as_deref().unwrap_or("system");
        let reason = approval
            .reason
            .as_deref()
            .filter(|reason| !reason.trim().is_empty())
            .map(|reason| format!(" · {reason}"))
            .unwrap_or_default();
        format!(
            "{} by {}  {}  {} · {}{reason}",
            status_name(approval.status),
            actor_words(actor, app),
            approval.title,
            name,
            approval.kind
        )
    };
    Line::from(Span::styled(text, style))
}

fn status_line(status: RunStatus, palette: &Palette) -> Line<'static> {
    let mut spans = Vec::new();
    match status {
        RunStatus::Running => spans.push(Span::styled("● ", water(palette))),
        RunStatus::Failed => spans.push(Span::styled("▲ ", text_style(palette))),
        _ => {}
    }
    spans.push(Span::styled(
        run_status_word(status),
        text_style(palette).add_modifier(Modifier::BOLD),
    ));
    Line::from(spans)
}

fn approval_status_line(app: &AppState, approval: &Approval, palette: &Palette) -> Line<'static> {
    if approval.status == ApprovalStatus::Pending {
        return Line::from(Span::styled("Waiting for you", amber(palette)));
    }
    let actor = approval.decided_by.as_deref().unwrap_or("system");
    text_line(
        format!(
            "{} by {}",
            status_name(approval.status),
            actor_words(actor, app)
        ),
        palette,
    )
}

fn filter_line(app: &AppState, palette: &Palette) -> Line<'static> {
    text_line(
        format!("Status {}", follow::status_word(app.follow.run_status)),
        palette,
    )
}

fn extra_line(app: &AppState, palette: &Palette) -> Line<'static> {
    let agents = follow::agent_choices(&app.company_data.agents);
    let tasks = follow::task_choices(&app.company_data.tasks);
    let agent = choice_label(&agents, app.follow.run_agent);
    let task = choice_label(&tasks, app.follow.run_task);
    let mut spans = Vec::new();
    push_choice(
        &mut spans,
        "Agent",
        agent,
        app.follow.extra_field == 0,
        palette,
    );
    spans.push(Span::raw("  "));
    push_choice(
        &mut spans,
        "Task",
        task,
        app.follow.extra_field == 1,
        palette,
    );
    Line::from(spans)
}

fn push_choice(
    spans: &mut Vec<Span<'static>>,
    label: &str,
    value: &str,
    current: bool,
    palette: &Palette,
) {
    let style = if current {
        text_style(palette).add_modifier(Modifier::REVERSED)
    } else {
        muted(palette)
    };
    spans.push(Span::styled(format!("{label} {value}"), style));
}

fn step_line(
    step: &Step,
    now_ms: i64,
    zone: &TimeZone,
    show_full: bool,
    palette: &Palette,
) -> Line<'static> {
    let when = match step.at {
        Some(ms) => clock_time(ms, now_ms, zone),
        None => "now".into(),
    };
    let mut spans = vec![Span::styled(format!("{when}  "), muted(palette))];
    match step.tone {
        StepTone::Live => spans.push(Span::styled("● ", water(palette))),
        StepTone::Failed => spans.push(Span::styled("▲ ", text_style(palette))),
        StepTone::You | StepTone::Plain => {}
    }
    let body = if step.tone == StepTone::You {
        amber(palette)
    } else {
        text_style(palette)
    };
    if show_full && let Some(full) = step.full.as_ref() {
        spans.push(Span::styled(full.clone(), body));
        spans.push(Span::styled(" Show less", muted(palette)));
    } else {
        for part in &step.parts {
            let (text, strong) = match part {
                Part::Strong(text) => (text.clone(), true),
                Part::Text(text) | Part::Code(text) => (text.clone(), false),
                Part::Page { title, .. } => (title.clone(), true),
            };
            let style = if strong {
                body.add_modifier(Modifier::BOLD)
            } else {
                body
            };
            spans.push(Span::styled(text, style));
        }
        if step.full.is_some() {
            spans.push(Span::styled(" Show all", muted(palette)));
        }
    }
    Line::from(spans)
}

fn shown_runs(app: &AppState) -> Vec<&Run> {
    let Some(company_id) = app.active_company_id.as_ref() else {
        return Vec::new();
    };
    let view = follow::RunView {
        company_id,
        api_level: app.api_level,
        connected: matches!(app.connection, ConnectionStatus::Connected),
        runs: &app.company_data.runs,
        unseen_failed: &app.company_data.unseen_failed,
        tasks: &app.company_data.tasks,
        agents: &app.company_data.agents,
        approvals: &app.company_data.approvals,
        decided: app.company_data.decided.as_deref(),
        decided_failed: app.company_data.decided_failed,
        run_logs: &app.company_data.run_logs,
    };
    follow::runs_shown(&app.follow, &view)
}

fn approval_rows(app: &AppState) -> Vec<follow::ApprovalRow<'_>> {
    let Some(company_id) = app.active_company_id.as_ref() else {
        return Vec::new();
    };
    let view = follow::RunView {
        company_id,
        api_level: app.api_level,
        connected: matches!(app.connection, ConnectionStatus::Connected),
        runs: &app.company_data.runs,
        unseen_failed: &app.company_data.unseen_failed,
        tasks: &app.company_data.tasks,
        agents: &app.company_data.agents,
        approvals: &app.company_data.approvals,
        decided: app.company_data.decided.as_deref(),
        decided_failed: app.company_data.decided_failed,
        run_logs: &app.company_data.run_logs,
    };
    follow::approval_rows(&view)
}

fn open_run(app: &AppState) -> Option<&Run> {
    let id = app.follow.open_run.as_deref()?;
    app.company_data
        .runs
        .iter()
        .chain(app.company_data.unseen_failed.iter())
        .find(|run| run.id.as_str() == id)
}

fn open_approval(app: &AppState) -> Option<&Approval> {
    let id = app.follow.open_approval.as_deref()?;
    app.company_data
        .approvals
        .iter()
        .find(|approval| approval.id.as_str() == id)
        .or_else(|| {
            app.company_data
                .decided
                .as_ref()
                .and_then(|list| list.iter().find(|approval| approval.id.as_str() == id))
        })
}

fn task_words(app: &AppState, run: &Run) -> String {
    let Some(task_id) = run.task_id.as_ref() else {
        return "General wakeup".into();
    };
    app.company_data
        .tasks
        .iter()
        .find(|task| &task.id == task_id)
        .map(|task| format!("#{} {}", task.number, task.title))
        .unwrap_or_else(|| format!("Task {}", short_id(task_id.as_str())))
}

fn agent_of<'a>(app: &'a AppState, id: &zerohead_core::AgentId) -> Option<&'a Agent> {
    app.company_data.known().find(|agent| &agent.id == id)
}

fn agent_name(app: &AppState, id: &str) -> String {
    app.company_data
        .known()
        .find(|agent| agent.id.as_str() == id)
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "An agent".into())
}

fn actor_words(actor: &str, app: &AppState) -> String {
    if actor == "user" {
        return "You".into();
    }
    if actor == "system" {
        return "System".into();
    }
    if let Some(id) = actor.strip_prefix("agent:") {
        return agent_name(app, id);
    }
    actor.to_owned()
}

fn connector_names(app: &AppState) -> Vec<ConnectorName> {
    app.company_data
        .connectors
        .iter()
        .map(|item| ConnectorName {
            slug: item.slug.clone(),
            name: item.name.clone(),
        })
        .collect()
}

fn status_name(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "Waiting for you",
        ApprovalStatus::Approved => "Approved",
        ApprovalStatus::Rejected => "Rejected",
    }
}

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

fn choice_label<T>(choices: &[(Option<T>, String)], index: usize) -> &str {
    choices
        .get(index)
        .map(|(_, label)| label.as_str())
        .unwrap_or("Any")
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn into_view(row: usize, height: u16) -> u16 {
    let height = usize::from(height);
    if height == 0 || row + 1 < height {
        0
    } else {
        u16::try_from(row + 2 - height).unwrap_or(u16::MAX)
    }
}

fn button(label: &str, on: bool, palette: &Palette) -> Span<'static> {
    if on {
        Span::styled(
            format!("[{label}]"),
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
    } else {
        Span::styled(format!(" {label} "), muted(palette))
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
    Line::from(Span::styled(text.into(), muted(palette)))
}

fn text_style(palette: &Palette) -> Style {
    Style::default().fg(palette.text)
}

fn muted(palette: &Palette) -> Style {
    Style::default().fg(palette.text_muted)
}

fn amber(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(palette.light)
    }
}

fn water(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.water)
    }
}

fn paint(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>, scroll: u16, palette: &Palette) {
    paint_on(frame, area, lines, scroll, palette.page_bg);
}

fn paint_log(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    app: &AppState,
    palette: &Palette,
) {
    let visual_lines = screens::wrapped_line_count(&lines, area.width);
    let offset = crate::state::log_offset(app, visual_lines, area.height);
    paint(frame, area, lines, offset, palette);
}

fn paint_on(frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>, scroll: u16, bg: Color) {
    let paragraph = Paragraph::new(lines)
        .style(Style::default().bg(bg))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(paragraph, area);
}

fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

fn inset(area: Rect) -> Rect {
    Rect::new(
        area.x + 1,
        area.y,
        area.width.saturating_sub(2),
        area.height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohead_core::AdapterKind;
    use zerohead_core::governance::HireRequest;

    fn hire_approval() -> Approval {
        Approval {
            id: "ap-hire".into(),
            kind: "hire_agent".into(),
            title: "Hire Bo".into(),
            details: "Name: Bo".into(),
            agent_id: "ada".into(),
            run_id: "run-1".into(),
            task_id: None,
            blocked_task: false,
            status: ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            reason: None,
            external: None,
            hire: Some(HireRequest {
                project_ids: Vec::new(),
                default_project_id: None,
                name: "Bo".into(),
                title: "Tester".into(),
                adapter: AdapterKind::ClaudeCode,
                model: Some("opus".into()),
                adapter_config: Some(
                    serde_json::json!({"model": "opus", "permission_mode": "acceptEdits"}),
                ),
                heartbeat_interval_s: Some(300),
                trust: Some(zerohead_core::AgentTrust::Low),
                can_edit_own_instructions: Some(true),
                use_all_connectors: Some(false),
                team_id: None,
                team_name: None,
                instructions: "Line one.\nLine two.\nLine three.".into(),
                reason: "Need tests.".into(),
                agent_id: None,
                fallback_mode: None,
                fallback_chain: Vec::new(),
                workspace_mode: None,
                paused: None,
            }),
            delete: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn hire_approval_renders_line_by_line_and_scrolls_accurately() {
        let approval = hire_approval();
        let mut app = AppState {
            screen: Screen::Approvals,
            ..AppState::default()
        };
        app.follow.open_approval = Some(approval.id.to_string());
        app.company_data.approvals = vec![approval];
        let palette = Palette::for_state(crate::theme::ColorMode::Plain, None);

        let backend = TestBackend::new(60, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &app, 1000, &palette);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered_rows: Vec<String> = (0..24)
            .map(|y| {
                (0..60)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect();
        let name_row = rendered_rows
            .iter()
            .position(|r| r == "Name: Bo")
            .expect("Name: Bo on its own row");
        let role_row = rendered_rows
            .iter()
            .position(|r| r == "Role: Tester")
            .expect("Role: Tester on its own row");
        let tool_row = rendered_rows
            .iter()
            .position(|r| r == "Tool: Claude Code, model opus")
            .expect("Tool on its own row");
        assert_eq!(role_row, name_row + 1);
        assert_eq!(tool_row, role_row + 1);

        // With a short viewport and scroll > 0, later lines become visible and scroll_rows is accurate.
        app.tail_follow = false;
        app.scroll = 15;
        let small_backend = TestBackend::new(60, 10);
        let mut small_terminal = Terminal::new(small_backend).unwrap();
        small_terminal
            .draw(|frame| {
                render(frame, frame.area(), &app, 1000, &palette);
            })
            .unwrap();
        let small_buf = small_terminal.backend().buffer();
        let small_text: String = (0..10)
            .map(|y| {
                (0..60)
                    .map(|x| small_buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            app.scroll_rows.get() > 8,
            "expected multi-line scroll_rows > 8, got {}",
            app.scroll_rows.get()
        );
        assert!(
            small_text.contains("Line three."),
            "scrolling did not reach bottom lines:\n{small_text}"
        );
    }
}
