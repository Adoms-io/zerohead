//! Tasks list and one task. The sentences come from `what_happened` and `tasks_model`.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::governance::ApprovalStatus;
use zerohead_core::{
    Agent, Approval, Project, Run, RunEvent, RunLogEntry, RunStatus, Task, TaskId, TaskPriority,
};

use crate::actions::{task_priority_label, task_status_label};
use crate::browse::{self, Browse, DetailsDraft, DetailsFocus, ExtraField, Overlay, RunNowConfirm};
use crate::state::{AppState, ConnectionStatus, as_sentence};
use crate::tasks_model::{
    self, NO_PROJECT, StateTone, TaskFilter, TaskStateFacts, UNASSIGNED, task_cost_words,
    task_state,
};
use crate::theme::Palette;
use crate::what_happened::{
    self, Part, RunInput, SayContext, Step, StepTone, WhatHappenedInput, redact_line,
};

const TASK_COSTS_API_LEVEL: u32 = 3;

pub fn render_tasks(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let task_id = app
        .browse
        .open_id
        .as_deref()
        .and_then(|id| {
            app.company_data
                .tasks
                .iter()
                .find(|task| task.id.as_str() == id)
        })
        .map(|task| task.id.clone());
    if let Some(task_id) = task_id {
        render_detail(frame, area, app, &task_id, now_ms, palette);
    } else {
        render_list(frame, area, app, now_ms, palette);
    }
    if let Some(overlay) = &app.browse.overlay {
        render_overlay(frame, app, overlay, palette);
    }
}

pub fn tasks_keybar(app: &AppState) -> String {
    if let Some(overlay) = &app.browse.overlay {
        return match overlay {
            Overlay::RunNow(_) => "Tab Move  Enter Confirm  Esc Cancel".into(),
            Overlay::Details(_) => {
                "Tab Move  ←→ Change  Space Blocker  Enter Save  R Run now  Esc Close".into()
            }
        };
    }
    if app.browse.open_id.is_some() {
        if app.browse.comment_armed {
            "Enter Send  Esc Close the box  Type the comment".into()
        } else {
            "w Comment  d Details  a Approve  l Look  g Log  i Files  n Sub-task  Esc Back".into()
        }
    } else {
        "f Filter  F More filters  n New task  Enter Open  j/k Move".into()
    }
}

fn render_list(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    let connected = matches!(app.connection, ConnectionStatus::Connected);
    let mut lines = Vec::new();
    if !app.company_data.loaded {
        if connected {
            lines.push(styled(
                "One moment.",
                text_style(palette).add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::raw(""));
            lines.push(styled("Loading your tasks.", muted(palette)));
        } else {
            lines.push(styled(
                "Tasks",
                text_style(palette).add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::raw(""));
            lines.push(styled(
                "Not connected to zerohead yet, so there is nothing to show.",
                muted(palette),
            ));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let Some(view) = task_view(app) else {
        paint(frame, area, lines, 0, palette);
        return;
    };
    let board = browse::task_board(&app.browse, &view, now_ms, &app.local_zone);
    let sentence = &board.sentence;
    let mut title = vec![Span::styled(
        sentence.before.clone(),
        text_style(palette).add_modifier(Modifier::BOLD),
    )];
    if !sentence.underlined.is_empty() {
        title.push(Span::styled(
            sentence.underlined.clone(),
            amber(palette).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ));
    }
    title.push(Span::styled(
        sentence.after.clone(),
        text_style(palette).add_modifier(Modifier::BOLD),
    ));
    lines.push(Line::from(title));
    if !sentence.sub.is_empty() {
        lines.push(styled(sentence.sub.clone(), muted(palette)));
    }
    if app.api_level >= TASK_COSTS_API_LEVEL && app.company_data.task_costs.is_none() {
        lines.push(styled("Costs could not be loaded.", muted(palette)));
    }
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(styled(notice.to_owned(), text_style(palette)));
    }
    lines.push(Line::raw(""));
    lines.push(filter_line(&app.browse, palette));
    if app.browse.extra_open || app.browse.extra.is_active() {
        lines.push(extra_line(app, palette));
    }
    lines.push(Line::raw(""));

    if board.shown.is_empty() {
        lines.push(styled(app.browse.filter.empty_words(), muted(palette)));
        paint(frame, area, lines, 0, palette);
        return;
    }

    let header = lines.len();
    for (index, task) in board.shown.iter().enumerate() {
        let selected = index == app.browse.index;
        lines.extend(task_row(app, task, &board, now_ms, selected, palette));
    }
    let height = area.height as usize;
    let row_at = header + app.browse.index.saturating_mul(2);
    let scroll = if height > 0 && row_at + 1 >= height {
        u16::try_from(row_at + 2 - height).unwrap_or(u16::MAX)
    } else {
        0
    };
    paint(frame, area, lines, scroll, palette);
}

fn task_row<'a>(
    app: &'a AppState,
    task: &'a Task,
    board: &browse::TaskBoard<'a>,
    now_ms: i64,
    selected: bool,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let agent = agent_of(&app.company_data.agents, task.assignee_agent_id.as_ref());
    let project = project_of(&app.company_data.projects, task.project_id.as_ref());
    let id = task.id.to_string();
    let runs = board.runs_by.get(&id).map(Vec::as_slice).unwrap_or(&[]);
    let words = task_state(
        task,
        &TaskStateFacts {
            agent,
            approval: board.waiting.contains(&id)
                && app.company_data.approvals.iter().any(|approval| {
                    approval.status == ApprovalStatus::Pending
                        && approval.task_id.as_ref() == Some(&task.id)
                }),
            failed_unseen: app.company_data.unseen_failed.iter().any(|run| {
                run.task_id.as_ref() == Some(&task.id)
                    && run.status == RunStatus::Failed
                    && run.seen_at.is_none()
            }),
            runs,
            now: now_ms,
        },
    );
    let urgent = matches!(task.priority, TaskPriority::High | TaskPriority::Urgent);
    let priority = if urgent {
        format!(
            ", {} priority",
            task_priority_label(task.priority).to_lowercase()
        )
    } else {
        String::new()
    };
    let who = match (agent, project) {
        (Some(agent), Some(project)) => format!("{}, in {}.", agent.name, project.name),
        (Some(agent), None) => format!("{}.", agent.name),
        (None, Some(project)) => format!("Nobody yet, in {}.", project.name),
        (None, None) => "Nobody yet.".into(),
    };
    let blockers = task.blocked_by.len();
    let children = app
        .company_data
        .tasks
        .iter()
        .filter(|other| other.parent_task_id.as_ref() == Some(&task.id))
        .count();
    let mut meta = format!("Task {}{priority}. {who}", task.number);
    if blockers > 0 {
        meta.push_str(&format!(" Blocked by {blockers}."));
    }
    if children > 0 {
        let word = if children == 1 {
            "sub-task"
        } else {
            "sub-tasks"
        };
        meta.push_str(&format!(" {children} {word}."));
    }
    if let Some(cost) = cost_of(app, &task.id) {
        meta.push_str(&format!(" {}", cost.short));
    }
    let base = if selected {
        text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mut title = vec![Span::styled(
        format!("#{} {}", task.number, task.title),
        base,
    )];
    title.extend(state_spans(&words.text, words.tone, words.alert, palette));
    vec![
        Line::from(title),
        styled(meta, if selected { base } else { muted(palette) }),
    ]
}

fn render_detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    task_id: &TaskId,
    now_ms: i64,
    palette: &Palette,
) {
    let Some(task) = app
        .company_data
        .tasks
        .iter()
        .find(|task| &task.id == task_id)
    else {
        return;
    };
    let dock_h = 3.min(area.height.saturating_sub(1));
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(dock_h)])
        .split(area);
    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("Tasks", muted(palette)),
        Span::styled(format!(" / {}", task.number), muted(palette)),
    ]));
    lines.push(styled(
        task.title.clone(),
        text_style(palette).add_modifier(Modifier::BOLD),
    ));
    lines.push(meta_line(app, task, now_ms, palette));
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(styled(notice.to_owned(), text_style(palette)));
    }
    if let Some(error) = app
        .browse
        .comment_error
        .as_deref()
        .filter(|_| !app.browse.comment_armed)
    {
        lines.push(styled(format!("▲ {error}"), text_style(palette)));
    }
    let pending: Vec<&Approval> = app
        .company_data
        .approvals
        .iter()
        .filter(|approval| {
            approval.status == ApprovalStatus::Pending && approval.task_id.as_ref() == Some(task_id)
        })
        .collect();
    for approval in &pending {
        let name = agent_of(&app.company_data.agents, Some(&approval.agent_id))
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| "An agent".into());
        lines.push(Line::from(vec![
            Span::styled(name, amber(palette).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" asks: {}", as_sentence(&approval.title)),
                amber(palette),
            ),
        ]));
        lines.push(styled("a Approve    l Look first", muted(palette)));
    }
    lines.push(Line::raw(""));
    lines.push(styled(
        "What happened",
        text_style(palette).add_modifier(Modifier::BOLD),
    ));
    let happened = happened(app, task, now_ms);
    if app.browse.raw_log {
        lines.extend(raw_lines(app, task, palette));
    } else if happened.steps.is_empty() {
        lines.push(styled(
            "No run has worked on this task yet.",
            muted(palette),
        ));
    } else {
        for step in &happened.steps {
            lines.push(step_line(step, palette));
        }
    }
    if app.browse.show_files {
        if happened.changed_files.is_empty() && happened.pages_read.is_empty() {
            lines.push(styled("No files or memory pages yet.", muted(palette)));
        }
        for file in &happened.changed_files {
            lines.push(styled(format!("  {file}"), text_style(palette)));
        }
        for page in &happened.pages_read {
            lines.push(styled(format!("  {}", page.title), text_style(palette)));
        }
    }
    let subs: Vec<&Task> = app
        .company_data
        .tasks
        .iter()
        .filter(|other| other.parent_task_id.as_ref() == Some(task_id))
        .collect();
    if !subs.is_empty() {
        lines.push(Line::raw(""));
        lines.push(styled("Sub-tasks", text_style(palette)));
        for sub in subs {
            lines.push(styled(
                format!("  #{} {}", sub.number, sub.title),
                muted(palette),
            ));
        }
    }
    paint(frame, rows[0], lines, app.scroll, palette);
    render_dock(frame, rows[1], app, task, palette);
}

fn render_dock(frame: &mut Frame, area: Rect, app: &AppState, task: &Task, palette: &Palette) {
    let assignee = agent_of(&app.company_data.agents, task.assignee_agent_id.as_ref());
    let mut lines = Vec::new();
    if let Some(error) = app
        .browse
        .comment_error
        .as_deref()
        .filter(|_| app.browse.comment_armed)
    {
        lines.push(styled(format!("▲ {error}"), text_style(palette)));
    } else if let Some(agent) = assignee {
        lines.push(styled(
            format!("Sending this wakes {}.", agent.name),
            text_style(palette),
        ));
    } else {
        lines.push(Line::raw(""));
    }
    let placeholder = match assignee {
        Some(agent) => format!("Write to {} about this task", agent.name),
        None => "Write a comment on this task".into(),
    };
    let input = if app.browse.comment_submitting {
        "Sending…".into()
    } else if app.browse.comment_armed {
        format!("> {}", app.browse.comment_draft)
    } else {
        placeholder
    };
    let style = if app.browse.comment_armed {
        text_style(palette)
    } else {
        muted(palette)
    };
    lines.push(styled(input, style));
    paint(frame, area, lines, 0, palette);
}

fn happened(app: &AppState, task: &Task, now_ms: i64) -> what_happened::WhatHappened {
    let agents = &app.company_data.agents;
    let name_of = |raw: &str| agent_name(agents, raw);
    let pages = &app.company_data.memory_pages;
    let page_title = |path: &str| -> Option<String> {
        let page = pages.iter().find(|page| page.path == path)?;
        let title = page.title.trim();
        (!title.is_empty()).then(|| title.to_owned())
    };
    let project = project_of(&app.company_data.projects, task.project_id.as_ref());
    let context = SayContext {
        adapter: None,
        connectors: Vec::new(),
        page_title: Some(&page_title),
        project_path: project.map(|project| project.path.clone()),
    };
    let comments = app
        .browse
        .comments
        .get(&task.id.to_string())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let approvals: Vec<&Approval> = app
        .company_data
        .approvals
        .iter()
        .filter(|approval| approval.task_id.as_ref() == Some(&task.id))
        .collect();
    let owned_approvals: Vec<Approval> = approvals.into_iter().cloned().collect();
    let runs = task_runs(app, &task.id);
    let inputs: Vec<RunInput<'_>> = runs
        .iter()
        .map(|run| RunInput {
            run,
            agent_name: agent_of(agents, Some(&run.agent_id))
                .map(|agent| agent.name.clone())
                .unwrap_or_else(|| "An agent".into()),
            adapter: agent_of(agents, Some(&run.agent_id)).map(|agent| agent.adapter),
            entries: app.company_data.run_logs.get(&run.id).map(Vec::as_slice),
        })
        .collect();
    what_happened::what_happened(&WhatHappenedInput {
        task,
        comments,
        runs: inputs,
        approvals: &owned_approvals,
        name_of: &name_of,
        context,
        now: now_ms,
    })
}

fn raw_lines(app: &AppState, task: &Task, palette: &Palette) -> Vec<Line<'static>> {
    let mut lines = vec![styled("Raw log", text_style(palette))];
    let mut any = false;
    for run in task_runs(app, &task.id) {
        let Some(entries) = app.company_data.run_logs.get(&run.id) else {
            continue;
        };
        any = true;
        for entry in entries {
            lines.push(styled(raw_entry(entry), text_style(palette)));
        }
    }
    if !any {
        lines.push(styled("The raw log is not loaded yet.", muted(palette)));
    }
    lines
}

pub(crate) fn raw_entry(entry: &RunLogEntry) -> String {
    let (kind, summary) = match &entry.event {
        RunEvent::Started { pid } => ("started", format!("pid {pid}")),
        RunEvent::Session { id } => ("session", id.clone()),
        RunEvent::Text { text } => ("text", text.clone()),
        RunEvent::ToolCall { name, summary } => ("tool", format!("{name} {summary}")),
        RunEvent::ToolResult { name, summary, .. } => ("result", format!("{name} {summary}")),
        RunEvent::Usage {
            input_tokens,
            output_tokens,
            ..
        } => ("usage", format!("{input_tokens} in, {output_tokens} out")),
        RunEvent::UsageWindow {
            label, used_pct, ..
        } => ("window", format!("{label} {used_pct:.0}%")),
        RunEvent::Stderr { line } => ("stderr", line.clone()),
        RunEvent::Finished {
            outcome,
            exit_code,
            error,
            ..
        } => (
            "finished",
            format!(
                "{outcome:?} {} {}",
                exit_code.map(|code| code.to_string()).unwrap_or_default(),
                error.clone().unwrap_or_default()
            ),
        ),
    };
    format!("{kind}  {}", redact_line(&summary))
}

fn render_overlay(frame: &mut Frame, app: &AppState, overlay: &Overlay, palette: &Palette) {
    match overlay {
        Overlay::Details(draft) => render_details(frame, app, draft, palette),
        Overlay::RunNow(confirm) => render_run_now(frame, confirm, palette),
    }
}

fn render_details(frame: &mut Frame, app: &AppState, draft: &DetailsDraft, palette: &Palette) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(68);
    let height = area.height.saturating_sub(2).min(16);
    let popup = centered(width, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Details ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let Some(view) = task_view(app) else {
        return;
    };
    let assignees = browse::assignee_choices(view.agents);
    let projects = browse::project_choices(view.projects, view.projects_known);
    let parents = browse::parent_choices(view.tasks, &draft.task_id);
    let blockers = browse::blocker_candidates(view.tasks, &draft.task_id);
    let mut lines = vec![
        styled(
            "Changes wait until Save. Cycling a field does not call the server.",
            muted(palette),
        ),
        field_line(
            "Title",
            &draft.title,
            draft.focus == DetailsFocus::Title,
            palette,
        ),
        field_line(
            "Description",
            &draft.description,
            draft.focus == DetailsFocus::Description,
            palette,
        ),
        field_line(
            "Status",
            task_status_label(draft.status),
            draft.focus == DetailsFocus::Status,
            palette,
        ),
        field_line(
            "Priority",
            task_priority_label(draft.priority),
            draft.focus == DetailsFocus::Priority,
            palette,
        ),
        field_line(
            "Assignee",
            choice_label(&assignees, draft.assignee_index),
            draft.focus == DetailsFocus::Assignee,
            palette,
        ),
        field_line(
            "Project",
            choice_label(&projects, draft.project_index),
            draft.focus == DetailsFocus::Project,
            palette,
        ),
        field_line(
            "Parent",
            choice_label(&parents, draft.parent_index),
            draft.focus == DetailsFocus::Parent,
            palette,
        ),
        blocker_line(draft, &blockers, palette),
    ];
    if let Some(error) = draft.error.as_deref() {
        lines.push(styled(format!("▲ {error}"), text_style(palette)));
    } else if draft.submitting {
        lines.push(styled("Saving…", muted(palette)));
    } else {
        lines.push(styled(
            "R runs the saved assignee, after a confirmation.",
            muted(palette),
        ));
    }
    lines.push(Line::from(vec![
        button("Save", draft.focus == DetailsFocus::Save, palette),
        Span::raw("  "),
        button("Cancel", draft.focus == DetailsFocus::Cancel, palette),
    ]));
    paint(frame, inner, lines, 0, palette);
}

fn render_run_now(frame: &mut Frame, confirm: &RunNowConfirm, palette: &Palette) {
    let area = frame.area();
    let width = area.width.saturating_sub(4).min(62);
    let height = 9.min(area.height);
    let popup = centered(width, height, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Run now ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text));
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = vec![
        styled(
            format!("Run {} on this task now?", confirm.agent_name),
            text_style(palette).add_modifier(Modifier::BOLD),
        ),
        styled("This starts a run.", muted(palette)),
        Line::raw(""),
    ];
    if let Some(error) = confirm.error.as_deref() {
        lines.push(styled(format!("▲ {error}"), text_style(palette)));
    } else if confirm.submitting {
        lines.push(styled("Starting…", muted(palette)));
    }
    lines.push(Line::from(vec![
        button("Run now", confirm.focus_confirm, palette),
        Span::raw("  "),
        button("Cancel", !confirm.focus_confirm, palette),
    ]));
    paint(frame, inner, lines, 0, palette);
}

fn task_view(app: &AppState) -> Option<browse::View<'_>> {
    let company_id = app.active_company_id.as_ref()?;
    Some(app.task_view(company_id))
}

fn task_runs<'a>(app: &'a AppState, task_id: &TaskId) -> Vec<&'a Run> {
    app.company_data
        .runs
        .iter()
        .filter(|run| run.task_id.as_ref() == Some(task_id))
        .collect()
}

fn meta_line(app: &AppState, task: &Task, now_ms: i64, palette: &Palette) -> Line<'static> {
    let agent = agent_of(&app.company_data.agents, task.assignee_agent_id.as_ref());
    let runs = task_runs(app, &task.id);
    let words = task_state(
        task,
        &TaskStateFacts {
            agent,
            approval: app.company_data.approvals.iter().any(|approval| {
                approval.status == ApprovalStatus::Pending
                    && approval.task_id.as_ref() == Some(&task.id)
            }),
            failed_unseen: app.company_data.unseen_failed.iter().any(|run| {
                run.task_id.as_ref() == Some(&task.id)
                    && run.status == RunStatus::Failed
                    && run.seen_at.is_none()
            }),
            runs: &runs,
            now: now_ms,
        },
    );
    let mut spans = vec![Span::styled(
        agent
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| "Nobody yet".into()),
        text_style(palette),
    )];
    spans.extend(state_spans(&words.text, words.tone, words.alert, palette));
    if let Some(project) = project_of(&app.company_data.projects, task.project_id.as_ref()) {
        spans.push(Span::styled(format!("  {}", project.name), muted(palette)));
    }
    if let Some(cost) = cost_of(app, &task.id) {
        spans.push(Span::styled(format!("  {}", cost.long), muted(palette)));
    }
    Line::from(spans)
}

fn cost_of(app: &AppState, task_id: &TaskId) -> Option<tasks_model::TaskCostWords> {
    if app.api_level < TASK_COSTS_API_LEVEL {
        return None;
    }
    let rows = app.company_data.task_costs.as_ref()?;
    task_cost_words(rows.iter().find(|row| &row.task_id == task_id))
}

fn filter_line(browse: &Browse, palette: &Palette) -> Line<'static> {
    let mut spans = Vec::new();
    for filter in TaskFilter::ALL {
        let label = filter.label();
        let style = if filter == browse.filter {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            muted(palette)
        };
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(label.to_owned(), style));
    }
    Line::from(spans)
}

fn extra_line(app: &AppState, palette: &Palette) -> Line<'static> {
    let extra = &app.browse.extra;
    let status = extra.status.map(task_status_label).unwrap_or("Any");
    let agent = if extra.agent.is_empty() {
        "Any".into()
    } else if extra.agent == UNASSIGNED {
        "Unassigned".into()
    } else {
        agent_name(&app.company_data.agents, &extra.agent)
    };
    let project = if extra.project.is_empty() {
        "Any".into()
    } else if extra.project == NO_PROJECT {
        "No project".into()
    } else {
        app.company_data
            .projects
            .iter()
            .find(|project| project.id.as_str() == extra.project)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| extra.project.clone())
    };
    let mut spans = Vec::new();
    push_extra(
        &mut spans,
        "Status",
        status,
        app.browse.extra_field == ExtraField::Status,
        app.browse.extra_open,
        palette,
    );
    push_extra(
        &mut spans,
        "Agent",
        &agent,
        app.browse.extra_field == ExtraField::Agent,
        app.browse.extra_open,
        palette,
    );
    push_extra(
        &mut spans,
        "Project",
        &project,
        app.browse.extra_field == ExtraField::Project,
        app.browse.extra_open,
        palette,
    );
    Line::from(spans)
}

fn push_extra(
    spans: &mut Vec<Span<'static>>,
    label: &str,
    value: &str,
    current: bool,
    open: bool,
    palette: &Palette,
) {
    if !spans.is_empty() {
        spans.push(Span::raw("  "));
    }
    let style = if open && current {
        text_style(palette).add_modifier(Modifier::REVERSED)
    } else {
        muted(palette)
    };
    spans.push(Span::styled(format!("{label} {value}"), style));
}

fn state_spans(text: &str, tone: StateTone, alert: bool, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw("  ")];
    match tone {
        StateTone::Alive => spans.push(Span::styled("● ", water(palette))),
        StateTone::You => {}
        StateTone::Plain if alert => spans.push(Span::styled("▲ ", text_style(palette))),
        StateTone::Plain => {}
    }
    let style = if tone == StateTone::You {
        amber(palette)
    } else {
        text_style(palette)
    };
    spans.push(Span::styled(text.to_owned(), style));
    spans
}

fn step_line(step: &Step, palette: &Palette) -> Line<'static> {
    let mut spans = Vec::new();
    match step.tone {
        StepTone::Live => spans.push(Span::styled("● ", water(palette))),
        StepTone::Failed => spans.push(Span::styled("▲ ", text_style(palette))),
        StepTone::You => {}
        StepTone::Plain => {}
    }
    for part in &step.parts {
        let (text, strong) = match part {
            Part::Strong(text) => (text.clone(), true),
            Part::Text(text) | Part::Code(text) => (text.clone(), false),
            Part::Page { title, .. } => (title.clone(), true),
        };
        let mut style = if step.tone == StepTone::You {
            amber(palette)
        } else {
            text_style(palette)
        };
        if strong {
            style = style.add_modifier(Modifier::BOLD);
        }
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

fn field_line(label: &str, value: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let shown = if value.trim().is_empty() {
        "—"
    } else {
        value
    };
    let style = if focused {
        text_style(palette).add_modifier(Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    let mark = if focused { ">" } else { " " };
    Line::from(Span::styled(format!("{mark} {label:<12} {shown}"), style))
}

fn blocker_line(draft: &DetailsDraft, blockers: &[&Task], palette: &Palette) -> Line<'static> {
    let focused = draft.focus == DetailsFocus::Blockers;
    let value = match blockers.get(draft.blocker_at) {
        Some(task) => {
            let on = draft.blocked_by.iter().any(|id| id == &task.id);
            let mark = if on { "[x]" } else { "[ ]" };
            format!("{mark} #{} {}", task.number, task.title)
        }
        None => "No other tasks".into(),
    };
    field_line("Blockers", &value, focused, palette)
}

fn choice_label<T>(choices: &[(Option<T>, String)], index: usize) -> &str {
    choices
        .get(index)
        .map(|(_, label)| label.as_str())
        .unwrap_or("—")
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

fn agent_of<'a>(agents: &'a [Agent], id: Option<&zerohead_core::AgentId>) -> Option<&'a Agent> {
    let id = id?;
    agents.iter().find(|agent| &agent.id == id)
}

fn project_of<'a>(
    projects: &'a [Project],
    id: Option<&zerohead_core::ProjectId>,
) -> Option<&'a Project> {
    let id = id?;
    projects.iter().find(|project| &project.id == id)
}

fn agent_name(agents: &[Agent], raw: &str) -> String {
    let id = raw.strip_prefix("agent:").unwrap_or(raw);
    agents
        .iter()
        .find(|agent| agent.id.as_str() == id)
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "An agent".into())
}

fn styled(text: impl Into<String>, style: Style) -> Line<'static> {
    Line::from(Span::styled(text.into(), style))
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
    let paragraph = Paragraph::new(lines)
        .style(Style::default().bg(palette.page_bg))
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
