//! Inbox (`plan/29` milestone 6, API level 31): the owner's Inbox in the terminal UI.
//! Two main parts — Needs you (open until answered) and To read (unread informational items) —
//! plus Earlier (read/done items kept 30 days). `r` marks the selected item read, `R` marks all
//! read, and `a` answers an open question or decision.

use std::collections::HashMap;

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
use crate::screens::wrapped_line_count;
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
    pub detail_scroll: u16,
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
                        let prev_idx = self.index;
                        self.index = self.index.min(self.items.len().saturating_sub(1));
                        if self.index != prev_idx {
                            self.detail_scroll = 0;
                        }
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
                let next = (self.index + 1).min(len.saturating_sub(1));
                if next != self.index {
                    self.index = next;
                    self.detail_scroll = 0;
                }
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let next = self.index.saturating_sub(1);
                if next != self.index {
                    self.index = next;
                    self.detail_scroll = 0;
                }
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('g') | KeyCode::Home => {
                if self.index != 0 {
                    self.index = 0;
                    self.detail_scroll = 0;
                }
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('G') | KeyCode::End => {
                let next = len.saturating_sub(1);
                if self.index != next {
                    self.index = next;
                    self.detail_scroll = 0;
                }
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('J') => {
                self.detail_scroll = self.detail_scroll.saturating_add(1);
                Some(InboxEffect::Handled)
            }
            KeyCode::Char('K') => {
                self.detail_scroll = self.detail_scroll.saturating_sub(1);
                Some(InboxEffect::Handled)
            }
            KeyCode::PageDown => {
                self.detail_scroll = self.detail_scroll.saturating_add(6);
                Some(InboxEffect::Handled)
            }
            KeyCode::PageUp => {
                self.detail_scroll = self.detail_scroll.saturating_sub(6);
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
                    self.detail_scroll = 0;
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
    let ordered = ordered_items(&app.inbox.items);
    let selected = ordered.get(app.inbox.index.min(ordered.len().saturating_sub(1)));
    let (selected_truncated, selected_expanded) = match selected {
        Some(item) if !item.body.trim().is_empty() => {
            let names = entity_names_from_app(app);
            let display_title = clean_inbox_text(&item.title, &names, true);
            let display_body = clean_inbox_text(&item.body, &names, false);
            let (_, truncated) = body_preview(
                &display_body,
                &display_title,
                item.done_at.is_none() && item.kind.needs_answer(),
            );
            let expanded = truncated && app.inbox.expanded_id.as_ref() == Some(&item.id);
            (truncated, expanded)
        }
        _ => (false, false),
    };
    let mut parts = vec!["j/k Move"];
    if selected_expanded {
        parts.push("e Less");
        parts.push("J/K Scroll");
    } else if selected_truncated {
        parts.push("e More");
    }
    parts.push("r Read");
    parts.push("R All");
    parts.push("a Answer");
    if app.api_level >= SKILLS_API_LEVEL {
        parts.push("+/- Rate");
    }
    // Keep total width <= 72 so ui.rs appending `  q Quit` stays within 80 columns.
    if !selected_expanded || app.api_level < SKILLS_API_LEVEL {
        parts.push("f Refresh");
    }
    parts.join("  ")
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
    let names = entity_names_from_app(app);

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
        let display_title = clean_inbox_text(&item.title, &names, true);
        let label = format!(
            "{marker}[{}] {}",
            kind_label(item.kind),
            clean(&display_title)
        );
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
        let display_title = clean_inbox_text(&item.title, &names, true);
        let display_body = clean_inbox_text(&item.body, &names, false);
        right.push(bold(&clean(&display_title), palette));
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
        if !display_body.trim().is_empty() {
            let expanded = app.inbox.expanded_id.as_ref() == Some(&item.id);
            let (preview, truncated) = body_preview(
                &display_body,
                &display_title,
                item.done_at.is_none() && item.kind.needs_answer(),
            );
            if !preview.is_empty() || truncated {
                if truncated && !expanded {
                    right.push(Line::from(Span::styled(
                        clean(&preview),
                        secondary_style(palette),
                    )));
                    right.push(muted_line("Press e to show full update.", palette));
                } else {
                    for line in display_body.lines() {
                        right.push(Line::from(Span::styled(
                            clean(line),
                            secondary_style(palette),
                        )));
                    }
                    if truncated {
                        right.push(muted_line(
                            "Press J/K or PgUp/PgDn to scroll, e to show less.",
                            palette,
                        ));
                    }
                }
                right.push(Line::raw(""));
            }
        }
        if !item.options.is_empty() {
            right.push(muted_line("Options:", palette));
            for opt in &item.options {
                let display_opt = clean_inbox_text(opt, &names, true);
                right.push(text_line(format!("  • {}", clean(&display_opt)), palette));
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
                    let display_opt = clean_inbox_text(opt, &names, true);
                    spans.push(Span::styled(format!("[{}]", clean(&display_opt)), style));
                }
                right.push(Line::from(spans));
            }
            AnswerMode::Feedback {
                rating,
                title,
                draft,
                ..
            } => {
                let display_title = clean_inbox_text(title, &names, true);
                let label = match rating {
                    RunFeedbackRating::Up => {
                        format!("👍 Good run ({}): optional note", clean(&display_title))
                    }
                    RunFeedbackRating::Down => {
                        format!("👎 Needs work ({}): optional note", clean(&display_title))
                    }
                };
                right.push(bold(&label, palette));
                right.push(text_line(format!("> {}_", clean(draft)), palette));
            }
        }
    }

    let max_list_h = if area.height <= 6 {
        (area.height / 2).max(1)
    } else {
        ((area.height * 2) / 5)
            .max(5)
            .min(area.height.saturating_sub(5))
    };
    let list_h = u16::try_from(left.len())
        .unwrap_or(u16::MAX)
        .min(max_list_h);
    let list_scroll = into_view(selected_row_line, list_h, 1);
    paint(
        frame,
        Rect::new(area.x, area.y, area.width, list_h),
        left,
        list_scroll,
        palette,
    );

    let remaining_y = area.y + list_h;
    let remaining_h = area.height.saturating_sub(list_h);
    if remaining_h > 1 {
        let sep = Line::from(Span::styled(
            "─".repeat(usize::from(area.width)),
            muted_style(palette),
        ));
        paint(
            frame,
            Rect::new(area.x, remaining_y, area.width, 1),
            vec![sep],
            0,
            palette,
        );
        let detail_area = Rect::new(area.x, remaining_y + 1, area.width, remaining_h - 1);
        let wrapped_rows = wrapped_line_count(&right, detail_area.width);
        let max_scroll =
            u16::try_from(wrapped_rows.saturating_sub(usize::from(detail_area.height)))
                .unwrap_or(u16::MAX);
        let detail_scroll = if app.inbox.answering.is_some() {
            max_scroll
        } else {
            app.inbox.detail_scroll.min(max_scroll)
        };
        paint(frame, detail_area, right, detail_scroll, palette);
    } else if remaining_h == 1 {
        paint(
            frame,
            Rect::new(area.x, remaining_y, area.width, 1),
            right,
            0,
            palette,
        );
    }
}

fn entity_names_from_app(app: &AppState) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for agent in app.company_data.known() {
        let trimmed = agent.name.trim();
        if !trimmed.is_empty() {
            names.insert(agent.id.as_str().to_ascii_lowercase(), trimmed.to_owned());
        }
    }
    for team in &app.company_data.teams {
        let trimmed = team.name.trim();
        if !trimmed.is_empty() {
            names.insert(team.id.as_str().to_ascii_lowercase(), trimmed.to_owned());
        }
    }
    for task in &app.company_data.tasks {
        names.insert(
            task.id.as_str().to_ascii_lowercase(),
            format!("#{}", task.number),
        );
    }
    for project in &app.company_data.projects {
        let trimmed = project.name.trim();
        if !trimmed.is_empty() {
            names.insert(project.id.as_str().to_ascii_lowercase(), trimmed.to_owned());
        }
    }
    for connector in &app.company_data.connectors {
        let trimmed = connector.name.trim();
        if !trimmed.is_empty() {
            names.insert(
                connector.id.as_str().to_ascii_lowercase(),
                trimmed.to_owned(),
            );
        }
    }
    names
}

fn is_uuid_bytes(b: &[u8]) -> bool {
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_uuid_v7_bytes(b: &[u8]) -> bool {
    is_uuid_bytes(b) && b[14] == b'7' && matches!(b[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
}

fn contains_uuid(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 36 {
        return false;
    }
    for i in 0..=b.len() - 36 {
        if b[i + 8] == b'-' && is_uuid_bytes(&b[i..i + 36]) {
            return true;
        }
    }
    false
}

fn is_ident_boundary(b: &[u8], idx: usize) -> bool {
    match b.get(idx) {
        None => true,
        Some(&c) => !c.is_ascii_alphanumeric() && !matches!(c, b'_' | b'-' | b'/'),
    }
}

fn scan_url(line: &str, start: usize) -> usize {
    let b = line.as_bytes();
    let mut i = start;
    let mut paren_depth = 0usize;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() || matches!(c, b']' | b'>' | b'"' | b'\'' | b'`') {
            break;
        }
        if c == b'(' {
            paren_depth += 1;
            i += 1;
        } else if c == b')' {
            if paren_depth == 0 {
                break;
            }
            paren_depth -= 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    i
}

fn find_matching_paren(line: &str, open_idx: usize) -> Option<usize> {
    let b = line.as_bytes();
    let mut depth = 1usize;
    let mut i = open_idx + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() => i += 2,
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn split_top_level_commas(inner: &str) -> Vec<&str> {
    let b = inner.as_bytes();
    let mut parts = Vec::new();
    let mut seg_start = 0usize;
    let mut paren_depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        if (b[i..].starts_with(b"http://") || b[i..].starts_with(b"https://"))
            && (i == 0 || is_ident_boundary(b, i - 1))
        {
            i = scan_url(inner, i);
            continue;
        }
        match b[i] {
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            b',' if paren_depth == 0 => {
                parts.push(&inner[seg_start..i]);
                i += 1;
                seg_start = i;
            }
            _ => i += 1,
        }
    }
    parts.push(&inner[seg_start..]);
    parts
}

fn uuid_from_only_segment(seg: &str) -> Option<String> {
    let mut s = seg.trim();
    if s.is_empty() {
        return None;
    }
    for prefix in [
        "agent_id",
        "team_id",
        "task_id",
        "run_id",
        "approval_id",
        "connector_id",
        "routine_id",
        "project_id",
        "proposal_id",
        "agent",
        "team",
        "task",
        "run",
        "approval",
        "connector",
        "routine",
        "project",
        "id",
    ] {
        if s.len() > prefix.len()
            && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            let rest = &s[prefix.len()..];
            if let Some(after) = rest
                .strip_prefix(':')
                .or_else(|| rest.strip_prefix('='))
                .or_else(|| rest.strip_prefix(' '))
            {
                s = after.trim();
                break;
            }
        }
    }
    if let Some(inner) = s.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
        s = inner.trim();
    }
    if is_uuid_bytes(s.as_bytes()) {
        Some(s.to_ascii_lowercase())
    } else {
        None
    }
}

fn ends_with_markdown_prefix(out: &str) -> bool {
    let Some(without_space) = out.strip_suffix(' ') else {
        return false;
    };
    let trimmed = without_space.trim_start_matches([' ', '\t']);
    if trimmed.is_empty() || matches!(trimmed, "-" | "*" | "+" | ">") {
        return true;
    }
    if trimmed.bytes().all(|c| c == b'#') && trimmed.len() <= 6 {
        return true;
    }
    if let Some(digits) = trimmed
        .strip_suffix('.')
        .or_else(|| trimmed.strip_suffix(')'))
        && !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    false
}

/// CommonMark §4.5 fenced code block tracker. Returns `(in_fence, opened_info)`.
fn step_fence(line: &str, fence: &mut Option<(u8, usize)>) -> (bool, Option<String>) {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent <= 3 {
        let rest = &trimmed_cr[indent..];
        if let Some(&ch) = rest.as_bytes().first()
            && matches!(ch, b'`' | b'~')
        {
            let len = rest.bytes().take_while(|&c| c == ch).count();
            let tail = &rest[len..];
            match *fence {
                None => {
                    if len >= 3 && (ch == b'~' || !tail.contains('`')) {
                        *fence = Some((ch, len));
                        return (true, Some(tail.trim().to_owned()));
                    }
                }
                Some((open_ch, open_len)) => {
                    if ch == open_ch
                        && len >= open_len
                        && tail.bytes().all(|c| c == b' ' || c == b'\t')
                    {
                        *fence = None;
                        return (true, None);
                    }
                }
            }
        }
    }
    (fence.is_some(), None)
}

fn clean_inbox_line(line: &str, names: &HashMap<String, String>) -> String {
    if !contains_uuid(line) {
        return line.to_owned();
    }
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'('
            && i > 0
            && b[i - 1] == b']'
            && let Some(end) = find_matching_paren(line, i)
        {
            out.push_str(&line[i..=end]);
            i = end + 1;
            continue;
        }
        if (b[i..].starts_with(b"http://") || b[i..].starts_with(b"https://"))
            && (i == 0 || is_ident_boundary(b, i - 1))
        {
            let end = scan_url(line, i);
            out.push_str(&line[i..end]);
            i = end;
            continue;
        }
        if b[i] == b'('
            && let Some(end) = find_matching_paren(line, i)
        {
            let inner = &line[i + 1..end];
            let trimmed_inner = inner.trim();
            let starts_with_url = trimmed_inner.starts_with("http://")
                || trimmed_inner.starts_with("https://")
                || trimmed_inner.starts_with("<http://")
                || trimmed_inner.starts_with("<https://");
            if !starts_with_url && contains_uuid(inner) {
                let mut changed = false;
                let mut kept = Vec::new();
                for seg in split_top_level_commas(inner) {
                    if let Some(uuid) = uuid_from_only_segment(seg)
                        && (names.contains_key(&uuid) || is_uuid_v7_bytes(uuid.as_bytes()))
                    {
                        changed = true;
                        continue;
                    }
                    let trimmed_seg = seg.trim();
                    let cleaned = clean_inbox_line(trimmed_seg, names);
                    if cleaned != trimmed_seg {
                        changed = true;
                    }
                    if !cleaned.is_empty() {
                        kept.push(cleaned);
                    }
                }
                if changed {
                    if kept.is_empty() {
                        if out.ends_with(' ') && !ends_with_markdown_prefix(&out) {
                            out.pop();
                        } else if b.get(end + 1) == Some(&b' ') {
                            i = end + 2;
                            continue;
                        }
                    } else {
                        out.push('(');
                        out.push_str(&kept.join(", "));
                        out.push(')');
                    }
                    i = end + 1;
                    continue;
                }
            }
        }
        if b[i] == b'`'
            && i + 38 <= b.len()
            && b[i + 37] == b'`'
            && is_uuid_bytes(&b[i + 1..i + 37])
        {
            let key = line[i + 1..i + 37].to_ascii_lowercase();
            if let Some(name) = names.get(&key) {
                out.push_str(name);
                i += 38;
                continue;
            }
        }
        if i + 36 <= b.len()
            && is_uuid_bytes(&b[i..i + 36])
            && (i == 0 || is_ident_boundary(b, i - 1))
            && is_ident_boundary(b, i + 36)
        {
            let key = line[i..i + 36].to_ascii_lowercase();
            if let Some(name) = names.get(&key) {
                out.push_str(name);
                i += 36;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Client-side fallback UUID cleaner for older servers and for displayed decision option labels.
fn clean_inbox_text(
    text: &str,
    names: &HashMap<String, String>,
    fallback_if_empty: bool,
) -> String {
    if !contains_uuid(text) {
        return text.to_owned();
    }
    let mut result = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            result.push('\n');
        }
        let (in_fence, _) = step_fence(line, &mut fence);
        if in_fence || !contains_uuid(line) {
            result.push_str(line);
            continue;
        }
        result.push_str(&clean_inbox_line(line, names));
    }
    if fallback_if_empty && result.trim().is_empty() {
        text.to_owned()
    } else {
        result
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &trimmed_cr[indent..];
    let Some(&ch) = rest.as_bytes().first() else {
        return false;
    };
    if !matches!(ch, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &c in rest.as_bytes() {
        if c == ch {
            count += 1;
        } else if !matches!(c, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

fn is_atx_heading(line: &str) -> bool {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &trimmed_cr[indent..];
    let hashes = rest.bytes().take_while(|&c| c == b'#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    let after = &rest[hashes..];
    after.is_empty() || after.starts_with(' ') || after.starts_with('\t')
}

fn is_table_divider(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || !t.contains('-') || !t.contains('|') {
        return false;
    }
    let mut cells = 0usize;
    for raw_cell in t
        .strip_prefix('|')
        .unwrap_or(t)
        .strip_suffix('|')
        .unwrap_or(t)
        .split('|')
    {
        let cell = raw_cell.trim();
        let inner = cell
            .strip_prefix(':')
            .unwrap_or(cell)
            .strip_suffix(':')
            .unwrap_or(cell);
        if inner.len() < 3 || !inner.bytes().all(|c| c == b'-') {
            return false;
        }
        cells += 1;
    }
    cells >= 1
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.contains('|') && (t.starts_with('|') || t.ends_with('|') || t.split('|').count() >= 3)
}

fn is_indented_code(line: &str) -> bool {
    let rest = if let Some(r) = line.strip_prefix("    ") {
        r
    } else if let Some(r) = line.strip_prefix('\t') {
        r
    } else {
        return false;
    };
    !rest.trim().is_empty()
}

fn strip_markdown_links(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let is_image = b[i] == b'!' && b.get(i + 1) == Some(&b'[');
        if is_image || b[i] == b'[' {
            let open_bracket = if is_image { i + 1 } else { i };
            if let Some(rel_close) = text[open_bracket + 1..].find(']') {
                let close_bracket = open_bracket + 1 + rel_close;
                if b.get(close_bracket + 1) == Some(&b'(')
                    && let Some(close_paren) = find_matching_paren(text, close_bracket + 1)
                {
                    out.push_str(&text[open_bracket + 1..close_bracket]);
                    i = close_paren + 1;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_delimited(text: &str, delim: &str, word_bounded: bool) -> String {
    let bytes = text.as_bytes();
    let dlen = delim.len();
    let dbyte = delim.as_bytes()[0];
    let single = dlen == 1;
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if text[i..].starts_with(delim) {
            let left_ok = if single {
                let not_dup_left = i == 0 || bytes[i - 1] != dbyte;
                let not_dup_right = bytes.get(i + 1) != Some(&dbyte);
                let not_ws_right = bytes.get(i + 1).is_some_and(|c| !c.is_ascii_whitespace());
                let word_ok = !word_bounded
                    || i == 0
                    || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_');
                not_dup_left && not_dup_right && not_ws_right && word_ok
            } else {
                true
            };
            if left_ok && let Some(rel_end) = text[i + dlen..].find(delim) {
                let end = i + dlen + rel_end;
                let inner = &text[i + dlen..end];
                let after = end + dlen;
                let inner_ok = !inner.is_empty()
                    && !inner.contains('\n')
                    && (dlen < 2 || !inner.as_bytes().contains(&dbyte))
                    && (!single || !inner.as_bytes().last().unwrap().is_ascii_whitespace());
                let right_ok = if word_bounded {
                    after >= bytes.len() || !bytes[after].is_ascii_alphanumeric()
                } else {
                    true
                };
                if inner_ok && right_ok {
                    out.push_str(inner);
                    i = after;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn unescape_markdown_punctuation(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && let Some(&next) = b.get(i + 1)
            && matches!(
                next,
                b'\\'
                    | b'`'
                    | b'*'
                    | b'_'
                    | b'['
                    | b']'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b'|'
                    | b'~'
                    | b':'
                    | b'#'
                    | b'!'
                    | b'+'
                    | b'-'
            )
        {
            out.push(next as char);
            i += 2;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_inline_markdown(line: &str) -> String {
    let mut s = line.trim();
    // ATX heading prefix and optional closing hashes.
    let hashes = s.bytes().take_while(|&c| c == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            s = rest.trim_start();
            let trimmed_end = s.trim_end_matches('#');
            if trimmed_end.len() < s.len() && trimmed_end.ends_with([' ', '\t']) {
                s = trimmed_end.trim_end();
            }
        }
    }
    // Blockquote prefix.
    while let Some(rest) = s.strip_prefix('>') {
        s = rest.trim_start();
    }
    // Unordered or ordered list marker.
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        s = rest.trim_start();
    } else {
        let digits = s.bytes().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let after = &s[digits..];
            if let Some(rest) = after
                .strip_prefix(". ")
                .or_else(|| after.strip_prefix(") "))
            {
                s = rest.trim_start();
            }
        }
    }
    // Task list checkbox.
    if let Some(rest) = s
        .strip_prefix("[ ] ")
        .or_else(|| s.strip_prefix("[x] "))
        .or_else(|| s.strip_prefix("[X] "))
    {
        s = rest.trim_start();
    }

    let mut owned = strip_markdown_links(s);
    owned = strip_delimited(&owned, "`", false);
    for _ in 0..4 {
        let next = strip_delimited(&owned, "~~", false);
        let next = strip_delimited(&next, "***", false);
        let next = strip_delimited(&next, "___", false);
        let next = strip_delimited(&next, "**", false);
        let next = strip_delimited(&next, "__", false);
        let next = strip_delimited(&next, "*", false);
        let next = strip_delimited(&next, "_", true);
        if next == owned {
            break;
        }
        owned = next;
    }
    owned = unescape_markdown_punctuation(&owned);
    owned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn boilerplate_label_len(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 4 && bytes[..2].eq_ignore_ascii_case(b"tl") {
        let mut i = 2;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b';' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
        if bytes
            .get(i..i + 2)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"dr"))
        {
            return Some(i + 2);
        }
    }
    const LABELS: &[&str] = &[
        "tldr", "summary", "status", "update", "result", "overview", "note", "takeaway", "details",
    ];
    LABELS
        .iter()
        .find(|lbl| {
            trimmed
                .get(..lbl.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(lbl))
        })
        .map(|lbl| lbl.len())
}

fn strip_boilerplate_prefix(plain: &str) -> (&str, bool, bool) {
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return ("", false, false);
    }
    let Some(len) = boilerplate_label_len(trimmed) else {
        return (trimmed, false, false);
    };
    let after_label = &trimmed[len..];
    let has_space_before = after_label.starts_with(char::is_whitespace);
    let rest = after_label.trim_start();
    if rest.is_empty() {
        return ("", true, true);
    }
    let Some(first_ch) = rest.chars().next() else {
        return ("", true, true);
    };
    let is_sep = first_ch == ':' || (has_space_before && matches!(first_ch, '-' | '–' | '—'));
    if is_sep {
        let after = rest[first_ch.len_utf8()..].trim();
        if after.is_empty() {
            ("", true, true)
        } else {
            (after, true, false)
        }
    } else if matches!(first_ch, '-' | '–' | '—') && rest[first_ch.len_utf8()..].trim().is_empty()
    {
        ("", true, true)
    } else {
        (trimmed, false, false)
    }
}

fn normalize_for_compare(text: &str) -> String {
    let plain = strip_inline_markdown(text);
    let (without_prefix, _, _) = strip_boilerplate_prefix(&plain);
    let collapsed: String = without_prefix
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed
        .trim_end_matches(['.', '!', '?', ':', ';', '…', '—', '–', '-'])
        .trim()
        .to_lowercase()
}

fn is_abbreviation_end(chars: &[char], dot_idx: usize) -> bool {
    let start = dot_idx.saturating_sub(4);
    let tail: String = chars[start..=dot_idx]
        .iter()
        .collect::<String>()
        .to_lowercase();
    for abbr in ["e.g.", "i.e.", "etc.", "vs."] {
        if tail.ends_with(abbr) {
            let abbr_len = abbr.chars().count();
            if dot_idx + 1 == abbr_len {
                return true;
            }
            let before = chars[dot_idx + 1 - abbr_len - 1];
            if !before.is_ascii_alphanumeric() {
                return true;
            }
        }
    }
    false
}

fn clip_words(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_owned();
    }
    let slice: String = text.chars().take(max_chars).collect();
    let trimmed_slice = slice.trim_end();
    let cut = match trimmed_slice.rfind(' ') {
        Some(pos) if pos > (trimmed_slice.len() * 3) / 5 => &trimmed_slice[..pos],
        _ => trimmed_slice,
    };
    format!(
        "{}…",
        cut.trim_end_matches([',', ':', ';', '.', '-', '–', '—'])
            .trim_end()
    )
}

fn first_sentence_or_clip(text: &str, max_chars: usize, max_sentences: usize) -> (String, bool) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (String::new(), false);
    }
    let mut sentences = 0usize;
    let mut last_end = None;
    let scan_limit = chars.len().min(max_chars);

    for i in 0..scan_limit {
        let ch = chars[i];
        if ch != '.' && ch != '!' && ch != '?' {
            continue;
        }
        if ch == '.' {
            let prev = if i > 0 { chars[i - 1] } else { '\0' };
            let next = if i + 1 < chars.len() {
                chars[i + 1]
            } else {
                '\0'
            };
            if prev == '.' || next == '.' {
                continue;
            }
            if prev.is_ascii_digit() && next.is_ascii_digit() {
                continue;
            }
            if is_abbreviation_end(&chars, i) {
                continue;
            }
        }
        if i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            continue;
        }
        let end = i + 1;
        if end >= 20 {
            sentences += 1;
        }
        last_end = Some(end);
        if end >= 20 && sentences >= max_sentences {
            let lead: String = chars[..end]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_owned();
            return (lead, end < chars.len());
        }
    }

    if chars.len() <= max_chars {
        return (text.to_owned(), false);
    }
    if let Some(end) = last_end
        && end >= 20
    {
        let lead: String = chars[..end]
            .iter()
            .collect::<String>()
            .trim_end()
            .to_owned();
        return (lead, true);
    }
    (clip_words(text, max_chars), true)
}

fn strip_lowercase_prefix<'a>(s: &'a str, lower_prefix: &str) -> Option<&'a str> {
    let mut s_chars = s.char_indices().peekable();
    let mut p_chars = lower_prefix.chars();
    while let Some(pc) = p_chars.next() {
        let (_, sc) = s_chars.next()?;
        let mut lower = sc.to_lowercase();
        if lower.next() != Some(pc) {
            return None;
        }
        for extra in lower {
            if p_chars.next() != Some(extra) {
                return None;
            }
        }
    }
    let next_byte = s_chars.peek().map_or(s.len(), |(idx, _)| *idx);
    Some(&s[next_byte..])
}

/// Builds a concise opening preview for a long or structured Inbox body in the TUI detail pane.
fn body_preview(body: &str, title: &str, needs_answer: bool) -> (String, bool) {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return (String::new(), false);
    }
    let max_chars = if needs_answer { 180 } else { 120 };
    let max_lines = if needs_answer { 2 } else { 1 };
    let max_sentences = if needs_answer { 2 } else { 1 };
    let normalized_title = if title.trim().is_empty() {
        String::new()
    } else {
        normalize_for_compare(title)
    };

    let mut fence: Option<(u8, usize)> = None;
    let mut has_fence = false;
    let mut first_fence_is_diff = false;
    let mut has_rule = false;
    let mut has_table = false;
    let mut has_indented_code = false;
    let mut has_secondary_heading = false;
    let mut non_empty_outside_fence = 0usize;
    let mut seen_non_heading_outside_fence = false;
    let mut prev_was_blank_or_start = true;
    let mut prev_saw_rule = false;

    struct ProseLine<'a> {
        text: &'a str,
        is_heading: bool,
        after_blank: bool,
        after_rule: bool,
    }
    let mut prose_lines: Vec<ProseLine<'_>> = Vec::new();
    let mut first_table_row: Option<String> = None;

    for raw_line in trimmed.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let was_in_fence = fence.is_some();
        let (in_fence, opened_info) = step_fence(line, &mut fence);
        if let Some(info) = opened_info {
            if !has_fence {
                has_fence = true;
                let info_lower = info.to_ascii_lowercase();
                first_fence_is_diff = info_lower == "diff" || info_lower.starts_with("diff ");
            }
            prev_was_blank_or_start = true;
            continue;
        }
        if in_fence {
            if !first_fence_is_diff && was_in_fence && line.trim_start().starts_with("diff --git ")
            {
                first_fence_is_diff = true;
            }
            continue;
        }
        if line.trim().is_empty() {
            prev_was_blank_or_start = true;
            continue;
        }
        if is_horizontal_rule(line) {
            has_rule = true;
            prev_was_blank_or_start = true;
            prev_saw_rule = true;
            continue;
        }
        if is_table_divider(line) {
            has_table = true;
            continue;
        }
        if is_table_row(line) {
            has_table = true;
            if first_table_row.is_none() {
                let cells: Vec<String> = line
                    .trim()
                    .trim_matches('|')
                    .split('|')
                    .map(strip_inline_markdown)
                    .filter(|c| !c.is_empty())
                    .collect();
                if !cells.is_empty() {
                    first_table_row = Some(cells.join(" · "));
                }
            }
            prev_was_blank_or_start = false;
            continue;
        }
        if prev_was_blank_or_start && is_indented_code(line) {
            has_indented_code = true;
            continue;
        }

        let heading = is_atx_heading(line);
        if heading && seen_non_heading_outside_fence {
            has_secondary_heading = true;
        }
        if !heading {
            seen_non_heading_outside_fence = true;
        }
        non_empty_outside_fence += 1;
        prose_lines.push(ProseLine {
            text: line,
            is_heading: heading,
            after_blank: prev_was_blank_or_start,
            after_rule: prev_saw_rule,
        });
        prev_was_blank_or_start = false;
        prev_saw_rule = false;
    }

    let has_structured =
        has_fence || has_rule || has_table || has_indented_code || has_secondary_heading;

    if !normalized_title.is_empty()
        && !has_structured
        && normalize_for_compare(trimmed) == normalized_title
    {
        return (String::new(), false);
    }

    let mut summary = String::new();
    let mut has_body_prose = false;
    let mut last_was_heading = false;
    let mut total_chars = 0usize;
    let mut checked_leading_title = false;
    let mut dropped_content = has_structured || non_empty_outside_fence > max_lines;
    let mut has_formatting_or_link =
        trimmed.contains("http://") || trimmed.contains("https://") || trimmed.contains("](");

    for (idx, entry) in prose_lines.iter().enumerate() {
        if (entry.is_heading || entry.after_rule) && has_body_prose {
            dropped_content = true;
            break;
        }
        if entry.after_blank && has_body_prose && !needs_answer {
            dropped_content = true;
            break;
        }
        let entry_normalized = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let raw_plain = strip_inline_markdown(entry.text);
        if raw_plain != entry_normalized {
            has_formatting_or_link = true;
        }
        let (stripped_plain, stripped, is_only_label) = strip_boilerplate_prefix(&raw_plain);
        if stripped {
            dropped_content = true;
        }
        if is_only_label || stripped_plain.is_empty() {
            continue;
        }
        let mut plain = stripped_plain.to_owned();
        if !checked_leading_title {
            checked_leading_title = true;
            if !normalized_title.is_empty() {
                let norm_line = normalize_for_compare(&plain);
                let has_more_lines = idx + 1 < prose_lines.len();
                if norm_line == normalized_title {
                    dropped_content = true;
                    continue;
                }
                if let Some(norm_tail) = norm_line.strip_prefix(&normalized_title)
                    && (norm_tail.starts_with([':', '-', '–', '—', '.', '!', '?'])
                        || (norm_tail.starts_with(' ')
                            && norm_tail
                                .trim_start_matches(' ')
                                .starts_with(['-', '–', '—'])))
                {
                    if entry.is_heading && has_more_lines {
                        dropped_content = true;
                        continue;
                    }
                    if let Some(after_title) = strip_lowercase_prefix(&plain, &normalized_title) {
                        let after_trim = after_title.trim_start();
                        if let Some(sep_ch) = after_trim.chars().next() {
                            let has_space_before = after_title.starts_with(char::is_whitespace);
                            let after_sep = &after_trim[sep_ch.len_utf8()..];
                            let is_sep = matches!(sep_ch, ':' | '.' | '!' | '?')
                                || (matches!(sep_ch, '-' | '–' | '—')
                                    && (has_space_before
                                        || after_sep.is_empty()
                                        || after_sep.starts_with(char::is_whitespace)));
                            if is_sep {
                                let rest = after_sep.trim();
                                dropped_content = true;
                                if rest.is_empty() {
                                    continue;
                                }
                                plain = rest.to_owned();
                            }
                        }
                    }
                }
            }
        }
        if !summary.is_empty() {
            let sep = if last_was_heading && !summary.ends_with(['.', '?', '!', ':', '—', '–', '-'])
            {
                " — "
            } else {
                " "
            };
            summary.push_str(sep);
            total_chars += sep.chars().count();
        }
        total_chars += plain.chars().count();
        summary.push_str(&plain);
        last_was_heading = entry.is_heading;
        if !entry.is_heading {
            has_body_prose = true;
        }
        if total_chars >= max_chars {
            if idx + 1 < prose_lines.len() {
                dropped_content = true;
            }
            break;
        }
    }

    if summary.is_empty() {
        if has_fence {
            return (
                if first_fence_is_diff {
                    "Diff".to_owned()
                } else {
                    "Code snippet".to_owned()
                },
                true,
            );
        }
        if has_table {
            return (first_table_row.unwrap_or_else(|| "Table".to_owned()), true);
        }
        if has_indented_code {
            return ("Code snippet".to_owned(), true);
        }
        return (String::new(), false);
    }

    let (preview, clipped) = first_sentence_or_clip(&summary, max_chars, max_sentences);
    (
        preview,
        clipped || dropped_content || has_formatting_or_link,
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
        let short = body_preview("Ready to review.", "Task title", false);
        assert_eq!(short, ("Ready to review.".into(), false));

        let long = "**Shipped the doc fixes.**\n\n### Details\n- Updated README.\n\n```diff\n+Antigravity\n```";
        let (preview, truncated) = body_preview(long, "Doc fixes", false);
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
        st.on_key(key(KeyCode::Char('J')), &c, INBOX_API_LEVEL);
        assert_eq!(st.detail_scroll, 1);
        st.on_key(key(KeyCode::PageDown), &c, INBOX_API_LEVEL);
        assert_eq!(st.detail_scroll, 7);
        st.on_key(key(KeyCode::Char('K')), &c, INBOX_API_LEVEL);
        assert_eq!(st.detail_scroll, 6);
        st.on_key(key(KeyCode::Char('e')), &c, INBOX_API_LEVEL);
        assert!(st.expanded_id.is_none());
        assert_eq!(st.detail_scroll, 0);
    }

    #[test]
    fn body_preview_handles_headings_needs_answer_fences_and_inline_markdown() {
        // Heading-only body strips the heading marker and allows expanding.
        assert_eq!(
            body_preview("### Ready to deploy", "", false),
            ("Ready to deploy".into(), true)
        );

        // Needs-answer keeps the question visible past a leading heading and short intro.
        let decision = "### Pricing decision\n\nWe compared two launch tiers.\n\nShould we launch at $29 or $49?\n\n### Background\n- Option A\n- Option B";
        let (preview, truncated) = body_preview(decision, "", true);
        assert!(truncated);
        assert!(preview.contains("Pricing decision"));
        assert!(preview.contains("Should we launch at $29 or $49?"));
        assert!(!preview.contains("Option A"));

        // Fence-only bodies summarize cleanly instead of leaking raw fence syntax.
        assert_eq!(
            body_preview("```json\n{\"ok\":true}\n```", "", false),
            ("Code snippet".into(), true)
        );
        assert_eq!(
            body_preview("```diff\ndiff --git a/a b/a\n+x\n```", "", false),
            ("Diff".into(), true)
        );

        // Nested emphasis, images, balanced-paren links, and table dividers strip cleanly.
        let md = "***Urgent*** **check *now*** with _notes_, ~~old~~, ![Logo](https://ex.com/a_(1).png), and [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)).\n\n| Col | Val |\n| --- | --- |\n| a | b |";
        let (preview, truncated) = body_preview(md, "", false);
        assert!(truncated);
        assert_eq!(preview, "Urgent check now with notes, old, Logo, and Rust.");

        // Title-body deduplication, boilerplate stripping, and 120/180 char sentence limits.
        assert_eq!(
            body_preview("**Check launch post.**", "Check launch post", false),
            (String::new(), false)
        );
        assert_eq!(
            body_preview(
                "### Pricing decision\n\nShould we launch at $29 or $49?\n\n### Background\n- Competitor A",
                "Pricing decision",
                true
            ),
            ("Should we launch at $29 or $49?".into(), true)
        );
        assert_eq!(
            body_preview("TL;DR: Fixed the auth race.", "Auth race", false),
            ("Fixed the auth race.".into(), true)
        );
        assert_eq!(
            body_preview("TL; DR: Fixed the auth race.", "Auth race", false),
            ("Fixed the auth race.".into(), true)
        );
        for phrase in [
            "Note-taking app is ready.",
            "Status-check workflow passed.",
            "Result-driven plan approved.",
            "Update-only migration finished.",
        ] {
            assert_eq!(
                body_preview(phrase, "Update", false),
                (phrase.into(), false)
            );
        }
        // 2-line needs_answer heading dedup without trailing section, spaced dash, and title prefix.
        assert_eq!(
            body_preview(
                "### Pricing decision\n\nShould we launch at $29 or $49?",
                "Pricing decision",
                true
            ),
            ("Should we launch at $29 or $49?".into(), true)
        );
        assert_eq!(
            body_preview(
                "### Pricing decision — Q4\n\nShould we launch at $29 or $49?",
                "Pricing decision",
                true
            ),
            ("Should we launch at $29 or $49?".into(), true)
        );
        assert_eq!(
            body_preview(
                "Auth fix: Rolled out cleanly.\n\nLogs attached.",
                "Auth fix",
                false
            ),
            ("Rolled out cleanly.".into(), true)
        );
        assert_eq!(
            body_preview(
                "Hi! Quick update on launch. More details are attached below for review.",
                "Launch",
                false
            ),
            ("Hi! Quick update on launch.".into(), true)
        );
        // Multi-byte UTF-8 title prefix and clipping safety.
        assert_eq!(
            body_preview("Café fix: Déjà vu 🚀 shipped cleanly.", "Café fix", false),
            ("Déjà vu 🚀 shipped cleanly.".into(), true)
        );
        let emojis = vec!["🚀"; 130].join(" ");
        let (emoji_preview, emoji_trunc) = body_preview(&emojis, "Emojis", false);
        assert!(emoji_trunc);
        assert!(emoji_preview.ends_with('…'));
        assert_eq!(
            body_preview(
                "Released v0.15.2 for Linux and macOS. Smoke tests passed.",
                "Release",
                false
            ),
            ("Released v0.15.2 for Linux and macOS.".into(), true)
        );
        let long_lead = vec!["word"; 80].join(" ");
        let (clipped, clipped_trunc) = body_preview(&long_lead, "Report", false);
        assert!(clipped_trunc);
        assert!(clipped.chars().count() <= 121);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn tui_render_scrolls_list_and_detail_independently_and_fits_80_col_keybar() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = AppState {
            api_level: SKILLS_API_LEVEL,
            connection: ConnectionStatus::Connected,
            ..AppState::default()
        };
        app.inbox.loaded = true;

        let uuid = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
        let mut items = Vec::new();
        for i in 0..12 {
            let mut it = item(&format!("n-{i}"), InboxItemKind::Note, None, None);
            it.title = format!("Notice {i}");
            it.body = "Short note.".into();
            items.push(it);
        }
        let mut dec = item("dec-long", InboxItemKind::Decision, None, None);
        dec.title = format!("Pick owner ({uuid})");
        dec.options = vec![format!("Assign Ada ({uuid})"), "Skip".into()];
        dec.body = (0..25)
            .map(|i| format!("Detail line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        items.push(dec);

        app.inbox.items = items;
        app.inbox.unread_count = 13;
        app.inbox.needs_count = 1;

        // Keybar + `  q Quit` fits within 80 columns in collapsed, expanded, and non-truncated states.
        app.inbox.index = 0; // Needs you (`dec-long`, truncated & collapsed)
        let collapsed_bar = format!("{}  q Quit", keybar(&app));
        assert!(
            collapsed_bar.chars().count() <= 80,
            "collapsed bar too wide ({}): {collapsed_bar}",
            collapsed_bar.chars().count()
        );
        assert!(collapsed_bar.contains("e More"));

        app.inbox.expanded_id = Some(InboxItemId::from("dec-long"));
        let expanded_bar = format!("{}  q Quit", keybar(&app));
        assert!(
            expanded_bar.chars().count() <= 80,
            "expanded bar too wide ({}): {expanded_bar}",
            expanded_bar.chars().count()
        );
        assert!(expanded_bar.contains("e Less"));
        assert!(expanded_bar.contains("J/K Scroll"));

        // Render with detail scrolled to the bottom (clamped) so later lines and cleaned options appear.
        app.inbox.detail_scroll = 100;
        let palette = Palette::for_state(crate::theme::ColorMode::Plain, None);
        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|frame| render(frame, frame.area(), &app, 10_000, &palette))
            .unwrap();
        let buf = term.backend().buffer();
        let mut rendered = String::new();
        for y in 0..24 {
            for x in 0..80 {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(
            !rendered.contains(uuid),
            "UUID leaked in TUI render:\n{rendered}"
        );
        assert!(
            rendered.contains("Detail line 20"),
            "detail scroll failed:\n{rendered}"
        );
        assert!(
            rendered.contains("Assign Ada"),
            "cleaned option label missing:\n{rendered}"
        );

        // Selecting a lower list item (index 10) must NOT scroll the detail pane's title off-screen.
        app.inbox.index = 10;
        app.inbox.expanded_id = None;
        app.inbox.detail_scroll = 0;
        let short_bar = format!("{}  q Quit", keybar(&app));
        assert!(short_bar.chars().count() <= 80);
        assert!(!short_bar.contains("e More"));

        term.draw(|frame| render(frame, frame.area(), &app, 10_000, &palette))
            .unwrap();
        let buf = term.backend().buffer();
        let mut rendered2 = String::new();
        for y in 0..24 {
            for x in 0..80 {
                rendered2.push_str(buf[(x, y)].symbol());
            }
            rendered2.push('\n');
        }
        assert!(
            rendered2.contains("Short note."),
            "detail pane clipped:\n{rendered2}"
        );
    }

    #[test]
    fn tui_render_omits_duplicate_body_and_shows_stripped_boilerplate_preview() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = AppState {
            api_level: SKILLS_API_LEVEL,
            connection: ConnectionStatus::Connected,
            ..AppState::default()
        };
        app.inbox.loaded = true;

        let mut dup = item("dup-1", InboxItemKind::InReview, None, None);
        dup.title = "Launch checklist".into();
        dup.body = "Launch checklist.".into();

        let mut tldr = item("tldr-1", InboxItemKind::Note, None, None);
        tldr.title = "Auth race".into();
        tldr.body = "TL;DR: Fixed the auth race.".into();

        app.inbox.items = vec![dup, tldr];
        app.inbox.unread_count = 2;

        let palette = Palette::for_state(crate::theme::ColorMode::Plain, None);
        let mut term = Terminal::new(TestBackend::new(80, 20)).unwrap();

        // Duplicate body is omitted from the detail pane.
        app.inbox.index = 0;
        term.draw(|frame| render(frame, frame.area(), &app, 10_000, &palette))
            .unwrap();
        let buf = term.backend().buffer();
        let mut out0 = String::new();
        for y in 0..20 {
            for x in 0..80 {
                out0.push_str(buf[(x, y)].symbol());
            }
            out0.push('\n');
        }
        assert!(!out0.contains("Launch checklist."));

        // Stripped boilerplate prefix renders the concise preview when collapsed.
        app.inbox.index = 1;
        term.draw(|frame| render(frame, frame.area(), &app, 10_000, &palette))
            .unwrap();
        let buf = term.backend().buffer();
        let mut out1 = String::new();
        for y in 0..20 {
            for x in 0..80 {
                out1.push_str(buf[(x, y)].symbol());
            }
            out1.push('\n');
        }
        assert!(out1.contains("Fixed the auth race."));
        assert!(!out1.contains("TL;DR:"));
        assert!(out1.contains("Press e to show full update."));
    }
}
