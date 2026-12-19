//! Tasks list and one task. The sentences come from `what_happened` and `tasks_model`.

use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::governance::ApprovalStatus;
use zerohead_core::{
    Agent, Approval, Project, Run, RunEvent, RunLogEntry, RunStatus, Task, TaskId, TaskKind,
    TaskPriority,
};

use crate::actions::{task_priority_label, task_status_label};
use crate::browse::{self, Browse, DetailsDraft, DetailsFocus, ExtraField, Overlay, RunNowConfirm};
use crate::state::{AppState, ConnectionStatus, as_sentence, clock_time};
use crate::tasks_model::{
    self, NO_PROJECT, StateTone, TASK_MODEL_OVERRIDE_API_LEVEL, TaskCounts, TaskFilter,
    TaskStateFacts, UNASSIGNED, task_cost_words, task_state,
};
use crate::theme::Palette;
use crate::what_happened::{
    self, Part, RunInput, SayContext, Step, StepTone, WhatHappenedInput, redact_line,
};

const TASK_COSTS_API_LEVEL: u32 = 3;
const SEEN_MARK_API_LEVEL: u32 = 2;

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
    if app.worktrees.is_open() {
        app.worktrees.render_overlay(frame, area, palette);
    }
    if app.attachments_overlay.open {
        crate::attachments::draw_overlay(
            frame,
            area,
            &app.attachments_overlay,
            app.active_attachments(),
            app.computers.is_remote(),
            palette,
        );
    }
}

pub fn tasks_keybar(app: &AppState) -> String {
    if app.attachments_overlay.open {
        return "j/k Move  o Open  Esc Close".into();
    }
    if app.worktrees.is_open() {
        return match &app.worktrees.overlay {
            Some(crate::worktrees::WorktreeOverlay::Diff { .. }) => {
                "j/k Scroll  PgUp/PgDn Page  Esc Close".into()
            }
            _ => "Tab Move  Enter Confirm  Esc Cancel".into(),
        };
    }
    if let Some(overlay) = &app.browse.overlay {
        return match overlay {
            Overlay::RunNow(_) => "Tab Move  Enter Confirm  Esc Cancel".into(),
            Overlay::Details(_) => "Tab to Save  ←→ Change  Space Block  R Run  Esc Close".into(),
        };
    }
    if let Some(open_id) = app.browse.open_id.as_deref() {
        if app.browse.comment_armed {
            "Enter Send  Esc Close the box  Type the comment".into()
        } else {
            let has_wt = app.api_level >= crate::worktrees::WORKTREES_API_LEVEL
                && app
                    .company_data
                    .tasks
                    .iter()
                    .find(|t| t.id.as_str() == open_id)
                    .is_some_and(|t| t.worktree.is_some());
            let has_att = !app.active_attachments().is_empty();
            if has_wt && has_att {
                "w Comment  v Attachments  d Diff  M Merge  X Discard  a Approve  g Log  Esc".into()
            } else if has_wt {
                "w Comment  d Diff  M Merge  X Discard  a Approve  g Log  Esc".into()
            } else if has_att {
                "w Comment  v Attachments  d Details  a Approve  g Log  i Files  s All  Esc".into()
            } else {
                "w Comment  d Details  a Approve  g Log  i Files  s All  Esc".into()
            }
        }
    } else if app.browse.extra.is_active() {
        "f Filter  F More  n New  j/k  x Clear filters".into()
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
        let sub = if view.tasks.is_empty() {
            "Press n to write one and give it to an agent.".to_owned()
        } else if app.browse.extra.is_active() && board.narrowed.is_empty() {
            "Press x to clear filters.".to_owned()
        } else {
            sentence.sub.clone()
        };
        lines.push(styled(sub, muted(palette)));
    }
    if app.api_level >= TASK_COSTS_API_LEVEL && app.company_data.task_costs.is_none() {
        lines.push(styled("Costs could not be loaded.", muted(palette)));
    }
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(styled(notice.to_owned(), text_style(palette)));
    }
    if let Some(slash_note) = app.browse.slash_notice.as_deref() {
        lines.push(styled(
            format!("· {}", crate::memory_ui::clean(slash_note)),
            muted(palette),
        ));
    }
    lines.push(Line::raw(""));
    lines.push(filter_line(&app.browse, &board.counts, palette));
    if app.browse.extra_open || app.browse.extra.is_active() {
        lines.push(extra_line(app, palette));
    }
    lines.push(Line::raw(""));

    if board.shown.is_empty() {
        if !view.tasks.is_empty() {
            let words = if app.browse.extra.is_active() && board.narrowed.is_empty() {
                "No task matches these filters."
            } else {
                app.browse.filter.empty_words()
            };
            lines.push(styled(words, muted(palette)));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let header = lines.len();
    let selected_index = app.browse.index.min(board.shown.len() - 1);
    for (index, task) in board.shown.iter().enumerate() {
        let selected = index == selected_index;
        lines.extend(task_row(app, task, &board, now_ms, selected, palette));
    }
    let height = area.height as usize;
    let row_at = header + selected_index.saturating_mul(2);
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
    let known = app.company_data.known_agents();
    let agent = agent_of(&known, task.assignee_agent_id.as_ref());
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
            failed_unseen: failed_unseen(app, &task.id),
            pick_agent: picks_agent(app, task),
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
    let team = team_of(app, task);
    let who = match (agent, team, project) {
        (Some(agent), _, Some(project)) => format!("{}, in {}.", agent.name, project.name),
        (Some(agent), _, None) => format!("{}.", agent.name),
        (None, Some(team), Some(project)) => format!("Given to {team}, in {}.", project.name),
        (None, Some(team), None) => format!("Given to {team}."),
        (None, None, Some(project)) => format!("Nobody yet, in {}.", project.name),
        (None, None, None) => "Nobody yet.".into(),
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
    if let Some(badge) = crate::worktrees::branch_badge(task, app.api_level) {
        lines.push(Line::from(vec![
            Span::styled("Worktree: ", muted(palette)),
            Span::styled(badge, text_style(palette)),
        ]));
    }
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(styled(notice.to_owned(), text_style(palette)));
    }
    if let Some(slash_note) = app.browse.slash_notice.as_deref() {
        lines.push(styled(
            format!("· {}", crate::memory_ui::clean(slash_note)),
            muted(palette),
        ));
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
        let name = agent_of(&app.company_data.known_agents(), Some(&approval.agent_id))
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
    if let Some(attachments) = app.browse.attachments.get(task_id.as_str())
        && !attachments.is_empty()
    {
        lines.push(Line::raw(""));
        lines.push(styled(
            format!("Attachments ({}) — press `v` to open", attachments.len()),
            text_style(palette).add_modifier(Modifier::BOLD),
        ));
        for att in attachments {
            lines.push(styled(
                format!("  {}", crate::attachments::format_summary_line(att)),
                muted(palette),
            ));
        }
    }
    lines.push(Line::raw(""));
    lines.push(styled(
        "What happened",
        text_style(palette).add_modifier(Modifier::BOLD),
    ));
    let happened = happened(app, task, now_ms);
    if app.browse.raw_log {
        lines.extend(raw_lines(app, task, palette));
    } else {
        for step in &happened.steps {
            lines.push(step_line(
                step,
                now_ms,
                &app.local_zone,
                app.browse.show_full,
                palette,
            ));
        }
        if task_runs(app, task_id).is_empty() {
            lines.push(styled(
                "No run has worked on this task yet.",
                muted(palette),
            ));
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
    paint_log(frame, rows[0], lines, app, palette);
    render_dock(frame, rows[1], app, task, palette);
    if app.browse.comment_armed {
        let assignee = task
            .assignee_agent_id
            .as_ref()
            .and_then(|id| app.company_data.agents.iter().find(|a| &a.id == id));
        let active_model = task.model_override.as_deref().or_else(|| {
            assignee.and_then(|a| {
                a.adapter_config
                    .get("model")
                    .and_then(serde_json::Value::as_str)
            })
        });
        let picker_ctx = crate::slash::PickerContext {
            adapter: assignee.map(|a| a.adapter),
            active_model,
            model_catalogs: &app.model_catalogs,
            harnesses: app.harnesses.as_deref().unwrap_or(&[]),
            companies: &app.companies,
        };
        crate::slash::render_overlay(
            frame,
            area,
            &app.slash,
            &app.browse.comment_draft,
            &picker_ctx,
            app.api_level,
            palette,
        );
    }
}

fn render_dock(frame: &mut Frame, area: Rect, app: &AppState, task: &Task, palette: &Palette) {
    let assignee_id = task.assignee_agent_id.as_ref();
    let live_assignee = assignee_id.and_then(|id| {
        app.company_data.agents.iter().find(|agent| {
            &agent.id == id && agent.archived_at.is_none() && agent.deleted_at.is_none()
        })
    });
    let archived_assignee = assignee_id.and_then(|id| {
        app.company_data
            .archived_agents
            .iter()
            .find(|agent| &agent.id == id)
    });
    let deleted_assignee = assignee_id.and_then(|id| {
        app.company_data
            .deleted_agents
            .iter()
            .find(|agent| &agent.id == id)
    });
    let mut lines = Vec::new();
    if let Some(error) = app
        .browse
        .comment_error
        .as_deref()
        .filter(|_| app.browse.comment_armed)
    {
        lines.push(styled(format!("▲ {error}"), text_style(palette)));
    } else if task.status == zerohead_core::TaskStatus::Done
        && let Some(agent) = live_assignee
    {
        let text = if agent.status == zerohead_core::AgentStatus::Paused {
            format!(
                "Sending this reopens the task. {} is paused and will run when resumed.",
                agent.name
            )
        } else {
            format!("Sending this reopens the task and wakes {}.", agent.name)
        };
        lines.push(styled(text, text_style(palette)));
    } else if task.status == zerohead_core::TaskStatus::Cancelled
        && let Some(agent) = live_assignee
    {
        lines.push(styled(
            format!(
                "This task is cancelled. Sending adds a note without waking {}.",
                agent.name
            ),
            text_style(palette),
        ));
    } else if let Some(agent) = deleted_assignee {
        let base_name = agent.name.strip_suffix(", deleted").unwrap_or(&agent.name);
        lines.push(styled(
            format!("{base_name} was deleted. Sending adds a note without waking it."),
            text_style(palette),
        ));
    } else if let Some(agent) = archived_assignee {
        lines.push(styled(
            format!(
                "{} is archived. Sending adds a note without waking it.",
                agent.name
            ),
            text_style(palette),
        ));
    } else if let Some(agent) = live_assignee {
        let text = if agent.status == zerohead_core::AgentStatus::Paused {
            format!(
                "{} is paused. Sending saves your message until it is resumed.",
                agent.name
            )
        } else {
            format!("Sending this wakes {}.", agent.name)
        };
        lines.push(styled(text, text_style(palette)));
    } else {
        lines.push(Line::raw(""));
    }
    let placeholder = match live_assignee {
        Some(agent) if task.status != zerohead_core::TaskStatus::Cancelled => {
            format!("Write to {} about this task", agent.name)
        }
        _ => "Write a comment on this task".into(),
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

/// The path of the team a task is given to ("Developers › Frontend"), when it is (plan/22).
fn team_of(app: &AppState, task: &Task) -> Option<String> {
    let teams = &app.company_data.teams;
    let team = teams
        .iter()
        .find(|t| Some(&t.id) == task.assignee_team_id.as_ref())?;
    Some(crate::teams::team_path(team, teams))
}

/// Given to a team, and nobody above it can pick: the owner picks (plan/22).
fn picks_agent(app: &AppState, task: &Task) -> bool {
    crate::teams::team_tasks_waiting(
        std::slice::from_ref(task),
        &app.company_data.agents,
        &app.company_data.teams,
    )
    .into_iter()
    .next()
    .is_some()
}

fn happened(app: &AppState, task: &Task, now_ms: i64) -> what_happened::WhatHappened {
    let agents = &app.company_data.known_agents();
    let name_of = |raw: &str| agent_name(agents, raw);
    let pages = &app.company_data.memory_pages;
    let page_title = |path: &str| -> Option<String> {
        let page = pages.iter().find(|page| page.path == path)?;
        let title = page.title.trim();
        (!title.is_empty()).then(|| title.to_owned())
    };
    let project = project_of(&app.company_data.projects, task.project_id.as_ref());
    let connectors = app
        .company_data
        .connectors
        .iter()
        .map(|item| crate::what_happened::ConnectorName {
            slug: item.slug.clone(),
            name: item.name.clone(),
        })
        .collect();
    let context = SayContext {
        adapter: None,
        connectors,
        page_title: Some(&page_title),
        project_path: project.map(|project| project.path.clone()),
    };
    let comments = app
        .browse
        .comments
        .get(&task.id.to_string())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut seen_approvals = std::collections::HashSet::new();
    let mut owned_approvals = Vec::new();
    for approval in app
        .company_data
        .approvals
        .iter()
        .chain(app.company_data.decided.iter().flatten())
    {
        if approval.task_id.as_ref() == Some(&task.id) && seen_approvals.insert(approval.id.clone())
        {
            owned_approvals.push(approval.clone());
        }
    }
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
        RunEvent::HarnessMeta { .. } => ("commands", String::new()),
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
    let max_height = area.height.saturating_sub(2);
    if width < 6 || max_height < 4 {
        return;
    }
    let Some(view) = task_view(app) else {
        return;
    };
    let inner_width = width.saturating_sub(4);
    let width_cols = usize::from(inner_width);
    let blockers = browse::blocker_candidates(view.tasks, &draft.task_id);
    let mut lines = Vec::new();
    let mut focus_end = None;
    push_focused(
        &mut lines,
        &mut focus_end,
        false,
        styled(
            "Changes wait until Save. Cycling a field does not call the server.",
            muted(palette),
        ),
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Title",
        &draft.title,
        draft.focus == DetailsFocus::Title,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Description",
        &draft.description,
        draft.focus == DetailsFocus::Description,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Status",
        task_status_label(draft.status),
        draft.focus == DetailsFocus::Status,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Priority",
        task_priority_label(draft.priority),
        draft.focus == DetailsFocus::Priority,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Assignee",
        // A finished task may still name its archived or deleted agent.
        &match (&draft.assignee_id, &draft.team_id) {
            (None, Some(team_id)) => app
                .company_data
                .teams
                .iter()
                .find(|team| &team.id == team_id)
                .map_or_else(
                    || "A team".to_owned(),
                    |team| {
                        format!(
                            "{} (team)",
                            crate::teams::team_path(team, &app.company_data.teams)
                        )
                    },
                ),
            _ => {
                browse::assignee_label(draft.assignee_id.as_ref(), &app.company_data.known_agents())
            }
        },
        draft.focus == DetailsFocus::Assignee,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Project",
        &browse::project_label(
            draft.project_id.as_ref(),
            view.projects,
            view.projects_known,
        ),
        draft.focus == DetailsFocus::Project,
        width_cols,
        palette,
    );
    push_field(
        &mut lines,
        &mut focus_end,
        "Parent",
        &browse::parent_label(draft.parent_id.as_ref(), view.tasks),
        draft.focus == DetailsFocus::Parent,
        width_cols,
        palette,
    );
    push_focused(
        &mut lines,
        &mut focus_end,
        draft.focus == DetailsFocus::Blockers,
        blocker_line(draft, &blockers, palette),
    );
    // The override fields are drawn only when the fields exist and the task is not a chat
    // thread, so the tab order and what is drawn never disagree (plan/49).
    if let Some((model, effort)) = browse::override_field_values(draft, &view) {
        push_field(
            &mut lines,
            &mut focus_end,
            "Model override",
            &model,
            draft.focus == DetailsFocus::Model,
            width_cols,
            palette,
        );
        push_field(
            &mut lines,
            &mut focus_end,
            "Effort override",
            &effort,
            draft.focus == DetailsFocus::Effort,
            width_cols,
            palette,
        );
    }

    let body_visual = wrapped_line_count(&lines, inner_width);
    // Border (2) + hint (1) + buttons (1) + body visual lines, capped to the available area.
    let needed = u16::try_from(body_visual.saturating_add(4)).unwrap_or(u16::MAX);
    let height = needed.min(max_height).max(max_height.min(10));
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

    let hint = if let Some(error) = draft.error.as_deref() {
        styled(format!("▲ {error}"), text_style(palette))
    } else if draft.submitting {
        styled("Saving…", muted(palette))
    } else {
        styled(
            "R runs the saved assignee, after a confirmation.",
            muted(palette),
        )
    };
    let buttons = Line::from(vec![
        button("Save", draft.focus == DetailsFocus::Save, palette),
        Span::raw("  "),
        button("Cancel", draft.focus == DetailsFocus::Cancel, palette),
    ]);
    if inner.height < 3 {
        lines.push(hint);
        lines.push(buttons);
        paint_on(frame, inner, lines, 0, palette.raised_bg);
        return;
    }
    let body = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height - 2,
    };
    let hint_row = Rect {
        x: inner.x,
        y: inner.y + body.height,
        width: inner.width,
        height: 1,
    };
    let button_row = Rect {
        x: inner.x,
        y: hint_row.y + 1,
        width: inner.width,
        height: 1,
    };
    let body_h = usize::from(body.height);
    let scroll = match focus_end {
        Some(end) => {
            let visual_end = wrapped_line_count(&lines[..=end], body.width);
            u16::try_from(visual_end.saturating_sub(body_h)).unwrap_or(u16::MAX)
        }
        None => 0,
    };
    paint_on(frame, body, lines, scroll, palette.raised_bg);
    paint_on(frame, hint_row, vec![hint], 0, palette.raised_bg);
    paint_on(frame, button_row, vec![buttons], 0, palette.raised_bg);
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
    paint_on(frame, inner, lines, 0, palette.raised_bg);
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
    let known = app.company_data.known_agents();
    let agent = agent_of(&known, task.assignee_agent_id.as_ref());
    let runs = task_runs(app, &task.id);
    let words = task_state(
        task,
        &TaskStateFacts {
            agent,
            approval: app.company_data.approvals.iter().any(|approval| {
                approval.status == ApprovalStatus::Pending
                    && approval.task_id.as_ref() == Some(&task.id)
            }),
            failed_unseen: failed_unseen(app, &task.id),
            pick_agent: picks_agent(app, task),
            runs: &runs,
            now: now_ms,
        },
    );
    let mut spans = vec![Span::styled(
        agent
            .map(|agent| agent.name.clone())
            .or_else(|| team_of(app, task).map(|team| format!("Given to {team}")))
            .unwrap_or_else(|| "Nobody yet".into()),
        text_style(palette),
    )];
    spans.extend(state_spans(&words.text, words.tone, words.alert, palette));
    if let Some(project) = project_of(&app.company_data.projects, task.project_id.as_ref()) {
        spans.push(Span::styled(format!("  {}", project.name), muted(palette)));
    }
    if let Some(override_words) = override_note(app, task) {
        spans.push(Span::styled(format!("  {override_words}"), muted(palette)));
    }
    if let Some(cost) = cost_of(app, &task.id) {
        spans.push(Span::styled(format!("  {}", cost.long), muted(palette)));
    }
    Line::from(spans)
}

/// The task's model and effort override in plain words, on the task page's meta line only when
/// the computer has the fields and the task is not a chat thread (`plan/49`).
fn override_note(app: &AppState, task: &Task) -> Option<String> {
    if app.api_level < TASK_MODEL_OVERRIDE_API_LEVEL || task.kind == TaskKind::Chat {
        return None;
    }
    if task.model_override.is_none() && task.effort_override.is_none() {
        return None;
    }
    let known = app.company_data.known_agents();
    let agent = agent_of(&known, task.assignee_agent_id.as_ref());
    let models = agent
        .map(|agent| browse::override_models(Some(agent), &app.model_catalogs))
        .unwrap_or_default();
    let mut words = Vec::new();
    if let Some(model) = task.model_override.as_deref() {
        let label = match agent {
            Some(agent) => crate::models::model_display_label(agent.adapter, &models, model),
            None => model.to_owned(),
        };
        if label.trim().is_empty() || label == model {
            words.push(model.to_owned());
        } else {
            words.push(format!("{label} ({model})"));
        }
    }
    if let Some(effort) = task.effort_override.as_deref() {
        let label = crate::models::effort_str_label(effort).unwrap_or(effort);
        words.push(format!("effort {label}"));
    }
    Some(format!("Runs on {}", words.join(", ")))
}

fn cost_of(app: &AppState, task_id: &TaskId) -> Option<tasks_model::TaskCostWords> {
    if app.api_level < TASK_COSTS_API_LEVEL {
        return None;
    }
    let rows = app.company_data.task_costs.as_ref()?;
    task_cost_words(rows.iter().find(|row| &row.task_id == task_id))
}

fn filter_line(browse: &Browse, counts: &TaskCounts, palette: &Palette) -> Line<'static> {
    let mut spans = Vec::new();
    for filter in TaskFilter::ALL {
        let label = match filter {
            TaskFilter::Open => format!("{} {}", filter.label(), counts.open),
            TaskFilter::Waiting => format!("{} {}", filter.label(), counts.waiting),
            _ => filter.label().to_owned(),
        };
        let style = if filter == browse.filter {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            muted(palette)
        };
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(label, style));
    }
    Line::from(spans)
}

fn extra_line(app: &AppState, palette: &Palette) -> Line<'static> {
    let extra = &app.browse.extra;
    let status = extra.status.map(task_status_label).unwrap_or("Any");
    let agent = if extra.agent.is_empty() {
        "Any".into()
    } else if extra.agent == UNASSIGNED {
        "Nobody yet".into()
    } else {
        agent_name(&app.company_data.known_agents(), &extra.agent)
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
        StepTone::You => {}
        StepTone::Plain => {}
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

fn failed_unseen(app: &AppState, task_id: &TaskId) -> bool {
    app.api_level >= SEEN_MARK_API_LEVEL
        && app.company_data.unseen_failed.iter().any(|run| {
            run.task_id.as_ref() == Some(task_id)
                && run.status == RunStatus::Failed
                && run.seen_at.is_none()
        })
}

fn push_focused(
    lines: &mut Vec<Line<'static>>,
    focus_at: &mut Option<usize>,
    focused: bool,
    line: Line<'static>,
) {
    if focused {
        *focus_at = Some(lines.len());
    }
    lines.push(line);
}

fn push_field(
    lines: &mut Vec<Line<'static>>,
    focus_at: &mut Option<usize>,
    label: &str,
    value: &str,
    focused: bool,
    width: usize,
    palette: &Palette,
) {
    let shown = if value.is_empty() { "—" } else { value };
    let prefix = format!("{} {label:<12} ", if focused { ">" } else { " " });
    let budget = width.saturating_sub(prefix.chars().count()).max(8);
    let continuation = " ".repeat(prefix.chars().count());
    let mut first = true;
    for paragraph in shown.split('\n') {
        let wrapped = wrap_words(paragraph, budget);
        let pieces: Vec<&str> = if wrapped.is_empty() {
            vec![""]
        } else {
            wrapped.iter().map(String::as_str).collect()
        };
        for piece in pieces {
            if focused {
                *focus_at = Some(lines.len());
            }
            let text = if first {
                first = false;
                format!("{prefix}{piece}")
            } else {
                format!("{continuation}{piece}")
            };
            lines.push(field_styled(&text, focused, palette));
        }
    }
}

fn wrap_words(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn field_styled(text: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let style = if focused {
        text_style(palette).add_modifier(Modifier::REVERSED)
    } else {
        text_style(palette)
    };
    Line::from(Span::styled(text.to_owned(), style))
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
    paint_on(frame, area, lines, scroll, palette.page_bg);
}

/// Count the visual rows `Paragraph::wrap(Wrap { trim: false })` takes for `lines` in `width`.
pub(crate) fn wrapped_line_count(lines: &[Line<'_>], width: u16) -> usize {
    let max_width = usize::from(width);
    if max_width == 0 {
        return 0;
    }
    let mut total = 0usize;
    for line in lines {
        if line.width() <= max_width {
            total += 1;
            continue;
        }
        let mut full = String::new();
        for span in &line.spans {
            full.push_str(span.content.as_ref());
        }
        let mut rows = 1usize;
        let mut col = 0usize;
        let mut pending_spaces = 0usize;
        let mut chars = full.chars().peekable();
        while let Some(&ch) = chars.peek() {
            if ch.is_whitespace() {
                let mut ws = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() {
                        ws.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let w = Span::raw(ws).width();
                if col == 0 {
                    // Leading spaces when trim == false occupy columns on the current row.
                    let mut rem = w;
                    while rem > 0 {
                        let take = rem.min(max_width - col);
                        col += take;
                        rem -= take;
                        if rem > 0 {
                            rows += 1;
                            col = 0;
                        }
                    }
                } else {
                    pending_spaces += w;
                }
            } else {
                let mut word = String::new();
                while let Some(&c) = chars.peek() {
                    if !c.is_whitespace() {
                        word.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let w = Span::raw(word).width();
                if col > 0 && col + pending_spaces + w > max_width {
                    rows += 1;
                    col = 0;
                    pending_spaces = 0;
                } else {
                    col += pending_spaces;
                    pending_spaces = 0;
                }
                if w <= max_width - col {
                    col += w;
                } else {
                    let mut rem = w;
                    while rem > 0 {
                        let space = max_width - col;
                        if rem <= space {
                            col += rem;
                            rem = 0;
                        } else {
                            rem -= space;
                            rows += 1;
                            col = 0;
                        }
                    }
                }
            }
        }
        total += rows;
    }
    total
}

fn paint_log(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    app: &AppState,
    palette: &Palette,
) {
    let visual_lines = wrapped_line_count(&lines, area.width);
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
