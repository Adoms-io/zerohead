//! `zerohead agent …`: the zerohead CLI inside an agent's run (`plan/05` §5).
//!
//! It reads the run's session file (`ZEROHEAD_AGENT_SESSION`, written by the runner) and calls
//! the server's tool endpoint (`/mcp`) with the run's token, by JSON-RPC `tools/list` and
//! `tools/call`, exactly as the agent's own MCP client does. It never calls `/ws` or opens a
//! database, so it can do what the run's tools allow and nothing more, and every rule stays in
//! the server. The token is never printed.

use std::io::{BufRead, Read, Write};
use std::net::{IpAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Subcommand;
use serde_json::{Value, json};

const SESSION_VAR: &str = "ZEROHEAD_AGENT_SESSION";

/// As long as a tool may take: a connector call reaches an outside service.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Subcommand)]
pub(crate) enum AgentAction {
    /// List the tools this run may use, with what each does.
    Tools,
    /// Call any tool by name with JSON arguments (`--json`, `--json-file`, or `-` for stdin).
    Call {
        tool: String,
        /// The arguments as JSON text.
        #[arg(long, conflicts_with_all = ["json_file", "stdin"])]
        json: Option<String>,
        /// A file holding the arguments as JSON (`-` reads stdin).
        #[arg(long, value_name = "PATH", conflicts_with = "stdin")]
        json_file: Option<PathBuf>,
        /// `-`: read the arguments from stdin.
        #[arg(value_name = "-")]
        stdin: Option<String>,
    },
    /// List the tasks assigned to you (`task_list_mine`).
    Tasks {
        /// Only tasks with this status.
        #[arg(long)]
        status: Option<String>,
    },
    /// Read, comment on, move, update or create tasks.
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// List subordinate agents below you (`agent_list`).
    Agents {
        /// Only subordinates in this team below you.
        #[arg(long)]
        team: Option<String>,
        /// Only subordinates with this status (`active` or `paused`).
        #[arg(long)]
        status: Option<String>,
    },
    /// List teams below you (`team_list`).
    Teams,
    /// List projects in the company (`project_list`).
    Projects,
    /// List recent runs for yourself and subordinate agents below you (`run_list_recent`).
    Runs {
        /// Only runs by this agent (yourself or below you).
        #[arg(long)]
        agent: Option<String>,
        /// Only runs on this in-scope task.
        #[arg(long)]
        task: Option<String>,
        /// Only runs in this status.
        #[arg(long)]
        status: Option<String>,
        /// Maximum runs to return (1–100).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// List routines owned by you or live subordinates below you (`routine_list`).
    Routines {
        /// Only routines owned by this agent (yourself or a live subordinate).
        #[arg(long)]
        agent: Option<String>,
    },
    /// Create, update, pause, resume, delete, or run scheduled routines.
    Routine {
        #[command(subcommand)]
        action: RoutineAction,
    },
    /// List enabled connectors you are allowed to access (`connector_list`).
    Connectors,
    /// List in-scope Composio triggers on connectors you can access (`trigger_list`).
    Triggers {
        /// Only triggers on this accessible connector.
        #[arg(long)]
        connector: Option<String>,
    },
    /// Inspect trigger types/events and create, update, or delete Composio triggers.
    Trigger {
        #[command(subcommand)]
        action: TriggerAction,
    },
    /// Search, list, read and write memory pages.
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Ask the owner for approval, or run a call the owner approved.
    Approval {
        #[command(subcommand)]
        action: ApprovalAction,
    },
    /// Write your own instructions (during your introduction task, or any time the owner lets you).
    Instructions {
        #[command(subcommand)]
        action: InstructionsAction,
    },
    /// Change an agent below you: its name, role, instructions, tool, or attached projects
    /// (`agent_update`).
    Update {
        agent_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Write the instructions from this file, or `-` for stdin.
        #[arg(long = "instructions", conflicts_with = "instructions_file")]
        instructions: Option<String>,
        #[arg(long = "instructions-file", conflicts_with = "instructions")]
        instructions_file: Option<PathBuf>,
        #[arg(long)]
        adapter: Option<String>,
        /// Attach these projects to the agent (repeatable); replaces the whole set.
        #[arg(long = "project")]
        projects: Vec<String>,
        /// Detach every project from the agent.
        #[arg(long = "clear-projects", conflicts_with = "projects")]
        clear_projects: bool,
        /// The project a work task without an explicit project belongs to.
        #[arg(long = "default-project", conflicts_with = "clear_default_project")]
        default_project: Option<String>,
        /// Clear the agent's default project.
        #[arg(long = "clear-default-project")]
        clear_default_project: bool,
        /// Heartbeat interval in seconds (0 clears it).
        #[arg(long = "heartbeat")]
        heartbeat_interval_s: Option<i64>,
        /// Memory trust: `trusted` or `low`.
        #[arg(long)]
        trust: Option<String>,
        /// Whether it may change its own instructions.
        #[arg(long = "own-instructions")]
        can_edit_own_instructions: Option<bool>,
        /// Whether it may use every connector.
        #[arg(long = "use-all-connectors")]
        use_all_connectors: Option<bool>,
        /// Who it reports to (you or a live agent strictly below you).
        #[arg(long = "reports-to")]
        reports_to: Option<String>,
        /// The team it belongs to (a team strictly below you).
        #[arg(long = "team")]
        team: Option<String>,
        /// Its fallback model mode.
        #[arg(long = "fallback-mode")]
        fallback_mode: Option<String>,
        /// Its ordered fallback models (repeatable); replaces the whole chain.
        #[arg(long = "fallback")]
        fallback: Vec<String>,
        /// Clear its fallback chain.
        #[arg(long = "clear-fallback", conflicts_with = "fallback")]
        clear_fallback: bool,
        /// Its default workspace mode.
        #[arg(long = "workspace-mode")]
        workspace_mode: Option<String>,
        /// Clear its default workspace mode.
        #[arg(long = "clear-workspace-mode", conflicts_with = "workspace_mode")]
        clear_workspace_mode: bool,
    },
    /// Read one agent strictly below you with its settings, adapter_config and grants (`agent_get`).
    Agent { agent_id: String },
    /// List and change one agent's connector grants (`agent_connector_grants`,
    /// `agent_connector_grant`, `agent_connector_revoke`).
    AgentGrants {
        #[command(subcommand)]
        action: AgentGrantsAction,
    },
    /// List, set and delete the monthly budgets on agents and teams below you.
    Budget {
        #[command(subcommand)]
        action: BudgetAction,
    },
    /// Read and cancel one run of yours or of an agent below you.
    Run {
        #[command(subcommand)]
        action: RunAction,
    },
    /// List the skills you and the teams you lead or contain have (`skill_list`).
    Skills,
    /// Bridge stdio MCP JSON-RPC to zerohead's `/mcp` endpoint using `ZEROHEAD_AGENT_SESSION`.
    #[command(hide = true)]
    McpStdio,
}

#[derive(Subcommand)]
pub(crate) enum AgentGrantsAction {
    /// List the connector grants one agent strictly below you holds (`agent_connector_grants`).
    List { agent_id: String },
    /// Give one agent strictly below you access to a connector you can access
    /// (`agent_connector_grant`). Without `--tool` the whole connector.
    Grant {
        agent_id: String,
        connector_id: String,
        /// A tool name on the connector to grant (repeatable); replaces the whole set.
        #[arg(long = "tool")]
        tools: Vec<String>,
    },
    /// Take one agent strictly below you's grant on a connector away (`agent_connector_revoke`).
    Revoke {
        agent_id: String,
        connector_id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum BudgetAction {
    /// List the monthly budgets on agents and teams below you (`budget_list`).
    List,
    /// Set the monthly spend budget of one agent or team below you (`budget_set`).
    Set {
        /// The agent strictly below you to budget.
        #[arg(long = "agent", conflicts_with = "team")]
        agent: Option<String>,
        /// The team strictly below you to budget.
        #[arg(long = "team", conflicts_with = "agent")]
        team: Option<String>,
        /// The monthly limit in units of $0.0000001.
        #[arg(long = "limit")]
        limit_e7: i64,
        /// The percentage (1-100, default 80) that warns before the limit.
        #[arg(long = "warn")]
        warn_percent: Option<i64>,
        /// Stop the agent hard at the limit (default true).
        #[arg(long = "hard-stop")]
        hard_stop: Option<bool>,
        /// The reservation held before a run, in units of $0.0000001 (default 5000000).
        #[arg(long = "reservation")]
        reservation_e7: Option<i64>,
    },
    /// Delete the monthly budget of one agent or team below you (`budget_delete`).
    Delete { budget_id: String },
}

#[derive(Subcommand)]
pub(crate) enum RunAction {
    /// Read one run of yours or of an agent below you with its log (`run_get`).
    Show {
        run_id: String,
        /// Only log entries with a sequence number after this.
        #[arg(long = "after-seq")]
        after_seq: Option<u64>,
    },
    /// Cancel a running run of yours or of an agent below you (`run_cancel`).
    Cancel { run_id: String },
}

#[derive(Subcommand)]
pub(crate) enum TaskAction {
    /// Read a task with its comments and blockers (`task_get`).
    Show { task_id: String },
    /// Comment on a task (`task_comment`).
    Comment { task_id: String, text: String },
    /// Change a task's status (`task_set_status`).
    Status {
        task_id: String,
        status: String,
        /// When set with `done`, atomically marks all open in-scope subtasks done too.
        #[arg(long = "include-subtasks")]
        include_subtasks: bool,
    },
    /// Give a task that was given to a team under you to one of its people (`task_assign`).
    Assign {
        task_id: String,
        agent_id: String,
        /// Model for this task instead of the agent's default.
        #[arg(long = "model-override")]
        model_override: Option<String>,
        /// Effort level for this task (off, minimal, low, medium, high, xhigh, max, ultra).
        #[arg(long = "effort-override")]
        effort_override: Option<String>,
    },
    /// Create a task (`task_create`).
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// The agent to assign it to: yourself (the default) or one who reports to you.
        #[arg(long, conflicts_with = "team")]
        assignee: Option<String>,
        /// A team below you to assign the task to instead of an agent.
        #[arg(long, conflicts_with = "assignee")]
        team: Option<String>,
        /// Project ID this task belongs to.
        #[arg(long, conflicts_with = "no_project")]
        project: Option<String>,
        /// Leave the task with no project, even when the assignee has a default project.
        #[arg(long = "no-project", conflicts_with = "project")]
        no_project: bool,
        /// The task this one belongs under.
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        /// In-scope task ID that blocks this task (repeatable).
        #[arg(long = "blocked-by")]
        blocked_by: Vec<String>,
        /// Workspace mode override (`in_place` or `worktree`).
        #[arg(long = "workspace-mode")]
        workspace_mode: Option<String>,
        /// Model for this task instead of the agent's default.
        #[arg(long = "model-override")]
        model_override: Option<String>,
        /// Effort level for this task (off, minimal, low, medium, high, xhigh, max, ultra).
        #[arg(long = "effort-override")]
        effort_override: Option<String>,
    },
    /// List tasks assigned to subordinate agents or teams below you (`task_list_below`).
    Below {
        /// Only tasks with this status.
        #[arg(long)]
        status: Option<String>,
        /// Only tasks assigned to this subordinate agent.
        #[arg(long, conflicts_with = "team")]
        assignee: Option<String>,
        /// Only tasks assigned to this team below you.
        #[arg(long, conflicts_with = "assignee")]
        team: Option<String>,
        /// Only tasks in this project.
        #[arg(long)]
        project: Option<String>,
        /// Only child tasks of this in-scope parent task.
        #[arg(long)]
        parent: Option<String>,
        /// Maximum tasks to return (1–200).
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Update fields on an in-scope task (`task_update`).
    Update {
        task_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        priority: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, conflicts_with = "team")]
        assignee: Option<String>,
        #[arg(long, conflicts_with = "assignee")]
        team: Option<String>,
        #[arg(long, conflicts_with = "clear_project")]
        project: Option<String>,
        #[arg(long = "clear-project")]
        clear_project: bool,
        #[arg(long, conflicts_with = "clear_parent")]
        parent: Option<String>,
        #[arg(long = "clear-parent")]
        clear_parent: bool,
        /// Replace blockers with these in-scope task IDs (repeatable).
        #[arg(long = "blocked-by", conflicts_with = "clear_blocked_by")]
        blocked_by: Vec<String>,
        /// Clear all blockers on the task.
        #[arg(long = "clear-blocked-by")]
        clear_blocked_by: bool,
        #[arg(long = "workspace-mode", conflicts_with = "clear_workspace_mode")]
        workspace_mode: Option<String>,
        #[arg(long = "clear-workspace-mode")]
        clear_workspace_mode: bool,
        /// Model for this task instead of the agent's default.
        #[arg(long = "model-override", conflicts_with = "clear_model_override")]
        model_override: Option<String>,
        /// Follow the agent's default model again.
        #[arg(long = "clear-model-override")]
        clear_model_override: bool,
        /// Effort level for this task (off, minimal, low, medium, high, xhigh, max, ultra).
        #[arg(long = "effort-override", conflicts_with = "clear_effort_override")]
        effort_override: Option<String>,
        /// Follow the agent's default effort again.
        #[arg(long = "clear-effort-override")]
        clear_effort_override: bool,
        /// When set with `--status done`, atomically marks all open in-scope subtasks done too.
        #[arg(long = "include-subtasks")]
        include_subtasks: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum RoutineAction {
    /// Create a scheduled routine (`routine_create`).
    Create {
        #[arg(long)]
        title: String,
        /// Instructions text for each scheduled task.
        #[arg(long, conflicts_with = "instructions_file")]
        instructions: Option<String>,
        /// File holding instructions (`-` reads stdin).
        #[arg(long = "instructions-file", value_name = "PATH")]
        instructions_file: Option<PathBuf>,
        /// Target agent ID (defaults to yourself; must be yourself or a live subordinate).
        #[arg(long)]
        agent: Option<String>,
        /// Run every day at `HH:MM`.
        #[arg(long, value_name = "HH:MM", conflicts_with_all = ["weekdays", "at", "every_hours", "schedule_json"])]
        daily: Option<String>,
        /// Run on these weekdays (comma-separated, e.g. `mon,wed,fri`), paired with `--at`.
        #[arg(long, value_name = "DAYS", requires = "at", conflicts_with_all = ["daily", "every_hours", "schedule_json"])]
        weekdays: Option<String>,
        /// Clock time `HH:MM` for `--weekdays`.
        #[arg(long, value_name = "HH:MM", requires = "weekdays", conflicts_with_all = ["daily", "every_hours", "schedule_json"])]
        at: Option<String>,
        /// Run every `N` hours (1–24).
        #[arg(long = "every-hours", value_name = "HOURS", conflicts_with_all = ["daily", "weekdays", "at", "schedule_json"])]
        every_hours: Option<u32>,
        /// Raw schedule JSON object (`{"kind": ...}`).
        #[arg(long = "schedule-json", value_name = "JSON", conflicts_with_all = ["daily", "weekdays", "at", "every_hours"])]
        schedule_json: Option<String>,
        /// IANA time zone name (e.g. `UTC`, `America/New_York`).
        #[arg(long = "time-zone")]
        time_zone: String,
        /// Create paused so it does not run until resumed.
        #[arg(long)]
        paused: bool,
        /// Owner notification mode (`each_time`, `only_when_needed`, or `never`).
        #[arg(long)]
        notify: Option<String>,
    },
    /// Update an in-scope routine (`routine_update`).
    Update {
        routine_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, conflicts_with = "instructions_file")]
        instructions: Option<String>,
        #[arg(long = "instructions-file", value_name = "PATH")]
        instructions_file: Option<PathBuf>,
        /// Reassign to yourself or a live subordinate below you.
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, value_name = "HH:MM", conflicts_with_all = ["weekdays", "at", "every_hours", "schedule_json"])]
        daily: Option<String>,
        #[arg(long, value_name = "DAYS", requires = "at", conflicts_with_all = ["daily", "every_hours", "schedule_json"])]
        weekdays: Option<String>,
        #[arg(long, value_name = "HH:MM", requires = "weekdays", conflicts_with_all = ["daily", "every_hours", "schedule_json"])]
        at: Option<String>,
        #[arg(long = "every-hours", value_name = "HOURS", conflicts_with_all = ["daily", "weekdays", "at", "schedule_json"])]
        every_hours: Option<u32>,
        #[arg(long = "schedule-json", value_name = "JSON", conflicts_with_all = ["daily", "weekdays", "at", "every_hours"])]
        schedule_json: Option<String>,
        #[arg(long = "time-zone")]
        time_zone: Option<String>,
        #[arg(long)]
        notify: Option<String>,
    },
    /// Pause an in-scope routine (`routine_pause`).
    Pause { routine_id: String },
    /// Resume an in-scope routine (`routine_resume`).
    Resume { routine_id: String },
    /// Delete an in-scope routine (`routine_delete`).
    Delete { routine_id: String },
    /// Run an in-scope routine immediately under normal limits (`routine_run_now`).
    RunNow { routine_id: String },
}

#[derive(Subcommand)]
pub(crate) enum TriggerAction {
    /// List available Composio trigger types for an accessible connector (`trigger_types`).
    Types { connector_id: String },
    /// Create a Composio trigger on an accessible connector (`trigger_create`).
    Create {
        #[arg(long)]
        connector: String,
        #[arg(long)]
        slug: String,
        /// Trigger config as a JSON object.
        #[arg(long, conflicts_with = "config_file")]
        config: Option<String>,
        /// File holding trigger config JSON (`-` reads stdin).
        #[arg(long = "config-file", value_name = "PATH")]
        config_file: Option<PathBuf>,
        /// Rule: `record` (default) or `create_task`.
        #[arg(long)]
        rule: Option<String>,
        /// Target agent ID for `create_task` (defaults to yourself; omit for `record`).
        #[arg(long)]
        agent: Option<String>,
        /// Optional task title template using `{field}` placeholders.
        #[arg(long)]
        template: Option<String>,
        /// Hourly task cap (0–60).
        #[arg(long = "per-hour")]
        per_hour: Option<u32>,
        /// Daily task cap (0–60).
        #[arg(long = "per-day")]
        per_day: Option<u32>,
        /// How a held trigger resumes: `owner` or `auto`.
        #[arg(long)]
        resume: Option<String>,
    },
    /// Update an in-scope Composio trigger (`trigger_update`).
    Update {
        trigger_id: String,
        /// Pause (`true`) or resume (`false`) the trigger.
        #[arg(long)]
        paused: Option<bool>,
        /// Rule: `record` or `create_task`.
        #[arg(long)]
        rule: Option<String>,
        /// Target agent ID (yourself or a live subordinate).
        #[arg(long, conflicts_with = "clear_agent")]
        agent: Option<String>,
        /// Clear `agent_id`.
        #[arg(long = "clear-agent")]
        clear_agent: bool,
        /// Task title template.
        #[arg(long, conflicts_with = "clear_template")]
        template: Option<String>,
        /// Clear task title template.
        #[arg(long = "clear-template")]
        clear_template: bool,
        /// Hourly task cap (0–60).
        #[arg(long = "per-hour")]
        per_hour: Option<u32>,
        /// Daily task cap (0–60).
        #[arg(long = "per-day")]
        per_day: Option<u32>,
        /// How a held trigger resumes: `owner` or `auto`.
        #[arg(long)]
        resume: Option<String>,
    },
    /// Delete an in-scope Composio trigger (`trigger_delete`).
    Delete { trigger_id: String },
    /// List recent trigger events for accessible, in-scope triggers (`trigger_events`).
    Events {
        /// Only events for this accessible, in-scope trigger.
        #[arg(long)]
        trigger: Option<String>,
        /// Maximum events to return (1–200).
        #[arg(long)]
        limit: Option<u32>,
    },
}

#[derive(Subcommand)]
pub(crate) enum MemoryAction {
    /// Search memory pages (`memory_search`).
    Search {
        query: String,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// List memory pages, optionally in one folder (`memory_list`).
    List { folder: Option<String> },
    /// Read a memory page (`memory_read`).
    Read { path: String },
    /// Create or update a memory page from a file, or `-` for stdin (`memory_write`).
    Write {
        path: String,
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        /// What changed, for the page's history.
        #[arg(long, default_value = "Written with the zerohead CLI")]
        message: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ApprovalAction {
    /// Ask the owner to approve something, then stop and wait (`approval_request`).
    Request {
        #[arg(long)]
        title: String,
        #[arg(long)]
        details: String,
        #[arg(long)]
        kind: Option<String>,
        /// The task it is for; your own, or none.
        #[arg(long)]
        task: Option<String>,
    },
    /// Run a call the owner approved, once (`approval_run`).
    Run { approval_id: String },
}

#[derive(Subcommand)]
pub(crate) enum InstructionsAction {
    /// Set your instructions from a file, or `-` for stdin (`set_my_instructions`).
    Set {
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        /// A new title too.
        #[arg(long)]
        title: Option<String>,
    },
}

/// Runs one command and returns the process's exit code: 0 when it worked, 1 with the reason on
/// stderr otherwise (the tool's own words when it refused).
pub(crate) fn run(action: AgentAction) -> i32 {
    if matches!(action, AgentAction::McpStdio) {
        return run_mcp_stdio();
    }
    match outcome(action) {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            0
        }
        Err(words) => {
            eprintln!("{words}");
            1
        }
    }
}

fn outcome(action: AgentAction) -> Result<String, String> {
    let session = Session::from_env()?;
    let (tool, arguments) = match action {
        AgentAction::Tools => return session.tools(),
        AgentAction::Call {
            tool,
            json,
            json_file,
            stdin,
        } => {
            let text = match (json, json_file, stdin) {
                (Some(text), _, _) => text,
                (None, Some(path), _) => read_input(&path)?,
                (None, None, Some(dash)) if dash == "-" => read_input(Path::new("-"))?,
                (None, None, Some(other)) => {
                    return Err(format!(
                        "`{other}` is not an option here: pass the arguments with --json, \
                         --json-file, or - for stdin"
                    ));
                }
                (None, None, None) => "{}".to_owned(),
            };
            let arguments: Value = serde_json::from_str(&text)
                .map_err(|error| format!("The arguments are not JSON: {error}"))?;
            if !arguments.is_object() {
                return Err("The arguments must be a JSON object.".to_owned());
            }
            (tool, arguments)
        }
        AgentAction::Tasks { status } => ("task_list_mine".into(), object([("status", status)])),
        AgentAction::Task { action } => match action {
            TaskAction::Show { task_id } => ("task_get".into(), json!({"task_id": task_id})),
            TaskAction::Comment { task_id, text } => (
                "task_comment".into(),
                json!({"task_id": task_id, "body": text}),
            ),
            TaskAction::Status {
                task_id,
                status,
                include_subtasks,
            } => {
                let mut arguments = json!({"task_id": task_id, "status": status});
                if include_subtasks {
                    arguments["include_subtasks"] = json!(true);
                }
                ("task_set_status".into(), arguments)
            }
            TaskAction::Assign {
                task_id,
                agent_id,
                model_override,
                effort_override,
            } => {
                let mut arguments =
                    object([("task_id", Some(task_id)), ("agent_id", Some(agent_id))]);
                if let Some(model) = model_override {
                    arguments["model_override"] = json!(model);
                }
                if let Some(effort) = effort_override {
                    arguments["effort_override"] = json!(effort);
                }
                ("task_assign".into(), arguments)
            }
            TaskAction::Create {
                title,
                description,
                assignee,
                team,
                project,
                no_project,
                parent,
                priority,
                blocked_by,
                workspace_mode,
                model_override,
                effort_override,
            } => {
                let mut arguments = object([
                    ("title", Some(title)),
                    ("description", description),
                    ("assignee_agent_id", assignee),
                    ("assignee_team_id", team),
                    ("project_id", project),
                    ("parent_task_id", parent),
                    ("priority", priority),
                    ("workspace_mode", workspace_mode),
                    ("model_override", model_override),
                    ("effort_override", effort_override),
                ]);
                if no_project {
                    arguments["project_id"] = Value::Null;
                }
                if !blocked_by.is_empty() {
                    arguments["blocked_by"] = json!(blocked_by);
                }
                ("task_create".into(), arguments)
            }
            TaskAction::Below {
                status,
                assignee,
                team,
                project,
                parent,
                limit,
            } => {
                let mut arguments = object([
                    ("status", status),
                    ("assignee_agent_id", assignee),
                    ("assignee_team_id", team),
                    ("project_id", project),
                    ("parent_task_id", parent),
                ]);
                if let Some(limit) = limit {
                    arguments["limit"] = json!(limit);
                }
                ("task_list_below".into(), arguments)
            }
            TaskAction::Update {
                task_id,
                title,
                description,
                priority,
                status,
                assignee,
                team,
                project,
                clear_project,
                parent,
                clear_parent,
                blocked_by,
                clear_blocked_by,
                workspace_mode,
                clear_workspace_mode,
                model_override,
                clear_model_override,
                effort_override,
                clear_effort_override,
                include_subtasks,
            } => {
                let mut arguments = object([
                    ("task_id", Some(task_id)),
                    ("title", title),
                    ("description", description),
                    ("priority", priority),
                    ("status", status),
                    ("assignee_agent_id", assignee),
                    ("assignee_team_id", team),
                    ("project_id", project),
                    ("parent_task_id", parent),
                    ("workspace_mode", workspace_mode),
                    ("model_override", model_override),
                    ("effort_override", effort_override),
                ]);
                if clear_project {
                    arguments["project_id"] = Value::Null;
                }
                if clear_parent {
                    arguments["parent_task_id"] = Value::Null;
                }
                if clear_blocked_by {
                    arguments["blocked_by"] = json!([]);
                } else if !blocked_by.is_empty() {
                    arguments["blocked_by"] = json!(blocked_by);
                }
                if clear_workspace_mode {
                    arguments["workspace_mode"] = Value::Null;
                }
                if clear_model_override {
                    arguments["model_override"] = Value::Null;
                }
                if clear_effort_override {
                    arguments["effort_override"] = Value::Null;
                }
                if include_subtasks {
                    arguments["include_subtasks"] = json!(true);
                }
                ("task_update".into(), arguments)
            }
        },
        AgentAction::Agents { team, status } => (
            "agent_list".into(),
            object([("team_id", team), ("status", status)]),
        ),
        AgentAction::Teams => ("team_list".into(), json!({})),
        AgentAction::Projects => ("project_list".into(), json!({})),
        AgentAction::Runs {
            agent,
            task,
            status,
            limit,
        } => {
            let mut arguments =
                object([("agent_id", agent), ("task_id", task), ("status", status)]);
            if let Some(limit) = limit {
                arguments["limit"] = json!(limit);
            }
            ("run_list_recent".into(), arguments)
        }
        AgentAction::Routines { agent } => ("routine_list".into(), object([("agent_id", agent)])),
        AgentAction::Routine { action } => match action {
            RoutineAction::Create {
                title,
                instructions,
                instructions_file,
                agent,
                daily,
                weekdays,
                at,
                every_hours,
                schedule_json,
                time_zone,
                paused,
                notify,
            } => {
                let schedule =
                    parse_routine_schedule(daily, weekdays, at, every_hours, schedule_json)?
                        .ok_or_else(|| {
                            "Pass one schedule option: --daily HH:MM, --weekdays DAYS --at HH:MM, \
                     --every-hours N, or --schedule-json JSON."
                                .to_owned()
                        })?;
                let instructions = match (instructions, instructions_file) {
                    (Some(text), None) => Some(text),
                    (None, Some(path)) => Some(read_input(&path)?),
                    _ => None,
                };
                let mut arguments = object([
                    ("title", Some(title)),
                    ("instructions", instructions),
                    ("agent_id", agent),
                    ("time_zone", Some(time_zone)),
                    ("notify", notify),
                ]);
                arguments["schedule"] = schedule;
                if paused {
                    arguments["paused"] = json!(true);
                }
                ("routine_create".into(), arguments)
            }
            RoutineAction::Update {
                routine_id,
                title,
                instructions,
                instructions_file,
                agent,
                daily,
                weekdays,
                at,
                every_hours,
                schedule_json,
                time_zone,
                notify,
            } => {
                let schedule =
                    parse_routine_schedule(daily, weekdays, at, every_hours, schedule_json)?;
                let instructions = match (instructions, instructions_file) {
                    (Some(text), None) => Some(text),
                    (None, Some(path)) => Some(read_input(&path)?),
                    _ => None,
                };
                let mut arguments = object([
                    ("routine_id", Some(routine_id)),
                    ("title", title),
                    ("instructions", instructions),
                    ("agent_id", agent),
                    ("time_zone", time_zone),
                    ("notify", notify),
                ]);
                if let Some(schedule) = schedule {
                    arguments["schedule"] = schedule;
                }
                ("routine_update".into(), arguments)
            }
            RoutineAction::Pause { routine_id } => {
                ("routine_pause".into(), json!({"routine_id": routine_id}))
            }
            RoutineAction::Resume { routine_id } => {
                ("routine_resume".into(), json!({"routine_id": routine_id}))
            }
            RoutineAction::Delete { routine_id } => {
                ("routine_delete".into(), json!({"routine_id": routine_id}))
            }
            RoutineAction::RunNow { routine_id } => {
                ("routine_run_now".into(), json!({"routine_id": routine_id}))
            }
        },
        AgentAction::Connectors => ("connector_list".into(), json!({})),
        AgentAction::Triggers { connector } => {
            ("trigger_list".into(), object([("connector_id", connector)]))
        }
        AgentAction::Trigger { action } => match action {
            TriggerAction::Types { connector_id } => (
                "trigger_types".into(),
                json!({"connector_id": connector_id}),
            ),
            TriggerAction::Create {
                connector,
                slug,
                config,
                config_file,
                rule,
                agent,
                template,
                per_hour,
                per_day,
                resume,
            } => {
                let mut arguments = object([
                    ("connector_id", Some(connector)),
                    ("slug", Some(slug)),
                    ("rule", rule),
                    ("agent_id", agent),
                    ("template", template),
                    ("resume", resume),
                ]);
                let config_text = match (config, config_file) {
                    (Some(text), None) => Some(text),
                    (None, Some(path)) => Some(read_input(&path)?),
                    _ => None,
                };
                if let Some(text) = config_text {
                    let parsed: Value = serde_json::from_str(&text)
                        .map_err(|error| format!("The trigger config is not JSON: {error}"))?;
                    if !parsed.is_object() {
                        return Err("The trigger config must be a JSON object.".to_owned());
                    }
                    arguments["config"] = parsed;
                }
                if let Some(per_hour) = per_hour {
                    arguments["per_hour"] = json!(per_hour);
                }
                if let Some(per_day) = per_day {
                    arguments["per_day"] = json!(per_day);
                }
                ("trigger_create".into(), arguments)
            }
            TriggerAction::Update {
                trigger_id,
                paused,
                rule,
                agent,
                clear_agent,
                template,
                clear_template,
                per_hour,
                per_day,
                resume,
            } => {
                let mut arguments = object([
                    ("trigger_id", Some(trigger_id)),
                    ("rule", rule),
                    ("agent_id", agent),
                    ("template", template),
                    ("resume", resume),
                ]);
                if let Some(paused) = paused {
                    arguments["paused"] = json!(paused);
                }
                if clear_agent {
                    arguments["agent_id"] = Value::Null;
                }
                if clear_template {
                    arguments["template"] = Value::Null;
                }
                if let Some(per_hour) = per_hour {
                    arguments["per_hour"] = json!(per_hour);
                }
                if let Some(per_day) = per_day {
                    arguments["per_day"] = json!(per_day);
                }
                ("trigger_update".into(), arguments)
            }
            TriggerAction::Delete { trigger_id } => {
                ("trigger_delete".into(), json!({"trigger_id": trigger_id}))
            }
            TriggerAction::Events { trigger, limit } => {
                let mut arguments = object([("trigger_id", trigger)]);
                if let Some(limit) = limit {
                    arguments["limit"] = json!(limit);
                }
                ("trigger_events".into(), arguments)
            }
        },
        AgentAction::Memory { action } => match action {
            MemoryAction::Search { query, limit } => {
                let mut arguments = json!({"query": query});
                if let Some(limit) = limit {
                    arguments["limit"] = json!(limit);
                }
                ("memory_search".into(), arguments)
            }
            MemoryAction::List { folder } => ("memory_list".into(), object([("folder", folder)])),
            MemoryAction::Read { path } => ("memory_read".into(), json!({"path": path})),
            MemoryAction::Write {
                path,
                file,
                message,
            } => (
                "memory_write".into(),
                json!({"path": path, "content": read_input(&file)?, "message": message}),
            ),
        },
        AgentAction::Approval { action } => match action {
            ApprovalAction::Request {
                title,
                details,
                kind,
                task,
            } => (
                "approval_request".into(),
                object([
                    ("title", Some(title)),
                    ("details", Some(details)),
                    ("kind", kind),
                    ("task_id", task),
                ]),
            ),
            ApprovalAction::Run { approval_id } => {
                ("approval_run".into(), json!({"approval_id": approval_id}))
            }
        },
        AgentAction::Instructions {
            action: InstructionsAction::Set { file, title },
        } => (
            "set_my_instructions".into(),
            object([("instructions", Some(read_input(&file)?)), ("title", title)]),
        ),
        AgentAction::Update {
            agent_id,
            name,
            title,
            instructions,
            instructions_file,
            adapter,
            projects,
            clear_projects,
            default_project,
            clear_default_project,
            heartbeat_interval_s,
            trust,
            can_edit_own_instructions,
            use_all_connectors,
            reports_to,
            team,
            fallback_mode,
            fallback,
            clear_fallback,
            workspace_mode,
            clear_workspace_mode,
        } => {
            let instructions_value = match (&instructions, &instructions_file) {
                (Some(text), _) => Some(Value::String(text.clone())),
                (None, Some(file)) => Some(Value::String(read_input(file)?)),
                (None, None) => None,
            };
            let mut arguments = object([
                ("agent_id", Some(agent_id)),
                ("name", name),
                ("title", title),
                ("adapter", adapter),
                ("trust", trust),
                ("reports_to", reports_to),
                ("team_id", team),
                ("fallback_mode", fallback_mode),
                ("workspace_mode", workspace_mode),
            ]);
            if let Some(instructions) = instructions_value {
                arguments["instructions"] = instructions;
            }
            if !projects.is_empty() {
                arguments["project_ids"] = json!(projects);
            }
            if clear_projects {
                arguments["project_ids"] = json!([]);
            }
            if let Some(default) = default_project {
                arguments["default_project_id"] = Value::String(default);
            }
            if clear_default_project {
                arguments["default_project_id"] = Value::Null;
            }
            if let Some(seconds) = heartbeat_interval_s {
                arguments["heartbeat_interval_s"] = json!(seconds);
            }
            if let Some(own) = can_edit_own_instructions {
                arguments["can_edit_own_instructions"] = json!(own);
            }
            if let Some(all) = use_all_connectors {
                arguments["use_all_connectors"] = json!(all);
            }
            if !fallback.is_empty() {
                arguments["fallback_chain"] = json!(fallback);
            }
            if clear_fallback {
                arguments["fallback_chain"] = json!([]);
            }
            if clear_workspace_mode {
                arguments["workspace_mode"] = Value::Null;
            }
            ("agent_update".into(), arguments)
        }
        AgentAction::Agent { agent_id } => ("agent_get".into(), json!({"agent_id": agent_id})),
        AgentAction::AgentGrants { action } => match action {
            AgentGrantsAction::List { agent_id } => (
                "agent_connector_grants".into(),
                json!({"agent_id": agent_id}),
            ),
            AgentGrantsAction::Grant {
                agent_id,
                connector_id,
                tools,
            } => {
                let mut arguments = object([
                    ("agent_id", Some(agent_id)),
                    ("connector_id", Some(connector_id)),
                ]);
                if !tools.is_empty() {
                    arguments["tools"] = json!(tools);
                }
                ("agent_connector_grant".into(), arguments)
            }
            AgentGrantsAction::Revoke {
                agent_id,
                connector_id,
            } => (
                "agent_connector_revoke".into(),
                object([
                    ("agent_id", Some(agent_id)),
                    ("connector_id", Some(connector_id)),
                ]),
            ),
        },
        AgentAction::Budget { action } => match action {
            BudgetAction::List => ("budget_list".into(), json!({})),
            BudgetAction::Set {
                agent,
                team,
                limit_e7,
                warn_percent,
                hard_stop,
                reservation_e7,
            } => {
                let mut arguments = object([("agent_id", agent), ("team_id", team)]);
                arguments["limit_e7"] = json!(limit_e7);
                if let Some(warn) = warn_percent {
                    arguments["warn_percent"] = json!(warn);
                }
                if let Some(hard) = hard_stop {
                    arguments["hard_stop"] = json!(hard);
                }
                if let Some(reservation) = reservation_e7 {
                    arguments["reservation_e7"] = json!(reservation);
                }
                ("budget_set".into(), arguments)
            }
            BudgetAction::Delete { budget_id } => {
                ("budget_delete".into(), json!({"budget_id": budget_id}))
            }
        },
        AgentAction::Run { action } => match action {
            RunAction::Show { run_id, after_seq } => {
                let mut arguments = json!({"run_id": run_id});
                if let Some(after) = after_seq {
                    arguments["after_seq"] = json!(after);
                }
                ("run_get".into(), arguments)
            }
            RunAction::Cancel { run_id } => ("run_cancel".into(), json!({"run_id": run_id})),
        },
        AgentAction::Skills => ("skill_list".into(), json!({})),
        AgentAction::McpStdio => unreachable!("handled in run()"),
    };
    session.call(&tool, arguments)
}

/// Parses one of the CLI routine schedule flags into the MCP `RoutineSchedule` JSON object.
fn parse_routine_schedule(
    daily: Option<String>,
    weekdays: Option<String>,
    at: Option<String>,
    every_hours: Option<u32>,
    schedule_json: Option<String>,
) -> Result<Option<Value>, String> {
    if let Some(at) = daily {
        return Ok(Some(json!({"kind": "daily", "at": at})));
    }
    if let Some(raw_days) = weekdays {
        let days: Vec<String> = raw_days
            .split(',')
            .map(|part| part.trim().to_ascii_lowercase())
            .filter(|part| !part.is_empty())
            .collect();
        let at = at.ok_or_else(|| "--weekdays requires --at HH:MM".to_owned())?;
        return Ok(Some(json!({"kind": "weekdays", "days": days, "at": at})));
    }
    if let Some(hours) = every_hours {
        return Ok(Some(json!({"kind": "every_hours", "hours": hours})));
    }
    if let Some(raw) = schedule_json {
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|error| format!("The schedule is not JSON: {error}"))?;
        if !parsed.is_object() {
            return Err("The schedule must be a JSON object.".to_owned());
        }
        return Ok(Some(parsed));
    }
    Ok(None)
}

/// A JSON object of the fields that are given.
fn object<const N: usize>(fields: [(&str, Option<String>); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(name, value)| Some((name.to_owned(), Value::String(value?))))
            .collect(),
    )
}

/// A file's text, or stdin's for `-`.
fn read_input(path: &Path) -> Result<String, String> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| format!("Could not read stdin: {error}"))?;
        return Ok(text);
    }
    std::fs::read_to_string(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))
}

/// Stdio-to-HTTP MCP bridge for harnesses (such as Antigravity `agy`) whose `mcp_config.json`
/// does not expand environment variables in HTTP URLs or headers. Reads `ZEROHEAD_AGENT_SESSION`
/// from the run's environment so no bearer token is ever written to `mcp_config.json` or argv.
fn run_mcp_stdio() -> i32 {
    let session = Session::from_env().ok();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .proxy(None)
        .max_redirects(0)
        .build()
        .into();

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();

        let reply: Option<String> = match &session {
            Some(sess) => match agent
                .post(&sess.url)
                .header("Authorization", &sess.authorization)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .send(trimmed)
            {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    let body = resp.body_mut().read_to_string().unwrap_or_default();
                    let body = body.trim();
                    if !body.is_empty() {
                        Some(body.to_owned())
                    } else if status >= 400 {
                        id.map(|id| {
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {
                                    "code": -32603,
                                    "message": format!("zerohead MCP returned HTTP {status}")
                                }
                            })
                            .to_string()
                        })
                    } else {
                        None
                    }
                }
                Err(error) => id.map(|id| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32603,
                            "message": format!("Could not reach zerohead MCP: {error}")
                        }
                    })
                    .to_string()
                }),
            },
            None => id.map(|id| match req["method"].as_str() {
                Some("initialize") => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "zerohead", "version": "0"}
                    }
                })
                .to_string(),
                Some("tools/list") => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"tools": []}
                })
                .to_string(),
                Some("ping") => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                })
                .to_string(),
                _ => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": "zerohead MCP is only active inside a zerohead run"
                    }
                })
                .to_string(),
            }),
        };

        if let Some(text) = reply {
            let one_line = text.replace(['\r', '\n'], " ");
            if writeln!(out, "{one_line}").is_err() || out.flush().is_err() {
                break;
            }
        }
    }
    0
}

/// The run's tool endpoint and token.
struct Session {
    url: String,
    authorization: String,
}

impl Session {
    fn from_env() -> Result<Self, String> {
        let Some(path) = std::env::var_os(SESSION_VAR) else {
            return Err(
                "zerohead agent works only inside a zerohead run: ZEROHEAD_AGENT_SESSION is not \
                 set."
                    .to_owned(),
            );
        };
        let path = PathBuf::from(path);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "Could not read the run's session file {} ({error}). It is removed when the run \
                 ends.",
                path.display()
            )
        })?;
        let session: Value = serde_json::from_str(&text)
            .map_err(|_| "The run's session file is not one zerohead wrote.".to_owned())?;
        match (session["url"].as_str(), session["token"].as_str()) {
            (Some(url), Some(token)) if !url.is_empty() && !token.is_empty() => {
                check_endpoint(url)?;
                Ok(Self {
                    url: url.to_owned(),
                    authorization: format!("Bearer {token}"),
                })
            }
            _ => Err("The run's session file is not one zerohead wrote.".to_owned()),
        }
    }

    /// One JSON-RPC request; the answer's `result`, or the reason it failed in words.
    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            // The endpoint is this computer's server: never through a proxy.
            .proxy(None)
            // A redirect would carry the token somewhere else: it is an error.
            .max_redirects(0)
            .build()
            .into();
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut response = agent
            .post(&self.url)
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(body.to_string())
            .map_err(|error| format!("Could not reach zerohead: {error}"))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(
                "zerohead refused this session: the run it belongs to has ended.".to_owned(),
            );
        }
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|error| format!("Could not read zerohead's answer: {error}"))?;
        let answer: Value = serde_json::from_str(&text)
            .map_err(|_| format!("zerohead answered {status} with something that is not JSON."))?;
        if let Some(error) = answer.get("error") {
            return Err(match error["message"].as_str() {
                Some(message) if !message.is_empty() => message.to_owned(),
                _ => format!("zerohead answered {status} with an error and no words for it."),
            });
        }
        if !(200..300).contains(&status) {
            return Err(format!("zerohead answered {status}."));
        }
        match answer.get("result") {
            Some(result) => Ok(result.clone()),
            None => Err("zerohead answered in a way this program does not understand.".to_owned()),
        }
    }

    fn tools(&self) -> Result<String, String> {
        let result = self.request("tools/list", json!({}))?;
        let lines: Vec<String> = result["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|tool| {
                let name = tool["name"].as_str().unwrap_or_default();
                let description = tool["description"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{name}  {description}")
            })
            .collect();
        Ok(lines.join("\n"))
    }

    /// The tool's text, or its error words when it refused.
    fn call(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}))?;
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

/// The session file's endpoint must be the tool endpoint of a server on this computer, or one
/// reached over `https`: plain `http` only to loopback, `localhost`, or an address of this
/// computer itself (the server writes the address it is bound to). Anything else is refused, so a
/// changed session file cannot send the run's token over the network in the clear.
fn check_endpoint(url: &str) -> Result<(), String> {
    let refused = || {
        "The run's session file names an endpoint that is not zerohead's on this computer."
            .to_owned()
    };
    let uri: ureq::http::Uri = url.parse().map_err(|_| refused())?;
    if uri.path() != "/mcp" || uri.query().is_some() {
        return Err(refused());
    }
    let host = uri.host().ok_or_else(refused)?;
    match uri.scheme_str() {
        Some("https") => Ok(()),
        Some("http") if host.eq_ignore_ascii_case("localhost") => Ok(()),
        Some("http") => {
            let ip: IpAddr = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse()
                .map_err(|_| refused())?;
            if ip.is_loopback() || is_this_computer(ip) {
                Ok(())
            } else {
                Err(refused())
            }
        }
        _ => Err(refused()),
    }
}

/// Whether `ip` is an address of this computer: only those can be bound. Traffic to one never
/// leaves the computer.
fn is_this_computer(ip: IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && TcpListener::bind((ip, 0)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_overrides_cli_flags_are_accepted_and_conflicts_refused() {
        use crate::Cli;
        use clap::CommandFactory;
        let mut command = Cli::command();
        let task = command
            .find_subcommand_mut("agent")
            .expect("agent subcommand")
            .find_subcommand_mut("task")
            .expect("task subcommand")
            .clone();

        // The flags parse.
        assert!(
            task.clone()
                .try_get_matches_from([
                    "task",
                    "create",
                    "--title",
                    "Ship",
                    "--model-override",
                    "anthropic/claude-sonnet-4-5",
                    "--effort-override",
                    "high",
                ])
                .is_ok()
        );
        assert!(
            task.clone()
                .try_get_matches_from([
                    "task",
                    "update",
                    "t1",
                    "--clear-model-override",
                    "--effort-override",
                    "low",
                ])
                .is_ok()
        );
        assert!(
            task.clone()
                .try_get_matches_from(["task", "assign", "t1", "a1", "--model-override", "m"])
                .is_ok()
        );

        // Conflicting pairs are refused.
        assert!(
            task.clone()
                .try_get_matches_from([
                    "task",
                    "update",
                    "t1",
                    "--model-override",
                    "m",
                    "--clear-model-override",
                ])
                .is_err()
        );
        assert!(
            task.clone()
                .try_get_matches_from([
                    "task",
                    "update",
                    "t1",
                    "--effort-override",
                    "low",
                    "--clear-effort-override",
                ])
                .is_err()
        );
    }

    #[test]
    fn only_the_given_fields_are_sent() {
        let sent = object([
            ("title", Some("Ship".to_owned())),
            ("priority", None),
            ("parent_task_id", Some("t1".to_owned())),
        ]);
        assert_eq!(sent, json!({"title": "Ship", "parent_task_id": "t1"}));
    }

    #[test]
    fn routine_schedule_cli_flags_produce_expected_json() {
        assert_eq!(
            parse_routine_schedule(Some("09:00".into()), None, None, None, None).unwrap(),
            Some(json!({"kind": "daily", "at": "09:00"}))
        );
        assert_eq!(
            parse_routine_schedule(
                None,
                Some("Mon, wed , FRI".into()),
                Some("10:30".into()),
                None,
                None,
            )
            .unwrap(),
            Some(json!({"kind": "weekdays", "days": ["mon", "wed", "fri"], "at": "10:30"}))
        );
        assert_eq!(
            parse_routine_schedule(None, None, None, Some(4), None).unwrap(),
            Some(json!({"kind": "every_hours", "hours": 4}))
        );
        assert_eq!(
            parse_routine_schedule(
                None,
                None,
                None,
                None,
                Some(r#"{"kind":"daily","at":"07:15"}"#.into()),
            )
            .unwrap(),
            Some(json!({"kind": "daily", "at": "07:15"}))
        );
        assert!(parse_routine_schedule(None, None, None, None, Some("[]".into())).is_err());
        assert_eq!(
            parse_routine_schedule(None, None, None, None, None).unwrap(),
            None
        );
    }

    #[test]
    fn only_an_endpoint_on_this_computer_or_https_is_accepted() {
        for url in [
            "http://127.0.0.1:4100/mcp",
            "http://127.9.9.9:4100/mcp",
            "http://[::1]:4100/mcp",
            "http://localhost:4100/mcp",
            "https://zerohead.example/mcp",
        ] {
            assert_eq!(check_endpoint(url), Ok(()), "{url}");
        }
        for url in [
            "http://attacker.example/mcp",
            "http://192.0.2.10:4100/mcp",
            "http://0.0.0.0:4100/mcp",
            "http://127.0.0.1:4100/other",
            "http://127.0.0.1:4100/mcp?x=1",
            "https://zerohead.example/",
            "ftp://127.0.0.1/mcp",
            "not a url",
        ] {
            assert!(check_endpoint(url).is_err(), "{url}");
        }
    }

    /// A stand-in server on loopback that answers one request with `response`; the request it got
    /// comes back through the handle.
    fn stand_in(response: String) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            use std::io::Write;
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 4096];
            while !String::from_utf8_lossy(&seen).contains("\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                seen.extend_from_slice(&buffer[..read]);
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (format!("http://{address}/mcp"), handle)
    }

    fn session(url: String) -> Session {
        // A made-up token, built at run time.
        let token = format!(
            "test-{}-{:?}",
            std::process::id(),
            std::time::Instant::now()
        );
        Session {
            url,
            authorization: format!("Bearer {token}"),
        }
    }

    fn json_answer(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn a_redirect_is_not_followed() {
        // The redirect's address answers too, so a followed redirect is seen, not waited on.
        let (target, elsewhere) = stand_in(json_answer(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#));
        let (url, handle) = stand_in(format!(
            "HTTP/1.1 303 See Other\r\nLocation: {target}\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n"
        ));
        let answer = session(url).request("tools/list", json!({}));
        handle.join().unwrap();
        assert!(answer.is_err(), "{answer:?}");
        // Nobody went there: this probe is the first request it gets.
        let address = target
            .trim_start_matches("http://")
            .trim_end_matches("/mcp");
        let mut probe = std::net::TcpStream::connect(address).unwrap();
        std::io::Write::write_all(&mut probe, b"PROBE\r\n\r\n").unwrap();
        let seen = elsewhere.join().unwrap();
        assert!(
            seen.starts_with("PROBE"),
            "the redirect was followed: {seen}"
        );
    }

    #[test]
    fn only_an_answer_with_a_result_is_a_result() {
        for (body, words) in [
            (r#"{"jsonrpc":"2.0","id":1}"#, "does not understand"),
            (
                r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000}}"#,
                "an error",
            ),
            (
                r#"{"jsonrpc":"2.0","id":1,"error":{"message":7}}"#,
                "an error",
            ),
            (r#"{"jsonrpc":"2.0","id":1,"error":"no"}"#, "an error"),
            (
                r#"{"jsonrpc":"2.0","id":1,"error":{"message":"Not yours."}}"#,
                "Not yours.",
            ),
        ] {
            let (url, handle) = stand_in(json_answer(body));
            let answer = session(url).request("tools/list", json!({}));
            handle.join().unwrap();
            let error = answer.expect_err(body);
            assert!(error.contains(words), "{body}: {error}");
        }
        let (url, handle) = stand_in(json_answer(r#"{"jsonrpc":"2.0","id":1,"result":null}"#));
        assert_eq!(
            session(url).request("tools/list", json!({})),
            Ok(Value::Null)
        );
        handle.join().unwrap();
    }
}
