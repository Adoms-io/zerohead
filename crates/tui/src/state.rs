//! Pure application state, agents' state rules (`web/src/lib/agentsState.ts`), navigation and
//! live event reduction. Kept free of IO and drawing so it can be tested directly.

use std::cell::Cell;
use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::tz::TimeZone;
use zerohead_core::OpenRouterWaiting;
use zerohead_core::connect::{ConnectStatus, InstallEvent, InstallEventFrame, ServerInfo};
use zerohead_core::governance::{
    AgentHold, Approval, ApprovalDecision, ApprovalStatus, ApprovalsDecideParams, Budget,
    BudgetScope, BudgetsAcknowledgeFaultParams, BudgetsListResult, BudgetsSetParams,
    CostSummaryRow, SpendFault, TaskCostRow,
};
use zerohead_core::harness::{HarnessInfo, HarnessState};
use zerohead_core::rpc::{
    CompaniesCreateParams, HarnessWaiting, MemoryChangesResult, MemoryWriteResult,
    TasksCreateParams,
};
use zerohead_core::{
    AdapterKind, Agent, AgentId, AgentStatus, CompaniesImportParams, Company, CompanyId,
    ConnectorId, ErrorCode, Event, EventFrame, ImportResult, MemoryChange, MemoryPage,
    MemoryPageInfo, MemoryProposal, MemorySearchHit, Project, Run, RunEvent, RunId, RunLogEntry,
    RunStatus, Task, TaskComment, TaskId, TemplateSummary,
};

use crate::browse::{self, Call};
use crate::follow;

use crate::actions::{
    AcknowledgeDialog, ApproveDialog, BudgetDialog, Dialog, DialogOutcome, FirstCompanyForm,
    FirstCompanyOutcome, TaskCreateDialog,
};

pub const NEEDS_SHOWN: usize = 3;
const MAX_RUN_LOG_ENTRIES: usize = 2_000;
const SEEN_MARK_API_LEVEL: u32 = 2;

/// Scroll offset for a log. A live run stays at the bottom until the owner scrolls up.
pub(crate) fn log_offset(app: &AppState, line_count: usize, height: u16) -> u16 {
    let max = u16::try_from(line_count.saturating_sub(usize::from(height))).unwrap_or(u16::MAX);
    app.scroll_rows.set(max);
    if app.tail_follow {
        max
    } else {
        app.scroll.min(max)
    }
}

/// Keep events already received, add the ones a load brought, and keep the newest 2,000.
pub(crate) fn merge_run_log(
    existing: &mut Vec<RunLogEntry>,
    incoming: impl IntoIterator<Item = RunLogEntry>,
) {
    existing.extend(incoming);
    existing.sort_by_key(|entry| entry.seq);
    existing.dedup_by_key(|entry| entry.seq);
    if existing.len() > MAX_RUN_LOG_ENTRIES {
        let drop_count = existing.len() - MAX_RUN_LOG_ENTRIES;
        existing.drain(..drop_count);
    }
}
const E7_PER_DOLLAR: i128 = 10_000_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentsState {
    Stopped,
    Needs,
    Working,
    Quiet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppedBy {
    SpendFault,
    CompanyBudget,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum NeedItem {
    SpendFault {
        fault: SpendFault,
    },
    CompanyBudget {
        budget: Option<Budget>,
    },
    ToolNotConnected {
        tool: HarnessInfo,
        agents: Vec<Agent>,
        runs: HashMap<AgentId, u32>,
    },
    /// Active agents run on OpenRouter with the install's key, and none is set (`plan/15`).
    OpenRouterKeyMissing {
        agents: Vec<Agent>,
        runs: HashMap<AgentId, u32>,
    },
    Approval {
        approval: Box<Approval>,
    },
    /// A Composio app whose account Composio says has expired (`plan/11`).
    ComposioExpired {
        connector: zerohead_core::connectors::Connector,
    },
    /// A trigger held at its cap (`plan/11` §6), named by its app.
    TriggerHeld {
        trigger: zerohead_core::triggers::Trigger,
        app_name: String,
    },
    /// A team budget is used up: its people are held (plan/22). One line per budget.
    HeldTeam {
        team: zerohead_core::Team,
        budget: Budget,
    },
    HeldAgent {
        agent: Agent,
    },
    /// A task given to a team with nobody above it to pick an agent (plan/22 milestone 3).
    TeamTask {
        task: Task,
        team: zerohead_core::Team,
    },
    Proposal {
        proposal: MemoryProposal,
    },
    FailedRun {
        run: Run,
    },
}

pub struct AgentsStateInput<'a> {
    pub agents: &'a [Agent],
    pub approvals: &'a [Approval],
    pub proposals: &'a [MemoryProposal],
    pub budgets: &'a BudgetsListResult,
    pub unseen_failed: &'a [Run],
    pub runs: &'a [Run],
    pub harnesses: Option<&'a [HarnessInfo]>,
    pub harness_waiting: Option<&'a [HarnessWaiting]>,
    /// Whether the install has an OpenRouter key; `None` below API level 13.
    pub openrouter_key_set: Option<bool>,
    pub openrouter_waiting: Option<&'a [OpenRouterWaiting]>,
    pub connectors: &'a [zerohead_core::connectors::Connector],
    pub triggers: &'a [zerohead_core::triggers::Trigger],
    /// The tasks and teams, for the team tasks that wait on the owner (empty below level 21).
    pub tasks: &'a [Task],
    pub teams: &'a [zerohead_core::Team],
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentsStateResult {
    pub state: AgentsState,
    pub stopped_by: Option<StoppedBy>,
    pub needs: Vec<NeedItem>,
    pub running: Vec<Run>,
    pub running_agent_ids: Vec<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeSentence {
    pub before: String,
    pub underlined: String,
    pub after: String,
    pub sub: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceRing {
    Working,
    You,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLine {
    pub text: String,
    pub needs_you: bool,
    pub ring: Option<FaceRing>,
}

pub struct AgentLineContext<'a> {
    pub running_run: Option<&'a Run>,
    pub task_title: Option<&'a str>,
    pub pending_approvals: usize,
    pub now_ms: i64,
    pub waiting_for: Option<&'a HarnessInfo>,
    /// Device zone for pause clocks. Tests pass a fixed offset.
    pub zone: &'a TimeZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Home,
    Tasks,
    Team,
    Memory,
    Runs,
    Projects,
    Spending,
    Connectors,
    Activity,
    Approvals,
    Settings,
    Inbox,
    Assistants,
    StandaloneChat,
    Skills,
}

impl Screen {
    pub const MORE: [Screen; 11] = [
        Screen::Runs,
        Screen::Projects,
        Screen::Spending,
        Screen::Connectors,
        Screen::Activity,
        Screen::Approvals,
        Screen::Settings,
        Screen::Inbox,
        Screen::Assistants,
        Screen::StandaloneChat,
        Screen::Skills,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Screen::Home => "Home",
            Screen::Tasks => "Tasks",
            Screen::Team => "Team",
            Screen::Memory => "Memory",
            Screen::Runs => "Runs",
            Screen::Projects => "Projects",
            Screen::Spending => "Spending",
            Screen::Connectors => "Connectors",
            Screen::Activity => "Activity",
            Screen::Approvals => "Approvals",
            Screen::Settings => "Settings",
            Screen::Inbox => "Inbox",
            Screen::Assistants => "Assistants",
            Screen::StandaloneChat => "Chat",
            Screen::Skills => "Skills",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Screen::Home => "1",
            Screen::Tasks => "2",
            Screen::Team => "3",
            Screen::Memory => "4",
            Screen::Runs => "5",
            Screen::Projects => "6",
            Screen::Spending => "7",
            Screen::Connectors => "8",
            Screen::Activity => "9",
            Screen::Approvals => "0",
            Screen::Settings => ",",
            Screen::Inbox => "I",
            Screen::Assistants => "A",
            Screen::StandaloneChat => "H",
            Screen::Skills => "S",
        }
    }

    pub fn is_more(self) -> bool {
        Self::MORE.contains(&self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected(String),
}

#[derive(Debug, Clone)]
pub struct CompanyData {
    pub loaded: bool,
    pub partial_error: bool,
    pub agents: Vec<Agent>,
    /// Archived agents, oldest archive first (`plan/12`). Empty below API level 9 or when that
    /// call failed. Never in a picker, the sidebar or Home.
    pub archived_agents: Vec<Agent>,
    /// Deleted agents, named "Bo, deleted", only so past records keep their names. Empty below
    /// API level 9.
    pub deleted_agents: Vec<Agent>,
    /// One `teams.list` at `TEAMS_API_LEVEL` (plan/22), kept by `team.updated` and
    /// `team.deleted`. Empty below it or when that call failed.
    pub teams: Vec<zerohead_core::Team>,
    pub approvals: Vec<Approval>,
    pub proposals: Vec<MemoryProposal>,
    pub budgets: BudgetsListResult,
    pub runs: Vec<Run>,
    pub unseen_failed: Vec<Run>,
    pub tasks: Vec<Task>,
    pub projects: Vec<Project>,
    pub memory_pages: Vec<MemoryPageInfo>,
    pub costs: Option<Vec<CostSummaryRow>>,
    /// One `costs.by_task` for the company. `None` below API level 3, or when that call failed.
    pub task_costs: Option<Vec<TaskCostRow>>,
    pub harness_waiting: Vec<HarnessWaiting>,
    /// `openrouter.status` at API level 13 (`None` below it), kept current by `openrouter.changed`.
    pub openrouter_key_set: Option<bool>,
    /// `openrouter.waiting`, asked only while the key is not set and an agent here needs it.
    pub openrouter_waiting: Vec<OpenRouterWaiting>,
    pub run_logs: HashMap<RunId, Vec<RunLogEntry>>,
    /// `connectors.list` (no credential is ever in it): names for sentences and Home's expired
    /// Composio accounts. A failed call leaves this empty and is not an error.
    pub connectors: Vec<zerohead_core::connectors::Connector>,
    /// One `triggers.list` at API level 12, for Home's held triggers. A failure leaves it empty.
    pub triggers: Vec<zerohead_core::triggers::Trigger>,
    /// The company's "Agents can change their own instructions" (`companies.settings`, API level
    /// 18). `None` below that level or when the call failed.
    pub own_instructions_company: Option<bool>,
    /// The company's "Every agent can use every connector" (`companies.settings`, API level 26).
    /// `None` below that level or when the call failed.
    pub use_all_connectors_company: Option<bool>,
    /// The company's "Granular connector control" (`companies.settings`, API level 41).
    /// `None` below that level or when the call failed.
    pub granular_connector_access_company: Option<bool>,
    /// The company's "Ask me before outside tool calls" (`companies.settings`, API level 27).
    /// `None` below that level or when the call failed.
    pub outside_calls_need_approval_company: Option<bool>,
    /// The company's "Managing agents have full sub-agent control" (`companies.settings`, API
    /// level 51, `plan/49`). `None` below that level or when the call failed.
    pub full_subagent_control_company: Option<bool>,
    /// The company's default fallback chain (`companies.settings`, API level 33).
    pub default_fallback_chain: Vec<zerohead_core::FallbackTarget>,
    /// False until `projects.list` succeeds. An empty list with this true is "No project".
    pub projects_known: bool,
    /// One unfiltered `approvals.list`. Kept apart from Home's pending-only list.
    pub decided: Option<Vec<Approval>>,
    /// True once `approvals.list` succeeded for this company snapshot. Local decisions recorded
    /// before visiting Approvals do not set this, so opening Approvals still loads history.
    pub decided_loaded: bool,
    /// The decided load failed and `decided` is still empty. Not the same as an empty list.
    pub decided_failed: bool,
}

impl CompanyData {
    /// Every agent a past record may name: the team, the archive and deleted agents. For names
    /// only; pickers, the sidebar and Home use `agents`.
    pub fn known(&self) -> impl Iterator<Item = &Agent> {
        self.agents
            .iter()
            .chain(&self.archived_agents)
            .chain(&self.deleted_agents)
    }

    pub fn known_agents(&self) -> Vec<Agent> {
        self.known().cloned().collect()
    }
}

/// A deleted agent as past records name it.
pub fn as_deleted(mut agent: Agent) -> Agent {
    agent.name = format!("{}, deleted", agent.name);
    agent
}

impl Default for CompanyData {
    fn default() -> Self {
        Self {
            loaded: false,
            partial_error: false,
            agents: Vec::new(),
            archived_agents: Vec::new(),
            deleted_agents: Vec::new(),
            teams: Vec::new(),
            approvals: Vec::new(),
            proposals: Vec::new(),
            budgets: BudgetsListResult {
                budgets: Vec::new(),
                fault: None,
            },
            runs: Vec::new(),
            unseen_failed: Vec::new(),
            tasks: Vec::new(),
            projects: Vec::new(),
            memory_pages: Vec::new(),
            costs: None,
            task_costs: None,
            harness_waiting: Vec::new(),
            openrouter_key_set: None,
            openrouter_waiting: Vec::new(),
            run_logs: HashMap::new(),
            connectors: Vec::new(),
            triggers: Vec::new(),
            own_instructions_company: None,
            use_all_connectors_company: None,
            granular_connector_access_company: None,
            outside_calls_need_approval_company: None,
            full_subagent_control_company: None,
            default_fallback_chain: Vec::new(),
            projects_known: false,
            decided: None,
            decided_loaded: false,
            decided_failed: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppState {
    pub computer_label: String,
    pub device_name: Option<String>,
    pub server_info: Option<ServerInfo>,
    pub connection: ConnectionStatus,
    pub companies: Vec<Company>,
    pub active_company_id: Option<CompanyId>,
    pub company_data: CompanyData,
    pub harnesses: Option<Vec<HarnessInfo>>,
    pub model_catalogs: crate::models::ModelCatalogs,
    pub screen: Screen,
    pub first_company: FirstCompanyForm,
    pub templates: Vec<TemplateSummary>,
    pub new_company_open: bool,
    pub new_company: FirstCompanyForm,
    pub dialog: Option<Dialog>,
    pub selected_need: usize,
    pub status_notice: Option<String>,
    pub more_open: bool,
    pub more_index: usize,
    pub company_picker_open: bool,
    pub company_picker_index: usize,
    pub help_open: bool,
    pub show_all_needs: bool,
    pub scroll: u16,
    /// Follow the bottom of a live run log until the owner scrolls up.
    pub tail_follow: bool,
    /// The last painted maximum scroll, so an upward key starts from what is on screen.
    pub scroll_rows: Cell<u16>,
    pub running_line_tick: u64,
    pub reduce_motion: bool,
    /// Local zone for "Finished today" and pause clocks. UTC until `run` reads the system zone.
    pub local_zone: TimeZone,
    /// Last `connect.changed` payload. Settings is still a placeholder, so this is not drawn.
    pub connect_status: Option<ConnectStatus>,
    /// Server API level from login. 0 until `run` stores it, so tests do not mark runs seen.
    pub api_level: u32,
    pub browse: browse::Browse,
    pub worktrees: crate::worktrees::WorktreeState,
    pub attachments_overlay: crate::attachments::AttachmentOverlay,
    pub follow: follow::Follow,
    pub team: crate::team::Team,
    pub memory: crate::memory::Memory,
    pub spending: crate::spending::Spending,
    pub connectors: crate::connectors::Connectors,
    pub activity: crate::activity::ActivityState,
    pub inbox: crate::inbox::InboxState,
    pub assistants: crate::assistants::AssistantsState,
    pub standalone_chat: crate::standalone_chat::StandaloneChatState,
    pub skills: crate::skills::SkillsState,
    pub slash: crate::slash::SlashState,
    pub settings: crate::settings::Settings,
    pub computers: crate::computers::Computers,
    /// This terminal's own device on the computer on show (to mark it in the devices list).
    pub device_id: Option<zerohead_core::DeviceId>,
    /// This computer's device ID at the Connect service on a remembered computer.
    pub own_connect_device_id: Option<String>,
    pub home_notes_popup: Option<crate::updates::NotesPopup>,
    pub whats_new_dismissed_remote: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyAction {
    None,
    Quit,
    Refresh,
    SwitchCompany(CompanyId),
    CreateCompany(CompaniesCreateParams),
    ImportCompany(CompaniesImportParams),
    DecideApproval(ApprovalsDecideParams),
    AcknowledgeFault(BudgetsAcknowledgeFaultParams),
    SetBudget(BudgetsSetParams),
    CreateTask(TasksCreateParams),
    Calls(Vec<Call>),
    /// `r` on Memory: reload the company snapshot and also read what is open.
    ReloadWith(Vec<Call>),
    /// Show another computer (`None`: this one), or open the same one again.
    SwitchComputer(Option<zerohead_core::RemoteId>),
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ActionResult {
    CreateCompany(Result<Company, String>),
    ImportCompany(Result<ImportResult, String>),
    DecideApproval(Box<Result<Approval, (Option<ErrorCode>, String)>>),
    AcknowledgeFault(Result<(), (Option<ErrorCode>, String)>),
    SetBudget(Result<Budget, String>),
    CreateTask(Result<Task, String>),
    Comment {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<TaskComment, String>,
        reopened: Option<Result<Task, String>>,
    },
    WorktreeDiff {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<Option<zerohead_core::WorktreeDiff>, String>,
    },
    WorktreeMerge {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<zerohead_core::WorktreeMergeResult, String>,
    },
    WorktreeDiscard {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<zerohead_core::TasksWorktreeDiscardResult, String>,
    },
    UpdateTask {
        company_id: CompanyId,
        result: Result<Task, String>,
    },
    RunNow {
        company_id: CompanyId,
        result: Result<(), String>,
    },
    MarkSeen {
        company_id: CompanyId,
        run_id: RunId,
        result: Result<Run, (Option<ErrorCode>, String)>,
    },
    Comments {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<Vec<TaskComment>, ()>,
    },
    Attachments {
        company_id: CompanyId,
        task_id: TaskId,
        result: Result<Vec<zerohead_core::Attachment>, ()>,
    },
    CancelRun {
        company_id: CompanyId,
        result: Result<(), String>,
    },
    Approvals {
        company_id: CompanyId,
        result: Result<Vec<Approval>, ()>,
    },
    CreateAgent {
        company_id: CompanyId,
        result: Result<Agent, String>,
    },
    UpdateAgent {
        company_id: CompanyId,
        result: Result<Agent, String>,
    },
    AgentLifecycle {
        company_id: CompanyId,
        agent_id: AgentId,
        action: crate::team::Lifecycle,
        result: Result<Option<Agent>, String>,
    },
    CreateProject {
        company_id: CompanyId,
        result: Result<Project, String>,
    },
    UpdateProject {
        company_id: CompanyId,
        result: Result<Project, String>,
    },
    ListDirs {
        request_id: u64,
        result: Result<zerohead_core::FsListDirsResult, String>,
    },
    CreateDir {
        request_id: u64,
        result: Result<zerohead_core::FsCreateDirResult, String>,
    },
    MemoryPageRead {
        company_id: CompanyId,
        path: String,
        result: Result<MemoryPage, (Option<ErrorCode>, String)>,
    },
    MemoryPageWritten {
        company_id: CompanyId,
        path: String,
        creating: bool,
        result: Result<MemoryWriteResult, (Option<ErrorCode>, String)>,
    },
    MemoryPageDeleted {
        company_id: CompanyId,
        path: String,
        result: Result<MemoryChange, (Option<ErrorCode>, String)>,
    },
    MemorySearchResults {
        company_id: CompanyId,
        query: String,
        result: Result<Vec<MemorySearchHit>, String>,
    },
    MemoryChangesLoaded {
        company_id: CompanyId,
        append: bool,
        path: Option<String>,
        result: Result<MemoryChangesResult, String>,
    },
    SkillsLoaded {
        company_id: CompanyId,
        result: Result<Vec<zerohead_core::SkillSummary>, String>,
    },
    MemoryDiffLoaded {
        company_id: CompanyId,
        change_id: String,
        result: Result<String, String>,
    },
    MemoryChangeUndone {
        company_id: CompanyId,
        change_id: String,
        result: Result<MemoryChange, (Option<ErrorCode>, String)>,
    },
    MemoryProposalApproved {
        company_id: CompanyId,
        proposal_id: String,
        result: Result<MemoryChange, (Option<ErrorCode>, String)>,
    },
    MemoryProposalRejected {
        company_id: CompanyId,
        proposal_id: String,
        result: Result<(), String>,
    },
    Spending {
        company_id: CompanyId,
        result: crate::spending::SpendResult,
    },
    Connectors {
        company_id: CompanyId,
        result: crate::connectors::ConnResult,
    },
    Activity {
        company_id: CompanyId,
        result: crate::activity::ActivityResult,
    },
    Inbox {
        company_id: CompanyId,
        result: crate::inbox::InboxResult,
    },
    Assistants {
        company_id: CompanyId,
        result: crate::assistants::AssistantsResult,
    },
    StandaloneChat(Box<crate::standalone_chat::StandaloneChatResult>),
    Skills(Box<crate::skills::SkillsResult>),
    Slash(Box<crate::slash::SlashResult>),
    Settings(Box<crate::settings::SettingsResult>),
    Computers(Box<crate::settings::ComputersResult>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionPostEffect {
    None,
    SubscribeAndLoad(CompanyId),
    RefreshCompanySummary,
    Calls(Vec<Call>),
    RefreshAndCalls(Vec<Call>),
    SwitchComputer(Option<zerohead_core::RemoteId>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventSideEffect {
    None,
    RefreshCompanySummary,
    LoadRunLog,
    LoadTaskAttachments {
        company_id: CompanyId,
        task_id: TaskId,
    },
    RefreshHarnessModels(zerohead_core::AdapterKind),
    RefreshOpenRouterModels,
    Calls(Vec<Call>),
    RefreshCompanyAndCalls(Vec<Call>),
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            computer_label: "This computer".into(),
            device_name: None,
            server_info: None,
            connection: ConnectionStatus::Connecting,
            companies: Vec::new(),
            active_company_id: None,
            company_data: CompanyData::default(),
            harnesses: None,
            model_catalogs: crate::models::ModelCatalogs::default(),
            screen: Screen::Home,
            first_company: FirstCompanyForm::default(),
            templates: Vec::new(),
            new_company_open: false,
            new_company: FirstCompanyForm::default(),
            dialog: None,
            selected_need: 0,
            status_notice: None,
            more_open: false,
            more_index: 0,
            company_picker_open: false,
            company_picker_index: 0,
            help_open: false,
            show_all_needs: false,
            scroll: 0,
            tail_follow: false,
            scroll_rows: Cell::new(0),
            running_line_tick: 0,
            reduce_motion: false,
            local_zone: TimeZone::UTC,
            connect_status: None,
            api_level: 0,
            browse: browse::Browse::default(),
            worktrees: crate::worktrees::WorktreeState::default(),
            attachments_overlay: crate::attachments::AttachmentOverlay::default(),
            follow: follow::Follow::default(),
            team: crate::team::Team::default(),
            memory: crate::memory::Memory::default(),
            spending: crate::spending::Spending::default(),
            connectors: crate::connectors::Connectors::default(),
            activity: crate::activity::ActivityState::default(),
            inbox: crate::inbox::InboxState::default(),
            assistants: crate::assistants::AssistantsState::default(),
            standalone_chat: crate::standalone_chat::StandaloneChatState::default(),
            skills: crate::skills::SkillsState::default(),
            slash: crate::slash::SlashState::default(),
            settings: crate::settings::Settings::default(),
            computers: crate::computers::Computers::default(),
            device_id: None,
            own_connect_device_id: None,
            home_notes_popup: None,
            whats_new_dismissed_remote: None,
        }
    }
}

/// What `r` should do for the current connection. Reconnecting ignores another `r`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshIntent {
    Reload,
    Reconnect,
    Wait,
}

pub fn refresh_intent(status: &ConnectionStatus) -> RefreshIntent {
    match status {
        ConnectionStatus::Connected => RefreshIntent::Reload,
        ConnectionStatus::Disconnected(_) => RefreshIntent::Reconnect,
        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting => RefreshIntent::Wait,
    }
}

// ---- Holds & harnesses -----------------------------------------------------

pub fn is_harness_adapter(adapter: AdapterKind) -> bool {
    matches!(
        adapter,
        AdapterKind::ClaudeCode
            | AdapterKind::Codex
            | AdapterKind::Cursor
            | AdapterKind::Opencode
            | AdapterKind::Pi
            | AdapterKind::Antigravity
    )
}

pub fn held_by_company_budget(agent: &Agent) -> bool {
    agent.holds.iter().any(|h| {
        matches!(
            h,
            AgentHold::BudgetReached {
                scope: BudgetScope::Company,
                ..
            }
        )
    })
}

pub fn held_by_own_budget(agent: &Agent) -> bool {
    agent.holds.iter().any(|h| {
        matches!(
            h,
            AgentHold::BudgetReached {
                scope: BudgetScope::Agent,
                ..
            }
        )
    })
}

pub fn held_by_team_budget(agent: &Agent) -> bool {
    agent.holds.iter().any(|h| {
        matches!(
            h,
            AgentHold::BudgetReached {
                scope: BudgetScope::Team,
                ..
            }
        )
    })
}

pub fn held_by_spend_fault(agent: &Agent) -> bool {
    agent
        .holds
        .iter()
        .any(|h| matches!(h, AgentHold::SpendFault))
}

pub fn waiting_for_harness<'a>(
    agent: &Agent,
    harnesses: Option<&'a [HarnessInfo]>,
) -> Option<&'a HarnessInfo> {
    if !is_harness_adapter(agent.adapter) {
        return None;
    }
    let harnesses = harnesses?;
    harnesses
        .iter()
        .find(|h| h.harness == agent.adapter && h.state != HarnessState::Connected)
}

pub fn unconnected_tools<'a>(
    agents: &[Agent],
    harnesses: Option<&'a [HarnessInfo]>,
) -> Vec<(&'a HarnessInfo, Vec<Agent>)> {
    let Some(harnesses) = harnesses else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for harness in harnesses {
        if harness.state == HarnessState::Connected {
            continue;
        }
        let waiting: Vec<Agent> = agents
            .iter()
            .filter(|agent| agent.status == AgentStatus::Active && agent.adapter == harness.harness)
            .cloned()
            .collect();
        if !waiting.is_empty() {
            out.push((harness, waiting));
        }
    }
    out
}

// ---- Agents' state (matches web/src/lib/agentsState.ts) --------------------

pub fn compute_agents_state(input: &AgentsStateInput<'_>) -> AgentsStateResult {
    let agents = input.agents;
    let fault = input.budgets.fault.as_ref();
    let every_agent = |pred: fn(&Agent) -> bool| !agents.is_empty() && agents.iter().all(pred);

    let stopped_by = if fault.is_some() || every_agent(held_by_spend_fault) {
        Some(StoppedBy::SpendFault)
    } else if every_agent(held_by_company_budget) {
        Some(StoppedBy::CompanyBudget)
    } else {
        None
    };

    let mut needs = Vec::new();
    match stopped_by {
        Some(StoppedBy::SpendFault) => {
            needs.push(NeedItem::SpendFault {
                fault: fault.cloned().unwrap_or(SpendFault {
                    raised_at: 0,
                    run_id: None,
                    detail: String::new(),
                }),
            });
        }
        Some(StoppedBy::CompanyBudget) => {
            let budget = input
                .budgets
                .budgets
                .iter()
                .find(|b| b.scope == BudgetScope::Company)
                .cloned();
            needs.push(NeedItem::CompanyBudget { budget });
        }
        None => {}
    }

    for (harness, waiting_agents) in unconnected_tools(agents, input.harnesses) {
        let mut runs_map = HashMap::new();
        if let Some(rows) = input.harness_waiting {
            for row in rows {
                runs_map.insert(row.agent_id.clone(), row.runs);
            }
        }
        needs.push(NeedItem::ToolNotConnected {
            tool: harness.clone(),
            agents: waiting_agents,
            runs: runs_map,
        });
    }

    if input.openrouter_key_set == Some(false) {
        let waiting: Vec<Agent> = agents
            .iter()
            .filter(|a| {
                a.status == AgentStatus::Active
                    && crate::openrouter::needs_install_key(a.adapter, &a.adapter_config)
            })
            .cloned()
            .collect();
        if !waiting.is_empty() {
            let runs = input
                .openrouter_waiting
                .unwrap_or_default()
                .iter()
                .map(|row| (row.agent_id.clone(), row.runs))
                .collect();
            needs.push(NeedItem::OpenRouterKeyMissing {
                agents: waiting,
                runs,
            });
        }
    }

    let mut pending_approvals: Vec<&Approval> = input
        .approvals
        .iter()
        .filter(|a| a.status == ApprovalStatus::Pending)
        .collect();
    pending_approvals.sort_by_key(|a| a.created_at);
    for approval in pending_approvals {
        needs.push(NeedItem::Approval {
            approval: Box::new(approval.clone()),
        });
    }

    let mut expired: Vec<&zerohead_core::connectors::Connector> = input
        .connectors
        .iter()
        .filter(|c| {
            c.kind == zerohead_core::connectors::ConnectorKind::Composio
                && c.enabled
                && c.composio.as_ref().is_some_and(|k| {
                    k.account_status == zerohead_core::composio::ComposioAccountStatus::Expired
                })
        })
        .collect();
    expired.sort_by(|a, b| a.name.cmp(&b.name));
    for connector in expired {
        needs.push(NeedItem::ComposioExpired {
            connector: connector.clone(),
        });
    }
    for trigger in input.triggers {
        if crate::triggers::shows_hold(trigger) {
            let app_name = input
                .connectors
                .iter()
                .find(|c| c.id == trigger.connector_id)
                .map_or_else(|| trigger.toolkit.clone(), |c| c.name.clone());
            needs.push(NeedItem::TriggerHeld {
                trigger: trigger.clone(),
                app_name,
            });
        }
    }

    for (task, team) in crate::teams::team_tasks_waiting(input.tasks, input.agents, input.teams) {
        needs.push(NeedItem::TeamTask {
            task: task.clone(),
            team: team.clone(),
        });
    }

    for budget in &input.budgets.budgets {
        if budget.scope != BudgetScope::Team {
            continue;
        }
        let holds = agents.iter().any(|agent| {
            agent.holds.iter().any(|h| {
                matches!(h, AgentHold::BudgetReached { budget_id, .. } if budget_id == &budget.id)
            })
        });
        let team = input
            .teams
            .iter()
            .find(|t| Some(&t.id) == budget.team_id.as_ref());
        if holds && let Some(team) = team {
            needs.push(NeedItem::HeldTeam {
                team: team.clone(),
                budget: budget.clone(),
            });
        }
    }

    for agent in agents {
        if held_by_own_budget(agent) {
            needs.push(NeedItem::HeldAgent {
                agent: agent.clone(),
            });
        }
    }

    let mut proposals: Vec<&MemoryProposal> = input.proposals.iter().collect();
    proposals.sort_by_key(|p| p.created_at);
    for proposal in proposals {
        needs.push(NeedItem::Proposal {
            proposal: proposal.clone(),
        });
    }

    for run in input.unseen_failed {
        if run.status == RunStatus::Failed && run.seen_at.is_none() {
            needs.push(NeedItem::FailedRun { run: run.clone() });
        }
    }

    let running: Vec<Run> = input
        .runs
        .iter()
        .filter(|run| run.status == RunStatus::Running)
        .cloned()
        .collect();
    let mut running_agent_ids = Vec::new();
    for run in &running {
        if !running_agent_ids.contains(&run.agent_id) {
            running_agent_ids.push(run.agent_id.clone());
        }
    }

    let state = if stopped_by.is_some() {
        AgentsState::Stopped
    } else if !needs.is_empty() {
        AgentsState::Needs
    } else if !running.is_empty() {
        AgentsState::Working
    } else {
        AgentsState::Quiet
    };

    AgentsStateResult {
        state,
        stopped_by,
        needs,
        running,
        running_agent_ids,
    }
}

// ---- Words & formatting ----------------------------------------------------

const NUMBER_WORDS: [&str; 13] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve",
];

pub fn count_word(n: usize) -> String {
    NUMBER_WORDS
        .get(n)
        .map(|s| (*s).to_owned())
        .unwrap_or_else(|| n.to_string())
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn names_of(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [a, b] => format!("{a} and {b}"),
        many => format!("{} agents", capitalize(&count_word(many.len()))),
    }
}

pub fn name_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        many => {
            let head = &many[..many.len() - 1];
            let last = &many[many.len() - 1];
            format!("{} and {last}", head.join(", "))
        }
    }
}

/// Home's line under "OpenRouter key is not set" (the app's `waitingWords(..., "add a key")`).
pub fn openrouter_waiting_words(agents: &[Agent], runs: &HashMap<AgentId, u32>) -> String {
    waiting_words_until("OpenRouter", agents, runs, "add a key")
}

pub fn waiting_words(label: &str, agents: &[Agent], runs: &HashMap<AgentId, u32>) -> String {
    waiting_words_until(label, agents, runs, "connect it")
}

fn waiting_words_until(
    label: &str,
    agents: &[Agent],
    runs: &HashMap<AgentId, u32>,
    when: &str,
) -> String {
    let counted: Vec<&Agent> = agents
        .iter()
        .filter(|agent| runs.get(&agent.id).copied().unwrap_or(0) > 0)
        .collect();
    if counted.is_empty() {
        let names: Vec<String> = agents.iter().map(|a| a.name.clone()).collect();
        let verb = if agents.len() == 1 { "waits" } else { "wait" };
        return format!(
            "{} {verb} for it and will not start a run.",
            name_list(&names)
        );
    }
    let parts: Vec<String> = counted
        .iter()
        .map(|agent| {
            let n = runs.get(&agent.id).copied().unwrap_or(0);
            let unit = if n == 1 { "run" } else { "runs" };
            format!("{} has {n} {unit}", agent.name)
        })
        .collect();
    let subject = if parts.len() == 1 {
        parts[0].clone()
    } else {
        name_list(&parts)
    };
    format!(
        "{subject} waiting for {label}. They start when you {when}; runs older than 7 days are dropped then."
    )
}

pub fn home_sentence(
    result: &AgentsStateResult,
    agent_name: impl Fn(&AgentId) -> String,
    now_ms: i64,
) -> HomeSentence {
    let working: Vec<String> = result.running_agent_ids.iter().map(agent_name).collect();
    match result.state {
        AgentsState::Stopped => {
            let sub = match result.needs.first() {
                Some(NeedItem::CompanyBudget {
                    budget: Some(budget),
                }) => format!(
                    "{}'s {} budget is spent, so no agent will start a run.",
                    month_name_utc(now_ms),
                    format_money_e7(budget.limit_e7)
                ),
                Some(NeedItem::CompanyBudget { budget: None }) => {
                    "The company's budget is spent, so no agent will start a run.".into()
                }
                _ => "Spend could not be recorded, so no agent will start a run until you acknowledge it.".into(),
            };
            HomeSentence {
                before: "Everything is ".into(),
                underlined: "stopped".into(),
                after: ".".into(),
                sub,
            }
        }
        AgentsState::Needs => {
            let n = result.needs.len();
            let sub = if working.is_empty() {
                "No agent is working right now.".into()
            } else {
                let verb = if working.len() == 1 { "keeps" } else { "keep" };
                format!("{} {verb} working in the meantime.", names_of(&working))
            };
            HomeSentence {
                before: String::new(),
                underlined: format!(
                    "{} {}",
                    capitalize(&count_word(n)),
                    if n == 1 { "thing" } else { "things" }
                ),
                after: if n == 1 {
                    " needs you.".into()
                } else {
                    " need you.".into()
                },
                sub,
            }
        }
        AgentsState::Working => {
            let n = working.len();
            let before = if n == 1 {
                "One agent is at work.".into()
            } else {
                format!("{} agents are at work.", capitalize(&count_word(n)))
            };
            HomeSentence {
                before,
                underlined: String::new(),
                after: String::new(),
                sub: "Nothing needs you right now.".into(),
            }
        }
        AgentsState::Quiet => HomeSentence {
            before: "All quiet.".into(),
            underlined: String::new(),
            after: String::new(),
            sub: "Nobody is working and nothing needs you.".into(),
        },
    }
}

pub fn agent_line(agent: &Agent, ctx: &AgentLineContext<'_>) -> AgentLine {
    let you = |text: String| AgentLine {
        text,
        needs_you: true,
        ring: Some(FaceRing::You),
    };
    let plain = |text: String| AgentLine {
        text,
        needs_you: false,
        ring: None,
    };

    if let Some(tool) = ctx.waiting_for {
        return you(format!("{} is not connected", tool.label));
    }
    if held_by_spend_fault(agent) {
        return you("Held until you acknowledge".into());
    }
    if held_by_company_budget(agent) {
        return you("Held, company budget used up".into());
    }
    if held_by_team_budget(agent) {
        return you("Held, team budget used up".into());
    }
    if held_by_own_budget(agent) {
        return you("Held, budget used up".into());
    }
    if ctx.pending_approvals > 0 {
        return you("Waiting on you".into());
    }
    if ctx.running_run.is_some() {
        return AgentLine {
            text: ctx.task_title.unwrap_or("Working").to_owned(),
            needs_you: false,
            ring: Some(FaceRing::Working),
        };
    }

    if let Some(until) = agent.holds.iter().find_map(|h| match h {
        AgentHold::FallbackExhausted {
            earliest_retry_at, ..
        } if *earliest_retry_at > ctx.now_ms => Some(*earliest_retry_at),
        _ => None,
    }) {
        return plain(format!(
            "Paused until {}, all models unavailable",
            clock_time(until, ctx.now_ms, ctx.zone)
        ));
    }

    let usage_until = agent
        .holds
        .iter()
        .find_map(|h| match h {
            AgentHold::UsageExhausted { resets_at, .. } if *resets_at > ctx.now_ms => {
                Some(*resets_at)
            }
            _ => None,
        })
        .or_else(|| agent.usage_limited_until.filter(|at| *at > ctx.now_ms));
    if let Some(until) = usage_until {
        return plain(format!(
            "Paused until {}, usage window full",
            clock_time(until, ctx.now_ms, ctx.zone)
        ));
    }

    if agent
        .holds
        .iter()
        .any(|h| matches!(h, AgentHold::BudgetReserved { .. }))
    {
        return plain("Waiting for room in the budget".into());
    }

    if let Some(until) = agent.limited_until.filter(|at| *at > ctx.now_ms) {
        return plain(format!(
            "Paused until {}, hourly run limit",
            clock_time(until, ctx.now_ms, ctx.zone)
        ));
    }

    let role = if agent.title.trim().is_empty() {
        "Agent"
    } else {
        agent.title.trim()
    };
    let state_word = if agent.status == AgentStatus::Paused {
        "paused"
    } else {
        "idle"
    };
    plain(format!("{role}, {state_word}"))
}

/// Sidebar count for one agent. The loader asks for pending, and decided approvals are
/// dropped from the list; filter on status anyway so a decided row cannot be counted.
pub fn pending_by_agent(approvals: &[Approval], agent_id: &str) -> usize {
    approvals
        .iter()
        .filter(|approval| {
            approval.agent_id.as_str() == agent_id && approval.status == ApprovalStatus::Pending
        })
        .count()
}

pub fn visible_needs(needs: &[NeedItem], show_all: bool) -> &[NeedItem] {
    if show_all || needs.len() <= NEEDS_SHOWN {
        needs
    } else {
        &needs[..NEEDS_SHOWN]
    }
}

pub fn finished_today(runs: &[Run], now_ms: i64, max: usize, zone: &TimeZone) -> Vec<Run> {
    let day_start = local_day_start_ms(now_ms, zone);
    let mut done: Vec<Run> = runs
        .iter()
        .filter(|run| {
            run.finished_at.is_some_and(|at| at >= day_start)
                && run.status != RunStatus::Running
                && run.status != RunStatus::Queued
        })
        .cloned()
        .collect();
    done.sort_by_key(|a| std::cmp::Reverse(a.finished_at.unwrap_or(0)));
    done.truncate(max);
    done
}

/// `$0.0000001` units as dollars with two decimals, rounded up to the next cent, so a cost is
/// never shown as less than it was (`web/src/lib/money.ts`).
pub fn format_money_e7(e7: i64) -> String {
    let negative = e7 < 0;
    let abs = (e7 as i128).abs();
    let cent = E7_PER_DOLLAR / 100;
    let cents = (abs + cent - 1) / cent;
    let sign = if negative { "-" } else { "" };
    format!(
        "{sign}${}.{:02}",
        group_thousands(&(cents / 100).to_string()),
        cents % 100
    )
}

fn group_thousands(digits: &str) -> String {
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub fn short_duration(from_ms: i64, to_ms: i64) -> String {
    let min = ((to_ms - from_ms).max(0)) / 60_000;
    if min < 1 {
        return "Just started".into();
    }
    if min < 60 {
        return format!("{min} min");
    }
    let h = min / 60;
    let rest = min % 60;
    if rest > 0 {
        format!("{h} h {rest} min")
    } else {
        format!("{h} h")
    }
}

pub fn short_ago(ms: i64, now_ms: i64) -> String {
    let min = ((now_ms - ms).max(0)) / 60_000;
    if min < 1 {
        return "Just now".into();
    }
    if min < 60 {
        return format!("{min} min ago");
    }
    let h = min / 60;
    if h == 1 {
        "1 hour ago".into()
    } else {
        format!("{h} hours ago")
    }
}

pub fn ago_words(ms: i64, now_ms: i64) -> String {
    let min = ((now_ms - ms).max(0)) / 60_000;
    let plural = |n: i64, unit: &str| {
        if n == 1 {
            format!("{n} {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    if min < 1 {
        "just now".into()
    } else if min < 60 {
        plural(min, "minute")
    } else {
        let h = min / 60;
        if h < 24 {
            plural(h, "hour")
        } else {
            plural(h / 24, "day")
        }
    }
}

pub fn proposal_title(proposal: &MemoryProposal) -> String {
    if let Some(heading) = proposal
        .content
        .lines()
        .find_map(|line| line.strip_prefix("# ").map(str::trim))
        .filter(|h| !h.is_empty())
    {
        return heading.to_owned();
    }
    let file = proposal.path.rsplit('/').next().unwrap_or(&proposal.path);
    strip_md_suffix(file)
        .filter(|name| !name.is_empty())
        .unwrap_or(&proposal.path)
        .to_owned()
}

fn strip_md_suffix(file: &str) -> Option<&str> {
    let (stem, ext) = file.rsplit_once('.')?;
    if ext.eq_ignore_ascii_case("md") {
        Some(stem)
    } else {
        None
    }
}

pub fn as_sentence(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.ends_with(['.', '!', '?', '…']) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.")
    }
}

// ---- UTC date helpers (Howard Hinnant's algorithm, matches engine/src/memory.rs) ----

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

pub fn month_name_utc(ms: i64) -> &'static str {
    let days = ms.div_euclid(DAY_MS);
    let (_, month, _) = civil_from_days(days);
    MONTHS[(month as usize).saturating_sub(1).min(11)]
}

pub fn next_month_reset_utc(now_ms: i64) -> String {
    let days = now_ms.div_euclid(DAY_MS);
    let (_, month, _) = civil_from_days(days);
    let next_month = if month == 12 { 1 } else { month + 1 };
    format!("1 {}", MONTHS[(next_month as usize) - 1])
}

/// What a refused "Run now" says, in the app's words (`runNowErrorMessage`): a budget or spend
/// fault names what ends the hold. Other errors keep the server's own text (`None`).
pub fn run_now_error_message(code: ErrorCode, message: &str, now_ms: i64) -> Option<String> {
    match code {
        ErrorCode::BudgetFault => Some(
            "Spend could not be recorded for this company, so no run can start. Open Spending > Budgets to review the fault and acknowledge it (missing spend is not reconstructed)."
                .into(),
        ),
        ErrorCode::BudgetExceeded => {
            let reason = message.trim();
            let reason = if reason.is_empty() {
                "A monthly budget holds this agent."
            } else {
                reason
            };
            let (year, month, _) = civil_from_days(now_ms.div_euclid(DAY_MS));
            let (year, month) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            Some(format!(
                "{reason} It stays held until the month rolls over ({year:04}-{month:02}-01 00:00 UTC) or you raise or remove the budget, or lower the amount held back per run (Spending > Budgets)."
            ))
        }
        _ => None,
    }
}

pub fn clock_time_utc(ms: i64, now_ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let now_days = now_ms.div_euclid(DAY_MS);
    let secs = ms.rem_euclid(DAY_MS) / 1000;
    let hour = secs / 3600;
    let minute = (secs % 3600) / 60;
    if days == now_days {
        format!("{hour:02}:{minute:02} UTC")
    } else {
        let (_, month, day) = civil_from_days(days);
        let mon = MONTHS_SHORT[(month as usize).saturating_sub(1).min(11)];
        format!("{day} {mon} {hour:02}:{minute:02} UTC")
    }
}

fn zoned_at(ms: i64, zone: &TimeZone) -> Option<jiff::ZonedDateTime> {
    jiff::Timestamp::from_millisecond(ms)
        .ok()
        .map(|ts| ts.to_zoned_datetime(zone.clone()))
}

/// Local midnight at `now_ms` in `zone`, as Unix milliseconds. UTC midnight if the instant
/// cannot be zoned.
pub(crate) fn local_day_start_ms(now_ms: i64, zone: &TimeZone) -> i64 {
    zoned_at(now_ms, zone)
        .and_then(|zdt| zdt.start_of_day().ok())
        .map(|start| start.timestamp().as_millisecond())
        .unwrap_or_else(|| now_ms.div_euclid(DAY_MS) * DAY_MS)
}

/// "6 Dec", the day in `zone`. Matches the app's `dateWords`.
pub fn date_words(ms: i64, zone: &TimeZone) -> String {
    match zoned_at(ms, zone) {
        Some(when) => {
            let month = (when.month() as usize).saturating_sub(1).min(11);
            format!("{} {}", when.day(), MONTHS_SHORT[month])
        }
        None => {
            let (_, month, day) = civil_from_days(ms.div_euclid(DAY_MS));
            format!(
                "{day} {}",
                MONTHS_SHORT[(month as usize).saturating_sub(1).min(11)]
            )
        }
    }
}

/// "15:20", or "16 Jun 15:20" when it is not today. Unlabeled, in `zone`. Matches `clockTime`.
pub fn clock_time(ms: i64, now_ms: i64, zone: &TimeZone) -> String {
    let (Some(when), Some(now)) = (zoned_at(ms, zone), zoned_at(now_ms, zone)) else {
        return clock_time_utc(ms, now_ms);
    };
    let time = format!("{:02}:{:02}", when.hour(), when.minute());
    if when.date() == now.date() {
        time
    } else {
        let month = (when.month() as usize).saturating_sub(1).min(11);
        format!("{} {} {time}", when.day(), MONTHS_SHORT[month])
    }
}

// ---- Plain-language latest step for Running now ----------------------------

/// Plain-language live step from a running run's structured events (matching `plan/07` §3).
/// Never shows pid, session, usage, stderr or raw JSON; falls back to `"Working."`.
pub fn latest_step(entries: &[RunLogEntry]) -> String {
    for entry in entries.iter().rev() {
        match &entry.event {
            RunEvent::ToolCall { name, summary } => {
                if let Some(sentence) = describe_tool_live(name, summary) {
                    return sentence;
                }
            }
            RunEvent::Text { text } => {
                let first_line = text.lines().map(str::trim).find(|line| !line.is_empty());
                if let Some(line) = first_line
                    && !looks_like_json(line)
                {
                    return shorten(line, 120);
                }
            }
            _ => {}
        }
    }
    "Working.".into()
}

fn looks_like_json(line: &str) -> bool {
    (line.starts_with('{') && line.ends_with('}')) || (line.starts_with('[') && line.ends_with(']'))
}

fn shorten(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let cut: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

fn describe_tool_live(name: &str, summary: &str) -> Option<String> {
    let arg = summary.trim();
    let lower = name.to_ascii_lowercase();
    if let Some(tool) = lower
        .strip_prefix("mcp__zerohead__")
        .or_else(|| lower.strip_prefix("zerohead_"))
    {
        return Some(match tool {
            "memory_read" if !arg.is_empty() => format!("Reading the memory page {arg}."),
            "memory_read" => "Reading a memory page.".into(),
            "memory_search" if !arg.is_empty() => format!("Searching the memory for {arg}."),
            "memory_search" => "Searching the memory.".into(),
            "memory_list" => "Looking through the memory pages.".into(),
            "memory_write" if !arg.is_empty() => format!("Writing the memory page {arg}."),
            "memory_write" => "Writing a memory page.".into(),
            "task_get" => "Reading the task.".into(),
            "task_list_mine" => "Looking at its tasks.".into(),
            "task_comment" => "Commenting on the task.".into(),
            "task_set_status" => "Updating the task status.".into(),
            "task_create" => "Creating a task.".into(),
            "approval_request" => "Asking for your approval.".into(),
            "approval_run" => "Running the action you approved.".into(),
            _ => return None,
        });
    }
    match lower.as_str() {
        "read" | "notebookread" => Some(if arg.is_empty() {
            "Reading a file.".into()
        } else {
            format!("Reading {}.", shorten(arg, 60))
        }),
        "edit" | "multiedit" | "write" | "notebookedit" | "file_change" | "patch"
        | "apply_patch" | "delete" => Some(if arg.is_empty() {
            "Changing a file.".into()
        } else {
            format!("Changing {}.", shorten(arg, 60))
        }),
        "grep" | "glob" | "find" | "ls" | "list" => Some(if arg.is_empty() {
            "Searching the code.".into()
        } else {
            format!("Searching the code for {}.", shorten(arg, 50))
        }),
        "bash" | "shell" | "command_execution" => Some(describe_command_live(arg)),
        "webfetch" => Some(if arg.is_empty() {
            "Reading a web page.".into()
        } else {
            format!("Reading the web page {}.", host_of(arg))
        }),
        "websearch" | "web_search" => Some(if arg.is_empty() {
            "Searching the web.".into()
        } else {
            format!("Searching the web for {}.", shorten(arg, 50))
        }),
        "task" => Some(if arg.is_empty() {
            "Starting a helper.".into()
        } else {
            format!("Starting a helper: {}.", shorten(arg, 60))
        }),
        _ => None,
    }
}

fn describe_command_live(cmd: &str) -> String {
    if cmd.is_empty() {
        return "Running a command.".into();
    }
    // Check each segment separated by `&&`, `||`, or `;` for a test or build command word.
    for segment in cmd.split("&&").flat_map(|s| s.split(';')) {
        let words: Vec<&str> = segment
            .split_whitespace()
            .skip_while(|w| w.contains('=') || matches!(*w, "time" | "sudo" | "env"))
            .collect();
        if let Some(&first) = words.first() {
            let second = words.get(1).copied().unwrap_or("");
            if matches!(first, "pytest" | "vitest" | "jest")
                || (matches!(first, "cargo" | "pnpm" | "npm" | "go")
                    && (second == "test" || words.contains(&"test")))
            {
                return "Running the tests.".into();
            }
            if first == "make"
                || (matches!(first, "cargo" | "pnpm" | "npm" | "go") && second == "build")
            {
                return "Building the project.".into();
            }
        }
    }
    let short = first_words(cmd);
    if short.is_empty() {
        "Running a command.".into()
    } else {
        format!("Running {short}.")
    }
}

/// `/usr/bin/zsh -lc 'cargo test'` is `cargo test`. Same shape as `unwrapShell`.
fn unwrap_shell(command: &str) -> &str {
    let trimmed = command.trim();
    let Some(rest) = strip_shell_prefix(trimmed) else {
        return trimmed;
    };
    let rest = rest.trim_start();
    let Some(flag) = rest.strip_prefix('-') else {
        return trimmed;
    };
    let Some(c_at) = flag.find('c') else {
        return trimmed;
    };
    if !flag[..c_at].bytes().all(|b| b.is_ascii_lowercase()) {
        return trimmed;
    }
    let after = flag[c_at + 1..].trim_start();
    let mut chars = after.chars();
    let Some(quote) = chars.next() else {
        return trimmed;
    };
    if quote != '\'' && quote != '"' {
        return trimmed;
    }
    chars.as_str().strip_suffix(quote).unwrap_or(trimmed)
}

fn strip_shell_prefix(command: &str) -> Option<&str> {
    let name = match command.split_once(char::is_whitespace) {
        Some((head, _)) => head,
        None => return None,
    };
    let base = name.rsplit('/').next().unwrap_or(name);
    if !matches!(base, "bash" | "zsh" | "dash" | "ksh" | "sh") {
        return None;
    }
    Some(&command[name.len()..])
}

fn assignment_name(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    if bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        Some(name)
    } else {
        None
    }
}

fn is_secret_option(flag: &str) -> bool {
    let name = flag.trim_start_matches('-');
    let dashes = flag.len() - name.len();
    if (dashes != 1 && dashes != 2) || name.is_empty() {
        return false;
    }
    let body = name.to_ascii_lowercase().replace('_', "-");
    matches!(
        body.as_str(),
        "token"
            | "password"
            | "passwd"
            | "secret"
            | "api-key"
            | "apikey"
            | "auth"
            | "access-token"
            | "accesstoken"
            | "p"
    )
}

fn is_bearer(word: &str) -> bool {
    word.eq_ignore_ascii_case("bearer")
}

/// Words of a command with secret-looking values removed. Matches `hideSecrets`.
fn hide_secrets(words: &[&str]) -> Vec<String> {
    let mut out = Vec::with_capacity(words.len());
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        if let Some(name) = assignment_name(word) {
            out.push(format!("{name}=…"));
        } else if let Some((flag, _)) = word.split_once('=')
            && is_secret_option(flag)
        {
            out.push(format!("{flag}=…"));
        } else if is_bearer(word) || is_secret_option(word) {
            out.push(word.to_owned());
            if let Some(next) = words.get(index + 1)
                && (is_bearer(word) || !next.starts_with('-'))
            {
                out.push("…".into());
                index += 1;
            }
        } else {
            out.push(redact_url_word(word));
        }
        index += 1;
    }
    out
}

fn redact_url_word(word: &str) -> String {
    if word.contains("://") {
        host_of(word)
    } else {
        word.to_owned()
    }
}

/// Host of an http(s) URL, with userinfo and path removed. Anything else is shortened.
fn host_of(url: &str) -> String {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (rest, default_port) = if let Some(rest) = trimmed.strip_prefix("https://") {
        (rest, Some("443"))
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (rest, Some("80"))
    } else if lower.starts_with("https://") || lower.starts_with("http://") {
        let rest = if lower.starts_with("https://") {
            &trimmed["https://".len()..]
        } else {
            &trimmed["http://".len()..]
        };
        let port = if lower.starts_with("https://") {
            Some("443")
        } else {
            Some("80")
        };
        (rest, port)
    } else {
        return shorten(trimmed, 40);
    };
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let hostport = hostport
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(hostport);
    if hostport.is_empty() {
        return shorten(trimmed, 40);
    }
    let host = if let Some(inner) = hostport.strip_prefix('[') {
        inner.split(']').next().unwrap_or("").to_owned()
    } else if let Some((name, port)) = hostport.rsplit_once(':') {
        if default_port == Some(port) {
            name.to_owned()
        } else {
            hostport.to_owned()
        }
    } else {
        hostport.to_owned()
    };
    if host.is_empty() {
        shorten(trimmed, 40)
    } else {
        host
    }
}

/// First four words, secrets removed, cut at 48 characters. Matches `firstWords`.
fn first_words(command: &str) -> String {
    let parts = hide_secrets(&unwrap_shell(command).split_whitespace().collect::<Vec<_>>());
    let head = parts.iter().take(4).cloned().collect::<Vec<_>>().join(" ");
    let shown = if parts.len() > 4 {
        format!("{head} …")
    } else {
        head
    };
    shorten(&shown, 48)
}

// ---- AppState methods ------------------------------------------------------

fn calls_action(calls: Vec<Call>) -> KeyAction {
    if calls.is_empty() {
        KeyAction::None
    } else {
        KeyAction::Calls(calls)
    }
}

fn run_view<'a>(
    company_id: &'a CompanyId,
    api_level: u32,
    connected: bool,
    data: &'a CompanyData,
) -> follow::RunView<'a> {
    follow::RunView {
        company_id,
        api_level,
        connected,
        runs: &data.runs,
        unseen_failed: &data.unseen_failed,
        tasks: &data.tasks,
        agents: &data.agents,
        approvals: &data.approvals,
        decided: data.decided.as_deref(),
        decided_failed: data.decided_failed,
        run_logs: &data.run_logs,
    }
}

impl AppState {
    pub fn is_first_company(&self) -> bool {
        matches!(self.connection, ConnectionStatus::Connected)
            && self.companies.is_empty()
            && self.screen != Screen::StandaloneChat
            && self.screen != Screen::Skills
    }

    pub fn apply_action_result(&mut self, result: ActionResult) -> ActionPostEffect {
        match result {
            ActionResult::CreateCompany(Ok(company)) => {
                let id = company.id.clone();
                let name = company.name.clone();
                self.first_company = FirstCompanyForm::default();
                self.new_company_open = false;
                self.new_company = FirstCompanyForm::default();
                upsert_by_id(&mut self.companies, company, |c| &c.id, false);
                self.active_company_id = Some(id.clone());
                self.sync_export_company_with(&id, &name);
                self.company_data = CompanyData::default();
                self.browse = browse::Browse::default();
                self.follow = follow::Follow::default();
                self.team = crate::team::Team::default();
                self.memory = crate::memory::Memory::default();
                self.skills.reset_company();
                self.slash.invalidate();
                self.screen = Screen::Home;
                self.scroll = 0;
                self.selected_need = 0;
                self.status_notice = None;
                ActionPostEffect::SubscribeAndLoad(id)
            }
            ActionResult::CreateCompany(Err(msg)) => {
                if self.new_company_open {
                    self.new_company.fail(msg);
                } else {
                    self.first_company.fail(msg);
                }
                ActionPostEffect::None
            }
            ActionResult::ImportCompany(Ok(imported)) => {
                let id = imported.company.id.clone();
                let name = imported.company.name.clone();
                let paused_count = imported.agents_created;
                self.first_company = FirstCompanyForm::default();
                self.new_company_open = false;
                self.new_company = FirstCompanyForm::default();
                upsert_by_id(&mut self.companies, imported.company, |c| &c.id, false);
                self.active_company_id = Some(id.clone());
                self.sync_export_company_with(&id, &name);
                self.company_data = CompanyData::default();
                self.browse = browse::Browse::default();
                self.follow = follow::Follow::default();
                self.team = crate::team::Team::default();
                self.memory = crate::memory::Memory::default();
                self.skills.reset_company();
                self.slash.invalidate();
                self.screen = Screen::Home;
                self.scroll = 0;
                self.selected_need = 0;
                self.status_notice = Some(format!(
                    "Imported {} ({paused_count} agents paused, ready for review).",
                    name
                ));
                ActionPostEffect::SubscribeAndLoad(id)
            }
            ActionResult::ImportCompany(Err(msg)) => {
                if self.new_company_open {
                    self.new_company.fail(msg);
                } else {
                    self.first_company.fail(msg);
                }
                ActionPostEffect::None
            }
            ActionResult::DecideApproval(res) => match *res {
                Ok(approval) => {
                    let notice = match &self.dialog {
                        Some(Dialog::Approve(d)) => Some(d.decided_message(&approval)),
                        _ => None,
                    };
                    self.dialog = None;
                    self.note_decided(approval);
                    self.status_notice = notice;
                    self.clamp_selected_need();
                    ActionPostEffect::None
                }
                Err((code, msg)) => {
                    if let Some(Dialog::Approve(d)) = self.dialog.as_mut() {
                        d.fail(code, &msg);
                    }
                    ActionPostEffect::None
                }
            },
            ActionResult::AcknowledgeFault(Ok(())) => {
                self.dialog = None;
                self.company_data.budgets.fault = None;
                self.status_notice = Some("Spend fault acknowledged. Runs can start again.".into());
                self.clamp_selected_need();
                ActionPostEffect::RefreshCompanySummary
            }
            ActionResult::AcknowledgeFault(Err((code, msg))) => {
                if let Some(Dialog::AcknowledgeFault(d)) = self.dialog.as_mut() {
                    d.fail(code, &msg);
                }
                ActionPostEffect::None
            }
            ActionResult::SetBudget(Ok(budget)) => {
                let subject = match &self.dialog {
                    Some(Dialog::Budget(d)) => d.subject.clone(),
                    _ => "the company".into(),
                };
                self.dialog = None;
                upsert_by_id(
                    &mut self.company_data.budgets.budgets,
                    budget.clone(),
                    |b| &b.id,
                    false,
                );
                self.status_notice = Some(format!(
                    "Saved monthly budget of {} for {subject}.",
                    format_money_e7(budget.limit_e7)
                ));
                self.clamp_selected_need();
                ActionPostEffect::RefreshCompanySummary
            }
            ActionResult::SetBudget(Err(msg)) => {
                if let Some(Dialog::Budget(d)) = self.dialog.as_mut() {
                    d.fail(&msg);
                }
                ActionPostEffect::None
            }
            ActionResult::CreateTask(Ok(task)) => {
                self.dialog = None;
                let notice = format!("Created task #{}: {}.", task.number, task.title);
                upsert_by_id(&mut self.company_data.tasks, task, |t| &t.id, false);
                self.status_notice = Some(notice);
                ActionPostEffect::None
            }
            ActionResult::CreateTask(Err(msg)) => {
                if let Some(Dialog::CreateTask(d)) = self.dialog.as_mut() {
                    d.fail(&msg);
                }
                ActionPostEffect::None
            }
            ActionResult::WorktreeDiff {
                company_id,
                task_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    match result {
                        Ok(diff) => self.worktrees.apply_diff(&task_id, diff),
                        Err(msg) => self.worktrees.apply_diff_error(&task_id, msg),
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::WorktreeMerge {
                company_id,
                task_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    self.worktrees.close();
                    match result {
                        Ok(res) => {
                            if let Some(task) =
                                self.company_data.tasks.iter_mut().find(|t| t.id == task_id)
                            {
                                task.worktree = Some(res.worktree.clone());
                            }
                            if res.merged {
                                self.status_notice = Some(format!(
                                    "Merged `{}` into `{}`.",
                                    res.worktree.branch, res.worktree.base_branch
                                ));
                            } else {
                                self.status_notice = Some(format!(
                                    "Merge aborted cleanly due to conflicts: {}",
                                    res.conflicts.join(", ")
                                ));
                            }
                        }
                        Err(msg) => {
                            self.status_notice = Some(format!("Merge failed: {msg}"));
                        }
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::WorktreeDiscard {
                company_id,
                task_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    self.worktrees.close();
                    match result {
                        Ok(res) => {
                            if let Some(task) =
                                self.company_data.tasks.iter_mut().find(|t| t.id == task_id)
                            {
                                task.worktree = Some(res.worktree.clone());
                            }
                            if res.discarded {
                                self.status_notice =
                                    Some(format!("Discarded worktree `{}`.", res.worktree.branch));
                            } else if let Some(task) = self
                                .company_data
                                .tasks
                                .iter()
                                .find(|t| t.id == task_id)
                                .cloned()
                            {
                                self.worktrees.open_discard_confirm(
                                    &task,
                                    res.dirty_files,
                                    res.unmerged_commits,
                                    self.api_level,
                                );
                            }
                        }
                        Err(msg) => {
                            self.status_notice = Some(format!("Discard failed: {msg}"));
                        }
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::Comment {
                company_id,
                task_id,
                result,
                reopened,
            } => {
                if self.same_company(&company_id) {
                    let reopen_error = match reopened {
                        Some(Ok(task)) => {
                            upsert_by_id(
                                &mut self.company_data.tasks,
                                task,
                                |task| &task.id,
                                false,
                            );
                            None
                        }
                        Some(Err(message)) => Some(message),
                        None => None,
                    };
                    browse::comment_finished(&mut self.browse, &task_id, result, reopen_error);
                }
                ActionPostEffect::None
            }
            ActionResult::UpdateTask { company_id, result } => {
                if self.same_company(&company_id) {
                    match result {
                        Ok(task) => {
                            browse::update_finished(&mut self.browse, true, String::new());
                            upsert_by_id(
                                &mut self.company_data.tasks,
                                task,
                                |task| &task.id,
                                false,
                            );
                        }
                        Err(message) => browse::update_finished(&mut self.browse, false, message),
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::RunNow { company_id, result } => {
                if self.same_company(&company_id) {
                    if matches!(self.team.overlay, Some(crate::team::TeamOverlay::RunNow(_))) {
                        if let Some(notice) = crate::team::run_now_finished(&mut self.team, result)
                        {
                            self.status_notice = Some(notice);
                        }
                    } else {
                        match result {
                            Ok(()) => {
                                let name = match &self.browse.overlay {
                                    Some(browse::Overlay::RunNow(confirm)) => {
                                        confirm.agent_name.clone()
                                    }
                                    _ => "The agent".into(),
                                };
                                browse::run_now_finished(&mut self.browse, true, String::new());
                                self.status_notice = Some(format!("Wakeup queued for {name}."));
                            }
                            Err(message) => {
                                browse::run_now_finished(&mut self.browse, false, message)
                            }
                        }
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::MarkSeen {
                company_id,
                run_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    let settled = match &result {
                        Ok(_) => true,
                        Err((Some(ErrorCode::Internal), _)) | Err((None, _)) => false,
                        Err((Some(_), _)) => true,
                    };
                    browse::mark_seen_finished(&mut self.browse, &run_id, settled);
                    if let Ok(run) = result {
                        if let Some(existing) = self
                            .company_data
                            .runs
                            .iter_mut()
                            .find(|item| item.id == run.id)
                        {
                            *existing = run.clone();
                        }
                        update_unseen_failed(&mut self.company_data.unseen_failed, &run);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::Comments {
                company_id,
                task_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    browse::comments_loaded(&mut self.browse, &task_id, result);
                }
                ActionPostEffect::None
            }
            ActionResult::Attachments {
                company_id,
                task_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    browse::attachments_loaded(&mut self.browse, &task_id, result.clone());
                    if self.assistants.active_thread_id() == Some(&task_id)
                        && let Ok(list) = result
                    {
                        self.assistants.attachments = list;
                    }
                    let count = self.active_attachments().len();
                    if self.attachments_overlay.open {
                        self.attachments_overlay.clamp_selection(count);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::CancelRun { company_id, result } => {
                if self.same_company(&company_id) {
                    match result {
                        Ok(()) => {
                            follow::cancel_finished(&mut self.follow, true, String::new());
                            self.status_notice = Some("Cancelling this run.".into());
                        }
                        Err(message) => follow::cancel_finished(&mut self.follow, false, message),
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::Approvals { company_id, result } => {
                if self.same_company(&company_id) {
                    self.follow.approvals_inflight = false;
                    match result {
                        Ok(list) => {
                            let mut merged = list;
                            if let Some(local) = self.company_data.decided.take() {
                                for approval in local {
                                    if approval.status == ApprovalStatus::Pending {
                                        continue;
                                    }
                                    if let Some(slot) =
                                        merged.iter_mut().find(|item| item.id == approval.id)
                                    {
                                        if slot.status == ApprovalStatus::Pending {
                                            *slot = approval;
                                        }
                                    } else {
                                        merged.insert(0, approval);
                                    }
                                }
                            }
                            self.company_data.decided = Some(merged);
                            self.company_data.decided_loaded = true;
                            self.company_data.decided_failed = false;
                        }
                        Err(()) => {
                            if !self.company_data.decided_loaded {
                                self.company_data.decided_failed = true;
                            }
                        }
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::CreateAgent { company_id, result } => {
                if self.same_company(&company_id) {
                    if let Ok(ref agent) = result {
                        upsert_by_id(
                            &mut self.company_data.agents,
                            agent.clone(),
                            |a| &a.id,
                            false,
                        );
                    }
                    if let Some(notice) = crate::team::create_agent_finished(&mut self.team, result)
                    {
                        self.status_notice = Some(notice);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::UpdateAgent { company_id, result } => {
                if self.same_company(&company_id) {
                    if let Ok(ref agent) = result {
                        upsert_by_id(
                            &mut self.company_data.agents,
                            agent.clone(),
                            |a| &a.id,
                            false,
                        );
                    }
                    if let Some(notice) = crate::team::update_agent_finished(&mut self.team, result)
                    {
                        self.status_notice = Some(notice);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::AgentLifecycle {
                company_id,
                agent_id,
                action,
                result,
            } => {
                if self.same_company(&company_id) {
                    match &result {
                        Ok(Some(agent)) => place_agent(&mut self.company_data, agent.clone()),
                        Ok(None) => forget_agent(&mut self.company_data, &agent_id),
                        Err(_) => {}
                    }
                    if let Some(notice) =
                        crate::team::lifecycle_finished(&mut self.team, action, result)
                    {
                        self.status_notice = Some(notice);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::CreateProject { company_id, result } => {
                if self.same_company(&company_id) {
                    if let Ok(ref project) = result {
                        upsert_by_id(
                            &mut self.company_data.projects,
                            project.clone(),
                            |p| &p.id,
                            false,
                        );
                        self.company_data.projects_known = true;
                    }
                    if let Some(notice) = crate::team::project_saved(&mut self.team, true, result) {
                        self.status_notice = Some(notice);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::UpdateProject { company_id, result } => {
                if self.same_company(&company_id) {
                    if let Ok(ref project) = result {
                        upsert_by_id(
                            &mut self.company_data.projects,
                            project.clone(),
                            |p| &p.id,
                            false,
                        );
                        self.company_data.projects_known = true;
                    }
                    if let Some(notice) = crate::team::project_saved(&mut self.team, false, result)
                    {
                        self.status_notice = Some(notice);
                    }
                }
                ActionPostEffect::None
            }
            ActionResult::ListDirs { request_id, result } => {
                if let Some(call) =
                    crate::team::folder_picker_loaded(&mut self.team, request_id, result)
                {
                    ActionPostEffect::Calls(vec![call])
                } else {
                    ActionPostEffect::None
                }
            }
            ActionResult::CreateDir { request_id, result } => {
                if let Some(call) =
                    crate::team::folder_picker_created(&mut self.team, request_id, result)
                {
                    ActionPostEffect::Calls(vec![call])
                } else {
                    ActionPostEffect::None
                }
            }
            ActionResult::MemoryPageRead {
                company_id,
                path,
                result,
            } => {
                if self.same_company(&company_id) {
                    crate::memory::page_read_finished(&mut self.memory, &path, result);
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryPageWritten {
                company_id,
                path,
                creating,
                result,
            } => {
                if !self.same_company(&company_id) {
                    return ActionPostEffect::None;
                }
                let outcome =
                    crate::memory::page_written_finished(&mut self.memory, &path, creating, result);
                let saved = outcome.notice.is_some();
                if let Some(notice) = outcome.notice {
                    self.status_notice = Some(notice);
                }
                match (saved, outcome.calls.is_empty()) {
                    (true, true) => ActionPostEffect::RefreshCompanySummary,
                    (true, false) => ActionPostEffect::RefreshAndCalls(outcome.calls),
                    (false, false) => ActionPostEffect::Calls(outcome.calls),
                    (false, true) => ActionPostEffect::None,
                }
            }
            ActionResult::MemoryPageDeleted {
                company_id,
                path,
                result,
            } => {
                if self.same_company(&company_id)
                    && let Some(notice) =
                        crate::memory::page_deleted_finished(&mut self.memory, &path, result)
                {
                    self.company_data
                        .memory_pages
                        .retain(|page| page.path != path);
                    self.status_notice = Some(notice);
                    return ActionPostEffect::RefreshCompanySummary;
                }
                ActionPostEffect::None
            }
            ActionResult::MemorySearchResults {
                company_id,
                query,
                result,
            } => {
                if self.same_company(&company_id) {
                    crate::memory::search_finished(&mut self.memory, &query, result);
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryChangesLoaded {
                company_id,
                append,
                path,
                result,
            } => {
                if self.same_company(&company_id) {
                    crate::memory::changes_loaded(
                        &mut self.memory,
                        append,
                        path.as_deref(),
                        result,
                    );
                }
                ActionPostEffect::None
            }
            ActionResult::SkillsLoaded { company_id, result } => {
                if self.same_company(&company_id) {
                    crate::memory::skills_loaded(&mut self.memory, result);
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryDiffLoaded {
                company_id,
                change_id,
                result,
            } => {
                if self.same_company(&company_id) {
                    crate::memory::diff_loaded(&mut self.memory, &change_id, result);
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryChangeUndone {
                company_id,
                change_id: _,
                result,
            } => {
                if self.same_company(&company_id)
                    && let Some((notice, calls)) =
                        crate::memory::undo_finished(&mut self.memory, &company_id, result)
                {
                    self.status_notice = Some(notice);
                    return if calls.is_empty() {
                        ActionPostEffect::RefreshCompanySummary
                    } else {
                        ActionPostEffect::RefreshAndCalls(calls)
                    };
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryProposalApproved {
                company_id,
                proposal_id,
                result,
            } => {
                if self.same_company(&company_id)
                    && let Some(notice) =
                        crate::memory::proposal_approved(&mut self.memory, &proposal_id, result)
                {
                    self.company_data.proposals.retain(|p| p.id != proposal_id);
                    self.status_notice = Some(notice);
                    return ActionPostEffect::RefreshCompanySummary;
                }
                ActionPostEffect::None
            }
            ActionResult::MemoryProposalRejected {
                company_id,
                proposal_id,
                result,
            } => {
                if self.same_company(&company_id)
                    && let Some(notice) =
                        crate::memory::proposal_rejected(&mut self.memory, &proposal_id, result)
                {
                    self.company_data.proposals.retain(|p| p.id != proposal_id);
                    self.status_notice = Some(notice);
                }
                ActionPostEffect::None
            }
            ActionResult::Spending { company_id, result } => {
                if !self.same_company(&company_id) {
                    return ActionPostEffect::None;
                }
                let applied = crate::spending::apply(&mut self.spending, result);
                if let Some(id) = applied.removed_budget {
                    self.company_data.budgets.budgets.retain(|b| b.id != id);
                }
                if let Some(notice) = applied.notice {
                    self.status_notice = Some(notice);
                }
                let rows = self.spending.row_count(
                    self.company_data.agents.len(),
                    crate::spending::budget_teams(self.api_level, &self.company_data.teams).len(),
                );
                self.spending.index = self.spending.index.min(rows.saturating_sub(1));
                if applied.refresh || applied.agents_changed {
                    ActionPostEffect::RefreshCompanySummary
                } else {
                    ActionPostEffect::None
                }
            }
            ActionResult::Connectors { company_id, result } => {
                if !self.same_company(&company_id) {
                    return ActionPostEffect::None;
                }
                let page = crate::composio_app::PageView {
                    company_id: &company_id,
                    api_level: self.api_level,
                    composio: self.settings.composio.data.as_ref(),
                };
                let applied = crate::connectors::apply(&mut self.connectors, &page, result);
                if let Some(settings) = applied.settings {
                    if self.api_level >= crate::team::ALL_CONNECTORS_API_LEVEL {
                        self.company_data.use_all_connectors_company =
                            Some(settings.agents_use_all_connectors);
                    }
                    if self.api_level >= crate::connectors::CONNECTOR_TOOL_CONTROLS_API_LEVEL {
                        self.company_data.granular_connector_access_company =
                            Some(settings.granular_connector_access);
                        self.connectors.hide_grants = !settings.granular_connector_access;
                        self.connectors.clamp_rows();
                    }
                }
                if let Some(notice) = applied.notice {
                    self.status_notice = Some(notice);
                }
                if applied.calls.is_empty() {
                    ActionPostEffect::None
                } else {
                    ActionPostEffect::Calls(
                        applied
                            .calls
                            .into_iter()
                            .map(|call| Call::Connectors {
                                company_id: company_id.clone(),
                                call,
                            })
                            .collect(),
                    )
                }
            }
            ActionResult::Activity { company_id, result } => {
                if self.same_company(&company_id) {
                    self.activity.apply(result);
                }
                ActionPostEffect::None
            }
            ActionResult::Inbox { company_id, result } => {
                if !self.same_company(&company_id) {
                    return ActionPostEffect::None;
                }
                let follow_up = self.inbox.apply(result, Some(&company_id));
                if follow_up.is_empty() {
                    ActionPostEffect::None
                } else {
                    ActionPostEffect::Calls(
                        follow_up
                            .into_iter()
                            .map(|call| Call::Inbox {
                                company_id: company_id.clone(),
                                call,
                            })
                            .collect(),
                    )
                }
            }
            ActionResult::Assistants { company_id, result } => {
                if !self.same_company(&company_id) {
                    return ActionPostEffect::None;
                }
                let follow_up = self.assistants.apply(result, Some(&company_id));
                if follow_up.is_empty() {
                    ActionPostEffect::None
                } else {
                    ActionPostEffect::Calls(
                        follow_up
                            .into_iter()
                            .map(|call| Call::Assistants {
                                company_id: company_id.clone(),
                                call,
                            })
                            .collect(),
                    )
                }
            }
            ActionResult::StandaloneChat(result) => {
                let follow_up = self.standalone_chat.apply(*result);
                if follow_up.is_empty() {
                    ActionPostEffect::None
                } else {
                    ActionPostEffect::Calls(
                        follow_up.into_iter().map(Call::StandaloneChat).collect(),
                    )
                }
            }
            ActionResult::Skills(result) => {
                let follow_up =
                    self.skills
                        .apply(*result, self.active_company_id.as_ref(), self.api_level);
                if follow_up.is_empty() {
                    ActionPostEffect::None
                } else {
                    ActionPostEffect::Calls(follow_up.into_iter().map(Call::Skills).collect())
                }
            }
            ActionResult::Slash(result) => self.apply_slash_result(*result),
            ActionResult::Settings(result) => {
                if let crate::settings::SettingsResult::Models {
                    result: Ok(catalogs),
                    ..
                } = result.as_ref()
                {
                    for catalog in catalogs {
                        self.model_catalogs
                            .harnesses
                            .insert(catalog.harness, catalog.clone());
                    }
                }
                let applied = self.settings.apply(*result);
                if let Some(notice) = applied.notice {
                    self.status_notice = Some(notice);
                }
                let mut calls: Vec<Call> = applied.calls.into_iter().map(Call::Settings).collect();
                calls.extend(self.composio_status_came());
                match (calls.is_empty(), applied.agents_changed) {
                    (true, false) => ActionPostEffect::None,
                    (true, true) => ActionPostEffect::RefreshCompanySummary,
                    (false, false) => ActionPostEffect::Calls(calls),
                    (false, true) => ActionPostEffect::RefreshAndCalls(calls),
                }
            }
            ActionResult::Computers(result) => self.apply_computers_result(*result),
        }
    }

    /// The answer of a `remotes.*` call, which went through this computer's control socket.
    fn apply_computers_result(
        &mut self,
        result: crate::settings::ComputersResult,
    ) -> ActionPostEffect {
        use crate::settings::{ComputersCall, ComputersResult};
        if let Some(notice) = self.settings.apply_computers(&result) {
            self.status_notice = Some(notice);
        }
        match result {
            ComputersResult::Listed(Ok(list)) => {
                let gone = self.computers.set_list(list.remotes, Some(list.local_name));
                if gone {
                    self.status_notice =
                        Some("That computer was removed. Showing This computer.".into());
                    return ActionPostEffect::SwitchComputer(None);
                }
                ActionPostEffect::None
            }
            ComputersResult::Listed(Err(message)) => {
                self.computers.error = Some(message);
                ActionPostEffect::None
            }
            // Any change reads the list again, so the picker and the sidebar are right.
            ComputersResult::Added(Ok(_))
            | ComputersResult::Renamed(Ok(_))
            | ComputersResult::Removed { result: Ok(()), .. } => {
                ActionPostEffect::Calls(vec![Call::Computers(ComputersCall::List)])
            }
            _ => ActionPostEffect::None,
        }
    }

    /// While an install runs and Settings shows the tools, they are read again once a second.
    pub fn poll_settings(&mut self, now_ms: i64) -> Option<Call> {
        if self.screen != Screen::Settings
            || !matches!(self.connection, ConnectionStatus::Connected)
            || self.computers.blocked()
        {
            return None;
        }
        self.settings.poll(now_ms).map(Call::Settings)
    }

    /// The computer says it is swapping its program in: when its socket closes now, that is the
    /// update, not a fault (`plan/10` §6).
    pub fn update_restarting(&self) -> bool {
        self.settings.updates.data.as_ref().is_some_and(|status| {
            matches!(
                status.phase,
                zerohead_core::update::UpdatePhase::Restarting { .. }
            )
        })
    }

    /// The computer on show stopped answering, or turned this device away.
    pub fn show_computer_problem(&mut self, problem: crate::problems::Problem) {
        let name = self.computers.active_name();
        let device = self
            .computers
            .active_remote()
            .map(|remote| remote.device_id.clone());
        self.connection = ConnectionStatus::Disconnected(problem.title.clone());
        self.computers.phase =
            crate::computers::Phase::Problem(Box::new(crate::computers::ProblemView {
                problem,
                name,
                connect_device_id: device,
            }));
    }

    /// `remotes.changed` from this computer's control socket. True when the computer on show was
    /// removed, so the owner must be brought back to this one.
    pub fn apply_control_event(&mut self, frame: &InstallEventFrame) -> bool {
        match &frame.event {
            InstallEvent::RemotesChanged { remotes } => {
                let gone = self.computers.set_list(remotes.clone(), None);
                if gone {
                    self.status_notice =
                        Some("That computer was removed. Showing This computer.".into());
                }
                gone
            }
            InstallEvent::ConnectChanged { .. }
            | InstallEvent::UpdateChanged { .. }
            | InstallEvent::ComposioChanged { .. }
            | InstallEvent::OpenRouterChanged { .. }
            | InstallEvent::ChatChanged { .. }
            | InstallEvent::StandaloneChatUpdated { .. }
            | InstallEvent::StandaloneChatDelta { .. }
            | InstallEvent::StandaloneChatDeleted { .. }
            | InstallEvent::StandaloneChatAttachmentCreated { .. }
            | InstallEvent::StandaloneChatAttachmentDeleted { .. }
            | InstallEvent::HarnessCommandsUpdated { .. }
            | InstallEvent::PersonalSkillsChanged { .. }
            | InstallEvent::VoiceChanged { .. } => false,
        }
    }

    fn same_company(&self, company_id: &CompanyId) -> bool {
        self.active_company_id.as_ref() == Some(company_id)
    }

    pub fn task_view<'a>(&'a self, company_id: &'a CompanyId) -> browse::View<'a> {
        browse::View {
            company_id,
            api_level: self.api_level,
            connected: matches!(self.connection, ConnectionStatus::Connected),
            tasks: &self.company_data.tasks,
            runs: &self.company_data.runs,
            unseen_failed: &self.company_data.unseen_failed,
            approvals: &self.company_data.approvals,
            agents: &self.company_data.agents,
            projects: &self.company_data.projects,
            projects_known: self.company_data.projects_known,
            run_logs: &self.company_data.run_logs,
            teams: task_teams(self.api_level, &self.company_data),
            model_catalogs: &self.model_catalogs,
        }
    }

    /// Calls to repeat after a snapshot replaces the open task's comments and logs.
    /// A settled seen-mark is not sent again.
    pub fn reload_open_task(&mut self) -> Vec<Call> {
        let Some(company_id) = self.active_company_id.clone() else {
            return Vec::new();
        };
        let view = browse::View {
            company_id: &company_id,
            api_level: self.api_level,
            connected: matches!(self.connection, ConnectionStatus::Connected),
            tasks: &self.company_data.tasks,
            runs: &self.company_data.runs,
            unseen_failed: &self.company_data.unseen_failed,
            approvals: &self.company_data.approvals,
            agents: &self.company_data.agents,
            projects: &self.company_data.projects,
            projects_known: self.company_data.projects_known,
            run_logs: &self.company_data.run_logs,
            teams: task_teams(self.api_level, &self.company_data),
            model_catalogs: &self.model_catalogs,
        };
        browse::reload_open(&mut self.browse, &view)
    }

    /// Calls to repeat after a snapshot replaces company data.
    /// A settled seen-mark is not sent again. A failed decided-load can be asked again.
    pub fn after_snapshot(&mut self) -> Vec<Call> {
        self.follow.approvals_inflight = false;
        let mut calls = Vec::new();
        if self.browse.open_id.is_some() {
            calls.extend(self.reload_open_task());
        }
        if let KeyAction::Calls(more) = self.start_decided_load() {
            calls.extend(more);
        }
        if let (Some(run_id), Some(company_id)) =
            (self.follow.open_run.clone(), self.active_company_id.clone())
        {
            let connected = matches!(self.connection, ConnectionStatus::Connected);
            let api_level = self.api_level;
            let extra = {
                let view = run_view(&company_id, api_level, connected, &self.company_data);
                follow::reload_open_run(&mut self.browse, &view, &run_id)
            };
            calls.extend(extra);
        }
        calls
    }

    pub fn home_whats_new_visible(&self) -> bool {
        self.settings.updates.data.as_ref().is_some_and(|status| {
            crate::updates::should_show_home_whats_new(
                status,
                self.api_level,
                self.whats_new_dismissed_remote.as_deref(),
            )
        })
    }

    pub fn clamp_selected_need(&mut self) {
        let len = self
            .agents_state()
            .map(|res| visible_needs(&res.needs, self.show_all_needs).len())
            .unwrap_or(0);
        if len == 0 {
            self.selected_need = 0;
        } else if self.selected_need >= len {
            self.selected_need = len - 1;
        }
    }

    pub fn agents_state(&self) -> Option<AgentsStateResult> {
        if self.active_company_id.is_none() || !self.company_data.loaded {
            return None;
        }
        Some(compute_agents_state(&AgentsStateInput {
            agents: &self.company_data.agents,
            approvals: &self.company_data.approvals,
            proposals: &self.company_data.proposals,
            budgets: &self.company_data.budgets,
            unseen_failed: &self.company_data.unseen_failed,
            runs: &self.company_data.runs,
            harnesses: self.harnesses.as_deref(),
            harness_waiting: Some(&self.company_data.harness_waiting),
            openrouter_key_set: self.company_data.openrouter_key_set,
            openrouter_waiting: Some(&self.company_data.openrouter_waiting),
            connectors: &self.company_data.connectors,
            triggers: &self.company_data.triggers,
            tasks: &self.company_data.tasks,
            // Team budgets (level 20) name a held team; team tasks (21) need the teams too.
            teams: if self.api_level >= crate::spending::TEAM_BUDGET_API_LEVEL {
                &self.company_data.teams
            } else {
                &[]
            },
        }))
    }

    pub fn active_company(&self) -> Option<&Company> {
        let id = self.active_company_id.as_ref()?;
        self.companies.iter().find(|c| &c.id == id)
    }

    pub fn spend_line(&self) -> Option<String> {
        let rows = self.company_data.costs.as_ref()?;
        let mut counted_e7: i64 = 0;
        let mut has_unpriced = false;
        for row in rows {
            counted_e7 = counted_e7
                .saturating_add(row.cost_e7)
                .saturating_add(row.estimated_cost_e7);
            if row.unpriced_input_tokens > 0 || row.unpriced_output_tokens > 0 {
                has_unpriced = true;
            }
        }
        let budget = self
            .company_data
            .budgets
            .budgets
            .iter()
            .find(|b| b.scope == BudgetScope::Company);
        let amount = format_money_e7(counted_e7);
        let unpriced = if has_unpriced { ", some unpriced" } else { "" };
        Some(match budget {
            Some(b) => format!(
                "{amount} of {} this month{unpriced}",
                format_money_e7(b.limit_e7)
            ),
            None => format!("{amount} this month{unpriced}"),
        })
    }

    pub fn open_task_count(&self) -> Option<usize> {
        if !self.company_data.loaded {
            return None;
        }
        Some(
            self.company_data
                .tasks
                .iter()
                .filter(|t| !t.status.is_closed())
                .count(),
        )
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> KeyAction {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return KeyAction::Quit;
        }

        // A key still held after a switch of computer does nothing until another key.
        if self.computers.swallow_held(key.code) {
            return KeyAction::None;
        }
        if self.computers.picker.is_some() {
            return self.picker_key(key);
        }
        // A computer that is connecting or has a problem has no screens to act on.
        if self.computers.blocked() {
            return self.blocked_key(key);
        }

        // First company screen owns all input until a company exists (except `Ctrl+H` for
        // Standalone Chat and `Ctrl+K`/`Ctrl+S` for Dedicated Skills).
        if self.is_first_company() {
            if matches!(key.code, KeyCode::Char('h') | KeyCode::Char('H'))
                && key.modifiers.contains(KeyModifiers::CONTROL)
                && self.api_level >= crate::standalone_chat::STANDALONE_CHAT_API_LEVEL
            {
                self.screen = Screen::StandaloneChat;
                let calls = self.standalone_chat.ensure_loaded(self.api_level);
                return calls_action(calls.into_iter().map(Call::StandaloneChat).collect());
            }
            if matches!(
                key.code,
                KeyCode::Char('k') | KeyCode::Char('K') | KeyCode::Char('s') | KeyCode::Char('S')
            ) && key.modifiers.contains(KeyModifiers::CONTROL)
                && self.api_level >= crate::skills::PERSONAL_SKILLS_API_LEVEL
            {
                self.screen = Screen::Skills;
                let calls = self
                    .skills
                    .ensure_loaded(self.api_level, self.active_company_id.as_ref());
                return calls_action(calls.into_iter().map(Call::Skills).collect());
            }
            // Esc leaves a computer that has no company to this one, or opens the switcher.
            if key.code == KeyCode::Esc && self.computers.switcher_visible() {
                self.computers.open_picker();
                return KeyAction::None;
            }
            return match self
                .first_company
                .handle_key_with_templates(key, self.api_level)
            {
                FirstCompanyOutcome::CreateBlank(params) => KeyAction::CreateCompany(params),
                FirstCompanyOutcome::ImportTemplate(params) => KeyAction::ImportCompany(params),
                FirstCompanyOutcome::None => KeyAction::None,
            };
        }

        // New company overlay (from company picker `n`).
        if self.new_company_open {
            if key.code == KeyCode::Esc {
                self.new_company_open = false;
                self.new_company = FirstCompanyForm::default();
                return KeyAction::None;
            }
            return match self
                .new_company
                .handle_key_with_templates(key, self.api_level)
            {
                FirstCompanyOutcome::CreateBlank(params) => KeyAction::CreateCompany(params),
                FirstCompanyOutcome::ImportTemplate(params) => KeyAction::ImportCompany(params),
                FirstCompanyOutcome::None => KeyAction::None,
            };
        }

        // Pending slash default-change confirmation owns input until confirmed or cancelled.
        if let Some(maybe_call) = self.slash.on_confirm_key(key) {
            return match maybe_call {
                Some(call) => KeyAction::Calls(vec![Call::Slash(call)]),
                None => KeyAction::None,
            };
        }

        // Active modal dialog owns all input (except Ctrl-C above).
        if let Some(dialog) = self.dialog.as_mut() {
            let agents = self.company_data.agents.clone();
            return match dialog.handle_key(&agents, key) {
                DialogOutcome::None => KeyAction::None,
                DialogOutcome::Close => {
                    self.dialog = None;
                    KeyAction::None
                }
                DialogOutcome::DecideApproval(params) => KeyAction::DecideApproval(params),
                DialogOutcome::AcknowledgeFault(params) => {
                    self.hold_spending_key();
                    KeyAction::AcknowledgeFault(params)
                }
                DialogOutcome::SetBudget(params) => {
                    self.hold_spending_key();
                    KeyAction::SetBudget(params)
                }
                DialogOutcome::CreateTask(params) => KeyAction::CreateTask(params),
            };
        }

        // Help overlay intercepts everything except Esc / ? / q.
        if self.help_open {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Enter | KeyCode::Backspace => {
                    self.help_open = false;
                }
                KeyCode::Char('q') => return KeyAction::Quit,
                _ => {}
            }
            return KeyAction::None;
        }

        if let Some(popup) = self.home_notes_popup.as_mut() {
            match popup.key(key) {
                crate::updates::NotesPopupKey::Close => self.home_notes_popup = None,
                crate::updates::NotesPopupKey::Stay => {}
            }
            return KeyAction::None;
        }

        if self.attachments_overlay.open {
            let attachments = self.active_attachments().to_vec();
            let is_remote = self.computers.is_remote();
            if self
                .attachments_overlay
                .on_key(key, &attachments, is_remote)
            {
                return KeyAction::None;
            }
        }

        // Company switcher overlay.
        if self.company_picker_open {
            match key.code {
                KeyCode::Esc | KeyCode::Char('c') => self.company_picker_open = false,
                KeyCode::Char('j') | KeyCode::Down => {
                    if !self.companies.is_empty() {
                        self.company_picker_index =
                            (self.company_picker_index + 1) % self.companies.len();
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if !self.companies.is_empty() {
                        self.company_picker_index = self
                            .company_picker_index
                            .checked_sub(1)
                            .unwrap_or(self.companies.len() - 1);
                    }
                }
                KeyCode::Enter => {
                    self.company_picker_open = false;
                    if let Some(company) = self.companies.get(self.company_picker_index) {
                        let id = company.id.clone();
                        if self.active_company_id.as_ref() != Some(&id) {
                            return KeyAction::SwitchCompany(id);
                        }
                    }
                }
                KeyCode::Char('n') => {
                    self.company_picker_open = false;
                    self.new_company_open = true;
                    self.new_company = FirstCompanyForm {
                        templates: self.templates.clone(),
                        ..Default::default()
                    };
                }
                KeyCode::Char('q') => return KeyAction::Quit,
                _ => {}
            }
            return KeyAction::None;
        }

        // More menu overlay.
        if self.more_open {
            let items = self.visible_more_screens();
            match key.code {
                KeyCode::Esc | KeyCode::Char('m') => self.more_open = false,
                KeyCode::Char('j') | KeyCode::Down => {
                    if !items.is_empty() {
                        self.more_index = (self.more_index + 1) % items.len();
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if !items.is_empty() {
                        self.more_index = self.more_index.checked_sub(1).unwrap_or(items.len() - 1);
                    }
                }
                KeyCode::Enter => {
                    if let Some(&screen) = items.get(self.more_index) {
                        self.more_open = false;
                        return self.go_screen(screen);
                    }
                    self.more_open = false;
                }
                KeyCode::Char('q') => return KeyAction::Quit,
                code => {
                    if let Some(screen) = screen_for_shortcut(code, self.api_level) {
                        self.more_open = false;
                        return self.go_screen(screen);
                    }
                }
            }
            return KeyAction::None;
        }

        if self.screen == Screen::Tasks
            && let Some(action) = self.tasks_key(key)
        {
            return action;
        }
        if self.screen == Screen::Runs
            && let Some(action) = self.runs_key(key)
        {
            return action;
        }
        if self.screen == Screen::Approvals
            && let Some(action) = self.approvals_key(key)
        {
            return action;
        }
        if self.screen == Screen::Team
            && let Some(action) = self.team_key(key)
        {
            return action;
        }
        if self.screen == Screen::Projects
            && let Some(action) = self.projects_key(key)
        {
            return action;
        }
        if self.screen == Screen::Memory
            && let Some(action) = self.memory_key(key)
        {
            return action;
        }
        if self.screen == Screen::Spending
            && let Some(action) = self.spending_key(key)
        {
            return action;
        }
        if self.screen == Screen::Connectors
            && let Some(action) = self.connectors_key(key)
        {
            return action;
        }
        if self.screen == Screen::Activity
            && let Some(action) = self.activity_key(key)
        {
            return action;
        }
        if self.screen == Screen::Inbox
            && let Some(action) = self.inbox_key(key)
        {
            return action;
        }
        if self.screen == Screen::Assistants
            && let Some(action) = self.assistants_key(key)
        {
            return action;
        }
        if self.screen == Screen::StandaloneChat
            && let Some(action) = self.standalone_chat_key(key)
        {
            return action;
        }
        if self.screen == Screen::Skills
            && let Some(action) = self.skills_key(key)
        {
            return action;
        }
        if self.screen == Screen::Settings
            && let Some(action) = self.settings_key(key)
        {
            return action;
        }

        // Home-specific actions (M2). None of these send an RPC directly: every mutating
        // action opens a confirmation or form dialog first.
        if self.screen == Screen::Home {
            match key.code {
                KeyCode::Esc => {
                    self.status_notice = None;
                    return KeyAction::None;
                }
                KeyCode::Char('a') => {
                    self.open_approve_dialog();
                    return KeyAction::None;
                }
                KeyCode::Char('b') => {
                    self.open_budget_dialog();
                    return KeyAction::None;
                }
                KeyCode::Char('K') => {
                    self.open_acknowledge_dialog();
                    return KeyAction::None;
                }
                KeyCode::Char('n') => {
                    self.open_create_task_dialog(None);
                    return KeyAction::None;
                }
                KeyCode::Enter => {
                    return self.activate_selected_need();
                }
                KeyCode::Char('e') => {
                    self.show_all_needs = !self.show_all_needs;
                    self.clamp_selected_need();
                    return KeyAction::None;
                }
                KeyCode::Char('w') => {
                    if self.home_whats_new_visible()
                        && let Some(status) = self.settings.updates.data.as_ref()
                        && let Some(notes) = status.installed_notes.as_deref()
                        && !notes.is_empty()
                    {
                        let clean_ver = crate::memory_ui::clean(&status.running);
                        let title = if notes.len() > 1 {
                            format!("What's new through {clean_ver}")
                        } else {
                            format!("What's new in {clean_ver}")
                        };
                        self.home_notes_popup =
                            Some(crate::updates::NotesPopup::from_entries(title, notes));
                        return KeyAction::None;
                    }
                }
                KeyCode::Char('x') => {
                    if self.home_whats_new_visible()
                        && let Some(status) = self.settings.updates.data.as_ref()
                    {
                        if self.computers.is_remote() {
                            self.whats_new_dismissed_remote = Some(status.running.clone());
                            return KeyAction::None;
                        }
                        return KeyAction::Calls(vec![Call::Settings(
                            crate::settings::SettingsCall::Update(
                                crate::updates::UpdateCall::DismissNotes(status.running.clone()),
                            ),
                        )]);
                    }
                }
                KeyCode::Char('J') => {
                    self.scroll = self.scroll.saturating_add(1);
                    return KeyAction::None;
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    let count = self.visible_need_count();
                    if count > 0 && self.selected_need + 1 < count {
                        self.selected_need += 1;
                    } else {
                        self.scroll = self.scroll.saturating_add(1);
                    }
                    return KeyAction::None;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if self.scroll > 0 {
                        self.scroll = self.scroll.saturating_sub(1);
                    } else if self.selected_need > 0 {
                        self.selected_need -= 1;
                    } else if key.code == KeyCode::Char('k') && self.first_need_is_spend_fault() {
                        self.open_acknowledge_dialog();
                    }
                    return KeyAction::None;
                }
                _ => {}
            }
        }

        if self.viewing_log() {
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.nudge_scroll(1);
                    return KeyAction::None;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.nudge_scroll(-1);
                    return KeyAction::None;
                }
                KeyCode::PageDown => {
                    self.nudge_scroll(8);
                    return KeyAction::None;
                }
                KeyCode::PageUp => {
                    self.nudge_scroll(-8);
                    return KeyAction::None;
                }
                KeyCode::Home => {
                    self.tail_follow = false;
                    self.scroll = 0;
                    return KeyAction::None;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    self.scroll = self.scroll_rows.get();
                    self.tail_follow = self.is_live_log();
                    return KeyAction::None;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('q') => KeyAction::Quit,
            KeyCode::Char('?') => {
                self.help_open = true;
                KeyAction::None
            }
            KeyCode::Char('m') => {
                self.more_open = true;
                KeyAction::None
            }
            KeyCode::Char('c') => {
                if !self.companies.is_empty() {
                    self.company_picker_index = self
                        .active_company_id
                        .as_ref()
                        .and_then(|id| self.companies.iter().position(|c| &c.id == id))
                        .unwrap_or(0);
                    self.company_picker_open = true;
                }
                KeyAction::None
            }
            KeyCode::Char('C') => {
                self.computers.open_picker();
                KeyAction::None
            }
            KeyCode::Char('r') => KeyAction::Refresh,
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll = self.scroll.saturating_add(1);
                KeyAction::None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                KeyAction::None
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(8);
                KeyAction::None
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                KeyAction::None
            }
            KeyCode::Home => {
                self.scroll = 0;
                self.selected_need = 0;
                KeyAction::None
            }
            code => {
                if let Some(screen) = screen_for_shortcut(code, self.api_level) {
                    self.go_screen(screen)
                } else {
                    KeyAction::None
                }
            }
        }
    }

    fn visible_need_count(&self) -> usize {
        self.agents_state()
            .map(|res| visible_needs(&res.needs, self.show_all_needs).len())
            .unwrap_or(0)
    }

    fn first_need_is_spend_fault(&self) -> bool {
        self.agents_state()
            .is_some_and(|res| matches!(res.needs.first(), Some(NeedItem::SpendFault { .. })))
    }

    fn selected_visible_need(&self) -> Option<NeedItem> {
        let res = self.agents_state()?;
        let shown = visible_needs(&res.needs, self.show_all_needs);
        let idx = self.selected_need.min(shown.len().saturating_sub(1));
        shown.get(idx).cloned()
    }

    fn open_approve_for(&mut self, approval: Approval) {
        let Some(company_id) = self.active_company_id.clone() else {
            return;
        };
        let agent_name = self
            .company_data
            .agents
            .iter()
            .find(|a| a.id == approval.agent_id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "An agent".into());
        let task = approval
            .task_id
            .as_ref()
            .and_then(|tid| self.company_data.tasks.iter().find(|t| &t.id == tid));
        self.dialog = Some(Dialog::Approve(Box::new(ApproveDialog::new(
            company_id, approval, agent_name, task,
        ))));
    }

    fn open_approve_dialog(&mut self) {
        if let Some(NeedItem::Approval { approval }) = self.selected_visible_need() {
            self.open_approve_for(*approval);
            return;
        }
        let Some(res) = self.agents_state() else {
            return;
        };
        if let Some(NeedItem::Approval { approval }) = res
            .needs
            .into_iter()
            .find(|item| matches!(item, NeedItem::Approval { .. }))
        {
            self.open_approve_for(*approval);
        }
    }

    fn open_acknowledge_dialog(&mut self) {
        let Some(company_id) = self.active_company_id.clone() else {
            return;
        };
        let Some(res) = self.agents_state() else {
            return;
        };
        if let Some(NeedItem::SpendFault { fault }) = res
            .needs
            .into_iter()
            .find(|item| matches!(item, NeedItem::SpendFault { .. }))
        {
            self.dialog = Some(Dialog::AcknowledgeFault(AcknowledgeDialog::new(
                company_id, fault,
            )));
        }
    }

    /// Home's "Raise <team>'s budget": the same Raise budget form, for that team.
    fn open_team_budget(&mut self, team: &zerohead_core::Team, budget: &Budget) {
        let Some(company_id) = self.active_company_id.clone() else {
            return;
        };
        self.dialog = Some(Dialog::Budget(BudgetDialog::for_team(
            company_id,
            team,
            Some(budget),
        )));
    }

    fn open_budget_for(&mut self, scope: BudgetScope, agent: Option<&Agent>) {
        let Some(company_id) = self.active_company_id.clone() else {
            return;
        };
        let existing = match (scope, agent) {
            (BudgetScope::Company, _) => self
                .company_data
                .budgets
                .budgets
                .iter()
                .find(|b| b.scope == BudgetScope::Company),
            (BudgetScope::Agent, Some(a)) => self
                .company_data
                .budgets
                .budgets
                .iter()
                .find(|b| b.scope == BudgetScope::Agent && b.agent_id.as_ref() == Some(&a.id)),
            _ => None,
        };
        self.dialog = Some(Dialog::Budget(BudgetDialog::new(
            company_id, scope, agent, existing,
        )));
    }

    fn open_budget_dialog(&mut self) {
        match self.selected_visible_need() {
            Some(NeedItem::CompanyBudget { .. }) => {
                self.open_budget_for(BudgetScope::Company, None);
                return;
            }
            Some(NeedItem::HeldAgent { agent }) => {
                self.open_budget_for(BudgetScope::Agent, Some(&agent));
                return;
            }
            Some(NeedItem::HeldTeam { team, budget }) => {
                self.open_team_budget(&team, &budget);
                return;
            }
            _ => {}
        }
        let Some(res) = self.agents_state() else {
            return;
        };
        for item in res.needs {
            match item {
                NeedItem::CompanyBudget { .. } => {
                    self.open_budget_for(BudgetScope::Company, None);
                    return;
                }
                NeedItem::HeldAgent { agent } => {
                    self.open_budget_for(BudgetScope::Agent, Some(&agent));
                    return;
                }
                NeedItem::HeldTeam { team, budget } => {
                    self.open_team_budget(&team, &budget);
                    return;
                }
                _ => {}
            }
        }
    }

    fn open_create_task_dialog(&mut self, parent: Option<TaskId>) {
        self.open_create_task_dialog_with(parent, None);
    }

    fn open_create_task_dialog_with(&mut self, parent: Option<TaskId>, assignee: Option<&AgentId>) {
        let Some(company_id) = self.active_company_id.clone() else {
            return;
        };
        let parent_label = parent.as_ref().and_then(|id| {
            self.company_data
                .tasks
                .iter()
                .find(|task| &task.id == id)
                .map(|task| format!("#{} {}", task.number, task.title))
        });
        let mut dialog = TaskCreateDialog::new(
            company_id,
            &self.company_data.agents,
            &self.company_data.projects,
            self.company_data.projects_known,
            self.api_level,
        );
        if let Some(agent_id) = assignee {
            dialog.select_assignee(&self.company_data.agents, agent_id);
        }
        dialog.parent_task_id = parent;
        dialog.parent_label = parent_label;
        self.dialog = Some(Dialog::CreateTask(dialog));
    }

    fn tasks_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        if self.worktrees.is_open() {
            return Some(match self.worktrees.on_key(key, &company_id) {
                Some(rpc) => KeyAction::Calls(vec![browse::Call::Worktree(rpc)]),
                None => KeyAction::None,
            });
        }
        if self.browse.comment_armed
            && let Some(open_id) = self.browse.open_id.clone()
            && let Some(task) = self
                .company_data
                .tasks
                .iter()
                .find(|t| t.id.as_str() == open_id)
                .cloned()
        {
            if self.slash.busy {
                if key.code == KeyCode::Esc {
                    self.slash.invalidate();
                    self.browse.comment_submitting = false;
                } else {
                    return Some(KeyAction::None);
                }
            }
            if !self.browse.comment_submitting {
                let assignee = task
                    .assignee_agent_id
                    .as_ref()
                    .and_then(|id| self.company_data.agents.iter().find(|a| &a.id == id));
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
                    model_catalogs: &self.model_catalogs,
                    harnesses: self.harnesses.as_deref().unwrap_or(&[]),
                    companies: &self.companies,
                };
                match self.slash.on_composer_key(
                    key,
                    &self.browse.comment_draft,
                    &picker_ctx,
                    self.api_level,
                ) {
                    crate::slash::SlashKeyResult::Consumed => return Some(KeyAction::None),
                    crate::slash::SlashKeyResult::UpdateBuffer(next) => {
                        self.browse.comment_draft = next;
                        return Some(KeyAction::None);
                    }
                    crate::slash::SlashKeyResult::ExecuteNow(cmd) => {
                        self.browse.comment_draft = cmd.clone();
                        return Some(self.dispatch_task_comment_slash(&company_id, &task, cmd));
                    }
                    crate::slash::SlashKeyResult::PassThrough => {
                        if key.code == KeyCode::Enter {
                            let trimmed = self.browse.comment_draft.trim().to_owned();
                            if crate::slash::should_execute_slash(&trimmed, self.api_level) {
                                return Some(self.dispatch_task_comment_slash(
                                    &company_id,
                                    &task,
                                    trimmed,
                                ));
                            }
                        } else if key.code == KeyCode::Esc {
                            self.slash.reset_overlay();
                        } else {
                            self.slash.on_buffer_edited();
                        }
                    }
                }
            }
        }
        let comment_armed_before = self.browse.comment_armed;
        if self.browse.overlay.is_none()
            && !self.browse.comment_armed
            && !self.worktrees.is_open()
            && key.code == KeyCode::Char('v')
            && self.browse.open_id.is_some()
        {
            let count = self.active_attachments().len();
            if count > 0 {
                self.attachments_overlay.toggle(count);
                return Some(KeyAction::None);
            }
        }
        if self.browse.overlay.is_none()
            && !self.browse.comment_armed
            && self.api_level >= crate::worktrees::WORKTREES_API_LEVEL
            && let Some(open_id) = self.browse.open_id.as_deref()
            && let Some(task) = self
                .company_data
                .tasks
                .iter()
                .find(|t| t.id.as_str() == open_id && t.worktree.is_some())
                .cloned()
        {
            match key.code {
                KeyCode::Char('d') => {
                    if let Some(rpc) = self.worktrees.open_diff(&company_id, &task, self.api_level)
                    {
                        return Some(KeyAction::Calls(vec![browse::Call::Worktree(rpc)]));
                    }
                }
                KeyCode::Char('M') if self.worktrees.open_merge_confirm(&task, self.api_level) => {
                    return Some(KeyAction::None);
                }
                KeyCode::Char('X')
                    if self
                        .worktrees
                        .open_discard_confirm(&task, 0, 0, self.api_level) =>
                {
                    return Some(KeyAction::None);
                }
                _ => {}
            }
        }
        let open_before = self.browse.open_id.clone();
        let effect = {
            let view = browse::View {
                company_id: &company_id,
                api_level: self.api_level,
                connected: matches!(self.connection, ConnectionStatus::Connected),
                tasks: &self.company_data.tasks,
                runs: &self.company_data.runs,
                unseen_failed: &self.company_data.unseen_failed,
                approvals: &self.company_data.approvals,
                agents: &self.company_data.agents,
                projects: &self.company_data.projects,
                projects_known: self.company_data.projects_known,
                run_logs: &self.company_data.run_logs,
                teams: task_teams(self.api_level, &self.company_data),
                model_catalogs: &self.model_catalogs,
            };
            browse::on_key(&mut self.browse, key, &view)?
        };
        if self.browse.open_id != open_before {
            self.scroll = 0;
            self.scroll_rows.set(0);
            self.tail_follow = self.task_has_running_run();
            self.slash.invalidate();
        } else if comment_armed_before && !self.browse.comment_armed {
            self.slash.invalidate();
        }
        let mut catalog_calls = Vec::new();
        if !comment_armed_before
            && self.browse.comment_armed
            && let Some(open_id) = self.browse.open_id.as_deref()
            && let Some(task) = self
                .company_data
                .tasks
                .iter()
                .find(|t| t.id.as_str() == open_id)
        {
            let adapter = task
                .assignee_agent_id
                .as_ref()
                .and_then(|id| self.company_data.agents.iter().find(|a| &a.id == id))
                .map(|a| a.adapter);
            if let Some(call) = self.slash.ensure_catalog(
                crate::slash::CatalogKey {
                    surface: zerohead_core::SlashSurface::Tasks,
                    company_id: Some(company_id.clone()),
                    agent_id: task.assignee_agent_id.clone(),
                    chat_id: None,
                    adapter,
                },
                self.api_level,
            ) {
                catalog_calls.push(Call::Slash(call));
            }
        }
        Some(match effect {
            browse::Effect::Handled => calls_action(catalog_calls),
            browse::Effect::ClearNotice => {
                self.status_notice = None;
                calls_action(catalog_calls)
            }
            browse::Effect::Calls(mut calls) => {
                calls.extend(catalog_calls);
                if calls.is_empty() {
                    KeyAction::None
                } else {
                    KeyAction::Calls(calls)
                }
            }
            browse::Effect::Look(id) => {
                let action = self.go_screen(Screen::Approvals);
                self.follow.open_approval = Some(id.to_string());
                action
            }
            browse::Effect::OpenApprove(id) => {
                if let Some(approval) = self
                    .company_data
                    .approvals
                    .iter()
                    .find(|approval| approval.id == id)
                    .cloned()
                {
                    self.open_approve_for(approval);
                }
                KeyAction::None
            }
            browse::Effect::OpenCreate { parent } => {
                self.open_create_task_dialog(parent);
                KeyAction::None
            }
        })
    }

    fn activate_selected_need(&mut self) -> KeyAction {
        let Some(item) = self.selected_visible_need() else {
            return KeyAction::None;
        };
        match item {
            NeedItem::SpendFault { fault } => {
                if let Some(company_id) = self.active_company_id.clone() {
                    self.dialog = Some(Dialog::AcknowledgeFault(AcknowledgeDialog::new(
                        company_id, fault,
                    )));
                }
                KeyAction::None
            }
            NeedItem::CompanyBudget { .. } => {
                self.open_budget_for(BudgetScope::Company, None);
                KeyAction::None
            }
            NeedItem::HeldAgent { agent } => {
                self.open_budget_for(BudgetScope::Agent, Some(&agent));
                KeyAction::None
            }
            NeedItem::HeldTeam { team, budget } => {
                self.open_team_budget(&team, &budget);
                KeyAction::None
            }
            NeedItem::Approval { approval } => {
                self.open_approve_for(*approval);
                KeyAction::None
            }
            NeedItem::ToolNotConnected { .. } => {
                self.screen = Screen::Settings;
                self.scroll = 0;
                self.status_notice = None;
                let calls = self.settings_go(crate::settings::Section::Tools);
                calls_action(calls)
            }
            NeedItem::OpenRouterKeyMissing { .. } => {
                self.screen = Screen::Settings;
                self.scroll = 0;
                self.status_notice = None;
                let calls = self.settings_go(crate::settings::Section::OpenRouter);
                calls_action(calls)
            }
            NeedItem::ComposioExpired { connector } => self.open_connector_page(connector.id),
            NeedItem::TriggerHeld { trigger, .. } => self.open_connector_page(trigger.connector_id),
            NeedItem::TeamTask { task, .. } => {
                self.screen = Screen::Tasks;
                self.scroll = 0;
                self.status_notice = None;
                let Some(company_id) = self.active_company_id.clone() else {
                    return KeyAction::None;
                };
                let calls = {
                    let view = browse::View {
                        company_id: &company_id,
                        api_level: self.api_level,
                        connected: matches!(self.connection, ConnectionStatus::Connected),
                        tasks: &self.company_data.tasks,
                        runs: &self.company_data.runs,
                        unseen_failed: &self.company_data.unseen_failed,
                        approvals: &self.company_data.approvals,
                        agents: &self.company_data.agents,
                        projects: &self.company_data.projects,
                        projects_known: self.company_data.projects_known,
                        run_logs: &self.company_data.run_logs,
                        teams: task_teams(self.api_level, &self.company_data),
                        model_catalogs: &self.model_catalogs,
                    };
                    browse::open_task(&mut self.browse, &view, &task.id)
                };
                calls_action(calls)
            }
            NeedItem::Proposal { proposal } => {
                self.memory.open_proposals_tab(Some(&proposal.id));
                self.screen = Screen::Memory;
                self.scroll = 0;
                self.status_notice = None;
                KeyAction::None
            }
            NeedItem::FailedRun { run } => {
                self.screen = Screen::Runs;
                self.follow.open_run = Some(run.id.to_string());
                self.follow.raw = false;
                self.scroll = 0;
                self.scroll_rows.set(0);
                self.tail_follow = run.status == RunStatus::Running;
                self.status_notice = None;
                let Some(company_id) = self.active_company_id.clone() else {
                    return KeyAction::None;
                };
                let connected = matches!(self.connection, ConnectionStatus::Connected);
                let calls = {
                    let view = run_view(&company_id, self.api_level, connected, &self.company_data);
                    follow::open_run_calls(&mut self.browse, &view, &run)
                };
                calls_action(calls)
            }
        }
    }

    fn note_decided(&mut self, approval: Approval) {
        let id = approval.id.clone();
        self.company_data
            .approvals
            .retain(|existing| existing.id != id);
        let decided = self.company_data.decided.get_or_insert_with(Vec::new);
        if let Some(existing) = decided.iter_mut().find(|item| item.id == id) {
            *existing = approval;
        } else {
            decided.insert(0, approval);
        }
        if self.follow.open_approval.as_deref() == Some(id.as_str()) {
            self.follow.open_approval = None;
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
        }
    }

    fn note_unseen(&mut self, run: &Run) {
        if self.api_level >= SEEN_MARK_API_LEVEL {
            update_unseen_failed(&mut self.company_data.unseen_failed, run);
        } else {
            self.company_data
                .unseen_failed
                .retain(|existing| existing.id != run.id);
        }
    }

    fn viewing_log(&self) -> bool {
        match self.screen {
            Screen::Tasks => {
                self.browse.open_id.is_some()
                    && self.browse.overlay.is_none()
                    && !self.browse.comment_armed
            }
            Screen::Runs => self.follow.open_run.is_some() && self.follow.cancel.is_none(),
            Screen::Approvals => self.follow.open_approval.is_some(),
            Screen::Team => self.team.open_agent.is_some() && self.team.overlay.is_none(),
            Screen::Memory => self.memory.is_viewing_detail(),
            _ => false,
        }
    }

    fn is_live_log(&self) -> bool {
        match self.screen {
            Screen::Tasks => self.task_has_running_run(),
            Screen::Runs => self.open_run_is_running(),
            _ => false,
        }
    }

    fn nudge_scroll(&mut self, delta: i32) {
        let max = self.scroll_rows.get();
        let current = if self.tail_follow {
            max
        } else {
            self.scroll.min(max)
        };
        if delta < 0 {
            self.tail_follow = false;
            let step = u16::try_from(delta.unsigned_abs()).unwrap_or(u16::MAX);
            self.scroll = current.saturating_sub(step);
        } else {
            let step = u16::try_from(delta).unwrap_or(u16::MAX);
            let next = current.saturating_add(step).min(max);
            if next >= max && self.is_live_log() {
                self.tail_follow = true;
            }
            self.scroll = next;
        }
    }

    fn task_has_running_run(&self) -> bool {
        let Some(id) = self.browse.open_id.as_deref() else {
            return false;
        };
        self.company_data.runs.iter().any(|run| {
            run.task_id.as_ref().is_some_and(|task| task.as_str() == id)
                && run.status == RunStatus::Running
        })
    }

    fn open_run_is_running(&self) -> bool {
        let Some(id) = self.follow.open_run.as_deref() else {
            return false;
        };
        self.company_data
            .runs
            .iter()
            .chain(self.company_data.unseen_failed.iter())
            .any(|run| run.id.as_str() == id && run.status == RunStatus::Running)
    }

    fn go_screen(&mut self, screen: Screen) -> KeyAction {
        if self.screen == Screen::Runs && screen == Screen::Runs {
            follow::close_run(&mut self.follow, &mut self.browse);
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
            return KeyAction::None;
        }
        if self.screen == Screen::Approvals && screen == Screen::Approvals {
            self.follow.open_approval = None;
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
            return self.start_decided_load();
        }
        if self.screen == Screen::Team && screen == Screen::Team {
            self.team.close_agent();
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
            return KeyAction::None;
        }
        if self.screen == Screen::Memory && screen == Screen::Memory {
            self.memory.leave_subscreen();
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
            return KeyAction::None;
        }
        if self.screen == Screen::Connectors && screen == Screen::Connectors {
            self.connectors.leave();
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
            return KeyAction::None;
        }
        // Leaving a screen drops what was typed and not sent (a credential among it), and the
        // pairing code on show.
        if screen != Screen::Settings {
            self.settings.forget_secrets();
            self.settings.section = crate::settings::Section::Overview;
            self.settings.latch = None;
        }
        if screen == Screen::Settings && self.screen == Screen::Settings {
            let calls = self.settings_go(crate::settings::Section::Overview);
            self.scroll = 0;
            return calls_action(calls);
        }
        if screen != Screen::Connectors {
            self.connectors.overlay = None;
            self.connectors.latch = None;
            // A sign-in link is only on its app's page.
            self.connectors.app.forget_link();
        }
        if screen != Screen::Spending {
            self.spending.overlay = None;
            self.spending.held = false;
        }
        if screen != Screen::Memory {
            self.memory.leave_subscreen();
        }
        if screen != Screen::Tasks {
            browse::leave_task(&mut self.browse);
        }
        if screen != Screen::Runs {
            follow::close_run(&mut self.follow, &mut self.browse);
        }
        if screen != Screen::Approvals {
            self.follow.open_approval = None;
        }
        if screen != Screen::Team {
            self.team.close_agent();
        }
        if screen != Screen::Projects
            && matches!(
                self.team.overlay,
                Some(
                    crate::team::TeamOverlay::ProjectForm(_)
                        | crate::team::TeamOverlay::FolderPicker(_)
                )
            )
        {
            self.team.close_overlay();
        }
        if screen == Screen::Skills
            && !crate::skills::SkillsState::is_supported(
                self.api_level,
                self.active_company_id.is_some(),
            )
        {
            return KeyAction::None;
        }
        if self.screen != screen {
            self.status_notice = None;
            self.slash.invalidate();
        }
        self.screen = screen;
        self.scroll = 0;
        self.tail_follow = false;
        self.scroll_rows.set(0);
        if screen == Screen::Approvals {
            self.start_decided_load()
        } else {
            self.open_screen_calls(screen)
        }
    }

    /// Home's Composio lines: Connectors with that app's page open. Reads only.
    fn open_connector_page(&mut self, id: ConnectorId) -> KeyAction {
        let mut calls = match self.go_screen(Screen::Connectors) {
            KeyAction::Calls(calls) => calls,
            _ => Vec::new(),
        };
        let Some(company_id) = self.active_company_id.clone() else {
            return calls_action(calls);
        };
        let connector = self
            .connectors
            .list
            .iter()
            .flatten()
            .chain(&self.company_data.connectors)
            .find(|k| k.id == id)
            .cloned();
        let page = crate::composio_app::PageView {
            company_id: &company_id,
            api_level: self.api_level,
            composio: self.settings.composio.data.as_ref(),
        };
        let opened = self.connectors.open_page(&page, &id, connector.as_ref());
        calls.extend(opened.into_iter().map(|call| Call::Connectors {
            company_id: company_id.clone(),
            call,
        }));
        calls_action(calls)
    }

    fn start_decided_load(&mut self) -> KeyAction {
        if self.screen != Screen::Approvals || self.company_data.decided_loaded {
            return KeyAction::None;
        }
        if self.company_data.decided_failed || self.follow.approvals_inflight {
            return KeyAction::None;
        }
        let Some(company_id) = self.active_company_id.clone() else {
            return KeyAction::None;
        };
        self.follow.approvals_inflight = true;
        KeyAction::Calls(vec![follow::load_approvals(&company_id)])
    }

    fn runs_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let open_before = self.follow.open_run.clone();
        let connected = matches!(self.connection, ConnectionStatus::Connected);
        let effect = {
            let view = run_view(&company_id, self.api_level, connected, &self.company_data);
            follow::on_runs_key(&mut self.follow, &mut self.browse, key, &view)?
        };
        if self.follow.open_run != open_before {
            self.scroll = 0;
            self.scroll_rows.set(0);
            self.tail_follow = self.open_run_is_running();
        }
        Some(self.map_follow(effect))
    }

    fn approvals_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let open_before = self.follow.open_approval.clone();
        let connected = matches!(self.connection, ConnectionStatus::Connected);
        let effect = {
            let view = run_view(&company_id, self.api_level, connected, &self.company_data);
            follow::on_approvals_key(&mut self.follow, key, &view)?
        };
        if self.follow.open_approval != open_before {
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
        }
        Some(self.map_follow(effect))
    }

    fn map_follow(&mut self, effect: follow::Effect) -> KeyAction {
        match effect {
            follow::Effect::Handled => KeyAction::None,
            follow::Effect::ClearNotice => {
                self.status_notice = None;
                KeyAction::None
            }
            follow::Effect::Calls(calls) => calls_action(calls),
            follow::Effect::OpenApprove { id, reject } => {
                self.open_approve_id(&id, reject);
                KeyAction::None
            }
        }
    }

    fn team_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let open_before = self.team.open_agent.clone();
        let effect = {
            let view = crate::team::TeamView {
                company_id: &company_id,
                api_level: self.api_level,
                agents: &self.company_data.agents,
                projects: &self.company_data.projects,
                harnesses: self.harnesses.as_deref(),
                archived: &self.company_data.archived_agents,
                teams: &self.company_data.teams,
                tasks: &self.company_data.tasks,
                zone: Some(&self.local_zone),
                model_catalogs: Some(&self.model_catalogs),
                full_subagent_control_company: self.company_data.full_subagent_control_company,
                is_remote: self.computers.is_remote(),
            };
            crate::team::on_team_key(&mut self.team, key, &view)?
        };
        if self.team.open_agent != open_before {
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
        }
        Some(self.map_team(effect))
    }

    fn projects_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let effect = {
            let view = crate::team::TeamView {
                company_id: &company_id,
                api_level: self.api_level,
                agents: &self.company_data.agents,
                projects: &self.company_data.projects,
                harnesses: self.harnesses.as_deref(),
                archived: &self.company_data.archived_agents,
                teams: &self.company_data.teams,
                tasks: &self.company_data.tasks,
                zone: Some(&self.local_zone),
                model_catalogs: Some(&self.model_catalogs),
                full_subagent_control_company: self.company_data.full_subagent_control_company,
                is_remote: self.computers.is_remote(),
            };
            crate::team::on_projects_key(&mut self.team, key, &view)?
        };
        Some(self.map_team(effect))
    }

    fn memory_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let detail_before = self.memory.is_viewing_detail();
        let effect = {
            let view = crate::memory::MemoryView {
                company_id: &company_id,
                pages: &self.company_data.memory_pages,
                proposals: &self.company_data.proposals,
                agents: &self.company_data.agents,
                teams: if self.api_level >= crate::teams::TEAM_MEMORY_API_LEVEL {
                    &self.company_data.teams
                } else {
                    &[]
                },
                skills_supported: self.api_level >= crate::memory::SKILLS_API_LEVEL,
            };
            crate::memory::on_key(&mut self.memory, key, &view)?
        };
        if self.memory.is_viewing_detail() != detail_before {
            self.scroll = 0;
            self.tail_follow = false;
            self.scroll_rows.set(0);
        }
        Some(match effect {
            crate::memory::MemoryEffect::Handled => KeyAction::None,
            crate::memory::MemoryEffect::ClearNotice => {
                self.status_notice = None;
                KeyAction::None
            }
            crate::memory::MemoryEffect::Calls(calls) => calls_action(calls),
            crate::memory::MemoryEffect::Reload(calls) if calls.is_empty() => KeyAction::Refresh,
            crate::memory::MemoryEffect::Reload(calls) => KeyAction::ReloadWith(calls),
        })
    }

    /// A form that sent its call from Spending has closed or will close under a held Enter or
    /// Space; that key must not open the next thing on the screen underneath.
    fn hold_spending_key(&mut self) {
        if self.screen == Screen::Spending {
            self.spending.held = true;
        }
    }

    fn spending_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let effect = {
            let view = crate::spending::SpendView {
                company_id: &company_id,
                agents: &self.company_data.agents,
                teams: crate::spending::budget_teams(self.api_level, &self.company_data.teams),
                budgets: &self.company_data.budgets.budgets,
                fault: self.company_data.budgets.fault.as_ref(),
                now_ms: zerohead_core::now_ms(),
                api_level: self.api_level,
            };
            crate::spending::on_key(&mut self.spending, key, &view)?
        };
        let wrap = |calls: Vec<crate::spending::SpendCall>| -> Vec<Call> {
            calls
                .into_iter()
                .map(|call| Call::Spending {
                    company_id: company_id.clone(),
                    call,
                })
                .collect()
        };
        Some(match effect {
            crate::spending::SpendEffect::Handled => KeyAction::None,
            crate::spending::SpendEffect::Notice(message) => {
                self.status_notice = Some(message);
                KeyAction::None
            }
            crate::spending::SpendEffect::Calls(calls) => calls_action(wrap(calls)),
            crate::spending::SpendEffect::Reload(calls) if calls.is_empty() => KeyAction::Refresh,
            crate::spending::SpendEffect::Reload(calls) => KeyAction::ReloadWith(wrap(calls)),
            crate::spending::SpendEffect::OpenBudget(None) => {
                self.open_budget_for(BudgetScope::Company, None);
                KeyAction::None
            }
            crate::spending::SpendEffect::OpenTeamBudget(team_id) => {
                let team = self
                    .company_data
                    .teams
                    .iter()
                    .find(|t| t.id == team_id)
                    .cloned();
                if let (Some(team), Some(company_id)) = (team, self.active_company_id.clone()) {
                    let existing = self.company_data.budgets.budgets.iter().find(|b| {
                        b.scope == BudgetScope::Team && b.team_id.as_ref() == Some(&team.id)
                    });
                    self.dialog = Some(Dialog::Budget(BudgetDialog::for_team(
                        company_id, &team, existing,
                    )));
                }
                KeyAction::None
            }
            crate::spending::SpendEffect::OpenBudget(Some(agent_id)) => {
                let agent = self
                    .company_data
                    .agents
                    .iter()
                    .find(|a| a.id == agent_id)
                    .cloned();
                self.open_budget_for(BudgetScope::Agent, agent.as_ref());
                KeyAction::None
            }
            crate::spending::SpendEffect::Acknowledge => {
                if let Some(fault) = self.company_data.budgets.fault.clone() {
                    self.dialog = Some(Dialog::AcknowledgeFault(AcknowledgeDialog::new(
                        company_id, fault,
                    )));
                }
                KeyAction::None
            }
        })
    }

    fn connectors_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let effect = {
            let known = self.company_data.known_agents();
            let view = crate::connectors::ConnView {
                company_id: &company_id,
                agents: &self.company_data.agents,
                known: &known,
                api_level: self.api_level,
                composio: self.settings.composio.data.as_ref(),
                granular_connector_access: self.company_data.granular_connector_access_company,
                use_all_connectors: self.company_data.use_all_connectors_company,
            };
            crate::connectors::on_key(&mut self.connectors, key, &view)?
        };
        let wrap = |calls: Vec<crate::connectors::ConnCall>| -> Vec<Call> {
            calls
                .into_iter()
                .map(|call| Call::Connectors {
                    company_id: company_id.clone(),
                    call,
                })
                .collect()
        };
        Some(match effect {
            crate::connectors::ConnEffect::Handled => KeyAction::None,
            crate::connectors::ConnEffect::Notice(message) => {
                self.status_notice = Some(message);
                KeyAction::None
            }
            crate::connectors::ConnEffect::Calls(calls) => calls_action(wrap(calls)),
            crate::connectors::ConnEffect::Reload(calls) if calls.is_empty() => KeyAction::Refresh,
            crate::connectors::ConnEffect::Reload(calls) => KeyAction::ReloadWith(wrap(calls)),
            crate::connectors::ConnEffect::RetryComposioStatus => calls_action(
                self.settings
                    .composio_retry(self.api_level)
                    .map(Call::Settings)
                    .into_iter()
                    .collect(),
            ),
            crate::connectors::ConnEffect::OpenComposioSettings => {
                self.connectors.overlay = None;
                let mut calls = match self.go_screen(Screen::Settings) {
                    KeyAction::Calls(calls) => calls,
                    _ => Vec::new(),
                };
                calls.extend(self.settings_go(crate::settings::Section::Composio));
                calls_action(calls)
            }
        })
    }

    fn activity_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let effect = self.activity.on_key(key, &company_id)?;
        Some(match effect {
            crate::activity::ActivityEffect::Handled => KeyAction::None,
            crate::activity::ActivityEffect::Calls(calls) => calls_action(
                calls
                    .into_iter()
                    .map(|call| Call::Activity {
                        company_id: company_id.clone(),
                        call,
                    })
                    .collect(),
            ),
        })
    }

    fn inbox_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        let effect = self.inbox.on_key(key, &company_id, self.api_level)?;
        Some(match effect {
            crate::inbox::InboxEffect::Handled => KeyAction::None,
            crate::inbox::InboxEffect::Calls(calls) => calls_action(
                calls
                    .into_iter()
                    .map(|call| Call::Inbox {
                        company_id: company_id.clone(),
                        call,
                    })
                    .collect(),
            ),
        })
    }

    fn assistants_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let company_id = self.active_company_id.clone()?;
        if !self.assistants.is_capturing_text()
            && self.assistants.active_thread_id().is_some()
            && key.code == KeyCode::Char('v')
            && !self.assistants.attachments.is_empty()
        {
            self.attachments_overlay
                .toggle(self.assistants.attachments.len());
            return Some(KeyAction::None);
        }
        if let Some(mode) = self.assistants.compose.clone()
            && matches!(
                mode,
                crate::assistants::ComposeMode::NewChat { .. }
                    | crate::assistants::ComposeMode::Reply { .. }
            )
        {
            if self.slash.busy {
                if key.code == KeyCode::Esc {
                    self.slash.invalidate();
                    self.assistants.busy = false;
                } else {
                    return Some(KeyAction::None);
                }
            }
            if !self.assistants.busy {
                let active_agent = match &mode {
                    crate::assistants::ComposeMode::NewChat { agent_id, .. } => self
                        .company_data
                        .agents
                        .iter()
                        .find(|a| &a.id == agent_id)
                        .or_else(|| self.assistants.active_agent(&self.company_data.agents)),
                    _ => self.assistants.active_agent(&self.company_data.agents),
                };
                let active_model = active_agent.and_then(|a| {
                    a.adapter_config
                        .get("model")
                        .and_then(serde_json::Value::as_str)
                });
                let picker_ctx = crate::slash::PickerContext {
                    adapter: active_agent.map(|a| a.adapter),
                    active_model,
                    model_catalogs: &self.model_catalogs,
                    harnesses: self.harnesses.as_deref().unwrap_or(&[]),
                    companies: &self.companies,
                };
                let draft_text = match &mode {
                    crate::assistants::ComposeMode::NewChat { draft, .. }
                    | crate::assistants::ComposeMode::Reply { draft, .. } => draft.as_str(),
                    crate::assistants::ComposeMode::Promote { .. } => "",
                };
                match self
                    .slash
                    .on_composer_key(key, draft_text, &picker_ctx, self.api_level)
                {
                    crate::slash::SlashKeyResult::Consumed => return Some(KeyAction::None),
                    crate::slash::SlashKeyResult::UpdateBuffer(next) => {
                        if let Some(
                            crate::assistants::ComposeMode::NewChat { draft, .. }
                            | crate::assistants::ComposeMode::Reply { draft, .. },
                        ) = self.assistants.compose.as_mut()
                        {
                            *draft = next;
                        }
                        return Some(KeyAction::None);
                    }
                    crate::slash::SlashKeyResult::ExecuteNow(cmd) => {
                        if let Some(
                            crate::assistants::ComposeMode::NewChat { draft, .. }
                            | crate::assistants::ComposeMode::Reply { draft, .. },
                        ) = self.assistants.compose.as_mut()
                        {
                            *draft = cmd.clone();
                        }
                        let agent_id = active_agent.map(|a| a.id.clone());
                        return Some(self.dispatch_assistant_slash(
                            &company_id,
                            &mode,
                            agent_id,
                            cmd,
                        ));
                    }
                    crate::slash::SlashKeyResult::PassThrough => {
                        if key.code == KeyCode::Enter {
                            let trimmed = draft_text.trim().to_owned();
                            if crate::slash::should_execute_slash(&trimmed, self.api_level) {
                                let agent_id = active_agent.map(|a| a.id.clone());
                                return Some(self.dispatch_assistant_slash(
                                    &company_id,
                                    &mode,
                                    agent_id,
                                    trimmed,
                                ));
                            }
                        } else if key.code == KeyCode::Esc {
                            self.slash.reset_overlay();
                        } else {
                            self.slash.on_buffer_edited();
                        }
                    }
                }
            }
        }
        let was_composing = self.assistants.compose.is_some();
        let thread_before = self.assistants.active_thread_id().cloned();
        let agent_before = self.assistants.selected_agent_idx;
        let effect =
            self.assistants
                .on_key(key, &company_id, &self.company_data.agents, self.api_level)?;
        if thread_before != self.assistants.active_thread_id().cloned()
            || agent_before != self.assistants.selected_agent_idx
            || (was_composing && self.assistants.compose.is_none())
        {
            self.slash.invalidate();
        }
        let mut extra_calls = Vec::new();
        if !was_composing
            && let Some(
                crate::assistants::ComposeMode::NewChat { .. }
                | crate::assistants::ComposeMode::Reply { .. },
            ) = &self.assistants.compose
            && let Some(agent) = self.assistants.active_agent(&self.company_data.agents)
            && let Some(call) = self.slash.ensure_catalog(
                crate::slash::CatalogKey {
                    surface: zerohead_core::SlashSurface::Assistants,
                    company_id: Some(company_id.clone()),
                    agent_id: Some(agent.id.clone()),
                    chat_id: None,
                    adapter: Some(agent.adapter),
                },
                self.api_level,
            )
        {
            extra_calls.push(Call::Slash(call));
        }
        Some(match effect {
            crate::assistants::AssistantsEffect::Handled => calls_action(extra_calls),
            crate::assistants::AssistantsEffect::Calls(calls) => {
                let mut mapped: Vec<Call> = calls
                    .into_iter()
                    .map(|call| Call::Assistants {
                        company_id: company_id.clone(),
                        call,
                    })
                    .collect();
                mapped.extend(extra_calls);
                calls_action(mapped)
            }
        })
    }

    /// Returns the attachment list for whichever detail/chat view is currently active.
    pub fn active_attachments(&self) -> &[zerohead_core::Attachment] {
        match self.screen {
            Screen::Tasks => self
                .browse
                .open_id
                .as_deref()
                .and_then(|id| self.browse.attachments.get(id))
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            Screen::Assistants if self.assistants.active_thread_id().is_some() => {
                &self.assistants.attachments
            }
            Screen::StandaloneChat
                if matches!(
                    self.standalone_chat.view,
                    crate::standalone_chat::StandaloneChatView::Chat { .. }
                ) =>
            {
                &self.standalone_chat.attachments
            }
            _ => &[],
        }
    }

    pub fn visible_more_screens(&self) -> Vec<Screen> {
        Screen::MORE
            .iter()
            .copied()
            .filter(|screen| match screen {
                Screen::StandaloneChat => {
                    self.api_level >= crate::standalone_chat::STANDALONE_CHAT_API_LEVEL
                }
                Screen::Skills => crate::skills::SkillsState::is_supported(
                    self.api_level,
                    self.active_company_id.is_some(),
                ),
                _ => true,
            })
            .collect()
    }

    fn standalone_chat_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        if matches!(
            self.standalone_chat.view,
            crate::standalone_chat::StandaloneChatView::Chat { .. }
        ) && key.code == KeyCode::Char('v')
            && !self.standalone_chat.attachments.is_empty()
        {
            self.attachments_overlay
                .toggle(self.standalone_chat.attachments.len());
            return Some(KeyAction::None);
        }
        if let crate::standalone_chat::StandaloneChatView::Compose {
            chat_id,
            adapter,
            model,
            effort,
            company_id,
            buffer,
        } = self.standalone_chat.view.clone()
        {
            if self.slash.busy {
                if key.code == KeyCode::Esc {
                    self.slash.invalidate();
                } else {
                    return Some(KeyAction::None);
                }
            } else {
                let active_model = if chat_id.is_some() {
                    self.standalone_chat
                        .active_chat
                        .as_ref()
                        .and_then(|c| c.model.as_deref())
                } else {
                    model.as_deref()
                };
                let picker_ctx = crate::slash::PickerContext {
                    adapter: Some(adapter),
                    active_model,
                    model_catalogs: &self.model_catalogs,
                    harnesses: self.harnesses.as_deref().unwrap_or(&[]),
                    companies: &self.companies,
                };
                match self
                    .slash
                    .on_composer_key(key, &buffer, &picker_ctx, self.api_level)
                {
                    crate::slash::SlashKeyResult::Consumed => return Some(KeyAction::None),
                    crate::slash::SlashKeyResult::UpdateBuffer(next) => {
                        self.standalone_chat.view =
                            crate::standalone_chat::StandaloneChatView::Compose {
                                chat_id,
                                adapter,
                                model,
                                effort,
                                company_id,
                                buffer: next,
                            };
                        return Some(KeyAction::None);
                    }
                    crate::slash::SlashKeyResult::ExecuteNow(cmd) => {
                        return Some(self.submit_standalone_chat_slash(
                            chat_id, adapter, model, effort, company_id, cmd,
                        ));
                    }
                    crate::slash::SlashKeyResult::PassThrough => {
                        if key.code == KeyCode::Enter {
                            let trimmed = buffer.trim().to_owned();
                            if !trimmed.is_empty()
                                && crate::slash::should_execute_slash(&trimmed, self.api_level)
                            {
                                return Some(self.submit_standalone_chat_slash(
                                    chat_id, adapter, model, effort, company_id, trimmed,
                                ));
                            }
                        } else if key.code == KeyCode::Esc {
                            self.slash.reset_overlay();
                        } else {
                            self.slash.on_buffer_edited();
                        }
                    }
                }
            }
        }
        let was_compose = matches!(
            self.standalone_chat.view,
            crate::standalone_chat::StandaloneChatView::Compose { .. }
        );
        let chat_before = self
            .standalone_chat
            .active_chat
            .as_ref()
            .map(|c| c.id.clone());
        let connected = crate::standalone_chat::connected_chat_adapters(self);
        let effect = self.standalone_chat.on_key(
            key,
            &self.companies,
            &connected,
            &self.model_catalogs,
            self.api_level,
        )?;
        let chat_after = self
            .standalone_chat
            .active_chat
            .as_ref()
            .map(|c| c.id.clone());
        let now_compose = matches!(
            self.standalone_chat.view,
            crate::standalone_chat::StandaloneChatView::Compose { .. }
        );
        if chat_before != chat_after || (was_compose && !now_compose) {
            self.slash.invalidate();
        }
        let mut extra_calls = Vec::new();
        if !was_compose
            && let crate::standalone_chat::StandaloneChatView::Compose {
                chat_id,
                adapter,
                company_id,
                ..
            } = &self.standalone_chat.view
            && let Some(call) = self.slash.ensure_catalog(
                crate::slash::CatalogKey {
                    surface: zerohead_core::SlashSurface::Chat,
                    company_id: company_id.clone(),
                    agent_id: None,
                    chat_id: chat_id.clone(),
                    adapter: Some(*adapter),
                },
                self.api_level,
            )
        {
            extra_calls.push(Call::Slash(call));
        }
        Some(match effect {
            crate::standalone_chat::StandaloneChatEffect::Handled => calls_action(extra_calls),
            crate::standalone_chat::StandaloneChatEffect::Calls(calls) => {
                let mut mapped: Vec<Call> = calls.into_iter().map(Call::StandaloneChat).collect();
                mapped.extend(extra_calls);
                calls_action(mapped)
            }
        })
    }

    fn skills_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let ctx = crate::skills::SkillsViewCtx {
            api_level: self.api_level,
            is_remote: self.computers.is_remote(),
            company_id: self.active_company_id.as_ref(),
            teams: &self.company_data.teams,
            harnesses: self.harnesses.as_deref().unwrap_or(&[]),
        };
        let effect = self.skills.on_key(key, &ctx)?;
        Some(match effect {
            crate::skills::SkillsEffect::Handled => KeyAction::None,
            crate::skills::SkillsEffect::Calls(calls) => {
                calls_action(calls.into_iter().map(Call::Skills).collect())
            }
        })
    }

    /// Submits a slash command from Standalone Chat Compose, routing `/compact`/`/compress` on
    /// existing chats directly through `standalone_chat.send` (so the ordered user+assistant pair
    /// is returned directly), handling pre-chat draft controls locally, and forwarding everything
    /// else to `slash.execute`.
    fn submit_standalone_chat_slash(
        &mut self,
        chat_id: Option<zerohead_core::StandaloneChatId>,
        adapter: AdapterKind,
        model: Option<String>,
        effort: Option<zerohead_core::harness::EffortLevel>,
        company_id: Option<CompanyId>,
        input: String,
    ) -> KeyAction {
        if self.api_level < crate::slash::SLASH_DISPATCH_API_LEVEL || self.slash.busy {
            return KeyAction::None;
        }
        // Compaction on an existing chat needs the ordered user + assistant pair returned by send.
        if let Some(id) = chat_id.clone()
            && crate::slash::is_compact_command(&input)
        {
            self.slash.reset_overlay();
            self.standalone_chat.error = None;
            self.standalone_chat.notice = None;
            self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Chat {
                chat_id: id.clone(),
                scroll: 0,
                follow_tail: true,
            };
            return KeyAction::Calls(vec![Call::StandaloneChat(
                crate::standalone_chat::StandaloneChatCall::Send(
                    zerohead_core::StandaloneChatSendParams {
                        chat_id: id,
                        content: input,
                    },
                ),
            )]);
        }
        // Pre-chat draft control commands update the new-chat draft locally (matching web's
        // StandaloneChatPage), never inheriting stale company context or hitting `slash.execute`
        // without an adapter.
        if chat_id.is_none()
            && let Some(action) = self.handle_new_chat_draft_slash(
                adapter,
                model.clone(),
                effort,
                company_id.clone(),
                &input,
            )
        {
            return action;
        }
        self.dispatch_standalone_chat_slash(chat_id, adapter, model, effort, company_id, input)
    }

    fn handle_new_chat_draft_slash(
        &mut self,
        adapter: AdapterKind,
        model: Option<String>,
        effort: Option<zerohead_core::harness::EffortLevel>,
        company_id: Option<CompanyId>,
        input: &str,
    ) -> Option<KeyAction> {
        let trimmed = input.trim();
        let body = trimmed.strip_prefix('/')?;
        let mut parts = body.splitn(2, char::is_whitespace);
        let cmd = parts.next()?.to_ascii_lowercase();
        let arg = parts.next().map(str::trim).unwrap_or("");

        match cmd.as_str() {
            "skills" | "help" if arg.is_empty() => {
                if crate::skills::SkillsState::is_supported(
                    self.api_level,
                    self.active_company_id.is_some(),
                ) {
                    self.slash.invalidate();
                    self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::List;
                    self.screen = Screen::Skills;
                    let calls = self
                        .skills
                        .ensure_loaded(self.api_level, self.active_company_id.as_ref());
                    return Some(calls_action(calls.into_iter().map(Call::Skills).collect()));
                }
                self.standalone_chat.notice =
                    Some("Type a message to start a new chat, or use /model, /effort, /harness, /company.".into());
                self.standalone_chat.error = None;
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "mode" => {
                self.standalone_chat.notice =
                    Some("Standalone Chat always runs read-only and sandboxed.".into());
                self.standalone_chat.error = None;
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "new" => {
                self.standalone_chat.notice = Some("Already composing a new chat.".into());
                self.standalone_chat.error = None;
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "compact" | "compress" | "cost" | "stop" => {
                self.standalone_chat.notice =
                    Some("Send a message to start this chat before running that command.".into());
                self.standalone_chat.error = None;
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "model" | "m" => {
                self.standalone_chat.error = None;
                let mut next_model = model;
                let mut next_effort = effort;
                if arg.is_empty() {
                    let current = next_model.as_deref().unwrap_or("default");
                    self.standalone_chat.notice = Some(format!(
                        "New chat model ({}): {current}",
                        zerohead_core::enum_str(&adapter)
                    ));
                } else if matches!(
                    arg.to_ascii_lowercase().as_str(),
                    "default" | "auto" | "none" | "clear"
                ) {
                    next_model = None;
                    next_effort = None;
                    self.standalone_chat.notice = Some("New chat model reset to default.".into());
                } else {
                    let mut catalog = self.model_catalogs.harness_catalog(adapter).models;
                    if matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode) {
                        for m in self.model_catalogs.openrouter_models() {
                            if !catalog.iter().any(|x| x.id == m.id) {
                                catalog.push(m);
                            }
                        }
                    }
                    let resolved = crate::models::resolve_model(&catalog, arg);
                    let chosen = if let Some((opt, _)) = resolved {
                        if let Some(eff) = next_effort
                            && !opt.effort_levels.is_empty()
                            && !opt.effort_levels.contains(&eff)
                        {
                            next_effort = None;
                        }
                        Some(opt.id.clone())
                    } else if matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode)
                        || catalog.is_empty()
                    {
                        Some(arg.to_owned())
                    } else {
                        self.standalone_chat.error = Some(format!(
                            "Model `{arg}` is not available for {}.",
                            zerohead_core::enum_str(&adapter)
                        ));
                        None
                    };
                    if let Some(chosen) = chosen {
                        next_model = Some(chosen.clone());
                        self.standalone_chat.notice =
                            Some(format!("New chat model set to {chosen}."));
                    }
                }
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model: next_model,
                    effort: next_effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "effort" | "thinking" => {
                self.standalone_chat.error = None;
                let mut next_effort = effort;
                if arg.is_empty() {
                    let current = next_effort
                        .map(crate::models::effort_label)
                        .unwrap_or("default");
                    self.standalone_chat.notice = Some(format!("New chat effort: {current}"));
                } else if matches!(
                    arg.to_ascii_lowercase().as_str(),
                    "default" | "auto" | "none" | "clear"
                ) {
                    next_effort = None;
                    self.standalone_chat.notice = Some("New chat effort reset to default.".into());
                } else if let Some(level) =
                    zerohead_core::harness::EffortLevel::from_name(&arg.to_ascii_lowercase())
                {
                    let mut catalog = self.model_catalogs.harness_catalog(adapter).models;
                    if matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode) {
                        for m in self.model_catalogs.openrouter_models() {
                            if !catalog.iter().any(|x| x.id == m.id) {
                                catalog.push(m);
                            }
                        }
                    }
                    let allowed = model
                        .as_deref()
                        .and_then(|m| crate::models::resolve_model(&catalog, m))
                        .map(|(opt, _)| opt.effort_levels.as_slice())
                        .filter(|levels| !levels.is_empty());
                    if let Some(levels) = allowed
                        && !levels.contains(&level)
                    {
                        self.standalone_chat.error = Some(format!(
                            "Effort `{}` is not supported by the selected model.",
                            level.as_str()
                        ));
                    } else {
                        next_effort = Some(level);
                        self.standalone_chat.notice =
                            Some(format!("New chat effort set to {}.", level.as_str()));
                    }
                } else {
                    self.standalone_chat.error = Some(format!(
                        "Unknown effort `{arg}`. Choose low, medium, high, xhigh, or max."
                    ));
                }
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort: next_effort,
                    company_id,
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                Some(KeyAction::None)
            }
            "harness" | "adapter" => {
                self.standalone_chat.error = None;
                let connected = crate::standalone_chat::connected_chat_adapters(self);
                let mut next_adapter = adapter;
                let mut next_model = model;
                let mut next_effort = effort;
                let mut reload_catalog = false;
                if arg.is_empty() {
                    let list = connected
                        .iter()
                        .map(zerohead_core::enum_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.standalone_chat.notice = Some(format!(
                        "New chat harness: {} (connected: {})",
                        zerohead_core::enum_str(&adapter),
                        if list.is_empty() { "none" } else { &list }
                    ));
                } else if let Some(found) = connected
                    .iter()
                    .copied()
                    .find(|a| zerohead_core::enum_str(a).eq_ignore_ascii_case(arg))
                {
                    if found != next_adapter {
                        next_adapter = found;
                        next_model = None;
                        next_effort = None;
                        reload_catalog = true;
                    }
                    self.standalone_chat.notice = Some(format!(
                        "New chat harness set to {}.",
                        zerohead_core::enum_str(&found)
                    ));
                } else {
                    self.standalone_chat.error = Some(format!("Harness `{arg}` is not connected."));
                }
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter: next_adapter,
                    model: next_model,
                    effort: next_effort,
                    company_id: company_id.clone(),
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                if reload_catalog {
                    self.slash.invalidate_catalog();
                    if let Some(call) = self.slash.ensure_catalog(
                        crate::slash::CatalogKey {
                            surface: zerohead_core::SlashSurface::Chat,
                            company_id,
                            agent_id: None,
                            chat_id: None,
                            adapter: Some(next_adapter),
                        },
                        self.api_level,
                    ) {
                        return Some(KeyAction::Calls(vec![Call::Slash(call)]));
                    }
                }
                Some(KeyAction::None)
            }
            "company" => {
                self.standalone_chat.error = None;
                let mut next_company = company_id;
                let mut reload_catalog = false;
                if arg.is_empty() {
                    let current = next_company
                        .as_ref()
                        .and_then(|id| self.companies.iter().find(|c| &c.id == id))
                        .map(|c| c.name.as_str())
                        .unwrap_or("Independent (no company)");
                    self.standalone_chat.notice =
                        Some(format!("New chat company context: {current}"));
                } else if matches!(
                    arg.to_ascii_lowercase().as_str(),
                    "off" | "none" | "independent"
                ) {
                    if next_company.is_some() {
                        next_company = None;
                        reload_catalog = true;
                    }
                    self.standalone_chat.notice =
                        Some("New chat company context cleared (independent).".into());
                } else {
                    let matches: Vec<_> = self
                        .companies
                        .iter()
                        .filter(|c| {
                            c.name.eq_ignore_ascii_case(arg)
                                || c.id.as_str().eq_ignore_ascii_case(arg)
                        })
                        .collect();
                    if matches.len() == 1 {
                        let chosen = matches[0];
                        if next_company.as_ref() != Some(&chosen.id) {
                            next_company = Some(chosen.id.clone());
                            reload_catalog = true;
                        }
                        self.standalone_chat.notice =
                            Some(format!("New chat company context set to {}.", chosen.name));
                    } else if matches.is_empty() {
                        self.standalone_chat.error =
                            Some(format!("No company named `{arg}` found."));
                    } else {
                        self.standalone_chat.error = Some(format!(
                            "Multiple companies match `{arg}`; use a unique name."
                        ));
                    }
                }
                self.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id: None,
                    adapter,
                    model,
                    effort,
                    company_id: next_company.clone(),
                    buffer: String::new(),
                };
                self.slash.reset_overlay();
                if reload_catalog {
                    self.slash.invalidate_catalog();
                    if let Some(call) = self.slash.ensure_catalog(
                        crate::slash::CatalogKey {
                            surface: zerohead_core::SlashSurface::Chat,
                            company_id: next_company,
                            agent_id: None,
                            chat_id: None,
                            adapter: Some(adapter),
                        },
                        self.api_level,
                    ) {
                        return Some(KeyAction::Calls(vec![Call::Slash(call)]));
                    }
                }
                Some(KeyAction::None)
            }
            _ => None,
        }
    }

    fn dispatch_standalone_chat_slash(
        &mut self,
        chat_id: Option<zerohead_core::StandaloneChatId>,
        adapter: AdapterKind,
        model: Option<String>,
        effort: Option<zerohead_core::harness::EffortLevel>,
        company_id: Option<CompanyId>,
        input: String,
    ) -> KeyAction {
        if self.api_level < crate::slash::SLASH_DISPATCH_API_LEVEL || self.slash.busy {
            return KeyAction::None;
        }
        let resolved_company_id = if chat_id.is_some() {
            self.standalone_chat
                .active_chat
                .as_ref()
                .and_then(|c| c.company_id.clone())
        } else {
            company_id.clone()
        };
        let params = zerohead_core::SlashExecuteParams {
            surface: zerohead_core::SlashSurface::Chat,
            input,
            company_id: resolved_company_id.clone(),
            agent_id: None,
            task_id: None,
            chat_id: chat_id.clone(),
            confirm_agent_update: None,
        };
        let request_gen = self.slash.next_request_gen();
        self.slash.busy = true;
        KeyAction::Calls(vec![Call::Slash(crate::slash::SlashCall::Execute {
            request_gen,
            target: crate::slash::SlashTarget::StandaloneChat {
                chat_id,
                adapter,
                model,
                effort,
                company_id: resolved_company_id,
            },
            params,
        })])
    }

    fn dispatch_assistant_slash(
        &mut self,
        company_id: &CompanyId,
        mode: &crate::assistants::ComposeMode,
        fallback_agent_id: Option<AgentId>,
        input: String,
    ) -> KeyAction {
        if self.api_level < crate::slash::SLASH_DISPATCH_API_LEVEL || self.slash.busy {
            return KeyAction::None;
        }
        let (target, agent_id, task_id) = match mode {
            crate::assistants::ComposeMode::NewChat { agent_id, .. } => (
                crate::slash::SlashTarget::AssistantNewChat {
                    company_id: company_id.clone(),
                    agent_id: agent_id.clone(),
                },
                Some(agent_id.clone()),
                None,
            ),
            crate::assistants::ComposeMode::Reply { thread_id, .. } => {
                let Some(aid) = fallback_agent_id else {
                    return KeyAction::None;
                };
                (
                    crate::slash::SlashTarget::AssistantReply {
                        company_id: company_id.clone(),
                        agent_id: aid.clone(),
                        thread_id: thread_id.clone(),
                    },
                    Some(aid),
                    Some(thread_id.clone()),
                )
            }
            crate::assistants::ComposeMode::Promote { .. } => return KeyAction::None,
        };
        let params = zerohead_core::SlashExecuteParams {
            surface: zerohead_core::SlashSurface::Assistants,
            input,
            company_id: Some(company_id.clone()),
            agent_id,
            task_id,
            chat_id: None,
            confirm_agent_update: None,
        };
        let request_gen = self.slash.next_request_gen();
        self.assistants.busy = true;
        self.slash.busy = true;
        KeyAction::Calls(vec![Call::Slash(crate::slash::SlashCall::Execute {
            request_gen,
            target,
            params,
        })])
    }

    fn dispatch_task_comment_slash(
        &mut self,
        company_id: &CompanyId,
        task: &Task,
        input: String,
    ) -> KeyAction {
        if self.api_level < crate::slash::SLASH_DISPATCH_API_LEVEL || self.slash.busy {
            return KeyAction::None;
        }
        let has_live_assignee = task.assignee_agent_id.as_ref().is_some_and(|id| {
            self.company_data.agents.iter().any(|agent| {
                &agent.id == id && agent.archived_at.is_none() && agent.deleted_at.is_none()
            })
        });
        let reopen = task.status == zerohead_core::TaskStatus::Done && has_live_assignee;
        let params = zerohead_core::SlashExecuteParams {
            surface: zerohead_core::SlashSurface::Tasks,
            input,
            company_id: Some(company_id.clone()),
            agent_id: task.assignee_agent_id.clone(),
            task_id: Some(task.id.clone()),
            chat_id: None,
            confirm_agent_update: None,
        };
        let request_gen = self.slash.next_request_gen();
        self.browse.comment_error = None;
        self.browse.comment_submitting = true;
        self.browse.comment_held = true;
        self.slash.busy = true;
        KeyAction::Calls(vec![Call::Slash(crate::slash::SlashCall::Execute {
            request_gen,
            target: crate::slash::SlashTarget::TaskComment {
                company_id: company_id.clone(),
                task_id: task.id.clone(),
                reopen,
            },
            params,
        })])
    }

    fn slash_target_matches_context(&self, target: &crate::slash::SlashTarget) -> bool {
        match target {
            crate::slash::SlashTarget::StandaloneChat { chat_id, .. } => {
                if self.screen != Screen::StandaloneChat {
                    return false;
                }
                match chat_id {
                    Some(id) => self
                        .standalone_chat
                        .active_chat
                        .as_ref()
                        .is_some_and(|c| &c.id == id),
                    None => matches!(
                        self.standalone_chat.view,
                        crate::standalone_chat::StandaloneChatView::Compose { chat_id: None, .. }
                    ),
                }
            }
            crate::slash::SlashTarget::AssistantNewChat {
                company_id,
                agent_id,
            } => {
                self.screen == Screen::Assistants
                    && self.active_company_id.as_ref() == Some(company_id)
                    && self
                        .assistants
                        .active_agent(&self.company_data.agents)
                        .is_some_and(|a| &a.id == agent_id)
            }
            crate::slash::SlashTarget::AssistantReply {
                company_id,
                thread_id,
                ..
            } => {
                self.screen == Screen::Assistants
                    && self.active_company_id.as_ref() == Some(company_id)
                    && self.assistants.active_thread_id() == Some(thread_id)
            }
            crate::slash::SlashTarget::TaskComment {
                company_id,
                task_id,
                ..
            } => {
                self.screen == Screen::Tasks
                    && self.active_company_id.as_ref() == Some(company_id)
                    && self.browse.open_id.as_deref() == Some(task_id.as_str())
            }
        }
    }

    fn apply_slash_result(&mut self, result: crate::slash::SlashResult) -> ActionPostEffect {
        match result {
            crate::slash::SlashResult::CatalogLoaded { key, result } => {
                self.slash.apply_catalog(&key, result);
                ActionPostEffect::None
            }
            crate::slash::SlashResult::Executed {
                request_gen,
                target,
                original_input,
                result,
            } => {
                if request_gen != self.slash.request_gen {
                    return ActionPostEffect::None;
                }
                self.slash.busy = false;
                if !self.slash_target_matches_context(&target) {
                    self.slash.clear_confirm();
                    return ActionPostEffect::None;
                }
                match result {
                    Err(err) => {
                        if let Some(confirm) = self.slash.pending_confirm.as_mut() {
                            confirm.fail(&err);
                        } else {
                            match &target {
                                crate::slash::SlashTarget::StandaloneChat { .. } => {
                                    self.standalone_chat.error = Some(err);
                                }
                                crate::slash::SlashTarget::AssistantNewChat { .. }
                                | crate::slash::SlashTarget::AssistantReply { .. } => {
                                    self.assistants.busy = false;
                                    self.assistants.error = Some(err);
                                }
                                crate::slash::SlashTarget::TaskComment { .. } => {
                                    self.browse.comment_submitting = false;
                                    self.browse.comment_error = Some(err);
                                }
                            }
                        }
                        ActionPostEffect::None
                    }
                    Ok(zerohead_core::SlashOutcome::ConfirmRequired {
                        summary,
                        action_payload,
                    }) => {
                        match &target {
                            crate::slash::SlashTarget::AssistantNewChat { .. }
                            | crate::slash::SlashTarget::AssistantReply { .. } => {
                                self.assistants.busy = false;
                            }
                            crate::slash::SlashTarget::TaskComment { .. } => {
                                self.browse.comment_submitting = false;
                            }
                            crate::slash::SlashTarget::StandaloneChat { .. } => {}
                        }
                        self.slash.open_confirm(target, summary, action_payload);
                        ActionPostEffect::None
                    }
                    Ok(zerohead_core::SlashOutcome::DispatchReady { .. }) => {
                        self.slash.clear_confirm();
                        self.slash.reset_overlay();
                        // Always send the original raw input through the normal turn/comment RPC,
                        // never any expanded skill Markdown preview.
                        match target {
                            crate::slash::SlashTarget::StandaloneChat {
                                chat_id,
                                adapter,
                                model,
                                effort,
                                company_id,
                            } => {
                                let call = match chat_id.clone() {
                                    Some(id) => crate::standalone_chat::StandaloneChatCall::Send(
                                        zerohead_core::StandaloneChatSendParams {
                                            chat_id: id,
                                            content: original_input,
                                        },
                                    ),
                                    None => crate::standalone_chat::StandaloneChatCall::Create(
                                        zerohead_core::StandaloneChatCreateParams {
                                            title: None,
                                            adapter,
                                            model,
                                            effort,
                                            company_id,
                                            initial_message: Some(original_input),
                                        },
                                    ),
                                };
                                self.standalone_chat.view = match chat_id {
                                    Some(id) => crate::standalone_chat::StandaloneChatView::Chat {
                                        chat_id: id,
                                        scroll: 0,
                                        follow_tail: true,
                                    },
                                    None => crate::standalone_chat::StandaloneChatView::List,
                                };
                                ActionPostEffect::Calls(vec![Call::StandaloneChat(call)])
                            }
                            crate::slash::SlashTarget::AssistantNewChat {
                                company_id,
                                agent_id,
                            } => ActionPostEffect::Calls(vec![Call::Assistants {
                                company_id: company_id.clone(),
                                call: crate::assistants::AssistantsCall::CreateThread {
                                    company_id,
                                    agent_id,
                                    message: original_input,
                                },
                            }]),
                            crate::slash::SlashTarget::AssistantReply {
                                company_id,
                                thread_id,
                                ..
                            } => ActionPostEffect::Calls(vec![Call::Assistants {
                                company_id: company_id.clone(),
                                call: crate::assistants::AssistantsCall::SendMessage {
                                    company_id,
                                    thread_id,
                                    body: original_input,
                                },
                            }]),
                            crate::slash::SlashTarget::TaskComment {
                                company_id,
                                task_id,
                                reopen,
                            } => ActionPostEffect::Calls(vec![Call::Comment {
                                params: zerohead_core::rpc::TasksCommentParams {
                                    staged_upload_ids: None,
                                    company_id,
                                    task_id,
                                    body: original_input,
                                },
                                reopen,
                            }]),
                        }
                    }
                    Ok(zerohead_core::SlashOutcome::ControlNotice {
                        notice,
                        updated_chat,
                        message,
                        created_thread_id,
                    }) => {
                        self.slash.clear_confirm();
                        self.slash.reset_overlay();
                        let open_skills = crate::slash::is_bare_skills_command(&original_input)
                            && crate::skills::SkillsState::is_supported(
                                self.api_level,
                                self.active_company_id.is_some(),
                            );
                        let mut follow_up: Vec<Call> = Vec::new();
                        match target {
                            crate::slash::SlashTarget::StandaloneChat { .. } => {
                                self.standalone_chat.apply_slash_notice(
                                    updated_chat.map(|b| *b),
                                    message.map(|b| *b),
                                    notice,
                                );
                            }
                            crate::slash::SlashTarget::AssistantNewChat { company_id, .. }
                            | crate::slash::SlashTarget::AssistantReply { company_id, .. } => {
                                if let Some(tid) = created_thread_id {
                                    let calls = self.assistants.open_thread_from_slash(
                                        &company_id,
                                        tid,
                                        notice,
                                    );
                                    follow_up.extend(calls.into_iter().map(|call| {
                                        Call::Assistants {
                                            company_id: company_id.clone(),
                                            call,
                                        }
                                    }));
                                } else {
                                    self.assistants.busy = false;
                                    self.assistants.compose = None;
                                    self.assistants.error = None;
                                    self.assistants.slash_notice = Some(notice);
                                }
                            }
                            crate::slash::SlashTarget::TaskComment { .. } => {
                                self.browse.comment_submitting = false;
                                self.browse.comment_armed = false;
                                self.browse.comment_draft.clear();
                                self.browse.comment_error = None;
                                self.browse.slash_notice = Some(notice);
                            }
                        }
                        if open_skills {
                            self.screen = Screen::Skills;
                            let calls = self
                                .skills
                                .ensure_loaded(self.api_level, self.active_company_id.as_ref());
                            follow_up.extend(calls.into_iter().map(Call::Skills));
                        }
                        if follow_up.is_empty() {
                            ActionPostEffect::None
                        } else {
                            ActionPostEffect::Calls(follow_up)
                        }
                    }
                }
            }
        }
    }

    /// Returns the `CatalogKey` for whichever inline slash composer is currently open, if any.
    fn active_composer_catalog_key(&self) -> Option<crate::slash::CatalogKey> {
        match self.screen {
            Screen::StandaloneChat => {
                if let crate::standalone_chat::StandaloneChatView::Compose {
                    chat_id,
                    adapter,
                    company_id,
                    ..
                } = &self.standalone_chat.view
                {
                    let resolved_company = if chat_id.is_some() {
                        self.standalone_chat
                            .active_chat
                            .as_ref()
                            .and_then(|c| c.company_id.clone())
                    } else {
                        company_id.clone()
                    };
                    Some(crate::slash::CatalogKey {
                        surface: zerohead_core::SlashSurface::Chat,
                        company_id: resolved_company,
                        agent_id: None,
                        chat_id: chat_id.clone(),
                        adapter: Some(*adapter),
                    })
                } else {
                    None
                }
            }
            Screen::Assistants => {
                let company_id = self.active_company_id.as_ref()?;
                let mode = self.assistants.compose.as_ref()?;
                let agent = match mode {
                    crate::assistants::ComposeMode::NewChat { agent_id, .. } => self
                        .company_data
                        .agents
                        .iter()
                        .find(|a| &a.id == agent_id)
                        .or_else(|| self.assistants.active_agent(&self.company_data.agents)),
                    crate::assistants::ComposeMode::Reply { .. } => {
                        self.assistants.active_agent(&self.company_data.agents)
                    }
                    crate::assistants::ComposeMode::Promote { .. } => return None,
                }?;
                Some(crate::slash::CatalogKey {
                    surface: zerohead_core::SlashSurface::Assistants,
                    company_id: Some(company_id.clone()),
                    agent_id: Some(agent.id.clone()),
                    chat_id: None,
                    adapter: Some(agent.adapter),
                })
            }
            Screen::Tasks => {
                if !self.browse.comment_armed {
                    return None;
                }
                let company_id = self.active_company_id.as_ref()?;
                let open_id = self.browse.open_id.as_deref()?;
                let task = self
                    .company_data
                    .tasks
                    .iter()
                    .find(|t| t.id.as_str() == open_id)?;
                let adapter = task
                    .assignee_agent_id
                    .as_ref()
                    .and_then(|id| self.company_data.agents.iter().find(|a| &a.id == id))
                    .map(|a| a.adapter);
                Some(crate::slash::CatalogKey {
                    surface: zerohead_core::SlashSurface::Tasks,
                    company_id: Some(company_id.clone()),
                    agent_id: task.assignee_agent_id.clone(),
                    chat_id: None,
                    adapter,
                })
            }
            _ => None,
        }
    }

    fn skills_and_slash_reload_calls(&mut self) -> Vec<Call> {
        let mut calls = Vec::new();
        if self.screen == Screen::Skills {
            calls.extend(
                self.skills
                    .reload_calls(self.api_level, self.active_company_id.as_ref())
                    .into_iter()
                    .map(Call::Skills),
            );
        }
        if let Some(key) = self.active_composer_catalog_key()
            && let Some(call) = self.slash.ensure_catalog(key, self.api_level)
        {
            calls.push(Call::Slash(call));
        }
        calls
    }

    fn sync_export_company_with(&mut self, company_id: &CompanyId, name: &str) {
        let next = Some((company_id.clone(), name.to_owned()));
        if self.settings.export_company != next {
            self.settings.export_company = next;
            self.settings.export_preview.clear();
            self.settings.export_last_path = None;
        }
    }

    pub(crate) fn sync_export_company(&mut self) {
        let next = self.active_company_id.as_ref().map(|id| {
            let name = self
                .companies
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| id.as_str().to_owned());
            (id.clone(), name)
        });
        if self.settings.export_company != next {
            self.settings.export_company = next;
            self.settings.export_preview.clear();
            self.settings.export_last_path = None;
        }
    }

    /// What a screen asks for when the owner opens it, once.
    fn open_screen_calls(&mut self, screen: Screen) -> KeyAction {
        if screen == Screen::Settings {
            self.sync_export_company();
            let view = crate::settings_ui::view_from(
                self.api_level,
                &self.computers,
                self.device_id.as_ref(),
                self.own_connect_device_id.as_deref(),
                zerohead_core::now_ms(),
            );
            let section = self.settings.section;
            let calls = self.settings.open_calls(section, &view);
            return calls_action(calls.into_iter().map(Call::Settings).collect());
        }
        if screen == Screen::StandaloneChat {
            let calls = self.standalone_chat.ensure_loaded(self.api_level);
            return calls_action(calls.into_iter().map(Call::StandaloneChat).collect());
        }
        if screen == Screen::Skills {
            let calls = self
                .skills
                .ensure_loaded(self.api_level, self.active_company_id.as_ref());
            return calls_action(calls.into_iter().map(Call::Skills).collect());
        }
        let Some(company_id) = self.active_company_id.clone() else {
            return KeyAction::None;
        };
        let calls: Vec<Call> = match screen {
            Screen::Spending => self
                .spending
                .ensure_tab(&company_id, zerohead_core::now_ms(), self.api_level)
                .into_iter()
                .map(|call| Call::Spending {
                    company_id: company_id.clone(),
                    call,
                })
                .collect(),
            Screen::Connectors => self
                .connectors
                .ensure_loaded(&company_id)
                .into_iter()
                .map(|call| Call::Connectors {
                    company_id: company_id.clone(),
                    call,
                })
                // The month's Composio calls, shown above the list.
                .chain(
                    crate::composio_app::ensure_accounts(
                        &mut self.connectors,
                        &crate::composio_app::PageView {
                            company_id: &company_id,
                            api_level: self.api_level,
                            composio: self.settings.composio.data.as_ref(),
                        },
                    )
                    .into_iter()
                    .map(|call| Call::Connectors {
                        company_id: company_id.clone(),
                        call,
                    }),
                )
                // Whether a Composio key is set decides what New connector offers.
                .chain(
                    self.settings
                        .composio_load(self.api_level)
                        .map(Call::Settings),
                )
                .collect(),
            Screen::Activity => self
                .activity
                .ensure_loaded(&company_id)
                .into_iter()
                .map(|call| Call::Activity {
                    company_id: company_id.clone(),
                    call,
                })
                .collect(),
            Screen::Inbox => self
                .inbox
                .ensure_loaded(&company_id, self.api_level)
                .into_iter()
                .map(|call| Call::Inbox {
                    company_id: company_id.clone(),
                    call,
                })
                .collect(),
            Screen::Assistants => self
                .assistants
                .ensure_loaded(&company_id, self.api_level)
                .into_iter()
                .map(|call| Call::Assistants {
                    company_id: company_id.clone(),
                    call,
                })
                .collect(),
            _ => Vec::new(),
        };
        calls_action(calls)
    }

    fn settings_go(&mut self, section: crate::settings::Section) -> Vec<Call> {
        self.sync_export_company();
        let view = crate::settings_ui::view_from(
            self.api_level,
            &self.computers,
            self.device_id.as_ref(),
            self.own_connect_device_id.as_deref(),
            zerohead_core::now_ms(),
        );
        self.settings
            .go(section, &view)
            .into_iter()
            .map(Call::Settings)
            .collect()
    }

    fn picker_key(&mut self, key: KeyEvent) -> KeyAction {
        use crate::computers::PickerOutcome;
        match self.computers.picker_key(key) {
            PickerOutcome::Stay | PickerOutcome::Close => KeyAction::None,
            PickerOutcome::Switch(target) => {
                if target == self.computers.active {
                    return KeyAction::None;
                }
                KeyAction::SwitchComputer(target)
            }
            PickerOutcome::OpenSettings { add } => {
                self.screen = Screen::Settings;
                self.scroll = 0;
                let calls = self.settings_go(crate::settings::Section::Computers);
                if add {
                    self.settings.overlay = Some(crate::settings::Overlay::Form(Box::new(
                        crate::settings::add_form(),
                    )));
                }
                calls_action(calls)
            }
        }
    }

    fn blocked_key(&mut self, key: KeyEvent) -> KeyAction {
        use crate::computers::{BlockedKey, blocked_key};
        match blocked_key(&self.computers, key) {
            BlockedKey::SwitchBack => KeyAction::SwitchComputer(None),
            BlockedKey::Retry => {
                // One dial per press: the repeats of this `r` land on the state that replaces
                // this one, which carries the latch (`computers::fresh`).
                self.computers.retry_held = true;
                KeyAction::SwitchComputer(self.computers.active.clone())
            }
            BlockedKey::Handled => KeyAction::None,
            BlockedKey::Pass => match key.code {
                KeyCode::Char('q') => KeyAction::Quit,
                KeyCode::Char('C') => {
                    self.computers.open_picker();
                    KeyAction::None
                }
                _ => KeyAction::None,
            },
        }
    }

    fn settings_key(&mut self, key: KeyEvent) -> Option<KeyAction> {
        let view = crate::settings_ui::view_from(
            self.api_level,
            &self.computers,
            self.device_id.as_ref(),
            self.own_connect_device_id.as_deref(),
            zerohead_core::now_ms(),
        );
        let effect = self.settings.on_key(key, &view)?;
        Some(self.map_settings(effect))
    }

    fn map_settings(&mut self, effect: crate::settings::SettingsEffect) -> KeyAction {
        use crate::settings::SettingsEffect;
        match effect {
            SettingsEffect::Handled => KeyAction::None,
            SettingsEffect::Notice(message) => {
                self.status_notice = Some(message);
                KeyAction::None
            }
            SettingsEffect::Calls(calls) => {
                calls_action(calls.into_iter().map(Call::Settings).collect())
            }
            SettingsEffect::Computers(calls) => {
                calls_action(calls.into_iter().map(Call::Computers).collect())
            }
            SettingsEffect::Switch(target) => KeyAction::SwitchComputer(target),
            SettingsEffect::Reload => KeyAction::Refresh,
        }
    }

    fn map_team(&mut self, effect: crate::team::TeamEffect) -> KeyAction {
        match effect {
            crate::team::TeamEffect::Handled => KeyAction::None,
            crate::team::TeamEffect::ClearNotice => {
                self.status_notice = None;
                KeyAction::None
            }
            crate::team::TeamEffect::Notice(message) => {
                self.status_notice = Some(message);
                KeyAction::None
            }
            crate::team::TeamEffect::Calls(calls) => calls_action(calls),
            crate::team::TeamEffect::OpenCreateTaskFor(agent_id) => {
                self.open_create_task_dialog_with(None, Some(&agent_id));
                KeyAction::None
            }
        }
    }

    fn open_approve_id(&mut self, id: &zerohead_core::ApprovalId, reject: bool) {
        let approval = self
            .company_data
            .approvals
            .iter()
            .find(|approval| &approval.id == id)
            .cloned()
            .or_else(|| {
                self.company_data
                    .decided
                    .as_ref()
                    .and_then(|list| list.iter().find(|approval| &approval.id == id).cloned())
            });
        let Some(approval) = approval else {
            return;
        };
        self.open_approve_for(approval);
        if reject && let Some(Dialog::Approve(dialog)) = self.dialog.as_mut() {
            dialog.decision = ApprovalDecision::Rejected;
        }
    }

    pub fn apply_event(&mut self, frame: &EventFrame) -> EventSideEffect {
        // Company-level events arrive regardless of active company.
        match &frame.event {
            Event::CompanyCreated { company } | Event::CompanyUpdated { company } => {
                upsert_by_id(&mut self.companies, company.clone(), |c| &c.id, false);
                return EventSideEffect::None;
            }
            _ => {}
        }

        if self.active_company_id.as_ref() != Some(&frame.company_id) {
            return EventSideEffect::None;
        }

        match &frame.event {
            Event::AgentCreated { agent } | Event::AgentUpdated { agent } => {
                place_agent(&mut self.company_data, agent.clone());
                EventSideEffect::None
            }
            Event::AgentDeleted { agent_id } => {
                forget_agent(&mut self.company_data, agent_id);
                EventSideEffect::None
            }
            Event::TeamUpdated { team } => {
                upsert_by_id(&mut self.company_data.teams, team.clone(), |t| &t.id, false);
                EventSideEffect::None
            }
            Event::TeamDeleted { team_id } => {
                self.company_data.teams.retain(|t| &t.id != team_id);
                EventSideEffect::None
            }
            Event::CompanySettingsUpdated { settings } => {
                self.company_data.own_instructions_company =
                    Some(settings.agents_edit_own_instructions);
                if self.api_level >= crate::team::ALL_CONNECTORS_API_LEVEL {
                    self.company_data.use_all_connectors_company =
                        Some(settings.agents_use_all_connectors);
                }
                if self.api_level >= crate::connectors::CONNECTOR_TOOL_CONTROLS_API_LEVEL {
                    self.company_data.granular_connector_access_company =
                        Some(settings.granular_connector_access);
                    self.connectors.hide_grants = !settings.granular_connector_access;
                    self.connectors.clamp_rows();
                }
                if self.api_level >= crate::composio::COMPOSIO_DIRECT_API_LEVEL {
                    self.company_data.outside_calls_need_approval_company =
                        Some(settings.outside_calls_need_approval);
                }
                if self.api_level >= crate::team::SUBAGENT_CONTROL_API_LEVEL {
                    self.company_data.full_subagent_control_company =
                        Some(settings.agents_full_subagent_control);
                }
                if self.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL {
                    self.company_data.default_fallback_chain =
                        settings.default_fallback_chain.clone();
                }
                EventSideEffect::None
            }
            Event::TaskCreated { task } | Event::TaskUpdated { task } => {
                upsert_by_id(&mut self.company_data.tasks, task.clone(), |t| &t.id, false);
                self.assistants.on_task_event(task);
                EventSideEffect::None
            }
            Event::WorktreeUpdated { task_id, worktree } => {
                if let Some(task) = self
                    .company_data
                    .tasks
                    .iter_mut()
                    .find(|t| &t.id == task_id)
                {
                    task.worktree = Some(worktree.clone());
                }
                EventSideEffect::None
            }
            Event::AttachmentCreated { attachment } => {
                let task_id = attachment.task_id.clone();
                browse::upsert_attachment(&mut self.browse, (**attachment).clone());
                self.assistants.on_attachment_created(attachment);
                if !self.computers.is_remote()
                    && self.api_level >= crate::attachments::ATTACHMENTS_API_LEVEL
                    && let Some(task_id) = task_id
                {
                    let is_open_task = self.browse.open_id.as_deref() == Some(task_id.as_str());
                    let is_open_assistant = self.assistants.active_thread_id() == Some(&task_id);
                    if (is_open_task || is_open_assistant)
                        && let Some(company_id) = self.active_company_id.clone()
                    {
                        return EventSideEffect::LoadTaskAttachments {
                            company_id,
                            task_id,
                        };
                    }
                }
                EventSideEffect::None
            }
            Event::AttachmentDeleted {
                attachment_id,
                task_id,
            } => {
                browse::remove_attachment(&mut self.browse, task_id, attachment_id);
                self.assistants
                    .on_attachment_deleted(task_id, attachment_id);
                if self.attachments_overlay.open {
                    let count = self.active_attachments().len();
                    self.attachments_overlay.clamp_selection(count);
                }
                EventSideEffect::None
            }
            Event::CommentCreated { comment } => {
                browse::push_comment(&mut self.browse, comment.clone());
                self.assistants.on_comment_event(comment);
                EventSideEffect::None
            }
            Event::ProjectCreated { project } | Event::ProjectUpdated { project } => {
                upsert_by_id(
                    &mut self.company_data.projects,
                    project.clone(),
                    |p| &p.id,
                    false,
                );
                EventSideEffect::None
            }
            Event::RunStarted { run } => {
                upsert_run(&mut self.company_data.runs, run.clone());
                self.assistants.on_run_event(run);
                EventSideEffect::LoadRunLog
            }
            Event::RunUpdated { run } => {
                replace_run(&mut self.company_data.runs, run);
                self.note_unseen(run);
                self.assistants.on_run_event(run);
                EventSideEffect::None
            }
            Event::RunFinished { run } => {
                // Keep seen_at if a seen mark arrived earlier.
                let mut merged = run.clone();
                if merged.seen_at.is_none()
                    && let Some(prev) = self.company_data.runs.iter().find(|r| r.id == merged.id)
                {
                    merged.seen_at = prev.seen_at;
                }
                upsert_run(&mut self.company_data.runs, merged.clone());
                self.note_unseen(&merged);
                self.assistants.on_run_event(&merged);
                EventSideEffect::RefreshCompanySummary
            }
            Event::RunEvent { run_id, entry } => {
                let log = self
                    .company_data
                    .run_logs
                    .entry(run_id.clone())
                    .or_default();
                merge_run_log(log, [entry.clone()]);
                EventSideEffect::None
            }
            Event::ApprovalRequested { approval } | Event::ApprovalDecided { approval } => {
                if approval.status != ApprovalStatus::Pending
                    && let Some(Dialog::Approve(dialog)) = self.dialog.as_mut()
                {
                    dialog.note_counted(approval);
                }
                if approval.status == ApprovalStatus::Pending {
                    upsert_by_id(
                        &mut self.company_data.approvals,
                        approval.clone(),
                        |a| &a.id,
                        true,
                    );
                } else {
                    self.note_decided(approval.clone());
                }
                EventSideEffect::None
            }
            // An agent's own memory (`plan/14`) is read in the app; company Memory screens leave
            // it alone, but agent-scoped skills live there so invalidate any cached slash catalog.
            Event::MemoryProposalCreated {
                agent_id: Some(_), ..
            }
            | Event::MemoryProposalResolved {
                agent_id: Some(_), ..
            } => EventSideEffect::None,
            Event::MemoryChanged {
                agent_id: Some(_), ..
            } => {
                self.slash.invalidate_catalog();
                if let Some(key) = self.active_composer_catalog_key()
                    && let Some(call) = self.slash.ensure_catalog(key, self.api_level)
                {
                    EventSideEffect::Calls(vec![Call::Slash(call)])
                } else {
                    EventSideEffect::None
                }
            }
            Event::MemoryProposalCreated { proposal, .. } => {
                upsert_by_id(
                    &mut self.company_data.proposals,
                    proposal.clone(),
                    |p| &p.id,
                    false,
                );
                EventSideEffect::None
            }
            Event::MemoryProposalResolved { proposal_id, .. } => {
                self.company_data.proposals.retain(|p| p.id != *proposal_id);
                EventSideEffect::None
            }
            Event::MemoryChanged { change, .. } => {
                self.memory.note_changed(change);
                self.skills.invalidate_company();
                self.slash.invalidate_catalog();
                let calls = self.skills_and_slash_reload_calls();
                if calls.is_empty() {
                    EventSideEffect::RefreshCompanySummary
                } else {
                    EventSideEffect::RefreshCompanyAndCalls(calls)
                }
            }
            Event::SkillFeedbackUpdated { .. } | Event::SkillSourcesUpdated {} => {
                self.memory.skills_loaded = false;
                self.skills.invalidate_company();
                self.slash.invalidate_catalog();
                let calls = self.skills_and_slash_reload_calls();
                if calls.is_empty() {
                    EventSideEffect::None
                } else {
                    EventSideEffect::Calls(calls)
                }
            }
            Event::BudgetFaultRaised { fault } => {
                self.company_data.budgets.fault = Some(fault.clone());
                EventSideEffect::RefreshCompanySummary
            }
            // A budget set, changed or removed on another device (API level 23).
            Event::BudgetUpdated { budget } => {
                let budgets = &mut self.company_data.budgets.budgets;
                match budgets.iter_mut().find(|b| b.id == budget.id) {
                    Some(slot) => *slot = budget.clone(),
                    None => budgets.push(budget.clone()),
                }
                EventSideEffect::None
            }
            Event::BudgetDeleted { budget_id } => {
                self.company_data
                    .budgets
                    .budgets
                    .retain(|b| &b.id != budget_id);
                EventSideEffect::None
            }
            Event::BudgetFaultCleared {} => {
                self.company_data.budgets.fault = None;
                EventSideEffect::RefreshCompanySummary
            }
            Event::BudgetIncident { incident } => {
                self.spending.note_incident(incident);
                EventSideEffect::RefreshCompanySummary
            }
            Event::UsageLimited { .. } | Event::UsageCleared { .. } => {
                self.spending.note_usage_changed();
                EventSideEffect::RefreshCompanySummary
            }
            Event::ConnectorCreated { .. }
            | Event::ConnectorUpdated { .. }
            | Event::ConnectorDeleted { .. }
            | Event::ConnectorGranted { .. }
            | Event::ConnectorRevoked { .. }
            | Event::ConnectorCall { .. }
            | Event::TriggerUpdated { .. }
            | Event::TriggerDeleted { .. }
            | Event::TriggerEvent { .. } => {
                self.connectors.note_event(&frame.event);
                let data = &mut self.company_data;
                match &frame.event {
                    Event::ConnectorCreated { connector }
                    | Event::ConnectorUpdated { connector } => {
                        match data.connectors.iter_mut().find(|k| k.id == connector.id) {
                            Some(known) => *known = connector.clone(),
                            None => data.connectors.push(connector.clone()),
                        }
                    }
                    Event::ConnectorDeleted { connector_id } => {
                        data.connectors.retain(|k| &k.id != connector_id);
                        // The server deletes its triggers with it and says nothing more.
                        data.triggers.retain(|t| &t.connector_id != connector_id);
                    }
                    Event::TriggerUpdated { trigger } => {
                        match data.triggers.iter_mut().find(|t| t.id == trigger.id) {
                            Some(known) => *known = (**trigger).clone(),
                            None => data.triggers.push((**trigger).clone()),
                        }
                    }
                    Event::TriggerDeleted { trigger_id } => {
                        data.triggers.retain(|t| &t.id != trigger_id);
                    }
                    _ => {}
                }
                EventSideEffect::None
            }
            Event::HarnessModelsUpdated { harness } => {
                EventSideEffect::RefreshHarnessModels(*harness)
            }
            Event::OpenRouterModelsUpdated {} => EventSideEffect::RefreshOpenRouterModels,
            Event::FallbackChanged { cooldowns } => {
                self.spending.cooldowns = cooldowns.clone();
                EventSideEffect::None
            }
            _ => EventSideEffect::None,
        }
    }

    /// `composio.status` came (an answer or `composio.changed`) while New connector is open:
    /// the apps are asked for then, once, with no key press.
    fn composio_status_came(&mut self) -> Vec<Call> {
        let Some(company_id) = self.active_company_id.clone() else {
            return Vec::new();
        };
        if !matches!(
            self.connectors.overlay,
            Some(crate::connectors::ConnOverlay::Add(_))
        ) {
            return Vec::new();
        }
        let page = crate::composio_app::PageView {
            company_id: &company_id,
            api_level: self.api_level,
            composio: self.settings.composio.data.as_ref(),
        };
        crate::composio_app::ensure_toolkits(&mut self.connectors, &page)
            .into_iter()
            .map(|call| Call::Connectors {
                company_id: company_id.clone(),
                call,
            })
            .collect()
    }

    /// An install event; the calls are what it makes the screen on show ask for.
    #[must_use]
    pub fn apply_install_event(&mut self, frame: &InstallEventFrame) -> Vec<Call> {
        match &frame.event {
            InstallEvent::ConnectChanged { status } => {
                self.connect_status = Some((**status).clone());
                self.settings.note_connect_status(status);
            }
            // The control socket carries the remembered computers (`apply_control_event`); a
            // shown computer's own socket never needs them.
            InstallEvent::RemotesChanged { .. } => {}
            InstallEvent::UpdateChanged { status } => self.settings.note_update_status(status),
            // Settings → Composio, and Connectors (whether a key is set, triggers on).
            InstallEvent::ComposioChanged { status } => {
                self.settings.note_composio_status(status);
                return self.composio_status_came();
            }
            // Settings → OpenRouter, and Home's need (plan/15).
            InstallEvent::OpenRouterChanged { status } => {
                self.settings.note_openrouter_status(status);
                self.company_data.openrouter_key_set = Some(status.key.set);
                if status.key.set {
                    self.company_data.openrouter_waiting.clear();
                }
            }
            // Settings → Chat bridge (plan/35, API level 39).
            InstallEvent::ChatChanged { status } => {
                self.settings.note_chat_status(status);
            }
            InstallEvent::HarnessCommandsUpdated { .. } => {
                self.skills.invalidate_commands();
                self.slash.invalidate_catalog();
                return self.skills_and_slash_reload_calls();
            }
            InstallEvent::PersonalSkillsChanged { .. } => {
                self.skills.invalidate_personal();
                self.slash.invalidate_catalog();
                return self.skills_and_slash_reload_calls();
            }
            InstallEvent::VoiceChanged { .. } => {}
            InstallEvent::StandaloneChatUpdated { .. }
            | InstallEvent::StandaloneChatDelta { .. }
            | InstallEvent::StandaloneChatDeleted { .. } => {
                self.standalone_chat.apply_install_event(&frame.event);
            }
            InstallEvent::StandaloneChatAttachmentCreated { chat_id, .. } => {
                self.standalone_chat.apply_install_event(&frame.event);
                if !self.computers.is_remote()
                    && self.api_level >= crate::attachments::ATTACHMENTS_API_LEVEL
                    && self
                        .standalone_chat
                        .active_chat
                        .as_ref()
                        .is_some_and(|c| c.id == *chat_id)
                {
                    return vec![Call::StandaloneChat(
                        crate::standalone_chat::StandaloneChatCall::LoadAttachments {
                            chat_id: chat_id.clone(),
                        },
                    )];
                }
            }
            InstallEvent::StandaloneChatAttachmentDeleted { .. } => {
                self.standalone_chat.apply_install_event(&frame.event);
                if self.attachments_overlay.open {
                    let count = self.active_attachments().len();
                    self.attachments_overlay.clamp_selection(count);
                }
            }
        }
        Vec::new()
    }
}

fn screen_for_shortcut(code: KeyCode, api_level: u32) -> Option<Screen> {
    match code {
        KeyCode::Char('1') => Some(Screen::Home),
        KeyCode::Char('2') => Some(Screen::Tasks),
        KeyCode::Char('3') => Some(Screen::Team),
        KeyCode::Char('4') => Some(Screen::Memory),
        KeyCode::Char('5') => Some(Screen::Runs),
        KeyCode::Char('6') => Some(Screen::Projects),
        KeyCode::Char('7') => Some(Screen::Spending),
        KeyCode::Char('8') => Some(Screen::Connectors),
        KeyCode::Char('9') => Some(Screen::Activity),
        KeyCode::Char('0') => Some(Screen::Approvals),
        KeyCode::Char(',') => Some(Screen::Settings),
        KeyCode::Char('I') => Some(Screen::Inbox),
        KeyCode::Char('A') => Some(Screen::Assistants),
        KeyCode::Char('H') if api_level >= crate::standalone_chat::STANDALONE_CHAT_API_LEVEL => {
            Some(Screen::StandaloneChat)
        }
        KeyCode::Char('S') if api_level >= crate::memory::SKILLS_API_LEVEL => Some(Screen::Skills),
        _ => None,
    }
}

/// Puts an agent in the live list or the archive, by its `archived_at`; a deleted one in neither.
fn place_agent(data: &mut CompanyData, agent: Agent) {
    data.agents
        .retain(|a| a.id != agent.id || agent.archived_at.is_none());
    data.archived_agents
        .retain(|a| a.id != agent.id || agent.archived_at.is_some());
    if agent.deleted_at.is_some() {
        forget_agent(data, &agent.id);
        upsert_by_id(
            &mut data.deleted_agents,
            as_deleted(agent),
            |a| &a.id,
            false,
        );
    } else if agent.archived_at.is_some() {
        upsert_by_id(&mut data.archived_agents, agent, |a| &a.id, false);
    } else {
        upsert_by_id(&mut data.agents, agent, |a| &a.id, false);
    }
}

/// The agent was deleted: out of the team and the archive, kept only as a name.
fn forget_agent(data: &mut CompanyData, agent_id: &AgentId) {
    let was = data
        .archived_agents
        .iter()
        .chain(&data.agents)
        .find(|a| &a.id == agent_id)
        .cloned();
    data.agents.retain(|a| &a.id != agent_id);
    data.archived_agents.retain(|a| &a.id != agent_id);
    if let Some(agent) = was
        && !data.deleted_agents.iter().any(|a| &a.id == agent_id)
    {
        data.deleted_agents.push(as_deleted(agent));
    }
}

fn upsert_by_id<T, K: PartialEq>(
    list: &mut Vec<T>,
    item: T,
    key: impl Fn(&T) -> &K,
    prepend: bool,
) {
    if let Some(existing) = list.iter_mut().find(|existing| key(existing) == key(&item)) {
        *existing = item;
    } else if prepend {
        list.insert(0, item);
    } else {
        list.push(item);
    }
}

fn upsert_run(runs: &mut Vec<Run>, run: Run) {
    upsert_by_id(runs, run, |r| &r.id, true);
    if runs.len() > 100 {
        runs.truncate(100);
    }
}

fn replace_run(runs: &mut [Run], run: &Run) {
    if let Some(existing) = runs.iter_mut().find(|r| r.id == run.id) {
        *existing = run.clone();
    }
}

fn update_unseen_failed(unseen: &mut Vec<Run>, run: &Run) {
    if run.status == RunStatus::Failed && run.seen_at.is_none() {
        upsert_by_id(unseen, run.clone(), |r| &r.id, true);
    } else {
        unseen.retain(|r| r.id != run.id);
    }
}

/// The teams a task can be given to: none below `TEAM_TASKS_API_LEVEL` (plan/22 milestone 3).
fn task_teams(api_level: u32, data: &CompanyData) -> &[zerohead_core::Team] {
    if api_level >= crate::teams::TEAM_TASKS_API_LEVEL {
        &data.teams
    } else {
        &[]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn agent_events_move_an_agent_into_the_archive_and_out_of_both_on_delete() {
        let mut data = CompanyData::default();
        let agent: Agent = serde_json::from_value(serde_json::json!({
            "id": "bo", "name": "Bo", "title": "Engineer", "reports_to": null,
            "adapter": "claude_code", "adapter_config": {}, "status": "active",
            "trust": "trusted", "heartbeat_interval_s": null, "limited_until": null,
            "budget_blocked": false, "usage_limited_until": null, "hold_reason": null,
            "holds": [], "instructions": "", "created_at": 1, "updated_at": 1
        }))
        .expect("an agent");
        place_agent(&mut data, agent.clone());
        assert_eq!(data.agents.len(), 1);
        let mut archived = agent.clone();
        archived.archived_at = Some(5);
        place_agent(&mut data, archived.clone());
        assert!(data.agents.is_empty());
        assert_eq!(data.archived_agents.len(), 1);
        place_agent(&mut data, agent.clone());
        assert_eq!(data.agents.len(), 1);
        assert!(data.archived_agents.is_empty());
        place_agent(&mut data, archived);
        forget_agent(&mut data, &AgentId::from("bo"));
        assert!(data.agents.is_empty() && data.archived_agents.is_empty());
        let mut deleted = agent;
        deleted.archived_at = Some(5);
        deleted.deleted_at = Some(6);
        place_agent(&mut data, deleted);
        assert!(data.agents.is_empty() && data.archived_agents.is_empty());
        // Past records still name it.
        let names: Vec<&str> = data.known().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Bo, deleted"]);
    }

    #[test]
    fn a_refused_run_now_says_what_ends_the_hold_in_the_apps_words() {
        // 2026-12-06 10:00 UTC: the hold ends when the month rolls over.
        let now = 1_796_551_200_000;
        let budget = run_now_error_message(
            ErrorCode::BudgetExceeded,
            "Ada's monthly budget is spent.",
            now,
        )
        .unwrap();
        assert_eq!(
            budget,
            "Ada's monthly budget is spent. It stays held until the month rolls over (2027-01-01 00:00 UTC) or you raise or remove the budget, or lower the amount held back per run (Spending > Budgets)."
        );
        let empty = run_now_error_message(ErrorCode::BudgetExceeded, "  ", now).unwrap();
        assert!(empty.starts_with("A monthly budget holds this agent. It stays held"));
        let fault = run_now_error_message(ErrorCode::BudgetFault, "raw server text", now).unwrap();
        assert!(
            fault.starts_with("Spend could not be recorded for this company, so no run can start.")
        );
        assert!(!fault.contains("raw server text"));
        assert!(run_now_error_message(ErrorCode::NotFound, "no such agent", now).is_none());
    }

    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use zerohead_core::governance::{AgentHold, ApprovalStatus, BudgetScope};
    use zerohead_core::update::UpdateMode;
    use zerohead_core::{
        AdapterKind, AgentStatus, AgentTrust, ApprovalId, BudgetId, Event, MemoryAuthor, RunEvent,
        RunStatus,
    };

    fn make_agent(id: &str, name: &str, holds: Vec<AgentHold>) -> Agent {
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
            holds,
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

    fn make_run(id: &str, agent_id: &str, status: RunStatus) -> Run {
        Run {
            id: RunId::from(id),
            agent_id: AgentId::from(agent_id),
            task_id: None,
            status,
            started_at: Some(1_000),
            finished_at: (status != RunStatus::Running && status != RunStatus::Queued)
                .then_some(61_000),
            exit_code: Some(0),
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
            updated_at: 61_000,
        }
    }

    fn make_approval(id: &str, agent_id: &str, title: &str) -> Approval {
        Approval {
            id: ApprovalId::from(id),
            kind: "action".into(),
            title: title.into(),
            details: String::new(),
            agent_id: AgentId::from(agent_id),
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
            created_at: 2_000,
            updated_at: 2_000,
        }
    }

    #[test]
    fn a_team_task_nobody_can_pick_for_needs_the_owner() {
        let ada = make_agent("a1", "Ada", vec![]);
        let budgets = BudgetsListResult {
            budgets: vec![],
            fault: None,
        };
        let ops: zerohead_core::Team = serde_json::from_value(serde_json::json!({
            "id": "ops", "name": "Ops", "created_at": 1, "updated_at": 1
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t1", "number": 4, "title": "Rotate the keys", "description": "",
            "kind": "work", "status": "todo", "priority": "medium",
            "assignee_agent_id": null, "assignee_team_id": "ops", "project_id": null,
            "parent_task_id": null, "checkout_run_id": null, "created_by": "user",
            "status_version": 0, "blocked_by": [], "created_at": 1, "updated_at": 1
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let tasks = [task];
        let teams = [ops];
        let input = |teams| AgentsStateInput {
            agents: std::slice::from_ref(&ada),
            approvals: &[],
            proposals: &[],
            budgets: &budgets,
            unseen_failed: &[],
            runs: &[],
            harnesses: None,
            harness_waiting: None,
            openrouter_key_set: None,
            openrouter_waiting: None,
            connectors: &[],
            triggers: &[],
            tasks: &tasks,
            teams,
        };
        let state = compute_agents_state(&input(&teams));
        assert_eq!(state.state, AgentsState::Needs);
        assert!(
            matches!(&state.needs[..], [NeedItem::TeamTask { team, .. }] if team.name == "Ops"),
            "{:?}",
            state.needs
        );
        // Below level 21 the teams are left out, and nothing is said.
        assert!(compute_agents_state(&input(&[])).needs.is_empty());
    }

    #[test]
    fn agents_state_precedence_is_stopped_needs_working_quiet() {
        let ada = make_agent("a1", "Ada", vec![]);
        let budgets = BudgetsListResult {
            budgets: vec![],
            fault: None,
        };

        // Quiet
        let quiet = compute_agents_state(&AgentsStateInput {
            agents: std::slice::from_ref(&ada),
            approvals: &[],
            proposals: &[],
            budgets: &budgets,
            unseen_failed: &[],
            runs: &[],
            harnesses: None,
            harness_waiting: None,
            openrouter_key_set: None,
            openrouter_waiting: None,
            connectors: &[],
            triggers: &[],
            tasks: &[],
            teams: &[],
        });
        assert_eq!(quiet.state, AgentsState::Quiet);

        // Working
        let running = make_run("r1", "a1", RunStatus::Running);
        let working = compute_agents_state(&AgentsStateInput {
            agents: std::slice::from_ref(&ada),
            approvals: &[],
            proposals: &[],
            budgets: &budgets,
            unseen_failed: &[],
            runs: std::slice::from_ref(&running),
            harnesses: None,
            harness_waiting: None,
            openrouter_key_set: None,
            openrouter_waiting: None,
            connectors: &[],
            triggers: &[],
            tasks: &[],
            teams: &[],
        });
        assert_eq!(working.state, AgentsState::Working);
        assert_eq!(working.running.len(), 1);

        // Needs beats Working
        let approval = make_approval("ap1", "a1", "Deploy to production");
        let needs = compute_agents_state(&AgentsStateInput {
            agents: std::slice::from_ref(&ada),
            approvals: std::slice::from_ref(&approval),
            proposals: &[],
            budgets: &budgets,
            unseen_failed: &[],
            runs: std::slice::from_ref(&running),
            harnesses: None,
            harness_waiting: None,
            openrouter_key_set: None,
            openrouter_waiting: None,
            connectors: &[],
            triggers: &[],
            tasks: &[],
            teams: &[],
        });
        assert_eq!(needs.state, AgentsState::Needs);
        assert_eq!(needs.needs.len(), 1);

        // Stopped beats Needs
        let fault_budgets = BudgetsListResult {
            budgets: vec![],
            fault: Some(SpendFault {
                raised_at: 100,
                run_id: None,
                detail: "disk full".into(),
            }),
        };
        let stopped = compute_agents_state(&AgentsStateInput {
            agents: std::slice::from_ref(&ada),
            approvals: std::slice::from_ref(&approval),
            proposals: &[],
            budgets: &fault_budgets,
            unseen_failed: &[],
            runs: std::slice::from_ref(&running),
            harnesses: None,
            harness_waiting: None,
            openrouter_key_set: None,
            openrouter_waiting: None,
            connectors: &[],
            triggers: &[],
            tasks: &[],
            teams: &[],
        });
        assert_eq!(stopped.state, AgentsState::Stopped);
        assert_eq!(stopped.stopped_by, Some(StoppedBy::SpendFault));
        assert!(matches!(stopped.needs[0], NeedItem::SpendFault { .. }));
    }

    #[test]
    fn home_sentence_matches_agents_state_rules() {
        let ada = make_agent("a1", "Ada", vec![]);
        let name_of = |id: &AgentId| {
            if id.as_str() == "a1" {
                "Ada".to_owned()
            } else {
                "An agent".to_owned()
            }
        };
        let now = 1_764_547_200_000; // 2025-12-01 00:00 UTC

        let quiet = AgentsStateResult {
            state: AgentsState::Quiet,
            stopped_by: None,
            needs: vec![],
            running: vec![],
            running_agent_ids: vec![],
        };
        let s = home_sentence(&quiet, name_of, now);
        assert_eq!(s.before, "All quiet.");
        assert_eq!(s.sub, "Nobody is working and nothing needs you.");

        let working = AgentsStateResult {
            state: AgentsState::Working,
            stopped_by: None,
            needs: vec![],
            running: vec![make_run("r1", "a1", RunStatus::Running)],
            running_agent_ids: vec![ada.id.clone()],
        };
        let s = home_sentence(&working, name_of, now);
        assert_eq!(s.before, "One agent is at work.");
        assert_eq!(s.sub, "Nothing needs you right now.");

        let needs = AgentsStateResult {
            state: AgentsState::Needs,
            stopped_by: None,
            needs: vec![
                NeedItem::Approval {
                    approval: Box::new(make_approval("ap1", "a1", "Run migration")),
                },
                NeedItem::FailedRun {
                    run: make_run("r2", "a1", RunStatus::Failed),
                },
            ],
            running: vec![make_run("r1", "a1", RunStatus::Running)],
            running_agent_ids: vec![ada.id.clone()],
        };
        let s = home_sentence(&needs, name_of, now);
        assert_eq!(s.underlined, "Two things");
        assert_eq!(s.after, " need you.");
        assert_eq!(s.sub, "Ada keeps working in the meantime.");

        let stopped = AgentsStateResult {
            state: AgentsState::Stopped,
            stopped_by: Some(StoppedBy::CompanyBudget),
            needs: vec![NeedItem::CompanyBudget {
                budget: Some(Budget {
                    id: BudgetId::from("b1"),
                    scope: BudgetScope::Company,
                    agent_id: None,
                    team_id: None,
                    limit_e7: 500_000_000, // $50.00
                    warn_percent: 80,
                    hard_stop: true,
                    reservation_e7: 5_000_000,
                    created_at: 0,
                    updated_at: 0,
                }),
            }],
            running: vec![],
            running_agent_ids: vec![],
        };
        let s = home_sentence(&stopped, name_of, now);
        assert_eq!(s.before, "Everything is ");
        assert_eq!(s.underlined, "stopped");
        assert_eq!(s.after, ".");
        assert!(s.sub.contains("$50.00"), "{}", s.sub);
    }

    #[test]
    fn agent_line_prioritises_holds_and_waiting_over_running() {
        let held = make_agent(
            "a1",
            "Ada",
            vec![AgentHold::BudgetReached {
                budget_id: BudgetId::from("b1"),
                scope: BudgetScope::Agent,
            }],
        );
        let run = make_run("r1", "a1", RunStatus::Running);
        let line = agent_line(
            &held,
            &AgentLineContext {
                running_run: Some(&run),
                task_title: Some("Fix login"),
                pending_approvals: 0,
                now_ms: 100_000,
                waiting_for: None,
                zone: &TimeZone::UTC,
            },
        );
        assert_eq!(line.text, "Held, budget used up");
        assert!(line.needs_you);
        assert_eq!(line.ring, Some(FaceRing::You));

        let working = make_agent("a2", "Bo", vec![]);
        let line = agent_line(
            &working,
            &AgentLineContext {
                running_run: Some(&run),
                task_title: Some("Fix login"),
                pending_approvals: 0,
                now_ms: 100_000,
                waiting_for: None,
                zone: &TimeZone::UTC,
            },
        );
        assert_eq!(line.text, "Fix login");
        assert!(!line.needs_you);
        assert_eq!(line.ring, Some(FaceRing::Working));

        let idle = make_agent("a3", "Cy", vec![]);
        let line = agent_line(
            &idle,
            &AgentLineContext {
                running_run: None,
                task_title: None,
                pending_approvals: 0,
                now_ms: 100_000,
                waiting_for: None,
                zone: &TimeZone::UTC,
            },
        );
        assert_eq!(line.text, "Engineer, idle");
        assert!(!line.needs_you);
        assert_eq!(line.ring, None);
    }

    #[test]
    fn format_money_and_latest_step_behave_as_expected() {
        assert_eq!(format_money_e7(125_000_000), "$12.50");
        assert_eq!(format_money_e7(123_000), "$0.02");
        assert_eq!(format_money_e7(1), "$0.01");
        assert_eq!(format_money_e7(10_050_000), "$1.01");
        assert_eq!(format_money_e7(-123_000), "-$0.02");
        assert_eq!(format_money_e7(0), "$0.00");

        let entries = vec![
            RunLogEntry {
                seq: 1,
                at: 10,
                event: RunEvent::Started { pid: 42 },
            },
            RunLogEntry {
                seq: 2,
                at: 20,
                event: RunEvent::ToolCall {
                    name: "Bash".into(),
                    summary: "cargo test".into(),
                },
            },
        ];
        assert_eq!(latest_step(&entries), "Running the tests.");
        assert_eq!(latest_step(&[]), "Working.");

        let secret = vec![RunLogEntry {
            seq: 1,
            at: 1,
            event: RunEvent::ToolCall {
                name: "Bash".into(),
                summary: "API_KEY=secret echo hello".into(),
            },
        }];
        let line = latest_step(&secret);
        assert!(!line.contains("secret"), "{line}");
        assert!(line.contains("API_KEY="), "{line}");

        let url = vec![RunLogEntry {
            seq: 1,
            at: 1,
            event: RunEvent::ToolCall {
                name: "WebFetch".into(),
                summary: "https://user:pw@example.com/private/path".into(),
            },
        }];
        let page = latest_step(&url);
        assert!(page.contains("example.com"), "{page}");
        assert!(!page.contains("pw"), "{page}");
        assert!(!page.contains("private"), "{page}");
    }

    #[test]
    fn proposal_title_strips_md_without_caring_about_case() {
        let mut proposal = MemoryProposal {
            id: "p".into(),
            path: "knowledge/Refunds.MD".into(),
            content: String::new(),
            author: MemoryAuthor {
                name: "Ada".into(),
                id: "a1".into(),
            },
            message: String::new(),
            created_at: 0,
        };
        assert_eq!(proposal_title(&proposal), "Refunds");
        proposal.path = "knowledge/Refunds.Md".into();
        assert_eq!(proposal_title(&proposal), "Refunds");
        proposal.path = ".md".into();
        assert_eq!(proposal_title(&proposal), ".md");
    }

    #[test]
    fn sidebar_count_ignores_approvals_that_are_not_pending() {
        let pending = make_approval("ap1", "a1", "One");
        let mut decided = make_approval("ap2", "a1", "Two");
        decided.status = ApprovalStatus::Approved;
        assert_eq!(pending_by_agent(&[pending, decided], "a1"), 1);
        assert_eq!(pending_by_agent(&[], "a1"), 0);
    }

    #[test]
    fn finished_today_and_pause_clocks_follow_the_given_offset() {
        use jiff::civil::date;
        use jiff::tz::Offset;

        let plus_ten = TimeZone::fixed(Offset::from_hours(10).unwrap());
        let now = date(2024, 6, 15)
            .at(12, 0, 0, 0)
            .to_zoned_datetime(plus_ten.clone())
            .unwrap()
            .timestamp()
            .as_millisecond();
        // 2024-06-14 20:00 UTC is 2024-06-15 06:00 at UTC+10, so it is today there and not in UTC.
        let mut early = make_run("r-early", "a1", RunStatus::Succeeded);
        early.finished_at = Some(
            date(2024, 6, 14)
                .at(20, 0, 0, 0)
                .to_zoned_datetime(TimeZone::UTC)
                .unwrap()
                .timestamp()
                .as_millisecond(),
        );
        let local = finished_today(std::slice::from_ref(&early), now, 5, &plus_ten);
        assert_eq!(local.len(), 1);
        let utc = finished_today(std::slice::from_ref(&early), now, 5, &TimeZone::UTC);
        assert!(utc.is_empty());

        let until = date(2024, 6, 15)
            .at(15, 20, 0, 0)
            .to_zoned_datetime(plus_ten.clone())
            .unwrap()
            .timestamp()
            .as_millisecond();
        assert_eq!(clock_time(until, now, &plus_ten), "15:20");
        let tomorrow = date(2024, 6, 16)
            .at(15, 20, 0, 0)
            .to_zoned_datetime(plus_ten.clone())
            .unwrap()
            .timestamp()
            .as_millisecond();
        assert_eq!(clock_time(tomorrow, now, &plus_ten), "16 Jun 15:20");
        assert!(!clock_time(until, now, &plus_ten).contains("UTC"));
    }

    #[test]
    fn refresh_intent_reconnects_only_when_disconnected() {
        assert_eq!(
            refresh_intent(&ConnectionStatus::Connected),
            RefreshIntent::Reload
        );
        assert_eq!(
            refresh_intent(&ConnectionStatus::Disconnected("closed".into())),
            RefreshIntent::Reconnect
        );
        assert_eq!(
            refresh_intent(&ConnectionStatus::Reconnecting),
            RefreshIntent::Wait
        );
        assert_eq!(
            refresh_intent(&ConnectionStatus::Connecting),
            RefreshIntent::Wait
        );
    }

    #[test]
    fn connect_changed_is_stored_and_not_drawn_as_a_screen() {
        use zerohead_core::connect::{ConnectStatus, InstallEvent, InstallEventFrame, RelayState};
        let mut app = AppState::default();
        let status = ConnectStatus {
            linked: false,
            service_url: None,
            computer_id: None,
            account: None,
            relay: RelayState::NotLinked,
            detail: None,
            retry_at: None,
            devices: vec![],
            pairing: None,
        };
        let _ = app.apply_install_event(&InstallEventFrame {
            seq: 1,
            event: InstallEvent::ConnectChanged {
                status: Box::new(status.clone()),
            },
        });
        assert_eq!(app.connect_status, Some(status));
        assert_eq!(app.screen, Screen::Home);
    }

    #[test]
    fn update_changed_moves_settings_and_home_without_a_reload() {
        use zerohead_core::connect::{InstallEvent, InstallEventFrame};
        use zerohead_core::update::UpdatePhase;
        let mut app = AppState::default();
        assert!(app.settings.updates.data.is_none());
        let mut status = crate::updates::sample::status();
        status.phase = UpdatePhase::Waiting {
            version: "0.2.0".into(),
        };
        status.runs_going = 1;
        let frame = |status: &zerohead_core::update::UpdateStatus, seq| InstallEventFrame {
            seq,
            event: InstallEvent::UpdateChanged {
                status: Box::new(status.clone()),
            },
        };
        let _ = app.apply_install_event(&frame(&status, 1));
        assert_eq!(
            app.settings
                .updates
                .data
                .as_ref()
                .and_then(crate::updates::holding_words)
                .as_deref(),
            Some("Holding new runs to update zerohead. 1 run is still going.")
        );
        // The event is not a screen, and the control socket's copy of it is not Settings' either.
        assert_eq!(app.screen, Screen::Home);
        assert!(!app.apply_control_event(&frame(&status, 2)));
        // The hold ends: the line goes.
        status.phase = UpdatePhase::Idle;
        let _ = app.apply_install_event(&frame(&status, 3));
        assert!(
            app.settings
                .updates
                .data
                .as_ref()
                .and_then(crate::updates::holding_words)
                .is_none()
        );
    }

    #[test]
    fn key_navigation_switches_screens_and_more_menu() {
        let mut app = AppState::default();
        assert_eq!(app.screen, Screen::Home);

        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert_eq!(app.screen, Screen::Tasks);

        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(app.more_open);
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.more_open);
        assert_eq!(app.screen, Screen::Projects);

        app.handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
        assert_eq!(app.screen, Screen::Home);

        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            KeyAction::Quit
        );
    }

    #[test]
    fn live_events_update_company_state_in_place() {
        let mut app = AppState {
            active_company_id: Some(CompanyId::from("c1")),
            api_level: 2,
            company_data: CompanyData {
                loaded: true,
                agents: vec![make_agent("a1", "Ada", vec![])],
                ..CompanyData::default()
            },
            ..AppState::default()
        };
        let started = EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 1,
            event: Event::RunStarted {
                run: make_run("r1", "a1", RunStatus::Running),
            },
        };
        app.apply_event(&started);
        assert_eq!(app.agents_state().unwrap().state, AgentsState::Working);

        let failed = EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 2,
            event: Event::RunFinished {
                run: make_run("r1", "a1", RunStatus::Failed),
            },
        };
        app.apply_event(&failed);
        assert_eq!(app.agents_state().unwrap().state, AgentsState::Needs);
        assert_eq!(app.company_data.unseen_failed.len(), 1);
    }

    #[test]
    fn an_older_server_does_not_keep_a_failed_run_as_unseen() {
        let mut app = AppState {
            active_company_id: Some(CompanyId::from("c1")),
            api_level: 0,
            company_data: CompanyData {
                loaded: true,
                ..CompanyData::default()
            },
            ..AppState::default()
        };
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 1,
            event: Event::RunFinished {
                run: make_run("r1", "a1", RunStatus::Failed),
            },
        });
        assert!(app.company_data.unseen_failed.is_empty());
    }

    #[test]
    fn a_budget_set_or_removed_on_another_device_is_followed() {
        let budget = |id: &str, limit: i64| Budget {
            id: BudgetId::from(id),
            scope: BudgetScope::Company,
            agent_id: None,
            team_id: None,
            limit_e7: limit,
            warn_percent: 80,
            hard_stop: true,
            reservation_e7: 0,
            created_at: 0,
            updated_at: 0,
        };
        let mut app = AppState {
            company_data: CompanyData {
                loaded: true,
                budgets: BudgetsListResult {
                    budgets: vec![budget("b1", 10)],
                    fault: None,
                },
                ..CompanyData::default()
            },
            active_company_id: Some(CompanyId::from("c1")),
            ..AppState::default()
        };
        let frame = |seq, event| EventFrame {
            company_id: CompanyId::from("c1"),
            seq,
            event,
        };
        app.apply_event(&frame(
            1,
            Event::BudgetUpdated {
                budget: budget("b1", 20),
            },
        ));
        app.apply_event(&frame(
            2,
            Event::BudgetUpdated {
                budget: budget("b2", 30),
            },
        ));
        let limits: Vec<(String, i64)> = app
            .company_data
            .budgets
            .budgets
            .iter()
            .map(|b| (b.id.to_string(), b.limit_e7))
            .collect();
        assert_eq!(limits, [("b1".to_owned(), 20), ("b2".to_owned(), 30)]);
        app.apply_event(&frame(
            3,
            Event::BudgetDeleted {
                budget_id: BudgetId::from("b1"),
            },
        ));
        assert_eq!(app.company_data.budgets.budgets.len(), 1);
        assert_eq!(app.company_data.budgets.budgets[0].id, BudgetId::from("b2"));
    }

    #[test]
    fn deciding_the_open_approval_leaves_that_page_and_keeps_the_decision() {
        let approval = make_approval("ap1", "a1", "Deploy");
        let mut app = AppState {
            screen: Screen::Approvals,
            company_data: CompanyData {
                loaded: true,
                approvals: vec![approval.clone()],
                ..CompanyData::default()
            },
            ..AppState::default()
        };
        app.follow.open_approval = Some("ap1".into());
        let mut decided = approval;
        decided.status = ApprovalStatus::Approved;
        decided.decided_by = Some("user".into());
        app.apply_action_result(ActionResult::DecideApproval(Box::new(Ok(decided))));
        assert!(app.follow.open_approval.is_none());
        assert!(app.company_data.approvals.is_empty());
        let stored = app.company_data.decided.as_ref().expect("decision kept");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].status, ApprovalStatus::Approved);
    }

    #[test]
    fn a_log_scroll_stays_on_the_page_and_a_live_run_follows_the_end() {
        let mut app = AppState {
            scroll: 50,
            ..AppState::default()
        };
        assert_eq!(log_offset(&app, 10, 4), 6);
        app.tail_follow = true;
        app.scroll = 0;
        assert_eq!(log_offset(&app, 10, 4), 6);
    }

    #[test]
    fn a_loaded_log_keeps_events_already_received_and_drops_the_oldest() {
        let live = RunLogEntry {
            seq: 3,
            at: 0,
            event: RunEvent::Text {
                text: "live".into(),
            },
        };
        let mut existing = vec![
            RunLogEntry {
                seq: 1,
                at: 0,
                event: RunEvent::Text { text: "old".into() },
            },
            live.clone(),
        ];
        merge_run_log(
            &mut existing,
            [RunLogEntry {
                seq: 2,
                at: 0,
                event: RunEvent::Text {
                    text: "loaded".into(),
                },
            }],
        );
        assert_eq!(
            existing.iter().map(|entry| entry.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let many: Vec<_> = (0..2_000)
            .map(|seq| RunLogEntry {
                seq,
                at: 0,
                event: RunEvent::Text { text: "x".into() },
            })
            .chain([RunLogEntry {
                seq: 5_000,
                at: 0,
                event: RunEvent::Text {
                    text: "live".into(),
                },
            }])
            .collect();
        merge_run_log(&mut existing, many);
        assert_eq!(existing.len(), 2_000);
        assert_eq!(existing.first().map(|entry| entry.seq), Some(1));
        assert_eq!(existing.last().map(|entry| entry.seq), Some(5_000));
    }

    #[test]
    fn first_company_screen_handles_input_and_transitions_on_create() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            companies: vec![],
            ..AppState::default()
        };
        assert!(app.is_first_company());

        // Typing 'q' into FirstCompany must NOT quit; it types 'q' into the company name.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert_eq!(app.first_company.name, "q");

        // Ctrl-C always quits.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            KeyAction::Quit
        );

        app.first_company.name = "Acme".into();
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            KeyAction::CreateCompany(CompaniesCreateParams {
                name: "Acme".into(),
            })
        );
        // Repeated Enter while submitting does not send again.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            KeyAction::None
        );

        let created = Company {
            id: CompanyId::from("c1"),
            name: "Acme".into(),
            created_at: 1,
            updated_at: 1,
        };
        assert_eq!(
            app.apply_action_result(ActionResult::CreateCompany(Ok(created.clone()))),
            ActionPostEffect::SubscribeAndLoad(CompanyId::from("c1"))
        );
        assert!(!app.is_first_company());
        assert_eq!(app.active_company_id, Some(CompanyId::from("c1")));
    }

    #[test]
    fn a_team_held_by_its_budget_is_one_line_on_home_that_raises_that_budget() {
        let company_id = CompanyId::from("c1");
        let hold = || AgentHold::BudgetReached {
            budget_id: BudgetId::from("bt"),
            scope: BudgetScope::Team,
        };
        let mut ada = make_agent("a1", "Ada", vec![hold()]);
        ada.team_id = Some(zerohead_core::TeamId::from("t1"));
        let mut bo = make_agent("a2", "Bo", vec![hold()]);
        bo.team_id = Some(zerohead_core::TeamId::from("t1"));
        let line = agent_line(
            &ada,
            &AgentLineContext {
                running_run: None,
                task_title: None,
                pending_approvals: 0,
                now_ms: 100_000,
                waiting_for: None,
                zone: &TimeZone::UTC,
            },
        );
        assert_eq!(line.text, "Held, team budget used up");
        assert!(line.needs_you);
        let design = zerohead_core::Team {
            id: zerohead_core::TeamId::from("t1"),
            name: "Design".into(),
            parent_agent_id: None,
            parent_team_id: None,
            created_at: 1,
            updated_at: 1,
        };
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            companies: vec![Company {
                id: company_id.clone(),
                name: "Acme".into(),
                created_at: 1,
                updated_at: 1,
            }],
            active_company_id: Some(company_id.clone()),
            company_data: CompanyData {
                loaded: true,
                agents: vec![ada, bo],
                teams: vec![design.clone()],
                budgets: BudgetsListResult {
                    budgets: vec![Budget {
                        id: BudgetId::from("bt"),
                        scope: BudgetScope::Team,
                        agent_id: None,
                        team_id: Some(design.id.clone()),
                        limit_e7: 100_000_000,
                        warn_percent: 80,
                        hard_stop: true,
                        reservation_e7: 5_000_000,
                        created_at: 0,
                        updated_at: 0,
                    }],
                    fault: None,
                },
                ..CompanyData::default()
            },
            ..AppState::default()
        };
        app.api_level = crate::spending::TEAM_BUDGET_API_LEVEL;
        let needs = app.agents_state().unwrap().needs;
        assert_eq!(needs.len(), 1, "{needs:?}");
        assert!(
            matches!(&needs[0], NeedItem::HeldTeam { team, .. } if team.name == "Design"),
            "{needs:?}"
        );
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
            KeyAction::None
        );
        match &app.dialog {
            Some(Dialog::Budget(b)) => {
                assert_eq!(b.scope, BudgetScope::Team);
                assert_eq!(b.team_id, Some(design.id.clone()));
                assert_eq!(b.title(), "Raise Design's budget");
                assert_eq!(b.existing_limit_e7, Some(100_000_000));
            }
            other => panic!("expected Budget dialog, got {other:?}"),
        }
    }

    #[test]
    fn home_action_keys_open_dialogs_without_deciding_and_confirm_once() {
        let company_id = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            vec![AgentHold::BudgetReached {
                budget_id: BudgetId::from("b1"),
                scope: BudgetScope::Agent,
            }],
        );
        let approval = make_approval("ap1", "a1", "Deploy release");
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            companies: vec![Company {
                id: company_id.clone(),
                name: "Acme".into(),
                created_at: 1,
                updated_at: 1,
            }],
            active_company_id: Some(company_id.clone()),
            company_data: CompanyData {
                loaded: true,
                agents: vec![ada],
                approvals: vec![approval.clone()],
                budgets: BudgetsListResult {
                    budgets: vec![Budget {
                        id: BudgetId::from("b1"),
                        scope: BudgetScope::Agent,
                        agent_id: Some(AgentId::from("a1")),
                        team_id: None,
                        limit_e7: 100_000_000,
                        warn_percent: 80,
                        hard_stop: true,
                        reservation_e7: 5_000_000,
                        created_at: 0,
                        updated_at: 0,
                    }],
                    fault: Some(SpendFault {
                        raised_at: 10,
                        run_id: None,
                        detail: "db locked".into(),
                    }),
                },
                ..CompanyData::default()
            },
            ..AppState::default()
        };

        // Pressing 'a' opens Approve confirmation dialog — never sends approvals.decide immediately.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert!(matches!(app.dialog, Some(Dialog::Approve(_))));
        // Esc closes without deciding.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            KeyAction::None
        );
        assert!(app.dialog.is_none());

        // SpendFault is at index 0: pressing 'k' opens Acknowledge confirmation dialog.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert!(matches!(app.dialog, Some(Dialog::AcknowledgeFault(_))));
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            KeyAction::None
        );

        // Pressing 'b' opens Raise budget dialog for held agent Ada.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
            KeyAction::None
        );
        match &app.dialog {
            Some(Dialog::Budget(b)) => assert_eq!(b.subject, "Ada"),
            other => panic!("expected Budget dialog, got {other:?}"),
        }
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            KeyAction::None
        );

        // Pressing 'n' opens Create task dialog.
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert!(matches!(app.dialog, Some(Dialog::CreateTask(_))));
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            KeyAction::None
        );
    }

    fn failed_home(api_level: u32) -> AppState {
        let company_id = CompanyId::from("c1");
        let failed = make_run("r-fail", "a1", RunStatus::Failed);
        AppState {
            connection: ConnectionStatus::Connected,
            companies: vec![Company {
                id: company_id.clone(),
                name: "Acme".into(),
                created_at: 1,
                updated_at: 1,
            }],
            active_company_id: Some(company_id),
            api_level,
            company_data: CompanyData {
                loaded: true,
                agents: vec![make_agent("a1", "Ada", vec![])],
                runs: vec![failed.clone()],
                unseen_failed: vec![failed],
                ..CompanyData::default()
            },
            ..AppState::default()
        }
    }

    #[test]
    fn opening_a_failed_run_from_home_marks_it_seen_once() {
        let mut app = failed_home(2);
        match app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            KeyAction::Calls(calls) => {
                assert_eq!(
                    calls
                        .iter()
                        .filter(|call| matches!(call, browse::Call::MarkSeen(_)))
                        .count(),
                    1
                );
            }
            other => panic!("expected one mark seen, got {other:?}"),
        }
        assert_eq!(app.screen, Screen::Runs);
        assert_eq!(app.follow.open_run.as_deref(), Some("r-fail"));
    }

    #[test]
    fn the_runs_list_does_not_mark_seen() {
        let mut app = failed_home(2);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert_eq!(app.screen, Screen::Runs);
        assert!(app.follow.open_run.is_none());
    }

    #[test]
    fn an_older_server_opens_the_failed_run_without_marking_it() {
        let mut app = failed_home(0);
        match app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            KeyAction::Calls(calls) => {
                assert!(
                    calls
                        .iter()
                        .all(|call| !matches!(call, browse::Call::MarkSeen(_)))
                );
            }
            other => panic!("expected a log load and no mark seen, got {other:?}"),
        }
        assert_eq!(app.follow.open_run.as_deref(), Some("r-fail"));
    }

    #[test]
    fn pressing_zero_loads_decided_approvals_once() {
        let mut app = failed_home(2);
        match app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)) {
            KeyAction::Calls(calls) => {
                assert_eq!(calls.len(), 1);
                match &calls[0] {
                    browse::Call::LoadApprovals(params) => assert!(params.status.is_none()),
                    other => panic!("expected approvals.list, got {other:?}"),
                }
            }
            other => panic!("expected the decided load, got {other:?}"),
        }
        assert_eq!(app.screen, Screen::Approvals);
        assert!(app.follow.approvals_inflight);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)),
            KeyAction::None
        );
    }

    #[test]
    fn reject_and_approve_open_the_dialog_and_do_not_decide() {
        let mut app = failed_home(2);
        app.screen = Screen::Approvals;
        app.company_data.decided = Some(vec![]);
        app.company_data
            .approvals
            .push(make_approval("ap1", "a1", "Run database migration"));
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)),
            KeyAction::None
        );
        match &app.dialog {
            Some(Dialog::Approve(dialog)) => {
                assert_eq!(dialog.decision, ApprovalDecision::Rejected);
            }
            other => panic!("expected a reject dialog, got {other:?}"),
        }
        app.dialog = None;
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            KeyAction::None
        );
        match &app.dialog {
            Some(Dialog::Approve(dialog)) => {
                assert_eq!(dialog.decision, ApprovalDecision::Approved);
            }
            other => panic!("expected an approve dialog, got {other:?}"),
        }
    }

    #[test]
    fn a_failed_decided_load_is_not_an_empty_list() {
        let company_id = CompanyId::from("c1");
        let mut app = failed_home(2);
        app.screen = Screen::Approvals;
        app.follow.approvals_inflight = true;
        app.apply_action_result(ActionResult::Approvals {
            company_id: company_id.clone(),
            result: Err(()),
        });
        assert!(app.company_data.decided.is_none());
        assert!(app.company_data.decided_failed);
        assert!(!app.follow.approvals_inflight);

        app.apply_action_result(ActionResult::Approvals {
            company_id: company_id.clone(),
            result: Ok(vec![]),
        });
        assert_eq!(app.company_data.decided.as_ref().map(Vec::len), Some(0));
        assert!(!app.company_data.decided_failed);

        app.apply_action_result(ActionResult::Approvals {
            company_id,
            result: Err(()),
        });
        assert!(app.company_data.decided.is_some());
        assert!(!app.company_data.decided_failed);
    }

    #[test]
    fn deciding_on_home_still_loads_decided_approvals_when_opening_approvals() {
        let ap1 = make_approval("ap1", "a1", "Deploy");
        let mut ap0 = make_approval("ap0", "a1", "Older approval");
        ap0.status = ApprovalStatus::Rejected;
        ap0.decided_by = Some("user".into());

        let mut app = failed_home(2);
        app.company_data.approvals = vec![ap1.clone()];

        let mut approved = ap1.clone();
        approved.status = ApprovalStatus::Approved;
        approved.decided_by = Some("user".into());
        app.apply_action_result(ActionResult::DecideApproval(Box::new(Ok(approved))));
        assert!(app.company_data.approvals.is_empty());

        // Visiting Approvals must still ask the server for the historical decided list.
        match app.handle_key(KeyEvent::new(KeyCode::Char('0'), KeyModifiers::NONE)) {
            KeyAction::Calls(calls) => {
                assert_eq!(calls.len(), 1);
                assert!(matches!(calls[0], browse::Call::LoadApprovals(_)));
            }
            other => panic!("expected LoadApprovals after local decision, got {other:?}"),
        }

        // Even if the server response was slightly stale (ap1 still pending), local decision wins
        // and historical ap0 is kept.
        app.apply_action_result(ActionResult::Approvals {
            company_id: CompanyId::from("c1"),
            result: Ok(vec![ap1, ap0]),
        });
        let list = app.company_data.decided.as_ref().expect("decided loaded");
        assert_eq!(list.len(), 2);
        let kept_ap1 = list.iter().find(|a| a.id.as_str() == "ap1").unwrap();
        assert_eq!(kept_ap1.status, ApprovalStatus::Approved);
        assert!(list.iter().any(|a| a.id.as_str() == "ap0"));
    }

    #[test]
    fn approval_decided_event_leaves_open_approval_and_resets_scroll() {
        let ap1 = make_approval("ap1", "a1", "Deploy");
        let ap2 = make_approval("ap2", "a1", "Migrate");
        let mut app = failed_home(2);
        app.screen = Screen::Approvals;
        app.company_data.approvals = vec![ap1.clone(), ap2];
        app.follow.open_approval = Some("ap1".into());
        app.scroll = 7;

        let mut decided = ap1;
        decided.status = ApprovalStatus::Rejected;
        decided.decided_by = Some("user".into());
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 9,
            event: Event::ApprovalDecided { approval: decided },
        });
        assert!(app.follow.open_approval.is_none());
        assert_eq!(app.scroll, 0);
        // Keys now act on the list rather than being trapped in approval detail.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.follow.open_approval.as_deref(), Some("ap2"));
    }

    #[test]
    fn company_settings_event_updates_the_company_setting() {
        let mut app = failed_home(2);
        app.company_data.own_instructions_company = Some(false);
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 9,
            event: Event::CompanySettingsUpdated {
                settings: zerohead_core::model::CompanySettings {
                    agents_edit_own_instructions: true,
                    ..Default::default()
                },
            },
        });
        assert_eq!(app.company_data.own_instructions_company, Some(true));
        // Another company's settings leave this one alone.
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c2"),
            seq: 10,
            event: Event::CompanySettingsUpdated {
                settings: zerohead_core::model::CompanySettings {
                    agents_edit_own_instructions: false,
                    ..Default::default()
                },
            },
        });
        assert_eq!(app.company_data.own_instructions_company, Some(true));
    }

    /// The company's `agents_full_subagent_control` is read at API level 51 and kept current by
    /// `company.settings_updated`; below that level it stays unknown.
    #[test]
    fn full_subagent_control_company_is_read_at_level_51_and_updated() {
        let mut app = failed_home(crate::team::SUBAGENT_CONTROL_API_LEVEL);
        app.company_data.full_subagent_control_company = Some(false);
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 9,
            event: Event::CompanySettingsUpdated {
                settings: zerohead_core::model::CompanySettings {
                    agents_full_subagent_control: true,
                    ..Default::default()
                },
            },
        });
        assert_eq!(app.company_data.full_subagent_control_company, Some(true));
        let mut app = failed_home(crate::team::SUBAGENT_CONTROL_API_LEVEL - 1);
        assert_eq!(app.company_data.full_subagent_control_company, None);
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 9,
            event: Event::CompanySettingsUpdated {
                settings: zerohead_core::model::CompanySettings {
                    agents_full_subagent_control: true,
                    ..Default::default()
                },
            },
        });
        assert_eq!(app.company_data.full_subagent_control_company, None);
    }

    #[test]
    fn finished_run_end_key_does_not_enable_tail_follow() {
        let mut app = failed_home(2);
        app.screen = Screen::Runs;
        app.follow.open_run = Some("r-fail".into());
        app.scroll_rows.set(20);
        app.tail_follow = false;

        app.handle_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        assert_eq!(app.scroll, 20);
        assert!(!app.tail_follow, "finished run must not enable tail_follow");

        app.scroll = 19;
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.scroll, 20);
        assert!(
            !app.tail_follow,
            "scrolling to bottom of finished run must not enable tail_follow"
        );
    }

    #[test]
    fn team_and_projects_never_mark_failed_runs_seen() {
        let mut app = failed_home(6);
        // Switch to Team (3) and open Ada (who has an unseen failed run)
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            KeyAction::None
        );
        assert_eq!(app.team.open_agent.as_deref(), Some("a1"));
        assert!(app.browse.seen_inflight.is_empty());
        assert_eq!(app.company_data.unseen_failed.len(), 1);

        // Press n on agent detail -> opens Create task dialog pre-assigned to Ada, no RPC
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE)),
            KeyAction::None
        );
        match &app.dialog {
            Some(Dialog::CreateTask(d)) => {
                assert!(d.selected_assignee_label().starts_with("Ada"));
            }
            other => panic!("expected CreateTask dialog, got {other:?}"),
        }
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            KeyAction::None
        );

        // Switch to Projects (6)
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('6'), KeyModifiers::NONE)),
            KeyAction::None
        );
        assert!(app.browse.seen_inflight.is_empty());
        assert_eq!(app.company_data.unseen_failed.len(), 1);
    }

    fn memory_app() -> AppState {
        use zerohead_core::{MemoryAuthor, MemoryChange, MemoryPage, MemoryPageInfo};
        let mut app = failed_home(6);
        app.company_data.memory_pages = vec![MemoryPageInfo {
            path: "decisions/stack.md".into(),
            title: "Stack".into(),
            changed_at: Some(1),
            changed_by: None,
        }];
        app.company_data.proposals = vec![MemoryProposal {
            id: "pr1".into(),
            path: "knowledge/deploy.md".into(),
            content: "# Deploy".into(),
            author: MemoryAuthor {
                id: "agent:a1".into(),
                name: "Ada".into(),
            },
            message: "Add notes".into(),
            created_at: 5,
        }];
        app.memory.pages_cache.insert(
            "decisions/stack.md".into(),
            MemoryPage {
                path: "decisions/stack.md".into(),
                title: "Stack".into(),
                content: "# Stack".into(),
                revision: "rev1".into(),
                changed_at: Some(1),
                changed_by: None,
            },
        );
        app.memory.changes = vec![MemoryChange {
            id: "abc12345".into(),
            author_name: "You".into(),
            author_id: "user".into(),
            message: "Update stack".into(),
            changed_at: 1,
            paths: vec![],
            changed: true,
        }];
        app.memory.changes_loaded = true;
        app
    }

    fn press(app: &mut AppState, code: KeyCode) -> KeyAction {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn calls_in(action: &KeyAction) -> &[Call] {
        match action {
            KeyAction::Calls(calls) | KeyAction::ReloadWith(calls) => calls,
            _ => &[],
        }
    }

    #[test]
    fn memory_screens_never_mark_failed_runs_seen() {
        let mut app = memory_app();
        // The failed run is unseen, and stays that way through every Memory screen and action.
        let mut all_calls: Vec<Call> = Vec::new();
        let mut run = |app: &mut AppState, code: KeyCode| {
            let action = press(app, code);
            all_calls.extend(calls_in(&action).iter().cloned());
        };
        run(&mut app, KeyCode::Char('4'));
        assert_eq!(app.screen, Screen::Memory);
        run(&mut app, KeyCode::Enter); // open the page
        run(&mut app, KeyCode::Char('r'));
        run(&mut app, KeyCode::Char('h')); // its history
        run(&mut app, KeyCode::Enter); // the change's diff
        run(&mut app, KeyCode::Esc);
        run(&mut app, KeyCode::Char('v'));
        run(&mut app, KeyCode::Enter); // the proposal
        run(&mut app, KeyCode::Char('a'));
        run(&mut app, KeyCode::Esc);
        run(&mut app, KeyCode::Char('d'));
        run(&mut app, KeyCode::Esc);
        run(&mut app, KeyCode::Char('/'));
        for ch in "deploy".chars() {
            run(&mut app, KeyCode::Char(ch));
        }
        run(&mut app, KeyCode::Enter);
        assert!(
            all_calls
                .iter()
                .all(|call| !matches!(call, Call::MarkSeen(_))),
            "{all_calls:?}"
        );
        assert!(!all_calls.is_empty(), "the reads were sent");
        assert!(app.browse.seen_inflight.is_empty());
        assert_eq!(app.company_data.unseen_failed.len(), 1);
    }

    #[test]
    fn typing_in_memory_never_quits_navigates_or_refreshes() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('4'));
        // Search box.
        press(&mut app, KeyCode::Char('/'));
        for ch in "q1m?4rc".chars() {
            assert_eq!(press(&mut app, KeyCode::Char(ch)), KeyAction::None);
        }
        assert_eq!(app.screen, Screen::Memory);
        assert_eq!(app.memory.search_input, "q1m?4rc");
        press(&mut app, KeyCode::Esc);
        // Editor.
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Char('n'));
        for ch in "q1m?4rc".chars() {
            assert_eq!(press(&mut app, KeyCode::Char(ch)), KeyAction::None);
        }
        assert!(!app.more_open && !app.help_open);
        assert_eq!(app.screen, Screen::Memory);
        // Ctrl-C still quits from anywhere.
        let quit = app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(quit, KeyAction::Quit);
    }

    #[test]
    fn a_held_enter_on_a_memory_confirmation_sends_once() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('4'));
        press(&mut app, KeyCode::Enter); // the page
        // Delete waits until the page has been read, so the revision it sends is current.
        press(&mut app, KeyCode::Char('x'));
        assert!(app.memory.overlay.is_none());
        let page = app.memory.pages_cache["decisions/stack.md"].clone();
        app.apply_action_result(ActionResult::MemoryPageRead {
            company_id: CompanyId::from("c1"),
            path: "decisions/stack.md".into(),
            result: Ok(page),
        });
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Tab); // to Delete page
        let mut sent = 0;
        for _ in 0..6 {
            sent += calls_in(&press(&mut app, KeyCode::Enter))
                .iter()
                .filter(|c| matches!(c, Call::DeleteMemoryPage(_)))
                .count();
        }
        assert_eq!(sent, 1);
    }

    /// The calls a held key may send: reads, loads, and the one permitted `runs.mark_seen` on
    /// opening a failed run. Everything else writes or wakes.
    fn is_read_only(call: &Call) -> bool {
        matches!(
            call,
            Call::MarkSeen(_)
                | Call::LoadComments(_)
                | Call::LoadRunLog { .. }
                | Call::LoadApprovals(_)
                | Call::ReadMemoryPage(_)
                | Call::SearchMemory(_)
                | Call::LoadMemoryChanges(_)
                | Call::LoadSkills(_)
                | Call::ReadSkill(_)
                | Call::LoadMemoryDiff(_)
                | Call::Settings(
                    crate::settings::SettingsCall::LoadDevices
                        | crate::settings::SettingsCall::LoadConnect
                        | crate::settings::SettingsCall::LoadTools
                        | crate::settings::SettingsCall::Update(crate::updates::UpdateCall::Load)
                        | crate::settings::SettingsCall::OpenRouter(
                            crate::openrouter::OpenRouterCall::Load
                        )
                        | crate::settings::SettingsCall::Composio(
                            crate::composio::ComposioCall::Load
                        ),
                )
                | Call::Computers(crate::settings::ComputersCall::List)
        )
    }

    fn m8_state() -> AppState {
        use zerohead_core::{RemoteComputer, RemoteId};
        let mut app = memory_app();
        app.api_level = 7;
        app.computers.local_api_level = 7;
        app.computers.remotes = vec![RemoteComputer {
            id: RemoteId::from("rem1"),
            name: "Home".into(),
            computer_id: "c1".into(),
            device_id: "d1".into(),
            added_at: 1,
            last_connected_at: None,
        }];
        app
    }

    #[test]
    fn the_switcher_opens_with_c_only_when_there_is_something_to_switch_to() {
        let mut app = m8_state();
        press(&mut app, KeyCode::Char('C'));
        assert!(app.computers.picker.is_some());
        press(&mut app, KeyCode::Esc);
        assert!(app.computers.picker.is_none());
        // No remembered computer, or a computer older than level 7: no switcher at all.
        let mut none = m8_state();
        none.computers.remotes.clear();
        press(&mut none, KeyCode::Char('C'));
        assert!(none.computers.picker.is_none());
        let mut old = m8_state();
        old.computers.local_api_level = 6;
        press(&mut old, KeyCode::Char('C'));
        assert!(old.computers.picker.is_none());
    }

    #[test]
    fn picking_a_computer_switches_once_and_a_held_enter_after_it_does_nothing() {
        let mut app = m8_state();
        press(&mut app, KeyCode::Char('C'));
        press(&mut app, KeyCode::Char('j'));
        let action = press(&mut app, KeyCode::Enter);
        assert_eq!(
            action,
            KeyAction::SwitchComputer(Some(zerohead_core::RemoteId::from("rem1")))
        );
        assert!(app.computers.picker.is_none());
        // The new computer's state starts with the key held: Enter and Space send nothing, and
        // any other key lets the next one through.
        let next = crate::computers::fresh(&app, Some(zerohead_core::RemoteId::from("rem1")));
        let mut next = next;
        for _ in 0..30 {
            assert_eq!(press(&mut next, KeyCode::Enter), KeyAction::None);
            assert_eq!(press(&mut next, KeyCode::Char(' ')), KeyAction::None);
        }
        assert!(next.computers.held);
        press(&mut next, KeyCode::Char('j'));
        assert!(!next.computers.held);
        // Picking the computer already on show switches nothing.
        let mut here = m8_state();
        press(&mut here, KeyCode::Char('C'));
        assert_eq!(press(&mut here, KeyCode::Enter), KeyAction::None);
    }

    #[test]
    fn a_computer_with_a_problem_has_no_screens_and_offers_the_way_back() {
        let mut app = m8_state();
        let id = zerohead_core::RemoteId::from("rem1");
        let mut shown = crate::computers::problem_state(
            &app,
            Some(id.clone()),
            "Home".into(),
            crate::problems::classify_close(Some(4002), ""),
            None,
        );
        shown.computers.held = false;
        // A screen key does nothing; the way back and Try again are offered.
        assert_eq!(press(&mut shown, KeyCode::Char('2')), KeyAction::None);
        assert_eq!(shown.screen, Screen::Home);
        assert_eq!(
            press(&mut shown, KeyCode::Char('r')),
            KeyAction::SwitchComputer(Some(id.clone()))
        );
        assert_eq!(
            press(&mut shown, KeyCode::Char('s')),
            KeyAction::SwitchComputer(None)
        );
        // What the owner has to act on is never retried.
        let mut refused = crate::computers::problem_state(
            &app,
            Some(id),
            "Home".into(),
            crate::problems::classify_close(Some(4401), "device_refused"),
            Some("d1".into()),
        );
        refused.computers.held = false;
        assert_eq!(press(&mut refused, KeyCode::Char('r')), KeyAction::None);
        assert_eq!(
            press(&mut refused, KeyCode::Esc),
            KeyAction::SwitchComputer(None)
        );
        assert_eq!(press(&mut refused, KeyCode::Char('q')), KeyAction::Quit);
        app.computers.phase = crate::computers::Phase::Ready;
    }

    #[test]
    fn a_remembered_computer_that_goes_away_brings_the_owner_back_to_this_one() {
        use zerohead_core::connect::{InstallEvent, InstallEventFrame};
        let mut app = m8_state();
        app.computers.active = Some(zerohead_core::RemoteId::from("rem1"));
        let other = InstallEventFrame {
            seq: 1,
            event: InstallEvent::RemotesChanged { remotes: vec![] },
        };
        assert!(app.apply_control_event(&other));
        // A list that still has it changes nothing for the owner.
        let mut still = m8_state();
        still.computers.active = Some(zerohead_core::RemoteId::from("rem1"));
        let same = InstallEventFrame {
            seq: 2,
            event: InstallEvent::RemotesChanged {
                remotes: still.computers.remotes.clone(),
            },
        };
        assert!(!still.apply_control_event(&same));
    }

    /// Nothing that writes, and no switch of computer: a switch closes everything on show and
    /// dials another computer through the relay, so a held key must never reach one. Only the
    /// press the owner makes on purpose may.
    fn is_quiet(action: &KeyAction) -> bool {
        match action {
            KeyAction::None => true,
            KeyAction::Calls(calls) | KeyAction::ReloadWith(calls) => {
                calls.iter().all(is_read_only)
            }
            _ => false,
        }
    }

    /// Nothing was sent, so a held key that walks on and then switches by a fresh Enter is the
    /// owner's own presses (a confirmation closed by Go back, then Enter on a row).
    fn writes_nothing(action: &KeyAction) -> bool {
        is_quiet(action) || matches!(action, KeyAction::SwitchComputer(_))
    }

    /// The answer a server gives when a call succeeds, fed back as the program's loop does. The
    /// follow-up reads it asks for are not sent: they are reads.
    fn answer_ok(app: &mut AppState, action: &KeyAction) {
        use crate::settings::{ComputersCall, ComputersResult, SettingsCall, SettingsResult};
        use zerohead_core::RemoteComputer;
        for call in calls_in(action) {
            let status = || Box::new(app_status(app));
            let result = match call {
                Call::Settings(SettingsCall::Revoke { device_id }) => {
                    ActionResult::Settings(Box::new(SettingsResult::Revoked {
                        device_id: device_id.clone(),
                        result: Ok(()),
                    }))
                }
                Call::Settings(
                    SettingsCall::SetAllowed { .. } | SettingsCall::RemoveConnectDevice { .. },
                ) => ActionResult::Settings(Box::new(SettingsResult::Access(Ok(status())))),
                Call::Settings(SettingsCall::Account { .. }) => {
                    ActionResult::Settings(Box::new(SettingsResult::Account(Ok(status()))))
                }
                Call::Settings(SettingsCall::Update(update)) => {
                    let status = app.settings.updates.data.clone().unwrap();
                    ActionResult::Settings(Box::new(SettingsResult::Update(
                        update.clone(),
                        Ok(Box::new(status)),
                    )))
                }
                Call::Settings(SettingsCall::PairCancel) => {
                    ActionResult::Settings(Box::new(SettingsResult::PairCancelled(Ok(status()))))
                }
                Call::Settings(
                    SettingsCall::CheckTool { harness }
                    | SettingsCall::ConnectTool { harness, .. }
                    | SettingsCall::DisconnectTool { harness }
                    | SettingsCall::InstallTool { harness, .. },
                ) => {
                    let action = match call {
                        Call::Settings(SettingsCall::CheckTool { .. }) => {
                            crate::settings::ToolAction::Check
                        }
                        Call::Settings(SettingsCall::ConnectTool { .. }) => {
                            crate::settings::ToolAction::Connect
                        }
                        Call::Settings(SettingsCall::DisconnectTool { .. }) => {
                            crate::settings::ToolAction::Disconnect
                        }
                        _ => crate::settings::ToolAction::Install,
                    };
                    let info = app
                        .settings
                        .tools
                        .data
                        .as_ref()
                        .and_then(|tools| tools.iter().find(|t| t.harness == *harness))
                        .cloned()
                        .unwrap();
                    ActionResult::Settings(Box::new(SettingsResult::Tool {
                        harness: *harness,
                        action,
                        result: Ok(Box::new((info, None))),
                    }))
                }
                Call::Computers(ComputersCall::Add { .. }) => ActionResult::Computers(Box::new(
                    ComputersResult::Added(Ok(remote("rem9", "Added"))),
                )),
                Call::Computers(ComputersCall::Rename { remote_id, name }) => {
                    ActionResult::Computers(Box::new(ComputersResult::Renamed(Ok(
                        RemoteComputer {
                            id: remote_id.clone(),
                            ..remote("rem1", name)
                        },
                    ))))
                }
                Call::Computers(ComputersCall::Remove { remote_id }) => {
                    ActionResult::Computers(Box::new(ComputersResult::Removed {
                        remote_id: remote_id.clone(),
                        result: Ok(()),
                    }))
                }
                Call::Settings(SettingsCall::OpenRouter(call)) => {
                    let set = !matches!(call, crate::openrouter::OpenRouterCall::Remove);
                    ActionResult::Settings(Box::new(SettingsResult::OpenRouter(
                        call.asked(),
                        Ok(zerohead_core::OpenRouterStatus {
                            key: zerohead_core::OpenRouterKeyState { set },
                            verified_at: set.then_some(1),
                            error: None,
                        }),
                    )))
                }
                Call::Settings(SettingsCall::Composio(call)) => {
                    let mut status = app.settings.composio.data.clone().unwrap_or_default();
                    match call {
                        crate::composio::ComposioCall::SetKey(_) => status.key.set = true,
                        crate::composio::ComposioCall::Remove => status.key.set = false,
                        crate::composio::ComposioCall::SetTriggers(on) => status.triggers.on = *on,
                        _ => {}
                    }
                    ActionResult::Settings(Box::new(SettingsResult::Composio(
                        call.asked(),
                        Ok(crate::composio::ComposioAnswer {
                            status,
                            test_ok: Some(true),
                            cli: None,
                        }),
                    )))
                }
                _ => continue,
            };
            let _ = app.apply_action_result(result);
        }
    }

    fn app_status(app: &AppState) -> zerohead_core::connect::ConnectStatus {
        app.settings
            .connect
            .data
            .as_ref()
            .map(|d| d.status.clone())
            .unwrap()
    }

    fn remote(id: &str, name: &str) -> zerohead_core::RemoteComputer {
        zerohead_core::RemoteComputer {
            id: zerohead_core::RemoteId::from(id),
            name: name.into(),
            computer_id: "comp1".into(),
            device_id: "cdev1".into(),
            added_at: 1,
            last_connected_at: None,
        }
    }

    /// Every writing action of Settings, Agent tools and Other computers sits two keys deep and
    /// needs data, so the sweep above (one opener per screen) cannot reach it: open a section,
    /// choose a row, press the action, then hold Enter and Space.
    #[test]
    fn a_held_key_sends_nothing_after_any_settings_action() {
        let mut base = memory_app();
        crate::settings::sample::load_into(&mut base, zerohead_core::now_ms());
        let sections: [(char, &[char]); 7] = [
            ('i', &['s', 't', 'x', 'g']),
            ('t', &['c', 'o', 'i', 'd', 'p']),
            ('u', &['c', 'u', 'o', 'n', 'a']),
            ('d', &['x']),
            ('a', &['f', 'x']),
            ('p', &['g', 'x', 'l']),
            ('o', &['n', 'e', 'x', 'r']),
        ];
        let mut sent = 0;
        let mut sent_by = std::collections::BTreeSet::new();
        for (section, actions) in sections {
            for action in actions {
                // Pressing the mode it already has sends nothing, so `n` is tried from Off.
                let mut base = base.clone();
                if section == 'u' && *action == 'n' {
                    base.settings.updates.data.as_mut().unwrap().mode = UpdateMode::Off;
                }
                // Settings → Composio, with a key and triggers that can be turned on.
                if section == 'i' {
                    base.api_level = crate::composio::TRIGGERS_API_LEVEL;
                    base.settings
                        .note_composio_status(&zerohead_core::ComposioStatus {
                            key: zerohead_core::ComposioKeyState { set: true },
                            verified_at: None,
                            error: None,
                            triggers: zerohead_core::TriggersStatus {
                                on: false,
                                linked: true,
                                since: None,
                            },
                        });
                }
                for rows in 0..3 {
                    for enter_as_action in [false, true] {
                        let mut app = base.clone();
                        press(&mut app, KeyCode::Char(','));
                        press(&mut app, KeyCode::Char(section));
                        for _ in 0..rows {
                            press(&mut app, KeyCode::Char('j'));
                        }
                        let first = if enter_as_action {
                            press(&mut app, KeyCode::Enter)
                        } else {
                            press(&mut app, KeyCode::Char(*action))
                        };
                        let sent_first = !is_quiet(&first);
                        if sent_first {
                            sent += 1;
                            sent_by.insert((section, *action));
                        }
                        // The call may have succeeded before the key repeats (a fast server).
                        answer_ok(&mut app, &first);
                        // The press itself may have sent one call. Held, it sends nothing more,
                        // and switches nothing.
                        for repeat in 0..60 {
                            for held in [KeyCode::Enter, KeyCode::Char(' ')] {
                                let next = press(&mut app, held);
                                assert!(
                                    if sent_first {
                                        is_quiet(&next)
                                    } else {
                                        writes_nothing(&next)
                                    },
                                    "repeat {repeat} of {held:?} after {section}{action} on row {rows} sent {next:?}"
                                );
                            }
                        }
                        // A confirmation or form reached with Tab and pressed once sends at most
                        // that once; the held key after it sends nothing.
                        let mut app = base.clone();
                        press(&mut app, KeyCode::Char(','));
                        press(&mut app, KeyCode::Char(section));
                        for _ in 0..rows {
                            press(&mut app, KeyCode::Char('j'));
                        }
                        press(&mut app, KeyCode::Char(*action));
                        for ch in "ab".chars() {
                            press(&mut app, KeyCode::Char(ch));
                        }
                        let mut sent_at_button = false;
                        for _ in 0..8 {
                            press(&mut app, KeyCode::Tab);
                            let at_button = press(&mut app, KeyCode::Enter);
                            if !is_quiet(&at_button) {
                                sent += 1;
                                sent_by.insert((section, *action));
                                sent_at_button = true;
                                answer_ok(&mut app, &at_button);
                                break;
                            }
                        }
                        for repeat in 0..60 {
                            for held in [KeyCode::Enter, KeyCode::Char(' ')] {
                                let next = press(&mut app, held);
                                assert!(
                                    if sent_at_button {
                                        is_quiet(&next)
                                    } else {
                                        writes_nothing(&next)
                                    },
                                    "repeat {repeat} of {held:?} after Tab and Enter on {section}{action} row {rows} sent {next:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
        // The sweep did reach writing actions (a sweep that never sends proves nothing).
        assert!(sent > 20, "only {sent} presses sent anything");
        // Every key of Settings → Updates really sent, the mode keys included.
        for action in ['c', 'u', 'o', 'n', 'a'] {
            assert!(
                sent_by.contains(&('u', action)),
                "{action} on Updates never sent a call"
            );
        }
        for action in ['s', 't', 'x', 'g'] {
            assert!(
                sent_by.contains(&('i', action)),
                "{action} on Composio never sent a call"
            );
        }
    }

    /// Opens Settings → Other computers on the row of the remembered computer, in a state that
    /// has the data the sample carries.
    fn on_other_computers() -> AppState {
        let mut app = memory_app();
        crate::settings::sample::load_into(&mut app, zerohead_core::now_ms());
        press(&mut app, KeyCode::Char(','));
        press(&mut app, KeyCode::Char('o'));
        press(&mut app, KeyCode::Char('j'));
        app
    }

    #[test]
    fn a_held_enter_after_a_renamed_computer_switches_nothing() {
        let mut app = on_other_computers();
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Char('x'));
        let mut sent = KeyAction::None;
        for _ in 0..4 {
            press(&mut app, KeyCode::Tab);
            sent = press(&mut app, KeyCode::Enter);
            if !calls_in(&sent).is_empty() {
                break;
            }
        }
        assert!(!is_quiet(&sent), "the form never sent: {sent:?}");
        answer_ok(&mut app, &sent);
        assert!(app.settings.overlay.is_none(), "the form closes on success");
        for repeat in 0..40 {
            for held in [KeyCode::Enter, KeyCode::Char(' ')] {
                let next = press(&mut app, held);
                assert!(
                    is_quiet(&next),
                    "repeat {repeat} of {held:?} after the rename sent {next:?}"
                );
            }
        }
        // The next deliberate press, after another key, switches as it always did.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('k'));
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            KeyAction::SwitchComputer(Some(_)) | KeyAction::None
        ));
    }

    #[test]
    fn a_held_enter_after_adding_or_removing_a_computer_switches_nothing() {
        // Add: type a code, Tab to the name, Tab to Add computer, press it.
        let mut app = on_other_computers();
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        let sent = press(&mut app, KeyCode::Enter);
        assert!(!is_quiet(&sent), "the form never sent: {sent:?}");
        answer_ok(&mut app, &sent);
        for repeat in 0..40 {
            let next = press(&mut app, KeyCode::Enter);
            assert!(
                is_quiet(&next),
                "repeat {repeat} after the add sent {next:?}"
            );
        }
        // Remove: confirm with Tab and Enter.
        let mut app = on_other_computers();
        press(&mut app, KeyCode::Char('x'));
        let mut sent = KeyAction::None;
        for _ in 0..4 {
            press(&mut app, KeyCode::Tab);
            sent = press(&mut app, KeyCode::Enter);
            if !calls_in(&sent).is_empty() {
                break;
            }
        }
        assert!(!is_quiet(&sent), "the confirmation never sent: {sent:?}");
        answer_ok(&mut app, &sent);
        for repeat in 0..40 {
            let next = press(&mut app, KeyCode::Enter);
            assert!(
                is_quiet(&next),
                "repeat {repeat} after the removal sent {next:?}"
            );
        }
    }

    #[test]
    fn a_held_r_on_a_problem_screen_dials_once() {
        let mut app = m8_state();
        let id = zerohead_core::RemoteId::from("rem1");
        let problem = || crate::problems::classify_close(Some(1006), "");
        let blocked = |app: &AppState| {
            crate::computers::problem_state(
                app,
                Some(id.clone()),
                "Home".into(),
                problem(),
                Some("d1".into()),
            )
        };
        let mut shown = blocked(&app);
        shown.computers.held = false;
        assert_eq!(
            press(&mut shown, KeyCode::Char('r')),
            KeyAction::SwitchComputer(Some(id.clone()))
        );
        // The loop replaces the state with the one the dial ends in (here: a problem again).
        let mut again = blocked(&shown);
        again.computers.held = false;
        for repeat in 0..40 {
            assert_eq!(
                press(&mut again, KeyCode::Char('r')),
                KeyAction::None,
                "repeat {repeat} of r dialled again"
            );
        }
        // Another key ends the hold; the next deliberate r dials once more.
        press(&mut again, KeyCode::Char('2'));
        assert_eq!(
            press(&mut again, KeyCode::Char('r')),
            KeyAction::SwitchComputer(Some(id))
        );
        app.computers.phase = crate::computers::Phase::Ready;
    }

    #[test]
    fn home_says_when_agents_wait_for_the_openrouter_key_and_enter_opens_settings() {
        let mut app = memory_app();
        crate::settings::sample::load_into(&mut app, zerohead_core::now_ms());
        app.company_data.agents.truncate(1);
        let ada = &mut app.company_data.agents[0];
        ada.adapter = AdapterKind::Pi;
        ada.adapter_config = serde_json::json!({"provider": "openrouter", "model": "a/b"});
        ada.status = AgentStatus::Active;
        let ada_id = ada.id.clone();
        app.harnesses = None;
        app.company_data.approvals.clear();
        app.company_data.unseen_failed.clear();
        app.company_data.runs.clear();
        app.company_data.proposals.clear();
        app.screen = Screen::Home;
        // No key known (a computer below level 13): nothing.
        assert!(app.agents_state().unwrap().needs.is_empty());
        // A key set: nothing.
        app.company_data.openrouter_key_set = Some(true);
        assert!(app.agents_state().unwrap().needs.is_empty());
        // No key: one need, with the runs that wait.
        app.company_data.openrouter_key_set = Some(false);
        app.company_data.openrouter_waiting = vec![zerohead_core::OpenRouterWaiting {
            agent_id: ada_id.clone(),
            runs: 3,
        }];
        let need = app.agents_state().unwrap().needs.first().cloned();
        let Some(NeedItem::OpenRouterKeyMissing { agents, runs }) = need else {
            panic!("{need:?}");
        };
        assert_eq!(agents.len(), 1);
        assert_eq!(runs.get(&ada_id), Some(&3));
        assert_eq!(
            openrouter_waiting_words(&agents, &runs),
            format!(
                "{} has 3 runs waiting for OpenRouter. They start when you add a key; runs older than 7 days are dropped then.",
                agents[0].name
            )
        );
        // `openrouter.changed` with a key: the need goes.
        let _ = app.apply_install_event(&zerohead_core::InstallEventFrame {
            seq: 1,
            event: InstallEvent::OpenRouterChanged {
                status: Box::new(zerohead_core::OpenRouterStatus {
                    key: zerohead_core::OpenRouterKeyState { set: true },
                    verified_at: Some(1),
                    error: None,
                }),
            },
        });
        assert!(app.agents_state().unwrap().needs.is_empty());
        assert_eq!(
            app.settings.openrouter.data.as_ref().map(|s| s.key.set),
            Some(true)
        );
        // Enter on the need opens Settings → OpenRouter.
        app.company_data.openrouter_key_set = Some(false);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Settings);
        assert_eq!(app.settings.section, crate::settings::Section::OpenRouter);
    }

    /// Home's Composio needs (`plan/11` M7): an expired account and a held trigger, in the
    /// app's order, kept current by events, and Enter opens that app's page with reads only.
    #[test]
    fn home_names_expired_composio_apps_and_held_triggers_and_opens_their_page() {
        use crate::composio_app::tests::app_connector;
        use zerohead_core::composio::ComposioAccountStatus;
        let mut app = memory_app();
        app.api_level = crate::composio::TRIGGERS_API_LEVEL;
        app.harnesses = None;
        app.company_data.unseen_failed.clear();
        app.company_data.runs.clear();
        app.company_data.approvals = vec![make_approval("ap1", "a1", "Deploy")];
        let mut slack = app_connector("k3", "Slack", ComposioAccountStatus::Expired);
        slack.enabled = false;
        app.company_data.connectors = vec![
            app_connector("k2", "Gmail", ComposioAccountStatus::Expired),
            app_connector("k1", "Asana", ComposioAccountStatus::Expired),
            slack,
            app_connector("k4", "Notion", ComposioAccountStatus::Active),
        ];
        app.company_data.triggers = vec![crate::triggers::sample::trigger("t1", "k2")];
        app.screen = Screen::Home;
        app.show_all_needs = true;

        let needs = app.agents_state().unwrap().needs;
        let kinds: Vec<String> = needs
            .iter()
            .map(|n| match n {
                NeedItem::Approval { .. } => "approval".into(),
                NeedItem::ComposioExpired { connector } => format!("expired {}", connector.name),
                NeedItem::TriggerHeld { trigger, app_name } => {
                    format!("held {} {app_name}", trigger.id)
                }
                NeedItem::Proposal { .. } => "proposal".into(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "approval",
                "expired Asana",
                "expired Gmail",
                "held t1 Gmail",
                "proposal"
            ]
        );

        // Enter on Asana's line opens its page and sends only reads.
        app.selected_need = 1;
        let action = press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Connectors);
        assert_eq!(app.connectors.open, Some(ConnectorId::from("k1")));
        let calls = calls_in(&action);
        assert!(!calls.is_empty());
        for call in calls {
            match call {
                Call::Connectors { call, .. } => assert!(!call.writes(), "{call:?}"),
                other => assert!(is_read_only(other), "{other:?}"),
            }
        }
        assert!(calls.iter().any(|c| matches!(c,
            Call::Connectors { call: crate::connectors::ConnCall::App(crate::composio_app::AppCall::Triggers(p)), .. }
                if p.connector_id == Some(ConnectorId::from("k1")))));

        // Events keep Home current: the account signed in again, the trigger let go.
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 1,
            event: Event::ConnectorUpdated {
                connector: app_connector("k1", "Asana", ComposioAccountStatus::Active),
            },
        });
        let mut released = crate::triggers::sample::trigger("t1", "k2");
        released.held = None;
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 2,
            event: Event::TriggerUpdated {
                trigger: Box::new(released),
            },
        });
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 3,
            event: Event::ConnectorDeleted {
                connector_id: ConnectorId::from("k2"),
            },
        });
        let needs = app.agents_state().unwrap().needs;
        assert!(
            needs.iter().all(|n| !matches!(
                n,
                NeedItem::ComposioExpired { .. } | NeedItem::TriggerHeld { .. }
            )),
            "{needs:?}"
        );
        // A held trigger again, by its event: the line is back, named by its toolkit now
        // that its connector is gone.
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 4,
            event: Event::TriggerUpdated {
                trigger: Box::new(crate::triggers::sample::trigger("t1", "k2")),
            },
        });
        let needs = app.agents_state().unwrap().needs;
        assert!(
            needs.iter().any(|n| matches!(n,
            NeedItem::TriggerHeld { app_name, .. } if app_name == "gmail")),
            "{needs:?}"
        );
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 5,
            event: Event::TriggerDeleted {
                trigger_id: "t1".into(),
            },
        });
        assert!(app.company_data.triggers.is_empty());
    }

    /// The server deletes a connector's triggers with it and says only `connector.deleted`:
    /// its held trigger must leave Home then, not at the next snapshot.
    #[test]
    fn removing_a_connector_takes_its_held_trigger_off_home() {
        use crate::composio_app::tests::app_connector;
        use zerohead_core::composio::ComposioAccountStatus;
        let mut app = memory_app();
        app.api_level = crate::composio::TRIGGERS_API_LEVEL;
        app.company_data.connectors =
            vec![app_connector("k2", "Gmail", ComposioAccountStatus::Active)];
        app.company_data.triggers = vec![crate::triggers::sample::trigger("t1", "k2")];
        let held = |app: &AppState| {
            app.agents_state()
                .unwrap()
                .needs
                .iter()
                .any(|n| matches!(n, NeedItem::TriggerHeld { .. }))
        };
        assert!(held(&app));
        app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 1,
            event: Event::ConnectorDeleted {
                connector_id: ConnectorId::from("k2"),
            },
        });
        assert!(!held(&app));
        assert!(app.company_data.triggers.is_empty());
    }

    fn toolkit_calls(calls: &[Call]) -> usize {
        use crate::composio_app::AppCall;
        use crate::connectors::ConnCall;
        calls
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    Call::Connectors {
                        call: ConnCall::App(AppCall::Toolkits(_)),
                        ..
                    }
                )
            })
            .count()
    }

    /// Connectors open, `composio.status` asked and not answered, New connector open.
    fn add_open_before_status() -> AppState {
        let mut app = memory_app();
        app.api_level = crate::composio::COMPOSIO_API_LEVEL;
        let action = press(&mut app, KeyCode::Char('8'));
        assert!(calls_in(&action).iter().any(|c| matches!(
            c,
            Call::Settings(crate::settings::SettingsCall::Composio(
                crate::composio::ComposioCall::Load
            ))
        )));
        app.connectors.list = Some(vec![]);
        app.connectors.list_loading = false;
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![]);
        app.connectors.presets_loading = false;
        let action = press(&mut app, KeyCode::Char('n'));
        assert!(matches!(
            app.connectors.overlay,
            Some(crate::connectors::ConnOverlay::Add(_))
        ));
        assert_eq!(toolkit_calls(calls_in(&action)), 0);
        app
    }

    fn key_status(set: bool) -> zerohead_core::ComposioStatus {
        zerohead_core::ComposioStatus {
            key: zerohead_core::ComposioKeyState { set },
            ..Default::default()
        }
    }

    /// New connector opened before `composio.status` came: the apps are asked for as soon as
    /// it comes, by its answer or by `composio.changed`, once, with no key press.
    #[test]
    fn new_connector_opened_early_asks_for_the_apps_when_the_status_comes() {
        use crate::composio::{ComposioAnswer, ComposioAsked};
        let mut app = add_open_before_status();
        let effect = app.apply_action_result(ActionResult::Settings(Box::new(
            crate::settings::SettingsResult::Composio(
                ComposioAsked::Load,
                Ok(ComposioAnswer {
                    status: key_status(true),
                    test_ok: None,
                    cli: None,
                }),
            ),
        )));
        let ActionPostEffect::Calls(calls) = effect else {
            panic!("{effect:?}")
        };
        assert_eq!(toolkit_calls(&calls), 1);
        // Asked once: the same status again asks nothing.
        let calls = app.apply_install_event(&InstallEventFrame {
            seq: 1,
            event: InstallEvent::ComposioChanged {
                status: Box::new(key_status(true)),
            },
        });
        assert_eq!(toolkit_calls(&calls), 0);

        // `composio.changed` alone does it too: the key was saved elsewhere.
        let mut app = add_open_before_status();
        let calls = app.apply_install_event(&InstallEventFrame {
            seq: 1,
            event: InstallEvent::ComposioChanged {
                status: Box::new(key_status(false)),
            },
        });
        assert_eq!(toolkit_calls(&calls), 0);
        let calls = app.apply_install_event(&InstallEventFrame {
            seq: 2,
            event: InstallEvent::ComposioChanged {
                status: Box::new(key_status(true)),
            },
        });
        assert_eq!(toolkit_calls(&calls), 1);
    }

    /// `composio.status` failed: the popup says so, and r asks once more (never by itself).
    #[test]
    fn a_failed_composio_status_in_new_connector_says_so_and_r_tries_again() {
        use crate::composio::{ComposioAsked, ComposioCall};
        let mut app = add_open_before_status();
        let effect = app.apply_action_result(ActionResult::Settings(Box::new(
            crate::settings::SettingsResult::Composio(
                ComposioAsked::Load,
                Err("Composio could not be reached.".into()),
            ),
        )));
        assert_eq!(effect, ActionPostEffect::None);
        let loads = |action: &KeyAction| {
            calls_in(action)
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        Call::Settings(crate::settings::SettingsCall::Composio(ComposioCall::Load))
                    )
                })
                .count()
        };
        let action = press(&mut app, KeyCode::Char('r'));
        assert_eq!(loads(&action), 1);
        assert!(matches!(
            app.connectors.overlay,
            Some(crate::connectors::ConnOverlay::Add(_))
        ));
        // While it goes, r asks nothing more.
        let action = press(&mut app, KeyCode::Char('r'));
        assert_eq!(loads(&action), 0);
    }

    /// The Connectors list shows the month's Composio calls: `composio.accounts` once when the
    /// screen opens and after r, and never below level 11.
    #[test]
    fn connectors_asks_for_the_months_composio_calls_once() {
        use crate::composio_app::AppCall;
        use crate::connectors::ConnCall;
        let accounts = |action: &KeyAction| {
            calls_in(action)
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        Call::Connectors {
                            call: ConnCall::App(AppCall::Accounts(_)),
                            ..
                        }
                    )
                })
                .count()
        };
        let mut app = memory_app();
        app.api_level = crate::composio::COMPOSIO_API_LEVEL;
        assert_eq!(accounts(&press(&mut app, KeyCode::Char('8'))), 1);
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(accounts(&press(&mut app, KeyCode::Char('8'))), 0);
        app.connectors.list = Some(vec![]);
        app.connectors.list_loading = false;
        assert_eq!(accounts(&press(&mut app, KeyCode::Char('r'))), 1);

        let mut old = memory_app();
        old.api_level = crate::composio::COMPOSIO_API_LEVEL - 1;
        assert_eq!(accounts(&press(&mut old, KeyCode::Char('8'))), 0);
    }

    /// A sign-in link lives only on its app's page: leaving Connectors drops it.
    #[test]
    fn leaving_connectors_drops_the_sign_in_link() {
        use crate::composio::SignInLink;
        let mut app = memory_app();
        app.api_level = crate::composio::COMPOSIO_API_LEVEL;
        app.screen = Screen::Connectors;
        let link = || SignInLink::new(["https://", "connect.example.test/x"].concat());
        app.connectors.open = Some(ConnectorId::from("k1"));
        app.connectors.app.link = Some((ConnectorId::from("k1"), link()));
        press(&mut app, KeyCode::Char('1'));
        assert!(app.connectors.app.link.is_none());
        // Home opening another app's page drops one too.
        app.connectors.app.link = Some((ConnectorId::from("k1"), link()));
        let page = crate::composio_app::PageView {
            company_id: &CompanyId::from("c1"),
            api_level: app.api_level,
            composio: None,
        };
        app.connectors
            .open_page(&page, &ConnectorId::from("k2"), None);
        assert!(app.connectors.app.link.is_none());
    }

    /// Every key milestone 7 adds, pressed through the app's own dispatch (where the global
    /// keys are), and where each one lands.
    #[test]
    fn each_new_composio_shortcut_lands_where_it_says() {
        use crate::composio::ComposioCall;
        use crate::composio_app::tests::app_connector;
        use crate::composio_app::{AppCall, Load, TriggerWrite};
        use crate::connectors::{ConnCall, ConnConfirm, ConnOverlay, DetailRow};
        use crate::settings::{ConfirmKind, Overlay, Section, SettingsCall};
        use zerohead_core::composio::ComposioAccountStatus;
        use zerohead_core::connectors::ConnectorToolInfo;
        let ctrl = |app: &mut AppState, ch| {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
        };
        let only = |action: &KeyAction| -> Call {
            let calls = calls_in(action);
            assert_eq!(calls.len(), 1, "{action:?}");
            calls[0].clone()
        };
        let app_call = |action: &KeyAction| -> AppCall {
            match only(action) {
                Call::Connectors {
                    call: ConnCall::App(call),
                    ..
                } => call,
                other => panic!("{other:?}"),
            }
        };
        // A remembered computer, so the global `C` would open the switcher if a key fell through.
        let mut app = m8_state();
        app.api_level = crate::composio::TRIGGERS_API_LEVEL;
        app.settings
            .note_composio_status(&zerohead_core::ComposioStatus {
                key: zerohead_core::ComposioKeyState { set: true },
                verified_at: None,
                error: None,
                triggers: zerohead_core::TriggersStatus {
                    on: true,
                    linked: true,
                    since: None,
                },
            });

        // Settings: `i` is Composio; there `s` the key form, `t` one test, `x` and `g` a question.
        press(&mut app, KeyCode::Char(','));
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(
            (app.screen, app.settings.section),
            (Screen::Settings, Section::Composio)
        );
        press(&mut app, KeyCode::Char('s'));
        assert!(matches!(app.settings.overlay, Some(Overlay::Form(_))));
        press(&mut app, KeyCode::Esc);
        assert!(app.settings.overlay.is_none());
        let action = press(&mut app, KeyCode::Char('t'));
        assert!(matches!(
            only(&action),
            Call::Settings(SettingsCall::Composio(ComposioCall::Test))
        ));
        app.settings.composio_busy = false;
        app.settings.latch = None;
        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(&app.settings.overlay,
            Some(Overlay::Confirm(c)) if c.kind == ConfirmKind::RemoveComposioKey));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('g'));
        assert!(matches!(&app.settings.overlay,
            Some(Overlay::Confirm(c)) if c.kind == ConfirmKind::TriggersOff));
        press(&mut app, KeyCode::Esc);
        assert!(app.settings.overlay.is_none());

        // Connectors: `n` New connector, `/` its search line.
        app.go_screen(Screen::Connectors);
        let k1 = ConnectorId::from("k1");
        let mut gmail = app_connector("k1", "Gmail", ComposioAccountStatus::Active);
        gmail.composio.as_mut().unwrap().account_id = Some("ca_1".into());
        app.connectors.list = Some(vec![gmail]);
        app.connectors.grants = Some(vec![]);
        app.connectors.presets = Some(vec![]);
        app.connectors.app.toolkits = Some(Load::Done(vec![]));
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.connectors.overlay, Some(ConnOverlay::Add(_))));
        press(&mut app, KeyCode::Char('/'));
        assert!(matches!(&app.connectors.overlay, Some(ConnOverlay::Add(f)) if f.searching));
        app.connectors.overlay = None;
        app.connectors.latch = None;

        // The app's page.
        let tool = |name: &str, read_only| ConnectorToolInfo {
            name: name.into(),
            exposed_name: format!("x_gmail_{name}"),
            description: String::new(),
            needs_approval: false,
            read_only,
        };
        let tools = || {
            Load::Done(zerohead_core::composio::ComposioToolkitToolsResult {
                tools: vec![tool("list_emails", true), tool("send_email", false)],
                skipped: vec![],
                skipped_total: 0,
                pinned_version: "20250101_00".into(),
                latest_version: Some("20250601_00".into()),
            })
        };
        app.connectors.open = Some(k1.clone());
        app.connectors.app.tools.insert(k1.clone(), tools());
        app.connectors.app.accounts = Some(Load::Done(
            zerohead_core::composio::ComposioAccountsResult {
                accounts: vec![],
                month: "2026-12".into(),
                calls_this_month: 0,
            },
        ));
        app.connectors.app.triggers.insert(
            k1.clone(),
            Load::Done(vec![crate::triggers::sample::trigger("g1", "k1")]),
        );
        let reset = |app: &mut AppState| {
            app.connectors.overlay = None;
            app.connectors.latch = None;
            app.connectors.app.busy = false;
            app.connectors.app.tools.insert(k1.clone(), tools());
            app.status_notice = None;
        };

        // `t` asks for the tools again.
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('t'))),
            AppCall::Tools(_)
        ));
        reset(&mut app);
        // `C` on an app says it has no credential (the computer switcher stays shut).
        press(&mut app, KeyCode::Char('C'));
        assert!(app.status_notice.is_some());
        assert!(app.computers.picker.is_none());
        reset(&mut app);
        // `i` reconnects: one sign-in.
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('i'))),
            AppCall::Connect(_)
        ));
        reset(&mut app);
        // `d` asks before it disconnects.
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(&app.connectors.overlay,
            Some(ConnOverlay::Confirm(c)) if matches!(c.kind, ConnConfirm::Disconnect { .. })));
        reset(&mut app);
        // `u` updates to the newer version.
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('u'))),
            AppCall::UpdateVersion(_)
        ));
        reset(&mut app);
        // `n` on the page adds a trigger: the types first.
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('n'))),
            AppCall::Types(_)
        ));
        assert!(matches!(
            app.connectors.overlay,
            Some(ConnOverlay::TriggerTypes(_))
        ));
        reset(&mut app);
        // On the trigger's row: `e` changes it, `p` pauses it, `y` lets its hold go.
        app.connectors.detail_index = app
            .connectors
            .detail_rows()
            .iter()
            .position(|r| matches!(r, DetailRow::Trigger(_)))
            .unwrap();
        press(&mut app, KeyCode::Char('e'));
        assert!(matches!(
            app.connectors.overlay,
            Some(ConnOverlay::Trigger(_))
        ));
        reset(&mut app);
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('p'))),
            AppCall::UpdateTrigger {
                what: TriggerWrite::Pause(true),
                ..
            }
        ));
        reset(&mut app);
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Char('y'))),
            AppCall::UpdateTrigger {
                what: TriggerWrite::Release,
                ..
            }
        ));
        reset(&mut app);
        // Enter shows its events (one read), Space hides them again, `x` asks before removing.
        assert!(matches!(
            app_call(&press(&mut app, KeyCode::Enter)),
            AppCall::Events(_)
        ));
        assert!(app.connectors.app.events_open.is_some());
        assert!(calls_in(&press(&mut app, KeyCode::Char(' '))).is_empty());
        assert!(app.connectors.app.events_open.is_none());
        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(&app.connectors.overlay,
            Some(ConnOverlay::Confirm(c)) if matches!(c.kind, ConnConfirm::DeleteTrigger { .. })));
        reset(&mut app);

        // The grant picker: Ctrl-A takes the read-only tools, Ctrl-X clears them.
        press(&mut app, KeyCode::Char('g'));
        assert!(matches!(
            app.connectors.overlay,
            Some(ConnOverlay::Grant(_))
        ));
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        ctrl(&mut app, 'a');
        let picked = |app: &AppState| match &app.connectors.overlay {
            Some(ConnOverlay::Grant(form)) => form.picked.iter().cloned().collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(picked(&app), ["list_emails"]);
        ctrl(&mut app, 'x');
        assert!(picked(&app).is_empty());
        // Space picks the tool the picker is on.
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(picked(&app), ["list_emails"]);
        reset(&mut app);
        app.connectors.open = None;

        // New connector's app step: ←/→ move between Connect and Back.
        app.connectors.app.toolkits =
            Some(Load::Done(vec![zerohead_core::composio::ComposioToolkit {
                slug: "gmail".into(),
                name: "Gmail".into(),
                description: String::new(),
                auth_schemes: vec!["OAUTH2".into()],
                managed_auth_schemes: vec!["OAUTH2".into()],
                latest_version: None,
                featured: true,
            }]));
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Enter);
        let focus = |app: &AppState| match &app.connectors.overlay {
            Some(ConnOverlay::Add(flow)) => flow.focus,
            other => panic!("{other:?}"),
        };
        assert_eq!(focus(&app), crate::connectors::AddFocus::Back);
        press(&mut app, KeyCode::Left);
        assert_eq!(focus(&app), crate::connectors::AddFocus::Connect);
        press(&mut app, KeyCode::Right);
        assert_eq!(focus(&app), crate::connectors::AddFocus::Back);
        reset(&mut app);

        // New connector when `composio.status` failed: `r` asks for it once more.
        app.settings.composio = crate::settings::Load {
            error: Some("Composio could not be reached.".into()),
            asked: true,
            ..Default::default()
        };
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(
            only(&press(&mut app, KeyCode::Char('r'))),
            Call::Settings(SettingsCall::Composio(ComposioCall::Load))
        ));
        assert!(matches!(app.connectors.overlay, Some(ConnOverlay::Add(_))));
    }

    #[test]
    fn home_card_for_a_tool_that_is_not_connected_opens_agent_tools_on_enter() {
        let mut app = memory_app();
        crate::settings::sample::load_into(&mut app, zerohead_core::now_ms());
        // An active agent that uses Cursor, which is not connected.
        app.company_data.agents[0].adapter = AdapterKind::Cursor;
        app.company_data.agents[0].status = AgentStatus::Active;
        app.harnesses = app.settings.tools.data.clone();
        app.company_data.approvals.clear();
        app.company_data.unseen_failed.clear();
        app.company_data.runs.clear();
        app.settings.tools.data = None;
        app.settings.tools.asked = false;
        app.screen = Screen::Home;
        let need = app.agents_state().unwrap().needs.first().cloned();
        assert!(
            matches!(need, Some(NeedItem::ToolNotConnected { .. })),
            "{need:?}"
        );
        let action = press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Settings);
        assert_eq!(app.settings.section, crate::settings::Section::Tools);
        assert!(matches!(
            &action,
            KeyAction::Calls(calls)
                if calls.iter().any(|c| matches!(c, Call::Settings(crate::settings::SettingsCall::LoadTools)))
        ));
    }

    #[test]
    fn a_held_enter_or_space_sends_no_write_on_any_screen() {
        use zerohead_core::governance::SpendFault;
        use zerohead_core::{
            Actor, Project, ProjectId, Task, TaskId, TaskKind, TaskPriority, TaskStatus,
        };
        let mut base = memory_app();
        base.company_data
            .agents
            .push(make_agent("a2", "Bo", vec![]));
        base.company_data.approvals = vec![make_approval("ap1", "a1", "Run migration")];
        base.company_data.projects = vec![Project {
            id: ProjectId::from("p1"),
            name: "Web".into(),
            path: "/tmp/web".into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 1,
            updated_at: 1,
        }];
        base.company_data.projects_known = true;
        base.company_data.tasks = vec![Task {
            id: TaskId::from("t1"),
            number: 1,
            title: "Login redirect".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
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
            created_at: 1,
            updated_at: 1,
            invoked_skill_path: None,
            invocation: None,
        }];
        let mut faulted = base.clone();
        faulted.company_data.budgets.fault = Some(SpendFault {
            raised_at: 1,
            run_id: None,
            detail: "could not write".into(),
        });

        // Every screen (the number keys), then a key that opens something on it, then the held key.
        let screens = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', ','];
        let openers = [
            None,
            Some('n'),
            Some('e'),
            Some('b'),
            Some('a'),
            Some('d'),
            Some('R'),
            Some('p'),
            Some('w'),
            Some('x'),
            Some('u'),
            Some('/'),
            Some('v'),
            Some('h'),
            Some('l'),
            Some('c'),
        ];
        for app in [&base, &faulted] {
            for screen in screens {
                for opener in openers {
                    for held in [KeyCode::Enter, KeyCode::Char(' ')] {
                        let mut app = app.clone();
                        press(&mut app, KeyCode::Char(screen));
                        // A second Enter on the list opens the first item (a task, an agent, a page),
                        // which is what a held key does on its way.
                        if let Some(ch) = opener {
                            press(&mut app, KeyCode::Char(ch));
                        }
                        for repeat in 0..60 {
                            let action = press(&mut app, held);
                            let wrote = match &action {
                                KeyAction::DecideApproval(_)
                                | KeyAction::AcknowledgeFault(_)
                                | KeyAction::SetBudget(_)
                                | KeyAction::CreateTask(_)
                                | KeyAction::CreateCompany(_) => true,
                                KeyAction::Calls(calls) | KeyAction::ReloadWith(calls) => {
                                    !calls.iter().all(is_read_only)
                                }
                                _ => false,
                            };
                            assert!(
                                !wrote,
                                "repeat {repeat} of {held:?} after {screen:?} then {opener:?} sent {action:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn four_goes_back_to_the_list_and_home_opens_the_waiting_proposal() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('4'));
        press(&mut app, KeyCode::Enter);
        assert!(app.memory.open_path.is_some());
        press(&mut app, KeyCode::Char('4'));
        assert!(app.memory.open_path.is_none());
        assert_eq!(app.screen, Screen::Memory);

        // Home's card for a proposal opens that proposal.
        app.company_data.unseen_failed.clear();
        app.company_data.runs.clear();
        press(&mut app, KeyCode::Char('1'));
        assert_eq!(app.screen, Screen::Home);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Memory);
        assert_eq!(app.memory.tab, crate::memory::MemoryTab::Proposals);
        assert_eq!(app.memory.open_proposal.as_deref(), Some("pr1"));
    }

    #[test]
    fn r_on_memory_reloads_the_snapshot_and_what_is_open() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('4'));
        assert_eq!(press(&mut app, KeyCode::Char('r')), KeyAction::Refresh);
        press(&mut app, KeyCode::Enter);
        match press(&mut app, KeyCode::Char('r')) {
            KeyAction::ReloadWith(calls) => {
                assert!(matches!(calls.as_slice(), [Call::ReadMemoryPage(_)]));
            }
            other => panic!("expected a reload with one read, got {other:?}"),
        }
    }

    #[test]
    fn a_memory_changed_event_marks_the_open_page_stale_and_feeds_the_list() {
        use zerohead_core::{MemoryChange, MemoryChangedPath, MemoryPathAction};
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('4'));
        press(&mut app, KeyCode::Enter);
        let effect = app.apply_event(&EventFrame {
            company_id: CompanyId::from("c1"),
            seq: 3,
            event: Event::MemoryChanged {
                change: MemoryChange {
                    id: "fresh".into(),
                    author_name: "Ada".into(),
                    author_id: "agent:a1".into(),
                    message: "Edit".into(),
                    changed_at: 9,
                    paths: vec![MemoryChangedPath {
                        path: "decisions/stack.md".into(),
                        action: MemoryPathAction::Modified,
                    }],
                    changed: true,
                },
                agent_id: None,
            },
        });
        assert_eq!(effect, EventSideEffect::RefreshCompanySummary);
        assert!(app.memory.page_stale);
        assert_eq!(app.memory.changes[0].id, "fresh");
    }

    // ---- Milestone 7: Spending, Connectors, Activity ----

    #[test]
    fn spending_connectors_and_activity_load_once_and_never_mark_failed_runs_seen() {
        let mut app = memory_app();
        let mut all_calls: Vec<Call> = Vec::new();
        let mut run = |app: &mut AppState, code: KeyCode| -> Vec<Call> {
            let action = press(app, code);
            let calls = calls_in(&action).to_vec();
            all_calls.extend(calls.iter().cloned());
            calls
        };
        // Spending asks for the incidents once.
        let first = run(&mut app, KeyCode::Char('7'));
        assert_eq!(app.screen, Screen::Spending);
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(matches!(
            &first[0],
            Call::Spending {
                call: crate::spending::SpendCall::Incidents(_),
                ..
            }
        ));
        run(&mut app, KeyCode::Char('1'));
        assert!(
            run(&mut app, KeyCode::Char('7')).is_empty(),
            "the incidents are not asked for twice"
        );
        // The tabs load what they show.
        assert_eq!(run(&mut app, KeyCode::Char('o')).len(), 1);
        assert_eq!(run(&mut app, KeyCode::Char('u')).len(), 1);
        // Connectors: the list, the grants and the presets, once.
        let conn = run(&mut app, KeyCode::Char('8'));
        assert_eq!(conn.len(), 3, "{conn:?}");
        run(&mut app, KeyCode::Char('1'));
        assert!(run(&mut app, KeyCode::Char('8')).is_empty());
        // Activity: the first page.
        let act = run(&mut app, KeyCode::Char('9'));
        assert!(matches!(
            act.as_slice(),
            [Call::Activity {
                call: crate::activity::ActivityCall::List { limit: 50, .. },
                ..
            }]
        ));
        assert!(
            all_calls
                .iter()
                .all(|call| !matches!(call, Call::MarkSeen(_))),
            "{all_calls:?}"
        );
        assert!(app.browse.seen_inflight.is_empty());
        assert_eq!(app.company_data.unseen_failed.len(), 1);
    }

    #[test]
    fn a_result_for_another_company_is_dropped_and_the_budget_form_asks_before_it_sends() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('7'));
        // An answer that belongs to another company changes nothing.
        let other = zerohead_core::CompanyId::from("other");
        app.apply_action_result(ActionResult::Spending {
            company_id: other,
            result: crate::spending::SpendResult::Usage {
                windows: Ok(vec![]),
                cooldowns: None,
            },
        });
        assert!(app.spending.windows.is_none());
        // Enter on the company row opens the form; nothing is sent by opening it.
        let action = press(&mut app, KeyCode::Enter);
        assert_eq!(action, KeyAction::None);
        assert!(matches!(app.dialog, Some(Dialog::Budget(_))));
    }

    #[test]
    fn k_acknowledges_only_through_the_confirmation_dialog() {
        let mut app = memory_app();
        app.company_data.budgets.fault = Some(zerohead_core::governance::SpendFault {
            raised_at: 1,
            run_id: None,
            detail: "Locked.".into(),
        });
        press(&mut app, KeyCode::Char('7'));
        let action = press(&mut app, KeyCode::Char('K'));
        assert_eq!(
            action,
            KeyAction::None,
            "no acknowledge call from opening the dialog"
        );
        assert!(matches!(app.dialog, Some(Dialog::AcknowledgeFault(_))));
    }

    #[test]
    fn events_keep_connectors_spending_and_the_company_in_step() {
        use zerohead_core::connectors::{Connector, ConnectorApproval, ConnectorAuth};
        use zerohead_core::{ConnectorId, EventFrame};
        let mut app = memory_app();
        let company_id = app.active_company_id.clone().unwrap();
        app.connectors.list = Some(vec![]);
        let frame = |event: Event| EventFrame {
            company_id: company_id.clone(),
            seq: 1,
            event,
        };
        let connector = Connector {
            id: ConnectorId::from("k1"),
            kind: zerohead_core::ConnectorKind::Mcp,
            slug: "demo".into(),
            name: "Demo".into(),
            url: "https://example.test/".into(),
            auth: ConnectorAuth::None,
            headers: Default::default(),
            enabled: true,
            approval: ConnectorApproval::Always,
            disabled_tools: Default::default(),
            preset: None,
            credential_set: false,
            composio: None,
            created_at: 1,
            updated_at: 1,
        };
        let effect = app.apply_event(&frame(Event::ConnectorCreated { connector }));
        assert_eq!(effect, EventSideEffect::None);
        assert_eq!(app.connectors.list.as_ref().unwrap().len(), 1);
        // A usage event marks loaded windows stale and asks for the company summary.
        app.spending.windows = Some(vec![]);
        let effect = app.apply_event(&frame(Event::UsageCleared {
            adapter: AdapterKind::ClaudeCode,
        }));
        assert_eq!(effect, EventSideEffect::RefreshCompanySummary);
        assert!(app.spending.windows_stale);
    }

    #[test]
    fn a_connector_form_forgets_a_typed_credential_when_it_goes_back_or_closes() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('8'));
        app.connectors.list = Some(vec![]);
        app.connectors.presets = Some(vec![zerohead_core::connectors::ConnectorPreset {
            id: "github".into(),
            name: "GitHub".into(),
            status: zerohead_core::connectors::ConnectorPresetStatus::Ready,
            status_note: String::new(),
            servers: vec![zerohead_core::connectors::ConnectorPresetServer {
                slug: "github".into(),
                name: "GitHub".into(),
                url: "https://example.test/mcp/".into(),
            }],
            auth: zerohead_core::connectors::ConnectorAuth::Bearer,
            credential: String::new(),
            headers: Default::default(),
            read_tools: vec![],
            write_tools: vec![],
            docs: vec![],
            unconfirmed: vec![],
        }]);
        let secret = ["made", "up", "3"].join("-");
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Enter);
        for ch in secret.chars() {
            // Typing digits and letters never navigates: the form owns the keys.
            press(&mut app, KeyCode::Char(ch));
        }
        assert_eq!(app.screen, Screen::Connectors);
        assert!(!format!("{:?}", app.connectors).contains(&secret));
        press(&mut app, KeyCode::Esc); // back to the choice
        press(&mut app, KeyCode::Esc); // close
        assert!(app.connectors.overlay.is_none());
        assert!(!format!("{:?}", app.connectors).contains(&secret));
    }

    // ---- Fix round for review 61: a held key on the M7 screens ----

    fn company_budget() -> Budget {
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
        }
    }

    fn held_enter_opens_nothing(app: &mut AppState, what: &str) {
        for repeat in 0..40 {
            let action = press(app, KeyCode::Enter);
            assert_eq!(action, KeyAction::None, "{what}: repeat {repeat}");
            assert!(
                app.dialog.is_none(),
                "{what}: repeat {repeat} opened a form"
            );
        }
    }

    #[test]
    fn a_held_enter_after_a_saved_budget_on_spending_reopens_nothing_and_sends_nothing() {
        let mut app = memory_app();
        press(&mut app, KeyCode::Char('7'));
        press(&mut app, KeyCode::Enter);
        for ch in "25".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        // Save is reached with Tab (Warn, Hard stop, Reservation, Save), never by Enter.
        for _ in 0..4 {
            press(&mut app, KeyCode::Tab);
        }
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            KeyAction::SetBudget(_)
        ));
        app.apply_action_result(ActionResult::SetBudget(Ok(company_budget())));
        held_enter_opens_nothing(&mut app, "after the save");
        // Another key frees the screen; the next Enter opens the form again.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('k'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.dialog, Some(Dialog::Budget(_))));
    }

    #[test]
    fn a_held_enter_after_an_acknowledged_fault_on_spending_opens_nothing() {
        let mut app = memory_app();
        app.company_data.budgets.fault = Some(zerohead_core::governance::SpendFault {
            raised_at: 1,
            run_id: None,
            detail: "Locked.".into(),
        });
        press(&mut app, KeyCode::Char('7'));
        press(&mut app, KeyCode::Char('K'));
        press(&mut app, KeyCode::Tab); // Acknowledge
        assert!(matches!(
            press(&mut app, KeyCode::Enter),
            KeyAction::AcknowledgeFault(_)
        ));
        app.apply_action_result(ActionResult::AcknowledgeFault(Ok(())));
        held_enter_opens_nothing(&mut app, "after the acknowledgement");
    }

    #[test]
    fn a_held_enter_after_removing_a_budget_or_clearing_a_window_does_nothing() {
        let mut app = memory_app();
        let company_id = app.active_company_id.clone().unwrap();
        app.company_data.budgets.budgets = vec![company_budget()];
        press(&mut app, KeyCode::Char('7'));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Tab);
        assert!(matches!(
            calls_in(&press(&mut app, KeyCode::Enter)),
            [Call::Spending {
                call: crate::spending::SpendCall::DeleteBudget(_),
                ..
            }]
        ));
        app.apply_action_result(ActionResult::Spending {
            company_id: company_id.clone(),
            result: crate::spending::SpendResult::BudgetDeleted {
                budget_id: BudgetId::from("b1"),
                result: Ok(()),
            },
        });
        held_enter_opens_nothing(&mut app, "after the removal");

        // A full window, cleared.
        app.spending.windows = Some(vec![zerohead_core::governance::UsageWindow {
            adapter: AdapterKind::ClaudeCode,
            label: "five_hour".into(),
            used_pct: 100.0,
            resets_at: Some(zerohead_core::now_ms() + 3_600_000),
            observed_at: zerohead_core::now_ms(),
        }]);
        press(&mut app, KeyCode::Char('u'));
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Tab);
        assert!(matches!(
            calls_in(&press(&mut app, KeyCode::Enter)),
            [Call::Spending {
                call: crate::spending::SpendCall::ClearWindow(_),
                ..
            }]
        ));
        app.apply_action_result(ActionResult::Spending {
            company_id,
            result: crate::spending::SpendResult::WindowCleared(Ok(vec![])),
        });
        for held in [KeyCode::Enter, KeyCode::Char(' ')] {
            for _ in 0..40 {
                let action = press(&mut app, held);
                assert!(calls_in(&action).is_empty(), "{action:?}");
                assert!(app.spending.overlay.is_none());
            }
        }
    }

    /// A company with data on the three M7 screens, every tool asking first, so that a first
    /// press on a tool row only opens a question.
    fn m7_app() -> AppState {
        use zerohead_core::connectors::{
            Connector, ConnectorApproval, ConnectorAuth, ConnectorGrant, ConnectorGrantScope,
            ConnectorPreset, ConnectorPresetServer, ConnectorPresetStatus, ConnectorTestResult,
            ConnectorToolInfo,
        };
        use zerohead_core::{BudgetScope, ConnectorId};
        let mut app = memory_app();
        app.company_data.agents.push(make_agent("a2", "Bo", vec![]));
        app.company_data.budgets.budgets = vec![company_budget()];
        app.spending.incidents_loaded = true;
        app.spending.windows = Some(vec![zerohead_core::governance::UsageWindow {
            adapter: AdapterKind::ClaudeCode,
            label: "five_hour".into(),
            used_pct: 100.0,
            resets_at: Some(zerohead_core::now_ms() + 3_600_000),
            observed_at: zerohead_core::now_ms(),
        }]);
        let _ = BudgetScope::Company;
        let connector = |id: &str, name: &str| Connector {
            id: ConnectorId::from(id),
            kind: zerohead_core::ConnectorKind::Mcp,
            slug: name.to_lowercase(),
            name: name.into(),
            url: "https://example.test/mcp".into(),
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
        };
        app.connectors.list = Some(vec![connector("k1", "Demo"), connector("k2", "Other")]);
        app.connectors.grants = Some(vec![ConnectorGrant {
            agent_id: AgentId::from("a1"),
            connector_id: ConnectorId::from("k1"),
            scope: ConnectorGrantScope::Connector,
            created_at: 1,
        }]);
        app.connectors.presets = Some(vec![ConnectorPreset {
            id: "github".into(),
            name: "GitHub".into(),
            status: ConnectorPresetStatus::Ready,
            status_note: String::new(),
            servers: vec![ConnectorPresetServer {
                slug: "github".into(),
                name: "GitHub".into(),
                url: "https://example.test/mcp/".into(),
            }],
            auth: ConnectorAuth::Bearer,
            credential: String::new(),
            headers: Default::default(),
            read_tools: vec![],
            write_tools: vec![],
            docs: vec![],
            unconfirmed: vec![],
        }]);
        app.connectors.tests.insert(
            ConnectorId::from("k1"),
            crate::connectors::TestState::Done(Box::new(ConnectorTestResult {
                ok: true,
                error: None,
                tools: vec![ConnectorToolInfo {
                    name: "alpha".into(),
                    exposed_name: "x_demo_alpha".into(),
                    description: "does a thing".into(),
                    needs_approval: true,
                    read_only: false,
                }],
                skipped: vec![],
                skipped_total: 0,
            })),
        );
        app.connectors.calls.insert(
            ConnectorId::from("k1"),
            crate::connectors::CallLog {
                loaded: true,
                ..Default::default()
            },
        );
        app
    }

    /// What a held key on a M7 screen may send: only reads of what the screen shows.
    fn m7_read_only(call: &Call) -> bool {
        use crate::connectors::ConnCall;
        use crate::spending::SpendCall;
        match call {
            Call::Spending { call, .. } => matches!(
                call,
                SpendCall::Incidents(_) | SpendCall::Costs { .. } | SpendCall::Usage { .. }
            ),
            Call::Connectors { call, .. } => matches!(
                call,
                ConnCall::List(_) | ConnCall::Presets | ConnCall::Grants(_) | ConnCall::Calls(_)
            ),
            Call::Activity { .. } => true,
            other => is_read_only(other),
        }
    }

    #[test]
    fn a_held_enter_or_space_sends_no_write_on_the_spending_connectors_and_activity_screens() {
        let mut faulted = m7_app();
        faulted.company_data.budgets.fault = Some(zerohead_core::governance::SpendFault {
            raised_at: 1,
            run_id: None,
            detail: "Locked.".into(),
        });
        let c = KeyCode::Char;
        let e = KeyCode::Enter;
        let tab = KeyCode::Tab;
        // Each row: a screen, then the keys that bring up something, then the held key.
        let scripts: Vec<Vec<KeyCode>> = vec![
            // Spending
            vec![c('7')],
            vec![c('7'), e],
            vec![c('7'), c('j'), e],
            vec![c('7'), c('x')],
            vec![c('7'), c('K')],
            vec![c('7'), c('k')],
            vec![c('7'), c('o')],
            vec![c('7'), c('o'), c('f')],
            vec![c('7'), c('u')],
            vec![c('7'), c('u'), c('x')],
            vec![c('7'), c('b'), c('L')],
            // Connectors
            vec![c('8')],
            vec![c('8'), c('n')],
            vec![c('8'), c('n'), e],
            vec![c('8'), c('n'), e, c('z'), c('z')],
            vec![c('8'), c('n'), c('j'), e],
            vec![
                c('8'),
                c('n'),
                c('j'),
                e,
                c('a'),
                tab,
                c('b'),
                tab,
                c('c'),
                tab,
                tab,
                c('d'),
            ],
            vec![c('8'), c('x')],
            vec![c('8'), e],
            vec![c('8'), e, c('t')],
            vec![c('8'), e, c('g')],
            vec![c('8'), e, c('g'), KeyCode::Right],
            vec![c('8'), e, c('x')],
            vec![c('8'), e, c('j'), c('x')],
            vec![c('8'), e, c('D')],
            vec![c('8'), e, c('o')],
            vec![c('8'), e, c('C')],
            vec![c('8'), e, c('C'), c('z'), c('z')],
            vec![c('8'), e, c('A')],
            vec![c('8'), e, c('L')],
            // Activity
            vec![c('9')],
            vec![c('9'), c('L')],
        ];
        for app in [m7_app(), faulted] {
            for script in &scripts {
                for held in [KeyCode::Enter, KeyCode::Char(' ')] {
                    let mut app = app.clone();
                    for code in script {
                        press(&mut app, *code);
                    }
                    for repeat in 0..60 {
                        let action = press(&mut app, held);
                        let wrote = match &action {
                            KeyAction::DecideApproval(_)
                            | KeyAction::AcknowledgeFault(_)
                            | KeyAction::SetBudget(_)
                            | KeyAction::CreateTask(_)
                            | KeyAction::CreateCompany(_)
                            | KeyAction::ImportCompany(_) => true,
                            KeyAction::Calls(calls) | KeyAction::ReloadWith(calls) => {
                                !calls.iter().all(m7_read_only)
                            }
                            _ => false,
                        };
                        assert!(
                            !wrote,
                            "repeat {repeat} of {held:?} after {script:?} sent {action:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn first_company_selects_template_and_imports() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::actions::TEMPLATES_API_LEVEL,
            ..Default::default()
        };
        app.first_company.templates = vec![TemplateSummary {
            id: "solo-saas-founder".into(),
            name: "Solo SaaS Founder".into(),
            description: "One generalist co-founder.".into(),
            team_count: 0,
            agent_count: 1,
            routine_count: 0,
            budget_count: 0,
            memory_page_count: 1,
            preview: zerohead_core::BundlePreview {
                company_name: "Solo SaaS Founder".into(),
                description: "One generalist co-founder.".into(),
                schema_version: 1,
                projects: Vec::new(),
                teams: Vec::new(),
                agents: Vec::new(),
                routines: Vec::new(),
                budgets: Vec::new(),
                memory_page_count: 1,
                task_template_count: 0,
                warnings: Vec::new(),
            },
        }];

        // Cycle to the first starter template with Tab.
        let action = press(&mut app, KeyCode::Tab);
        assert_eq!(action, KeyAction::None);
        assert_eq!(app.first_company.selected_template, Some(0));

        // Type company name and submit.
        for ch in "Acme".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        let action = press(&mut app, KeyCode::Enter);
        match action {
            KeyAction::ImportCompany(params) => {
                assert_eq!(params.name.as_deref(), Some("Acme"));
                assert!(matches!(
                    params.source,
                    zerohead_core::BundleSource::Template { template_id }
                    if template_id == "solo-saas-founder"
                ));
            }
            other => panic!("expected ImportCompany, got {other:?}"),
        }
    }

    #[test]
    fn company_picker_opens_new_company_overlay_and_settings_export_syncs() {
        let mut app = m7_app();
        app.api_level = crate::actions::TEMPLATES_API_LEVEL;
        app.templates = vec![TemplateSummary {
            id: "software-eng-team".into(),
            name: "Software Engineering Team".into(),
            description: "Lead + workers.".into(),
            team_count: 1,
            agent_count: 3,
            routine_count: 0,
            budget_count: 0,
            memory_page_count: 1,
            preview: zerohead_core::BundlePreview {
                company_name: "Software Engineering Team".into(),
                description: "Lead + workers.".into(),
                schema_version: 1,
                projects: Vec::new(),
                teams: Vec::new(),
                agents: Vec::new(),
                routines: Vec::new(),
                budgets: Vec::new(),
                memory_page_count: 1,
                task_template_count: 0,
                warnings: Vec::new(),
            },
        }];

        // Press 'c' to open picker, then 'n' for New company overlay.
        press(&mut app, KeyCode::Char('c'));
        assert!(app.company_picker_open);
        press(&mut app, KeyCode::Char('n'));
        assert!(!app.company_picker_open);
        assert!(app.new_company_open);
        assert_eq!(app.new_company.templates.len(), 1);

        // Esc closes overlay.
        press(&mut app, KeyCode::Esc);
        assert!(!app.new_company_open);

        // Open Settings -> syncs export_company and pressing 'b' enters Export section.
        let _ = app.go_screen(Screen::Settings);
        assert_eq!(
            app.settings
                .export_company
                .as_ref()
                .map(|(_, n)| n.as_str()),
            app.companies.first().map(|c| c.name.as_str())
        );
        let action = press(&mut app, KeyCode::Char('b'));
        assert_eq!(app.settings.section, crate::settings::Section::Export);
        assert!(matches!(action, KeyAction::Calls(_)));

        // Toggle strict check with 's'.
        assert!(!app.settings.export_strict);
        press(&mut app, KeyCode::Char('s'));
        assert!(app.settings.export_strict);
    }

    #[test]
    fn first_company_form_types_capital_h_and_opens_chat_on_ctrl_h() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::standalone_chat::STANDALONE_CHAT_API_LEVEL,
            ..Default::default()
        };
        assert!(app.is_first_company());

        for ch in "Hello HQ".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.screen, Screen::Home);
        assert_eq!(app.first_company.name, "Hello HQ");

        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL));
        assert_eq!(app.screen, Screen::StandaloneChat);
    }

    #[test]
    fn zero_company_skills_screen_opens_at_api_54_and_degrades_below() {
        // Below API level 54: Ctrl+K does NOT leave first-company screen.
        let mut old = AppState {
            connection: ConnectionStatus::Connected,
            api_level: 53,
            ..Default::default()
        };
        assert!(old.is_first_company());
        assert!(!old.visible_more_screens().contains(&Screen::Skills));
        let act = old.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(act, KeyAction::None);
        assert_eq!(old.screen, Screen::Home);

        // At API level 54: Ctrl+K opens Screen::Skills with zero companies and loads personal skills.
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::skills::PERSONAL_SKILLS_API_LEVEL,
            ..Default::default()
        };
        assert!(app.is_first_company());
        assert!(app.visible_more_screens().contains(&Screen::Skills));
        let act = app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(app.screen, Screen::Skills);
        assert!(!app.is_first_company());
        let KeyAction::Calls(calls) = act else {
            panic!("expected personal skills load calls, got {act:?}");
        };
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, Call::Skills(crate::skills::SkillsCall::ListPersonal)))
        );
        assert!(!calls.iter().any(|c| matches!(
            c,
            Call::Skills(crate::skills::SkillsCall::LoadHarnessCommands { .. })
        )));
    }

    #[test]
    fn slash_execute_handles_confirm_gate_new_thread_compact_skills_and_literal_paths() {
        use zerohead_core::{
            Actor, AgentTrust, SlashExecutionMode, SlashInvocation, SlashKind, SlashOutcome,
            SlashSurface, StandaloneChatId, StandaloneChatMessage, StandaloneChatMessageId,
            StandaloneChatMessageKind, StandaloneChatMessageStatus, StandaloneChatRole,
            StandaloneChatSummary, TaskKind, TaskPriority, TaskStatus,
        };

        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::slash::SLASH_DISPATCH_API_LEVEL,
            ..Default::default()
        };
        let cid = CompanyId::from("co-1");
        let aid = AgentId::from("ag-1");
        let tid = TaskId::from("t-1");
        app.companies.push(Company {
            id: cid.clone(),
            name: "Acme".into(),
            created_at: 0,
            updated_at: 0,
        });
        app.active_company_id = Some(cid.clone());
        app.company_data.loaded = true;
        app.company_data.agents.push(Agent {
            id: aid.clone(),
            name: "Ada".into(),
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
            project_ids: Vec::new(),
            default_project_id: None,
            full_subagent_control: None,
            created_at: 0,
            updated_at: 0,
        });
        app.company_data.tasks.push(Task {
            id: tid.clone(),
            number: 1,
            title: "Check logs".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            priority: TaskPriority::Medium,
            kind: TaskKind::Work,
            assignee_agent_id: Some(aid.clone()),
            assignee_team_id: None,
            asked_agent_id: None,
            project_id: None,
            parent_task_id: None,
            blocked_by: Vec::new(),
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            worktree: None,
            invoked_skill_path: None,
            invocation: None,
            created_at: 0,
            updated_at: 0,
        });

        // 1. Literal `/` path in Task comments bypasses slash.execute and sends raw Call::Comment.
        app.screen = Screen::Tasks;
        app.browse.open_id = Some(tid.as_str().into());
        app.browse.comment_armed = true;
        app.browse.comment_draft = "/usr/local/bin/foo".into();
        let act = press(&mut app, KeyCode::Enter);
        let KeyAction::Calls(calls) = act else {
            panic!("expected Call::Comment for literal path, got {act:?}");
        };
        assert!(calls.iter().any(|c| matches!(
            c,
            Call::Comment { params, .. } if params.body == "/usr/local/bin/foo"
        )));
        assert!(!calls.iter().any(|c| matches!(c, Call::Slash(_))));

        // 2. `/model claude-sonnet-4-6` in Task comments emits slash.execute and handles ConfirmRequired.
        app.browse.comment_submitting = false;
        app.browse.comment_held = false;
        app.browse.comment_armed = true;
        app.browse.comment_draft = "/model claude-sonnet-4-6".into();
        let act = press(&mut app, KeyCode::Enter);
        let KeyAction::Calls(calls) = act else {
            panic!("expected slash.execute call, got {act:?}");
        };
        let Some(Call::Slash(crate::slash::SlashCall::Execute {
            request_gen,
            target,
            params,
        })) = calls.into_iter().next()
        else {
            panic!("expected SlashCall::Execute");
        };
        assert_eq!(params.confirm_agent_update, None);

        // Server asks for confirmation; default focus is "Go back", so immediate Enter cancels cleanly.
        let _ = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen,
                target: target.clone(),
                original_input: params.input.clone(),
                result: Ok(SlashOutcome::ConfirmRequired {
                    summary: "Change Ada's default model to claude-sonnet-4-6?".into(),
                    action_payload: params.clone(),
                }),
            },
        )));
        assert!(app.slash.pending_confirm.is_some());
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
        assert!(app.slash.pending_confirm.is_none());

        // Re-open confirmation, Tab to Confirm, press Enter -> emits confirm_agent_update: Some(true).
        let _ = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen,
                target,
                original_input: params.input.clone(),
                result: Ok(SlashOutcome::ConfirmRequired {
                    summary: "Change Ada's default model to claude-sonnet-4-6?".into(),
                    action_payload: params.clone(),
                }),
            },
        )));
        assert_eq!(press(&mut app, KeyCode::Tab), KeyAction::None);
        let act = press(&mut app, KeyCode::Enter);
        let KeyAction::Calls(calls) = act else {
            panic!("expected confirmed SlashCall::Execute, got {act:?}");
        };
        let Some(Call::Slash(crate::slash::SlashCall::Execute { params: retry, .. })) =
            calls.into_iter().next()
        else {
            panic!("expected SlashCall::Execute");
        };
        assert_eq!(retry.confirm_agent_update, Some(true));

        // 3. `/new` in Assistants navigates to created_thread_id and loads the new thread.
        app.screen = Screen::Assistants;
        app.assistants.view = crate::assistants::AssistantsView::Chat {
            thread_id: tid.clone(),
        };
        let new_tid = TaskId::from("t-new");
        let gen_assist = app.slash.next_request_gen();
        let post = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: gen_assist,
                target: crate::slash::SlashTarget::AssistantReply {
                    company_id: cid.clone(),
                    agent_id: aid.clone(),
                    thread_id: tid.clone(),
                },
                original_input: "/new".into(),
                result: Ok(SlashOutcome::ControlNotice {
                    notice: "Started a new assistant thread.".into(),
                    updated_chat: None,
                    message: None,
                    created_thread_id: Some(new_tid.clone()),
                }),
            },
        )));
        assert_eq!(
            app.assistants.view,
            crate::assistants::AssistantsView::Chat {
                thread_id: new_tid.clone()
            }
        );
        assert!(matches!(post, ActionPostEffect::Calls(ref calls) if calls.len() == 2));

        // 4. `/cost` in Standalone Chat merges the command_notice message cleanly.
        app.screen = Screen::StandaloneChat;
        let chat_id = StandaloneChatId::from("sc-1");
        let summary = StandaloneChatSummary {
            id: chat_id.clone(),
            title: "Quick chat".into(),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: None,
            archived_at: None,
            created_at: 0,
            updated_at: 0,
            last_message_at: 10,
            last_preview: Some("Compacting…".into()),
            is_running: true,
            company_name: None,
        };
        app.standalone_chat.active_chat = Some(summary.clone());
        let notice_msg = StandaloneChatMessage {
            id: StandaloneChatMessageId::from("m-compact"),
            chat_id: chat_id.clone(),
            role: StandaloneChatRole::Assistant,
            content: "Compacting 4 earlier messages…".into(),
            status: StandaloneChatMessageStatus::Running,
            error: None,
            adapter: Some(AdapterKind::ClaudeCode),
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            message_kind: Some(StandaloneChatMessageKind::CommandNotice),
            invocation: Some(SlashInvocation {
                kind: SlashKind::SessionCommand,
                execution_mode: SlashExecutionMode::ControlPlane,
                command: "/compact".into(),
                label: "compact".into(),
                surface: Some(SlashSurface::Chat),
                args: None,
                skill_path: None,
                skill_scope: None,
                scope_agent_id: None,
                harness: None,
            }),
            created_at: 10,
            finished_at: None,
        };
        let gen_chat = app.slash.next_request_gen();
        let _ = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: gen_chat,
                target: crate::slash::SlashTarget::StandaloneChat {
                    chat_id: Some(chat_id.clone()),
                    adapter: AdapterKind::ClaudeCode,
                    model: None,
                    effort: None,
                    company_id: None,
                },
                original_input: "/compact".into(),
                result: Ok(SlashOutcome::ControlNotice {
                    notice: "Compacting 4 earlier messages…".into(),
                    updated_chat: Some(Box::new(summary)),
                    message: Some(Box::new(notice_msg)),
                    created_thread_id: None,
                }),
            },
        )));
        assert_eq!(app.standalone_chat.messages.len(), 1);
        assert_eq!(
            app.standalone_chat.messages[0].message_kind,
            Some(StandaloneChatMessageKind::CommandNotice)
        );

        // 5. Bare `/skills` routes to Screen::Skills.
        let gen_skills = app.slash.next_request_gen();
        let post = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: gen_skills,
                target: crate::slash::SlashTarget::StandaloneChat {
                    chat_id: Some(chat_id),
                    adapter: AdapterKind::ClaudeCode,
                    model: None,
                    effort: None,
                    company_id: None,
                },
                original_input: "/skills".into(),
                result: Ok(SlashOutcome::ControlNotice {
                    notice: "No skills available.".into(),
                    updated_chat: None,
                    message: None,
                    created_thread_id: None,
                }),
            },
        )));
        assert_eq!(app.screen, Screen::Skills);
        assert!(matches!(post, ActionPostEffect::Calls(_)));
    }

    #[test]
    fn stale_slash_results_are_dropped_after_context_switch_and_invalidate_clears_confirm() {
        use zerohead_core::{SlashExecuteParams, SlashOutcome, SlashSurface, StandaloneChatId};

        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::slash::SLASH_DISPATCH_API_LEVEL,
            ..Default::default()
        };
        let cid = CompanyId::from("co-1");
        let tid = TaskId::from("t-1");
        app.companies.push(Company {
            id: cid.clone(),
            name: "Acme".into(),
            created_at: 0,
            updated_at: 0,
        });
        app.active_company_id = Some(cid.clone());
        app.screen = Screen::Tasks;
        app.browse.open_id = Some(tid.as_str().into());

        // Start a slash request on task t-1, then switch to Home (which invalidates slash state).
        let req_gen = app.slash.next_request_gen();
        app.slash.busy = true;
        let _ = app.go_screen(Screen::Home);
        assert!(!app.slash.busy);
        assert_ne!(app.slash.request_gen, req_gen);

        // Late ConfirmRequired from the old task must be dropped silently.
        let post = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: req_gen,
                target: crate::slash::SlashTarget::TaskComment {
                    company_id: cid.clone(),
                    task_id: tid.clone(),
                    reopen: false,
                },
                original_input: "/model opus".into(),
                result: Ok(SlashOutcome::ConfirmRequired {
                    summary: "Change model?".into(),
                    action_payload: SlashExecuteParams {
                        surface: SlashSurface::Tasks,
                        input: "/model opus".into(),
                        company_id: Some(cid.clone()),
                        agent_id: None,
                        task_id: Some(tid.clone()),
                        chat_id: None,
                        confirm_agent_update: Some(true),
                    },
                }),
            },
        )));
        assert!(matches!(post, ActionPostEffect::None));
        assert!(app.slash.pending_confirm.is_none());

        // Even with matching generation, a context mismatch (different chat) drops without firing
        // follow-up calls.
        app.screen = Screen::StandaloneChat;
        let gen2 = app.slash.next_request_gen();
        app.slash.busy = true;
        let post = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: gen2,
                target: crate::slash::SlashTarget::StandaloneChat {
                    chat_id: Some(StandaloneChatId::from("deleted-chat")),
                    adapter: AdapterKind::ClaudeCode,
                    model: None,
                    effort: None,
                    company_id: None,
                },
                original_input: "/skills".into(),
                result: Ok(SlashOutcome::DispatchReady {
                    invocation: None,
                    expanded_prompt_preview: None,
                }),
            },
        )));
        assert!(matches!(post, ActionPostEffect::None));
        assert!(!app.slash.busy);
        assert_eq!(app.screen, Screen::StandaloneChat);

        // `invalidate()` also clears an open pending confirmation.
        app.slash.open_confirm(
            crate::slash::SlashTarget::TaskComment {
                company_id: cid.clone(),
                task_id: tid.clone(),
                reopen: false,
            },
            "Confirm?".into(),
            SlashExecuteParams {
                surface: SlashSurface::Tasks,
                input: "/model opus".into(),
                company_id: Some(cid),
                agent_id: None,
                task_id: Some(tid),
                chat_id: None,
                confirm_agent_update: Some(true),
            },
        );
        assert!(app.slash.pending_confirm.is_some());
        app.slash.invalidate();
        assert!(app.slash.pending_confirm.is_none());
        assert!(!app.slash.busy);
    }

    #[test]
    fn rapid_repeated_enter_does_not_submit_duplicate_slash_rpcs() {
        use zerohead_core::{StandaloneChatId, StandaloneChatSummary};

        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::slash::SLASH_DISPATCH_API_LEVEL,
            ..Default::default()
        };
        app.screen = Screen::StandaloneChat;
        let chat_id = StandaloneChatId::from("sc-dup");
        app.standalone_chat.active_chat = Some(StandaloneChatSummary {
            id: chat_id.clone(),
            title: "Dup test".into(),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: None,
            archived_at: None,
            created_at: 0,
            updated_at: 0,
            last_message_at: 0,
            last_preview: None,
            is_running: false,
            company_name: None,
        });
        app.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
            chat_id: Some(chat_id),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: None,
            buffer: "/cost".into(),
        };

        // First Enter dispatches one slash.execute and marks busy.
        let first = press(&mut app, KeyCode::Enter);
        assert!(matches!(first, KeyAction::Calls(ref calls) if calls.len() == 1));
        assert!(app.slash.busy);

        // Second immediate Enter while busy must be ignored (no duplicate RPC).
        let second = press(&mut app, KeyCode::Enter);
        assert_eq!(second, KeyAction::None);

        // Esc releases busy and invalidates the in-flight request.
        let _ = press(&mut app, KeyCode::Esc);
        assert!(!app.slash.busy);
    }

    #[test]
    fn standalone_chat_compact_routes_via_send_and_new_chat_does_not_inherit_stale_company() {
        use zerohead_core::harness::{EffortLevel, HarnessInfo, HarnessState};
        use zerohead_core::{SlashOutcome, StandaloneChatId, StandaloneChatSummary};

        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::slash::SLASH_DISPATCH_API_LEVEL,
            ..Default::default()
        };
        let co = Company {
            id: CompanyId::from("co-acme"),
            name: "Acme".into(),
            created_at: 0,
            updated_at: 0,
        };
        app.companies.push(co.clone());
        app.harnesses = Some(vec![HarnessInfo {
            harness: AdapterKind::ClaudeCode,
            label: "Claude Code".into(),
            program: "claude".into(),
            state: HarnessState::Connected,
            path: None,
            version: None,
            connected_at: None,
            settings_file: None,
            check: None,
            missing: false,
            install: zerohead_core::harness::HarnessInstall {
                supported: true,
                command: String::new(),
                vendor_url: String::new(),
                run: None,
            },
        }]);
        app.screen = Screen::StandaloneChat;

        // 1. Existing company-scoped chat: `/compact` routes straight to standalone_chat.send.
        let chat_id = StandaloneChatId::from("sc-co");
        app.standalone_chat.active_chat = Some(StandaloneChatSummary {
            id: chat_id.clone(),
            title: "Company chat".into(),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: Some(co.id.clone()),
            archived_at: None,
            created_at: 0,
            updated_at: 0,
            last_message_at: 0,
            last_preview: None,
            is_running: false,
            company_name: Some("Acme".into()),
        });
        app.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
            chat_id: Some(chat_id.clone()),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: Some(co.id.clone()),
            buffer: "/compact".into(),
        };
        let act = press(&mut app, KeyCode::Enter);
        let KeyAction::Calls(calls) = act else {
            panic!("expected StandaloneChatCall::Send for /compact, got {act:?}");
        };
        assert!(calls.iter().any(|c| matches!(
            c,
            Call::StandaloneChat(crate::standalone_chat::StandaloneChatCall::Send(p))
                if p.chat_id == chat_id && p.content == "/compact"
        )));
        assert!(!calls.iter().any(|c| matches!(c, Call::Slash(_))));

        // 2. Return to List, press `n` for a brand-new chat -> clears active_chat and loads
        //    slash.catalog with `company_id: None` (never inheriting Acme).
        let _ = press(&mut app, KeyCode::Esc);
        assert_eq!(
            app.standalone_chat.view,
            crate::standalone_chat::StandaloneChatView::List
        );
        let act = press(&mut app, KeyCode::Char('n'));
        assert!(app.standalone_chat.active_chat.is_none());
        let KeyAction::Calls(calls) = act else {
            panic!("expected LoadCatalog for new chat, got {act:?}");
        };
        assert!(calls.iter().any(|c| matches!(
            c,
            Call::Slash(crate::slash::SlashCall::LoadCatalog(key))
                if key.company_id.is_none() && key.chat_id.is_none()
        )));

        // 3. Pre-chat `/model` and `/effort` update the new-chat draft locally without hitting
        //    slash.execute, and are forwarded when creating the chat via DispatchReady.
        if let crate::standalone_chat::StandaloneChatView::Compose { buffer, .. } =
            &mut app.standalone_chat.view
        {
            *buffer = "/model opus".into();
        }
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
        if let crate::standalone_chat::StandaloneChatView::Compose { buffer, model, .. } =
            &mut app.standalone_chat.view
        {
            assert_eq!(model.as_deref(), Some("opus"));
            *buffer = "/effort high".into();
        } else {
            panic!("expected Compose view");
        }
        assert_eq!(press(&mut app, KeyCode::Enter), KeyAction::None);
        let crate::standalone_chat::StandaloneChatView::Compose {
            model,
            effort,
            company_id,
            ..
        } = app.standalone_chat.view.clone()
        else {
            panic!("expected Compose view");
        };
        assert_eq!(model.as_deref(), Some("opus"));
        assert_eq!(effort, Some(EffortLevel::High));
        assert_eq!(company_id, None);

        // Sending a skill on the pre-chat draft preserves model/effort/company_id on Create.
        let req_gen = app.slash.next_request_gen();
        let post = app.apply_action_result(ActionResult::Slash(Box::new(
            crate::slash::SlashResult::Executed {
                request_gen: req_gen,
                target: crate::slash::SlashTarget::StandaloneChat {
                    chat_id: None,
                    adapter: AdapterKind::ClaudeCode,
                    model: model.clone(),
                    effort,
                    company_id: None,
                },
                original_input: "/triage issue-42".into(),
                result: Ok(SlashOutcome::DispatchReady {
                    invocation: None,
                    expanded_prompt_preview: None,
                }),
            },
        )));
        let ActionPostEffect::Calls(calls) = post else {
            panic!("expected Create call, got {post:?}");
        };
        assert!(calls.iter().any(|c| matches!(
            c,
            Call::StandaloneChat(crate::standalone_chat::StandaloneChatCall::Create(p))
                if p.model.as_deref() == Some("opus")
                    && p.effort == Some(EffortLevel::High)
                    && p.company_id.is_none()
                    && p.initial_message.as_deref() == Some("/triage issue-42")
        )));
    }

    #[test]
    fn memory_skill_and_harness_events_invalidate_and_reload_active_views() {
        use zerohead_core::{
            Event, EventFrame, InstallEvent, InstallEventFrame, MemoryChange, MemoryChangedPath,
            MemoryPathAction, SlashSurface,
        };

        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: crate::slash::SLASH_DISPATCH_API_LEVEL,
            ..Default::default()
        };
        let cid = CompanyId::from("co-ev");
        app.companies.push(Company {
            id: cid.clone(),
            name: "Events Inc".into(),
            created_at: 0,
            updated_at: 0,
        });
        app.active_company_id = Some(cid.clone());

        // 1. While on Screen::Skills, company MemoryChanged invalidates both skills & slash and
        //    requests reload calls alongside RefreshCompanySummary.
        app.screen = Screen::Skills;
        app.skills.loaded_company_id = Some(cid.clone());
        app.slash.catalog_key = Some(crate::slash::CatalogKey {
            surface: SlashSurface::Chat,
            company_id: Some(cid.clone()),
            agent_id: None,
            chat_id: None,
            adapter: Some(AdapterKind::ClaudeCode),
        });
        let eff = app.apply_event(&EventFrame {
            company_id: cid.clone(),
            seq: 1,
            event: Event::MemoryChanged {
                agent_id: None,
                change: MemoryChange {
                    id: "c1".into(),
                    author_name: "You".into(),
                    author_id: "user".into(),
                    message: "edit skill".into(),
                    changed_at: 0,
                    paths: vec![MemoryChangedPath {
                        path: "skills/deploy.md".into(),
                        action: MemoryPathAction::Modified,
                    }],
                    changed: true,
                },
            },
        });
        assert!(app.slash.catalog_key.is_none());
        assert!(matches!(
            eff,
            EventSideEffect::RefreshCompanyAndCalls(ref calls) if !calls.is_empty()
        ));

        // 2. While Standalone Chat Compose is open, PersonalSkillsChanged & HarnessCommandsUpdated
        //    invalidate the slash catalog and emit an immediate LoadCatalog reload.
        app.screen = Screen::StandaloneChat;
        app.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Compose {
            chat_id: None,
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: None,
            buffer: "/".into(),
        };
        app.slash.catalog_key = Some(crate::slash::CatalogKey {
            surface: SlashSurface::Chat,
            company_id: None,
            agent_id: None,
            chat_id: None,
            adapter: Some(AdapterKind::ClaudeCode),
        });
        let calls = app.apply_install_event(&InstallEventFrame {
            seq: 2,
            event: InstallEvent::PersonalSkillsChanged {},
        });
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, Call::Slash(crate::slash::SlashCall::LoadCatalog(_))))
        );

        let calls = app.apply_install_event(&InstallEventFrame {
            seq: 3,
            event: InstallEvent::HarnessCommandsUpdated {
                harness: AdapterKind::ClaudeCode,
            },
        });
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, Call::Slash(crate::slash::SlashCall::LoadCatalog(_))))
        );
    }
}
