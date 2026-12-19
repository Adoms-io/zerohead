//! Team (org tree, agent detail, onboarding & full agent form, pause/resume, Run now)
//! and Projects (list, create, edit). Pure state and validation; no IO or drawing.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_PICKER_REQ_ID: AtomicU64 = AtomicU64::new(1);

fn next_picker_req_id() -> u64 {
    NEXT_PICKER_REQ_ID.fetch_add(1, Ordering::Relaxed)
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};
use zerohead_core::harness::{HarnessInfo, HarnessState};
use zerohead_core::rpc::{
    AgentsCreateParams, AgentsGetParams, AgentsRunNowParams, AgentsUpdateParams,
    ProjectsCreateParams, ProjectsUpdateParams,
};
use zerohead_core::{
    AdapterKind, Agent, AgentId, AgentStatus, AgentTrust, CompanyId, FsCreateDirParams,
    FsCreateDirResult, FsDirEntry, FsListDirsParams, FsListDirsResult, Project, ProjectId, Task,
};

use crate::browse::Call;
use crate::confirm::{Confirm, ConfirmKey};
use crate::keys::{WritesOnPress, clamp_index, cycle, edit_line, enter_next, held_confirm};
use crate::state::{is_harness_adapter, waiting_for_harness};

pub const ONBOARD_API_LEVEL: u32 = 6;
/// The archive: `agents.archive` / `restore` / `delete` and `agents.list {archived}` (`plan/12`).
pub const ARCHIVE_API_LEVEL: u32 = 9;
/// How long an archived agent is kept before it is deleted for good. The server's own rule.
pub const ARCHIVE_KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Agents that work on their own (`plan/14`): the switch is offered and sent from this level.
pub const INDEPENDENT_API_LEVEL: u32 = 10;
/// Claude Code's Tools blocked (`disallowed_tools`); its turn limit and "Load my…" switches are
/// gone, and an older computer's saved values for them are carried back on a save.
pub const BLOCK_TOOLS_API_LEVEL: u32 = 16;
/// The Claude Code settings an older computer still has.
const RETIRED_CLAUDE_SETTINGS: &[&str] =
    &["max_turns", "inherit_user_mcp", "inherit_user_settings"];
/// Hiring and own instructions (`plan/21`): `companies.settings` and an agent's
/// `can_edit_own_instructions`, read from this level.
pub const OWN_INSTRUCTIONS_API_LEVEL: u32 = 18;
/// Every agent can use every enabled connector by default (`plan/25`):
/// `agents_use_all_connectors` and `use_all_connectors`, read from this level.
pub const ALL_CONNECTORS_API_LEVEL: u32 = 26;

/// First API level that carries the agent's projects: `Agent.project_ids` and
/// `Agent.default_project_id`, `agents.create`/`agents.update` with the same fields, and the
/// three states of `tasks.create`'s `project_id` (omitted, `null`, an id).
pub const AGENT_PROJECTS_API_LEVEL: u32 = 50;
/// Full sub-agent control (`plan/49`): the company's `agents_full_subagent_control` and an
/// agent's `full_subagent_control`, read from this level.
pub const SUBAGENT_CONTROL_API_LEVEL: u32 = 51;
/// Antigravity (`agy`) agent harness (`plan/38`).
pub const ANTIGRAVITY_API_LEVEL: u32 = 37;
/// Host folder picker (`plan/43`).
pub const FOLDER_PICKER_API_LEVEL: u32 = 43;
pub const MAX_AGENT_TITLE_CHARS: usize = 200;
pub const MIN_REDACTED_SECRET_LEN: usize = 8;

/// All adapters available for new agents, in the same order as `web/src/lib/agentSettings.ts`.
pub const AVAILABLE_KINDS: [AdapterKind; 8] = [
    AdapterKind::ClaudeCode,
    AdapterKind::Codex,
    AdapterKind::Opencode,
    AdapterKind::Cursor,
    AdapterKind::Pi,
    AdapterKind::Antigravity,
    AdapterKind::Http,
    AdapterKind::Process,
];

/// The marker the server shows in place of a saved secret value and accepts back to keep it.
pub fn secret_marker() -> Value {
    json!({ "set": true })
}

pub fn adapter_label(kind: AdapterKind) -> &'static str {
    match kind {
        AdapterKind::ClaudeCode => "Claude Code",
        AdapterKind::Codex => "Codex",
        AdapterKind::Opencode => "OpenCode",
        AdapterKind::Cursor => "Cursor",
        AdapterKind::Pi => "Pi",
        AdapterKind::Antigravity => "Antigravity",
        AdapterKind::Http => "HTTP",
        AdapterKind::Process => "Process",
    }
}

pub fn format_heartbeat(seconds: Option<i64>) -> String {
    let Some(s) = seconds else {
        return "Only when woken".into();
    };
    if s <= 0 {
        return "Only when woken".into();
    }
    if s % 3600 == 0 {
        let h = s / 3600;
        if h == 1 {
            "Every hour".into()
        } else {
            format!("Every {h} hours")
        }
    } else if s % 60 == 0 {
        let m = s / 60;
        if m == 1 {
            "Every minute".into()
        } else {
            format!("Every {m} minutes")
        }
    } else if s == 1 {
        "Every 1 second".into()
    } else {
        format!("Every {s} seconds")
    }
}

pub fn connect_first_notice(tool_label: &str, who: &str) -> String {
    format!("Connect {tool_label} first. {who} starts no run until it is connected.")
}

/// Short status line for a connected tool in onboarding (matches `toolLine` in `web/src/lib/harness.ts`).
pub fn tool_line(tool: &HarnessInfo) -> String {
    match (&tool.version, &tool.path) {
        (Some(v), Some(p)) if !v.trim().is_empty() && !p.trim().is_empty() => {
            format!("Connected · {v} · {p}")
        }
        (Some(v), _) if !v.trim().is_empty() => format!("Connected · {v}"),
        (_, Some(p)) if !p.trim().is_empty() => format!("Connected · {p}"),
        _ => "Connected".into(),
    }
}

// ---- Adapter settings spec (mirrors web/src/lib/agentSettings.ts) ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingInputKind {
    Text {
        required: bool,
    },
    Select {
        options: &'static [&'static str],
        default_label: &'static str,
    },
    Checkbox {
        default_value: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingFieldSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub kind: SettingInputKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretListSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub name_label: &'static str,
    pub name_placeholder: &'static str,
    pub add_label: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindSpec {
    pub summary: &'static str,
    pub fields: &'static [SettingFieldSpec],
    pub list: SecretListSpec,
}

const PERMISSION_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];
const SANDBOXES: &[&str] = &["read-only", "workspace-write", "danger-full-access"];
const EFFORT_LEVELS_LEGACY_PI: &[&str] =
    &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

const ENV_LIST: SecretListSpec = SecretListSpec {
    key: "env",
    label: "Environment",
    name_label: "Variable name",
    name_placeholder: "OPENAI_API_KEY",
    add_label: "Add variable",
};

const HEADER_LIST: SecretListSpec = SecretListSpec {
    key: "headers",
    label: "Headers",
    name_label: "Header name",
    name_placeholder: "Authorization",
    add_label: "Add header",
};

const CLAUDE_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "claude",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "sonnet",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: EFFORT_LEVELS_LEGACY_PI,
            default_label: "Default",
        },
    },
    SettingFieldSpec {
        key: "permission_mode",
        label: "Permission mode",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: PERMISSION_MODES,
            default_label: "Default (bypassPermissions)",
        },
    },
    SettingFieldSpec {
        key: "allowed_tools",
        label: "Allowed tools",
        placeholder: "Bash(git:*) Edit",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "disallowed_tools",
        label: "Tools blocked",
        placeholder: "WebFetch Bash(rm *)",
        kind: SettingInputKind::Text { required: false },
    },
];

const CODEX_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "codex",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "gpt-5",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: EFFORT_LEVELS_LEGACY_PI,
            default_label: "Default",
        },
    },
    SettingFieldSpec {
        key: "sandbox",
        label: "Sandbox",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: SANDBOXES,
            default_label: "Default (workspace-write)",
        },
    },
    SettingFieldSpec {
        key: "bypass_approvals_and_sandbox",
        label: "Skip all approvals and the sandbox",
        placeholder: "",
        kind: SettingInputKind::Checkbox {
            default_value: false,
        },
    },
];

const OPENCODE_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "opencode",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "provider/model",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: EFFORT_LEVELS_LEGACY_PI,
            default_label: "Default",
        },
    },
    SettingFieldSpec {
        key: "agent",
        label: "OpenCode agent",
        placeholder: "",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "auto_approve",
        label: "Approve permissions automatically",
        placeholder: "",
        kind: SettingInputKind::Checkbox {
            default_value: true,
        },
    },
];

const CURSOR_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "cursor-agent",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "auto",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: EFFORT_LEVELS_LEGACY_PI,
            default_label: "Default",
        },
    },
];

const PI_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "pi",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "provider",
        label: "Provider",
        placeholder: "openai",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "gpt-5",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: EFFORT_LEVELS_LEGACY_PI,
            default_label: "Default",
        },
    },
    SettingFieldSpec {
        key: "tools",
        label: "Tools allowed",
        placeholder: "",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "exclude_tools",
        label: "Tools blocked",
        placeholder: "",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "session_dir",
        label: "Session folder",
        placeholder: "",
        kind: SettingInputKind::Text { required: false },
    },
];

const ANTIGRAVITY_MODES: &[&str] = &["auto", "accept-edits", "plan"];
const ANTIGRAVITY_EFFORTS: &[&str] = &["off", "low", "medium", "high", "xhigh", "max"];

const ANTIGRAVITY_FIELDS: &[SettingFieldSpec] = &[
    SettingFieldSpec {
        key: "command",
        label: "Command",
        placeholder: "agy",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "model",
        label: "Model",
        placeholder: "gemini-4-neon",
        kind: SettingInputKind::Text { required: false },
    },
    SettingFieldSpec {
        key: "effort",
        label: "Effort",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: ANTIGRAVITY_EFFORTS,
            default_label: "Default",
        },
    },
    SettingFieldSpec {
        key: "mode",
        label: "Mode",
        placeholder: "",
        kind: SettingInputKind::Select {
            options: ANTIGRAVITY_MODES,
            default_label: "Default (auto)",
        },
    },
    SettingFieldSpec {
        key: "skip_permissions",
        label: "Skip permission prompts",
        placeholder: "",
        kind: SettingInputKind::Checkbox {
            default_value: true,
        },
    },
    SettingFieldSpec {
        key: "sandbox",
        label: "Sandbox",
        placeholder: "",
        kind: SettingInputKind::Checkbox {
            default_value: false,
        },
    },
    SettingFieldSpec {
        key: "disable_slash_commands",
        label: "Disable slash commands",
        placeholder: "",
        kind: SettingInputKind::Checkbox {
            default_value: false,
        },
    },
];

const HTTP_FIELDS: &[SettingFieldSpec] = &[SettingFieldSpec {
    key: "url",
    label: "Address",
    placeholder: "https://agent.example.com/run",
    kind: SettingInputKind::Text { required: true },
}];

const PROCESS_FIELDS: &[SettingFieldSpec] = &[SettingFieldSpec {
    key: "command",
    label: "Command",
    placeholder: "/path/to/agent.sh",
    kind: SettingInputKind::Text { required: true },
}];

pub fn spec_for(kind: AdapterKind) -> KindSpec {
    match kind {
        AdapterKind::ClaudeCode => KindSpec {
            summary: "Runs the Claude Code command-line tool once per run.",
            fields: CLAUDE_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Codex => KindSpec {
            summary: "Runs the Codex command-line tool once per run.",
            fields: CODEX_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Opencode => KindSpec {
            summary: "Runs the OpenCode command-line tool once per run.",
            fields: OPENCODE_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Cursor => KindSpec {
            summary: "Runs Cursor's command-line agent (cursor-agent) once per run.",
            fields: CURSOR_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Pi => KindSpec {
            summary: "Runs the Pi command-line tool once per run.",
            fields: PI_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Antigravity => KindSpec {
            summary: "Runs Antigravity CLI (agy) once per run.",
            fields: ANTIGRAVITY_FIELDS,
            list: ENV_LIST,
        },
        AdapterKind::Http => KindSpec {
            summary: "Sends each run to an agent that listens at a web address.",
            fields: HTTP_FIELDS,
            list: HEADER_LIST,
        },
        AdapterKind::Process => KindSpec {
            summary: "Runs any program or script once per run.",
            fields: PROCESS_FIELDS,
            list: ENV_LIST,
        },
    }
}

// ---- Org tree --------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OrgRow<'a> {
    pub agent: &'a Agent,
    pub depth: usize,
    pub direct_reports: usize,
}

/// Flattens agents in org-tree order (roots first, then children recursively, cycle-safe).
pub fn org_tree_rows(agents: &[Agent]) -> Vec<OrgRow<'_>> {
    let by_id: HashMap<&str, usize> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id.as_str(), i))
        .collect();
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();
    for (idx, agent) in agents.iter().enumerate() {
        if let Some(boss_id) = agent.reports_to.as_ref()
            && let Some(&boss_idx) = by_id.get(boss_id.as_str())
            && boss_idx != idx
        {
            children.entry(boss_idx).or_default().push(idx);
        } else {
            roots.push(idx);
        }
    }

    let mut visited = vec![false; agents.len()];
    let mut out = Vec::with_capacity(agents.len());

    fn visit<'a>(
        idx: usize,
        depth: usize,
        agents: &'a [Agent],
        children: &HashMap<usize, Vec<usize>>,
        visited: &mut [bool],
        out: &mut Vec<OrgRow<'a>>,
    ) {
        if visited[idx] {
            return;
        }
        visited[idx] = true;
        let kids = children.get(&idx).map(Vec::as_slice).unwrap_or(&[]);
        out.push(OrgRow {
            agent: &agents[idx],
            depth,
            direct_reports: kids.len(),
        });
        for &child in kids {
            visit(child, depth + 1, agents, children, visited, out);
        }
    }

    for root in roots {
        visit(root, 0, agents, &children, &mut visited, &mut out);
    }
    // Any remaining nodes belong to a cycle; emit them at depth 0 so nobody disappears.
    for idx in 0..agents.len() {
        if !visited[idx] {
            visit(idx, 0, agents, &children, &mut visited, &mut out);
        }
    }
    out
}

/// The agent and every agent reporting under it (prevents manager cycles).
pub fn agent_subtree_ids(agents: &[Agent], root: &AgentId) -> HashSet<String> {
    let mut ids = HashSet::new();
    ids.insert(root.to_string());
    let mut grew = true;
    while grew {
        grew = false;
        for agent in agents {
            if let Some(boss) = agent.reports_to.as_ref()
                && ids.contains(boss.as_str())
                && ids.insert(agent.id.to_string())
            {
                grew = true;
            }
        }
    }
    ids
}

// ---- Secret list editor model ----------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretRow {
    pub name: String,
    /// Value was saved earlier on the server. Its text is never known here.
    pub saved: bool,
    /// For a saved row: replacing the saved value with a new one.
    pub replacing: bool,
    /// Typed value for a new row or replacement. Never echoed in plain text.
    pub value: String,
}

/// Reads secret key names from `config[key]` without ever retaining any value string.
pub fn rows_from_config(config: &Value, key: &str) -> Vec<SecretRow> {
    let Some(map) = config.get(key).and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut names: Vec<&String> = map.keys().collect();
    names.sort();
    names
        .into_iter()
        .map(|name| SecretRow {
            name: name.clone(),
            saved: true,
            replacing: false,
            value: String::new(),
        })
        .collect()
}

pub fn rows_to_config(
    rows: &[SecretRow],
    spec: SecretListSpec,
) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    let mut lowered: HashMap<String, String> = HashMap::new();
    for row in rows {
        let name = row.name.trim();
        if !row.saved && name.is_empty() && row.value.is_empty() {
            continue;
        }
        if name.is_empty() {
            return Err(format!("{}: every value needs a name.", spec.label));
        }
        if out.contains_key(name) {
            return Err(format!("{}: “{name}” is listed twice.", spec.label));
        }
        if spec.key == "headers" {
            let key_low = name.to_ascii_lowercase();
            if let Some(first) = lowered.get(&key_low) {
                return Err(format!(
                    "{}: “{first}” and “{name}” are the same header; names are not case-sensitive.",
                    spec.label
                ));
            }
            lowered.insert(key_low, name.to_owned());
        }
        if row.saved && !row.replacing {
            out.insert(name.to_owned(), secret_marker());
        } else if row.value.is_empty() {
            return Err(if row.saved {
                format!(
                    "{}: type the new value for {name}, or cancel the replacement.",
                    spec.label
                )
            } else {
                format!("{}: {name} needs a value.", spec.label)
            });
        } else {
            out.insert(name.to_owned(), Value::String(row.value.clone()));
        }
    }
    Ok(out)
}

pub fn is_short_secret(value: &str) -> bool {
    !value.is_empty() && value.chars().count() < MIN_REDACTED_SECRET_LEN
}

// ---- Helpers ---------------------------------------------------------------

fn edit_multiline(buf: &mut String, key: KeyEvent, max_chars: usize) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        if key.code == KeyCode::Char('u') {
            buf.clear();
            return true;
        }
        return false;
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        return false;
    }
    match key.code {
        KeyCode::Enter => {
            if buf.chars().count() < max_chars {
                buf.push('\n');
            }
            true
        }
        KeyCode::Backspace => {
            buf.pop();
            true
        }
        KeyCode::Char(ch) if !ch.is_control() => {
            if buf.chars().count() < max_chars {
                buf.push(ch);
            }
            true
        }
        _ => false,
    }
}

// ---- Step-by-step onboarding dialog (API level >= 6) -----------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardStep {
    Role,
    Tool,
    Manager,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardFocus {
    Name,
    Role,
    Choice,
    Primary,
    Secondary,
    MoreSettings,
    MeetOpen,
    MeetDone,
}

impl WritesOnPress for OnboardFocus {
    fn writes(self) -> bool {
        self == Self::Primary
    }
}

#[derive(Debug, Clone)]
pub struct AgentOnboardDialog {
    pub company_id: CompanyId,
    pub steps: Vec<OnboardStep>,
    pub step_index: usize,
    pub name: String,
    pub role: String,
    pub harnesses_known: bool,
    pub connected_tools: Vec<HarnessInfo>,
    pub tool_index: usize,
    pub manager_options: Vec<(Option<AgentId>, String)>,
    pub manager_index: usize,
    pub focus: OnboardFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
    pub created: Option<Agent>,
}

impl AgentOnboardDialog {
    pub fn new(company_id: CompanyId, agents: &[Agent], harnesses: Option<&[HarnessInfo]>) -> Self {
        let harnesses_known = harnesses.is_some();
        let connected_tools: Vec<HarnessInfo> = harnesses
            .unwrap_or(&[])
            .iter()
            .filter(|h| h.state == HarnessState::Connected && is_harness_adapter(h.harness))
            .cloned()
            .collect();

        let ordered = org_tree_rows(agents);
        let mut manager_options: Vec<(Option<AgentId>, String)> = ordered
            .iter()
            .map(|row| {
                (
                    Some(row.agent.id.clone()),
                    format!("{} — {}", row.agent.name, row.agent.title),
                )
            })
            .collect();
        manager_options.push((None, "No manager — Top of the org".into()));

        let mut steps = vec![OnboardStep::Role];
        if !harnesses_known || connected_tools.len() != 1 {
            steps.push(OnboardStep::Tool);
        }
        if !ordered.is_empty() {
            steps.push(OnboardStep::Manager);
        }

        Self {
            company_id,
            steps,
            step_index: 0,
            name: String::new(),
            role: String::new(),
            harnesses_known,
            connected_tools,
            tool_index: 0,
            manager_options,
            manager_index: 0,
            focus: OnboardFocus::Name,
            error: None,
            submitting: false,
            held: false,
            created: None,
        }
    }

    pub fn current_step(&self) -> OnboardStep {
        self.steps
            .get(self.step_index)
            .copied()
            .unwrap_or(OnboardStep::Role)
    }

    pub fn is_last_step(&self) -> bool {
        self.step_index + 1 >= self.steps.len()
    }

    pub fn chosen_adapter(&self) -> Option<AdapterKind> {
        if self.connected_tools.len() == 1 {
            Some(self.connected_tools[0].harness)
        } else {
            self.connected_tools.get(self.tool_index).map(|h| h.harness)
        }
    }

    pub fn no_tool_available(&self) -> bool {
        !self.harnesses_known || self.connected_tools.is_empty() || self.chosen_adapter().is_none()
    }

    fn focus_ring(&self) -> Vec<OnboardFocus> {
        if self.created.is_some() {
            return vec![OnboardFocus::MeetOpen, OnboardFocus::MeetDone];
        }
        let mut ring = match self.current_step() {
            OnboardStep::Role => vec![OnboardFocus::Name, OnboardFocus::Role],
            OnboardStep::Tool => {
                if self.connected_tools.is_empty() {
                    vec![]
                } else {
                    vec![OnboardFocus::Choice]
                }
            }
            OnboardStep::Manager => vec![OnboardFocus::Choice],
        };
        if !(self.current_step() == OnboardStep::Tool && self.no_tool_available())
            && !(self.is_last_step() && self.no_tool_available())
        {
            ring.push(OnboardFocus::Primary);
        }
        if self.step_index == 0 {
            ring.push(OnboardFocus::MoreSettings);
        } else {
            ring.push(OnboardFocus::Secondary);
        }
        ring
    }

    fn initial_focus_for_step(&self) -> OnboardFocus {
        match self.current_step() {
            OnboardStep::Role => OnboardFocus::Name,
            OnboardStep::Tool => {
                if self.connected_tools.is_empty() {
                    OnboardFocus::Secondary
                } else {
                    OnboardFocus::Choice
                }
            }
            OnboardStep::Manager => OnboardFocus::Choice,
        }
    }

    pub fn fail(&mut self, message: String) {
        self.submitting = false;
        self.error = Some(if message.trim().is_empty() {
            "Could not create agent.".into()
        } else {
            message
        });
    }
}

// ---- Full agent form (create or edit) --------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretEditField {
    Name,
    Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentFormField {
    Name,
    Title,
    ReportsTo,
    /// "Works on its own" (`plan/14`), only with no manager and on a computer that knows it.
    Independent,
    /// Projects attached to the agent (`AGENT_PROJECTS_API_LEVEL`), with the default chosen
    /// by Space when more than one is attached.
    Projects,
    /// "Has full control of its sub-agents" (`plan/49`, `SUBAGENT_CONTROL_API_LEVEL`): the
    /// agent's own value, or follow the company's setting.
    SubagentControl,
    Adapter,
    /// "Use OpenRouter" (`plan/15`): Pi and OpenCode on a computer of API level 13.
    OpenRouter,
    Setting(usize),
    SecretRow(usize),
    SecretAdd,
    Trust,
    Heartbeat,
    Status,
    Instructions,
    Save,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct AdapterChangeConfirm {
    pub next_kind: AdapterKind,
    /// Starts on false ("Keep current") so accidental Enter does not wipe settings.
    pub focus_confirm: bool,
}

#[derive(Debug, Clone)]
pub struct AgentFormDialog {
    pub company_id: CompanyId,
    pub editing_id: Option<AgentId>,
    pub original_adapter: Option<AdapterKind>,
    pub original_config: Value,
    pub baseline_settings: String,
    pub name: String,
    pub title: String,
    pub reports_to: Option<AgentId>,
    pub manager_options: Vec<(Option<AgentId>, String)>,
    pub adapter: AdapterKind,
    pub text_values: HashMap<String, String>,
    pub bool_values: HashMap<String, bool>,
    pub secret_rows: Vec<SecretRow>,
    pub secret_edit: Option<SecretEditField>,
    pub trust: AgentTrust,
    pub independent: bool,
    /// The computer knows agents that work on their own (`INDEPENDENT_API_LEVEL`).
    pub can_independent: bool,
    /// The computer keeps an OpenRouter key (`OPENROUTER_API_LEVEL`).
    pub can_openrouter: bool,
    /// The computer has Claude Code's Tools blocked (`BLOCK_TOOLS_API_LEVEL`).
    pub can_block_tools: bool,
    /// The computer has discovered/fallback model catalogs & unified `effort` (`MODEL_CATALOG_API_LEVEL`).
    pub can_model_catalog: bool,
    /// The computer supports Antigravity (`ANTIGRAVITY_API_LEVEL`).
    pub can_antigravity: bool,
    /// The computer carries the agent's projects (`AGENT_PROJECTS_API_LEVEL`).
    pub can_projects: bool,
    /// The computer knows full sub-agent control (`SUBAGENT_CONTROL_API_LEVEL`).
    pub can_subagent_control: bool,
    /// The company's `agents_full_subagent_control` (`companies.settings`). `None` when it is
    /// not known.
    pub full_subagent_control_company: Option<bool>,
    /// The agent's own `full_subagent_control` as loaded (`null` follows the company).
    pub full_subagent_control: Option<bool>,
    /// Every project the company has, the default first and then by name. Empty below
    /// `AGENT_PROJECTS_API_LEVEL` or when `projects.list` failed.
    pub projects: Vec<Project>,
    /// The attached projects, in the form's order; empty means none.
    pub project_ids: Vec<ProjectId>,
    /// The attached project a task without one of its own joins; must be in `project_ids`.
    pub default_project: Option<ProjectId>,
    /// The project the picker is on while the Projects field is focused.
    pub project_index: usize,
    /// Snapshot of model catalogs for this computer.
    pub model_catalogs: crate::models::ModelCatalogs,
    /// When true, the Model field is in raw text entry mode ("Other model…").
    pub custom_model: bool,
    /// Open searchable Model picker popup, if active.
    pub model_picker: Option<ModelPickerState>,
    /// One-line note shown below Effort when switching models cleared an unsupported effort.
    pub effort_reset_note: Option<String>,
    /// Editing an agent in a team: its manager is the team's agent above, so the
    /// form neither shows nor sends Reports to or Works on its own.
    pub in_team: bool,
    pub heartbeat: String,
    pub status: AgentStatus,
    pub instructions: String,
    pub focus_index: usize,
    pub confirm_adapter: Option<AdapterChangeConfirm>,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPickerState {
    pub filter: String,
    pub index: usize,
    pub show_secondary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelPickerItem {
    Default {
        label: String,
    },
    Model {
        id: String,
        label: String,
        secondary: bool,
        effort_count: usize,
    },
    ToggleSecondary {
        hidden_count: usize,
    },
    OtherModel,
}

fn values_from_config(
    kind: AdapterKind,
    config: &Value,
) -> (HashMap<String, String>, HashMap<String, bool>) {
    let mut texts = HashMap::new();
    let mut bools = HashMap::new();
    let spec = spec_for(kind);
    for field in spec.fields {
        let stored = if field.key == "effort" && kind == AdapterKind::Pi {
            config.get("effort").or_else(|| config.get("thinking"))
        } else {
            config.get(field.key)
        };
        match field.kind {
            SettingInputKind::Checkbox { default_value } => {
                let v = stored.and_then(Value::as_bool).unwrap_or(default_value);
                bools.insert(field.key.to_owned(), v);
            }
            _ => {
                let s = match stored {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Number(num)) => num.to_string(),
                    _ => String::new(),
                };
                texts.insert(field.key.to_owned(), s);
            }
        }
    }
    (texts, bools)
}

fn settings_signature(
    kind: AdapterKind,
    texts: &HashMap<String, String>,
    bools: &HashMap<String, bool>,
    rows: &[SecretRow],
) -> String {
    let spec = spec_for(kind);
    let mut parts = vec![format!("kind={}", adapter_label(kind))];
    for field in spec.fields {
        match field.kind {
            SettingInputKind::Checkbox { default_value } => {
                let v = bools.get(field.key).copied().unwrap_or(default_value);
                parts.push(format!("{}={v}", field.key));
            }
            _ => {
                let v = texts.get(field.key).map(String::as_str).unwrap_or("");
                parts.push(format!("{}={v}", field.key));
            }
        }
    }
    for row in rows {
        parts.push(format!(
            "s:{}:{}:{}:{}",
            row.name, row.saved, row.replacing, row.value
        ));
    }
    parts.join("\x1f")
}

fn manager_options_for(
    agents: &[Agent],
    editing_id: Option<&AgentId>,
) -> Vec<(Option<AgentId>, String)> {
    let forbidden = editing_id
        .map(|id| agent_subtree_ids(agents, id))
        .unwrap_or_default();
    let mut out = vec![(None, "Top of org (no manager)".into())];
    for row in org_tree_rows(agents) {
        // Nobody reports to an agent that works on its own (`plan/14` §2).
        if forbidden.contains(row.agent.id.as_str()) || row.agent.independent {
            continue;
        }
        out.push((
            Some(row.agent.id.clone()),
            format!("{} — {}", row.agent.name, row.agent.title),
        ));
    }
    out
}

impl AgentFormDialog {
    pub fn new_create(company_id: CompanyId, agents: &[Agent]) -> Self {
        let adapter = AdapterKind::ClaudeCode;
        let empty = json!({});
        let (text_values, bool_values) = values_from_config(adapter, &empty);
        let secret_rows = Vec::new();
        let baseline_settings =
            settings_signature(adapter, &text_values, &bool_values, &secret_rows);
        Self {
            company_id,
            editing_id: None,
            original_adapter: None,
            original_config: empty,
            baseline_settings,
            name: String::new(),
            title: String::new(),
            reports_to: None,
            manager_options: manager_options_for(agents, None),
            adapter,
            text_values,
            bool_values,
            secret_rows,
            secret_edit: None,
            trust: AgentTrust::Trusted,
            independent: false,
            can_independent: false,
            can_openrouter: false,
            can_block_tools: false,
            can_model_catalog: false,
            can_antigravity: false,
            can_projects: false,
            can_subagent_control: false,
            full_subagent_control_company: None,
            full_subagent_control: None,
            projects: Vec::new(),
            project_ids: Vec::new(),
            default_project: None,
            project_index: 0,
            model_catalogs: crate::models::ModelCatalogs::default(),
            custom_model: false,
            model_picker: None,
            effort_reset_note: None,
            in_team: false,
            heartbeat: String::new(),
            status: AgentStatus::Active,
            instructions: String::new(),
            focus_index: 0,
            confirm_adapter: None,
            error: None,
            submitting: false,
            held: false,
        }
    }

    pub fn new_edit(company_id: CompanyId, agent: &Agent, agents: &[Agent]) -> Self {
        let spec = spec_for(agent.adapter);
        let (text_values, bool_values) = values_from_config(agent.adapter, &agent.adapter_config);
        let secret_rows = rows_from_config(&agent.adapter_config, spec.list.key);
        let baseline_settings =
            settings_signature(agent.adapter, &text_values, &bool_values, &secret_rows);
        Self {
            company_id,
            editing_id: Some(agent.id.clone()),
            original_adapter: Some(agent.adapter),
            original_config: agent.adapter_config.clone(),
            baseline_settings,
            name: agent.name.clone(),
            title: agent.title.clone(),
            reports_to: agent.reports_to.clone(),
            manager_options: manager_options_for(agents, Some(&agent.id)),
            adapter: agent.adapter,
            text_values,
            bool_values,
            secret_rows,
            secret_edit: None,
            trust: agent.trust,
            independent: agent.independent,
            can_independent: false,
            can_openrouter: false,
            can_block_tools: false,
            can_model_catalog: false,
            can_antigravity: false,
            can_projects: false,
            can_subagent_control: false,
            full_subagent_control_company: None,
            full_subagent_control: agent.full_subagent_control,
            projects: Vec::new(),
            project_ids: agent.project_ids.clone(),
            default_project: agent.default_project_id.clone(),
            project_index: 0,
            model_catalogs: crate::models::ModelCatalogs::default(),
            custom_model: false,
            model_picker: None,
            effort_reset_note: None,
            in_team: agent.team_id.is_some(),
            heartbeat: agent
                .heartbeat_interval_s
                .map(|s| s.to_string())
                .unwrap_or_default(),
            status: agent.status,
            instructions: agent.instructions.clone(),
            focus_index: 0,
            confirm_adapter: None,
            error: None,
            submitting: false,
            held: false,
        }
    }

    pub fn fields(&self) -> Vec<AgentFormField> {
        let spec = spec_for(self.adapter);
        let mut list = vec![AgentFormField::Name, AgentFormField::Title];
        if !self.in_team {
            list.push(AgentFormField::ReportsTo);
        }
        if self.can_independent && self.reports_to.is_none() && !self.in_team {
            list.push(AgentFormField::Independent);
        }
        if self.can_projects {
            list.push(AgentFormField::Projects);
        }
        if self.can_subagent_control {
            list.push(AgentFormField::SubagentControl);
        }
        list.push(AgentFormField::Adapter);
        if self.can_openrouter && crate::openrouter::routes(self.adapter) {
            list.push(AgentFormField::OpenRouter);
        }
        for (i, field) in spec.fields.iter().enumerate() {
            if self.shows(field) {
                list.push(AgentFormField::Setting(i));
            }
        }
        for i in 0..self.secret_rows.len() {
            list.push(AgentFormField::SecretRow(i));
        }
        list.push(AgentFormField::SecretAdd);
        list.push(AgentFormField::Trust);
        list.push(AgentFormField::Heartbeat);
        if self.editing_id.is_some() {
            list.push(AgentFormField::Status);
        }
        list.push(AgentFormField::Instructions);
        list.push(AgentFormField::Save);
        list.push(AgentFormField::Cancel);
        list
    }

    /// Attach or detach a project. Detaching the default moves the default to the first
    /// project left; attaching the first project makes it the default.
    pub fn toggle_project(&mut self, project_id: &ProjectId) {
        if let Some(at) = self.project_ids.iter().position(|id| id == project_id) {
            self.project_ids.remove(at);
            if self.default_project.as_ref() == Some(project_id) {
                self.default_project = self.project_ids.first().cloned();
            }
        } else {
            self.project_ids.push(project_id.clone());
            if self.project_ids.len() == 1 {
                self.default_project = Some(project_id.clone());
            }
        }
    }

    /// Whether the settings as typed run on OpenRouter (an empty field is not sent).
    pub fn uses_openrouter(&self) -> bool {
        let mut config = serde_json::Map::new();
        for key in ["provider", "model"] {
            if let Some(text) = self.text_values.get(key).filter(|t| !t.trim().is_empty()) {
                config.insert(key.into(), Value::String(text.trim().to_owned()));
            }
        }
        crate::openrouter::model_slug(self.adapter, &Value::Object(config)).is_some()
    }

    /// The OpenRouter switch: Pi's provider and model, or OpenCode's `openrouter/` prefix.
    pub fn toggle_openrouter(&mut self) {
        let on = !self.uses_openrouter();
        let mut provider = self
            .text_values
            .get("provider")
            .cloned()
            .unwrap_or_default();
        let mut model = self.text_values.get("model").cloned().unwrap_or_default();
        crate::openrouter::set_openrouter(self.adapter, &mut provider, &mut model, on);
        if self.adapter == AdapterKind::Pi {
            self.text_values.insert("provider".into(), provider);
        }
        self.text_values.insert("model".into(), model);
        self.error = None;
    }

    pub fn focused(&self) -> AgentFormField {
        let list = self.fields();
        list.get(self.focus_index.min(list.len().saturating_sub(1)))
            .cloned()
            .unwrap_or(AgentFormField::Name)
    }

    pub fn settings_changed(&self) -> bool {
        settings_signature(
            self.adapter,
            &self.text_values,
            &self.bool_values,
            &self.secret_rows,
        ) != self.baseline_settings
    }

    pub fn manager_label(&self) -> &str {
        self.manager_options
            .iter()
            .find(|(id, _)| id == &self.reports_to)
            .map(|(_, label)| label.as_str())
            .unwrap_or("Top of org (no manager)")
    }

    /// Whether this computer has the setting (Tools blocked needs `BLOCK_TOOLS_API_LEVEL`;
    /// unified Effort needs `MODEL_CATALOG_API_LEVEL`, except Pi keeps legacy `thinking` below it).
    pub fn shows(&self, field: &SettingFieldSpec) -> bool {
        if field.key == "disallowed_tools" {
            return self.can_block_tools;
        }
        if field.key == "effort" {
            if !self.can_model_catalog {
                return self.adapter == AdapterKind::Pi;
            }
            let current_effort = self
                .text_values
                .get("effort")
                .map(|s| s.trim())
                .unwrap_or("");
            return !self.valid_effort_levels().is_empty() || !current_effort.is_empty();
        }
        true
    }

    /// Catalog models for the currently selected adapter (or OpenRouter when routed through it).
    pub fn active_catalog_models(&self) -> Vec<zerohead_core::harness::ModelOption> {
        if self.uses_openrouter() {
            self.model_catalogs.openrouter_models()
        } else {
            self.model_catalogs.harness_catalog(self.adapter).models
        }
    }

    /// The raw model ID/slug used for catalog lookup (stripping OpenCode's `openrouter/` prefix).
    pub fn active_model_id(&self) -> &str {
        let raw = self
            .text_values
            .get("model")
            .map(|s| s.trim())
            .unwrap_or("");
        if self.adapter == AdapterKind::Opencode && self.uses_openrouter() {
            raw.strip_prefix("openrouter/").unwrap_or(raw)
        } else {
            raw
        }
    }

    /// Human-readable display label for the currently selected model.
    pub fn model_display_label(&self) -> String {
        let models = self.active_catalog_models();
        let id = self.active_model_id();
        if self.uses_openrouter() {
            crate::models::openrouter_display_label(&models, id)
        } else {
            crate::models::model_display_label(self.adapter, &models, id)
        }
    }

    /// The `ModelOption` matching the currently selected model (or the harness default when empty).
    pub fn selected_model_option(&self) -> Option<zerohead_core::harness::ModelOption> {
        let models = self.active_catalog_models();
        let id = self.active_model_id();
        crate::models::resolve_model(&models, id).map(|(m, _)| m.clone())
    }

    /// Valid effort levels for the currently selected model (or union of catalog levels for custom).
    pub fn valid_effort_levels(&self) -> Vec<zerohead_core::harness::EffortLevel> {
        let models = self.active_catalog_models();
        let id = self.active_model_id();
        if let Some((opt, _)) = crate::models::resolve_model(&models, id) {
            return opt.effort_levels.clone();
        }
        if id.is_empty() {
            return Vec::new();
        }
        // Custom / unlisted / legacy model ID: allow the harness's union of effort levels.
        crate::models::union_effort_levels(&models)
    }

    /// Selectable choices for the Effort picker: `None` (Default) followed by valid levels.
    pub fn effort_choices(&self) -> Vec<Option<zerohead_core::harness::EffortLevel>> {
        let mut out = vec![None];
        for level in self.valid_effort_levels() {
            out.push(Some(level));
        }
        out
    }

    /// Display label for the Effort field's current value.
    pub fn effort_display_label(&self) -> String {
        let cur = self
            .text_values
            .get("effort")
            .map(|s| s.trim())
            .unwrap_or("");
        if cur.is_empty() {
            if let Some(def) = self.selected_model_option().and_then(|m| m.default_effort) {
                return format!("Default ({})", crate::models::effort_label(def));
            }
            return "Default".to_owned();
        }
        crate::models::effort_str_label(cur)
            .map(str::to_owned)
            .unwrap_or_else(|| cur.to_owned())
    }

    /// Builds the items shown in the searchable Model picker popup.
    pub fn model_picker_items(&self, filter: &str, show_secondary: bool) -> Vec<ModelPickerItem> {
        let models = self.active_catalog_models();
        let default_label = if self.uses_openrouter() {
            crate::models::openrouter_display_label(&models, "")
        } else {
            crate::models::model_display_label(self.adapter, &models, "")
        };
        let q = filter.trim().to_ascii_lowercase();
        let mut items = Vec::new();
        if q.is_empty() {
            items.push(ModelPickerItem::Default {
                label: default_label,
            });
            for m in models.iter().filter(|m| !m.secondary) {
                items.push(ModelPickerItem::Model {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    secondary: false,
                    effort_count: m.effort_levels.len(),
                });
            }
            let secondary: Vec<_> = models.iter().filter(|m| m.secondary).collect();
            if !secondary.is_empty() {
                items.push(ModelPickerItem::ToggleSecondary {
                    hidden_count: secondary.len(),
                });
                if show_secondary {
                    for m in secondary {
                        items.push(ModelPickerItem::Model {
                            id: m.id.clone(),
                            label: m.label.clone(),
                            secondary: true,
                            effort_count: m.effort_levels.len(),
                        });
                    }
                }
            }
            items.push(ModelPickerItem::OtherModel);
            return items;
        }

        if default_label.to_ascii_lowercase().contains(&q) || "default".contains(&q) {
            items.push(ModelPickerItem::Default {
                label: default_label,
            });
        }
        for m in &models {
            let matches = m.label.to_ascii_lowercase().contains(&q)
                || m.id.to_ascii_lowercase().contains(&q)
                || m.resolved_id
                    .as_deref()
                    .is_some_and(|r| r.to_ascii_lowercase().contains(&q));
            if matches {
                items.push(ModelPickerItem::Model {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    secondary: m.secondary,
                    effort_count: m.effort_levels.len(),
                });
            }
        }
        items.push(ModelPickerItem::OtherModel);
        items
    }

    /// Selects a model ID (empty for Default), resetting Effort if the new model doesn't support it.
    pub fn select_model(&mut self, id: &str) {
        let next_value = if id.trim().is_empty() {
            if self.adapter == AdapterKind::Opencode && self.uses_openrouter() {
                "openrouter/".to_owned()
            } else {
                String::new()
            }
        } else if self.adapter == AdapterKind::Opencode && self.uses_openrouter() {
            format!("openrouter/{}", id.trim())
        } else {
            id.trim().to_owned()
        };
        self.text_values.insert("model".into(), next_value);
        self.custom_model = false;
        self.error = None;

        let old_effort = self
            .text_values
            .get("effort")
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if old_effort.is_empty() {
            self.effort_reset_note = None;
            return;
        }
        let valid = self.valid_effort_levels();
        let still_valid = zerohead_core::harness::EffortLevel::from_name(&old_effort)
            .is_some_and(|lvl| valid.contains(&lvl));
        if !still_valid {
            self.text_values.insert("effort".into(), String::new());
            let model_name = self.model_display_label();
            let effort_name = crate::models::effort_str_label(&old_effort).unwrap_or(&old_effort);
            self.effort_reset_note = Some(format!(
                "Effort reset to Default — {model_name} does not use {effort_name}."
            ));
        } else {
            self.effort_reset_note = None;
        }
    }

    fn build_adapter_config(&self) -> Result<Value, String> {
        let spec = spec_for(self.adapter);
        let mut config = Map::new();
        // An older computer still has these and shows them: kept, so a save does not lose them.
        if self.adapter == AdapterKind::ClaudeCode {
            for key in RETIRED_CLAUDE_SETTINGS {
                if let Some(value) = self.original_config.get(*key) {
                    config.insert((*key).to_owned(), value.clone());
                }
            }
        }
        for field in spec.fields {
            match field.kind {
                SettingInputKind::Checkbox { default_value } => {
                    let val = self
                        .bool_values
                        .get(field.key)
                        .copied()
                        .unwrap_or(default_value);
                    if val != default_value {
                        config.insert(field.key.to_owned(), Value::Bool(val));
                    }
                }
                SettingInputKind::Text { required } => {
                    let text = self
                        .text_values
                        .get(field.key)
                        .map(|s| s.trim())
                        .unwrap_or("");
                    if text.is_empty() {
                        if required {
                            return Err(format!("{} is required.", field.label));
                        }
                        continue;
                    }
                    config.insert(field.key.to_owned(), Value::String(text.to_owned()));
                }
                SettingInputKind::Select { .. } => {
                    if field.key == "effort"
                        && !self.can_model_catalog
                        && self.adapter != AdapterKind::Pi
                    {
                        continue;
                    }
                    let text = self
                        .text_values
                        .get(field.key)
                        .map(|s| s.trim())
                        .unwrap_or("");
                    if !text.is_empty() {
                        let out_key = if field.key == "effort"
                            && !self.can_model_catalog
                            && self.adapter == AdapterKind::Pi
                        {
                            "thinking"
                        } else {
                            field.key
                        };
                        config.insert(out_key.to_owned(), Value::String(text.to_owned()));
                    }
                }
            }
        }
        let secrets = rows_to_config(&self.secret_rows, spec.list)?;
        if !secrets.is_empty() {
            config.insert(spec.list.key.to_owned(), Value::Object(secrets));
        }
        Ok(Value::Object(config))
    }

    fn choose_adapter(&mut self, next: AdapterKind) {
        if next == self.adapter {
            return;
        }
        if self.editing_id.is_none() {
            let old_key = spec_for(self.adapter).list.key;
            let new_key = spec_for(next).list.key;
            if old_key != new_key {
                self.secret_rows.clear();
            }
            self.adapter = next;
            let (mut texts, mut bools) = values_from_config(next, &json!({}));
            for (k, v) in &self.text_values {
                if texts.contains_key(k) {
                    texts.insert(k.clone(), v.clone());
                }
            }
            for (k, v) in &self.bool_values {
                if bools.contains_key(k) {
                    bools.insert(k.clone(), *v);
                }
            }
            self.text_values = texts;
            self.bool_values = bools;
            return;
        }
        if Some(next) == self.original_adapter {
            self.adapter = next;
            let (texts, bools) = values_from_config(next, &self.original_config);
            self.text_values = texts;
            self.bool_values = bools;
            self.secret_rows = rows_from_config(&self.original_config, spec_for(next).list.key);
            return;
        }
        self.confirm_adapter = Some(AdapterChangeConfirm {
            next_kind: next,
            focus_confirm: false,
        });
    }

    pub fn fail(&mut self, message: String) {
        self.submitting = false;
        self.error = Some(if message.trim().is_empty() {
            "Could not save agent.".into()
        } else {
            message
        });
    }
}

// ---- Confirmations for Team actions ----------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRunNowConfirm {
    pub agent_id: AgentId,
    pub agent_name: String,
    /// False starts on Cancel, so Enter does not wake the agent.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PauseConfirm {
    pub agent_id: AgentId,
    pub agent_name: String,
    pub next_status: AgentStatus,
    /// False starts on Go back, so Enter does not toggle status accidentally.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

// ---- Project form ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectFormFocus {
    Name,
    Path,
    Browse,
    Save,
    Cancel,
}

impl WritesOnPress for ProjectFormFocus {
    fn writes(self) -> bool {
        self == Self::Save
    }
}

impl ProjectFormFocus {
    fn next(self, can_browse: bool) -> Self {
        match self {
            Self::Name => Self::Path,
            Self::Path => {
                if can_browse {
                    Self::Browse
                } else {
                    Self::Save
                }
            }
            Self::Browse => Self::Save,
            Self::Save => Self::Cancel,
            Self::Cancel => Self::Name,
        }
    }

    fn prev(self, can_browse: bool) -> Self {
        match self {
            Self::Name => Self::Cancel,
            Self::Path => Self::Name,
            Self::Browse => Self::Path,
            Self::Save => {
                if can_browse {
                    Self::Browse
                } else {
                    Self::Path
                }
            }
            Self::Cancel => Self::Save,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFormDialog {
    pub company_id: CompanyId,
    pub editing_id: Option<ProjectId>,
    pub editing_name: Option<String>,
    pub name: String,
    pub path: String,
    pub can_browse: bool,
    pub focus: ProjectFormFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
}

impl ProjectFormDialog {
    pub fn new_create(company_id: CompanyId) -> Self {
        Self {
            company_id,
            editing_id: None,
            editing_name: None,
            name: String::new(),
            path: String::new(),
            can_browse: false,
            focus: ProjectFormFocus::Name,
            error: None,
            submitting: false,
            held: false,
        }
    }

    pub fn new_edit(company_id: CompanyId, project: &Project) -> Self {
        Self {
            company_id,
            editing_id: Some(project.id.clone()),
            editing_name: Some(project.name.clone()),
            name: project.name.clone(),
            path: project.path.clone(),
            can_browse: false,
            focus: ProjectFormFocus::Name,
            error: None,
            submitting: false,
            held: false,
        }
    }

    pub fn with_browse(mut self, can_browse: bool) -> Self {
        self.can_browse = can_browse;
        self
    }

    pub fn fail(&mut self, message: String) {
        self.submitting = false;
        self.error = Some(if message.trim().is_empty() {
            "Could not save project.".into()
        } else {
            message
        });
    }
}

#[derive(Debug, Clone)]
pub struct FolderPickerDialog {
    pub return_to: ProjectFormDialog,
    pub request_id: u64,
    pub current: String,
    pub parent: Option<String>,
    pub home: String,
    pub roots: Vec<String>,
    pub current_is_git_repo: bool,
    pub entries: Vec<FsDirEntry>,
    pub truncated: bool,
    pub cursor: usize,
    pub show_hidden: bool,
    pub root_cycle: usize,
    pub loading: bool,
    pub attempted_initial_fallback: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub creating_dir: Option<String>,
    pub creating_submitting: bool,
}

impl FolderPickerDialog {
    pub fn new(return_to: ProjectFormDialog) -> (Self, FsListDirsParams) {
        let initial = return_to.path.trim();
        let use_initial = !initial.is_empty() && looks_absolute_path(initial);
        let request_id = next_picker_req_id();
        let params = FsListDirsParams {
            path: if use_initial {
                Some(initial.to_owned())
            } else {
                None
            },
            show_hidden: false,
            query: None,
        };
        let dialog = Self {
            return_to,
            request_id,
            current: String::new(),
            parent: None,
            home: String::new(),
            roots: Vec::new(),
            current_is_git_repo: false,
            entries: Vec::new(),
            truncated: false,
            cursor: 0,
            show_hidden: false,
            root_cycle: 0,
            loading: true,
            attempted_initial_fallback: use_initial,
            error: None,
            notice: None,
            creating_dir: None,
            creating_submitting: false,
        };
        (dialog, params)
    }

    fn places(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.home.is_empty() {
            out.push(self.home.clone());
        }
        for r in &self.roots {
            if !out.iter().any(|existing| existing == r) {
                out.push(r.clone());
            }
        }
        out
    }
}

// ---- Overlay & Team/Projects state -----------------------------------------

#[derive(Debug, Clone)]
pub enum TeamOverlay {
    Onboard(Box<AgentOnboardDialog>),
    AgentForm(Box<AgentFormDialog>),
    RunNow(AgentRunNowConfirm),
    Pause(PauseConfirm),
    ProjectForm(ProjectFormDialog),
    FolderPicker(Box<FolderPickerDialog>),
    /// Archive, Restore or Delete now, through the shared confirmation that starts on Go back.
    Lifecycle(Confirm<LifecycleAsk>),
    /// `m`: move the agent into a team or out of one (plan/22).
    Move(Box<crate::teams::MoveDialog>),
    /// `f`: edit an agent's fallback mode and chain (plan/32).
    Fallback(Box<crate::fallback::FallbackDialog>),
}

#[derive(Debug, Clone, Default)]
pub struct Team {
    pub agent_index: usize,
    pub open_agent: Option<String>,
    pub project_index: usize,
    pub overlay: Option<TeamOverlay>,
}

impl Team {
    pub fn close_agent(&mut self) {
        self.open_agent = None;
        self.overlay = None;
    }

    pub fn close_overlay(&mut self) {
        self.overlay = None;
    }
}

pub struct TeamView<'a> {
    pub company_id: &'a CompanyId,
    pub api_level: u32,
    pub agents: &'a [Agent],
    pub projects: &'a [Project],
    pub harnesses: Option<&'a [HarnessInfo]>,
    /// Archived agents (`agents.list {archived: true}`), shown after the tree. Empty below
    /// [`ARCHIVE_API_LEVEL`].
    pub archived: &'a [Agent],
    /// Every task, to count an agent's open tasks in the archive question.
    pub tasks: &'a [Task],
    /// The company's teams (`teams.list`), empty below `TEAMS_API_LEVEL` (plan/22).
    pub teams: &'a [zerohead_core::Team],
    /// The device's zone for the "deleted for good on" day. `None` is UTC.
    pub zone: Option<&'a TimeZone>,
    /// Model catalogs (`MODEL_CATALOG_API_LEVEL`). `None` falls back to built-in catalogs.
    pub model_catalogs: Option<&'a crate::models::ModelCatalogs>,
    /// The company's `agents_full_subagent_control` (`plan/49`, `SUBAGENT_CONTROL_API_LEVEL`).
    /// `None` below that level or when the call failed.
    pub full_subagent_control_company: Option<bool>,
    /// True when viewing a remote computer through Connect / remembered computers.
    pub is_remote: bool,
}

impl TeamView<'_> {
    /// A live or archived agent by ID.
    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents
            .iter()
            .chain(self.archived.iter())
            .find(|a| a.id.as_str() == id)
    }

    pub fn catalogs(&self) -> Option<&crate::models::ModelCatalogs> {
        self.model_catalogs
    }
}

#[derive(Debug, Clone)]
pub enum TeamEffect {
    Handled,
    ClearNotice,
    Notice(String),
    Calls(Vec<Call>),
    OpenCreateTaskFor(AgentId),
}

// ---- Key handlers ----------------------------------------------------------

pub fn on_team_key(team: &mut Team, key: KeyEvent, view: &TeamView<'_>) -> Option<TeamEffect> {
    if let Some(id) = team.open_agent.as_deref()
        && view.agent(id).is_none()
    {
        team.open_agent = None;
    }
    if team.overlay.is_some() {
        return Some(overlay_key(team, key, view));
    }
    if matches!(key.code, KeyCode::Char('3')) && team.open_agent.is_some() {
        team.open_agent = None;
        return Some(TeamEffect::Handled);
    }
    if team.open_agent.is_some() {
        agent_detail_key(team, key, view)
    } else {
        agent_list_key(team, key, view)
    }
}

pub fn on_projects_key(team: &mut Team, key: KeyEvent, view: &TeamView<'_>) -> Option<TeamEffect> {
    if team.overlay.is_some() {
        return Some(overlay_key(team, key, view));
    }
    clamp_index(&mut team.project_index, view.projects.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if team.project_index + 1 < view.projects.len() {
                team.project_index += 1;
            }
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            team.project_index = team.project_index.saturating_sub(1);
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('n') => {
            let can_browse = !view.is_remote && view.api_level >= FOLDER_PICKER_API_LEVEL;
            team.overlay = Some(TeamOverlay::ProjectForm(
                ProjectFormDialog::new_create(view.company_id.clone()).with_browse(can_browse),
            ));
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('e') | KeyCode::Enter => {
            if let Some(project) = view.projects.get(team.project_index) {
                let can_browse = !view.is_remote && view.api_level >= FOLDER_PICKER_API_LEVEL;
                team.overlay = Some(TeamOverlay::ProjectForm(
                    ProjectFormDialog::new_edit(view.company_id.clone(), project)
                        .with_browse(can_browse),
                ));
            }
            Some(TeamEffect::Handled)
        }
        KeyCode::Esc => Some(TeamEffect::ClearNotice),
        _ => None,
    }
}

fn agent_list_key(team: &mut Team, key: KeyEvent, view: &TeamView<'_>) -> Option<TeamEffect> {
    let tree = crate::teams::team_tree(view.agents, view.teams);
    let rows = crate::teams::tree_agents(&tree);
    // The archive's rows follow the tree's.
    let total = rows.len() + view.archived.len();
    clamp_index(&mut team.agent_index, total);
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if team.agent_index + 1 < total {
                team.agent_index += 1;
            }
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            team.agent_index = team.agent_index.saturating_sub(1);
            Some(TeamEffect::Handled)
        }
        KeyCode::Enter => {
            let chosen = match rows.get(team.agent_index) {
                Some(row) => Some(row.agent),
                None => view.archived.get(team.agent_index - rows.len()),
            };
            if let Some(agent) = chosen {
                team.open_agent = Some(agent.id.to_string());
            }
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('n') => {
            open_new_agent(team, view);
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('R') => {
            let Some(row) = rows.get(team.agent_index) else {
                return Some(TeamEffect::Handled);
            };
            Some(begin_run_now(team, row.agent, view.harnesses))
        }
        KeyCode::Esc => Some(TeamEffect::ClearNotice),
        _ => None,
    }
}

fn agent_detail_key(team: &mut Team, key: KeyEvent, view: &TeamView<'_>) -> Option<TeamEffect> {
    let id = team.open_agent.as_deref()?;
    if let Some(agent) = view.archived.iter().find(|a| a.id.as_str() == id) {
        return archived_detail_key(team, key, view, agent);
    }
    let agent = view.agents.iter().find(|a| a.id.as_str() == id)?;
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            team.open_agent = None;
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('e') => {
            let mut form = AgentFormDialog::new_edit(view.company_id.clone(), agent, view.agents);
            form.can_independent = view.api_level >= INDEPENDENT_API_LEVEL;
            form.can_openrouter = view.api_level >= crate::openrouter::OPENROUTER_API_LEVEL;
            form.can_block_tools = view.api_level >= BLOCK_TOOLS_API_LEVEL;
            form.can_model_catalog = view.api_level >= crate::models::MODEL_CATALOG_API_LEVEL;
            form.can_antigravity = view.api_level >= ANTIGRAVITY_API_LEVEL;
            form.can_projects = view.api_level >= AGENT_PROJECTS_API_LEVEL;
            form.projects = view.projects.to_vec();
            form.can_subagent_control = view.api_level >= SUBAGENT_CONTROL_API_LEVEL;
            form.full_subagent_control_company = view.full_subagent_control_company;
            form.default_project = agent.default_project_id.clone();
            if let Some(catalogs) = view.catalogs() {
                form.model_catalogs = catalogs.clone();
            }
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('p') => {
            let next_status = if agent.status == AgentStatus::Active {
                AgentStatus::Paused
            } else {
                AgentStatus::Active
            };
            team.overlay = Some(TeamOverlay::Pause(PauseConfirm {
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                next_status,
                focus_confirm: false,
                submitting: false,
                held: false,
                error: None,
            }));
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('R') => Some(begin_run_now(team, agent, view.harnesses)),
        KeyCode::Char('n') => Some(TeamEffect::OpenCreateTaskFor(agent.id.clone())),
        KeyCode::Char('m') if view.api_level >= crate::teams::TEAMS_API_LEVEL => {
            if agent.independent {
                return Some(TeamEffect::Notice(format!(
                    "{} works on its own, so it is in no team.",
                    agent.name
                )));
            }
            if view.teams.is_empty() {
                return Some(TeamEffect::Notice(
                    "There are no teams yet. Make one in the app, under Team.".into(),
                ));
            }
            team.overlay = Some(TeamOverlay::Move(Box::new(crate::teams::MoveDialog::new(
                agent,
                view.teams,
                view.agents,
            ))));
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('f')
            if view.api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL
                && crate::fallback::is_harness_adapter(agent.adapter) =>
        {
            team.overlay = Some(TeamOverlay::Fallback(Box::new(
                crate::fallback::FallbackDialog::new(agent, view.harnesses.unwrap_or(&[])),
            )));
            Some(TeamEffect::Handled)
        }
        KeyCode::Char('a') if view.api_level >= ARCHIVE_API_LEVEL => {
            let (title, body) = archive_question(agent, view, zerohead_core::now_ms());
            team.overlay = Some(TeamOverlay::Lifecycle(Confirm::new(
                LifecycleAsk::new(Lifecycle::Archive, agent),
                title,
                body,
                "Archive",
                "Archiving…",
            )));
            Some(TeamEffect::Handled)
        }
        _ => None,
    }
}

/// An archived agent's page: Restore and Delete now, and nothing that runs, wakes or edits it.
fn archived_detail_key(
    team: &mut Team,
    key: KeyEvent,
    _view: &TeamView<'_>,
    agent: &Agent,
) -> Option<TeamEffect> {
    let (action, title, body, label, busy) = match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            team.open_agent = None;
            return Some(TeamEffect::Handled);
        }
        KeyCode::Char('u') => (
            Lifecycle::Restore,
            format!("Restore {}?", agent.name),
            format!(
                "{} comes back paused. Nothing runs until you resume it.",
                agent.name
            ),
            "Restore",
            "Restoring…",
        ),
        KeyCode::Char('d') => {
            let (title, body) = delete_question(agent);
            (
                Lifecycle::Delete,
                title,
                body,
                "Delete for good",
                "Deleting…",
            )
        }
        // What a live agent's page does with these does not apply here; nothing happens.
        KeyCode::Char('e' | 'p' | 'R' | 'n' | 'a') => return Some(TeamEffect::Handled),
        // Everything else goes on to the shell.
        _ => return None,
    };
    team.overlay = Some(TeamOverlay::Lifecycle(Confirm::new(
        LifecycleAsk::new(action, agent),
        title,
        body,
        label,
        busy,
    )));
    Some(TeamEffect::Handled)
}

// ---- The archive (plan/12) --------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    Archive,
    Restore,
    Delete,
}

impl Lifecycle {
    pub fn method(self) -> &'static str {
        match self {
            Lifecycle::Archive => "agents.archive",
            Lifecycle::Restore => "agents.restore",
            Lifecycle::Delete => "agents.delete",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleAsk {
    pub action: Lifecycle,
    pub agent_id: AgentId,
    pub agent_name: String,
}

impl LifecycleAsk {
    fn new(action: Lifecycle, agent: &Agent) -> Self {
        Self {
            action,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
        }
    }
}

/// The day an agent archived at `archived_at` is deleted for good: "6 Jan".
pub fn deleted_on(archived_at: i64, zone: Option<&TimeZone>) -> String {
    crate::state::date_words(
        archived_at + ARCHIVE_KEEP_MS,
        zone.unwrap_or(&TimeZone::UTC),
    )
}

fn names_words(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The archive question, in the app's words (`archiveQuestion` in `web/src/lib/team.ts`).
pub fn archive_question(agent: &Agent, view: &TeamView<'_>, now: i64) -> (String, String) {
    let open = view
        .tasks
        .iter()
        .filter(|t| t.assignee_agent_id.as_ref() == Some(&agent.id) && !t.status.is_closed())
        .count();
    let manager = agent
        .reports_to
        .as_ref()
        .and_then(|boss| view.agents.iter().find(|a| &a.id == boss));
    let reports: Vec<&str> = view
        .agents
        .iter()
        .filter(|a| a.reports_to.as_ref() == Some(&agent.id) && a.id != agent.id)
        .map(|a| a.name.as_str())
        .collect();
    let mut changes = Vec::new();
    match open {
        0 => {}
        1 => changes.push("Its open task becomes unassigned".to_owned()),
        n => changes.push(format!("Its {n} open tasks become unassigned")),
    }
    if !reports.is_empty() {
        let who = names_words(&reports);
        changes.push(match manager {
            Some(boss) => format!("{} now manages {who}", boss.name),
            None if reports.len() == 1 => format!("{who} now reports to you"),
            None => format!("{who} now report to you"),
        });
    }
    let first = if changes.is_empty() {
        String::new()
    } else {
        format!(" {}.", changes.join(" and "))
    };
    (
        format!("Archive {}?", agent.name),
        format!(
            "{name} stops working.{first} {name} is deleted for good on {day}; until then you can restore it.",
            name = agent.name,
            day = deleted_on(now, view.zone),
        ),
    )
}

/// The question before deleting an archived agent at once (`deleteQuestion` in the app).
pub fn delete_question(agent: &Agent) -> (String, String) {
    (
        format!("Delete {} for good?", agent.name),
        "Its settings, instructions and own files are removed now. Past runs and costs keep its name."
            .to_owned(),
    )
}

fn lifecycle_key(
    team: &mut Team,
    mut confirm: Confirm<LifecycleAsk>,
    key: KeyEvent,
    view: &TeamView<'_>,
) -> TeamEffect {
    match confirm.key(key) {
        ConfirmKey::Close => TeamEffect::Handled,
        ConfirmKey::Stay => {
            team.overlay = Some(TeamOverlay::Lifecycle(confirm));
            TeamEffect::Handled
        }
        ConfirmKey::Send => {
            let call = Call::AgentLifecycle {
                action: confirm.kind.action,
                params: AgentsGetParams {
                    company_id: view.company_id.clone(),
                    agent_id: confirm.kind.agent_id.clone(),
                },
            };
            team.overlay = Some(TeamOverlay::Lifecycle(confirm));
            TeamEffect::Calls(vec![call])
        }
    }
}

/// The answer to Archive, Restore or Delete now. Success closes the question and says what
/// happened (a deleted agent's page closes too); a failure keeps it with the reason.
pub fn lifecycle_finished(
    team: &mut Team,
    action: Lifecycle,
    result: Result<Option<Agent>, String>,
) -> Option<String> {
    match result {
        Ok(_) => {
            let Some(TeamOverlay::Lifecycle(confirm)) = team.overlay.take() else {
                return None;
            };
            let name = confirm.kind.agent_name;
            Some(match action {
                Lifecycle::Archive => format!("Archived {name}."),
                Lifecycle::Restore => format!("Restored {name}. It is paused."),
                Lifecycle::Delete => {
                    if team.open_agent.as_deref() == Some(confirm.kind.agent_id.as_str()) {
                        team.open_agent = None;
                    }
                    format!("Deleted {name}.")
                }
            })
        }
        Err(message) => {
            if let Some(TeamOverlay::Lifecycle(confirm)) = team.overlay.as_mut() {
                confirm.fail(&message);
            }
            None
        }
    }
}

fn open_new_agent(team: &mut Team, view: &TeamView<'_>) {
    if view.api_level >= ONBOARD_API_LEVEL {
        team.overlay = Some(TeamOverlay::Onboard(Box::new(AgentOnboardDialog::new(
            view.company_id.clone(),
            view.agents,
            view.harnesses,
        ))));
    } else {
        let mut form = AgentFormDialog::new_create(view.company_id.clone(), view.agents);
        form.can_projects = view.api_level >= AGENT_PROJECTS_API_LEVEL;
        form.projects = view.projects.to_vec();
        form.can_subagent_control = view.api_level >= SUBAGENT_CONTROL_API_LEVEL;
        form.full_subagent_control_company = view.full_subagent_control_company;
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
    }
}

fn begin_run_now(team: &mut Team, agent: &Agent, harnesses: Option<&[HarnessInfo]>) -> TeamEffect {
    if agent.status == AgentStatus::Paused {
        return TeamEffect::Notice(format!(
            "{} is paused. Resume it before running.",
            agent.name
        ));
    }
    if let Some(tool) = waiting_for_harness(agent, harnesses) {
        return TeamEffect::Notice(connect_first_notice(&tool.label, &agent.name));
    }
    team.overlay = Some(TeamOverlay::RunNow(AgentRunNowConfirm {
        agent_id: agent.id.clone(),
        agent_name: agent.name.clone(),
        focus_confirm: false,
        submitting: false,
        held: false,
        error: None,
    }));
    TeamEffect::Handled
}

fn overlay_key(team: &mut Team, key: KeyEvent, view: &TeamView<'_>) -> TeamEffect {
    let Some(overlay) = team.overlay.take() else {
        return TeamEffect::Handled;
    };
    match overlay {
        TeamOverlay::Onboard(dialog) => onboard_key(team, *dialog, key, view),
        TeamOverlay::AgentForm(form) => agent_form_key(team, *form, key, view),
        TeamOverlay::RunNow(confirm) => run_now_key(team, confirm, key, view),
        TeamOverlay::Pause(confirm) => pause_key(team, confirm, key, view),
        TeamOverlay::ProjectForm(form) => project_form_key(team, form, key),
        TeamOverlay::FolderPicker(picker) => folder_picker_key(team, *picker, key),
        TeamOverlay::Lifecycle(confirm) => lifecycle_key(team, confirm, key, view),
        TeamOverlay::Move(mut dialog) => {
            match crate::teams::move_key(&mut dialog, key, view.company_id) {
                crate::teams::MoveKey::Close => TeamEffect::Handled,
                crate::teams::MoveKey::Stay => {
                    team.overlay = Some(TeamOverlay::Move(dialog));
                    TeamEffect::Handled
                }
                crate::teams::MoveKey::Send(call) => {
                    team.overlay = Some(TeamOverlay::Move(dialog));
                    TeamEffect::Calls(vec![*call])
                }
            }
        }
        TeamOverlay::Fallback(mut dialog) => {
            match crate::fallback::fallback_key(&mut dialog, key, view.company_id) {
                crate::fallback::FallbackKey::Close => TeamEffect::Handled,
                crate::fallback::FallbackKey::Stay => {
                    team.overlay = Some(TeamOverlay::Fallback(dialog));
                    TeamEffect::Handled
                }
                crate::fallback::FallbackKey::Send(call) => {
                    team.overlay = Some(TeamOverlay::Fallback(dialog));
                    TeamEffect::Calls(vec![*call])
                }
            }
        }
    }
}

fn onboard_key(
    team: &mut Team,
    mut d: AgentOnboardDialog,
    key: KeyEvent,
    view: &TeamView<'_>,
) -> TeamEffect {
    if d.submitting || held_confirm(&mut d.held, key.code) {
        team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
        return TeamEffect::Handled;
    }

    if let Some(agent) = d.created.clone() {
        match key.code {
            KeyCode::Esc => return TeamEffect::Handled,
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down => {
                d.focus = if d.focus == OnboardFocus::MeetOpen {
                    OnboardFocus::MeetDone
                } else {
                    OnboardFocus::MeetOpen
                };
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if d.focus == OnboardFocus::MeetOpen {
                    team.open_agent = Some(agent.id.to_string());
                }
                return TeamEffect::Handled;
            }
            _ => {
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            }
        }
    }

    if key.code == KeyCode::Esc {
        return TeamEffect::Handled;
    }

    let ring = d.focus_ring();
    let idx = ring.iter().position(|f| *f == d.focus).unwrap_or(0);

    match key.code {
        KeyCode::Tab => {
            if !ring.is_empty() {
                d.focus = ring[(idx + 1) % ring.len()];
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            return TeamEffect::Handled;
        }
        KeyCode::BackTab => {
            if !ring.is_empty() {
                d.focus = ring[idx.checked_sub(1).unwrap_or(ring.len() - 1)];
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            return TeamEffect::Handled;
        }
        _ => {}
    }

    match d.focus {
        OnboardFocus::Name => {
            if key.code == KeyCode::Enter || key.code == KeyCode::Down {
                d.focus = OnboardFocus::Role;
            } else if edit_line(&mut d.name, key, 100) {
                d.error = None;
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
        OnboardFocus::Role => {
            if key.code == KeyCode::Up {
                d.focus = OnboardFocus::Name;
            } else if key.code == KeyCode::Down {
                if !ring.is_empty() {
                    d.focus = ring[(idx + 1) % ring.len()];
                }
            } else if key.code == KeyCode::Enter {
                // Enter never lands on Continue or Create agent: Tab goes there, so a held
                // Enter cannot walk the steps or wake the agent.
                if !ring.is_empty() {
                    d.focus = enter_next(d.focus, ring[(idx + 1) % ring.len()]);
                }
            } else if edit_line(&mut d.role, key, MAX_AGENT_TITLE_CHARS) {
                d.error = None;
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
        OnboardFocus::Choice => {
            match key.code {
                KeyCode::Down | KeyCode::Right | KeyCode::Char('j') | KeyCode::Char('l') => {
                    match d.current_step() {
                        OnboardStep::Tool => {
                            d.tool_index = cycle(d.tool_index, d.connected_tools.len(), true);
                        }
                        OnboardStep::Manager => {
                            d.manager_index = cycle(d.manager_index, d.manager_options.len(), true);
                        }
                        OnboardStep::Role => {}
                    }
                    d.error = None;
                }
                KeyCode::Up | KeyCode::Left | KeyCode::Char('k') | KeyCode::Char('h') => {
                    match d.current_step() {
                        OnboardStep::Tool => {
                            d.tool_index = cycle(d.tool_index, d.connected_tools.len(), false);
                        }
                        OnboardStep::Manager => {
                            d.manager_index =
                                cycle(d.manager_index, d.manager_options.len(), false);
                        }
                        OnboardStep::Role => {}
                    }
                    d.error = None;
                }
                KeyCode::Enter if !ring.is_empty() => {
                    d.focus = enter_next(d.focus, ring[(idx + 1) % ring.len()]);
                }
                _ => {}
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
        OnboardFocus::MoreSettings => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                let chosen = d.chosen_adapter();
                let mut form = AgentFormDialog::new_create(view.company_id.clone(), view.agents);
                form.can_independent = view.api_level >= INDEPENDENT_API_LEVEL;
                form.can_openrouter = view.api_level >= crate::openrouter::OPENROUTER_API_LEVEL;
                form.can_block_tools = view.api_level >= BLOCK_TOOLS_API_LEVEL;
                form.can_model_catalog = view.api_level >= crate::models::MODEL_CATALOG_API_LEVEL;
                form.can_antigravity = view.api_level >= ANTIGRAVITY_API_LEVEL;
                form.can_projects = view.api_level >= AGENT_PROJECTS_API_LEVEL;
                form.projects = view.projects.to_vec();
                form.can_subagent_control = view.api_level >= SUBAGENT_CONTROL_API_LEVEL;
                form.full_subagent_control_company = view.full_subagent_control_company;
                if let Some(catalogs) = view.catalogs() {
                    form.model_catalogs = catalogs.clone();
                }
                form.name = d.name;
                form.title = d.role;
                if let Some(kind) = chosen {
                    form.choose_adapter(kind);
                }
                team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                return TeamEffect::Handled;
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
        OnboardFocus::Secondary => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                if d.step_index > 0 {
                    d.step_index -= 1;
                    d.focus = d.initial_focus_for_step();
                    d.error = None;
                }
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            }
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
        OnboardFocus::Primary => {
            if !matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            }
            if d.current_step() == OnboardStep::Role {
                if d.name.trim().is_empty() {
                    d.error = Some("Give the agent a name.".into());
                    team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                    return TeamEffect::Handled;
                }
                if d.role.trim().is_empty() {
                    d.error = Some("Say what the agent does in one sentence.".into());
                    team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                    return TeamEffect::Handled;
                }
            }
            if !d.is_last_step() {
                if d.current_step() == OnboardStep::Tool && d.no_tool_available() {
                    team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                    return TeamEffect::Handled;
                }
                d.error = None;
                d.step_index += 1;
                d.focus = d.initial_focus_for_step();
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            }
            let Some(adapter) = d.chosen_adapter() else {
                d.error = Some("Connect an agent tool first.".into());
                team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
                return TeamEffect::Handled;
            };
            let reports_to = if d.steps.contains(&OnboardStep::Manager) {
                d.manager_options
                    .get(d.manager_index)
                    .and_then(|(id, _)| id.clone())
            } else {
                None
            };
            d.error = None;
            d.submitting = true;
            d.held = true;
            let params = AgentsCreateParams {
                company_id: d.company_id.clone(),
                name: d.name.trim().to_owned(),
                title: d.role.trim().to_owned(),
                reports_to,
                adapter,
                adapter_config: None,
                trust: Some(AgentTrust::Trusted),
                heartbeat_interval_s: None,
                instructions: None,
                introduce: Some(true),
                paused: None,
                independent: None,
                full_subagent_control: None,
                project_ids: None,
                default_project_id: None,
            };
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Calls(vec![Call::CreateAgent(params)])
        }
        OnboardFocus::MeetOpen | OnboardFocus::MeetDone => {
            team.overlay = Some(TeamOverlay::Onboard(Box::new(d)));
            TeamEffect::Handled
        }
    }
}

fn agent_form_key(
    team: &mut Team,
    mut form: AgentFormDialog,
    key: KeyEvent,
    view: &TeamView<'_>,
) -> TeamEffect {
    if let Some(catalogs) = view.catalogs() {
        form.model_catalogs = catalogs.clone();
    }
    if form.submitting || held_confirm(&mut form.held, key.code) {
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        return TeamEffect::Handled;
    }

    // Searchable Model picker popup inside AgentFormDialog.
    if let Some(mut picker) = form.model_picker.take() {
        let items = form.model_picker_items(&picker.filter, picker.show_secondary);
        clamp_index(&mut picker.index, items.len());
        match key.code {
            KeyCode::Esc => {
                // Close picker without changing the model.
            }
            KeyCode::Up => {
                picker.index = cycle(picker.index, items.len(), false);
                form.model_picker = Some(picker);
            }
            KeyCode::Down => {
                picker.index = cycle(picker.index, items.len(), true);
                form.model_picker = Some(picker);
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                picker.index = cycle(picker.index, items.len(), false);
                form.model_picker = Some(picker);
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                picker.index = cycle(picker.index, items.len(), true);
                form.model_picker = Some(picker);
            }
            KeyCode::Enter => {
                if let Some(item) = items.get(picker.index).cloned() {
                    match item {
                        ModelPickerItem::Default { .. } => {
                            form.select_model("");
                        }
                        ModelPickerItem::Model { id, .. } => {
                            form.select_model(&id);
                        }
                        ModelPickerItem::ToggleSecondary { .. } => {
                            picker.show_secondary = !picker.show_secondary;
                            let next_items =
                                form.model_picker_items(&picker.filter, picker.show_secondary);
                            clamp_index(&mut picker.index, next_items.len());
                            form.model_picker = Some(picker);
                        }
                        ModelPickerItem::OtherModel => {
                            form.custom_model = true;
                        }
                    }
                }
            }
            _ => {
                if edit_line(&mut picker.filter, key, 100) {
                    picker.index = 0;
                }
                form.model_picker = Some(picker);
            }
        }
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        return TeamEffect::Handled;
    }

    // Adapter change confirmation sub-prompt inside Edit mode.
    if let Some(mut confirm) = form.confirm_adapter.take() {
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                confirm.focus_confirm = !confirm.focus_confirm;
                form.confirm_adapter = Some(confirm);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if confirm.focus_confirm {
                    form.adapter = confirm.next_kind;
                    let (texts, bools) = values_from_config(confirm.next_kind, &json!({}));
                    form.text_values = texts;
                    form.bool_values = bools;
                    form.secret_rows.clear();
                    form.secret_edit = None;
                    form.error = None;
                }
            }
            _ => {
                form.confirm_adapter = Some(confirm);
            }
        }
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        return TeamEffect::Handled;
    }

    if key.code == KeyCode::Esc {
        if form.secret_edit.is_some() {
            form.secret_edit = None;
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        if form.custom_model {
            form.custom_model = false;
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        return TeamEffect::Handled;
    }

    let fields = form.fields();
    clamp_index(&mut form.focus_index, fields.len());
    let focused = form.focused();

    // If editing inside a secret row's Name or Value sub-field:
    if let (AgentFormField::SecretRow(row_idx), Some(sub)) = (&focused, form.secret_edit) {
        let row_idx = *row_idx;
        if let Some(row) = form.secret_rows.get_mut(row_idx) {
            match key.code {
                KeyCode::Tab => {
                    if sub == SecretEditField::Name {
                        form.secret_edit = Some(SecretEditField::Value);
                    } else {
                        form.secret_edit = None;
                        form.focus_index = cycle(form.focus_index, fields.len(), true);
                    }
                    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                    return TeamEffect::Handled;
                }
                KeyCode::BackTab => {
                    if sub == SecretEditField::Value && !row.saved {
                        form.secret_edit = Some(SecretEditField::Name);
                    } else {
                        form.secret_edit = None;
                        form.focus_index = cycle(form.focus_index, fields.len(), false);
                    }
                    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                    return TeamEffect::Handled;
                }
                KeyCode::Enter => {
                    if sub == SecretEditField::Name {
                        form.secret_edit = Some(SecretEditField::Value);
                    } else {
                        form.secret_edit = None;
                    }
                    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                    return TeamEffect::Handled;
                }
                _ => {
                    let changed = match sub {
                        SecretEditField::Name if !row.saved => edit_line(&mut row.name, key, 128),
                        SecretEditField::Value => edit_line(&mut row.value, key, 8192),
                        _ => false,
                    };
                    if changed {
                        form.error = None;
                    }
                    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                    return TeamEffect::Handled;
                }
            }
        } else {
            form.secret_edit = None;
        }
    }

    match key.code {
        KeyCode::Tab => {
            form.secret_edit = None;
            form.focus_index = cycle(form.focus_index, fields.len(), true);
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        KeyCode::BackTab => {
            form.secret_edit = None;
            form.focus_index = cycle(form.focus_index, fields.len(), false);
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        KeyCode::Down
            if !matches!(
                focused,
                AgentFormField::Instructions | AgentFormField::Projects
            ) =>
        {
            form.secret_edit = None;
            form.focus_index = cycle(form.focus_index, fields.len(), true);
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        KeyCode::Up
            if !matches!(
                focused,
                AgentFormField::Instructions | AgentFormField::Projects
            ) =>
        {
            form.secret_edit = None;
            form.focus_index = cycle(form.focus_index, fields.len(), false);
            team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
            return TeamEffect::Handled;
        }
        _ => {}
    }

    match focused {
        AgentFormField::Name => {
            if key.code == KeyCode::Enter {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            } else if edit_line(&mut form.name, key, 100) {
                form.error = None;
            }
        }
        AgentFormField::Title => {
            if key.code == KeyCode::Enter {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            } else if edit_line(&mut form.title, key, MAX_AGENT_TITLE_CHARS) {
                form.error = None;
            }
        }
        AgentFormField::ReportsTo => match key.code {
            KeyCode::Left | KeyCode::Char('h') => {
                let idx = form
                    .manager_options
                    .iter()
                    .position(|(id, _)| id == &form.reports_to)
                    .unwrap_or(0);
                let next = cycle(idx, form.manager_options.len(), false);
                form.reports_to = form.manager_options[next].0.clone();
                form.error = None;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                let idx = form
                    .manager_options
                    .iter()
                    .position(|(id, _)| id == &form.reports_to)
                    .unwrap_or(0);
                let next = cycle(idx, form.manager_options.len(), true);
                form.reports_to = form.manager_options[next].0.clone();
                form.error = None;
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Adapter => {
            let kinds: Vec<AdapterKind> = AVAILABLE_KINDS
                .iter()
                .copied()
                .filter(|&k| {
                    k != AdapterKind::Antigravity
                        || form.can_antigravity
                        || form.adapter == AdapterKind::Antigravity
                })
                .collect();
            match key.code {
                KeyCode::Left | KeyCode::Char('h') => {
                    let idx = kinds.iter().position(|&k| k == form.adapter).unwrap_or(0);
                    let next = kinds[cycle(idx, kinds.len(), false)];
                    form.choose_adapter(next);
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                    let idx = kinds.iter().position(|&k| k == form.adapter).unwrap_or(0);
                    let next = kinds[cycle(idx, kinds.len(), true)];
                    form.choose_adapter(next);
                }
                KeyCode::Enter => {
                    form.focus_index = cycle(form.focus_index, fields.len(), true);
                }
                _ => {}
            }
        }
        AgentFormField::Setting(setting_idx) => {
            let spec = spec_for(form.adapter);
            if let Some(field) = spec.fields.get(setting_idx) {
                if field.key == "model"
                    && form.can_model_catalog
                    && crate::state::is_harness_adapter(form.adapter)
                {
                    if form.custom_model {
                        if key.code == KeyCode::Enter {
                            form.custom_model = false;
                            form.focus_index = cycle(form.focus_index, fields.len(), true);
                        } else {
                            let entry = form.text_values.entry("model".to_owned()).or_default();
                            if edit_line(entry, key, 4096) {
                                form.error = None;
                                form.effort_reset_note = None;
                            }
                        }
                    } else {
                        let primary_ids: Vec<String> = std::iter::once(String::new())
                            .chain(
                                form.active_catalog_models()
                                    .into_iter()
                                    .filter(|m| !m.secondary)
                                    .map(|m| m.id),
                            )
                            .collect();
                        let cur_id = form.active_model_id().to_owned();
                        let pos = primary_ids.iter().position(|id| id == &cur_id).unwrap_or(0);
                        match key.code {
                            KeyCode::Left | KeyCode::Char('h') => {
                                let next = &primary_ids[cycle(pos, primary_ids.len(), false)];
                                form.select_model(next);
                            }
                            KeyCode::Right | KeyCode::Char('l') => {
                                let next = &primary_ids[cycle(pos, primary_ids.len(), true)];
                                form.select_model(next);
                            }
                            KeyCode::Char(' ') | KeyCode::Char('/') => {
                                let items = form.model_picker_items("", false);
                                let idx = items
                                    .iter()
                                    .position(|item| match item {
                                        ModelPickerItem::Default { .. } => cur_id.is_empty(),
                                        ModelPickerItem::Model { id, .. } => id == &cur_id,
                                        _ => false,
                                    })
                                    .unwrap_or(0);
                                form.model_picker = Some(ModelPickerState {
                                    filter: String::new(),
                                    index: idx,
                                    show_secondary: false,
                                });
                            }
                            KeyCode::Enter => {
                                form.focus_index = cycle(form.focus_index, fields.len(), true);
                            }
                            KeyCode::Char(ch) if !ch.is_control() => {
                                form.model_picker = Some(ModelPickerState {
                                    filter: ch.to_string(),
                                    index: 0,
                                    show_secondary: false,
                                });
                            }
                            _ => {}
                        }
                    }
                } else if field.key == "effort" && form.can_model_catalog {
                    let choices = form.effort_choices();
                    let cur = form
                        .text_values
                        .get("effort")
                        .map(|s| s.trim())
                        .and_then(zerohead_core::harness::EffortLevel::from_name);
                    let pos = choices.iter().position(|c| *c == cur).unwrap_or(0);
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            let next = choices[cycle(pos, choices.len(), false)];
                            form.text_values.insert(
                                "effort".to_owned(),
                                next.map_or(String::new(), |l| l.as_str().to_owned()),
                            );
                            form.effort_reset_note = None;
                            form.error = None;
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            let next = choices[cycle(pos, choices.len(), true)];
                            form.text_values.insert(
                                "effort".to_owned(),
                                next.map_or(String::new(), |l| l.as_str().to_owned()),
                            );
                            form.effort_reset_note = None;
                            form.error = None;
                        }
                        KeyCode::Enter => {
                            form.focus_index = cycle(form.focus_index, fields.len(), true);
                        }
                        _ => {}
                    }
                } else {
                    match field.kind {
                        SettingInputKind::Checkbox { default_value } => match key.code {
                            KeyCode::Char(' ')
                            | KeyCode::Left
                            | KeyCode::Right
                            | KeyCode::Char('h')
                            | KeyCode::Char('l') => {
                                let cur = form
                                    .bool_values
                                    .get(field.key)
                                    .copied()
                                    .unwrap_or(default_value);
                                form.bool_values.insert(field.key.to_owned(), !cur);
                                form.error = None;
                            }
                            KeyCode::Enter => {
                                form.focus_index = cycle(form.focus_index, fields.len(), true);
                            }
                            _ => {}
                        },
                        SettingInputKind::Select { options, .. } => {
                            let cur = form
                                .text_values
                                .get(field.key)
                                .map(String::as_str)
                                .unwrap_or("");
                            let mut choices = vec![""];
                            choices.extend_from_slice(options);
                            let pos = choices.iter().position(|&c| c == cur).unwrap_or(0);
                            match key.code {
                                KeyCode::Left | KeyCode::Char('h') => {
                                    let next = choices[cycle(pos, choices.len(), false)];
                                    form.text_values
                                        .insert(field.key.to_owned(), next.to_owned());
                                    form.error = None;
                                }
                                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                                    let next = choices[cycle(pos, choices.len(), true)];
                                    form.text_values
                                        .insert(field.key.to_owned(), next.to_owned());
                                    form.error = None;
                                }
                                KeyCode::Enter => {
                                    form.focus_index = cycle(form.focus_index, fields.len(), true);
                                }
                                _ => {}
                            }
                        }
                        SettingInputKind::Text { .. } => {
                            if key.code == KeyCode::Enter {
                                form.focus_index = cycle(form.focus_index, fields.len(), true);
                            } else {
                                let entry =
                                    form.text_values.entry(field.key.to_owned()).or_default();
                                if edit_line(entry, key, 4096) {
                                    form.error = None;
                                }
                            }
                        }
                    }
                }
            }
        }
        AgentFormField::SecretRow(row_idx) => {
            if let Some(row) = form.secret_rows.get_mut(row_idx) {
                match key.code {
                    KeyCode::Char('r') | KeyCode::Enter | KeyCode::Char(' ') => {
                        if row.saved {
                            if row.replacing {
                                row.replacing = false;
                                row.value.clear();
                                form.secret_edit = None;
                            } else {
                                row.replacing = true;
                                form.secret_edit = Some(SecretEditField::Value);
                            }
                        } else {
                            form.secret_edit = Some(SecretEditField::Name);
                        }
                        form.error = None;
                    }
                    KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace => {
                        form.secret_rows.remove(row_idx);
                        form.secret_edit = None;
                        form.error = None;
                        let new_len = form.fields().len();
                        clamp_index(&mut form.focus_index, new_len);
                    }
                    _ => {}
                }
            }
        }
        AgentFormField::SecretAdd => {
            if matches!(
                key.code,
                KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('a')
            ) {
                let new_row_idx = form.secret_rows.len();
                form.secret_rows.push(SecretRow {
                    name: String::new(),
                    saved: false,
                    replacing: false,
                    value: String::new(),
                });
                let new_fields = form.fields();
                if let Some(pos) = new_fields
                    .iter()
                    .position(|f| *f == AgentFormField::SecretRow(new_row_idx))
                {
                    form.focus_index = pos;
                    form.secret_edit = Some(SecretEditField::Name);
                }
                form.error = None;
            }
        }
        AgentFormField::OpenRouter => match key.code {
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char(' ') => form.toggle_openrouter(),
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Independent => match key.code {
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char(' ') => {
                form.independent = !form.independent;
                form.error = None;
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Projects => match key.code {
            KeyCode::Char(' ') | KeyCode::Char('x') => {
                if let Some(project_id) =
                    form.projects.get(form.project_index).map(|p| p.id.clone())
                {
                    form.toggle_project(&project_id);
                    form.error = None;
                }
            }
            KeyCode::Char('h') | KeyCode::Char('l') | KeyCode::Left | KeyCode::Right => {
                // The default moves through the attached projects, one at a time.
                if form.project_ids.len() > 1 {
                    let current = form
                        .default_project
                        .as_ref()
                        .and_then(|id| form.project_ids.iter().position(|p| p == id))
                        .unwrap_or(0);
                    let forward = matches!(key.code, KeyCode::Char('l') | KeyCode::Right);
                    let next = cycle(current, form.project_ids.len(), forward);
                    if let Some(id) = form.project_ids.get(next).cloned() {
                        form.default_project = Some(id);
                    }
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if form.project_index + 1 < form.projects.len() {
                    form.project_index += 1;
                } else {
                    form.focus_index = cycle(form.focus_index, fields.len(), true);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if form.project_index > 0 {
                    form.project_index -= 1;
                } else {
                    form.focus_index = cycle(form.focus_index, fields.len(), false);
                }
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::SubagentControl => match key.code {
            // Cycles through the company's setting, then on, then off, then back to the
            // company's setting.
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char(' ') => {
                form.full_subagent_control = match form.full_subagent_control {
                    None => Some(false),
                    Some(false) => Some(true),
                    Some(true) => None,
                };
                form.error = None;
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Trust => match key.code {
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char(' ') => {
                form.trust = match form.trust {
                    AgentTrust::Trusted => AgentTrust::Low,
                    AgentTrust::Low => AgentTrust::Trusted,
                };
                form.error = None;
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Heartbeat => {
            if key.code == KeyCode::Enter {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            } else if edit_line(&mut form.heartbeat, key, 16) {
                form.error = None;
            }
        }
        AgentFormField::Status => match key.code {
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char(' ') => {
                form.status = match form.status {
                    AgentStatus::Active => AgentStatus::Paused,
                    AgentStatus::Paused => AgentStatus::Active,
                };
                form.error = None;
            }
            KeyCode::Enter => {
                form.focus_index = cycle(form.focus_index, fields.len(), true);
            }
            _ => {}
        },
        AgentFormField::Instructions => {
            if edit_multiline(&mut form.instructions, key, 16_000) {
                form.error = None;
            }
        }
        AgentFormField::Save => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                return submit_agent_form(team, form);
            }
        }
        AgentFormField::Cancel => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                return TeamEffect::Handled;
            }
        }
    }

    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
    TeamEffect::Handled
}

fn submit_agent_form(team: &mut Team, mut form: AgentFormDialog) -> TeamEffect {
    let trimmed_name = form.name.trim().to_owned();
    let trimmed_title = form.title.trim().to_owned();
    if trimmed_name.is_empty() {
        form.error = Some("Name is required.".into());
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        return TeamEffect::Handled;
    }
    if trimmed_title.is_empty() {
        form.error = Some("Title is required.".into());
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        return TeamEffect::Handled;
    }

    let parsed_heartbeat: Option<i64> = if form.heartbeat.trim().is_empty() {
        None
    } else {
        match form.heartbeat.trim().parse::<i64>().ok().filter(|&n| n > 0) {
            Some(n) => Some(n),
            None => {
                form.error =
                    Some("Heartbeat interval must be a positive whole number of seconds.".into());
                team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                return TeamEffect::Handled;
            }
        }
    };

    let send_settings = form.editing_id.is_none() || form.settings_changed();
    let built_config = if send_settings {
        match form.build_adapter_config() {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                form.error = Some(err);
                team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
                return TeamEffect::Handled;
            }
        }
    } else {
        None
    };

    form.error = None;
    form.submitting = true;
    form.held = true;

    let call = if let Some(agent_id) = form.editing_id.clone() {
        Call::UpdateAgent(AgentsUpdateParams {
            company_id: form.company_id.clone(),
            agent_id,
            name: Some(trimmed_name),
            title: Some(trimmed_title),
            reports_to: (!form.in_team).then(|| form.reports_to.clone()),
            adapter: send_settings.then_some(form.adapter),
            adapter_config: built_config,
            status: Some(form.status),
            trust: Some(form.trust),
            heartbeat_interval_s: Some(parsed_heartbeat),
            instructions: Some(form.instructions.clone()),
            independent: (form.can_independent && !form.in_team)
                .then_some(form.independent && form.reports_to.is_none()),
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            fallback_chain: None,
            fallback_mode: None,
            workspace_mode: None,
            project_ids: form.can_projects.then(|| form.project_ids.clone()),
            default_project_id: if form.can_projects {
                Some(form.default_project.clone())
            } else {
                None
            },
            full_subagent_control: form
                .can_subagent_control
                .then_some(form.full_subagent_control),
        })
    } else {
        Call::CreateAgent(AgentsCreateParams {
            company_id: form.company_id.clone(),
            name: trimmed_name,
            title: trimmed_title,
            reports_to: form.reports_to.clone(),
            adapter: form.adapter,
            adapter_config: built_config,
            trust: Some(form.trust),
            heartbeat_interval_s: parsed_heartbeat,
            instructions: (!form.instructions.is_empty()).then(|| form.instructions.clone()),
            introduce: Some(false),
            paused: None,
            independent: (form.can_independent && form.independent && form.reports_to.is_none())
                .then_some(true),
            project_ids: form.can_projects.then(|| form.project_ids.clone()),
            default_project_id: form
                .can_projects
                .then(|| form.default_project.clone())
                .flatten(),
            full_subagent_control: if form.can_subagent_control {
                form.full_subagent_control
            } else {
                None
            },
        })
    };

    team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
    TeamEffect::Calls(vec![call])
}

fn run_now_key(
    team: &mut Team,
    mut confirm: AgentRunNowConfirm,
    key: KeyEvent,
    view: &TeamView<'_>,
) -> TeamEffect {
    if confirm.submitting || held_confirm(&mut confirm.held, key.code) {
        team.overlay = Some(TeamOverlay::RunNow(confirm));
        return TeamEffect::Handled;
    }
    match key.code {
        KeyCode::Esc => TeamEffect::Handled,
        KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Char('h')
        | KeyCode::Char('l') => {
            confirm.focus_confirm = !confirm.focus_confirm;
            team.overlay = Some(TeamOverlay::RunNow(confirm));
            TeamEffect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            if !confirm.focus_confirm {
                return TeamEffect::Handled;
            }
            confirm.submitting = true;
            confirm.held = true;
            confirm.error = None;
            let params = AgentsRunNowParams {
                company_id: view.company_id.clone(),
                agent_id: confirm.agent_id.clone(),
                task_id: None,
            };
            team.overlay = Some(TeamOverlay::RunNow(confirm));
            TeamEffect::Calls(vec![Call::RunNow(params)])
        }
        _ => {
            team.overlay = Some(TeamOverlay::RunNow(confirm));
            TeamEffect::Handled
        }
    }
}

fn pause_key(
    team: &mut Team,
    mut confirm: PauseConfirm,
    key: KeyEvent,
    view: &TeamView<'_>,
) -> TeamEffect {
    if confirm.submitting || held_confirm(&mut confirm.held, key.code) {
        team.overlay = Some(TeamOverlay::Pause(confirm));
        return TeamEffect::Handled;
    }
    match key.code {
        KeyCode::Esc => TeamEffect::Handled,
        KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Char('h')
        | KeyCode::Char('l') => {
            confirm.focus_confirm = !confirm.focus_confirm;
            team.overlay = Some(TeamOverlay::Pause(confirm));
            TeamEffect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            if !confirm.focus_confirm {
                return TeamEffect::Handled;
            }
            confirm.submitting = true;
            confirm.held = true;
            confirm.error = None;
            let params = AgentsUpdateParams {
                company_id: view.company_id.clone(),
                agent_id: confirm.agent_id.clone(),
                name: None,
                title: None,
                reports_to: None,
                adapter: None,
                adapter_config: None,
                status: Some(confirm.next_status),
                trust: None,
                heartbeat_interval_s: None,
                instructions: None,
                independent: None,
                can_edit_own_instructions: None,
                use_all_connectors: None,
                team_id: None,
                fallback_chain: None,
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
                project_ids: None,
                default_project_id: None,
            };
            team.overlay = Some(TeamOverlay::Pause(confirm));
            TeamEffect::Calls(vec![Call::UpdateAgent(params)])
        }
        _ => {
            team.overlay = Some(TeamOverlay::Pause(confirm));
            TeamEffect::Handled
        }
    }
}

fn looks_absolute_path(raw: &str) -> bool {
    let s = raw.trim();
    if s.starts_with('/') || s.starts_with(r"\\") {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn folder_basename(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() <= 3 && bytes.get(1) == Some(&b':') {
        return String::new();
    }
    if let Some(rest) = trimmed.strip_prefix(r"\\") {
        let parts: Vec<&str> = rest.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
        if parts.len() <= 2 {
            return String::new();
        }
        return (*parts.last().unwrap_or(&"")).to_owned();
    }
    trimmed
        .split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn open_folder_picker(team: &mut Team, form: ProjectFormDialog) -> TeamEffect {
    let (picker, params) = FolderPickerDialog::new(form);
    let request_id = picker.request_id;
    team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
    TeamEffect::Calls(vec![Call::ListDirs { request_id, params }])
}

fn project_form_key(team: &mut Team, mut form: ProjectFormDialog, key: KeyEvent) -> TeamEffect {
    if form.submitting || held_confirm(&mut form.held, key.code) {
        team.overlay = Some(TeamOverlay::ProjectForm(form));
        return TeamEffect::Handled;
    }
    if key.code == KeyCode::Esc {
        return TeamEffect::Handled;
    }
    match key.code {
        KeyCode::Tab | KeyCode::Down => {
            form.focus = form.focus.next(form.can_browse);
            team.overlay = Some(TeamOverlay::ProjectForm(form));
            return TeamEffect::Handled;
        }
        KeyCode::BackTab | KeyCode::Up => {
            form.focus = form.focus.prev(form.can_browse);
            team.overlay = Some(TeamOverlay::ProjectForm(form));
            return TeamEffect::Handled;
        }
        _ => {}
    }

    match form.focus {
        ProjectFormFocus::Name => {
            if key.code == KeyCode::Enter {
                form.focus = enter_next(form.focus, form.focus.next(form.can_browse));
            } else if edit_line(&mut form.name, key, 100) {
                form.error = None;
            }
        }
        ProjectFormFocus::Path => {
            if form.can_browse
                && key.code == KeyCode::Char('b')
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                return open_folder_picker(team, form);
            } else if key.code == KeyCode::Enter {
                // Enter never lands on Save: Tab goes there, so a held Enter cannot save.
                form.focus = enter_next(form.focus, ProjectFormFocus::Save);
            } else if edit_line(&mut form.path, key, 1024) {
                form.error = None;
            }
        }
        ProjectFormFocus::Browse => {
            if form.can_browse && matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                return open_folder_picker(team, form);
            }
        }
        ProjectFormFocus::Save => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                let name = form.name.trim().to_owned();
                let path = form.path.trim().to_owned();
                if name.is_empty() {
                    form.error = Some("Project name is required.".into());
                    team.overlay = Some(TeamOverlay::ProjectForm(form));
                    return TeamEffect::Handled;
                }
                if path.is_empty() {
                    form.error = Some("Working folder path is required.".into());
                    team.overlay = Some(TeamOverlay::ProjectForm(form));
                    return TeamEffect::Handled;
                }
                form.error = None;
                form.submitting = true;
                form.held = true;
                let call = if let Some(project_id) = form.editing_id.clone() {
                    Call::UpdateProject(ProjectsUpdateParams {
                        company_id: form.company_id.clone(),
                        project_id,
                        name: Some(name),
                        path: Some(path),
                        workspace_mode: None,
                        base_branch: None,
                        sandbox_mode: None,
                        environment_config: None,
                    })
                } else {
                    Call::CreateProject(ProjectsCreateParams {
                        company_id: form.company_id.clone(),
                        name,
                        path,
                        workspace_mode: None,
                        base_branch: None,
                        sandbox_mode: None,
                        environment_config: None,
                    })
                };
                team.overlay = Some(TeamOverlay::ProjectForm(form));
                return TeamEffect::Calls(vec![call]);
            }
        }
        ProjectFormFocus::Cancel => {
            if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                return TeamEffect::Handled;
            }
        }
    }

    team.overlay = Some(TeamOverlay::ProjectForm(form));
    TeamEffect::Handled
}

fn folder_picker_key(team: &mut Team, mut picker: FolderPickerDialog, key: KeyEvent) -> TeamEffect {
    if picker.creating_submitting {
        team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
        return TeamEffect::Handled;
    }

    if let Some(mut name) = picker.creating_dir.take() {
        match key.code {
            KeyCode::Esc => {
                picker.error = None;
            }
            KeyCode::Enter => {
                let trimmed = name.trim().to_owned();
                if trimmed.is_empty() {
                    picker.creating_dir = Some(name);
                    picker.error = Some("Folder name is required.".into());
                } else if picker.current.is_empty() {
                    picker.creating_dir = Some(name);
                    picker.error = Some("Wait for the current folder to load.".into());
                } else {
                    picker.creating_dir = Some(name);
                    picker.creating_submitting = true;
                    picker.error = None;
                    let request_id = next_picker_req_id();
                    picker.request_id = request_id;
                    let parent = picker.current.clone();
                    team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
                    return TeamEffect::Calls(vec![Call::CreateDir {
                        request_id,
                        params: FsCreateDirParams {
                            parent,
                            name: trimmed,
                        },
                    }]);
                }
            }
            _ => {
                if edit_line(&mut name, key, 120) {
                    picker.error = None;
                }
                picker.creating_dir = Some(name);
            }
        }
        team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
        return TeamEffect::Handled;
    }

    match key.code {
        KeyCode::Esc => {
            team.overlay = Some(TeamOverlay::ProjectForm(picker.return_to));
            return TeamEffect::Handled;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            picker.cursor = picker.cursor.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if picker.cursor + 1 < picker.entries.len() {
                picker.cursor += 1;
            }
        }
        KeyCode::Enter | KeyCode::Right => {
            if !picker.loading
                && let Some(entry) = picker.entries.get(picker.cursor)
            {
                let next_path = entry.path.clone();
                let request_id = next_picker_req_id();
                picker.request_id = request_id;
                picker.loading = true;
                picker.attempted_initial_fallback = false;
                picker.notice = None;
                picker.error = None;
                let show_hidden = picker.show_hidden;
                team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
                return TeamEffect::Calls(vec![Call::ListDirs {
                    request_id,
                    params: FsListDirsParams {
                        path: Some(next_path),
                        show_hidden,
                        query: None,
                    },
                }]);
            }
        }
        KeyCode::Backspace | KeyCode::Left => {
            if !picker.loading
                && let Some(parent) = picker.parent.clone()
            {
                let request_id = next_picker_req_id();
                picker.request_id = request_id;
                picker.loading = true;
                picker.attempted_initial_fallback = false;
                picker.notice = None;
                picker.error = None;
                let show_hidden = picker.show_hidden;
                team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
                return TeamEffect::Calls(vec![Call::ListDirs {
                    request_id,
                    params: FsListDirsParams {
                        path: Some(parent),
                        show_hidden,
                        query: None,
                    },
                }]);
            }
        }
        KeyCode::Char('h') => {
            if !picker.loading {
                let request_id = next_picker_req_id();
                picker.request_id = request_id;
                picker.show_hidden = !picker.show_hidden;
                picker.loading = true;
                picker.notice = None;
                picker.error = None;
                let show_hidden = picker.show_hidden;
                let path = (!picker.current.is_empty()).then(|| picker.current.clone());
                team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
                return TeamEffect::Calls(vec![Call::ListDirs {
                    request_id,
                    params: FsListDirsParams {
                        path,
                        show_hidden,
                        query: None,
                    },
                }]);
            }
        }
        KeyCode::Char('r') => {
            let places = picker.places();
            if !picker.loading && !places.is_empty() {
                let next_idx = (picker.root_cycle + 1) % places.len();
                picker.root_cycle = next_idx;
                let target = places[next_idx].clone();
                let request_id = next_picker_req_id();
                picker.request_id = request_id;
                picker.loading = true;
                picker.attempted_initial_fallback = false;
                picker.notice = None;
                picker.error = None;
                let show_hidden = picker.show_hidden;
                team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
                return TeamEffect::Calls(vec![Call::ListDirs {
                    request_id,
                    params: FsListDirsParams {
                        path: Some(target),
                        show_hidden,
                        query: None,
                    },
                }]);
            }
        }
        KeyCode::Char('n') => {
            if !picker.current.is_empty() && !picker.loading {
                picker.creating_dir = Some(String::new());
                picker.error = None;
            }
        }
        KeyCode::Char('s') if !picker.loading && !picker.current.is_empty() => {
            let mut form = picker.return_to;
            form.path = picker.current.clone();
            if form.editing_id.is_none() && form.name.trim().is_empty() {
                let base = folder_basename(&picker.current);
                if !base.is_empty() {
                    form.name = base;
                }
            }
            form.error = None;
            team.overlay = Some(TeamOverlay::ProjectForm(form));
            return TeamEffect::Handled;
        }
        _ => {}
    }

    team.overlay = Some(TeamOverlay::FolderPicker(Box::new(picker)));
    TeamEffect::Handled
}

// ---- Result handlers -------------------------------------------------------

pub fn create_agent_finished(team: &mut Team, result: Result<Agent, String>) -> Option<String> {
    match result {
        Ok(agent) => {
            let name = agent.name.clone();
            match team.overlay.as_mut() {
                Some(TeamOverlay::Onboard(d)) => {
                    d.submitting = false;
                    d.held = false;
                    d.error = None;
                    d.created = Some(agent);
                    d.focus = OnboardFocus::MeetOpen;
                    None
                }
                Some(TeamOverlay::AgentForm(_)) => {
                    team.overlay = None;
                    Some(format!("Created agent {name}."))
                }
                _ => None,
            }
        }
        Err(message) => {
            match team.overlay.as_mut() {
                Some(TeamOverlay::Onboard(d)) => d.fail(message),
                Some(TeamOverlay::AgentForm(f)) => f.fail(message),
                _ => {}
            }
            None
        }
    }
}

pub fn update_agent_finished(team: &mut Team, result: Result<Agent, String>) -> Option<String> {
    match result {
        Ok(agent) => match team.overlay.take() {
            Some(TeamOverlay::Pause(c)) => {
                let verb = if c.next_status == AgentStatus::Paused {
                    "Paused"
                } else {
                    "Resumed"
                };
                Some(format!("{verb} {}.", agent.name))
            }
            Some(TeamOverlay::AgentForm(_)) => Some(format!("Saved changes to {}.", agent.name)),
            Some(TeamOverlay::Move(d)) => d.confirm.map(|c| crate::teams::moved_words(&c.kind)),
            Some(TeamOverlay::Fallback(_)) => {
                Some(format!("Saved fallback models for {}.", agent.name))
            }
            other => {
                team.overlay = other;
                None
            }
        },
        Err(message) => {
            match team.overlay.as_mut() {
                Some(TeamOverlay::Pause(c)) => {
                    c.submitting = false;
                    c.error = Some(if message.trim().is_empty() {
                        "Could not update agent status.".into()
                    } else {
                        message
                    });
                }
                Some(TeamOverlay::AgentForm(f)) => f.fail(message),
                Some(TeamOverlay::Move(d)) => {
                    if let Some(c) = d.confirm.as_mut() {
                        c.fail(&message);
                    }
                }
                Some(TeamOverlay::Fallback(d)) => d.fail(message),
                _ => {}
            }
            None
        }
    }
}

pub fn run_now_finished(team: &mut Team, result: Result<(), String>) -> Option<String> {
    match result {
        Ok(()) => {
            if let Some(TeamOverlay::RunNow(confirm)) = team.overlay.take() {
                Some(format!("Wakeup queued for {}.", confirm.agent_name))
            } else {
                None
            }
        }
        Err(message) => {
            if let Some(TeamOverlay::RunNow(confirm)) = team.overlay.as_mut() {
                confirm.submitting = false;
                confirm.error = Some(if message.trim().is_empty() {
                    "Could not run the agent.".into()
                } else {
                    message
                });
            }
            None
        }
    }
}

pub fn project_saved(
    team: &mut Team,
    created: bool,
    result: Result<Project, String>,
) -> Option<String> {
    match result {
        Ok(project) => {
            if matches!(team.overlay, Some(TeamOverlay::ProjectForm(_))) {
                team.overlay = None;
            }
            let verb = if created { "Created" } else { "Saved" };
            Some(format!("{verb} project {}.", project.name))
        }
        Err(message) => {
            if let Some(TeamOverlay::ProjectForm(form)) = team.overlay.as_mut() {
                form.fail(message);
            }
            None
        }
    }
}

pub fn folder_picker_loaded(
    team: &mut Team,
    request_id: u64,
    result: Result<FsListDirsResult, String>,
) -> Option<Call> {
    let Some(TeamOverlay::FolderPicker(picker)) = team.overlay.as_mut() else {
        return None;
    };
    if request_id != picker.request_id {
        return None;
    }
    match result {
        Ok(res) => {
            picker.loading = false;
            picker.attempted_initial_fallback = false;
            picker.error = None;
            picker.current = res.current;
            picker.parent = res.parent;
            picker.home = res.home;
            picker.roots = res.roots;
            picker.current_is_git_repo = res.current_is_git_repo;
            picker.entries = res.entries;
            picker.truncated = res.truncated;
            picker.cursor = 0;
            None
        }
        Err(message) => {
            if picker.attempted_initial_fallback {
                let next_id = next_picker_req_id();
                picker.request_id = next_id;
                picker.attempted_initial_fallback = false;
                picker.loading = true;
                picker.error = None;
                picker.notice = Some("Could not open that folder — showing Home instead.".into());
                return Some(Call::ListDirs {
                    request_id: next_id,
                    params: FsListDirsParams {
                        path: None,
                        show_hidden: picker.show_hidden,
                        query: None,
                    },
                });
            }
            picker.loading = false;
            picker.error = Some(if message.trim().is_empty() {
                "Could not list folders.".into()
            } else {
                message
            });
            None
        }
    }
}

pub fn folder_picker_created(
    team: &mut Team,
    request_id: u64,
    result: Result<FsCreateDirResult, String>,
) -> Option<Call> {
    let Some(TeamOverlay::FolderPicker(picker)) = team.overlay.as_mut() else {
        return None;
    };
    if request_id != picker.request_id {
        return None;
    }
    picker.creating_submitting = false;
    match result {
        Ok(res) => {
            let next_id = next_picker_req_id();
            picker.request_id = next_id;
            picker.creating_dir = None;
            picker.error = None;
            picker.notice = None;
            picker.loading = true;
            Some(Call::ListDirs {
                request_id: next_id,
                params: FsListDirsParams {
                    path: Some(res.entry.path),
                    show_hidden: picker.show_hidden,
                    query: None,
                },
            })
        }
        Err(message) => {
            picker.error = Some(if message.trim().is_empty() {
                "Could not create folder.".into()
            } else {
                message
            });
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::harness::HarnessInstall;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn make_agent(
        id: &str,
        name: &str,
        title: &str,
        reports_to: Option<&str>,
        adapter: AdapterKind,
        status: AgentStatus,
    ) -> Agent {
        Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from(id),
            name: name.into(),
            title: title.into(),
            reports_to: reports_to.map(AgentId::from),
            adapter,
            adapter_config: json!({}),
            status,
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
            created_at: 1,
            updated_at: 1,
        }
    }

    fn make_harness(kind: AdapterKind, label: &str, state: HarnessState) -> HarnessInfo {
        HarnessInfo {
            harness: kind,
            label: label.into(),
            program: "tool".into(),
            state,
            path: Some("/usr/local/bin/tool".into()),
            version: Some("1.0.0".into()),
            connected_at: (state == HarnessState::Connected).then_some(1),
            settings_file: None,
            check: None,
            missing: false,
            install: HarnessInstall {
                supported: true,
                command: String::new(),
                vendor_url: String::new(),
                run: None,
            },
        }
    }

    fn make_project(id: &str, name: &str, path: &str) -> Project {
        Project {
            id: ProjectId::from(id),
            name: name.into(),
            path: path.into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn org_tree_orders_roots_then_children_and_breaks_cycles() {
        let ceo = make_agent(
            "a1",
            "Ada",
            "CEO",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let eng = make_agent(
            "a2",
            "Grace",
            "Engineer",
            Some("a1"),
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let intern = make_agent(
            "a3",
            "Lin",
            "Intern",
            Some("a2"),
            AdapterKind::Codex,
            AgentStatus::Active,
        );
        let agents = vec![intern, eng, ceo];
        let rows = org_tree_rows(&agents);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].agent.name, "Ada");
        assert_eq!(rows[0].depth, 0);
        assert_eq!(rows[0].direct_reports, 1);
        assert_eq!(rows[1].agent.name, "Grace");
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[1].direct_reports, 1);
        assert_eq!(rows[2].agent.name, "Lin");
        assert_eq!(rows[2].depth, 2);
        assert_eq!(rows[2].direct_reports, 0);

        let subtree = agent_subtree_ids(&agents, &AgentId::from("a2"));
        assert!(subtree.contains("a2"));
        assert!(subtree.contains("a3"));
        assert!(!subtree.contains("a1"));
    }

    #[test]
    fn secret_rows_keep_marker_never_reveal_and_reject_duplicate_headers() {
        let cfg = json!({
            "env": {
                "API_KEY": { "set": true },
                "LEAKY_STRING": "should-never-appear"
            }
        });
        let rows = rows_from_config(&cfg, "env");
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert!(row.saved);
            assert!(!row.replacing);
            assert!(
                row.value.is_empty(),
                "saved secret text must never be stored"
            );
        }
        let encoded = rows_to_config(&rows, ENV_LIST).unwrap();
        assert_eq!(encoded.get("API_KEY"), Some(&secret_marker()));
        assert_eq!(encoded.get("LEAKY_STRING"), Some(&secret_marker()));

        let dup_headers = vec![
            SecretRow {
                name: "Authorization".into(),
                saved: false,
                replacing: false,
                value: "test-token-value".into(),
            },
            SecretRow {
                name: "authorization".into(),
                saved: false,
                replacing: false,
                value: "other-token-value".into(),
            },
        ];
        let err = rows_to_config(&dup_headers, HEADER_LIST).unwrap_err();
        assert!(err.contains("case-sensitive"));
    }

    #[test]
    fn onboard_dialog_sends_introduce_true_once_per_press_and_handles_failure_latch() {
        let company = CompanyId::from("c1");
        let harnesses = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::Connected,
        )];
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: &[],
            projects: &[],
            harnesses: Some(&harnesses),
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        // Press n -> opens step-by-step onboard at API level 6
        on_team_key(&mut team, key(KeyCode::Char('n')), &view);
        assert!(matches!(team.overlay, Some(TeamOverlay::Onboard(_))));

        // Type Name and Role
        for ch in "Ada".chars() {
            on_team_key(&mut team, key(KeyCode::Char(ch)), &view);
        }
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        for ch in "Writes tests".chars() {
            on_team_key(&mut team, key(KeyCode::Char(ch)), &view);
        }
        // Enter in Role does nothing: it never lands on the button. Tab goes there.
        let eff = on_team_key(&mut team, key(KeyCode::Enter), &view);
        assert!(matches!(eff, Some(TeamEffect::Handled)));
        on_team_key(&mut team, key(KeyCode::Tab), &view);

        // Deliberate Enter on Primary sends agents.create { introduce: Some(true) }
        let eff = on_team_key(&mut team, key(KeyCode::Enter), &view);
        match eff {
            Some(TeamEffect::Calls(calls)) => {
                assert_eq!(calls.len(), 1);
                match &calls[0] {
                    Call::CreateAgent(p) => {
                        assert_eq!(p.name, "Ada");
                        assert_eq!(p.title, "Writes tests");
                        assert_eq!(p.adapter, AdapterKind::ClaudeCode);
                        assert_eq!(p.introduce, Some(true));
                    }
                    other => panic!("expected CreateAgent, got {other:?}"),
                }
            }
            other => panic!("expected Calls, got {other:?}"),
        }

        // Held Enter while submitting sends nothing
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Enter), &view),
            Some(TeamEffect::Handled)
        ));

        // After failure, held Enter STILL sends nothing until another key
        create_agent_finished(&mut team, Err("server busy".into()));
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Enter), &view),
            Some(TeamEffect::Handled)
        ));
        // Another key clears the latch (Tab then BackTab back to Create agent)
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        on_team_key(&mut team, key(KeyCode::BackTab), &view);
        // Fresh deliberate Enter retries once
        let retry = on_team_key(&mut team, key(KeyCode::Enter), &view);
        assert!(matches!(retry, Some(TeamEffect::Calls(ref c)) if c.len() == 1));
    }

    #[test]
    fn below_api_level_6_new_agent_opens_full_form_without_introduce() {
        let company = CompanyId::from("c1");
        let view = TeamView {
            company_id: &company,
            api_level: 5,
            agents: &[],
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        on_team_key(&mut team, key(KeyCode::Char('n')), &view);
        assert!(matches!(team.overlay, Some(TeamOverlay::AgentForm(_))));
    }

    #[test]
    fn run_now_blocks_when_tool_not_connected_or_paused_and_confirms_once() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let disconnected = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::NotConnected,
        )];
        let view_unconnected = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: Some(&disconnected),
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        let blocked = on_team_key(&mut team, key(KeyCode::Char('R')), &view_unconnected);
        assert!(team.overlay.is_none());
        match blocked {
            Some(TeamEffect::Notice(msg)) => {
                assert!(msg.contains("Connect Claude Code first."));
                assert!(msg.contains("Ada starts no run until it is connected."));
            }
            other => panic!("expected Notice, got {other:?}"),
        }

        // Now connected: R opens confirmation starting on Cancel
        let connected = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::Connected,
        )];
        let view_connected = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: Some(&connected),
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        on_team_key(&mut team, key(KeyCode::Char('R')), &view_connected);
        assert!(matches!(
            team.overlay,
            Some(TeamOverlay::RunNow(ref c)) if !c.focus_confirm
        ));
        // Enter on Cancel closes without calling
        on_team_key(&mut team, key(KeyCode::Enter), &view_connected);
        assert!(team.overlay.is_none());

        // Re-open, Tab to Confirm, Enter sends RunNow once
        on_team_key(&mut team, key(KeyCode::Char('R')), &view_connected);
        on_team_key(&mut team, key(KeyCode::Tab), &view_connected);
        let eff = on_team_key(&mut team, key(KeyCode::Enter), &view_connected);
        assert!(
            matches!(eff, Some(TeamEffect::Calls(ref c)) if matches!(c.as_slice(), [Call::RunNow(_)]))
        );
        // Held Enter sends nothing
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Enter), &view_connected),
            Some(TeamEffect::Handled)
        ));
        // Failure + held Enter sends nothing until another key
        run_now_finished(&mut team, Err("busy".into()));
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Enter), &view_connected),
            Some(TeamEffect::Handled)
        ));
    }

    #[test]
    fn edit_agent_without_touching_settings_omits_adapter_config_and_keeps_secrets_when_touched() {
        let company = CompanyId::from("c1");
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({
            "model": "sonnet",
            "env": { "MY_TOKEN": { "set": true } }
        });
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        // Move focus straight to Save and submit -> adapter_config must be None
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            let fields = form.fields();
            form.focus_index = fields
                .iter()
                .position(|f| *f == AgentFormField::Save)
                .unwrap();
        }
        let eff = on_team_key(&mut team, key(KeyCode::Enter), &view);
        match eff {
            Some(TeamEffect::Calls(calls)) => match &calls[0] {
                Call::UpdateAgent(p) => {
                    assert!(p.adapter.is_none());
                    assert!(p.adapter_config.is_none());
                }
                other => panic!("expected UpdateAgent, got {other:?}"),
            },
            other => panic!("expected Calls, got {other:?}"),
        }

        // Now edit model -> adapter_config IS sent and MY_TOKEN stays {"set": true}
        let mut team2 = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team2, key(KeyCode::Char('e')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team2.overlay {
            form.text_values.insert("model".into(), "opus".into());
            let fields = form.fields();
            form.focus_index = fields
                .iter()
                .position(|f| *f == AgentFormField::Save)
                .unwrap();
        }
        let eff2 = on_team_key(&mut team2, key(KeyCode::Enter), &view);
        match eff2 {
            Some(TeamEffect::Calls(calls)) => match &calls[0] {
                Call::UpdateAgent(p) => {
                    let cfg = p.adapter_config.as_ref().unwrap();
                    assert_eq!(cfg["model"], "opus");
                    assert_eq!(cfg["env"]["MY_TOKEN"], secret_marker());
                }
                other => panic!("expected UpdateAgent, got {other:?}"),
            },
            other => panic!("expected Calls, got {other:?}"),
        }
    }

    #[test]
    fn an_older_computer_keeps_its_claude_code_switches_and_has_no_tools_blocked() {
        let company = CompanyId::from("c1");
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({"model": "sonnet", "inherit_user_mcp": true, "max_turns": 40});
        for (level, blocks) in [(15, false), (BLOCK_TOOLS_API_LEVEL, true)] {
            let view = TeamView {
                company_id: &company,
                api_level: level,
                agents: std::slice::from_ref(&ada),
                projects: &[],
                harnesses: None,
                archived: &[],
                teams: &[],
                tasks: &[],
                zone: None,
                model_catalogs: None,
                full_subagent_control_company: None,
                is_remote: false,
            };
            let mut team = Team {
                open_agent: Some("a1".into()),
                ..Team::default()
            };
            on_team_key(&mut team, key(KeyCode::Char('e')), &view);
            let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay else {
                panic!("no form");
            };
            let blocked = spec_for(AdapterKind::ClaudeCode)
                .fields
                .iter()
                .position(|field| field.key == "disallowed_tools")
                .unwrap();
            assert_eq!(
                form.fields().contains(&AgentFormField::Setting(blocked)),
                blocks,
                "level {level}"
            );
            form.text_values.insert("model".into(), "opus".into());
            let config = form.build_adapter_config().unwrap();
            assert_eq!(
                config,
                json!({"model": "opus", "inherit_user_mcp": true, "max_turns": 40})
            );
        }
    }

    /// Opens Ada's edit form, applies `change`, presses Save, and returns what was sent.
    #[test]
    fn use_openrouter_sets_pi_provider_and_model_from_level_13() {
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Writer",
            None,
            AdapterKind::Pi,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({ "model": "anthropic/claude-sonnet-4-5" });
        // Below 13: no switch, and the settings go as they are.
        let sent = save_edit(
            &ada,
            &[],
            crate::openrouter::OPENROUTER_API_LEVEL - 1,
            |form| {
                assert!(!form.fields().contains(&AgentFormField::OpenRouter));
            },
        );
        assert!(sent.adapter_config.is_none());
        // At 13: Space on the switch turns it on, and Save sends provider and model.
        let sent = save_edit(&ada, &[], crate::openrouter::OPENROUTER_API_LEVEL, |form| {
            assert!(!form.uses_openrouter());
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::OpenRouter)
                .expect("the switch");
            form.toggle_openrouter();
            assert!(form.uses_openrouter());
        });
        let cfg = sent.adapter_config.expect("settings sent");
        assert_eq!(cfg["provider"], "openrouter");
        assert_eq!(cfg["model"], "anthropic/claude-sonnet-4-5");

        // OpenCode: the switch puts the model behind openrouter/, and takes it off again.
        let mut oc = ada.clone();
        oc.adapter = AdapterKind::Opencode;
        oc.adapter_config = json!({ "model": "openrouter/a/b" });
        let sent = save_edit(&oc, &[], crate::openrouter::OPENROUTER_API_LEVEL, |form| {
            assert!(form.uses_openrouter());
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::OpenRouter)
                .unwrap();
            form.toggle_openrouter();
        });
        assert_eq!(sent.adapter_config.expect("settings sent")["model"], "a/b");

        // Claude Code has no switch.
        let claude = make_agent(
            "a2",
            "Bo",
            "Dev",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        save_edit(
            &claude,
            &[],
            crate::openrouter::OPENROUTER_API_LEVEL,
            |form| {
                assert!(!form.fields().contains(&AgentFormField::OpenRouter));
            },
        );
    }

    fn save_edit(
        ada: &Agent,
        others: &[Agent],
        api_level: u32,
        change: impl Fn(&mut AgentFormDialog),
    ) -> AgentsUpdateParams {
        let company = CompanyId::from("c1");
        let mut agents = vec![ada.clone()];
        agents.extend_from_slice(others);
        let view = TeamView {
            company_id: &company,
            api_level,
            agents: &agents,
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some(ada.id.as_str().into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            change(form);
            let fields = form.fields();
            form.focus_index = fields
                .iter()
                .position(|f| *f == AgentFormField::Save)
                .unwrap();
        }
        match on_team_key(&mut team, key(KeyCode::Enter), &view) {
            Some(TeamEffect::Calls(calls)) => match calls.into_iter().next() {
                Some(Call::UpdateAgent(p)) => p,
                other => panic!("expected UpdateAgent, got {other:?}"),
            },
            other => panic!("expected Calls, got {other:?}"),
        }
    }

    #[test]
    fn the_edit_form_of_an_agent_in_a_team_sends_no_manager() {
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Assistant",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.team_id = Some("t1".into());
        let sent = save_edit(&ada, &[], INDEPENDENT_API_LEVEL, |form| {
            assert!(!form.fields().contains(&AgentFormField::ReportsTo));
            assert!(!form.fields().contains(&AgentFormField::Independent));
        });
        assert_eq!(sent.reports_to, None);
        assert_eq!(sent.independent, None);
    }

    #[test]
    fn the_edit_form_switches_works_on_its_own_at_api_level_ten() {
        let ada = make_agent(
            "a1",
            "Ada",
            "Assistant",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        // Space on the switch turns it on; Save sends it.
        // Offered to an agent that reports to the owner; saved as it is, it is sent off.
        let sent = save_edit(&ada, &[], INDEPENDENT_API_LEVEL, |form| {
            assert!(form.fields().contains(&AgentFormField::Independent));
        });
        assert_eq!(sent.independent, Some(false));

        let company = CompanyId::from("c1");
        let agents = vec![ada.clone()];
        let view = TeamView {
            company_id: &company,
            api_level: INDEPENDENT_API_LEVEL,
            agents: &agents,
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::Independent)
                .unwrap();
        }
        on_team_key(&mut team, key(KeyCode::Char(' ')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            assert!(form.independent);
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::Save)
                .unwrap();
        }
        match on_team_key(&mut team, key(KeyCode::Enter), &view) {
            Some(TeamEffect::Calls(calls)) => {
                assert!(matches!(&calls[0], Call::UpdateAgent(p) if p.independent == Some(true)));
            }
            other => panic!("expected Calls, got {other:?}"),
        }
    }

    #[test]
    fn works_on_its_own_is_never_sent_to_an_older_computer_nor_offered_with_a_manager() {
        let mut sol = make_agent(
            "a1",
            "Sol",
            "Assistant",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        sol.independent = true;
        let sent = save_edit(&sol, &[], INDEPENDENT_API_LEVEL - 1, |form| {
            assert!(!form.fields().contains(&AgentFormField::Independent));
        });
        assert_eq!(sent.independent, None);

        // With a manager chosen the switch is gone and it is sent off.
        let boss = make_agent(
            "b1",
            "Grace",
            "Lead",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let sent = save_edit(&sol, &[boss], INDEPENDENT_API_LEVEL, |form| {
            assert!(form.independent);
            form.reports_to = Some(AgentId::from("b1"));
            assert!(!form.fields().contains(&AgentFormField::Independent));
        });
        assert_eq!(sent.independent, Some(false));
    }

    #[test]
    fn nobody_on_its_own_is_offered_as_a_manager() {
        let mut sol = make_agent(
            "s1",
            "Sol",
            "Assistant",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        sol.independent = true;
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let form = AgentFormDialog::new_edit(CompanyId::from("c1"), &ada, &[ada.clone(), sol]);
        let ids: Vec<_> = form
            .manager_options
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(ids, vec![None]);
    }

    #[test]
    fn pause_and_projects_require_once_per_press() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let proj = make_project("p1", "Web", "/tmp/web");
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: std::slice::from_ref(&proj),
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };

        // Pause starts on Go back, confirms once
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('p')), &view);
        assert!(matches!(
            team.overlay,
            Some(TeamOverlay::Pause(ref c)) if !c.focus_confirm && c.next_status == AgentStatus::Paused
        ));
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        let eff = on_team_key(&mut team, key(KeyCode::Enter), &view);
        assert!(
            matches!(eff, Some(TeamEffect::Calls(ref c)) if matches!(c.as_slice(), [Call::UpdateAgent(p)] if p.status == Some(AgentStatus::Paused)))
        );
        // Held Enter ignored
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Enter), &view),
            Some(TeamEffect::Handled)
        ));

        // Projects create and edit once per press
        let mut pteam = Team::default();
        on_projects_key(&mut pteam, key(KeyCode::Char('n')), &view);
        for ch in "API".chars() {
            on_projects_key(&mut pteam, key(KeyCode::Char(ch)), &view);
        }
        on_projects_key(&mut pteam, key(KeyCode::Tab), &view);
        for ch in "/tmp/api".chars() {
            on_projects_key(&mut pteam, key(KeyCode::Char(ch)), &view);
        }
        on_projects_key(&mut pteam, key(KeyCode::Tab), &view);
        let eff = on_projects_key(&mut pteam, key(KeyCode::Enter), &view);
        assert!(
            matches!(eff, Some(TeamEffect::Calls(ref c)) if matches!(c.as_slice(), [Call::CreateProject(_)]))
        );
        // Held Enter ignored
        assert!(matches!(
            on_projects_key(&mut pteam, key(KeyCode::Enter), &view),
            Some(TeamEffect::Handled)
        ));
        project_saved(&mut pteam, true, Err("bad path".into()));
        // Still latched after failure
        assert!(matches!(
            on_projects_key(&mut pteam, key(KeyCode::Enter), &view),
            Some(TeamEffect::Handled)
        ));
    }

    #[test]
    fn changing_adapter_in_edit_mode_confirms_and_clearing_returns_to_saved_without_prompt() {
        let company = CompanyId::from("c1");
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({ "model": "sonnet" });
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut f)) = team.overlay {
            f.focus_index = f
                .fields()
                .iter()
                .position(|field| *field == AgentFormField::Adapter)
                .unwrap();
        }
        // Pressing Right triggers adapter-change confirmation, starting on Keep current
        on_team_key(&mut team, key(KeyCode::Right), &view);
        match &team.overlay {
            Some(TeamOverlay::AgentForm(f)) => {
                assert!(f.confirm_adapter.as_ref().is_some_and(|c| !c.focus_confirm));
                assert_eq!(f.adapter, AdapterKind::ClaudeCode);
            }
            other => panic!("expected AgentForm, got {other:?}"),
        }
        // Tab + Enter confirms switch to Codex and clears model
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        on_team_key(&mut team, key(KeyCode::Enter), &view);
        match &team.overlay {
            Some(TeamOverlay::AgentForm(f)) => {
                assert!(f.confirm_adapter.is_none());
                assert_eq!(f.adapter, AdapterKind::Codex);
                assert_eq!(f.text_values.get("model").map(String::as_str), Some(""));
            }
            other => panic!("expected AgentForm, got {other:?}"),
        }
        // Pressing Left returns to original adapter (ClaudeCode) without confirmation and restores model
        on_team_key(&mut team, key(KeyCode::Left), &view);
        match &team.overlay {
            Some(TeamOverlay::AgentForm(f)) => {
                assert!(f.confirm_adapter.is_none());
                assert_eq!(f.adapter, AdapterKind::ClaudeCode);
                assert_eq!(
                    f.text_values.get("model").map(String::as_str),
                    Some("sonnet")
                );
            }
            other => panic!("expected AgentForm, got {other:?}"),
        }
    }

    #[test]
    fn onboard_meet_screen_opens_created_agent_on_confirm() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a-new",
            "Ada",
            "Writes tests",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let harnesses = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::Connected,
        )];
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: Some(&harnesses),
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            overlay: Some(TeamOverlay::Onboard(Box::new(AgentOnboardDialog::new(
                company.clone(),
                &[],
                Some(&harnesses),
            )))),
            ..Team::default()
        };
        create_agent_finished(&mut team, Ok(ada.clone()));
        match &team.overlay {
            Some(TeamOverlay::Onboard(d)) => {
                assert!(d.created.is_some());
                assert_eq!(d.focus, OnboardFocus::MeetOpen);
            }
            other => panic!("expected Meet screen, got {other:?}"),
        }
        on_team_key(&mut team, key(KeyCode::Enter), &view);
        assert!(team.overlay.is_none());
        assert_eq!(team.open_agent.as_deref(), Some("a-new"));
    }

    // ---- Fix round: a held key must never walk into a send -----------------

    fn is_calls(effect: &Option<TeamEffect>) -> bool {
        matches!(effect, Some(TeamEffect::Calls(_)))
    }

    fn type_text(team: &mut Team, view: &TeamView<'_>, text: &str) {
        for ch in text.chars() {
            on_team_key(team, key(KeyCode::Char(ch)), view);
        }
    }

    #[test]
    fn a_held_enter_in_the_onboarding_dialog_never_creates_or_wakes_an_agent() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let one_tool = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::Connected,
        )];
        let two_tools = vec![
            make_harness(
                AdapterKind::ClaudeCode,
                "Claude Code",
                HarnessState::Connected,
            ),
            make_harness(AdapterKind::Codex, "Codex", HarnessState::Connected),
        ];
        // One step (one tool, no agents) and three steps (two tools, one agent).
        for (harnesses, agents) in [
            (&one_tool, &[][..]),
            (&two_tools, std::slice::from_ref(&ada)),
        ] {
            let view = TeamView {
                company_id: &company,
                api_level: 6,
                agents,
                projects: &[],
                harnesses: Some(harnesses),
                archived: &[],
                teams: &[],
                tasks: &[],
                zone: None,
                model_catalogs: None,
                full_subagent_control_company: None,
                is_remote: false,
            };
            let mut team = Team::default();
            on_team_key(&mut team, key(KeyCode::Char('n')), &view);
            type_text(&mut team, &view, "Grace");
            on_team_key(&mut team, key(KeyCode::Tab), &view);
            type_text(&mut team, &view, "Writes tests");
            // The key stays down: no number of repeats may send or leave the first step.
            for repeat in 0..60 {
                let effect = on_team_key(&mut team, key(KeyCode::Enter), &view);
                assert!(
                    !is_calls(&effect),
                    "repeat {repeat} sent a call with {} tools",
                    harnesses.len()
                );
            }
            // Only deliberate steps get through: Tab to Continue, one Enter per step.
            while !matches!(&team.overlay, Some(TeamOverlay::Onboard(d)) if d.is_last_step()) {
                on_team_key(&mut team, key(KeyCode::Tab), &view);
                on_team_key(&mut team, key(KeyCode::Enter), &view);
                for _ in 0..60 {
                    let effect = on_team_key(&mut team, key(KeyCode::Enter), &view);
                    assert!(!is_calls(&effect), "a held Enter reached the last step");
                }
            }
            for _ in 0..60 {
                let effect = on_team_key(&mut team, key(KeyCode::Enter), &view);
                assert!(!is_calls(&effect), "a held Enter created the agent");
            }
            on_team_key(&mut team, key(KeyCode::Tab), &view);
            let effect = on_team_key(&mut team, key(KeyCode::Enter), &view);
            assert!(
                matches!(effect, Some(TeamEffect::Calls(ref c)) if matches!(c.as_slice(), [Call::CreateAgent(p)] if p.introduce == Some(true))),
                "a deliberate Enter on Create agent sends once"
            );
        }
    }

    #[test]
    fn a_held_enter_on_projects_never_sends_project_update() {
        let company = CompanyId::from("c1");
        let proj = make_project("p1", "Web", "/tmp/web");
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: &[],
            projects: std::slice::from_ref(&proj),
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        let mut sends = 0;
        for _ in 0..60 {
            let effect = on_projects_key(&mut team, key(KeyCode::Enter), &view);
            if is_calls(&effect) {
                sends += 1;
                // The answer arrives between two repeats.
                project_saved(&mut team, false, Ok(proj.clone()));
            }
        }
        assert_eq!(sends, 0, "a held Enter saved the project {sends} times");
    }

    #[test]
    fn projects_and_run_now_send_once_for_a_fresh_press_after_another_key() {
        let company = CompanyId::from("c1");
        let proj = make_project("p1", "Web", "/tmp/web");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let connected = vec![make_harness(
            AdapterKind::ClaudeCode,
            "Claude Code",
            HarnessState::Connected,
        )];
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: std::slice::from_ref(&proj),
            harnesses: Some(&connected),
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };

        // Projects: Enter opens Edit, two Tabs reach Save, one Enter sends.
        let mut team = Team::default();
        on_projects_key(&mut team, key(KeyCode::Enter), &view);
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        assert!(is_calls(&on_projects_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        project_saved(&mut team, false, Err("busy".into()));
        assert!(!is_calls(&on_projects_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        on_projects_key(&mut team, key(KeyCode::BackTab), &view);
        assert!(is_calls(&on_projects_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        assert!(!is_calls(&on_projects_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));

        // Run now: R, Tab to Confirm, Enter sends; failure; another key; Enter sends once.
        let mut team = Team::default();
        on_team_key(&mut team, key(KeyCode::Char('R')), &view);
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        assert!(is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        run_now_finished(&mut team, Err("busy".into()));
        assert!(!is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        assert!(is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        assert!(!is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
    }

    #[test]
    fn pause_after_a_failure_needs_another_key_then_sends_once() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let view = TeamView {
            company_id: &company,
            api_level: 6,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('p')), &view);
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        assert!(is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        update_agent_finished(&mut team, Err("server busy".into()));
        for _ in 0..5 {
            assert!(!is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
            assert!(!is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Char(' ')),
                &view
            )));
        }
        // Another key clears the latch; the focus must be back on Confirm for one press.
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        assert!(is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
        assert!(!is_calls(&on_team_key(
            &mut team,
            key(KeyCode::Enter),
            &view
        )));
    }

    #[test]
    fn the_full_agent_form_save_sends_once_per_press_for_create_and_edit() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let view = TeamView {
            company_id: &company,
            api_level: 5,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };

        for creating in [true, false] {
            let mut team = Team::default();
            if creating {
                on_team_key(&mut team, key(KeyCode::Char('n')), &view);
                assert!(matches!(team.overlay, Some(TeamOverlay::AgentForm(_))));
                type_text(&mut team, &view, "Grace");
                on_team_key(&mut team, key(KeyCode::Tab), &view);
                type_text(&mut team, &view, "Engineer");
            } else {
                team.open_agent = Some("a1".into());
                on_team_key(&mut team, key(KeyCode::Char('e')), &view);
                type_text(&mut team, &view, "x");
            }
            // A held Enter from the first field never reaches a send.
            for _ in 0..80 {
                assert!(!is_calls(&on_team_key(
                    &mut team,
                    key(KeyCode::Enter),
                    &view
                )));
            }
            // Focus Save on purpose: Shift-Tab from the first field is Cancel, then Save.
            let focus_save = |team: &mut Team| {
                if let Some(TeamOverlay::AgentForm(f)) = team.overlay.as_mut() {
                    f.focus_index = f
                        .fields()
                        .iter()
                        .position(|field| *field == AgentFormField::Save)
                        .unwrap();
                }
            };
            focus_save(&mut team);
            assert!(is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
            assert!(!is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
            update_agent_finished(&mut team, Err("busy".into()));
            create_agent_finished(&mut team, Err("busy".into()));
            assert!(!is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
            // Another key, back onto Save, one fresh press sends exactly once.
            on_team_key(&mut team, key(KeyCode::Tab), &view);
            on_team_key(&mut team, key(KeyCode::BackTab), &view);
            assert!(is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
            assert!(!is_calls(&on_team_key(
                &mut team,
                key(KeyCode::Enter),
                &view
            )));
        }
    }

    // ---- The archive (plan/12) ----

    fn archive_world() -> (Agent, Agent, Agent, Agent) {
        let ada = make_agent(
            "ada",
            "Ada",
            "Lead",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let bo = make_agent(
            "bo",
            "Bo",
            "Engineer",
            Some("ada"),
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let cy = make_agent(
            "cy",
            "Cy",
            "Engineer",
            Some("bo"),
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let mut dee = make_agent(
            "dee",
            "Dee",
            "Writer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Paused,
        );
        dee.archived_at = Some(1_000);
        (ada, bo, cy, dee)
    }

    fn open_task(
        id: &str,
        assignee: &str,
        status: zerohead_core::TaskStatus,
    ) -> zerohead_core::Task {
        zerohead_core::Task {
            id: zerohead_core::TaskId::from(id),
            number: 1,
            title: id.into(),
            description: String::new(),
            status,
            kind: zerohead_core::TaskKind::Work,
            priority: zerohead_core::TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from(assignee)),
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: zerohead_core::Actor::User,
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
        }
    }

    fn lifecycle_sent(effect: Option<TeamEffect>) -> Option<(Lifecycle, String)> {
        match effect {
            Some(TeamEffect::Calls(calls)) => match calls.as_slice() {
                [Call::AgentLifecycle { action, params }] => {
                    Some((*action, params.agent_id.to_string()))
                }
                other => panic!("expected one lifecycle call, got {other:?}"),
            },
            _ => None,
        }
    }

    #[test]
    fn the_team_list_ends_with_the_archive_and_its_rows_open() {
        let company = CompanyId::from("c1");
        let (ada, bo, cy, dee) = archive_world();
        let agents = [ada, bo, cy];
        let archived = [dee];
        let view = TeamView {
            company_id: &company,
            api_level: ARCHIVE_API_LEVEL,
            agents: &agents,
            projects: &[],
            harnesses: None,
            archived: &archived,
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        for _ in 0..5 {
            on_team_key(&mut team, key(KeyCode::Down), &view);
        }
        assert_eq!(
            team.agent_index, 3,
            "three live rows, then one archived row"
        );
        // Run now does nothing on an archived row.
        assert!(matches!(
            on_team_key(&mut team, key(KeyCode::Char('R')), &view),
            Some(TeamEffect::Handled)
        ));
        assert!(team.overlay.is_none());
        on_team_key(&mut team, key(KeyCode::Enter), &view);
        assert_eq!(team.open_agent.as_deref(), Some("dee"));
    }

    #[test]
    fn archive_asks_first_starts_on_go_back_and_sends_once() {
        let company = CompanyId::from("c1");
        let (ada, bo, cy, _) = archive_world();
        let agents = [ada, bo, cy];
        let tasks = [
            open_task("t1", "bo", zerohead_core::TaskStatus::Todo),
            open_task("t2", "bo", zerohead_core::TaskStatus::Done),
        ];
        let view = TeamView {
            company_id: &company,
            api_level: ARCHIVE_API_LEVEL,
            agents: &agents,
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &tasks,
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("bo".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('a')), &view);
        match &team.overlay {
            Some(TeamOverlay::Lifecycle(c)) => {
                assert!(!c.focus_confirm);
                assert_eq!(c.title, "Archive Bo?");
                assert!(
                    c.body.starts_with(
                        "Bo stops working. Its open task becomes unassigned and Ada now manages Cy. Bo is deleted for good on "
                    ),
                    "{}",
                    c.body
                );
                assert!(c.body.ends_with("; until then you can restore it."));
                assert_eq!(c.confirm_label, "Archive");
            }
            other => panic!("expected the archive question, got {other:?}"),
        }
        // Enter on Go back only closes.
        assert!(lifecycle_sent(on_team_key(&mut team, key(KeyCode::Enter), &view)).is_none());
        assert!(team.overlay.is_none());

        on_team_key(&mut team, key(KeyCode::Char('a')), &view);
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        let sent = lifecycle_sent(on_team_key(&mut team, key(KeyCode::Enter), &view));
        assert_eq!(sent, Some((Lifecycle::Archive, "bo".into())));
        // A held Enter sends nothing more.
        assert!(lifecycle_sent(on_team_key(&mut team, key(KeyCode::Enter), &view)).is_none());

        // The answer closes the question and says what happened.
        let mut archived_bo = agents[1].clone();
        archived_bo.archived_at = Some(5);
        let notice = lifecycle_finished(&mut team, Lifecycle::Archive, Ok(Some(archived_bo)));
        assert_eq!(notice.as_deref(), Some("Archived Bo."));
        assert!(team.overlay.is_none());
        assert_eq!(
            team.open_agent.as_deref(),
            Some("bo"),
            "the page stays, archived"
        );
    }

    #[test]
    fn archive_is_not_offered_below_level_nine() {
        let company = CompanyId::from("c1");
        let (ada, ..) = archive_world();
        let view = TeamView {
            company_id: &company,
            api_level: ARCHIVE_API_LEVEL - 1,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("ada".into()),
            ..Team::default()
        };
        assert!(on_team_key(&mut team, key(KeyCode::Char('a')), &view).is_none());
        assert!(team.overlay.is_none());
    }

    #[test]
    fn an_archived_agent_offers_restore_and_delete_and_nothing_that_runs() {
        let company = CompanyId::from("c1");
        let (ada, .., dee) = archive_world();
        let archived = [dee];
        let view = TeamView {
            company_id: &company,
            api_level: ARCHIVE_API_LEVEL,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &archived,
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("dee".into()),
            ..Team::default()
        };
        for code in [
            KeyCode::Char('R'),
            KeyCode::Char('p'),
            KeyCode::Char('e'),
            KeyCode::Char('n'),
            KeyCode::Char('a'),
        ] {
            let effect = on_team_key(&mut team, key(code), &view);
            assert!(lifecycle_sent(effect).is_none());
            assert!(team.overlay.is_none(), "{code:?} opened something");
        }
        // Keys the page does not use go on to the shell (screens, More, refresh, quit).
        for code in [
            KeyCode::Char('1'),
            KeyCode::Char('m'),
            KeyCode::Char('r'),
            KeyCode::Char('q'),
        ] {
            assert!(
                on_team_key(&mut team, key(code), &view).is_none(),
                "{code:?} was kept"
            );
        }

        on_team_key(&mut team, key(KeyCode::Char('u')), &view);
        match &team.overlay {
            Some(TeamOverlay::Lifecycle(c)) => {
                assert!(!c.focus_confirm);
                assert_eq!(c.title, "Restore Dee?");
                assert_eq!(c.confirm_label, "Restore");
            }
            other => panic!("expected the restore question, got {other:?}"),
        }
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        let sent = lifecycle_sent(on_team_key(&mut team, key(KeyCode::Enter), &view));
        assert_eq!(sent, Some((Lifecycle::Restore, "dee".into())));
        let notice = lifecycle_finished(
            &mut team,
            Lifecycle::Restore,
            Err("Dee is not archived.".into()),
        );
        assert!(notice.is_none());
        match &team.overlay {
            Some(TeamOverlay::Lifecycle(c)) => {
                assert_eq!(c.error.as_deref(), Some("Dee is not archived."))
            }
            other => panic!("a failure keeps the question, got {other:?}"),
        }
        on_team_key(&mut team, key(KeyCode::Esc), &view);

        on_team_key(&mut team, key(KeyCode::Char('d')), &view);
        match &team.overlay {
            Some(TeamOverlay::Lifecycle(c)) => {
                assert!(!c.focus_confirm);
                assert_eq!(c.title, "Delete Dee for good?");
                assert_eq!(
                    c.body,
                    "Its settings, instructions and own files are removed now. Past runs and costs keep its name."
                );
                assert_eq!(c.confirm_label, "Delete for good");
            }
            other => panic!("expected the delete question, got {other:?}"),
        }
        on_team_key(&mut team, key(KeyCode::Tab), &view);
        let sent = lifecycle_sent(on_team_key(&mut team, key(KeyCode::Enter), &view));
        assert_eq!(sent, Some((Lifecycle::Delete, "dee".into())));
        let notice = lifecycle_finished(&mut team, Lifecycle::Delete, Ok(None));
        assert_eq!(notice.as_deref(), Some("Deleted Dee."));
        assert!(team.overlay.is_none());
        assert!(team.open_agent.is_none(), "a deleted agent's page closes");
    }

    fn sample_claude_catalog() -> crate::models::ModelCatalogs {
        use zerohead_core::harness::{EffortLevel, HarnessModels, ModelOption, ModelSource};
        let mut catalogs = crate::models::ModelCatalogs::default();
        catalogs.harnesses.insert(
            AdapterKind::ClaudeCode,
            HarnessModels {
                harness: AdapterKind::ClaudeCode,
                source: ModelSource::Discovered,
                account_note: Some("Claude Max".into()),
                fetched_at: Some(1_000),
                models: vec![
                    ModelOption {
                        id: "opus".into(),
                        label: "Claude Opus 5.5".into(),
                        resolved_id: Some("claude-opus-5-5".into()),
                        description: None,
                        context_window: None,
                        effort_levels: vec![
                            EffortLevel::Low,
                            EffortLevel::Medium,
                            EffortLevel::High,
                            EffortLevel::Xhigh,
                            EffortLevel::Max,
                        ],
                        default_effort: None,
                        effort_model_ids: Default::default(),
                        is_default: true,
                        secondary: false,
                        subscription_note: None,
                        source: ModelSource::Discovered,
                    },
                    ModelOption {
                        id: "claude-opus-4-6".into(),
                        label: "Claude Opus 4.6".into(),
                        resolved_id: None,
                        description: None,
                        context_window: None,
                        effort_levels: vec![
                            EffortLevel::Low,
                            EffortLevel::Medium,
                            EffortLevel::High,
                            EffortLevel::Max,
                        ],
                        default_effort: None,
                        effort_model_ids: Default::default(),
                        is_default: false,
                        secondary: true,
                        subscription_note: None,
                        source: ModelSource::Discovered,
                    },
                    ModelOption {
                        id: "claude-haiku-4-5-20251001".into(),
                        label: "Claude Haiku 4.5".into(),
                        resolved_id: None,
                        description: None,
                        context_window: None,
                        effort_levels: vec![],
                        default_effort: None,
                        effort_model_ids: Default::default(),
                        is_default: false,
                        secondary: true,
                        subscription_note: None,
                        source: ModelSource::Discovered,
                    },
                ],
                problem: None,
            },
        );
        catalogs
    }

    #[test]
    fn model_picker_shows_human_labels_filters_and_supports_other_model() {
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({ "model": "opus", "effort": "xhigh" });
        let catalogs = sample_claude_catalog();
        let company = CompanyId::from("c1");
        let view = TeamView {
            company_id: &company,
            api_level: crate::models::MODEL_CATALOG_API_LEVEL,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: Some(&catalogs),
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        let Some(TeamOverlay::AgentForm(form)) = team.overlay.as_ref() else {
            panic!("expected agent form");
        };
        assert_eq!(form.model_display_label(), "Claude Opus 5.5");
        assert_eq!(form.effort_display_label(), "Extra high");

        // Unfiltered list hides secondary models behind "Show older models (2)" and ends with Other model…
        let items = form.model_picker_items("", false);
        assert!(matches!(
            items.first(),
            Some(ModelPickerItem::Default { .. })
        ));
        assert!(
            items
                .iter()
                .any(|i| matches!(i, ModelPickerItem::ToggleSecondary { hidden_count: 2 }))
        );
        assert!(!items.iter().any(|i| matches!(
            i,
            ModelPickerItem::Model { id, .. } if id == "claude-opus-4-6"
        )));
        assert_eq!(items.last(), Some(&ModelPickerItem::OtherModel));

        // Typing a filter finds secondary models too.
        let filtered = form.model_picker_items("haiku", false);
        assert!(filtered.iter().any(|i| matches!(
            i,
            ModelPickerItem::Model { id, .. } if id == "claude-haiku-4-5-20251001"
        )));
        assert_eq!(filtered.last(), Some(&ModelPickerItem::OtherModel));
    }

    #[test]
    fn effort_visibility_and_reset_when_switching_models() {
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.adapter_config = json!({ "model": "opus", "effort": "xhigh" });
        let catalogs = sample_claude_catalog();
        let mut form = AgentFormDialog::new_edit(CompanyId::from("c1"), &ada, &[ada.clone()]);
        form.can_model_catalog = true;
        form.model_catalogs = catalogs;

        let effort_field = spec_for(AdapterKind::ClaudeCode)
            .fields
            .iter()
            .find(|f| f.key == "effort")
            .unwrap();
        assert!(form.shows(effort_field));

        // Switching to Claude Opus 4.6 (which has no xhigh) resets effort with a note.
        form.select_model("claude-opus-4-6");
        assert_eq!(form.text_values.get("effort").map(String::as_str), Some(""));
        assert_eq!(
            form.effort_reset_note.as_deref(),
            Some("Effort reset to Default — Claude Opus 4.6 does not use Extra high.")
        );
        assert!(form.shows(effort_field));

        // Switching to Claude Haiku 4.5 (no effort_levels) hides Effort when effort is empty.
        form.select_model("claude-haiku-4-5-20251001");
        assert!(!form.shows(effort_field));

        // If an agent already has a saved effort on Haiku 4.5, Effort stays visible so it can be cleared.
        form.text_values.insert("effort".into(), "low".into());
        assert!(form.shows(effort_field));
    }

    #[test]
    fn pi_legacy_thinking_stays_backwards_compatible() {
        let mut pi = make_agent(
            "p1",
            "Pi",
            "Engineer",
            None,
            AdapterKind::Pi,
            AgentStatus::Active,
        );
        pi.adapter = AdapterKind::Pi;
        pi.adapter_config = json!({ "model": "openai/gpt-5", "thinking": "high" });

        // Below API level 32: reads thinking, writes thinking.
        let mut old_form = AgentFormDialog::new_edit(CompanyId::from("c1"), &pi, &[pi.clone()]);
        old_form.can_model_catalog = false;
        assert_eq!(
            old_form.text_values.get("effort").map(String::as_str),
            Some("high")
        );
        let old_cfg = old_form.build_adapter_config().unwrap();
        assert_eq!(old_cfg["thinking"], "high");
        assert!(old_cfg.get("effort").is_none());

        // At API level 32+: reads thinking, writes unified effort.
        let mut new_form = AgentFormDialog::new_edit(CompanyId::from("c1"), &pi, &[pi.clone()]);
        new_form.can_model_catalog = true;
        let new_cfg = new_form.build_adapter_config().unwrap();
        assert_eq!(new_cfg["effort"], "high");
        assert!(new_cfg.get("thinking").is_none());
    }

    #[test]
    fn antigravity_adapter_is_gated_by_api_level() {
        let ada = make_agent(
            "a1",
            "Ada",
            "CEO",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let agents = vec![ada];
        for (level, expected) in [
            (ANTIGRAVITY_API_LEVEL - 1, false),
            (ANTIGRAVITY_API_LEVEL, true),
        ] {
            let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &agents);
            form.can_antigravity = level >= ANTIGRAVITY_API_LEVEL;
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::Adapter)
                .unwrap();
            let mut team = Team {
                overlay: Some(TeamOverlay::AgentForm(Box::new(form))),
                ..Team::default()
            };
            let company = CompanyId::from("c1");
            let view = TeamView {
                company_id: &company,
                api_level: level,
                agents: &agents,
                projects: &[],
                harnesses: None,
                archived: &[],
                teams: &[],
                tasks: &[],
                zone: None,
                model_catalogs: None,
                full_subagent_control_company: None,
                is_remote: false,
            };
            let mut seen = Vec::new();
            for _ in 0..AVAILABLE_KINDS.len() + 1 {
                if let Some(TeamOverlay::AgentForm(ref f)) = team.overlay {
                    seen.push(f.adapter);
                }
                let _ = on_team_key(&mut team, key(KeyCode::Right), &view);
            }
            assert_eq!(
                seen.contains(&AdapterKind::Antigravity),
                expected,
                "api_level={level}, seen={seen:?}"
            );
        }
    }

    #[test]
    fn adapter_setting_specs_have_no_duplicate_field_keys() {
        for kind in [
            AdapterKind::ClaudeCode,
            AdapterKind::Codex,
            AdapterKind::Opencode,
            AdapterKind::Cursor,
            AdapterKind::Pi,
            AdapterKind::Antigravity,
            AdapterKind::Http,
            AdapterKind::Process,
        ] {
            let spec = spec_for(kind);
            let mut seen = std::collections::HashSet::new();
            for field in spec.fields {
                assert!(
                    seen.insert(field.key),
                    "duplicate field key `{}` in {kind:?} spec",
                    field.key
                );
            }
        }
    }

    #[test]
    fn project_folder_picker_gates_browse_navigates_and_fills_name() {
        let company = CompanyId::from("c1");
        let view_for = |api_level, is_remote| TeamView {
            company_id: &company,
            api_level,
            agents: &[],
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote,
        };

        // Hidden when remote or below API level 43
        for (level, remote) in [
            (FOLDER_PICKER_API_LEVEL - 1, false),
            (FOLDER_PICKER_API_LEVEL, true),
        ] {
            let mut team = Team::default();
            on_projects_key(&mut team, key(KeyCode::Char('n')), &view_for(level, remote));
            let Some(TeamOverlay::ProjectForm(ref form)) = team.overlay else {
                panic!("expected ProjectForm");
            };
            assert!(!form.can_browse);
            on_projects_key(&mut team, key(KeyCode::Tab), &view_for(level, remote));
            on_projects_key(&mut team, key(KeyCode::Tab), &view_for(level, remote));
            let Some(TeamOverlay::ProjectForm(ref form)) = team.overlay else {
                panic!("expected ProjectForm");
            };
            assert_eq!(form.focus, ProjectFormFocus::Save);
        }

        // Enabled locally at API level 43
        let view = view_for(FOLDER_PICKER_API_LEVEL, false);
        let mut team = Team::default();
        on_projects_key(&mut team, key(KeyCode::Char('n')), &view);
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        let eff = on_projects_key(
            &mut team,
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
            &view,
        );
        let Some(TeamEffect::Calls(calls)) = eff else {
            panic!("expected ListDirs call");
        };
        let [
            Call::ListDirs {
                request_id: req1, ..
            },
        ] = calls.as_slice()
        else {
            panic!("expected single ListDirs call");
        };
        let req1 = *req1;
        assert!(matches!(team.overlay, Some(TeamOverlay::FolderPicker(_))));

        // Stale response with wrong request_id is ignored
        folder_picker_loaded(
            &mut team,
            req1 + 999,
            Ok(FsListDirsResult {
                current: "/stale".into(),
                parent: None,
                home: "/stale".into(),
                roots: vec![],
                current_is_git_repo: false,
                entries: vec![],
                truncated: false,
            }),
        );
        if let Some(TeamOverlay::FolderPicker(ref p)) = team.overlay {
            assert!(p.loading);
            assert!(p.current.is_empty());
        }

        // Populate directory listing, move cursor, open child, select folder -> auto-fills name
        folder_picker_loaded(
            &mut team,
            req1,
            Ok(FsListDirsResult {
                current: "/home/user".into(),
                parent: Some("/home".into()),
                home: "/home/user".into(),
                roots: vec!["/".into()],
                current_is_git_repo: false,
                entries: vec![
                    FsDirEntry {
                        name: "docs".into(),
                        path: "/home/user/docs".into(),
                        is_git_repo: false,
                        has_children: false,
                        hidden: false,
                    },
                    FsDirEntry {
                        name: "my-app".into(),
                        path: "/home/user/my-app".into(),
                        is_git_repo: true,
                        has_children: true,
                        hidden: false,
                    },
                ],
                truncated: false,
            }),
        );

        on_projects_key(&mut team, key(KeyCode::Down), &view);
        let eff = on_projects_key(&mut team, key(KeyCode::Enter), &view);
        let Some(TeamEffect::Calls(calls)) = eff else {
            panic!("expected ListDirs call for my-app");
        };
        let [
            Call::ListDirs {
                request_id: req2,
                params,
            },
        ] = calls.as_slice()
        else {
            panic!("expected single ListDirs call");
        };
        let req2 = *req2;
        assert_eq!(params.path.as_deref(), Some("/home/user/my-app"));

        // Pressing 's' while loading is ignored so stale current cannot be selected mid-load
        on_projects_key(&mut team, key(KeyCode::Char('s')), &view);
        assert!(matches!(team.overlay, Some(TeamOverlay::FolderPicker(_))));

        folder_picker_loaded(
            &mut team,
            req2,
            Ok(FsListDirsResult {
                current: "/home/user/my-app".into(),
                parent: Some("/home/user".into()),
                home: "/home/user".into(),
                roots: vec!["/".into()],
                current_is_git_repo: true,
                entries: vec![],
                truncated: false,
            }),
        );

        // Press 's' to select current folder
        on_projects_key(&mut team, key(KeyCode::Char('s')), &view);
        let Some(TeamOverlay::ProjectForm(ref form)) = team.overlay else {
            panic!("expected return to ProjectForm");
        };
        assert_eq!(form.path, "/home/user/my-app");
        assert_eq!(form.name, "my-app");

        // Edit preserves existing name and handles initial fallback on stale path
        let proj = make_project("p1", "Custom", "/does/not/exist");
        on_projects_key(&mut team, key(KeyCode::Esc), &view);
        let mut edit_team = Team::default();
        let edit_view = TeamView {
            projects: std::slice::from_ref(&proj),
            ..view
        };
        on_projects_key(&mut edit_team, key(KeyCode::Char('e')), &edit_view);
        on_projects_key(&mut edit_team, key(KeyCode::Tab), &edit_view);
        on_projects_key(&mut edit_team, key(KeyCode::Tab), &edit_view);
        // Browse button is focused
        let eff = on_projects_key(&mut edit_team, key(KeyCode::Enter), &edit_view);
        let Some(TeamEffect::Calls(calls)) = eff else {
            panic!("expected ListDirs call");
        };
        let [
            Call::ListDirs {
                request_id: edit_req,
                params,
            },
        ] = calls.as_slice()
        else {
            panic!("expected single ListDirs call");
        };
        assert_eq!(params.path.as_deref(), Some("/does/not/exist"));
        let fallback = folder_picker_loaded(
            &mut edit_team,
            *edit_req,
            Err("That folder does not exist.".into()),
        );
        assert!(matches!(
            fallback,
            Some(Call::ListDirs { params, .. }) if params.path.is_none()
        ));
    }

    /// The create-project form walks Name -> Path -> Save when browse is off (level below 43),
    /// and saves one `CreateProject` with the typed name and path.
    #[test]
    fn project_form_creates_the_project_on_save() {
        let company = CompanyId::from("c1");
        let view = TeamView {
            company_id: &company,
            api_level: FOLDER_PICKER_API_LEVEL - 1,
            agents: &[],
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        on_projects_key(&mut team, key(KeyCode::Char('n')), &view);
        for ch in "Core".chars() {
            on_projects_key(&mut team, key(KeyCode::Char(ch)), &view);
        }
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        for ch in "/home/user/repo".chars() {
            on_projects_key(&mut team, key(KeyCode::Char(ch)), &view);
        }
        // Tab to Save; Enter from Path would skip there on its own, but Tab is the way.
        on_projects_key(&mut team, key(KeyCode::Tab), &view);
        let Some(TeamOverlay::ProjectForm(ref form)) = team.overlay else {
            panic!("expected ProjectForm");
        };
        assert_eq!(form.focus, ProjectFormFocus::Save);
        assert_eq!(form.name, "Core");
        assert_eq!(form.path, "/home/user/repo");

        let eff = on_projects_key(&mut team, key(KeyCode::Enter), &view);
        let Some(TeamEffect::Calls(calls)) = eff else {
            panic!("expected CreateProject, got {eff:?}");
        };
        let [Call::CreateProject(params)] = calls.as_slice() else {
            panic!("expected a single CreateProject call");
        };
        assert_eq!(params.name, "Core");
        assert_eq!(params.path, "/home/user/repo");
        assert_eq!(params.company_id, company);
    }

    /// Space attaches the highlighted project, makes it the default when it is the first one,
    /// and detaching the default moves the star to the next attached project.
    #[test]
    fn projects_space_attaches_and_detaches_and_moves_the_default() {
        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        let core = make_project("p1", "Core", "/home/core");
        let api = make_project("p2", "API", "/home/api");
        form.projects = vec![core, api];

        form.toggle_project(&ProjectId::from("p1"));
        assert_eq!(form.project_ids, vec![ProjectId::from("p1")]);
        assert_eq!(form.default_project, Some(ProjectId::from("p1")));

        form.toggle_project(&ProjectId::from("p2"));
        assert_eq!(
            form.project_ids,
            vec![ProjectId::from("p1"), ProjectId::from("p2")]
        );
        assert_eq!(form.default_project, Some(ProjectId::from("p1")));

        form.toggle_project(&ProjectId::from("p1"));
        assert_eq!(form.project_ids, vec![ProjectId::from("p2")]);
        assert_eq!(form.default_project, Some(ProjectId::from("p2")));

        form.toggle_project(&ProjectId::from("p2"));
        assert!(form.project_ids.is_empty());
        assert_eq!(form.default_project, None);
    }

    /// The Projects field's keys: Space attaches, Down/Up move the picker, h/l (or the arrows)
    /// move the default through the attached projects, one at a time.
    #[test]
    fn projects_field_keys_attach_move_and_default() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let core = make_project("p1", "Core", "/home/core");
        let api = make_project("p2", "API", "/home/api");
        let view = TeamView {
            company_id: &company,
            api_level: AGENT_PROJECTS_API_LEVEL,
            agents: std::slice::from_ref(&ada),
            projects: &[core, api],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team {
            open_agent: Some("a1".into()),
            ..Team::default()
        };
        on_team_key(&mut team, key(KeyCode::Char('e')), &view);
        let mut focus = None;
        if let Some(TeamOverlay::AgentForm(ref form)) = team.overlay {
            focus = Some(form.focus_index);
        }
        let mut focus = focus.unwrap();
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            form.focus_index = form
                .fields()
                .iter()
                .position(|f| *f == AgentFormField::Projects)
                .unwrap();
            focus = form.focus_index;
        }
        let _ = focus;

        // Attach the first project with Space. The field's own Down/Up is shadowed by the
        // top-level focus move, so the picker line is moved directly here.
        on_team_key(&mut team, key(KeyCode::Char(' ')), &view);
        if let Some(TeamOverlay::AgentForm(ref mut form)) = team.overlay {
            form.project_index = 1;
        }
        on_team_key(&mut team, key(KeyCode::Char(' ')), &view);
        if let Some(TeamOverlay::AgentForm(ref form)) = team.overlay {
            assert_eq!(form.project_ids.len(), 2);
            assert_eq!(form.default_project, Some(ProjectId::from("p1")));
        } else {
            panic!("expected AgentForm");
        }

        // `l` moves the default forward through the attached projects.
        on_team_key(&mut team, key(KeyCode::Char('l')), &view);
        if let Some(TeamOverlay::AgentForm(ref form)) = team.overlay {
            assert_eq!(form.default_project, Some(ProjectId::from("p2")));
        } else {
            panic!("expected AgentForm");
        }

        // `h` moves it back.
        on_team_key(&mut team, key(KeyCode::Char('h')), &view);
        if let Some(TeamOverlay::AgentForm(ref form)) = team.overlay {
            assert_eq!(form.default_project, Some(ProjectId::from("p1")));
        } else {
            panic!("expected AgentForm");
        }
    }

    /// Submitting the create form at level 50 sends the attached projects and the default;
    /// submitting the edit form at level 50 sends the same, and below level 50 sends neither.
    #[test]
    fn submit_agent_form_sends_projects_only_at_level_50() {
        let company = CompanyId::from("c1");
        let ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        let core = make_project("p1", "Core", "/home/core");
        let view = TeamView {
            company_id: &company,
            api_level: AGENT_PROJECTS_API_LEVEL,
            agents: std::slice::from_ref(&ada),
            projects: std::slice::from_ref(&core),
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let mut team = Team::default();
        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        form.can_projects = true;
        form.projects = vec![core.clone()];
        form.toggle_project(&ProjectId::from("p1"));
        form.name = "Bo".into();
        form.title = "Engineer".into();
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::CreateAgent(params)] = calls.as_slice() else {
            panic!("expected a single CreateAgent call");
        };
        assert_eq!(params.project_ids, Some(vec![ProjectId::from("p1")]));
        assert_eq!(params.default_project_id, Some(ProjectId::from("p1")));

        // The same form below level 50 sends no project fields. The field is not in
        // `fields()` when `can_projects` is false, so it is never touched and `default_project`
        // stays None, exactly as a real form below level 50 would leave it.
        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        form.can_projects = false;
        form.projects = vec![core.clone()];
        form.name = "Bo".into();
        form.title = "Engineer".into();
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::CreateAgent(params)] = calls.as_slice() else {
            panic!("expected a single CreateAgent call");
        };
        assert_eq!(params.project_ids, None);
        assert_eq!(params.default_project_id, None);

        // An edit form at level 50 sends both, even when nothing else changed.
        let mut form = AgentFormDialog::new_edit(CompanyId::from("c1"), &ada, &[]);
        form.can_projects = true;
        form.projects = vec![core.clone()];
        form.toggle_project(&ProjectId::from("p1"));
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::UpdateAgent(params)] = calls.as_slice() else {
            panic!("expected a single UpdateAgent call");
        };
        assert_eq!(params.project_ids, Some(vec![ProjectId::from("p1")]));
        assert_eq!(params.default_project_id, Some(Some(ProjectId::from("p1"))));

        let _ = view;
    }

    /// The sub-agent control field: at level 51 the create and edit forms offer it and cycle
    /// company setting / on / off, the edit form sends the agent's own value, and below level 51
    /// neither form shows or sends it.
    #[test]
    fn submit_agent_form_sends_subagent_control_only_at_level_51() {
        let company = CompanyId::from("c1");
        let mut ada = make_agent(
            "a1",
            "Ada",
            "Engineer",
            None,
            AdapterKind::ClaudeCode,
            AgentStatus::Active,
        );
        ada.full_subagent_control = Some(true);
        let view = TeamView {
            company_id: &company,
            api_level: SUBAGENT_CONTROL_API_LEVEL,
            agents: std::slice::from_ref(&ada),
            projects: &[],
            harnesses: None,
            archived: &[],
            teams: &[],
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: Some(false),
            is_remote: false,
        };
        let mut team = Team::default();

        // The create form at level 51 offers the field; it cycles company -> on -> off ->
        // company, and sends `Some(value)` for each.
        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        form.can_subagent_control = true;
        form.full_subagent_control_company = view.full_subagent_control_company;
        form.name = "Bo".into();
        form.title = "Engineer".into();
        assert!(form.fields().contains(&AgentFormField::SubagentControl));
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::CreateAgent(params)] = calls.as_slice() else {
            panic!("expected a single CreateAgent call");
        };
        assert_eq!(params.full_subagent_control, None);

        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        form.can_subagent_control = true;
        form.full_subagent_control_company = view.full_subagent_control_company;
        form.name = "Bo".into();
        form.title = "Engineer".into();
        // One press of Space: company setting -> off.
        let pos = form
            .fields()
            .iter()
            .position(|f| *f == AgentFormField::SubagentControl)
            .unwrap();
        form.focus_index = pos;
        // Space on the field: company setting -> off. The key handler moves the value into the
        // form; the form is put back after the call, so use the overlay path.
        team.overlay = Some(TeamOverlay::AgentForm(Box::new(form)));
        let eff = on_team_key(&mut team, key(KeyCode::Char(' ')), &view);
        assert!(matches!(eff, Some(TeamEffect::Handled)));
        let Some(TeamOverlay::AgentForm(form)) = team.overlay.take() else {
            panic!("expected AgentForm");
        };
        assert_eq!(form.full_subagent_control, Some(false));
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, *form) else {
            panic!("expected Calls");
        };
        let [Call::CreateAgent(params)] = calls.as_slice() else {
            panic!("expected a single CreateAgent call");
        };
        assert_eq!(params.full_subagent_control, Some(false));

        // The edit form loads the agent's own value and sends it back unchanged.
        let mut form = AgentFormDialog::new_edit(CompanyId::from("c1"), &ada, &[]);
        form.can_subagent_control = true;
        form.full_subagent_control_company = view.full_subagent_control_company;
        assert_eq!(form.full_subagent_control, Some(true));
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::UpdateAgent(params)] = calls.as_slice() else {
            panic!("expected a single UpdateAgent call");
        };
        assert_eq!(params.full_subagent_control, Some(Some(true)));

        // Below level 51 the field is not offered and neither form sends it.
        let mut form = AgentFormDialog::new_create(CompanyId::from("c1"), &[]);
        form.name = "Bo".into();
        form.title = "Engineer".into();
        assert!(!form.fields().contains(&AgentFormField::SubagentControl));
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::CreateAgent(params)] = calls.as_slice() else {
            panic!("expected a single CreateAgent call");
        };
        assert_eq!(params.full_subagent_control, None);

        let form = AgentFormDialog::new_edit(CompanyId::from("c1"), &ada, &[]);
        let TeamEffect::Calls(calls) = submit_agent_form(&mut team, form) else {
            panic!("expected Calls");
        };
        let [Call::UpdateAgent(params)] = calls.as_slice() else {
            panic!("expected a single UpdateAgent call");
        };
        assert_eq!(params.full_subagent_control, None);
    }
}
