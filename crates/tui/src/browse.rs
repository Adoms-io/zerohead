//! Tasks list and task page. Keys never call the server except on a deliberate press,
//! and a held Enter or Space does not send the method again.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::tz::TimeZone;
use zerohead_core::governance::{ApprovalStatus, ApprovalsListParams};
use zerohead_core::harness::{EffortLevel, ModelOption};
use zerohead_core::rpc::{
    AgentsCreateParams, AgentsRunNowParams, AgentsUpdateParams, MemoryApproveParams,
    MemoryChangeDiffParams, MemoryChangesParams, MemoryDeleteParams, MemoryReadParams,
    MemoryRejectParams, MemorySearchParams, MemoryUndoParams, MemoryWriteParams,
    ProjectsCreateParams, ProjectsUpdateParams, RunsCancelParams, RunsMarkSeenParams,
    TasksCommentParams, TasksCommentsParams, TasksUpdateParams,
};
use zerohead_core::{
    Agent, AgentId, AgentStatus, Approval, ApprovalId, CompanyId, Project, ProjectId, Run, RunId,
    RunLogEntry, RunStatus, Task, TaskComment, TaskId, TaskPriority, TaskStatus, Team, TeamId,
};

use crate::models::ModelCatalogs;
use crate::tasks_model::{
    ExtraFilters, NO_PROJECT, TASK_MODEL_OVERRIDE_API_LEVEL, TaskCounts, TaskFilter, TasksSentence,
    UNASSIGNED, apply_extra_filters, finished_today_count, is_open_task, latest_runs_by_task,
    sort_tasks, tasks_sentence, waiting_task_ids,
};

const STATUSES: [TaskStatus; 7] = [
    TaskStatus::Backlog,
    TaskStatus::Todo,
    TaskStatus::InProgress,
    TaskStatus::InReview,
    TaskStatus::Blocked,
    TaskStatus::Done,
    TaskStatus::Cancelled,
];

const PRIORITIES: [TaskPriority; 4] = [
    TaskPriority::Low,
    TaskPriority::Medium,
    TaskPriority::High,
    TaskPriority::Urgent,
];

const SEEN_MARK_API_LEVEL: u32 = 2;
const LOGS_ON_OPEN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExtraField {
    #[default]
    Status,
    Agent,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsFocus {
    #[default]
    Title,
    Description,
    Status,
    Priority,
    Assignee,
    Project,
    Parent,
    Blockers,
    Model,
    Effort,
    Save,
    Cancel,
}

impl crate::keys::WritesOnPress for DetailsFocus {
    fn writes(self) -> bool {
        self == Self::Save
    }
}

/// Per-task overrides are only offered when the fields are drawn and the task is not a chat
/// thread, which always runs on its agent's model and effort (plan/49).
fn overrides_shown(draft: &DetailsDraft, view: &View<'_>) -> bool {
    view.api_level >= TASK_MODEL_OVERRIDE_API_LEVEL
        && view
            .tasks
            .iter()
            .any(|task| task.id == draft.task_id && task.kind != zerohead_core::TaskKind::Chat)
}

const DETAILS_ORDER: [DetailsFocus; 12] = [
    DetailsFocus::Title,
    DetailsFocus::Description,
    DetailsFocus::Status,
    DetailsFocus::Priority,
    DetailsFocus::Assignee,
    DetailsFocus::Project,
    DetailsFocus::Parent,
    DetailsFocus::Blockers,
    DetailsFocus::Model,
    DetailsFocus::Effort,
    DetailsFocus::Save,
    DetailsFocus::Cancel,
];

/// The focus sequence for one open editor. The override fields are left out below
/// [`TASK_MODEL_OVERRIDE_API_LEVEL`] and for a chat task, so every count stays honest.
fn details_order(draft: &DetailsDraft, view: &View<'_>) -> &'static [DetailsFocus] {
    if overrides_shown(draft, view) {
        &DETAILS_ORDER
    } else {
        &DETAILS_ORDER_WITHOUT_OVERRIDES
    }
}

const DETAILS_ORDER_WITHOUT_OVERRIDES: [DetailsFocus; 10] = [
    DetailsFocus::Title,
    DetailsFocus::Description,
    DetailsFocus::Status,
    DetailsFocus::Priority,
    DetailsFocus::Assignee,
    DetailsFocus::Project,
    DetailsFocus::Parent,
    DetailsFocus::Blockers,
    DetailsFocus::Save,
    DetailsFocus::Cancel,
];

#[derive(Debug, Clone)]
pub struct DetailsDraft {
    pub task_id: TaskId,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub assignee_id: Option<AgentId>,
    /// The team it is given to, when no agent has it (plan/22 milestone 3).
    pub team_id: Option<TeamId>,
    pub project_id: Option<ProjectId>,
    pub parent_id: Option<TaskId>,
    pub blocked_by: Vec<TaskId>,
    pub blocker_at: usize,
    /// `None` follows the agent (plan/49); only edited when the override fields are drawn.
    pub model_override: Option<String>,
    pub effort_override: Option<String>,
    pub focus: DetailsFocus,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RunNowConfirm {
    pub draft: DetailsDraft,
    pub agent_id: AgentId,
    pub agent_name: String,
    pub task_id: TaskId,
    /// False starts on Cancel, so Enter does not wake the agent.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Details(DetailsDraft),
    RunNow(RunNowConfirm),
}

#[derive(Debug, Clone, Default)]
pub struct Browse {
    pub filter: TaskFilter,
    pub extra_open: bool,
    pub extra: ExtraFilters,
    pub extra_field: ExtraField,
    pub index: usize,
    pub open_id: Option<String>,
    pub raw_log: bool,
    pub show_files: bool,
    /// One page-wide "Show all" for steps that have a longer text.
    pub show_full: bool,
    pub comment_armed: bool,
    pub comment_draft: String,
    pub comment_submitting: bool,
    pub comment_held: bool,
    pub comment_error: Option<String>,
    pub slash_notice: Option<String>,
    pub comments: HashMap<String, Vec<TaskComment>>,
    pub comments_asked: HashSet<String>,
    pub comments_failed: HashSet<String>,
    pub attachments: HashMap<String, Vec<zerohead_core::Attachment>>,
    pub attachments_asked: HashSet<String>,
    pub logs_asked: HashSet<String>,
    pub seen_settled: HashSet<String>,
    pub seen_inflight: HashSet<String>,
    pub seen_failed: HashSet<String>,
    pub overlay: Option<Overlay>,
}

/// What the screen can read without touching the server.
pub struct View<'a> {
    pub company_id: &'a CompanyId,
    pub api_level: u32,
    pub connected: bool,
    pub tasks: &'a [Task],
    pub runs: &'a [Run],
    pub unseen_failed: &'a [Run],
    pub approvals: &'a [Approval],
    pub agents: &'a [Agent],
    pub projects: &'a [Project],
    pub projects_known: bool,
    pub run_logs: &'a HashMap<RunId, Vec<RunLogEntry>>,
    /// The teams a task can be given to: empty below `TEAM_TASKS_API_LEVEL` (plan/22).
    pub teams: &'a [Team],
    /// The computer's model catalogs, for the override fields (`plan/49`).
    pub model_catalogs: &'a ModelCatalogs,
}

#[derive(Debug)]
pub struct TaskBoard<'a> {
    pub shown: Vec<&'a Task>,
    pub narrowed: Vec<&'a Task>,
    pub waiting: HashSet<String>,
    pub runs_by: HashMap<String, Vec<&'a Run>>,
    pub sentence: TasksSentence,
    pub counts: TaskCounts,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// Spending, Connectors and Activity (Milestone 7) keep their own calls and results; each is
    /// sent for one company and its answer is dropped if the owner has switched company.
    Spending {
        company_id: CompanyId,
        call: crate::spending::SpendCall,
    },
    Connectors {
        company_id: CompanyId,
        call: crate::connectors::ConnCall,
    },
    Activity {
        company_id: CompanyId,
        call: crate::activity::ActivityCall,
    },
    Inbox {
        company_id: CompanyId,
        call: crate::inbox::InboxCall,
    },
    Assistants {
        company_id: CompanyId,
        call: crate::assistants::AssistantsCall,
    },
    StandaloneChat(crate::standalone_chat::StandaloneChatCall),
    Skills(crate::skills::SkillsCall),
    Slash(crate::slash::SlashCall),
    /// Settings and Agent tools, and the remembered computers (Milestone 8). Not for a company:
    /// they belong to the computer on show, and a switch drops the channel they answer on.
    Settings(crate::settings::SettingsCall),
    Computers(crate::settings::ComputersCall),
    Comment {
        params: TasksCommentParams,
        reopen: bool,
    },
    UpdateTask(TasksUpdateParams),
    RunNow(AgentsRunNowParams),
    MarkSeen(RunsMarkSeenParams),
    LoadComments(TasksCommentsParams),
    LoadAttachments(zerohead_core::AttachmentsListParams),
    LoadRunLog {
        company_id: CompanyId,
        run_id: RunId,
    },
    Cancel(RunsCancelParams),
    LoadApprovals(ApprovalsListParams),
    CreateAgent(AgentsCreateParams),
    UpdateAgent(AgentsUpdateParams),
    /// `agents.archive`, `agents.restore` or `agents.delete` (`plan/12`).
    AgentLifecycle {
        action: crate::team::Lifecycle,
        params: zerohead_core::rpc::AgentsGetParams,
    },
    CreateProject(ProjectsCreateParams),
    UpdateProject(ProjectsUpdateParams),
    ListDirs {
        request_id: u64,
        params: zerohead_core::FsListDirsParams,
    },
    CreateDir {
        request_id: u64,
        params: zerohead_core::FsCreateDirParams,
    },
    ReadMemoryPage(MemoryReadParams),
    WriteMemoryPage(MemoryWriteParams),
    DeleteMemoryPage(MemoryDeleteParams),
    SearchMemory(MemorySearchParams),
    LoadMemoryChanges(MemoryChangesParams),
    LoadSkills(zerohead_core::SkillsListParams),
    ReadSkill(zerohead_core::SkillsGetParams),
    LoadMemoryDiff(MemoryChangeDiffParams),
    UndoMemoryChange(MemoryUndoParams),
    ApproveMemoryProposal(MemoryApproveParams),
    RejectMemoryProposal(MemoryRejectParams),
    Worktree(crate::worktrees::WorktreeRpc),
}

#[derive(Debug, Clone)]
pub enum Effect {
    Handled,
    ClearNotice,
    Calls(Vec<Call>),
    OpenApprove(ApprovalId),
    /// The approval's own screen. `a` still opens the confirmation.
    Look(ApprovalId),
    OpenCreate {
        parent: Option<TaskId>,
    },
}

pub fn on_key(browse: &mut Browse, key: KeyEvent, view: &View<'_>) -> Option<Effect> {
    if let Some(id) = browse.open_id.as_deref()
        && !view.tasks.iter().any(|task| task.id.as_str() == id)
    {
        browse.leave_task();
    }
    if browse.overlay.is_some() {
        return Some(overlay_key(browse, key, view));
    }
    if browse.comment_armed {
        return Some(comment_key(browse, key, view));
    }
    if matches!(key.code, KeyCode::Char('2')) && browse.open_id.is_some() {
        browse.leave_task();
        return Some(Effect::Handled);
    }
    if browse.open_id.is_some() {
        detail_key(browse, key, view)
    } else {
        list_key(browse, key, view)
    }
}

pub fn leave_task(browse: &mut Browse) {
    browse.leave_task();
}

pub fn task_board<'a>(
    browse: &Browse,
    view: &View<'a>,
    now: i64,
    zone: &TimeZone,
) -> TaskBoard<'a> {
    let listed = listed(browse, view);
    let (narrowed, shown, waiting, runs_by) = (
        listed.narrowed,
        listed.shown,
        listed.waiting,
        listed.runs_by,
    );
    let running = running_ids(&runs_by);
    let counts = TaskCounts {
        total: narrowed.len(),
        open: narrowed.iter().filter(|task| is_open_task(task)).count(),
        waiting: narrowed
            .iter()
            .filter(|task| waiting.contains(&task.id.to_string()))
            .count(),
        running: narrowed
            .iter()
            .filter(|task| running.contains(&task.id.to_string()) && is_open_task(task))
            .count(),
        finished_today: finished_today_count(&narrowed, now, zone),
    };
    TaskBoard {
        shown,
        narrowed,
        waiting,
        runs_by,
        sentence: tasks_sentence(&counts),
        counts,
    }
}

pub fn reload_open(browse: &mut Browse, view: &View<'_>) -> Vec<Call> {
    if browse.open_id.is_none() {
        return Vec::new();
    }
    browse.comments_asked.clear();
    browse.comments_failed.clear();
    browse.logs_asked.clear();
    let Some(task_id) = browse
        .open_id
        .as_deref()
        .and_then(|id| view.tasks.iter().find(|task| task.id.as_str() == id))
        .map(|task| task.id.clone())
    else {
        return Vec::new();
    };
    loads_for_open(browse, view, &task_id)
}

pub fn push_comment(browse: &mut Browse, comment: TaskComment) {
    let id = comment.task_id.to_string();
    let list = browse.comments.entry(id).or_default();
    if !list.iter().any(|existing| existing.id == comment.id) {
        list.push(comment);
    }
}

pub fn comment_finished(
    browse: &mut Browse,
    task_id: &TaskId,
    result: Result<TaskComment, String>,
    reopen_error: Option<String>,
) {
    let same_task = browse.open_id.as_deref() == Some(task_id.as_str());
    if same_task {
        browse.comment_submitting = false;
    }
    match result {
        Ok(comment) => {
            if same_task {
                browse.comment_draft.clear();
                browse.comment_error = reopen_error;
                browse.comment_armed = false;
                browse.comment_held = false;
            }
            push_comment(browse, comment);
        }
        Err(message) => {
            if same_task {
                browse.comment_error = Some(if message.trim().is_empty() {
                    "Could not send that.".into()
                } else {
                    message
                });
            }
        }
    }
}

pub fn comments_loaded(
    browse: &mut Browse,
    task_id: &TaskId,
    result: Result<Vec<TaskComment>, ()>,
) {
    let id = task_id.to_string();
    match result {
        Ok(incoming) => {
            browse.comments_failed.remove(&id);
            let existing = browse.comments.remove(&id).unwrap_or_default();
            let mut merged = incoming;
            for comment in existing {
                if !merged.iter().any(|item| item.id == comment.id) {
                    merged.push(comment);
                }
            }
            browse.comments.insert(id, merged);
        }
        Err(()) => {
            browse.comments_failed.insert(id);
        }
    }
}

pub fn attachments_loaded(
    browse: &mut Browse,
    task_id: &TaskId,
    result: Result<Vec<zerohead_core::Attachment>, ()>,
) {
    if let Ok(incoming) = result {
        browse.attachments.insert(task_id.to_string(), incoming);
    }
}

pub fn upsert_attachment(browse: &mut Browse, attachment: zerohead_core::Attachment) {
    let Some(task_id) = attachment.task_id.as_ref() else {
        return;
    };
    let list = browse.attachments.entry(task_id.to_string()).or_default();
    if let Some(existing) = list.iter_mut().find(|a| a.id == attachment.id) {
        *existing = attachment;
    } else {
        list.push(attachment);
    }
}

pub fn remove_attachment(
    browse: &mut Browse,
    task_id: &TaskId,
    attachment_id: &zerohead_core::AttachmentId,
) {
    if let Some(list) = browse.attachments.get_mut(task_id.as_str()) {
        list.retain(|a| &a.id != attachment_id);
    }
}

/// One `runs.mark_seen` for an unseen failed run, at API level 2 or more.
/// The same sets cover opening the task and opening the run, so the second open sends nothing.
pub fn queue_mark_seen(
    browse: &mut Browse,
    company_id: &CompanyId,
    api_level: u32,
    connected: bool,
    run: &Run,
) -> Option<Call> {
    if !connected || api_level < SEEN_MARK_API_LEVEL {
        return None;
    }
    if run.status != RunStatus::Failed || run.seen_at.is_some() {
        return None;
    }
    let id = run.id.to_string();
    if browse.seen_settled.contains(&id)
        || browse.seen_inflight.contains(&id)
        || browse.seen_failed.contains(&id)
    {
        return None;
    }
    browse.seen_inflight.insert(id);
    Some(Call::MarkSeen(RunsMarkSeenParams {
        company_id: company_id.clone(),
        run_id: run.id.clone(),
    }))
}

/// `settled` is true for success and for a refusal that is not `internal` or a timeout.
pub fn mark_seen_finished(browse: &mut Browse, run_id: &RunId, settled: bool) {
    let id = run_id.to_string();
    browse.seen_inflight.remove(&id);
    if settled {
        browse.seen_settled.insert(id);
        browse.seen_failed.remove(&run_id.to_string());
    } else {
        browse.seen_failed.insert(id);
    }
}

pub fn update_finished(browse: &mut Browse, ok: bool, message: String) {
    if ok {
        browse.overlay = None;
        return;
    }
    if let Some(Overlay::Details(draft)) = browse.overlay.as_mut() {
        draft.submitting = false;
        draft.error = Some(if message.trim().is_empty() {
            "Could not save the task.".into()
        } else {
            message
        });
    }
}

pub fn run_now_finished(browse: &mut Browse, ok: bool, message: String) {
    if ok {
        if let Some(Overlay::RunNow(confirm)) = browse.overlay.take() {
            browse.overlay = Some(Overlay::Details(confirm.draft));
        }
        return;
    }
    if let Some(Overlay::RunNow(confirm)) = browse.overlay.as_mut() {
        confirm.submitting = false;
        confirm.error = Some(if message.trim().is_empty() {
            "Could not run the agent.".into()
        } else {
            message
        });
    }
}

/// Who a task is given to: an agent, or a team whose agent above picks one (plan/22).
#[derive(Debug, Clone, PartialEq)]
pub enum Assignee {
    Agent(AgentId),
    Team(TeamId),
}

/// The Details editor's assignee choices: nobody, the agents, then the teams by their path.
pub fn assignee_choices(agents: &[Agent], teams: &[Team]) -> Vec<(Option<Assignee>, String)> {
    let mut out = vec![(None, "Unassigned".to_owned())];
    for agent in agents {
        out.push((Some(Assignee::Agent(agent.id.clone())), agent.name.clone()));
    }
    for team in teams {
        out.push((
            Some(Assignee::Team(team.id.clone())),
            format!("{} (team)", crate::teams::team_path(team, teams)),
        ));
    }
    out
}

fn draft_assignee(draft: &DetailsDraft) -> Option<Assignee> {
    match (&draft.assignee_id, &draft.team_id) {
        (Some(agent), _) => Some(Assignee::Agent(agent.clone())),
        (None, Some(team)) => Some(Assignee::Team(team.clone())),
        (None, None) => None,
    }
}

pub fn project_choices(projects: &[Project], known: bool) -> Vec<(Option<ProjectId>, String)> {
    if !known {
        return vec![(None, "Projects could not be loaded.".to_owned())];
    }
    let mut out = vec![(None, "No project".to_owned())];
    for project in projects {
        out.push((Some(project.id.clone()), project.name.clone()));
    }
    out
}

/// The task and every task under it, so a parent picker cannot make a cycle.
pub fn subtree_ids(tasks: &[Task], root: &TaskId) -> HashSet<String> {
    let mut ids = HashSet::new();
    ids.insert(root.to_string());
    let mut grew = true;
    while grew {
        grew = false;
        for task in tasks {
            if let Some(parent) = &task.parent_task_id
                && ids.contains(&parent.to_string())
                && ids.insert(task.id.to_string())
            {
                grew = true;
            }
        }
    }
    ids
}

pub fn parent_choices(tasks: &[Task], self_id: &TaskId) -> Vec<(Option<TaskId>, String)> {
    let blocked = subtree_ids(tasks, self_id);
    let mut out = vec![(None, "No parent".to_owned())];
    for task in tasks {
        if blocked.contains(&task.id.to_string()) {
            continue;
        }
        out.push((
            Some(task.id.clone()),
            format!("#{} {}", task.number, task.title),
        ));
    }
    out
}

pub fn blocker_candidates<'a>(tasks: &'a [Task], self_id: &TaskId) -> Vec<&'a Task> {
    tasks.iter().filter(|task| &task.id != self_id).collect()
}

impl Browse {
    fn leave_task(&mut self) {
        self.open_id = None;
        self.comment_armed = false;
        self.comment_draft.clear();
        self.comment_submitting = false;
        self.comment_held = false;
        self.comment_error = None;
        self.slash_notice = None;
        self.raw_log = false;
        self.show_files = false;
        self.show_full = false;
        self.overlay = None;
        self.comments_asked.clear();
        self.comments_failed.clear();
        self.logs_asked.clear();
        self.seen_failed.clear();
    }
}

fn list_key(browse: &mut Browse, key: KeyEvent, view: &View<'_>) -> Option<Effect> {
    let len = listed(browse, view).shown.len();
    if len == 0 {
        browse.index = 0;
    } else if browse.index >= len {
        browse.index = len - 1;
    }
    match key.code {
        KeyCode::Char('f') => {
            browse.filter = browse.filter.next();
            browse.index = 0;
            Some(Effect::Handled)
        }
        KeyCode::Char('F') => {
            browse.extra_open = !browse.extra_open;
            Some(Effect::Handled)
        }
        KeyCode::Left if browse.extra_open => {
            browse.extra_field = match browse.extra_field {
                ExtraField::Status => ExtraField::Project,
                ExtraField::Agent => ExtraField::Status,
                ExtraField::Project => ExtraField::Agent,
            };
            Some(Effect::Handled)
        }
        KeyCode::Right if browse.extra_open => {
            browse.extra_field = match browse.extra_field {
                ExtraField::Status => ExtraField::Agent,
                ExtraField::Agent => ExtraField::Project,
                ExtraField::Project => ExtraField::Status,
            };
            Some(Effect::Handled)
        }
        KeyCode::Char(' ') if browse.extra_open => {
            cycle_extra(&mut browse.extra, browse.extra_field, view, true);
            browse.index = 0;
            Some(Effect::Handled)
        }
        KeyCode::Char('j') | KeyCode::Down => {
            let len = listed(browse, view).shown.len();
            if browse.index + 1 < len {
                browse.index += 1;
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            browse.index = browse.index.saturating_sub(1);
            Some(Effect::Handled)
        }
        KeyCode::Enter => Some(open_selected(browse, view)),
        KeyCode::Char('n') => Some(Effect::OpenCreate { parent: None }),
        KeyCode::Char('x') if browse.extra.is_active() => {
            browse.extra = ExtraFilters::default();
            browse.index = 0;
            Some(Effect::Handled)
        }
        KeyCode::Esc if browse.extra_open => {
            browse.extra_open = false;
            Some(Effect::Handled)
        }
        KeyCode::Esc => Some(Effect::ClearNotice),
        _ => None,
    }
}

fn detail_key(browse: &mut Browse, key: KeyEvent, view: &View<'_>) -> Option<Effect> {
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            browse.leave_task();
            Some(Effect::Handled)
        }
        KeyCode::Enter => Some(Effect::Handled),
        KeyCode::Char('j')
        | KeyCode::Char('k')
        | KeyCode::Down
        | KeyCode::Up
        | KeyCode::PageDown
        | KeyCode::PageUp => None,
        KeyCode::Char('a') => Some(open_approval(browse, view)),
        KeyCode::Char('l') => Some(look_at_approval(browse, view)),
        KeyCode::Char('g') => {
            browse.raw_log = !browse.raw_log;
            Some(Effect::Handled)
        }
        KeyCode::Char('i') => {
            browse.show_files = !browse.show_files;
            Some(Effect::Handled)
        }
        KeyCode::Char('s') => {
            browse.show_full = !browse.show_full;
            Some(Effect::Handled)
        }
        KeyCode::Char('w') => {
            browse.comment_armed = true;
            browse.comment_error = None;
            browse.comment_held = false;
            Some(Effect::Handled)
        }
        KeyCode::Char('d') => {
            if let Some(task) = current_task(browse, view) {
                browse.overlay = Some(Overlay::Details(draft_from(task, view)));
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('n') => {
            let parent = current_task(browse, view).map(|task| task.id.clone());
            Some(Effect::OpenCreate { parent })
        }
        _ => None,
    }
}

fn open_selected(browse: &mut Browse, view: &View<'_>) -> Effect {
    let shown = listed(browse, view).shown;
    let Some(task) = shown.get(browse.index) else {
        return Effect::Handled;
    };
    let task_id = task.id.clone();
    browse.open_id = Some(task_id.to_string());
    Effect::Calls(loads_for_open(browse, view, &task_id))
}

/// Open one task by its id (Home's "Pick an agent in Design" opens its task).
pub fn open_task(browse: &mut Browse, view: &View<'_>, task_id: &TaskId) -> Vec<Call> {
    browse.open_id = Some(task_id.to_string());
    loads_for_open(browse, view, task_id)
}

fn open_approval(browse: &Browse, view: &View<'_>) -> Effect {
    let Some(task_id) = browse.open_id.as_deref() else {
        return Effect::Handled;
    };
    let Some(approval) = view.approvals.iter().find(|approval| {
        approval.status == ApprovalStatus::Pending
            && approval
                .task_id
                .as_ref()
                .is_some_and(|id| id.as_str() == task_id)
    }) else {
        return Effect::Handled;
    };
    Effect::OpenApprove(approval.id.clone())
}

fn look_at_approval(browse: &Browse, view: &View<'_>) -> Effect {
    match open_approval(browse, view) {
        Effect::OpenApprove(id) => Effect::Look(id),
        other => other,
    }
}

fn loads_for_open(browse: &mut Browse, view: &View<'_>, task_id: &TaskId) -> Vec<Call> {
    let mut calls = Vec::new();
    let id = task_id.to_string();
    if browse.comments_asked.insert(id.clone()) {
        calls.push(Call::LoadComments(TasksCommentsParams {
            company_id: view.company_id.clone(),
            task_id: task_id.clone(),
        }));
    }
    if view.api_level >= crate::attachments::ATTACHMENTS_API_LEVEL
        && browse.attachments_asked.insert(id)
    {
        calls.push(Call::LoadAttachments(
            zerohead_core::AttachmentsListParams {
                company_id: view.company_id.clone(),
                task_id: task_id.clone(),
                run_id: None,
            },
        ));
    }
    let mut runs: Vec<&Run> = view
        .runs
        .iter()
        .filter(|run| run.task_id.as_ref() == Some(task_id))
        .collect();
    runs.sort_by_key(|run| std::cmp::Reverse(run.created_at));
    for run in runs.into_iter().take(LOGS_ON_OPEN) {
        if view.run_logs.contains_key(&run.id) || !browse.logs_asked.insert(run.id.to_string()) {
            continue;
        }
        calls.push(Call::LoadRunLog {
            company_id: view.company_id.clone(),
            run_id: run.id.clone(),
        });
    }
    for run in failed_unseen(view, task_id) {
        if let Some(call) =
            queue_mark_seen(browse, view.company_id, view.api_level, view.connected, run)
        {
            calls.push(call);
        }
    }
    calls
}

fn failed_unseen<'a>(view: &'a View<'_>, task_id: &TaskId) -> Vec<&'a Run> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for run in view.unseen_failed.iter().chain(view.runs.iter()) {
        if run.task_id.as_ref() != Some(task_id) {
            continue;
        }
        if run.status != RunStatus::Failed || run.seen_at.is_some() {
            continue;
        }
        if seen.insert(run.id.to_string()) {
            out.push(run);
        }
    }
    out
}

fn comment_key(browse: &mut Browse, key: KeyEvent, view: &View<'_>) -> Effect {
    if browse.comment_submitting || held(&mut browse.comment_held, key.code) {
        return Effect::Handled;
    }
    let Some(task) = current_task(browse, view).cloned() else {
        browse.comment_armed = false;
        return Effect::Handled;
    };
    match key.code {
        KeyCode::Esc => {
            browse.comment_armed = false;
            Effect::Handled
        }
        KeyCode::Enter => send_comment(browse, view, &task),
        KeyCode::Backspace => {
            browse.comment_draft.pop();
            Effect::Handled
        }
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            browse.comment_draft.clear();
            Effect::Handled
        }
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && !ch.is_control() =>
        {
            browse.comment_error = None;
            browse.comment_draft.push(ch);
            Effect::Handled
        }
        _ => Effect::Handled,
    }
}

fn send_comment(browse: &mut Browse, view: &View<'_>, task: &Task) -> Effect {
    let body = browse.comment_draft.trim().to_owned();
    if body.is_empty() {
        browse.comment_error = Some("Write something before sending.".into());
        return Effect::Handled;
    }
    let has_live_assignee = task.assignee_agent_id.as_ref().is_some_and(|id| {
        view.agents.iter().any(|agent| {
            &agent.id == id && agent.archived_at.is_none() && agent.deleted_at.is_none()
        })
    });
    let reopen = task.status == TaskStatus::Done && has_live_assignee;
    browse.comment_error = None;
    browse.comment_submitting = true;
    browse.comment_held = true;
    Effect::Calls(vec![Call::Comment {
        params: TasksCommentParams {
            staged_upload_ids: None,
            company_id: view.company_id.clone(),
            task_id: task.id.clone(),
            body,
        },
        reopen,
    }])
}

fn overlay_key(browse: &mut Browse, key: KeyEvent, view: &View<'_>) -> Effect {
    let Some(overlay) = browse.overlay.take() else {
        return Effect::Handled;
    };
    match overlay {
        Overlay::Details(draft) => details_key(browse, draft, key, view),
        Overlay::RunNow(confirm) => run_now_key(browse, confirm, key, view),
    }
}

fn details_key(
    browse: &mut Browse,
    mut draft: DetailsDraft,
    key: KeyEvent,
    view: &View<'_>,
) -> Effect {
    if draft.submitting || held(&mut draft.held, key.code) {
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    }
    let editing = matches!(draft.focus, DetailsFocus::Title | DetailsFocus::Description);
    match key.code {
        KeyCode::Esc => Effect::Handled,
        KeyCode::Backspace if !editing => {
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Backspace => {
            match draft.focus {
                DetailsFocus::Title => {
                    draft.title.pop();
                }
                DetailsFocus::Description => {
                    draft.description.pop();
                }
                _ => {}
            }
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Char('u') if editing && key.modifiers.contains(KeyModifiers::CONTROL) => {
            match draft.focus {
                DetailsFocus::Title => draft.title.clear(),
                DetailsFocus::Description => draft.description.clear(),
                _ => {}
            }
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Char(ch)
            if editing
                && !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && !ch.is_control() =>
        {
            match draft.focus {
                DetailsFocus::Title => draft.title.push(ch),
                DetailsFocus::Description => draft.description.push(ch),
                _ => {}
            }
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Char('R') => begin_run_now(browse, draft, view),
        KeyCode::Char('n') => {
            let parent = draft.task_id.clone();
            browse.overlay = Some(Overlay::Details(draft));
            Effect::OpenCreate {
                parent: Some(parent),
            }
        }
        KeyCode::Enter if draft.focus == DetailsFocus::Description => {
            draft.description.push('\n');
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') if draft.focus == DetailsFocus::Save => {
            save_details(browse, draft, view)
        }
        KeyCode::Enter | KeyCode::Char(' ') if draft.focus == DetailsFocus::Cancel => {
            Effect::Handled
        }
        KeyCode::Enter | KeyCode::Tab | KeyCode::Down => {
            let next = nudge(&draft, view, draft.focus, true);
            // Enter never lands on Save: Tab goes there, so a held Enter cannot save.
            draft.focus = if key.code == KeyCode::Enter {
                crate::keys::enter_next(draft.focus, next)
            } else {
                next
            };
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Up | KeyCode::BackTab => {
            draft.focus = nudge(&draft, view, draft.focus, false);
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
            route_adjust(&mut draft, view, key.code);
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
        _ => {
            browse.overlay = Some(Overlay::Details(draft));
            Effect::Handled
        }
    }
}

fn save_details(browse: &mut Browse, mut draft: DetailsDraft, view: &View<'_>) -> Effect {
    let Some(task) = view.tasks.iter().find(|task| task.id == draft.task_id) else {
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    };
    if draft.title.trim().is_empty() {
        draft.error = Some("Title must not be empty.".into());
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    }
    let params = diff(&draft, view, task);
    if !update_changes(&params) {
        draft.error = Some("Nothing to save.".into());
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    }
    draft.error = None;
    draft.submitting = true;
    draft.held = true;
    browse.overlay = Some(Overlay::Details(draft));
    Effect::Calls(vec![Call::UpdateTask(params)])
}

fn begin_run_now(browse: &mut Browse, mut draft: DetailsDraft, view: &View<'_>) -> Effect {
    let Some(task) = view.tasks.iter().find(|task| task.id == draft.task_id) else {
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    };
    let Some(agent_id) = task.assignee_agent_id.clone() else {
        draft.error = Some("This task has no agent to run.".into());
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    };
    let agent = view.agents.iter().find(|agent| agent.id == agent_id);
    if agent.is_some_and(|agent| agent.status == AgentStatus::Paused) {
        let name = agent
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| "The agent".into());
        draft.error = Some(format!("{name} is paused"));
        browse.overlay = Some(Overlay::Details(draft));
        return Effect::Handled;
    }
    let agent_name = agent
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "The agent".into());
    let task_id = draft.task_id.clone();
    browse.overlay = Some(Overlay::RunNow(RunNowConfirm {
        draft,
        agent_id,
        agent_name,
        task_id,
        focus_confirm: false,
        submitting: false,
        held: false,
        error: None,
    }));
    Effect::Handled
}

fn run_now_key(
    browse: &mut Browse,
    mut confirm: RunNowConfirm,
    key: KeyEvent,
    view: &View<'_>,
) -> Effect {
    if confirm.submitting || held(&mut confirm.held, key.code) {
        browse.overlay = Some(Overlay::RunNow(confirm));
        return Effect::Handled;
    }
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            browse.overlay = Some(Overlay::Details(confirm.draft));
            Effect::Handled
        }
        KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down => {
            confirm.focus_confirm = !confirm.focus_confirm;
            browse.overlay = Some(Overlay::RunNow(confirm));
            Effect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') if !confirm.focus_confirm => {
            browse.overlay = Some(Overlay::Details(confirm.draft));
            Effect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            confirm.submitting = true;
            confirm.held = true;
            let params = AgentsRunNowParams {
                company_id: view.company_id.clone(),
                agent_id: confirm.agent_id.clone(),
                task_id: Some(confirm.task_id.clone()),
            };
            browse.overlay = Some(Overlay::RunNow(confirm));
            Effect::Calls(vec![Call::RunNow(params)])
        }
        _ => {
            browse.overlay = Some(Overlay::RunNow(confirm));
            Effect::Handled
        }
    }
}

fn draft_from(task: &Task, _view: &View<'_>) -> DetailsDraft {
    DetailsDraft {
        task_id: task.id.clone(),
        title: task.title.clone(),
        description: task.description.clone(),
        status: task.status,
        priority: task.priority,
        assignee_id: task.assignee_agent_id.clone(),
        team_id: task.assignee_team_id.clone(),
        project_id: task.project_id.clone(),
        parent_id: task.parent_task_id.clone(),
        blocked_by: task.blocked_by.clone(),
        blocker_at: 0,
        model_override: task.model_override.clone(),
        effort_override: task.effort_override.clone(),
        focus: DetailsFocus::Title,
        submitting: false,
        held: false,
        error: None,
    }
}

fn cycle_choice<T: Clone + PartialEq>(
    choices: &[(Option<T>, String)],
    current: Option<&T>,
    forward: bool,
) -> Option<T> {
    if choices.is_empty() {
        return None;
    }
    let pos = choices
        .iter()
        .position(|(id, _)| id.as_ref() == current)
        .unwrap_or(0);
    let next = if forward {
        (pos + 1) % choices.len()
    } else {
        (pos + choices.len() - 1) % choices.len()
    };
    choices[next].0.clone()
}

/// The model ids the agent's catalog offers, OpenRouter slugs included for Pi and OpenCode,
/// in the same order the agent's own model menu uses (`standalone_chat::model_choices`).
pub fn override_models(agent: Option<&Agent>, catalogs: &ModelCatalogs) -> Vec<ModelOption> {
    let Some(agent) = agent.filter(|agent| {
        !matches!(
            agent.adapter,
            zerohead_core::AdapterKind::Http | zerohead_core::AdapterKind::Process
        )
    }) else {
        return Vec::new();
    };
    let mut models: Vec<ModelOption> = catalogs.harness_catalog(agent.adapter).models;
    if matches!(
        agent.adapter,
        zerohead_core::AdapterKind::Pi | zerohead_core::AdapterKind::Opencode
    ) {
        for model in catalogs.openrouter_models() {
            if !models.iter().any(|m| m.id == model.id) {
                models.push(model);
            }
        }
    }
    models
}

/// The effort levels one override value supports: the chosen model's list, the union across
/// the catalog, or every level when no catalog knowledge exists at all.
fn override_effort_levels(
    _agent: Option<&Agent>,
    models: &[ModelOption],
    model_override: Option<&str>,
) -> Vec<EffortLevel> {
    let chosen = model_override
        .and_then(|id| crate::models::resolve_model(models, id))
        .map(|(entry, _)| entry.effort_levels.clone())
        .unwrap_or_default();
    if !chosen.is_empty() {
        return chosen;
    }
    let union = crate::models::union_effort_levels(models);
    if !union.is_empty() {
        return union;
    }
    // No catalog knowledge at all: offer every level, the engine accepts them all.
    EffortLevel::ALL.to_vec()
}

/// The model choices `(Option<id>, label)`: follow the agent, then each catalog model. A saved
/// value no list holds stays as its own choice, so cycling never loses it.
fn override_model_choices(
    agent: Option<&Agent>,
    models: &[ModelOption],
    saved: Option<&str>,
) -> Vec<(Option<String>, String)> {
    let name = agent
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "the agent".into());
    let mut out: Vec<(Option<String>, String)> = vec![(None, format!("Follow {name}"))];
    for model in models {
        let label = if model.label.trim().is_empty() || model.label == model.id {
            model.id.clone()
        } else {
            format!("{} ({})", model.label, model.id)
        };
        out.push((Some(model.id.clone()), label));
    }
    if let Some(saved) = saved.filter(|saved| !saved.trim().is_empty())
        && !models.iter().any(|m| m.id == saved)
    {
        out.push((Some(saved.to_owned()), saved.to_owned()));
    }
    out
}

/// The effort choices `(Option<level>, label)`: follow the agent, then each supported level.
/// The wire string is the level's [`EffortLevel::as_str`], the same string the engine stores.
fn override_effort_choices(
    agent: Option<&Agent>,
    models: &[ModelOption],
    model_override: Option<&str>,
    saved: Option<&str>,
) -> Vec<(Option<String>, String)> {
    let name = agent
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "the agent".into());
    let mut out: Vec<(Option<String>, String)> = vec![(None, format!("Follow {name}"))];
    for level in override_effort_levels(agent, models, model_override) {
        out.push((
            Some(level.as_str().to_owned()),
            crate::models::effort_label(level).to_owned(),
        ));
    }
    if let Some(saved) = saved.filter(|saved| !saved.trim().is_empty())
        && !out.iter().any(|(id, _)| id.as_deref() == Some(saved))
    {
        out.push((Some(saved.to_owned()), saved.to_owned()));
    }
    out
}

/// What the details editor shows for the model and effort override fields, or `None` when the
/// fields are not drawn (an older computer, a chat thread, or a task gone from the list).
pub fn override_field_values<'a>(
    draft: &DetailsDraft,
    view: &View<'a>,
) -> Option<(String, String)> {
    if !overrides_shown(draft, view) {
        return None;
    }
    let task = view.tasks.iter().find(|task| task.id == draft.task_id)?;
    let agent = task
        .assignee_agent_id
        .as_ref()
        .and_then(|id| view.agents.iter().find(|agent| &agent.id == id));
    let name = agent
        .map(|agent| agent.name.clone())
        .unwrap_or_else(|| "the agent".into());
    let models = override_models(agent, view.model_catalogs);
    let model = match draft.model_override.as_deref() {
        None => format!("Follow {name}"),
        Some("") => format!("Follow {name}"),
        Some(id) => {
            let resolved = crate::models::resolve_model(&models, id);
            let label = match agent {
                Some(agent) => crate::models::model_display_label(agent.adapter, &models, id),
                None => resolved
                    .map(|(entry, _)| entry.label.clone())
                    .unwrap_or_else(|| id.to_owned()),
            };
            if label.trim().is_empty() || label == id {
                id.to_owned()
            } else {
                format!("{label} ({id})")
            }
        }
    };
    let effort = match draft.effort_override.as_deref() {
        None | Some("") => format!("Follow {name}"),
        Some(saved) => match crate::models::effort_str_label(saved) {
            Some(label) => label.to_owned(),
            None => saved.to_owned(),
        },
    };
    Some((model, effort))
}

pub fn assignee_label(id: Option<&AgentId>, agents: &[Agent]) -> String {
    match id {
        None => "Unassigned".into(),
        Some(id) => agents
            .iter()
            .find(|agent| &agent.id == id)
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| "An agent".into()),
    }
}

pub fn project_label(id: Option<&ProjectId>, projects: &[Project], known: bool) -> String {
    if !known {
        return "Projects could not be loaded.".into();
    }
    match id {
        None => "No project".into(),
        Some(id) => projects
            .iter()
            .find(|project| &project.id == id)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| "A project".into()),
    }
}

pub fn parent_label(id: Option<&TaskId>, tasks: &[Task]) -> String {
    match id {
        None => "No parent".into(),
        Some(id) => tasks
            .iter()
            .find(|task| &task.id == id)
            .map(|task| format!("#{} {}", task.number, task.title))
            .unwrap_or_else(|| "A task".into()),
    }
}

fn diff(draft: &DetailsDraft, view: &View<'_>, task: &Task) -> TasksUpdateParams {
    let mut params = TasksUpdateParams {
        company_id: view.company_id.clone(),
        task_id: task.id.clone(),
        title: None,
        description: None,
        status: None,
        priority: None,
        project_id: None,
        assignee_agent_id: None,
        assignee_team_id: None,
        parent_task_id: None,
        blocked_by: None,
        workspace_mode: None,
        model_override: None,
        effort_override: None,
        include_subtasks: false,
    };
    let title = draft.title.trim().to_owned();
    if title != task.title {
        params.title = Some(title);
    }
    if draft.description != task.description {
        params.description = Some(draft.description.clone());
    }
    if draft.status != task.status {
        params.status = Some(draft.status);
    }
    if draft.priority != task.priority {
        params.priority = Some(draft.priority);
    }
    if draft.assignee_id != task.assignee_agent_id || draft.team_id != task.assignee_team_id {
        // One of them: the computer clears the other.
        match (&draft.assignee_id, &draft.team_id) {
            (None, Some(team)) => params.assignee_team_id = Some(Some(team.clone())),
            (agent, _) => {
                params.assignee_agent_id = Some(agent.clone());
                if agent.is_none() && task.assignee_team_id.is_some() {
                    params.assignee_team_id = Some(None);
                }
            }
        }
    }
    if view.projects_known && draft.project_id != task.project_id {
        params.project_id = Some(draft.project_id.clone());
    }
    if draft.parent_id != task.parent_task_id {
        params.parent_task_id = Some(draft.parent_id.clone());
    }
    if !same_ids(&draft.blocked_by, &task.blocked_by) {
        params.blocked_by = Some(draft.blocked_by.clone());
    }
    if overrides_shown(draft, view) && draft.model_override != task.model_override {
        params.model_override = Some(draft.model_override.clone());
    }
    if overrides_shown(draft, view) && draft.effort_override != task.effort_override {
        params.effort_override = Some(draft.effort_override.clone());
    }
    params
}

fn update_changes(params: &TasksUpdateParams) -> bool {
    params.title.is_some()
        || params.description.is_some()
        || params.status.is_some()
        || params.priority.is_some()
        || params.project_id.is_some()
        || params.assignee_agent_id.is_some()
        || params.assignee_team_id.is_some()
        || params.parent_task_id.is_some()
        || params.blocked_by.is_some()
        || params.model_override.is_some()
        || params.effort_override.is_some()
}

fn same_ids(left: &[TaskId], right: &[TaskId]) -> bool {
    let mut left: Vec<_> = left.iter().map(ToString::to_string).collect();
    let mut right: Vec<_> = right.iter().map(ToString::to_string).collect();
    left.sort();
    right.sort();
    left == right
}

fn adjust(draft: &mut DetailsDraft, view: &View<'_>, forward: bool) {
    match draft.focus {
        DetailsFocus::Status => draft.status = cycle_array(&STATUSES, draft.status, forward),
        DetailsFocus::Priority => {
            draft.priority = cycle_array(&PRIORITIES, draft.priority, forward);
        }
        DetailsFocus::Assignee => {
            let choices = assignee_choices(view.agents, view.teams);
            let current = draft_assignee(draft);
            let next = cycle_choice(&choices, current.as_ref(), forward);
            draft.assignee_id = None;
            draft.team_id = None;
            match next {
                Some(Assignee::Agent(agent)) => draft.assignee_id = Some(agent),
                Some(Assignee::Team(team)) => draft.team_id = Some(team),
                None => {}
            }
        }
        DetailsFocus::Project if view.projects_known => {
            let choices = project_choices(view.projects, true);
            draft.project_id = cycle_choice(&choices, draft.project_id.as_ref(), forward);
        }
        DetailsFocus::Project => {}
        DetailsFocus::Parent => {
            let choices = parent_choices(view.tasks, &draft.task_id);
            draft.parent_id = cycle_choice(&choices, draft.parent_id.as_ref(), forward);
        }
        DetailsFocus::Blockers => {}
        DetailsFocus::Model | DetailsFocus::Effort => adjust_overrides(draft, view, forward),
        DetailsFocus::Title
        | DetailsFocus::Description
        | DetailsFocus::Save
        | DetailsFocus::Cancel => {}
    }
}

/// Cycles the model or the effort override. Changing the model moves the effort focus off a
/// level the new model does not support, back to following the agent.
fn adjust_overrides(draft: &mut DetailsDraft, view: &View<'_>, forward: bool) {
    let Some(task) = view.tasks.iter().find(|task| task.id == draft.task_id) else {
        return;
    };
    let agent = task
        .assignee_agent_id
        .as_ref()
        .and_then(|id| view.agents.iter().find(|agent| &agent.id == id));
    let models = override_models(agent, view.model_catalogs);
    // The choices are seeded from the *saved* value, so a value the owner has cycled away from
    // stays on the list and can be cycled back to.
    let saved_model = task.model_override.as_deref();
    let saved_effort = task.effort_override.as_deref();
    match draft.focus {
        DetailsFocus::Model => {
            let choices = override_model_choices(agent, &models, saved_model);
            draft.model_override = cycle_choice(&choices, draft.model_override.as_ref(), forward);
            let supported = override_effort_levels(agent, &models, draft.model_override.as_deref());
            let saved_effort = draft
                .effort_override
                .as_deref()
                .and_then(zerohead_core::harness::EffortLevel::from_name);
            if draft.effort_override.is_some()
                && !saved_effort.is_some_and(|level| supported.contains(&level))
            {
                draft.effort_override = None;
            }
        }
        DetailsFocus::Effort => {
            let choices = override_effort_choices(
                agent,
                &models,
                draft.model_override.as_deref(),
                saved_effort,
            );
            draft.effort_override = cycle_choice(&choices, draft.effort_override.as_ref(), forward);
        }
        _ => {}
    }
}

fn toggle_blocker(draft: &mut DetailsDraft, view: &View<'_>) {
    let Some(task) = blocker_candidates(view.tasks, &draft.task_id)
        .get(draft.blocker_at)
        .copied()
    else {
        return;
    };
    if let Some(index) = draft.blocked_by.iter().position(|id| id == &task.id) {
        draft.blocked_by.remove(index);
    } else {
        draft.blocked_by.push(task.id.clone());
    }
}

fn nudge(
    draft: &DetailsDraft,
    view: &View<'_>,
    focus: DetailsFocus,
    forward: bool,
) -> DetailsFocus {
    let order = details_order(draft, view);
    let pos = order.iter().position(|item| *item == focus).unwrap_or(0);
    let len = order.len();
    let next = if forward {
        (pos + 1) % len
    } else {
        (pos + len - 1) % len
    };
    order[next]
}

fn cycle_array<T: Copy + PartialEq>(items: &[T], current: T, forward: bool) -> T {
    let pos = items.iter().position(|item| *item == current).unwrap_or(0);
    let len = items.len();
    if len == 0 {
        return current;
    }
    let next = if forward {
        (pos + 1) % len
    } else {
        (pos + len - 1) % len
    };
    items[next]
}

fn cycle_index(index: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

fn cycle_extra(extra: &mut ExtraFilters, field: ExtraField, view: &View<'_>, forward: bool) {
    match field {
        ExtraField::Status => {
            let order = [
                None,
                Some(TaskStatus::Backlog),
                Some(TaskStatus::Todo),
                Some(TaskStatus::InProgress),
                Some(TaskStatus::InReview),
                Some(TaskStatus::Blocked),
                Some(TaskStatus::Done),
                Some(TaskStatus::Cancelled),
            ];
            let pos = order
                .iter()
                .position(|item| *item == extra.status)
                .unwrap_or(0);
            let next = if forward {
                (pos + 1) % order.len()
            } else {
                (pos + order.len() - 1) % order.len()
            };
            extra.status = order[next];
        }
        ExtraField::Agent => {
            let mut ids = vec![String::new()];
            for agent in view.agents {
                ids.push(agent.id.to_string());
            }
            ids.push(UNASSIGNED.to_owned());
            extra.agent = cycle_string(&ids, &extra.agent, forward);
        }
        ExtraField::Project => {
            let mut ids = vec![String::new()];
            for project in view.projects {
                ids.push(project.id.to_string());
            }
            ids.push(NO_PROJECT.to_owned());
            extra.project = cycle_string(&ids, &extra.project, forward);
        }
    }
}

fn cycle_string(items: &[String], current: &str, forward: bool) -> String {
    let pos = items.iter().position(|item| item == current).unwrap_or(0);
    let len = items.len();
    if len == 0 {
        return String::new();
    }
    let next = if forward {
        (pos + 1) % len
    } else {
        (pos + len - 1) % len
    };
    items[next].clone()
}

/// Space on blockers toggles. Left and right move. `forward` is true for both
/// Right and Space, so the caller passes which key it was via a dedicated path.
fn adjust_blockers(draft: &mut DetailsDraft, view: &View<'_>, key: KeyCode) {
    let len = blocker_candidates(view.tasks, &draft.task_id).len();
    if len == 0 {
        return;
    }
    match key {
        KeyCode::Left => draft.blocker_at = cycle_index(draft.blocker_at, len, false),
        KeyCode::Right => draft.blocker_at = cycle_index(draft.blocker_at, len, true),
        KeyCode::Char(' ') => toggle_blocker(draft, view),
        _ => {}
    }
}

struct Listed<'a> {
    narrowed: Vec<&'a Task>,
    shown: Vec<&'a Task>,
    waiting: HashSet<String>,
    runs_by: HashMap<String, Vec<&'a Run>>,
}

fn listed<'a>(browse: &Browse, view: &View<'a>) -> Listed<'a> {
    let refs: Vec<&Task> = view.tasks.iter().collect();
    let narrowed = apply_extra_filters(&refs, &browse.extra);
    let unseen = if view.api_level >= SEEN_MARK_API_LEVEL {
        view.unseen_failed
    } else {
        &[]
    };
    let mut waiting = waiting_task_ids(view.approvals, unseen);
    // A team's task nobody above can pick waits on the owner too (plan/22).
    for (task, _) in crate::teams::team_tasks_waiting(view.tasks, view.agents, view.teams) {
        waiting.insert(task.id.to_string());
    }
    let runs_by = latest_runs_by_task(view.runs);
    let running = running_ids(&runs_by);
    let filtered: Vec<&Task> = narrowed
        .iter()
        .copied()
        .filter(|task| match browse.filter {
            TaskFilter::Open => is_open_task(task),
            TaskFilter::Waiting => waiting.contains(&task.id.to_string()),
            TaskFilter::Finished => !is_open_task(task),
            TaskFilter::All => true,
        })
        .collect();
    let shown = sort_tasks(filtered, &waiting, &running);
    Listed {
        narrowed,
        shown,
        waiting,
        runs_by,
    }
}

fn running_ids(runs_by: &HashMap<String, Vec<&Run>>) -> HashSet<String> {
    runs_by
        .iter()
        .filter(|(_, runs)| runs.iter().any(|run| run.status == RunStatus::Running))
        .map(|(id, _)| id.clone())
        .collect()
}

fn current_task<'a>(browse: &Browse, view: &'a View<'_>) -> Option<&'a Task> {
    let id = browse.open_id.as_deref()?;
    view.tasks.iter().find(|task| task.id.as_str() == id)
}

fn held(latched: &mut bool, code: KeyCode) -> bool {
    if !*latched {
        return false;
    }
    if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
        true
    } else {
        *latched = false;
        false
    }
}

// The blocker arm of `adjust` cannot tell Space from Right. Handle blockers here
// by replacing that arm: `adjust` skips blockers and the key match calls this.
fn route_adjust(draft: &mut DetailsDraft, view: &View<'_>, key: KeyCode) {
    if draft.focus == DetailsFocus::Blockers {
        adjust_blockers(draft, view, key);
    } else {
        let forward = !matches!(key, KeyCode::Left);
        adjust(draft, view, forward);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::{Actor, AdapterKind, AgentStatus, AgentTrust, TaskKind};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn press(browse: &mut Browse, code: KeyCode, view: &View<'_>) -> Option<Effect> {
        on_key(browse, key(code), view)
    }

    fn calls_of(effect: Option<Effect>) -> Vec<Call> {
        match effect {
            Some(Effect::Calls(calls)) => calls,
            other => panic!("expected calls, got {other:?}"),
        }
    }

    fn tab(browse: &mut Browse, times: usize, view: &View<'_>) {
        for _ in 0..times {
            assert!(matches!(
                press(browse, KeyCode::Tab, view),
                Some(Effect::Handled)
            ));
        }
    }

    fn details(browse: &Browse) -> &DetailsDraft {
        match &browse.overlay {
            Some(Overlay::Details(draft)) => draft,
            other => panic!("expected the details editor, got {other:?}"),
        }
    }

    fn model_entry(
        id: &str,
        label: &str,
        effort_levels: &[EffortLevel],
        is_default: bool,
    ) -> ModelOption {
        ModelOption {
            id: id.into(),
            label: label.into(),
            resolved_id: None,
            description: None,
            context_window: None,
            effort_levels: effort_levels.to_vec(),
            default_effort: None,
            effort_model_ids: std::collections::BTreeMap::new(),
            is_default,
            secondary: false,
            subscription_note: None,
            source: zerohead_core::harness::ModelSource::Fallback,
        }
    }

    /// A catalog with two Claude Code models and two OpenRouter models, so a Claude Code
    /// agent and a Pi agent can both be tested with one world.
    fn test_catalogs() -> ModelCatalogs {
        let mut catalogs = ModelCatalogs::default();
        let models = vec![
            model_entry(
                "opus",
                "Claude Opus",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                true,
            ),
            model_entry(
                "haiku",
                "Claude Haiku",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                false,
            ),
        ];
        catalogs.harnesses.insert(
            AdapterKind::ClaudeCode,
            zerohead_core::harness::HarnessModels {
                harness: AdapterKind::ClaudeCode,
                source: zerohead_core::harness::ModelSource::Discovered,
                account_note: None,
                fetched_at: None,
                models: models.clone(),
                problem: None,
            },
        );
        catalogs.harnesses.insert(
            AdapterKind::Pi,
            zerohead_core::harness::HarnessModels {
                harness: AdapterKind::Pi,
                source: zerohead_core::harness::ModelSource::Discovered,
                account_note: None,
                fetched_at: None,
                models,
                problem: None,
            },
        );
        catalogs.openrouter = Some(zerohead_core::harness::OpenRouterModelsResult {
            source: zerohead_core::harness::ModelSource::Discovered,
            fetched_at: None,
            models: vec![
                model_entry(
                    "openai/gpt-5",
                    "OpenAI: GPT-5",
                    &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                    false,
                ),
                model_entry(
                    "anthropic/claude-sonnet-4-5",
                    "Anthropic: Claude Sonnet 4.5",
                    &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                    true,
                ),
            ],
            problem: None,
        });
        catalogs
    }

    /// The `(id, label)` pairs the model choices offer, as the details editor shows them.
    fn model_choices(browse: &Browse, view: &View<'_>) -> Vec<String> {
        let draft = details(browse);
        let task = view
            .tasks
            .iter()
            .find(|task| task.id == draft.task_id)
            .unwrap();
        let agent = task
            .assignee_agent_id
            .as_ref()
            .and_then(|id| view.agents.iter().find(|agent| &agent.id == id));
        let models = override_models(agent, view.model_catalogs);
        override_model_choices(agent, &models, task.model_override.as_deref())
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    }

    fn effort_choices(browse: &Browse, view: &View<'_>) -> Vec<String> {
        let draft = details(browse);
        let task = view
            .tasks
            .iter()
            .find(|task| task.id == draft.task_id)
            .unwrap();
        let agent = task
            .assignee_agent_id
            .as_ref()
            .and_then(|id| view.agents.iter().find(|agent| &agent.id == id));
        let models = override_models(agent, view.model_catalogs);
        override_effort_choices(
            agent,
            &models,
            draft.model_override.as_deref(),
            task.effort_override.as_deref(),
        )
        .into_iter()
        .map(|(_, label)| label)
        .collect()
    }

    fn task(id: &str, number: i64, title: &str, updated_at: i64) -> Task {
        Task {
            id: TaskId::from(id),
            number,
            title: title.into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: None,
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            created_at: updated_at,
            updated_at,
            invoked_skill_path: None,
            invocation: None,
        }
    }

    fn agent(id: &str, name: &str) -> Agent {
        Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from(id),
            name: name.into(),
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
        }
    }

    fn failed(id: &str, task_id: &str) -> Run {
        Run {
            id: RunId::from(id),
            agent_id: AgentId::from("ada"),
            task_id: Some(TaskId::from(task_id)),
            status: RunStatus::Failed,
            started_at: Some(1_000),
            finished_at: Some(2_000),
            exit_code: Some(1),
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
            created_at: 1_000,
            updated_at: 2_000,
        }
    }

    struct World {
        company: CompanyId,
        tasks: Vec<Task>,
        runs: Vec<Run>,
        unseen: Vec<Run>,
        agents: Vec<Agent>,
        logs: HashMap<RunId, Vec<RunLogEntry>>,
        catalogs: ModelCatalogs,
    }

    impl World {
        fn view(&self, api_level: u32) -> View<'_> {
            View {
                company_id: &self.company,
                api_level,
                connected: true,
                tasks: &self.tasks,
                runs: &self.runs,
                unseen_failed: &self.unseen,
                approvals: &[],
                agents: &self.agents,
                projects: &[],
                projects_known: true,
                run_logs: &self.logs,
                teams: &[],
                model_catalogs: &self.catalogs,
            }
        }
    }

    fn world(tasks: Vec<Task>, runs: Vec<Run>, agents: Vec<Agent>) -> World {
        World {
            company: CompanyId::from("c1"),
            unseen: runs.clone(),
            tasks,
            runs,
            agents,
            logs: HashMap::new(),
            catalogs: test_catalogs(),
        }
    }

    fn mark_seen(calls: &[Call]) -> usize {
        calls
            .iter()
            .filter(|call| matches!(call, Call::MarkSeen(_)))
            .count()
    }

    #[test]
    fn a_teams_task_nobody_above_can_pick_waits_on_the_owner() {
        let mut given = task("t1", 1, "Count the chairs", 20);
        given.assignee_team_id = Some(zerohead_core::TeamId::from("ops"));
        let plain = task("t2", 2, "Other", 10);
        let w = world(vec![given, plain], vec![], vec![agent("ada", "Ada")]);
        let teams = [zerohead_core::Team {
            id: zerohead_core::TeamId::from("ops"),
            name: "Ops".into(),
            parent_agent_id: None,
            parent_team_id: None,
            created_at: 1,
            updated_at: 1,
        }];
        let view = View {
            teams: &teams,
            ..w.view(SEEN_MARK_API_LEVEL)
        };
        let browse = Browse {
            filter: TaskFilter::Waiting,
            ..Browse::default()
        };
        let board = task_board(&browse, &view, 100, &TimeZone::UTC);
        assert_eq!(board.counts.waiting, 1);
        let shown: Vec<&str> = board.shown.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(shown, ["t1"]);
    }

    #[test]
    fn look_goes_to_the_approval_and_approve_still_opens_the_dialog() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let approval = Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Run the migration".into(),
            details: String::new(),
            agent_id: AgentId::from("ada"),
            run_id: RunId::from("r1"),
            task_id: Some(TaskId::from("t1")),
            blocked_task: false,
            status: ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            reason: None,
            external: None,
            hire: None,
            delete: None,
            created_at: 1,
            updated_at: 1,
        };
        let approvals = [approval];
        let mut view = world.view(2);
        view.approvals = &approvals;
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        let look = press(&mut browse, KeyCode::Char('l'), &view);
        assert!(
            matches!(look, Some(Effect::Look(_))),
            "l opens the approval, got {look:?}"
        );
        let approve = press(&mut browse, KeyCode::Char('a'), &view);
        assert!(
            matches!(approve, Some(Effect::OpenApprove(_))),
            "a still opens the confirmation, got {approve:?}"
        );
    }

    #[test]
    fn opening_a_failed_task_marks_seen_once() {
        let login = task("t1", 1, "Login redirect", 20);
        let run = failed("r1", "t1");
        let world = world(vec![login], vec![run], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();

        let first = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(mark_seen(&first), 1);
        assert!(
            first
                .iter()
                .any(|call| matches!(call, Call::LoadComments(_)))
        );

        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));

        press(&mut browse, KeyCode::Esc, &view);
        let again = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(mark_seen(&again), 0);
    }

    #[test]
    fn an_older_server_loads_comments_and_does_not_mark_seen() {
        let login = task("t1", 1, "Login redirect", 20);
        let run = failed("r1", "t1");
        let world = world(vec![login], vec![run], vec![]);
        let view = world.view(1);
        let mut browse = Browse::default();
        let first = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert!(
            first
                .iter()
                .any(|call| matches!(call, Call::LoadComments(_)))
        );
        assert_eq!(mark_seen(&first), 0);
    }

    #[test]
    fn a_comment_sends_once_and_an_empty_one_does_not() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('w'), &view);

        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        assert_eq!(
            browse.comment_error.as_deref(),
            Some("Write something before sending.")
        );

        press(&mut browse, KeyCode::Char('h'), &view);
        press(&mut browse, KeyCode::Char('i'), &view);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::Comment { params, reopen } => {
                assert_eq!(params.body, "hi");
                assert!(!reopen);
            }
            other => panic!("expected a comment, got {other:?}"),
        }
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
    }

    #[test]
    fn commenting_on_a_done_task_with_live_assignee_requests_reopen() {
        let mut done = task("t1", 1, "Follow up", 20);
        done.status = TaskStatus::Done;
        done.assignee_agent_id = Some(AgentId::from("ada"));
        let mut world = world(vec![done], vec![], vec![]);
        world.agents = vec![agent("ada", "Ada")];
        let view = world.view(2);
        let mut browse = Browse {
            filter: TaskFilter::All,
            ..Browse::default()
        };
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('w'), &view);
        press(&mut browse, KeyCode::Char('o'), &view);
        press(&mut browse, KeyCode::Char('k'), &view);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::Comment { params, reopen } => {
                assert_eq!(params.body, "ok");
                assert!(*reopen);
            }
            other => panic!("expected a reopening comment, got {other:?}"),
        }
    }

    #[test]
    fn commenting_on_a_cancelled_task_does_not_request_reopen() {
        let mut cancelled = task("t1", 1, "Dropped", 20);
        cancelled.status = TaskStatus::Cancelled;
        cancelled.assignee_agent_id = Some(AgentId::from("ada"));
        let mut world = world(vec![cancelled], vec![], vec![]);
        world.agents = vec![agent("ada", "Ada")];
        let view = world.view(2);
        let mut browse = Browse {
            filter: TaskFilter::All,
            ..Browse::default()
        };
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('w'), &view);
        press(&mut browse, KeyCode::Char('o'), &view);
        press(&mut browse, KeyCode::Char('k'), &view);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::Comment { params, reopen } => {
                assert_eq!(params.body, "ok");
                assert!(!*reopen);
            }
            other => panic!("expected a non-reopening comment, got {other:?}"),
        }
    }

    #[test]
    fn comment_finished_reopen_error_disarms_and_ignores_stale_task() {
        let mut browse = Browse {
            open_id: Some("t1".into()),
            comment_armed: true,
            comment_draft: "follow up".into(),
            comment_submitting: true,
            comment_held: true,
            ..Browse::default()
        };
        let saved = TaskComment {
            id: zerohead_core::CommentId::from("c1"),
            task_id: TaskId::from("t1"),
            author: Actor::User,
            body: "follow up".into(),
            invocation: None,
            created_at: 2_000,
        };
        // Stale response for another task must not touch t1's composer state.
        comment_finished(
            &mut browse,
            &TaskId::from("t-other"),
            Err("stale error".into()),
            None,
        );
        assert!(browse.comment_armed);
        assert!(browse.comment_submitting);
        assert_eq!(browse.comment_error, None);

        // Partial failure on t1: clears draft, disarms composer & latch so 'd' opens Details, keeps error.
        comment_finished(
            &mut browse,
            &TaskId::from("t1"),
            Ok(saved),
            Some("Comment saved, but could not reopen.".into()),
        );
        assert!(!browse.comment_armed);
        assert!(!browse.comment_submitting);
        assert!(!browse.comment_held);
        assert!(browse.comment_draft.is_empty());
        assert_eq!(
            browse.comment_error.as_deref(),
            Some("Comment saved, but could not reopen.")
        );
    }

    #[test]
    fn a_failed_comment_does_not_send_again_until_another_key() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('w'), &view);
        press(&mut browse, KeyCode::Char('h'), &view);
        press(&mut browse, KeyCode::Char('i'), &view);
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
        comment_finished(
            &mut browse,
            &TaskId::from("t1"),
            Err("The server refused it.".into()),
            None,
        );
        assert_eq!(
            browse.comment_error.as_deref(),
            Some("The server refused it.")
        );
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        press(&mut browse, KeyCode::Char('!'), &view);
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
    }

    #[test]
    fn a_parent_picker_skips_the_task_and_its_descendants() {
        let parent = task("p", 1, "Parent", 1);
        let mut child = task("c", 2, "Child", 1);
        child.parent_task_id = Some(TaskId::from("p"));
        let mut grandchild = task("g", 3, "Grandchild", 1);
        grandchild.parent_task_id = Some(TaskId::from("c"));
        let other = task("o", 4, "Other", 1);
        let choices = parent_choices(&[parent, child, grandchild, other], &TaskId::from("p"));
        let ids: Vec<_> = choices
            .iter()
            .filter_map(|(id, _)| id.as_ref().map(|id| id.to_string()))
            .collect();
        assert_eq!(ids, vec!["o".to_string()]);
    }

    #[test]
    fn f_cycles_the_task_filter() {
        let world = world(vec![], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        assert_eq!(browse.filter, TaskFilter::Open);
        press(&mut browse, KeyCode::Char('f'), &view);
        assert_eq!(browse.filter, TaskFilter::Waiting);
        press(&mut browse, KeyCode::Char('f'), &view);
        assert_eq!(browse.filter, TaskFilter::Finished);
        press(&mut browse, KeyCode::Char('f'), &view);
        assert_eq!(browse.filter, TaskFilter::All);
    }

    #[test]
    fn changing_status_does_not_call_the_server_until_save() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 2, &view);
        assert!(matches!(
            press(&mut browse, KeyCode::Right, &view),
            Some(Effect::Handled)
        ));
        assert_eq!(details(&browse).status, TaskStatus::InProgress);
        assert!(details(&browse).error.is_none());
    }

    #[test]
    fn save_with_no_changes_does_not_call() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        assert_eq!(details(&browse).error.as_deref(), Some("Nothing to save."));
    }

    #[test]
    fn save_sends_one_update_for_a_status_change() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 2, &view);
        press(&mut browse, KeyCode::Right, &view);
        tab(&mut browse, 6, &view);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.status, Some(TaskStatus::InProgress));
                assert!(params.title.is_none());
                assert!(params.assignee_agent_id.is_none());
            }
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn run_now_confirms_before_it_wakes_the_saved_assignee() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let world = world(vec![login], vec![], vec![agent("ada", "Ada")]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 2, &view);
        press(&mut browse, KeyCode::Char('R'), &view);
        match &browse.overlay {
            Some(Overlay::RunNow(confirm)) => {
                assert!(!confirm.focus_confirm);
                assert_eq!(confirm.agent_id.as_str(), "ada");
            }
            other => panic!("expected the run-now confirmation, got {other:?}"),
        }
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        assert!(matches!(browse.overlay, Some(Overlay::Details(_))));

        press(&mut browse, KeyCode::Char('R'), &view);
        press(&mut browse, KeyCode::Tab, &view);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::RunNow(params) => {
                assert_eq!(params.agent_id.as_str(), "ada");
                assert_eq!(params.task_id.as_ref().map(|id| id.as_str()), Some("t1"));
            }
            other => panic!("expected run now, got {other:?}"),
        }
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
    }

    #[test]
    fn run_now_without_an_assignee_does_not_call() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 2, &view);
        assert!(matches!(
            press(&mut browse, KeyCode::Char('R'), &view),
            Some(Effect::Handled)
        ));
        assert_eq!(
            details(&browse).error.as_deref(),
            Some("This task has no agent to run.")
        );
    }

    #[test]
    fn space_toggles_a_blocker_and_right_only_moves() {
        let login = task("t1", 2, "Login redirect", 20);
        let other = task("t2", 1, "Other", 10);
        let world = world(vec![login, other], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 7, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Blockers);
        press(&mut browse, KeyCode::Right, &view);
        assert!(details(&browse).blocked_by.is_empty());
        press(&mut browse, KeyCode::Char(' '), &view);
        assert_eq!(
            details(&browse)
                .blocked_by
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            vec!["t2"]
        );
        press(&mut browse, KeyCode::Char(' '), &view);
        assert!(details(&browse).blocked_by.is_empty());
    }

    #[test]
    fn details_keeps_parent_assignee_and_project_by_id_across_refresh_reorder() {
        let t1 = task("t1", 1, "Target", 20);
        let t2 = task("t2", 2, "Alpha parent", 10);
        let t3 = task("t3", 3, "Beta parent", 5);
        let p1 = Project {
            id: ProjectId::from("p1"),
            name: "Alpha proj".into(),
            path: "/work/a".into(),
            environment: Default::default(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 1,
            updated_at: 1,
        };
        let p2 = Project {
            id: ProjectId::from("p2"),
            name: "Beta proj".into(),
            path: "/work/b".into(),
            environment: Default::default(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 2,
            updated_at: 2,
        };
        let projects_a = vec![p1.clone(), p2.clone()];
        let world_a = world(
            vec![t1.clone(), t2.clone(), t3.clone()],
            vec![],
            vec![agent("ada", "Ada"), agent("bo", "Bo")],
        );
        let mut view_a = world_a.view(3);
        view_a.projects = &projects_a;

        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view_a);
        press(&mut browse, KeyCode::Char('d'), &view_a);
        // Move to Assignee (4 tabs from Title: Desc, Status, Priority, Assignee), pick Bo (2 Right).
        tab(&mut browse, 4, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        assert_eq!(details(&browse).assignee_id, Some(AgentId::from("bo")));
        // Project (1 tab), pick Beta proj (2 Right).
        tab(&mut browse, 1, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        assert_eq!(details(&browse).project_id, Some(ProjectId::from("p2")));
        // Parent (1 tab), pick Beta parent (2 Right).
        tab(&mut browse, 1, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        press(&mut browse, KeyCode::Right, &view_a);
        assert_eq!(details(&browse).parent_id, Some(TaskId::from("t3")));

        // Snapshot arrives and reorders tasks, agents, projects before Save.
        let projects_b = vec![p2, p1];
        let world_b = world(
            vec![t3, t1, t2],
            vec![],
            vec![agent("bo", "Bo"), agent("ada", "Ada")],
        );
        let mut view_b = world_b.view(3);
        view_b.projects = &projects_b;

        // Move to Save (2 tabs: Blockers -> Save) and press Enter.
        tab(&mut browse, 2, &view_b);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        let calls = calls_of(press(&mut browse, KeyCode::Enter, &view_b));
        assert_eq!(calls.len(), 1);
        match &calls[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.assignee_agent_id, Some(Some(AgentId::from("bo"))));
                assert_eq!(params.project_id, Some(Some(ProjectId::from("p2"))));
                assert_eq!(params.parent_task_id, Some(Some(TaskId::from("t3"))));
            }
            other => panic!("expected UpdateTask, got {other:?}"),
        }
    }

    #[test]
    fn details_gives_a_task_to_a_team_and_back_to_nobody() {
        let t1 = task("t1", 1, "Target", 20);
        let world_a = world(vec![t1.clone()], vec![], vec![agent("ada", "Ada")]);
        let design = Team {
            id: TeamId::from("design"),
            name: "Design".into(),
            parent_agent_id: Some(AgentId::from("ada")),
            parent_team_id: None,
            created_at: 1,
            updated_at: 1,
        };
        let teams = vec![design];
        let mut view = world_a.view(21);
        view.teams = &teams;
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 4, &view);
        // Unassigned, Ada, then Design.
        press(&mut browse, KeyCode::Right, &view);
        press(&mut browse, KeyCode::Right, &view);
        assert_eq!(details(&browse).team_id, Some(TeamId::from("design")));
        assert_eq!(details(&browse).assignee_id, None);
        tab(&mut browse, 4, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        let calls = calls_of(press(&mut browse, KeyCode::Enter, &view));
        match &calls[..] {
            [Call::UpdateTask(params)] => {
                assert_eq!(params.assignee_team_id, Some(Some(TeamId::from("design"))));
                assert_eq!(params.assignee_agent_id, None);
            }
            other => panic!("expected one UpdateTask, got {other:?}"),
        }

        // A task given to Design: Unassigned sends both empty.
        let mut given = t1;
        given.assignee_team_id = Some(TeamId::from("design"));
        let world_b = world(vec![given], vec![], vec![agent("ada", "Ada")]);
        let mut view = world_b.view(21);
        view.teams = &teams;
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 4, &view);
        press(&mut browse, KeyCode::Right, &view);
        assert_eq!(details(&browse).team_id, None);
        tab(&mut browse, 4, &view);
        let calls = calls_of(press(&mut browse, KeyCode::Enter, &view));
        match &calls[..] {
            [Call::UpdateTask(params)] => {
                assert_eq!(params.assignee_agent_id, Some(None));
                assert_eq!(params.assignee_team_id, Some(None));
            }
            other => panic!("expected one UpdateTask, got {other:?}"),
        }
    }

    #[test]
    fn details_preserves_description_spaces_supports_newlines_and_blocks_paused_run_now() {
        let mut t1 = task("t1", 1, "Login", 20);
        t1.assignee_agent_id = Some(AgentId::from("ada"));
        let mut ada = agent("ada", "Ada");
        ada.status = AgentStatus::Paused;
        let world = world(vec![t1], vec![], vec![ada]);
        let view = world.view(2);

        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);

        // Clearing title gives web's exact error message.
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &view,
        );
        tab(&mut browse, 8, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        press(&mut browse, KeyCode::Enter, &view);
        assert_eq!(
            details(&browse).error.as_deref(),
            Some("Title must not be empty.")
        );

        // Restore title, edit Description with leading/trailing spaces and newline.
        tab(&mut browse, 2, &view); // Cancel -> Title
        assert_eq!(details(&browse).focus, DetailsFocus::Title);
        for ch in "Login".chars() {
            press(&mut browse, KeyCode::Char(ch), &view);
        }
        tab(&mut browse, 1, &view); // Description
        assert_eq!(details(&browse).focus, DetailsFocus::Description);
        for ch in "  line1".chars() {
            press(&mut browse, KeyCode::Char(ch), &view);
        }
        press(&mut browse, KeyCode::Enter, &view);
        for ch in "line2  ".chars() {
            press(&mut browse, KeyCode::Char(ch), &view);
        }
        // Paused saved assignee blocks Run now and says so.
        tab(&mut browse, 1, &view); // Status (not editing text)
        press(&mut browse, KeyCode::Char('R'), &view);
        assert!(matches!(browse.overlay, Some(Overlay::Details(_))));
        assert_eq!(details(&browse).error.as_deref(), Some("Ada is paused"));

        // Save keeps description whitespace verbatim.
        tab(&mut browse, 6, &view); // Save
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        let calls = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(calls.len(), 1);
        match &calls[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.description.as_deref(), Some("  line1\nline2  "));
            }
            other => panic!("expected UpdateTask, got {other:?}"),
        }
    }

    #[test]
    fn comment_and_details_ignore_modifier_and_control_chars_and_ctrl_u_clears() {
        let t1 = task("t1", 1, "Login", 20);
        let world = world(vec![t1], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);

        // Comment box
        press(&mut browse, KeyCode::Char('w'), &view);
        press(&mut browse, KeyCode::Char('a'), &view);
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &view,
        );
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT),
            &view,
        );
        press(&mut browse, KeyCode::Char('\x01'), &view);
        assert_eq!(browse.comment_draft, "a");
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &view,
        );
        assert!(browse.comment_draft.is_empty());
        press(&mut browse, KeyCode::Esc, &view);

        // Details title and description
        press(&mut browse, KeyCode::Char('d'), &view);
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &view,
        );
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('z'), KeyModifiers::ALT),
            &view,
        );
        press(&mut browse, KeyCode::Char('\x07'), &view);
        assert_eq!(details(&browse).title, "Login");
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &view,
        );
        assert!(details(&browse).title.is_empty());
    }

    #[test]
    fn stale_task_index_clamps_and_missing_open_task_closes() {
        let t1 = task("t1", 1, "First", 20);
        let t2 = task("t2", 2, "Second", 10);
        let world2 = world(vec![t1.clone(), t2], vec![], vec![]);
        let view2 = world2.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Char('j'), &view2);
        assert_eq!(browse.index, 1);

        // List shrinks to 1 task; Enter opens the remaining task rather than doing nothing.
        let world1 = world(vec![t1], vec![], vec![]);
        let view1 = world1.view(2);
        press(&mut browse, KeyCode::Enter, &view1);
        assert_eq!(browse.open_id.as_deref(), Some("t1"));

        // Open task disappears from view; pressing a key closes detail cleanly instead of trapping.
        let world0 = world(vec![], vec![], vec![]);
        let view0 = world0.view(2);
        on_key(
            &mut browse,
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
            &view0,
        );
        assert!(
            browse.open_id.is_none(),
            "missing open task must close instead of trapping keys"
        );
    }

    #[test]
    fn x_clears_extra_filters_only_when_active() {
        let t1 = task("t1", 1, "First", 20);
        let world = world(vec![t1], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        // Inactive: x is unhandled.
        assert!(press(&mut browse, KeyCode::Char('x'), &view).is_none());
        browse.extra.agent = UNASSIGNED.into();
        browse.index = 3;
        assert!(matches!(
            press(&mut browse, KeyCode::Char('x'), &view),
            Some(Effect::Handled)
        ));
        assert!(!browse.extra.is_active());
        assert_eq!(browse.index, 0);
    }

    #[test]
    fn a_held_enter_in_task_details_never_walks_onto_save() {
        let login = task("t1", 1, "Login redirect", 20);
        let world = world(vec![login], vec![], vec![]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 2, &view); // Status
        press(&mut browse, KeyCode::Right, &view); // a change to save
        for repeat in 0..40 {
            let effect = press(&mut browse, KeyCode::Enter, &view);
            assert!(
                !matches!(effect, Some(Effect::Calls(_))),
                "repeat {repeat} saved the task"
            );
        }
        // Enter stopped before Save. Tab onto it on purpose, and one press sends once.
        assert_eq!(details(&browse).focus, DetailsFocus::Blockers);
        tab(&mut browse, 1, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
    }

    #[test]
    fn post_failure_held_enter_latches_for_details_save_and_run_now() {
        let mut t1 = task("t1", 1, "Login", 20);
        t1.assignee_agent_id = Some(AgentId::from("ada"));
        let world = world(vec![t1], vec![], vec![agent("ada", "Ada")]);
        let view = world.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        press(&mut browse, KeyCode::Char('!'), &view);
        tab(&mut browse, 8, &view); // Save
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
        update_finished(&mut browse, false, "Conflict.".into());
        // Held Enter after failure must be ignored.
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        // Another key clears the latch; fresh Enter sends again.
        press(&mut browse, KeyCode::Tab, &view);
        press(&mut browse, KeyCode::BackTab, &view);
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
        update_finished(&mut browse, false, String::new());

        // Run now failure latch.
        press(&mut browse, KeyCode::Char('R'), &view);
        press(&mut browse, KeyCode::Tab, &view); // Focus Confirm
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
        run_now_finished(&mut browse, false, "Not connected.".into());
        // Held Enter after failure must be ignored.
        assert!(matches!(
            press(&mut browse, KeyCode::Enter, &view),
            Some(Effect::Handled)
        ));
        // Move focus away and back, then Enter sends once.
        press(&mut browse, KeyCode::Tab, &view);
        press(&mut browse, KeyCode::Tab, &view);
        assert_eq!(calls_of(press(&mut browse, KeyCode::Enter, &view)).len(), 1);
    }

    #[test]
    fn overrides_carry_two_more_fields_in_the_details_editor_at_level_49() {
        let login = task("t1", 1, "Login redirect", 20);
        let w = world(vec![login], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Model);
        press(&mut browse, KeyCode::Right, &view); // a model pick, so the save is worth testing
        tab(&mut browse, 1, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Effort);
        tab(&mut browse, 1, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
    }

    #[test]
    fn overrides_hide_on_an_older_computer_so_the_editor_keeps_ten_fields() {
        let login = task("t1", 1, "Login redirect", 20);
        let w = world(vec![login], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(2);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
    }

    #[test]
    fn model_override_cycles_follow_opus_haiku_and_sends_on_save() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let w = world(vec![login], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view);
        assert_eq!(details(&browse).focus, DetailsFocus::Model);
        assert_eq!(
            model_choices(&browse, &view),
            ["Follow Ada", "Claude Opus (opus)", "Claude Haiku (haiku)"]
        );
        press(&mut browse, KeyCode::Right, &view); // opus
        assert_eq!(details(&browse).model_override.as_deref(), Some("opus"));
        press(&mut browse, KeyCode::Right, &view); // haiku
        assert_eq!(details(&browse).model_override.as_deref(), Some("haiku"));
        press(&mut browse, KeyCode::Right, &view); // back to Follow
        assert_eq!(details(&browse).model_override, None);
        press(&mut browse, KeyCode::Right, &view); // opus again, so there is something to save
        assert_eq!(details(&browse).model_override.as_deref(), Some("opus"));
        tab(&mut browse, 2, &view); // Effort, Save
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.model_override, Some(Some("opus".into())));
                assert_eq!(params.effort_override, None);
            }
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn effort_override_cycles_levels_and_a_pinned_model_narrows_them() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let w = world(vec![login.clone()], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Model
        press(&mut browse, KeyCode::Right, &view); // opus
        assert_eq!(details(&browse).model_override.as_deref(), Some("opus"));
        tab(&mut browse, 1, &view); // Effort
        assert_eq!(details(&browse).focus, DetailsFocus::Effort);
        assert_eq!(
            effort_choices(&browse, &view),
            ["Follow Ada", "Low", "Medium", "High"]
        );
        press(&mut browse, KeyCode::Right, &view);
        assert_eq!(details(&browse).effort_override.as_deref(), Some("low"));
        press(&mut browse, KeyCode::Right, &view);
        assert_eq!(details(&browse).effort_override.as_deref(), Some("medium"));
        tab(&mut browse, 1, &view); // Save
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.model_override, Some(Some("opus".into())));
                assert_eq!(params.effort_override, Some(Some("medium".into())));
            }
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn switching_model_resets_an_effort_the_new_model_does_not_offer() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let mut catalogs = ModelCatalogs::default();
        let models = vec![
            model_entry("opus", "Claude Opus", &[EffortLevel::Low], true),
            model_entry(
                "haiku",
                "Claude Haiku",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                false,
            ),
        ];
        catalogs.harnesses.insert(
            AdapterKind::ClaudeCode,
            zerohead_core::harness::HarnessModels {
                harness: AdapterKind::ClaudeCode,
                source: zerohead_core::harness::ModelSource::Discovered,
                account_note: None,
                fetched_at: None,
                models,
                problem: None,
            },
        );
        let w = World {
            company: CompanyId::from("c1"),
            unseen: vec![],
            tasks: vec![login],
            runs: vec![],
            agents: vec![agent("ada", "Ada")],
            logs: HashMap::new(),
            catalogs,
        };
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Model
        press(&mut browse, KeyCode::Right, &view); // opus: offers only low
        press(&mut browse, KeyCode::Right, &view); // haiku: offers low, medium, high
        assert_eq!(details(&browse).model_override.as_deref(), Some("haiku"));
        tab(&mut browse, 1, &view); // Effort
        press(&mut browse, KeyCode::Right, &view); // low
        press(&mut browse, KeyCode::Right, &view); // medium
        assert_eq!(details(&browse).effort_override.as_deref(), Some("medium"));
        tab(&mut browse, 1, &view); // Save
        press(&mut browse, KeyCode::BackTab, &view); // Effort
        press(&mut browse, KeyCode::BackTab, &view); // Model
        assert_eq!(details(&browse).focus, DetailsFocus::Model);
        press(&mut browse, KeyCode::Right, &view); // haiku still offered: keep medium
        assert_eq!(details(&browse).effort_override.as_deref(), Some("medium"));
        press(&mut browse, KeyCode::Right, &view); // opus: offers only low, reset
        assert_eq!(details(&browse).model_override.as_deref(), Some("opus"));
        assert_eq!(details(&browse).effort_override, None);
    }

    #[test]
    fn clearing_an_override_sends_an_explicit_null() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        login.model_override = Some("opus".into());
        login.effort_override = Some("high".into());
        let w = world(vec![login], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Model
        assert_eq!(details(&browse).focus, DetailsFocus::Model);
        assert_eq!(details(&browse).model_override.as_deref(), Some("opus"));
        assert_eq!(details(&browse).effort_override.as_deref(), Some("high"));
        // Choices are [None, opus, haiku]: stepping Left from opus returns to None.
        press(&mut browse, KeyCode::Left, &view);
        assert_eq!(details(&browse).model_override, None);
        tab(&mut browse, 1, &view); // Effort
        assert_eq!(details(&browse).focus, DetailsFocus::Effort);
        press(&mut browse, KeyCode::Right, &view); // wraps high -> None
        assert_eq!(details(&browse).effort_override, None);
        tab(&mut browse, 1, &view); // Save
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
        let sent = calls_of(press(&mut browse, KeyCode::Enter, &view));
        assert_eq!(sent.len(), 1);
        match &sent[0] {
            Call::UpdateTask(params) => {
                assert_eq!(params.model_override, Some(None));
                assert_eq!(params.effort_override, Some(None));
            }
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn a_chat_task_never_offers_overrides_even_at_level_49() {
        let mut chat = task("t1", 1, "Chat", 20);
        chat.kind = TaskKind::Chat;
        chat.assignee_agent_id = Some(AgentId::from("ada"));
        let w = world(vec![chat], vec![], vec![agent("ada", "Ada")]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Save: no Model or Effort fields for a chat task
        assert_eq!(details(&browse).focus, DetailsFocus::Save);
    }

    #[test]
    fn an_agent_on_a_program_adapter_has_no_override_choices() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let mut ada = agent("ada", "Ada");
        ada.adapter = AdapterKind::Process;
        let w = world(vec![login], vec![], vec![ada]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Model
        assert_eq!(model_choices(&browse, &view), ["Follow Ada"]);
        press(&mut browse, KeyCode::Right, &view);
        assert_eq!(details(&browse).model_override, None);
    }

    #[test]
    fn a_pi_agent_offers_openrouter_models_too() {
        let mut login = task("t1", 1, "Login redirect", 20);
        login.assignee_agent_id = Some(AgentId::from("ada"));
        let mut ada = agent("ada", "Ada");
        ada.adapter = AdapterKind::Pi;
        let w = world(vec![login], vec![], vec![ada]);
        let view = w.view(TASK_MODEL_OVERRIDE_API_LEVEL);
        let mut browse = Browse::default();
        press(&mut browse, KeyCode::Enter, &view);
        press(&mut browse, KeyCode::Char('d'), &view);
        tab(&mut browse, 8, &view); // Model
        let choices = model_choices(&browse, &view);
        assert_eq!(choices[0], "Follow Ada");
        assert!(choices.iter().any(|label| label.ends_with("(opus)")));
        assert!(
            choices
                .iter()
                .any(|label| label.ends_with("(openai/gpt-5)"))
        );
        assert!(
            choices
                .iter()
                .any(|label| label.ends_with("(anthropic/claude-sonnet-4-5)"))
        );
    }
}
