//! Inbox (`plan/29` milestone 6, API level 31): the owner's Inbox in the terminal UI.
//! Two main parts — Needs you (open until answered) and To read (unread informational items) —
//! plus Earlier (read/done items kept 30 days). `r` marks the selected item read, `R` marks all
//! read, and `a` answers an open question or decision.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use zerohead_core::{
    CompanyId, InboxAnswerParams, InboxAnswerResult, InboxItem, InboxItemId, InboxItemKind,
    InboxListParams, InboxListResult, InboxMarkAllReadParams, InboxMarkAllReadResult,
    InboxMarkReadParams, InboxMarkReadResult, RunFeedbackRating, RunId, SkillsFeedbackParams,
    SkillsFeedbackResult,
};

use crate::client::RpcClient;
use crate::memory_ui::{
    bold, clean, fit, into_view, muted_line, muted_style, paint, secondary_style, text_line,
    text_style,
};
use crate::spending_ui::paint_split;
use crate::state::{AppState, ConnectionStatus, ago_words};
use crate::theme::Palette;

pub const INBOX_API_LEVEL: u32 = 31;
pub const SKILLS_API_LEVEL: u32 = 35;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerMode {
    Question {
        item_id: InboxItemId,
        title: String,
        draft: String,
    },
    Decision {
        item_id: InboxItemId,
        title: String,
        options: Vec<String>,
        chosen: usize,
    },
    Feedback {
        item_id: InboxItemId,
        run_id: RunId,
        rating: RunFeedbackRating,
        title: String,
        draft: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct InboxState {
    pub items: Vec<InboxItem>,
    pub unread_count: u32,
    pub needs_count: u32,
    pub loaded: bool,
    pub loading: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub index: usize,
    pub answering: Option<AnswerMode>,
    pub latch: Option<KeyCode>,
    pub expanded_id: Option<InboxItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxCall {
    List {
        company_id: CompanyId,
    },
    MarkRead {
        company_id: CompanyId,
        item_id: InboxItemId,
    },
    MarkAllRead {
        company_id: CompanyId,
    },
    Answer {
        company_id: CompanyId,
        item_id: InboxItemId,
        choice: Option<String>,
        body: Option<String>,
    },
    Feedback {
        company_id: CompanyId,
        run_id: RunId,
        item_id: InboxItemId,
        rating: RunFeedbackRating,
        note: String,
    },
}

#[derive(Debug, Clone)]
pub enum InboxResult {
    Listed(Result<InboxListResult, String>),
    MarkedRead(Result<InboxMarkReadResult, String>),
    MarkedAllRead(Result<InboxMarkAllReadResult, String>),
    Answered(Box<Result<InboxAnswerResult, String>>),
    FeedbackSaved(Box<Result<SkillsFeedbackResult, String>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxEffect {
    Handled,
    Calls(Vec<InboxCall>),
}

pub async fn execute(client: &RpcClient, call: InboxCall) -> InboxResult {
    match call {
        InboxCall::List { company_id } => InboxResult::Listed(
            client
                .call::<_, InboxListResult>(
                    "inbox.list",
                    &InboxListParams {
                        company_id,
                        include_earlier: Some(true),
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        ),
        InboxCall::MarkRead {
            company_id,
            item_id,
        } => InboxResult::MarkedRead(
            client
                .call::<_, InboxMarkReadResult>(
                    "inbox.mark_read",
                    &InboxMarkReadParams {
                        company_id,
                        item_id: Some(item_id),
                        task_id: None,
                        run_id: None,
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        ),
        InboxCall::MarkAllRead { company_id } => InboxResult::MarkedAllRead(
            client
                .call::<_, InboxMarkAllReadResult>(
                    "inbox.mark_all_read",
                    &InboxMarkAllReadParams { company_id },
                )
                .await
                .map_err(crate::format_tui_error),
        ),
        InboxCall::Answer {
            company_id,
            item_id,
            choice,
            body,
        } => InboxResult::Answered(Box::new(
            client
                .call::<_, InboxAnswerResult>(
                    "inbox.answer",
                    &InboxAnswerParams {
                        company_id,
                        item_id,
                        choice,
                        body,
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        )),
        InboxCall::Feedback {
            company_id,
            run_id,
            item_id,
            rating,
            note,
        } => InboxResult::FeedbackSaved(Box::new(
            client
                .call::<_, SkillsFeedbackResult>(
                    "skills.feedback",
                    &SkillsFeedbackParams {
                        company_id,
                        run_id,
                        rating,
                        note: if note.trim().is_empty() {
                            None
                        } else {
                            Some(note)
                        },
                        skill_path: None,
                        inbox_item_id: Some(item_id),
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        )),
    }
}

/// Items ordered for display: Needs you first, then To read, then Earlier.
pub fn ordered_items(items: &[InboxItem]) -> Vec<&InboxItem> {
    let mut needs = Vec::new();
    let mut to_read = Vec::new();
    let mut earlier = Vec::new();
    for item in items {
        if item.done_at.is_none() && item.kind.needs_answer() {
            needs.push(item);
        } else if item.done_at.is_none() && item.read_at.is_none() {
            to_read.push(item);
        } else {
            earlier.push(item);
        }
    }
    needs.extend(to_read);
    needs.extend(earlier);
    needs
}

pub fn kind_label(kind: InboxItemKind) -> &'static str {
    match kind {
        InboxItemKind::Question => "Question",
        InboxItemKind::Decision => "Decision",
        InboxItemKind::Review => "Review",
        InboxItemKind::Note => "Note",
        InboxItemKind::Approval => "Approval",
        InboxItemKind::TeamTask => "Pick an agent",
        InboxItemKind::InReview => "In review",
        InboxItemKind::FailedRun => "Run failed",
        InboxItemKind::RoutineResult => "Routine",
        InboxItemKind::RoutinePaused => "Routine paused",
        InboxItemKind::ExpiredAccount => "Account expired",
        InboxItemKind::SkillProposal => "Skill proposal",
    }
}

impl InboxState {
    pub fn ensure_loaded(&mut self, company_id: &CompanyId, api_level: u32) -> Vec<InboxCall> {
        if api_level < INBOX_API_LEVEL || self.loaded || self.loading {
            return Vec::new();
        }
        self.request_list(company_id)
    }

    pub fn request_list(&mut self, company_id: &CompanyId) -> Vec<InboxCall> {
        self.loading = true;
        self.error = None;
        vec![InboxCall::List {
            company_id: company_id.clone(),
        }]
    }

    pub fn apply(&mut self, result: InboxResult, company_id: Option<&CompanyId>) -> Vec<InboxCall> {
        match result {
            InboxResult::Listed(res) => {
                self.loading = false;
                match res {
                    Ok(list) => {
                        self.items = list.items;
                        self.unread_count = list.unread_count;
                        self.needs_count = list.needs_count;
                        self.loaded = true;
                        self.error = None;
                        self.index = self.index.min(self.items.len().saturating_sub(1));
                    }
                    Err(msg) => {
                        self.error = Some(if msg.trim().is_empty() {
                            "Could not load the Inbox.".into()
                        } else {
                            msg
                        });
                    }
                }
                Vec::new()
            }
            InboxResult::MarkedRead(res) => {
                self.busy = false;
                match res {
                    Ok(_) => {
                        self.notice = Some("Marked read.".into());
                        self.error = None;
                        company_id.map(|c| self.request_list(c)).unwrap_or_default()
                    }
                    Err(msg) => {
                        self.error = Some(msg);
                        Vec::new()
                    }
                }
            }
            InboxResult::MarkedAllRead(res) => {
                self.busy = false;
                match res {
                    Ok(done) => {
                        self.notice = Some(if done.marked == 0 {
                            "Nothing unread.".into()
                        } else {
                            format!("Marked {} read.", done.marked)
                        });
                        self.error = None;
                        company_id.map(|c| self.request_list(c)).unwrap_or_default()
                    }
                    Err(msg) => {
                        self.error = Some(msg);
                        Vec::new()
                    }
                }
            }
            InboxResult::Answered(res) => {
                self.busy = false;
                match *res {
                    Ok(_) => {
                        self.answering = None;
                        self.notice = Some("Answer sent.".into());
                        self.error = None;
                        company_id.map(|c| self.request_list(c)).unwrap_or_default()
                    }
                    Err(msg) => {
                        self.error = Some(msg);
                        Vec::new()
                    }
                }
            }
            InboxResult::FeedbackSaved(res) => {
                self.busy = false;
                match *res {
                    Ok(saved) => {
                        self.answering = None;
                        self.notice = Some(match saved.feedback.rating {
                            RunFeedbackRating::Up => "Recorded 👍 feedback.".into(),
                            RunFeedbackRating::Down => "Recorded 👎 feedback.".into(),
                        });
                        self.error = None;
                        Vec::new()
                    }
                    Err(msg) => {
                        self.error = Some(msg);
                        Vec::new()
                    }
                }
            }
        }
    }

    pub fn is_capturing_text(&self) -> bool {
        self.answering.is_some()
    }

    pub fn on_key(
        &mut self,
        key: KeyEvent,
        company_id: &CompanyId,
        api_level: u32,
    ) -> Option<InboxEffect> {
        if api_level < INBOX_API_LEVEL {
            return None;
        }
        if let Some(mode) = self.answering.as_mut() {
            match mode {
                AnswerMode::Question { item_id, draft, .. } => match key.code {
                    KeyCode::Esc => {
                        self.answering = None;
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Backspace => {
                        draft.pop();
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Enter => {
                        let text = draft.trim().to_owned();
                        if text.is_empty() || self.busy {
                            return Some(InboxEffect::Handled);
                        }
                        let id = item_id.clone();
                        self.busy = true;
                        self.error = None;
                        return Some(InboxEffect::Calls(vec![InboxCall::Answer {
                            company_id: company_id.clone(),
                            item_id: id,
                            choice: None,
                            body: Some(text),
                        }]));
                    }
                    KeyCode::Char(c) => {
                        draft.push(c);
                        return Some(InboxEffect::Handled);
                    }
                    _ => return Some(InboxEffect::Handled),
                },
                AnswerMode::Decision {
                    item_id,
                    options,
                    chosen,
                    ..
                } => match key.code {
                    KeyCode::Esc => {
                        self.answering = None;
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Left | KeyCode::Char('h') | KeyCode::Up | KeyCode::Char('k') => {
                        *chosen = chosen.saturating_sub(1);
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Down | KeyCode::Char('j') => {
                        if !options.is_empty() {
                            *chosen = (*chosen + 1).min(options.len() - 1);
                        }
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Enter => {
                        if self.busy {
                            return Some(InboxEffect::Handled);
                        }
                        if let Some(opt) = options.get(*chosen).cloned() {
                            let id = item_id.clone();
                            self.busy = true;
                            self.error = None;
                            return Some(InboxEffect::Calls(vec![InboxCall::Answer {
                                company_id: company_id.clone(),
                                item_id: id,
                                choice: Some(opt),
                                body: None,
                            }]));
                        }
                        return Some(InboxEffect::Handled);
                    }
                    _ => return Some(InboxEffect::Handled),
                },
                AnswerMode::Feedback {
                    item_id,
                    run_id,
                    rating,
                    draft,
                    ..
                } => match key.code {
                    KeyCode::Esc => {
                        self.answering = None;
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Backspace => {
                        draft.pop();
                        return Some(InboxEffect::Handled);
                    }
                    KeyCode::Enter => {
                        if self.busy {
                            return Some(InboxEffect::Handled);
                        }
                        let id = item_id.clone();
                        let rid = run_id.clone();
                        let r = *rating;
                        let note = draft.trim().to_owned();
                        self.busy = true;
                        self.error = None;
                        return Some(InboxEffect::Calls(vec![InboxCall::Feedback {
                            company_id: company_id.clone(),
                            run_id: rid,
                            item_id: id,
                            rating: r,
                            note,
                        }]));
                    }
                    KeyCode::Char(c) => {
                        draft.push(c);
                        return Some(InboxEffect::Handled);
                    }
                    _ => return Some(InboxEffect::Handled),
                },
            }
        }

        if let Some(latched) = self.latch {
            if latched == key.code {
                return Some(InboxEffect::Handled);
            }
            self.latch = None;
        }

        let ordered = ordered_items(&self.items);
        let len = ordered.len();
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.index = (self.index + 1).min(len.saturating_sub(1));
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.index = self.index.saturating_sub(1);
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.index = 0;
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.index = len.saturating_sub(1);
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('r') => {
                if self.busy {
                    return Some(InboxEffect::Handled);
                }
                let Some(item) = ordered.get(self.index) else {
                    return Some(InboxEffect::Handled);
                };
                if item.read_at.is_some() && (item.done_at.is_some() || item.kind.needs_answer()) {
                    return Some(InboxEffect::Handled);
                }
                let id = item.id.clone();
                self.latch = Some(key.code);
                self.busy = true;
                self.error = None;
                Some(InboxEffect::Calls(vec![InboxCall::MarkRead {
                    company_id: company_id.clone(),
                    item_id: id,
                }]))
            }
            KeyCode::Char('R') => {
                if self.busy || self.unread_count == 0 {
                    return Some(InboxEffect::Handled);
                }
                self.latch = Some(key.code);
                self.busy = true;
                self.error = None;
                Some(InboxEffect::Calls(vec![InboxCall::MarkAllRead {
                    company_id: company_id.clone(),
                }]))
            }
            KeyCode::Char('a') | KeyCode::Enter => {
                let Some(item) = ordered.get(self.index) else {
                    return Some(InboxEffect::Handled);
                };
                if item.done_at.is_some() {
                    return Some(InboxEffect::Handled);
                }
                match item.kind {
                    InboxItemKind::Question => {
                        self.answering = Some(AnswerMode::Question {
                            item_id: item.id.clone(),
                            title: item.title.clone(),
                            draft: String::new(),
                        });
                        Some(InboxEffect::Handled)
                    }
                    InboxItemKind::Decision if !item.options.is_empty() => {
                        self.answering = Some(AnswerMode::Decision {
                            item_id: item.id.clone(),
                            title: item.title.clone(),
                            options: item.options.clone(),
                            chosen: 0,
                        });
                        Some(InboxEffect::Handled)
                    }
                    InboxItemKind::SkillProposal => {
                        self.notice = Some(
                            "Review and approve skill proposals in Memory → Proposals (press m, then p)."
                                .into(),
                        );
                        Some(InboxEffect::Handled)
                    }
                    _ => Some(InboxEffect::Handled),
                }
            }
            KeyCode::Char('+') | KeyCode::Char('-') => {
                if api_level < SKILLS_API_LEVEL || self.busy {
                    return Some(InboxEffect::Handled);
                }
                let Some(item) = ordered.get(self.index) else {
                    return Some(InboxEffect::Handled);
                };
                let Some(run_id) = item.run_id.clone() else {
                    return Some(InboxEffect::Handled);
                };
                let rating = if key.code == KeyCode::Char('+') {
                    RunFeedbackRating::Up
                } else {
                    RunFeedbackRating::Down
                };
                self.answering = Some(AnswerMode::Feedback {
                    item_id: item.id.clone(),
                    run_id,
                    rating,
                    title: item.title.clone(),
                    draft: String::new(),
                });
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('e') => {
                if let Some(item) = ordered.get(self.index) {
                    if self.expanded_id.as_ref() == Some(&item.id) {
                        self.expanded_id = None;
                    } else {
                        self.expanded_id = Some(item.id.clone());
                    }
                }
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('f') => {
                if self.loading {
                    return Some(InboxEffect::Handled);
                }
                self.latch = Some(key.code);
                Some(InboxEffect::Calls(self.request_list(company_id)))
            }
            _ => None,
        }
    }
}

pub fn keybar(app: &AppState) -> String {
    if let Some(mode) = &app.inbox.answering {
        return match mode {
            AnswerMode::Question { .. } => "Enter Send  Esc Cancel  Type your answer".into(),
            AnswerMode::Decision { .. } => "←/→ Pick option  Enter Choose  Esc Cancel".into(),
            AnswerMode::Feedback { .. } => {
                "Enter Save feedback  Esc Cancel  Optional one-line note".into()
            }
        };
    }
    if app.api_level >= SKILLS_API_LEVEL {
        "j/k Move  e More/less  r Mark read  R Mark all  a Answer  +/- Rate  f Refresh".into()
    } else {
        "j/k Move  e More/less  r Mark read  R Mark all read  a Answer  f Refresh".into()
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if app.api_level < INBOX_API_LEVEL {
        let lines = vec![
            bold("Inbox", palette),
            Line::raw(""),
            muted_line(
                "Update zerohead on this computer to use the Inbox.",
                palette,
            ),
        ];
        paint(frame, area, lines, 0, palette);
        return;
    }
    let connected = matches!(app.connection, ConnectionStatus::Connected);
    if !app.inbox.loaded {
        let lines = if connected {
            vec![
                bold("One moment.", palette),
                Line::raw(""),
                muted_line("Loading your Inbox.", palette),
            ]
        } else {
            vec![
                bold("Inbox", palette),
                Line::raw(""),
                muted_line("Not connected to zerohead yet.", palette),
            ]
        };
        paint(frame, area, lines, 0, palette);
        return;
    }

    let ordered = ordered_items(&app.inbox.items);
    let selected_idx = app.inbox.index.min(ordered.len().saturating_sub(1));

    let mut left = Vec::new();
    left.push(bold("Inbox", palette));
    let sub = if app.inbox.needs_count == 0 && app.inbox.unread_count == 0 {
        "You are all caught up.".to_owned()
    } else {
        format!(
            "{} needing you · {} unread",
            app.inbox.needs_count, app.inbox.unread_count
        )
    };
    left.push(muted_line(&sub, palette));
    if let Some(err) = &app.inbox.error {
        left.push(text_line(err, palette));
    } else if let Some(notice) = &app.inbox.notice {
        left.push(muted_line(notice, palette));
    }
    left.push(Line::raw(""));

    if ordered.is_empty() {
        left.push(muted_line("Nothing waiting for you right now.", palette));
        paint(frame, area, left, 0, palette);
        return;
    }

    let mut last_group: Option<&str> = None;
    let mut selected_row_line = 0usize;
    let list_width = usize::from(area.width.saturating_sub(4)).max(20);
    for (idx, item) in ordered.iter().enumerate() {
        let group = if item.done_at.is_none() && item.kind.needs_answer() {
            "NEEDS YOU"
        } else if item.done_at.is_none() && item.read_at.is_none() {
            "TO READ"
        } else {
            "EARLIER"
        };
        if last_group != Some(group) {
            if last_group.is_some() {
                left.push(Line::raw(""));
            }
            let style = if group == "NEEDS YOU" {
                Style::default()
                    .fg(palette.light)
                    .add_modifier(Modifier::BOLD)
            } else {
                muted_style(palette).add_modifier(Modifier::BOLD)
            };
            left.push(Line::from(Span::styled(group, style)));
            last_group = Some(group);
        }
        let selected = idx == selected_idx;
        if selected {
            selected_row_line = left.len();
        }
        let marker = if item.read_at.is_none() && item.done_at.is_none() {
            "● "
        } else {
            "  "
        };
        let label = format!("{marker}[{}] {}", kind_label(item.kind), clean(&item.title));
        let row_style = if selected {
            text_style(palette)
                .bg(palette.current_bg)
                .add_modifier(Modifier::BOLD)
        } else if group == "EARLIER" {
            muted_style(palette)
        } else {
            text_style(palette)
        };
        left.push(Line::from(Span::styled(fit(&label, list_width), row_style)));
    }

    let mut right = Vec::new();
    if let Some(item) = ordered.get(selected_idx) {
        right.push(bold(&clean(&item.title), palette));
        let who = item
            .agent_id
            .as_ref()
            .and_then(|id| app.company_data.known().find(|a| a.id == *id))
            .map(|a| a.name.as_str())
            .unwrap_or("zerohead");
        let meta = format!(
            "{} · {} · {}",
            kind_label(item.kind),
            who,
            ago_words(item.updated_at, now_ms)
        );
        right.push(muted_line(&meta, palette));
        right.push(Line::raw(""));
        if !item.body.trim().is_empty() {
            let expanded = app.inbox.expanded_id.as_ref() == Some(&item.id);
            let (preview, truncated) = body_preview(
                &item.body,
                item.done_at.is_none() && item.kind.needs_answer(),
            );
            if truncated && !expanded {
                right.push(Line::from(Span::styled(
                    clean(&preview),
                    secondary_style(palette),
                )));
                right.push(muted_line("Press e to show full update.", palette));
            } else {
                for line in item.body.lines() {
                    right.push(Line::from(Span::styled(
                        clean(line),
                        secondary_style(palette),
                    )));
                }
                if truncated {
                    right.push(muted_line("Press e to show less.", palette));
                }
            }
            right.push(Line::raw(""));
        }
        if !item.options.is_empty() {
            right.push(muted_line("Options:", palette));
            for opt in &item.options {
                right.push(text_line(format!("  • {}", clean(opt)), palette));
            }
            right.push(Line::raw(""));
        }
    }

    if let Some(mode) = &app.inbox.answering {
        right.push(Line::raw(""));
        match mode {
            AnswerMode::Question { draft, .. } => {
                right.push(bold("Your answer:", palette));
                right.push(text_line(format!("> {draft}_"), palette));
            }
            AnswerMode::Decision {
                options, chosen, ..
            } => {
                right.push(bold("Pick an option:", palette));
                let mut spans = Vec::new();
                for (i, opt) in options.iter().enumerate() {
                    if i > 0 {
                        spans.push(Span::raw("  "));
                    }
                    let style = if i == *chosen {
                        text_style(palette)
                            .bg(palette.current_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        muted_style(palette)
                    };
                    spans.push(Span::styled(format!("[{}]", clean(opt)), style));
                }
                right.push(Line::from(spans));
            }
            AnswerMode::Feedback {
                rating,
                title,
                draft,
                ..
            } => {
                let label = match rating {
                    RunFeedbackRating::Up => {
                        format!("👍 Good run ({}): optional note", clean(title))
                    }
                    RunFeedbackRating::Down => {
                        format!("👎 Needs work ({}): optional note", clean(title))
                    }
                };
                right.push(bold(&label, palette));
                right.push(text_line(format!("> {}_", clean(draft)), palette));
            }
        }
    }

    let offset = into_view(selected_row_line, area.height, left.len());
    paint_split(frame, area, left, right, offset, palette);
}

/// Builds a concise opening preview for a long or structured Inbox body in the TUI detail pane.
fn body_preview(body: &str, needs_answer: bool) -> (String, bool) {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return (String::new(), false);
    }
    let max_chars = if needs_answer { 320 } else { 220 };
    let max_lines = if needs_answer { 4 } else { 3 };
    let mut non_empty = 0usize;
    let mut structured = false;
    for line in trimmed.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        non_empty += 1;
        if t.starts_with("```")
            || t.starts_with("~~~")
            || t.starts_with("# ")
            || t.starts_with("## ")
            || t.starts_with("### ")
            || t == "---"
            || t == "***"
        {
            structured = true;
        }
    }
    if !structured && trimmed.chars().count() <= max_chars && non_empty <= max_lines {
        return (trimmed.to_owned(), false);
    }

    let mut in_fence = false;
    let mut parts: Vec<String> = Vec::new();
    let mut in_lead = false;
    for line in trimmed.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if t.is_empty() || t == "---" || t == "***" {
            if in_lead {
                break;
            }
            continue;
        }
        if in_lead && (t.starts_with("# ") || t.starts_with("## ") || t.starts_with("### ")) {
            break;
        }
        let plain = t
            .trim_start_matches('#')
            .trim_start_matches(['>', '-', '*', ' '])
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        if plain.is_empty() {
            continue;
        }
        parts.push(plain);
        in_lead = true;
        if parts.join(" ").chars().count() >= max_chars {
            break;
        }
    }
    let joined = parts.join(" ");
    let text = if joined.is_empty() {
        trimmed.lines().next().unwrap_or(trimmed).trim().to_owned()
    } else {
        joined
    };
    if text.chars().count() <= max_chars {
        return (text, true);
    }
    let slice: String = text.chars().take(max_chars).collect();
    let trimmed_slice = slice.trim_end();
    let cut = match trimmed_slice.rfind(' ') {
        Some(pos) if pos > (trimmed_slice.len() * 3) / 5 => &trimmed_slice[..pos],
        _ => trimmed_slice,
    };
    (
        format!(
            "{}…",
            cut.trim_end_matches([',', ':', ';', '.', '-', '–', '—'])
                .trim_end()
        ),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::{InboxItemSource, InboxListResult};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn item(
        id: &str,
        kind: InboxItemKind,
        read_at: Option<i64>,
        done_at: Option<i64>,
    ) -> InboxItem {
        InboxItem {
            id: InboxItemId::from(id),
            kind,
            source: InboxItemSource::Agent,
            title: format!("Item {id}"),
            body: "Details".into(),
            options: if kind == InboxItemKind::Decision {
                vec!["Yes".into(), "No".into()]
            } else {
                Vec::new()
            },
            agent_id: None,
            task_id: None,
            run_id: None,
            routine_id: None,
            approval_id: None,
            connector_id: None,
            proposal_id: None,
            read_at,
            done_at,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn r_marks_read_and_a_answers_question_and_decision() {
        let c = CompanyId::from("c1");
        let mut st = InboxState::default();
        assert!(st.ensure_loaded(&c, INBOX_API_LEVEL - 1).is_empty());
        assert_eq!(st.ensure_loaded(&c, INBOX_API_LEVEL).len(), 1);
        st.apply(
            InboxResult::Listed(Ok(InboxListResult {
                items: vec![
                    item("note-1", InboxItemKind::Note, None, None),
                    item("dec-1", InboxItemKind::Decision, None, None),
                ],
                unread_count: 2,
                needs_count: 1,
            })),
            Some(&c),
        );
        // Needs you (`dec-1`) sorts before To read (`note-1`).
        let eff = st.on_key(key(KeyCode::Char('a')), &c, INBOX_API_LEVEL);
        assert_eq!(eff, Some(InboxEffect::Handled));
        assert!(matches!(st.answering, Some(AnswerMode::Decision { .. })));

        // Move right to "No" and press Enter -> Answer call with choice "No".
        st.on_key(key(KeyCode::Right), &c, INBOX_API_LEVEL);
        let eff = st.on_key(key(KeyCode::Enter), &c, INBOX_API_LEVEL);
        assert_eq!(
            eff,
            Some(InboxEffect::Calls(vec![InboxCall::Answer {
                company_id: c.clone(),
                item_id: InboxItemId::from("dec-1"),
                choice: Some("No".into()),
                body: None,
            }]))
        );

        // Close answering, move down to note-1, press r -> MarkRead call.
        st.busy = false;
        st.answering = None;
        st.on_key(key(KeyCode::Char('j')), &c, INBOX_API_LEVEL);
        let eff = st.on_key(key(KeyCode::Char('r')), &c, INBOX_API_LEVEL);
        assert_eq!(
            eff,
            Some(InboxEffect::Calls(vec![InboxCall::MarkRead {
                company_id: c,
                item_id: InboxItemId::from("note-1"),
            }]))
        );
    }

    #[test]
    fn skill_proposal_label_and_plus_minus_run_feedback_are_gated_at_skills_api_level() {
        assert_eq!(kind_label(InboxItemKind::SkillProposal), "Skill proposal");

        let c = CompanyId::from("c1");
        let mut st = InboxState::default();
        let mut it = item("run-item", InboxItemKind::RoutineResult, None, None);
        it.run_id = Some(RunId::from("r1"));
        st.apply(
            InboxResult::Listed(Ok(InboxListResult {
                items: vec![it],
                unread_count: 1,
                needs_count: 0,
            })),
            Some(&c),
        );

        // Below SKILLS_API_LEVEL, `+` does not enter feedback mode.
        st.on_key(key(KeyCode::Char('+')), &c, SKILLS_API_LEVEL - 1);
        assert!(st.answering.is_none());

        // At SKILLS_API_LEVEL, `+` opens feedback mode and Enter sends skills.feedback.
        st.on_key(key(KeyCode::Char('+')), &c, SKILLS_API_LEVEL);
        assert!(matches!(
            st.answering,
            Some(AnswerMode::Feedback {
                rating: RunFeedbackRating::Up,
                ..
            })
        ));
        st.on_key(key(KeyCode::Char('o')), &c, SKILLS_API_LEVEL);
        st.on_key(key(KeyCode::Char('k')), &c, SKILLS_API_LEVEL);
        let eff = st.on_key(key(KeyCode::Enter), &c, SKILLS_API_LEVEL);
        assert_eq!(
            eff,
            Some(InboxEffect::Calls(vec![InboxCall::Feedback {
                company_id: c,
                run_id: RunId::from("r1"),
                item_id: InboxItemId::from("run-item"),
                rating: RunFeedbackRating::Up,
                note: "ok".into(),
            }]))
        );
    }

    #[test]
    fn body_preview_collapses_verbose_updates_and_e_toggles_expansion() {
        let short = body_preview("Ready to review.", false);
        assert_eq!(short, ("Ready to review.".into(), false));

        let long = "**Shipped the doc fixes.**\n\n### Details\n- Updated README.\n\n```diff\n+Antigravity\n```";
        let (preview, truncated) = body_preview(long, false);
        assert!(truncated);
        assert_eq!(preview, "Shipped the doc fixes.");

        let c = CompanyId::from("c1");
        let mut st = InboxState::default();
        let mut it = item("long-1", InboxItemKind::InReview, None, None);
        it.body = long.into();
        st.apply(
            InboxResult::Listed(Ok(InboxListResult {
                items: vec![it],
                unread_count: 1,
                needs_count: 0,
            })),
            Some(&c),
        );
        assert!(st.expanded_id.is_none());
        st.on_key(key(KeyCode::Char('e')), &c, INBOX_API_LEVEL);
        assert_eq!(st.expanded_id, Some(InboxItemId::from("long-1")));
        st.on_key(key(KeyCode::Char('e')), &c, INBOX_API_LEVEL);
        assert!(st.expanded_id.is_none());
    }
}
