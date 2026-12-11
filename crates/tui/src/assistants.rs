//! Personal Assistants (`plan/31` milestone 5, API level 33): chat-first 1-on-1 conversations
//! with independent agents in the terminal UI.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use zerohead_core::{
    Agent, AgentId, AssistantsCreateThreadParams, AssistantsCreateThreadResult,
    AssistantsListThreadsParams, AssistantsListThreadsResult, AssistantsPromoteToTaskParams,
    AssistantsSendMessageParams, AssistantsSendMessageResult, ChatThreadSummary, CompanyId, Run,
    RunId, RunStatus, Task, TaskComment, TaskId, TaskPriority, TaskStatus,
    rpc::{
        Empty, RunsCancelParams, RunsListParams, RunsListResult, TaskResult, TasksCommentsParams,
        TasksCommentsResult,
    },
};

use crate::client::RpcClient;
use crate::memory_ui::{
    bold, clean, fit, into_view, muted_line, muted_style, paint, secondary_style, text_line,
    text_style,
};
use crate::state::{AppState, ago_words};
use crate::theme::Palette;

pub const ASSISTANTS_API_LEVEL: u32 = 33;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AssistantsView {
    #[default]
    List,
    Chat {
        thread_id: TaskId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeMode {
    NewChat {
        agent_id: AgentId,
        draft: String,
    },
    Reply {
        thread_id: TaskId,
        draft: String,
    },
    Promote {
        thread_id: TaskId,
        title: String,
        description: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct AssistantsState {
    pub threads: Vec<ChatThreadSummary>,
    pub selected_agent_idx: usize,
    pub selected_thread_idx: usize,
    pub include_archived: bool,
    pub view: AssistantsView,
    pub comments: Vec<TaskComment>,
    pub runs: Vec<Run>,
    pub scroll: usize,
    pub show_details: bool,
    pub compose: Option<ComposeMode>,
    pub loaded: bool,
    pub loading: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantsCall {
    ListThreads {
        company_id: CompanyId,
        include_archived: bool,
    },
    LoadThread {
        company_id: CompanyId,
        thread_id: TaskId,
    },
    CreateThread {
        company_id: CompanyId,
        agent_id: AgentId,
        message: String,
    },
    SendMessage {
        company_id: CompanyId,
        thread_id: TaskId,
        body: String,
    },
    PromoteToTask {
        company_id: CompanyId,
        thread_id: TaskId,
        title: String,
        description: String,
    },
    CancelRun {
        company_id: CompanyId,
        run_id: RunId,
    },
}

#[derive(Debug, Clone)]
pub enum AssistantsResult {
    Listed(Result<AssistantsListThreadsResult, String>),
    LoadedThread {
        thread_id: TaskId,
        comments: Result<Vec<TaskComment>, String>,
        runs: Result<Vec<Run>, String>,
    },
    Created(Box<Result<AssistantsCreateThreadResult, String>>),
    Sent(Result<AssistantsSendMessageResult, String>),
    Promoted(Box<Result<Task, String>>),
    Cancelled(Result<(), String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantsEffect {
    Handled,
    Calls(Vec<AssistantsCall>),
}

pub async fn execute(client: &RpcClient, call: AssistantsCall) -> AssistantsResult {
    match call {
        AssistantsCall::ListThreads {
            company_id,
            include_archived,
        } => AssistantsResult::Listed(
            client
                .call::<_, AssistantsListThreadsResult>(
                    "assistants.list_threads",
                    &AssistantsListThreadsParams {
                        company_id,
                        agent_id: None,
                        include_archived: Some(include_archived),
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        ),
        AssistantsCall::LoadThread {
            company_id,
            thread_id,
        } => {
            let comments = client
                .call::<_, TasksCommentsResult>(
                    "tasks.comments",
                    &TasksCommentsParams {
                        company_id: company_id.clone(),
                        task_id: thread_id.clone(),
                    },
                )
                .await
                .map(|r| r.comments)
                .map_err(crate::format_tui_error);
            let runs = client
                .call::<_, RunsListResult>(
                    "runs.list",
                    &RunsListParams {
                        company_id,
                        agent_id: None,
                        task_id: Some(thread_id.clone()),
                        unseen_failed: None,
                        limit: Some(100),
                    },
                )
                .await
                .map(|r| r.runs)
                .map_err(crate::format_tui_error);
            AssistantsResult::LoadedThread {
                thread_id,
                comments,
                runs,
            }
        }
        AssistantsCall::CreateThread {
            company_id,
            agent_id,
            message,
        } => AssistantsResult::Created(Box::new(
            client
                .call::<_, AssistantsCreateThreadResult>(
                    "assistants.create_thread",
                    &AssistantsCreateThreadParams {
                        company_id,
                        agent_id,
                        message,
                        title: None,
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        )),
        AssistantsCall::SendMessage {
            company_id,
            thread_id,
            body,
        } => AssistantsResult::Sent(
            client
                .call::<_, AssistantsSendMessageResult>(
                    "assistants.send_message",
                    &AssistantsSendMessageParams {
                        company_id,
                        thread_id,
                        body,
                    },
                )
                .await
                .map_err(crate::format_tui_error),
        ),
        AssistantsCall::PromoteToTask {
            company_id,
            thread_id,
            title,
            description,
        } => AssistantsResult::Promoted(Box::new(
            client
                .call::<_, TaskResult>(
                    "assistants.promote_to_task",
                    &AssistantsPromoteToTaskParams {
                        company_id,
                        thread_id,
                        title,
                        description: Some(description),
                        assignee_agent_id: None,
                        assignee_team_id: None,
                        project_id: None,
                        priority: Some(TaskPriority::Medium),
                    },
                )
                .await
                .map(|r| r.task)
                .map_err(crate::format_tui_error),
        )),
        AssistantsCall::CancelRun { company_id, run_id } => AssistantsResult::Cancelled(
            client
                .call::<_, Empty>("runs.cancel", &RunsCancelParams { company_id, run_id })
                .await
                .map(|_| ())
                .map_err(crate::format_tui_error),
        ),
    }
}

fn assistants_of(agents: &[Agent]) -> Vec<&Agent> {
    agents.iter().filter(|a| a.independent).collect()
}

fn visible_threads<'a>(
    threads: &'a [ChatThreadSummary],
    agent_id: &AgentId,
    include_archived: bool,
) -> Vec<&'a ChatThreadSummary> {
    threads
        .iter()
        .filter(|t| {
            &t.agent_id == agent_id
                && (include_archived
                    || !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
        })
        .collect()
}

fn suggest_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Follow up from chat");
    let count = line.chars().count();
    if count <= 60 {
        line.to_owned()
    } else {
        let mut s: String = line.chars().take(59).collect();
        s.push('…');
        s
    }
}

impl AssistantsState {
    pub fn is_capturing_text(&self) -> bool {
        self.compose.is_some()
    }

    pub fn ensure_loaded(&mut self, company_id: &CompanyId, api_level: u32) -> Vec<AssistantsCall> {
        if api_level < ASSISTANTS_API_LEVEL || self.loaded || self.loading {
            return Vec::new();
        }
        self.request_list(company_id)
    }

    pub fn request_list(&mut self, company_id: &CompanyId) -> Vec<AssistantsCall> {
        self.loading = true;
        self.error = None;
        vec![AssistantsCall::ListThreads {
            company_id: company_id.clone(),
            include_archived: self.include_archived,
        }]
    }

    pub fn apply(
        &mut self,
        result: AssistantsResult,
        company_id: Option<&CompanyId>,
    ) -> Vec<AssistantsCall> {
        match result {
            AssistantsResult::Listed(Ok(res)) => {
                self.loading = false;
                self.loaded = true;
                self.error = None;
                self.threads = res.threads;
                Vec::new()
            }
            AssistantsResult::Listed(Err(err)) => {
                self.loading = false;
                self.error = Some(err);
                Vec::new()
            }
            AssistantsResult::LoadedThread {
                thread_id,
                comments,
                runs,
            } => {
                if self.view != (AssistantsView::Chat { thread_id }) {
                    return Vec::new();
                }
                match comments {
                    Ok(c) => self.comments = c,
                    Err(e) => self.error = Some(e),
                }
                match runs {
                    Ok(r) => self.runs = r,
                    Err(e) => self.error = Some(e),
                }
                Vec::new()
            }
            AssistantsResult::Created(res) => {
                self.busy = false;
                match *res {
                    Ok(created) => {
                        self.compose = None;
                        self.error = None;
                        self.notice = Some(format!("Started chat: {}", created.thread.title));
                        let tid = created.thread.id.clone();
                        self.view = AssistantsView::Chat {
                            thread_id: tid.clone(),
                        };
                        self.comments = vec![created.comment];
                        self.runs.clear();
                        if let Some(cid) = company_id {
                            return vec![
                                AssistantsCall::ListThreads {
                                    company_id: cid.clone(),
                                    include_archived: self.include_archived,
                                },
                                AssistantsCall::LoadThread {
                                    company_id: cid.clone(),
                                    thread_id: tid,
                                },
                            ];
                        }
                        Vec::new()
                    }
                    Err(err) => {
                        self.error = Some(err);
                        Vec::new()
                    }
                }
            }
            AssistantsResult::Sent(res) => {
                self.busy = false;
                match res {
                    Ok(sent) => {
                        self.compose = None;
                        self.error = None;
                        self.notice = Some("Message sent.".into());
                        if !self.comments.iter().any(|c| c.id == sent.comment.id) {
                            self.comments.push(sent.comment);
                        }
                        if let Some(cid) = company_id {
                            return vec![AssistantsCall::ListThreads {
                                company_id: cid.clone(),
                                include_archived: self.include_archived,
                            }];
                        }
                        Vec::new()
                    }
                    Err(err) => {
                        self.error = Some(err);
                        Vec::new()
                    }
                }
            }
            AssistantsResult::Promoted(res) => {
                self.busy = false;
                match *res {
                    Ok(task) => {
                        self.compose = None;
                        self.error = None;
                        self.notice =
                            Some(format!("Created task #{}: {}", task.number, task.title));
                        Vec::new()
                    }
                    Err(err) => {
                        self.error = Some(err);
                        Vec::new()
                    }
                }
            }
            AssistantsResult::Cancelled(res) => {
                self.busy = false;
                match res {
                    Ok(()) => {
                        self.notice = Some("Stopped reply.".into());
                        if let (Some(cid), AssistantsView::Chat { thread_id }) =
                            (company_id, &self.view)
                        {
                            return vec![AssistantsCall::LoadThread {
                                company_id: cid.clone(),
                                thread_id: thread_id.clone(),
                            }];
                        }
                        Vec::new()
                    }
                    Err(err) => {
                        self.error = Some(err);
                        Vec::new()
                    }
                }
            }
        }
    }

    pub fn on_key(
        &mut self,
        key: KeyEvent,
        company_id: &CompanyId,
        agents: &[Agent],
        api_level: u32,
    ) -> Option<AssistantsEffect> {
        if api_level < ASSISTANTS_API_LEVEL {
            return None;
        }
        if let Some(mode) = self.compose.take() {
            return Some(self.on_compose_key(mode, key, company_id));
        }

        let assistants = assistants_of(agents);
        if assistants.is_empty() {
            return None;
        }
        let agent_idx = self.selected_agent_idx.min(assistants.len() - 1);
        self.selected_agent_idx = agent_idx;
        let active_agent = assistants[agent_idx];

        match self.view.clone() {
            AssistantsView::List => {
                let threads =
                    visible_threads(&self.threads, &active_agent.id, self.include_archived);
                if !threads.is_empty() {
                    self.selected_thread_idx = self.selected_thread_idx.min(threads.len() - 1);
                } else {
                    self.selected_thread_idx = 0;
                }
                match key.code {
                    KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                        self.selected_agent_idx = (agent_idx + 1) % assistants.len();
                        self.selected_thread_idx = 0;
                        Some(AssistantsEffect::Handled)
                    }
                    KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                        self.selected_agent_idx =
                            (agent_idx + assistants.len() - 1) % assistants.len();
                        self.selected_thread_idx = 0;
                        Some(AssistantsEffect::Handled)
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !threads.is_empty() {
                            self.selected_thread_idx =
                                (self.selected_thread_idx + 1).min(threads.len() - 1);
                        }
                        Some(AssistantsEffect::Handled)
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.selected_thread_idx = self.selected_thread_idx.saturating_sub(1);
                        Some(AssistantsEffect::Handled)
                    }
                    KeyCode::Enter => {
                        let thread = threads.get(self.selected_thread_idx)?;
                        let tid = thread.id.clone();
                        self.view = AssistantsView::Chat {
                            thread_id: tid.clone(),
                        };
                        self.comments.clear();
                        self.runs.clear();
                        self.scroll = 0;
                        self.notice = None;
                        Some(AssistantsEffect::Calls(vec![AssistantsCall::LoadThread {
                            company_id: company_id.clone(),
                            thread_id: tid,
                        }]))
                    }
                    KeyCode::Char('n') => {
                        self.compose = Some(ComposeMode::NewChat {
                            agent_id: active_agent.id.clone(),
                            draft: String::new(),
                        });
                        self.notice = None;
                        Some(AssistantsEffect::Handled)
                    }
                    KeyCode::Char('a') => {
                        self.include_archived = !self.include_archived;
                        self.selected_thread_idx = 0;
                        Some(AssistantsEffect::Calls(self.request_list(company_id)))
                    }
                    KeyCode::Char('r') => {
                        Some(AssistantsEffect::Calls(self.request_list(company_id)))
                    }
                    _ => None,
                }
            }
            AssistantsView::Chat { thread_id } => match key.code {
                KeyCode::Esc => {
                    self.view = AssistantsView::List;
                    self.notice = None;
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.scroll = self.scroll.saturating_add(1);
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.scroll = self.scroll.saturating_sub(1);
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Char('d') => {
                    self.show_details = !self.show_details;
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Char('m') => {
                    self.compose = Some(ComposeMode::Reply {
                        thread_id,
                        draft: String::new(),
                    });
                    self.notice = None;
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Char('p') => {
                    let latest_text = self
                        .runs
                        .iter()
                        .rev()
                        .find_map(|r| {
                            r.result_text
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                        .or_else(|| self.comments.last().map(|c| c.body.as_str()))
                        .unwrap_or("Follow up from chat")
                        .to_owned();
                    let title = suggest_title(&latest_text);
                    self.compose = Some(ComposeMode::Promote {
                        thread_id,
                        title,
                        description: latest_text,
                    });
                    self.notice = None;
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Char('x') => {
                    let running = self
                        .runs
                        .iter()
                        .find(|r| matches!(r.status, RunStatus::Queued | RunStatus::Running));
                    if let Some(run) = running {
                        self.busy = true;
                        Some(AssistantsEffect::Calls(vec![AssistantsCall::CancelRun {
                            company_id: company_id.clone(),
                            run_id: run.id.clone(),
                        }]))
                    } else {
                        self.notice = Some("No active reply to stop.".into());
                        Some(AssistantsEffect::Handled)
                    }
                }
                KeyCode::Char('r') => Some(AssistantsEffect::Calls(vec![
                    AssistantsCall::LoadThread {
                        company_id: company_id.clone(),
                        thread_id,
                    },
                    AssistantsCall::ListThreads {
                        company_id: company_id.clone(),
                        include_archived: self.include_archived,
                    },
                ])),
                _ => None,
            },
        }
    }

    fn on_compose_key(
        &mut self,
        mut mode: ComposeMode,
        key: KeyEvent,
        company_id: &CompanyId,
    ) -> AssistantsEffect {
        match key.code {
            KeyCode::Esc => AssistantsEffect::Handled,
            KeyCode::Enter => match mode {
                ComposeMode::NewChat { agent_id, draft } => {
                    let body = draft.trim().to_owned();
                    if body.is_empty() {
                        self.compose = Some(ComposeMode::NewChat { agent_id, draft });
                        return AssistantsEffect::Handled;
                    }
                    self.busy = true;
                    AssistantsEffect::Calls(vec![AssistantsCall::CreateThread {
                        company_id: company_id.clone(),
                        agent_id,
                        message: body,
                    }])
                }
                ComposeMode::Reply { thread_id, draft } => {
                    let body = draft.trim().to_owned();
                    if body.is_empty() {
                        self.compose = Some(ComposeMode::Reply { thread_id, draft });
                        return AssistantsEffect::Handled;
                    }
                    self.busy = true;
                    AssistantsEffect::Calls(vec![AssistantsCall::SendMessage {
                        company_id: company_id.clone(),
                        thread_id,
                        body,
                    }])
                }
                ComposeMode::Promote {
                    thread_id,
                    title,
                    description,
                } => {
                    let trimmed = title.trim().to_owned();
                    if trimmed.is_empty() {
                        self.compose = Some(ComposeMode::Promote {
                            thread_id,
                            title,
                            description,
                        });
                        return AssistantsEffect::Handled;
                    }
                    self.busy = true;
                    AssistantsEffect::Calls(vec![AssistantsCall::PromoteToTask {
                        company_id: company_id.clone(),
                        thread_id,
                        title: trimmed,
                        description,
                    }])
                }
            },
            KeyCode::Backspace => {
                match &mut mode {
                    ComposeMode::NewChat { draft, .. } | ComposeMode::Reply { draft, .. } => {
                        draft.pop();
                    }
                    ComposeMode::Promote { title, .. } => {
                        title.pop();
                    }
                }
                self.compose = Some(mode);
                AssistantsEffect::Handled
            }
            KeyCode::Char(ch) => {
                match &mut mode {
                    ComposeMode::NewChat { draft, .. } | ComposeMode::Reply { draft, .. } => {
                        draft.push(ch);
                    }
                    ComposeMode::Promote { title, .. } => {
                        title.push(ch);
                    }
                }
                self.compose = Some(mode);
                AssistantsEffect::Handled
            }
            _ => {
                self.compose = Some(mode);
                AssistantsEffect::Handled
            }
        }
    }
}

pub fn keybar(app: &AppState) -> &'static str {
    if app.assistants.is_capturing_text() {
        return "Enter Send  Esc Cancel";
    }
    match app.assistants.view {
        AssistantsView::List => {
            "Tab Assistant  ↑↓ Thread  Enter Open  n New chat  a Archived  r Refresh"
        }
        AssistantsView::Chat { .. } => {
            "m Message  p Turn into task  d Details  x Stop  r Refresh  Esc Back"
        }
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let width = area.width.saturating_sub(2) as usize;

    if app.api_level < ASSISTANTS_API_LEVEL {
        lines.push(bold("Assistants", palette));
        lines.push(Line::default());
        lines.push(muted_line(
            "Update zerohead on this computer to chat with personal assistants.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }

    let assistants = assistants_of(&app.company_data.agents);
    if assistants.is_empty() {
        lines.push(bold("Assistants", palette));
        lines.push(Line::default());
        lines.push(muted_line(
            "No assistants yet. Create an independent agent to start chatting.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }

    let agent_idx = app
        .assistants
        .selected_agent_idx
        .min(assistants.len().saturating_sub(1));
    let active_agent = assistants[agent_idx];

    // Top assistant switcher bar
    let mut switcher_spans = vec![Span::styled("Assistants: ", muted_style(palette))];
    for (idx, agent) in assistants.iter().enumerate() {
        if idx > 0 {
            switcher_spans.push(Span::styled("  ", muted_style(palette)));
        }
        let style = if idx == agent_idx {
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            secondary_style(palette)
        };
        switcher_spans.push(Span::styled(clean(&agent.name), style));
    }
    lines.push(Line::from(switcher_spans));
    lines.push(Line::default());

    if let Some(err) = &app.assistants.error {
        lines.push(Line::from(Span::styled(
            format!("Error: {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    if let Some(notice) = &app.assistants.notice {
        lines.push(text_line(clean(notice), palette));
    }

    match &app.assistants.view {
        AssistantsView::List => {
            let threads = visible_threads(
                &app.assistants.threads,
                &active_agent.id,
                app.assistants.include_archived,
            );
            let label = if app.assistants.include_archived {
                format!("{} — chats (including archived)", clean(&active_agent.name))
            } else {
                format!("{} — open chats", clean(&active_agent.name))
            };
            lines.push(bold(&label, palette));
            if threads.is_empty() {
                lines.push(muted_line("No chats yet. Press n to start one.", palette));
            } else {
                for (i, thread) in threads.iter().enumerate() {
                    let selected = i == app.assistants.selected_thread_idx;
                    let prefix = if selected { "› " } else { "  " };
                    let marker = if thread.pending_approvals > 0 || thread.unseen_failed {
                        "! "
                    } else if thread.has_running_run {
                        "● "
                    } else {
                        ""
                    };
                    let title = format!(
                        "{prefix}{marker}{}  ({})",
                        fit(&clean(&thread.title), width.saturating_sub(24)),
                        ago_words(thread.last_message_at, now_ms),
                    );
                    let style = if selected {
                        text_style(palette).add_modifier(Modifier::BOLD)
                    } else {
                        secondary_style(palette)
                    };
                    lines.push(Line::from(Span::styled(title, style)));
                    if !thread.last_preview.is_empty() {
                        lines.push(muted_line(
                            format!(
                                "    {}",
                                fit(&clean(&thread.last_preview), width.saturating_sub(6))
                            ),
                            palette,
                        ));
                    }
                }
            }
        }
        AssistantsView::Chat { thread_id } => {
            let thread_title = app
                .assistants
                .threads
                .iter()
                .find(|t| &t.id == thread_id)
                .map(|t| t.title.as_str())
                .unwrap_or("Chat");
            lines.push(bold(
                &format!("{} — {}", clean(&active_agent.name), clean(thread_title)),
                palette,
            ));
            lines.push(Line::default());

            let mut entries: Vec<(i64, bool, String, Option<String>)> = Vec::new();
            for c in &app.assistants.comments {
                if c.author == zerohead_core::Actor::User {
                    entries.push((c.created_at, true, c.body.clone(), None));
                }
            }
            for r in &app.assistants.runs {
                let ts = r.started_at.unwrap_or(r.created_at);
                let body = match r.status {
                    RunStatus::Queued | RunStatus::Running => "Working…".to_owned(),
                    RunStatus::Failed | RunStatus::TimedOut => {
                        format!("Failed: {}", r.error.as_deref().unwrap_or("run failed"))
                    }
                    RunStatus::Cancelled => "Stopped.".to_owned(),
                    RunStatus::Succeeded => r
                        .result_text
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("(no reply)")
                        .to_owned(),
                };
                let detail = if app.assistants.show_details {
                    Some(format!("run {} · {:?}", r.id, r.status))
                } else {
                    None
                };
                entries.push((ts, false, body, detail));
            }
            entries.sort_by_key(|(ts, from_owner, _, _)| (*ts, !*from_owner));

            for (ts, from_owner, body, detail) in entries {
                let who = if from_owner {
                    "You"
                } else {
                    active_agent.name.as_str()
                };
                lines.push(Line::from(vec![
                    Span::styled(clean(who), text_style(palette).add_modifier(Modifier::BOLD)),
                    Span::styled(
                        format!(" · {}", ago_words(ts, now_ms)),
                        muted_style(palette),
                    ),
                ]));
                for text_row in body.lines() {
                    lines.push(text_line(clean(text_row), palette));
                }
                if let Some(d) = detail {
                    lines.push(muted_line(format!("  [{d}]"), palette));
                }
                lines.push(Line::default());
            }
        }
    }

    if let Some(mode) = &app.assistants.compose {
        lines.push(Line::default());
        let (label, value) = match mode {
            ComposeMode::NewChat { draft, .. } => ("New chat message: ", draft.as_str()),
            ComposeMode::Reply { draft, .. } => ("Message: ", draft.as_str()),
            ComposeMode::Promote { title, .. } => ("Task title: ", title.as_str()),
        };
        lines.push(Line::from(vec![
            Span::styled(label, Style::default().fg(palette.light)),
            Span::styled(format!("{value}▌"), text_style(palette)),
        ]));
    }

    let view_scroll = into_view(app.assistants.scroll, area.height, lines.len());
    paint(frame, area, lines, view_scroll, palette);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::{AdapterKind, AgentStatus, AgentTrust};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn assistant(id: &str, name: &str) -> Agent {
        Agent {
            id: AgentId::from(id),
            name: name.into(),
            title: "Assistant".into(),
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
            holds: Vec::new(),
            instructions: String::new(),
            instructions_author: None,
            instructions_updated_at: None,
            independent: true,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            archived_at: None,
            deleted_at: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn thread(id: &str, agent_id: &str, title: &str) -> ChatThreadSummary {
        ChatThreadSummary {
            id: TaskId::from(id),
            agent_id: AgentId::from(agent_id),
            title: title.into(),
            status: TaskStatus::InProgress,
            last_message_at: 1_000,
            last_preview: "Hi".into(),
            has_running_run: false,
            pending_approvals: 0,
            unseen_failed: false,
            cost_e7: 0,
            created_at: 1_000,
        }
    }

    #[test]
    fn api_level_gates_loading_and_keys() {
        let mut st = AssistantsState::default();
        let c = CompanyId::from("c1");
        let agents = vec![assistant("a1", "Bo")];
        assert!(st.ensure_loaded(&c, ASSISTANTS_API_LEVEL - 1).is_empty());
        assert_eq!(st.ensure_loaded(&c, ASSISTANTS_API_LEVEL).len(), 1);
        assert!(
            st.on_key(
                key(KeyCode::Char('n')),
                &c,
                &agents,
                ASSISTANTS_API_LEVEL - 1
            )
            .is_none()
        );
    }

    #[test]
    fn switcher_new_chat_reply_and_promote_emit_expected_calls() {
        let mut st = AssistantsState::default();
        let c = CompanyId::from("c1");
        let agents = vec![assistant("a1", "Bo"), assistant("a2", "Cy")];
        st.threads = vec![thread("t1", "a1", "Morning plan")];

        // Tab switches to Cy, BackTab switches back to Bo.
        st.on_key(key(KeyCode::Tab), &c, &agents, ASSISTANTS_API_LEVEL);
        assert_eq!(st.selected_agent_idx, 1);
        st.on_key(key(KeyCode::BackTab), &c, &agents, ASSISTANTS_API_LEVEL);
        assert_eq!(st.selected_agent_idx, 0);

        // New chat flow: n -> type -> Enter emits CreateThread.
        st.on_key(key(KeyCode::Char('n')), &c, &agents, ASSISTANTS_API_LEVEL);
        assert!(st.is_capturing_text());
        st.on_key(key(KeyCode::Char('H')), &c, &agents, ASSISTANTS_API_LEVEL);
        st.on_key(key(KeyCode::Char('i')), &c, &agents, ASSISTANTS_API_LEVEL);
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(
            eff,
            AssistantsEffect::Calls(vec![AssistantsCall::CreateThread {
                company_id: c.clone(),
                agent_id: AgentId::from("a1"),
                message: "Hi".into(),
            }])
        );

        // Open thread, send message, promote to task.
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(
            eff,
            AssistantsEffect::Calls(vec![AssistantsCall::LoadThread {
                company_id: c.clone(),
                thread_id: TaskId::from("t1"),
            }])
        );
        st.on_key(key(KeyCode::Char('m')), &c, &agents, ASSISTANTS_API_LEVEL);
        st.on_key(key(KeyCode::Char('O')), &c, &agents, ASSISTANTS_API_LEVEL);
        st.on_key(key(KeyCode::Char('K')), &c, &agents, ASSISTANTS_API_LEVEL);
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(
            eff,
            AssistantsEffect::Calls(vec![AssistantsCall::SendMessage {
                company_id: c.clone(),
                thread_id: TaskId::from("t1"),
                body: "OK".into(),
            }])
        );

        st.on_key(key(KeyCode::Char('p')), &c, &agents, ASSISTANTS_API_LEVEL);
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert!(matches!(
            eff,
            AssistantsEffect::Calls(ref calls)
                if matches!(calls.as_slice(), [AssistantsCall::PromoteToTask { .. }])
        ));
    }
}
