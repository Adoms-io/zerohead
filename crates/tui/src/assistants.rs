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
use crate::confirm::{Confirm, ConfirmKey};
use crate::keys;
use crate::memory_ui::{
    bold, clean, fit, into_view, muted_line, muted_style, paint, secondary_style, text_line,
    text_style,
};
use crate::state::{AppState, ago_words};
use crate::theme::Palette;

pub const ASSISTANTS_API_LEVEL: u32 = 33;
const MAX_CHAT_DRAFT_CHARS: usize = 4_000;
const MAX_PROMOTE_TITLE_CHARS: usize = 200;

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
    pub attachments: Vec<zerohead_core::Attachment>,
    pub scroll: usize,
    pub show_details: bool,
    pub compose: Option<ComposeMode>,
    pub confirm_stop: Option<Confirm<RunId>>,
    pub loaded: bool,
    pub loading: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub slash_notice: Option<String>,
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
    LoadAttachments {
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
    LoadedAttachments {
        thread_id: TaskId,
        attachments: Result<Vec<zerohead_core::Attachment>, String>,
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
        AssistantsCall::LoadAttachments {
            company_id,
            thread_id,
        } => {
            let attachments = client
                .call::<_, zerohead_core::AttachmentsListResult>(
                    "attachments.list",
                    &zerohead_core::AttachmentsListParams {
                        company_id,
                        task_id: thread_id.clone(),
                        run_id: None,
                    },
                )
                .await
                .map(|r| r.attachments)
                .map_err(crate::format_tui_error);
            AssistantsResult::LoadedAttachments {
                thread_id,
                attachments,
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
        self.compose.is_some() || self.confirm_stop.is_some()
    }

    pub fn active_thread_id(&self) -> Option<&TaskId> {
        match &self.view {
            AssistantsView::Chat { thread_id } => Some(thread_id),
            AssistantsView::List => None,
        }
    }

    pub fn on_attachment_created(&mut self, attachment: &zerohead_core::Attachment) {
        if self.active_thread_id() != attachment.task_id.as_ref() {
            return;
        }
        if let Some(existing) = self.attachments.iter_mut().find(|a| a.id == attachment.id) {
            *existing = attachment.clone();
        } else {
            self.attachments.push(attachment.clone());
        }
    }

    pub fn on_attachment_deleted(
        &mut self,
        task_id: &TaskId,
        attachment_id: &zerohead_core::AttachmentId,
    ) {
        if self.active_thread_id() == Some(task_id) {
            self.attachments.retain(|a| &a.id != attachment_id);
        }
    }

    /// Updates live thread list state when a `TaskCreated` or `TaskUpdated` event arrives.
    pub fn on_task_event(&mut self, task: &Task) {
        if task.kind != zerohead_core::TaskKind::Chat {
            return;
        }
        let Some(agent_id) = task.assignee_agent_id.clone() else {
            return;
        };
        let last_message_at = task.last_message_at.unwrap_or(task.updated_at);
        if let Some(existing) = self.threads.iter_mut().find(|t| t.id == task.id) {
            existing.agent_id = agent_id;
            existing.title = task.title.clone();
            existing.status = task.status;
            existing.last_message_at = existing.last_message_at.max(last_message_at);
        } else {
            self.threads.push(ChatThreadSummary {
                id: task.id.clone(),
                agent_id,
                title: task.title.clone(),
                status: task.status,
                last_message_at,
                last_preview: String::new(),
                has_running_run: false,
                pending_approvals: 0,
                unseen_failed: false,
                cost_e7: 0,
                created_at: task.created_at,
            });
        }
        self.sort_threads();
    }

    /// Updates the open chat and thread list preview when a `CommentCreated` event arrives.
    pub fn on_comment_event(&mut self, comment: &TaskComment) {
        if let AssistantsView::Chat { thread_id } = &self.view
            && thread_id == &comment.task_id
            && !self.comments.iter().any(|c| c.id == comment.id)
        {
            self.comments.push(comment.clone());
        }
        if let Some(thread) = self.threads.iter_mut().find(|t| t.id == comment.task_id) {
            if comment.created_at >= thread.last_message_at {
                thread.last_message_at = comment.created_at;
                if comment.author != zerohead_core::Actor::System && !comment.body.trim().is_empty()
                {
                    thread.last_preview = preview_snippet(&comment.body);
                }
            }
            self.sort_threads();
        }
    }

    /// Updates the open chat's runs (keeping newest-first order) and thread indicators when
    /// `RunStarted`, `RunUpdated`, or `RunFinished` arrives.
    pub fn on_run_event(&mut self, run: &Run) {
        let Some(task_id) = &run.task_id else {
            return;
        };
        if let AssistantsView::Chat { thread_id } = &self.view
            && thread_id == task_id
        {
            if let Some(slot) = self.runs.iter_mut().find(|r| r.id == run.id) {
                *slot = run.clone();
            } else {
                // Keep newest-first order matching `runs.list` (`ORDER BY id DESC`).
                self.runs.insert(0, run.clone());
            }
        }
        if let Some(thread) = self.threads.iter_mut().find(|t| &t.id == task_id) {
            thread.has_running_run = matches!(run.status, RunStatus::Queued | RunStatus::Running);
            if matches!(run.status, RunStatus::Failed | RunStatus::TimedOut)
                && run.seen_at.is_none()
            {
                thread.unseen_failed = true;
            }
            if run.status == RunStatus::Succeeded
                && let Some(text) = run
                    .result_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let finished = run.finished_at.unwrap_or(run.updated_at);
                if finished >= thread.last_message_at {
                    thread.last_message_at = finished;
                    thread.last_preview = preview_snippet(text);
                }
            }
            self.sort_threads();
        }
    }

    fn sort_threads(&mut self) {
        self.threads
            .sort_by(|a, b| (b.last_message_at, &b.id).cmp(&(a.last_message_at, &a.id)));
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
            AssistantsResult::LoadedAttachments {
                thread_id,
                attachments,
            } => {
                if self.view != (AssistantsView::Chat { thread_id }) {
                    return Vec::new();
                }
                if let Ok(list) = attachments {
                    self.attachments = list;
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
                        self.confirm_stop = None;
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
                        if let Some(confirm) = self.confirm_stop.as_mut() {
                            confirm.fail(&err);
                        } else {
                            self.error = Some(err);
                        }
                        Vec::new()
                    }
                }
            }
        }
    }

    pub fn active_agent<'a>(&self, agents: &'a [Agent]) -> Option<&'a Agent> {
        let assistants = assistants_of(agents);
        if assistants.is_empty() {
            return None;
        }
        let idx = self.selected_agent_idx.min(assistants.len() - 1);
        assistants.get(idx).copied()
    }

    pub fn open_thread_from_slash(
        &mut self,
        company_id: &CompanyId,
        thread_id: TaskId,
        notice: String,
    ) -> Vec<AssistantsCall> {
        self.busy = false;
        self.compose = None;
        self.error = None;
        self.notice = None;
        self.slash_notice = Some(notice);
        self.comments.clear();
        self.runs.clear();
        self.attachments.clear();
        self.scroll = 0;
        self.view = AssistantsView::Chat {
            thread_id: thread_id.clone(),
        };
        vec![
            AssistantsCall::ListThreads {
                company_id: company_id.clone(),
                include_archived: self.include_archived,
            },
            AssistantsCall::LoadThread {
                company_id: company_id.clone(),
                thread_id,
            },
        ]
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
        if let Some(confirm) = self.confirm_stop.as_mut() {
            return Some(match confirm.key(key) {
                ConfirmKey::Stay => AssistantsEffect::Handled,
                ConfirmKey::Close => {
                    self.confirm_stop = None;
                    AssistantsEffect::Handled
                }
                ConfirmKey::Send => {
                    let run_id = confirm.kind.clone();
                    self.busy = true;
                    AssistantsEffect::Calls(vec![AssistantsCall::CancelRun {
                        company_id: company_id.clone(),
                        run_id,
                    }])
                }
            });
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
                        self.attachments.clear();
                        self.scroll = 0;
                        self.notice = None;
                        let mut calls = vec![AssistantsCall::LoadThread {
                            company_id: company_id.clone(),
                            thread_id: tid.clone(),
                        }];
                        if api_level >= crate::attachments::ATTACHMENTS_API_LEVEL {
                            calls.push(AssistantsCall::LoadAttachments {
                                company_id: company_id.clone(),
                                thread_id: tid,
                            });
                        }
                        Some(AssistantsEffect::Calls(calls))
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
                KeyCode::Char('c') => {
                    self.compose = Some(ComposeMode::Reply {
                        thread_id,
                        draft: String::new(),
                    });
                    self.notice = None;
                    Some(AssistantsEffect::Handled)
                }
                KeyCode::Char('p') => {
                    // `runs` is ordered newest-first (`ORDER BY id DESC`).
                    let latest_text = self
                        .runs
                        .iter()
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
                        self.confirm_stop = Some(Confirm::new(
                            run.id.clone(),
                            "Stop this reply?",
                            "The assistant will stop working on this reply.",
                            "Stop reply",
                            "Stopping…",
                        ));
                        self.notice = None;
                        Some(AssistantsEffect::Handled)
                    } else {
                        self.notice = Some("No active reply to stop.".into());
                        Some(AssistantsEffect::Handled)
                    }
                }
                KeyCode::Char('r') => {
                    let mut calls = vec![
                        AssistantsCall::LoadThread {
                            company_id: company_id.clone(),
                            thread_id: thread_id.clone(),
                        },
                        AssistantsCall::ListThreads {
                            company_id: company_id.clone(),
                            include_archived: self.include_archived,
                        },
                    ];
                    if api_level >= crate::attachments::ATTACHMENTS_API_LEVEL {
                        calls.push(AssistantsCall::LoadAttachments {
                            company_id: company_id.clone(),
                            thread_id,
                        });
                    }
                    Some(AssistantsEffect::Calls(calls))
                }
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
        if self.busy {
            self.compose = Some(mode);
            return AssistantsEffect::Handled;
        }
        match key.code {
            KeyCode::Esc => AssistantsEffect::Handled,
            KeyCode::Enter => match &mode {
                ComposeMode::NewChat { agent_id, draft } => {
                    if draft.trim().is_empty() {
                        self.compose = Some(mode);
                        return AssistantsEffect::Handled;
                    }
                    let call = AssistantsCall::CreateThread {
                        company_id: company_id.clone(),
                        agent_id: agent_id.clone(),
                        message: draft.clone(),
                    };
                    // Keep the draft until the server confirms so a failure does not lose it.
                    self.compose = Some(mode);
                    self.busy = true;
                    AssistantsEffect::Calls(vec![call])
                }
                ComposeMode::Reply { thread_id, draft } => {
                    if draft.trim().is_empty() {
                        self.compose = Some(mode);
                        return AssistantsEffect::Handled;
                    }
                    let call = AssistantsCall::SendMessage {
                        company_id: company_id.clone(),
                        thread_id: thread_id.clone(),
                        body: draft.clone(),
                    };
                    self.compose = Some(mode);
                    self.busy = true;
                    AssistantsEffect::Calls(vec![call])
                }
                ComposeMode::Promote {
                    thread_id,
                    title,
                    description,
                } => {
                    let trimmed = title.trim().to_owned();
                    if trimmed.is_empty() {
                        self.compose = Some(mode);
                        return AssistantsEffect::Handled;
                    }
                    let call = AssistantsCall::PromoteToTask {
                        company_id: company_id.clone(),
                        thread_id: thread_id.clone(),
                        title: trimmed,
                        description: description.clone(),
                    };
                    self.compose = Some(mode);
                    self.busy = true;
                    AssistantsEffect::Calls(vec![call])
                }
            },
            _ => {
                match &mut mode {
                    ComposeMode::NewChat { draft, .. } | ComposeMode::Reply { draft, .. } => {
                        keys::edit_line(draft, key, MAX_CHAT_DRAFT_CHARS);
                    }
                    ComposeMode::Promote { title, .. } => {
                        keys::edit_line(title, key, MAX_PROMOTE_TITLE_CHARS);
                    }
                }
                self.compose = Some(mode);
                AssistantsEffect::Handled
            }
        }
    }
}

fn preview_snippet(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    if count <= 120 {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(119).collect();
        out.push('…');
        out
    }
}

pub fn keybar(app: &AppState) -> &'static str {
    if app.attachments_overlay.open {
        return "j/k Move  o Open  Esc Close";
    }
    if app.assistants.confirm_stop.is_some() {
        return "←→ Choose  Enter Confirm  Esc Cancel";
    }
    if app.assistants.compose.is_some() {
        return "Enter Send  Esc Cancel  Ctrl+U Clear";
    }
    match app.assistants.view {
        AssistantsView::List => {
            "Tab Assistant  ↑↓ Thread  Enter Open  n New chat  a Archived  r Refresh"
        }
        AssistantsView::Chat { .. } => {
            if !app.assistants.attachments.is_empty() {
                "c Compose  v Attachments  p Turn into task  d Details  x Stop  r Refresh  Esc Back"
            } else {
                "c Compose  p Turn into task  d Details  x Stop  r Refresh  Esc Back"
            }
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
    if let Some(slash_note) = &app.assistants.slash_notice {
        lines.push(muted_line(format!("· {}", clean(slash_note)), palette));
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

            struct ChatRow {
                ts: i64,
                from_owner: bool,
                body: String,
                detail: Option<String>,
                badge: Option<String>,
            }
            let mut entries: Vec<ChatRow> = Vec::new();
            for c in &app.assistants.comments {
                if c.author == zerohead_core::Actor::User {
                    if let Some(inv) = c.invocation.as_ref() {
                        let (badge, args) = crate::slash::format_invocation_user_text(inv);
                        entries.push(ChatRow {
                            ts: c.created_at,
                            from_owner: true,
                            body: args.unwrap_or_default(),
                            detail: None,
                            badge: Some(badge),
                        });
                    } else {
                        entries.push(ChatRow {
                            ts: c.created_at,
                            from_owner: true,
                            body: c.body.clone(),
                            detail: None,
                            badge: None,
                        });
                    }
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
                entries.push(ChatRow {
                    ts,
                    from_owner: false,
                    body,
                    detail,
                    badge: None,
                });
            }
            entries.sort_by_key(|row| (row.ts, !row.from_owner));

            for ChatRow {
                ts,
                from_owner,
                body,
                detail,
                badge,
            } in entries
            {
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
                if let Some(badge) = badge {
                    let mut spans = vec![Span::styled(
                        badge,
                        text_style(palette).add_modifier(Modifier::BOLD),
                    )];
                    if !body.is_empty() {
                        spans.push(Span::styled(
                            format!(" {}", clean(&body)),
                            text_style(palette),
                        ));
                    }
                    lines.push(Line::from(spans));
                } else {
                    for text_row in body.lines() {
                        lines.push(text_line(clean(text_row), palette));
                    }
                }
                if let Some(d) = detail {
                    lines.push(muted_line(format!("  [{d}]"), palette));
                }
                lines.push(Line::default());
            }
            if !app.assistants.attachments.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!(
                        "Attachments ({}) — press `v` to open",
                        app.assistants.attachments.len()
                    ),
                    text_style(palette).add_modifier(Modifier::BOLD),
                )));
                for att in &app.assistants.attachments {
                    lines.push(Line::from(Span::styled(
                        format!("  {}", crate::attachments::format_summary_line(att)),
                        Style::default().fg(palette.text_secondary),
                    )));
                }
                lines.push(Line::default());
            }
        }
    }

    if let Some(mode) = &app.assistants.compose {
        lines.push(Line::default());
        if let Some(err) = &app.assistants.error {
            lines.push(Line::from(Span::styled(
                format!("Error: {}", clean(err)),
                Style::default().fg(palette.light),
            )));
        }
        if let Some(slash_note) = &app.assistants.slash_notice {
            lines.push(muted_line(format!("· {}", clean(slash_note)), palette));
        }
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

    if let Some(ComposeMode::NewChat { draft, .. } | ComposeMode::Reply { draft, .. }) =
        &app.assistants.compose
    {
        let active_model = active_agent
            .adapter_config
            .get("model")
            .and_then(serde_json::Value::as_str);
        let picker_ctx = crate::slash::PickerContext {
            adapter: Some(active_agent.adapter),
            active_model,
            model_catalogs: &app.model_catalogs,
            harnesses: app.harnesses.as_deref().unwrap_or(&[]),
            companies: &app.companies,
        };
        crate::slash::render_overlay(
            frame,
            area,
            &app.slash,
            draft,
            &picker_ctx,
            app.api_level,
            palette,
        );
    }

    if let Some(confirm) = &app.assistants.confirm_stop {
        crate::confirm::render(frame, confirm, palette);
    }
    if app.attachments_overlay.open {
        crate::attachments::draw_overlay(
            frame,
            area,
            &app.attachments_overlay,
            &app.assistants.attachments,
            app.computers.is_remote(),
            palette,
        );
    }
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
            project_ids: Vec::new(),
            default_project_id: None,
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
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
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

        // New chat flow: n -> type -> Enter emits CreateThread; draft stays until server responds.
        st.on_key(key(KeyCode::Char('n')), &c, &agents, ASSISTANTS_API_LEVEL);
        assert!(st.is_capturing_text());
        st.on_key(key(KeyCode::Char('H')), &c, &agents, ASSISTANTS_API_LEVEL);
        // Ctrl+x is ignored by keys::edit_line.
        st.on_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &c,
            &agents,
            ASSISTANTS_API_LEVEL,
        );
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
        assert!(st.compose.is_some(), "draft preserved while in flight");
        // Simulate server error: draft is still preserved.
        st.apply(
            AssistantsResult::Created(Box::new(Err("network".into()))),
            Some(&c),
        );
        assert!(st.compose.is_some());
        // Esc closes the composer.
        st.on_key(key(KeyCode::Esc), &c, &agents, ASSISTANTS_API_LEVEL);
        assert!(st.compose.is_none());

        // Open thread, send message with 'c' ('m' is left free for More), promote picks newest run.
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
        assert!(
            st.on_key(key(KeyCode::Char('m')), &c, &agents, ASSISTANTS_API_LEVEL)
                .is_none(),
            "'m' must not be captured so global More still opens"
        );
        st.on_key(key(KeyCode::Char('c')), &c, &agents, ASSISTANTS_API_LEVEL);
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
        st.busy = false;
        st.compose = None;

        // runs are newest-first (ORDER BY id DESC); 'p' must pick the newest reply.
        let make_run = |id: &str, status: RunStatus, text: Option<&str>| Run {
            id: RunId::from(id),
            agent_id: AgentId::from("a1"),
            task_id: Some(TaskId::from("t1")),
            status,
            started_at: Some(1),
            finished_at: Some(2),
            exit_code: Some(0),
            error: None,
            session_id: None,
            result_text: text.map(str::to_owned),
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
            created_at: 1,
            updated_at: 2,
        };
        st.runs = vec![
            make_run("r_new", RunStatus::Succeeded, Some("Newest answer")),
            make_run("r_old", RunStatus::Succeeded, Some("Older answer")),
        ];
        st.on_key(key(KeyCode::Char('p')), &c, &agents, ASSISTANTS_API_LEVEL);
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(
            eff,
            AssistantsEffect::Calls(vec![AssistantsCall::PromoteToTask {
                company_id: c.clone(),
                thread_id: TaskId::from("t1"),
                title: "Newest answer".into(),
                description: "Newest answer".into(),
            }])
        );
        st.busy = false;
        st.compose = None;

        // 'x' opens two-button confirmation defaulting to Go back before cancelling.
        st.on_run_event(&make_run("r_live", RunStatus::Running, None));
        let eff = st
            .on_key(key(KeyCode::Char('x')), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(eff, AssistantsEffect::Handled);
        assert!(st.confirm_stop.is_some());
        assert!(!st.confirm_stop.as_ref().unwrap().focus_confirm);
        // Pressing Enter immediately closes harmlessly (Go back).
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(eff, AssistantsEffect::Handled);
        assert!(st.confirm_stop.is_none());

        // Re-open, move to Stop reply, Enter sends CancelRun.
        st.on_key(key(KeyCode::Char('x')), &c, &agents, ASSISTANTS_API_LEVEL);
        st.on_key(key(KeyCode::Right), &c, &agents, ASSISTANTS_API_LEVEL);
        let eff = st
            .on_key(key(KeyCode::Enter), &c, &agents, ASSISTANTS_API_LEVEL)
            .unwrap();
        assert_eq!(
            eff,
            AssistantsEffect::Calls(vec![AssistantsCall::CancelRun {
                company_id: c.clone(),
                run_id: RunId::from("r_live"),
            }])
        );
    }
}
