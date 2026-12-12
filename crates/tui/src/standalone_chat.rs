//! Standalone continuous chat screen (`plan/42`, API level 42): install-owned 1-on-1 chat
//! that defaults to Independent (no company) and works even with zero companies.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use zerohead_core::{
    AdapterKind, Company, CompanyId, EffortLevel, HarnessState, InstallEvent,
    StandaloneChatCancelParams, StandaloneChatCancelResult, StandaloneChatCreateParams,
    StandaloneChatCreateResult, StandaloneChatDeleteParams, StandaloneChatDeleteResult,
    StandaloneChatGetParams, StandaloneChatGetResult, StandaloneChatId, StandaloneChatListParams,
    StandaloneChatListResult, StandaloneChatMessage, StandaloneChatMessageStatus,
    StandaloneChatRole, StandaloneChatSendParams, StandaloneChatSendResult, StandaloneChatSummary,
    StandaloneChatUpdateParams, StandaloneChatUpdateResult,
};

use crate::client::RpcClient;
use crate::state::AppState;
use crate::theme::Palette;

pub const STANDALONE_CHAT_API_LEVEL: u32 = 42;

const CHAT_ADAPTERS: [AdapterKind; 6] = [
    AdapterKind::ClaudeCode,
    AdapterKind::Codex,
    AdapterKind::Cursor,
    AdapterKind::Opencode,
    AdapterKind::Pi,
    AdapterKind::Antigravity,
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StandaloneChatView {
    #[default]
    List,
    Chat {
        chat_id: StandaloneChatId,
        scroll: u16,
    },
    Compose {
        chat_id: Option<StandaloneChatId>,
        adapter: AdapterKind,
        buffer: String,
    },
    PickCompany {
        chat_id: StandaloneChatId,
        selected: usize,
    },
    PickAdapter {
        chat_id: StandaloneChatId,
        selected: usize,
    },
    ConfirmDelete {
        chat_id: StandaloneChatId,
        title: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct StandaloneChatState {
    pub loaded: bool,
    pub loading: bool,
    pub include_archived: bool,
    pub chats: Vec<StandaloneChatSummary>,
    pub selected: usize,
    pub messages: Vec<StandaloneChatMessage>,
    pub active_chat: Option<StandaloneChatSummary>,
    pub view: StandaloneChatView,
    pub activity: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StandaloneChatCall {
    List { include_archived: bool },
    Get { chat_id: StandaloneChatId },
    Create(StandaloneChatCreateParams),
    Send(StandaloneChatSendParams),
    Cancel { chat_id: StandaloneChatId },
    Update(StandaloneChatUpdateParams),
    Delete { chat_id: StandaloneChatId },
}

#[derive(Debug, Clone, PartialEq)]
pub enum StandaloneChatResult {
    Listed(Result<StandaloneChatListResult, String>),
    Loaded(Result<StandaloneChatGetResult, String>),
    Created(Result<StandaloneChatCreateResult, String>),
    Sent(Result<StandaloneChatSendResult, String>),
    Cancelled(Result<StandaloneChatCancelResult, String>),
    Updated(Result<StandaloneChatUpdateResult, String>),
    Deleted {
        chat_id: StandaloneChatId,
        result: Result<StandaloneChatDeleteResult, String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum StandaloneChatEffect {
    Handled,
    Calls(Vec<StandaloneChatCall>),
}

pub async fn execute(client: &RpcClient, call: StandaloneChatCall) -> StandaloneChatResult {
    match call {
        StandaloneChatCall::List { include_archived } => StandaloneChatResult::Listed(
            client
                .call::<_, StandaloneChatListResult>(
                    "standalone_chat.list",
                    &StandaloneChatListParams {
                        include_archived: Some(include_archived),
                        company_id: None,
                        only_independent: None,
                    },
                )
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Get { chat_id } => StandaloneChatResult::Loaded(
            client
                .call::<_, StandaloneChatGetResult>(
                    "standalone_chat.get",
                    &StandaloneChatGetParams {
                        chat_id,
                        limit: Some(100),
                        before_message_id: None,
                    },
                )
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Create(params) => StandaloneChatResult::Created(
            client
                .call::<_, StandaloneChatCreateResult>("standalone_chat.create", &params)
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Send(params) => StandaloneChatResult::Sent(
            client
                .call::<_, StandaloneChatSendResult>("standalone_chat.send", &params)
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Cancel { chat_id } => StandaloneChatResult::Cancelled(
            client
                .call::<_, StandaloneChatCancelResult>(
                    "standalone_chat.cancel",
                    &StandaloneChatCancelParams { chat_id },
                )
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Update(params) => StandaloneChatResult::Updated(
            client
                .call::<_, StandaloneChatUpdateResult>("standalone_chat.update", &params)
                .await
                .map_err(|e| e.to_string()),
        ),
        StandaloneChatCall::Delete { chat_id } => {
            let res = client
                .call::<_, StandaloneChatDeleteResult>(
                    "standalone_chat.delete",
                    &StandaloneChatDeleteParams {
                        chat_id: chat_id.clone(),
                    },
                )
                .await
                .map_err(|e| e.to_string());
            StandaloneChatResult::Deleted {
                chat_id,
                result: res,
            }
        }
    }
}

impl StandaloneChatState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn is_capturing_text(&self) -> bool {
        matches!(self.view, StandaloneChatView::Compose { .. })
    }

    pub fn ensure_loaded(&mut self, api_level: u32) -> Vec<StandaloneChatCall> {
        if api_level < STANDALONE_CHAT_API_LEVEL || self.loaded || self.loading {
            return Vec::new();
        }
        self.loading = true;
        vec![StandaloneChatCall::List {
            include_archived: self.include_archived,
        }]
    }

    pub fn apply(&mut self, result: StandaloneChatResult) -> Vec<StandaloneChatCall> {
        match result {
            StandaloneChatResult::Listed(Ok(res)) => {
                self.loaded = true;
                self.loading = false;
                self.error = None;
                self.chats = res.chats;
                if self.selected >= self.chats.len() {
                    self.selected = self.chats.len().saturating_sub(1);
                }
            }
            StandaloneChatResult::Listed(Err(err)) => {
                self.loading = false;
                self.error = Some(err);
            }
            StandaloneChatResult::Loaded(Ok(res)) => {
                self.error = None;
                self.active_chat = Some(res.chat);
                self.messages = res.messages;
            }
            StandaloneChatResult::Loaded(Err(err)) => {
                self.error = Some(err);
            }
            StandaloneChatResult::Created(Ok(res)) => {
                self.error = None;
                let chat_id = res.chat.id.clone();
                self.upsert_chat(res.chat.clone());
                self.active_chat = Some(res.chat);
                self.messages.clear();
                if let Some(u) = res.user_message {
                    self.messages.push(u);
                }
                if let Some(a) = res.assistant_message {
                    self.messages.push(a);
                }
                self.view = StandaloneChatView::Chat { chat_id, scroll: 0 };
            }
            StandaloneChatResult::Created(Err(err)) => {
                self.error = Some(err);
            }
            StandaloneChatResult::Sent(Ok(res)) => {
                self.error = None;
                let chat_id = res.user_message.chat_id.clone();
                self.upsert_message(res.user_message);
                self.upsert_message(res.assistant_message);
                if let Some(ref mut c) = self.active_chat
                    && c.id == chat_id
                {
                    c.is_running = true;
                }
                self.view = StandaloneChatView::Chat { chat_id, scroll: 0 };
            }
            StandaloneChatResult::Sent(Err(err)) => {
                self.error = Some(err);
            }
            StandaloneChatResult::Cancelled(Ok(_)) => {
                self.notice = Some("Stopping reply…".into());
            }
            StandaloneChatResult::Cancelled(Err(err)) => {
                self.error = Some(err);
            }
            StandaloneChatResult::Updated(Ok(res)) => {
                self.error = None;
                let chat_id = res.chat.id.clone();
                self.upsert_chat(res.chat.clone());
                if self
                    .active_chat
                    .as_ref()
                    .is_some_and(|c| c.id == res.chat.id)
                {
                    self.active_chat = Some(res.chat);
                }
                if matches!(
                    self.view,
                    StandaloneChatView::PickCompany { .. } | StandaloneChatView::PickAdapter { .. }
                ) {
                    self.view = StandaloneChatView::Chat { chat_id, scroll: 0 };
                }
            }
            StandaloneChatResult::Updated(Err(err)) => {
                self.error = Some(err);
            }
            StandaloneChatResult::Deleted { chat_id, result } => match result {
                Ok(_) => {
                    self.error = None;
                    self.chats.retain(|c| c.id != chat_id);
                    if self.selected >= self.chats.len() {
                        self.selected = self.chats.len().saturating_sub(1);
                    }
                    if self.active_chat.as_ref().is_some_and(|c| c.id == chat_id) {
                        self.active_chat = None;
                        self.messages.clear();
                    }
                    self.view = StandaloneChatView::List;
                }
                Err(err) => {
                    self.error = Some(err);
                }
            },
        }
        Vec::new()
    }

    pub fn apply_install_event(&mut self, event: &InstallEvent) {
        match event {
            InstallEvent::StandaloneChatUpdated { chat, message } => {
                self.upsert_chat((**chat).clone());
                if self.active_chat.as_ref().is_some_and(|c| c.id == chat.id) {
                    self.active_chat = Some((**chat).clone());
                    if let Some(msg) = message {
                        self.upsert_message(msg.clone());
                        if msg.status != StandaloneChatMessageStatus::Running {
                            self.activity = None;
                        }
                    }
                }
            }
            InstallEvent::StandaloneChatDelta {
                chat_id,
                message_id,
                delta,
                activity,
                ..
            } => {
                if self.active_chat.as_ref().is_some_and(|c| c.id == *chat_id) {
                    if let Some(act) = activity {
                        self.activity = Some(act.clone());
                    }
                    if !delta.is_empty()
                        && let Some(msg) = self.messages.iter_mut().find(|m| m.id == *message_id)
                        && msg.status == StandaloneChatMessageStatus::Running
                    {
                        msg.content.push_str(delta);
                        self.activity = None;
                    }
                }
            }
            InstallEvent::StandaloneChatDeleted { chat_id } => {
                self.chats.retain(|c| c.id != *chat_id);
                if self.selected >= self.chats.len() {
                    self.selected = self.chats.len().saturating_sub(1);
                }
                if self.active_chat.as_ref().is_some_and(|c| c.id == *chat_id) {
                    self.active_chat = None;
                    self.messages.clear();
                    self.view = StandaloneChatView::List;
                }
            }
            _ => {}
        }
    }

    fn upsert_chat(&mut self, chat: StandaloneChatSummary) {
        if !self.include_archived && chat.archived_at.is_some() {
            self.chats.retain(|c| c.id != chat.id);
            return;
        }
        if let Some(existing) = self.chats.iter_mut().find(|c| c.id == chat.id) {
            *existing = chat;
        } else {
            self.chats.push(chat);
        }
        self.chats.sort_by(|a, b| {
            b.last_message_at
                .cmp(&a.last_message_at)
                .then(b.id.cmp(&a.id))
        });
    }

    fn upsert_message(&mut self, message: StandaloneChatMessage) {
        if let Some(existing) = self.messages.iter_mut().find(|m| m.id == message.id) {
            *existing = message;
        } else {
            self.messages.push(message);
        }
    }

    pub fn on_key(
        &mut self,
        key: KeyEvent,
        companies: &[Company],
        connected_adapters: &[AdapterKind],
        api_level: u32,
    ) -> Option<StandaloneChatEffect> {
        if api_level < STANDALONE_CHAT_API_LEVEL {
            return None;
        }
        match self.view.clone() {
            StandaloneChatView::List => match key.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    if !self.chats.is_empty() && self.selected + 1 < self.chats.len() {
                        self.selected += 1;
                    }
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.selected = self.selected.saturating_sub(1);
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Enter => {
                    let chat = self.chats.get(self.selected)?.clone();
                    let chat_id = chat.id.clone();
                    self.active_chat = Some(chat);
                    self.messages.clear();
                    self.notice = None;
                    self.view = StandaloneChatView::Chat {
                        chat_id: chat_id.clone(),
                        scroll: 0,
                    };
                    Some(StandaloneChatEffect::Calls(vec![StandaloneChatCall::Get {
                        chat_id,
                    }]))
                }
                KeyCode::Char('n') => {
                    let adapter = connected_adapters
                        .first()
                        .copied()
                        .unwrap_or(AdapterKind::ClaudeCode);
                    self.error = None;
                    self.view = StandaloneChatView::Compose {
                        chat_id: None,
                        adapter,
                        buffer: String::new(),
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('a') => {
                    self.include_archived = !self.include_archived;
                    self.loading = true;
                    Some(StandaloneChatEffect::Calls(vec![
                        StandaloneChatCall::List {
                            include_archived: self.include_archived,
                        },
                    ]))
                }
                KeyCode::Char('d') => {
                    let chat = self.chats.get(self.selected)?.clone();
                    self.view = StandaloneChatView::ConfirmDelete {
                        chat_id: chat.id,
                        title: chat.title,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('r') => {
                    self.loading = true;
                    Some(StandaloneChatEffect::Calls(vec![
                        StandaloneChatCall::List {
                            include_archived: self.include_archived,
                        },
                    ]))
                }
                _ => None,
            },
            StandaloneChatView::Chat { chat_id, scroll } => match key.code {
                KeyCode::Esc | KeyCode::Backspace => {
                    self.view = StandaloneChatView::List;
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.view = StandaloneChatView::Chat {
                        chat_id,
                        scroll: scroll.saturating_add(1),
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.view = StandaloneChatView::Chat {
                        chat_id,
                        scroll: scroll.saturating_sub(1),
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('m') => {
                    let adapter = self
                        .active_chat
                        .as_ref()
                        .map(|c| c.adapter)
                        .unwrap_or(AdapterKind::ClaudeCode);
                    self.view = StandaloneChatView::Compose {
                        chat_id: Some(chat_id),
                        adapter,
                        buffer: String::new(),
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('g') => {
                    self.view = StandaloneChatView::PickCompany {
                        chat_id,
                        selected: 0,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('s') => {
                    self.view = StandaloneChatView::PickAdapter {
                        chat_id,
                        selected: 0,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char('x') => Some(StandaloneChatEffect::Calls(vec![
                    StandaloneChatCall::Cancel { chat_id },
                ])),
                KeyCode::Char('r') => {
                    Some(StandaloneChatEffect::Calls(vec![StandaloneChatCall::Get {
                        chat_id,
                    }]))
                }
                _ => None,
            },
            StandaloneChatView::Compose {
                chat_id,
                adapter,
                mut buffer,
            } => match key.code {
                KeyCode::Esc => {
                    self.view = match chat_id {
                        Some(id) => StandaloneChatView::Chat {
                            chat_id: id,
                            scroll: 0,
                        },
                        None => StandaloneChatView::List,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Enter => {
                    let trimmed = buffer.trim().to_owned();
                    if trimmed.is_empty() {
                        return Some(StandaloneChatEffect::Handled);
                    }
                    let call = match chat_id.clone() {
                        Some(id) => StandaloneChatCall::Send(StandaloneChatSendParams {
                            chat_id: id,
                            content: trimmed,
                        }),
                        None => StandaloneChatCall::Create(StandaloneChatCreateParams {
                            title: None,
                            adapter,
                            model: None,
                            effort: None,
                            company_id: None,
                            initial_message: Some(trimmed),
                        }),
                    };
                    self.view = match chat_id {
                        Some(id) => StandaloneChatView::Chat {
                            chat_id: id,
                            scroll: 0,
                        },
                        None => StandaloneChatView::List,
                    };
                    Some(StandaloneChatEffect::Calls(vec![call]))
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    self.view = StandaloneChatView::Compose {
                        chat_id,
                        adapter,
                        buffer,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buffer.push(ch);
                    self.view = StandaloneChatView::Compose {
                        chat_id,
                        adapter,
                        buffer,
                    };
                    Some(StandaloneChatEffect::Handled)
                }
                _ => Some(StandaloneChatEffect::Handled),
            },
            StandaloneChatView::PickCompany { chat_id, selected } => {
                // Option 0 = Independent (no company); 1..=companies.len() = companies.
                let total = companies.len() + 1;
                match key.code {
                    KeyCode::Esc => {
                        self.view = StandaloneChatView::Chat { chat_id, scroll: 0 };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next = (selected + 1).min(total.saturating_sub(1));
                        self.view = StandaloneChatView::PickCompany {
                            chat_id,
                            selected: next,
                        };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.view = StandaloneChatView::PickCompany {
                            chat_id,
                            selected: selected.saturating_sub(1),
                        };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Enter => {
                        let next_company_id: Option<CompanyId> = if selected == 0 {
                            None
                        } else {
                            companies.get(selected - 1).map(|c| c.id.clone())
                        };
                        Some(StandaloneChatEffect::Calls(vec![
                            StandaloneChatCall::Update(StandaloneChatUpdateParams {
                                chat_id,
                                title: None,
                                adapter: None,
                                model: None,
                                effort: None,
                                company_id: Some(next_company_id),
                                archived: None,
                            }),
                        ]))
                    }
                    _ => Some(StandaloneChatEffect::Handled),
                }
            }
            StandaloneChatView::PickAdapter { chat_id, selected } => {
                let choices: Vec<AdapterKind> = if connected_adapters.is_empty() {
                    CHAT_ADAPTERS.to_vec()
                } else {
                    connected_adapters.to_vec()
                };
                match key.code {
                    KeyCode::Esc => {
                        self.view = StandaloneChatView::Chat { chat_id, scroll: 0 };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next = (selected + 1).min(choices.len().saturating_sub(1));
                        self.view = StandaloneChatView::PickAdapter {
                            chat_id,
                            selected: next,
                        };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.view = StandaloneChatView::PickAdapter {
                            chat_id,
                            selected: selected.saturating_sub(1),
                        };
                        Some(StandaloneChatEffect::Handled)
                    }
                    KeyCode::Enter => {
                        let chosen = choices.get(selected).copied()?;
                        Some(StandaloneChatEffect::Calls(vec![
                            StandaloneChatCall::Update(StandaloneChatUpdateParams {
                                chat_id,
                                title: None,
                                adapter: Some(chosen),
                                model: Some(None),
                                effort: Some(None),
                                company_id: None,
                                archived: None,
                            }),
                        ]))
                    }
                    _ => Some(StandaloneChatEffect::Handled),
                }
            }
            StandaloneChatView::ConfirmDelete { chat_id, .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => Some(StandaloneChatEffect::Calls(vec![
                    StandaloneChatCall::Delete { chat_id },
                ])),
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.view = StandaloneChatView::List;
                    Some(StandaloneChatEffect::Handled)
                }
                _ => Some(StandaloneChatEffect::Handled),
            },
        }
    }
}

pub fn connected_chat_adapters(app: &AppState) -> Vec<AdapterKind> {
    app.harnesses
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|h| h.state == HarnessState::Connected && CHAT_ADAPTERS.contains(&h.harness))
        .map(|h| h.harness)
        .collect()
}

pub fn keybar(app: &AppState) -> &'static str {
    match app.standalone_chat.view {
        StandaloneChatView::List => "j/k Move  Enter Open  n New  a Archived  d Delete  r Refresh",
        StandaloneChatView::Chat { .. } => {
            "j/k Scroll  m Message  g Company  s Tool  x Stop  r Refresh  Esc Back"
        }
        StandaloneChatView::Compose { .. } => "Enter Send  Esc Cancel",
        StandaloneChatView::PickCompany { .. } | StandaloneChatView::PickAdapter { .. } => {
            "j/k Pick  Enter Apply  Esc Cancel"
        }
        StandaloneChatView::ConfirmDelete { .. } => "y Delete  n/Esc Cancel",
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, _now_ms: i64, palette: &Palette) {
    if app.api_level < STANDALONE_CHAT_API_LEVEL {
        let p = Paragraph::new("Standalone Chat requires server API level 42 or newer.")
            .style(Style::default().fg(palette.text_muted))
            .wrap(Wrap { trim: true });
        frame.render_widget(p, area);
        return;
    }

    let state = &app.standalone_chat;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(3)])
        .split(area);

    let header_text = match &state.view {
        StandaloneChatView::List => {
            if state.include_archived {
                "Standalone Chat (including archived)".to_owned()
            } else {
                "Standalone Chat · Independent by default".to_owned()
            }
        }
        StandaloneChatView::Chat { .. }
        | StandaloneChatView::Compose { .. }
        | StandaloneChatView::PickCompany { .. }
        | StandaloneChatView::PickAdapter { .. } => {
            if let Some(chat) = &state.active_chat {
                let scope = chat.company_name.as_deref().unwrap_or("Independent");
                let model = chat.model.as_deref().unwrap_or("default");
                let effort = chat
                    .effort
                    .map(|e: EffortLevel| format!(" · {}", zerohead_core::enum_str(&e)))
                    .unwrap_or_default();
                format!(
                    "{}  [{} · {}{} · {}]",
                    chat.title,
                    zerohead_core::enum_str(&chat.adapter),
                    model,
                    effort,
                    scope
                )
            } else {
                "New standalone chat".to_owned()
            }
        }
        StandaloneChatView::ConfirmDelete { title, .. } => format!("Delete \"{title}\"?"),
    };

    let header = Paragraph::new(Line::from(Span::styled(
        header_text,
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    )));
    frame.render_widget(header, chunks[0]);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(err) = &state.error {
        lines.push(Line::from(Span::styled(
            format!("Error: {err}"),
            Style::default().fg(palette.light),
        )));
        lines.push(Line::from(""));
    }
    if let Some(note) = &state.notice {
        lines.push(Line::from(Span::styled(
            note.clone(),
            Style::default().fg(palette.text_muted),
        )));
        lines.push(Line::from(""));
    }

    match &state.view {
        StandaloneChatView::List => {
            if state.chats.is_empty() {
                lines.push(Line::from(Span::styled(
                    "No standalone chats yet. Press `n` to start an independent chat.",
                    Style::default().fg(palette.text_muted),
                )));
            } else {
                for (i, chat) in state.chats.iter().enumerate() {
                    let marker = if i == state.selected { "▸ " } else { "  " };
                    let scope = chat.company_name.as_deref().unwrap_or("Independent");
                    let running = if chat.is_running { " ●" } else { "" };
                    let style = if i == state.selected {
                        Style::default()
                            .fg(palette.text)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.text_secondary)
                    };
                    lines.push(Line::from(Span::styled(
                        format!("{marker}{}{}  [{}]", chat.title, running, scope),
                        style,
                    )));
                    if let Some(preview) = &chat.last_preview {
                        lines.push(Line::from(Span::styled(
                            format!("    {preview}"),
                            Style::default().fg(palette.text_muted),
                        )));
                    }
                }
            }
        }
        StandaloneChatView::Chat { scroll, .. } => {
            if state.messages.is_empty() {
                lines.push(Line::from(Span::styled(
                    "No messages yet. Press `m` to send a message.",
                    Style::default().fg(palette.text_muted),
                )));
            } else {
                for msg in &state.messages {
                    let speaker = match msg.role {
                        StandaloneChatRole::User => "You",
                        StandaloneChatRole::Assistant => "Assistant",
                    };
                    let style = match msg.role {
                        StandaloneChatRole::User => Style::default()
                            .fg(palette.water)
                            .add_modifier(Modifier::BOLD),
                        StandaloneChatRole::Assistant => Style::default()
                            .fg(palette.text)
                            .add_modifier(Modifier::BOLD),
                    };
                    lines.push(Line::from(Span::styled(speaker.to_owned(), style)));
                    for text_line in msg.content.lines() {
                        lines.push(Line::from(Span::styled(
                            text_line.to_owned(),
                            Style::default().fg(palette.text),
                        )));
                    }
                    if msg.status == StandaloneChatMessageStatus::Running {
                        let label = state.activity.as_deref().unwrap_or("Thinking…");
                        lines.push(Line::from(Span::styled(
                            format!("● {label}"),
                            Style::default().fg(palette.water),
                        )));
                    } else if let Some(err) = &msg.error {
                        lines.push(Line::from(Span::styled(
                            format!("! {err}"),
                            Style::default().fg(palette.light),
                        )));
                    }
                    lines.push(Line::from(""));
                }
            }
            let body = Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((*scroll, 0));
            frame.render_widget(body, chunks[1]);
            return;
        }
        StandaloneChatView::Compose { buffer, .. } => {
            let block = Block::default()
                .borders(Borders::ALL)
                .title("Message (Enter to send, Esc to cancel)");
            let p = Paragraph::new(buffer.as_str())
                .block(block)
                .style(Style::default().fg(palette.text))
                .wrap(Wrap { trim: false });
            frame.render_widget(p, chunks[1]);
            return;
        }
        StandaloneChatView::PickCompany { selected, .. } => {
            lines.push(Line::from(Span::styled(
                "Choose company context (switching clears session):",
                Style::default().fg(palette.text_muted),
            )));
            let ind_marker = if *selected == 0 { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{ind_marker}Independent (no company)"),
                Style::default().fg(palette.text),
            )));
            for (idx, company) in app.companies.iter().enumerate() {
                let marker = if *selected == idx + 1 { "▸ " } else { "  " };
                lines.push(Line::from(Span::styled(
                    format!("{marker}{}", company.name),
                    Style::default().fg(palette.text),
                )));
            }
        }
        StandaloneChatView::PickAdapter { selected, .. } => {
            let choices = connected_chat_adapters(app);
            let list = if choices.is_empty() {
                CHAT_ADAPTERS.as_slice()
            } else {
                choices.as_slice()
            };
            lines.push(Line::from(Span::styled(
                "Choose agent tool (switching clears session):",
                Style::default().fg(palette.text_muted),
            )));
            for (idx, adapter) in list.iter().enumerate() {
                let marker = if *selected == idx { "▸ " } else { "  " };
                lines.push(Line::from(Span::styled(
                    format!("{marker}{}", zerohead_core::enum_str(adapter)),
                    Style::default().fg(palette.text),
                )));
            }
        }
        StandaloneChatView::ConfirmDelete { title, .. } => {
            lines.push(Line::from(Span::styled(
                format!(
                    "Permanently delete \"{title}\" and its chat workspace? Press `y` to confirm or `n` to cancel."
                ),
                Style::default().fg(palette.light),
            )));
        }
    }

    let body = Paragraph::new(lines).wrap(Wrap { trim: false });
    frame.render_widget(body, chunks[1]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::StandaloneChatMessageId;

    fn sample_chat() -> StandaloneChatSummary {
        StandaloneChatSummary {
            id: StandaloneChatId::from("sc-1"),
            title: "Brainstorm".into(),
            adapter: AdapterKind::ClaudeCode,
            model: Some("sonnet".into()),
            effort: None,
            company_id: None,
            archived_at: None,
            created_at: 1,
            updated_at: 2,
            last_message_at: 2,
            last_preview: Some("Hello".into()),
            is_running: false,
            company_name: None,
        }
    }

    #[test]
    fn delta_appends_to_running_message_and_updated_finalizes() {
        let mut state = StandaloneChatState::default();
        let chat = sample_chat();
        let msg_id = StandaloneChatMessageId::from("m-1");
        state.active_chat = Some(chat.clone());
        state.messages.push(StandaloneChatMessage {
            id: msg_id.clone(),
            chat_id: chat.id.clone(),
            role: StandaloneChatRole::Assistant,
            content: String::new(),
            status: StandaloneChatMessageStatus::Running,
            error: None,
            adapter: Some(AdapterKind::ClaudeCode),
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            created_at: 2,
            finished_at: None,
        });

        state.apply_install_event(&InstallEvent::StandaloneChatDelta {
            chat_id: chat.id.clone(),
            message_id: msg_id.clone(),
            seq: 1,
            delta: "Hello ".into(),
            activity: None,
        });
        state.apply_install_event(&InstallEvent::StandaloneChatDelta {
            chat_id: chat.id.clone(),
            message_id: msg_id.clone(),
            seq: 2,
            delta: "world!".into(),
            activity: None,
        });
        assert_eq!(state.messages[0].content, "Hello world!");

        let mut done_msg = state.messages[0].clone();
        done_msg.status = StandaloneChatMessageStatus::Complete;
        state.apply_install_event(&InstallEvent::StandaloneChatUpdated {
            chat: Box::new(chat),
            message: Some(done_msg),
        });
        assert_eq!(
            state.messages[0].status,
            StandaloneChatMessageStatus::Complete
        );
    }

    #[test]
    fn key_navigation_respects_api_level_and_composes() {
        let mut state = StandaloneChatState::default();
        assert!(
            state
                .ensure_loaded(STANDALONE_CHAT_API_LEVEL - 1)
                .is_empty()
        );
        assert_eq!(state.ensure_loaded(STANDALONE_CHAT_API_LEVEL).len(), 1);

        let key_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
        let eff = state.on_key(
            key_n,
            &[],
            &[AdapterKind::ClaudeCode],
            STANDALONE_CHAT_API_LEVEL,
        );
        assert_eq!(eff, Some(StandaloneChatEffect::Handled));
        assert!(state.is_capturing_text());
    }
}
