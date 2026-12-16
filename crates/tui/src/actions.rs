//! Pure state machines and validation for Milestone 2 actions and forms:
//! - First company (`companies.create`)
//! - Approve confirmation (`approvals.decide`)
//! - Acknowledge spend fault confirmation (`budgets.acknowledge_fault`)
//! - Raise budget form (`budgets.set`)
//! - Create task form (`tasks.create`)
//!
//! Kept free of IO and drawing so every validation rule, confirmation boundary, and
//! in-flight repeat guard is tested directly as plain functions.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zerohead_core::governance::{
    Approval, ApprovalDecision, ApprovalStatus, ApprovalsDecideParams, Budget, BudgetScope,
    BudgetsAcknowledgeFaultParams, BudgetsSetParams, SpendFault,
};
use zerohead_core::rpc::{CompaniesCreateParams, TasksCreateParams};
use zerohead_core::{
    Agent, AgentId, AgentStatus, BundleSource, CompaniesImportParams, CompanyId, EffortLevel,
    ErrorCode, Project, ProjectId, Task, TaskId, TaskKind, TaskPriority, TaskStatus,
    TemplateSummary,
};

/// Minimum server `api_level` supporting Company templates & portable export/import (`plan/36`).
pub const TEMPLATES_API_LEVEL: u32 = 38;

/// Minimum server `api_level` supporting an agent's default project (`plan/2B`, API level 50).
/// Below it `tasks.create` has no patch semantics for `project_id`, so the create-task form
/// always sends one.
pub const AGENT_DEFAULT_PROJECT_API_LEVEL: u32 = 50;

pub const MAX_APPROVAL_REASON_CHARS: usize = 2_000;
const E7_PER_DOLLAR: u128 = 10_000_000;
const MAX_DECIMALS: usize = 7;
const MAX_SAFE_E7: u128 = 9_007_199_254_740_991;

const TASK_STATUSES: [TaskStatus; 7] = [
    TaskStatus::Backlog,
    TaskStatus::Todo,
    TaskStatus::InProgress,
    TaskStatus::InReview,
    TaskStatus::Blocked,
    TaskStatus::Done,
    TaskStatus::Cancelled,
];

const TASK_PRIORITIES: [TaskPriority; 4] = [
    TaskPriority::Low,
    TaskPriority::Medium,
    TaskPriority::High,
    TaskPriority::Urgent,
];

const TASK_KINDS: [TaskKind; 3] = [TaskKind::Work, TaskKind::Chat, TaskKind::RoutineRun];

/// Exact dollar parser matching `web/src/lib/money.ts` (`parseDollarsToE7`).
/// Never uses floating point.
pub fn parse_dollars_to_e7(input: &str) -> Result<i64, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Enter an amount in dollars, like 25 or 12.50.".into());
    }
    if text.starts_with('-') {
        return Err("The amount cannot be negative.".into());
    }
    let mut parts = text.split('.');
    let whole = parts.next().unwrap_or("");
    let fraction = parts.next();
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(
            "Use only digits and one decimal point, like 25 or 12.50. Leave out $, commas and spaces."
                .into(),
        );
    }
    let frac = fraction.unwrap_or("");
    if frac.len() > MAX_DECIMALS {
        return Err(format!(
            "Use at most {MAX_DECIMALS} decimal places (the smallest unit is $0.0000001)."
        ));
    }

    let whole_units = whole
        .parse::<u128>()
        .ok()
        .and_then(|w| w.checked_mul(E7_PER_DOLLAR))
        .ok_or_else(|| "That amount is too large.".to_owned())?;

    let mut frac_padded = String::with_capacity(MAX_DECIMALS);
    frac_padded.push_str(frac);
    while frac_padded.len() < MAX_DECIMALS {
        frac_padded.push('0');
    }
    let frac_units = frac_padded
        .parse::<u128>()
        .map_err(|_| "That amount is too large.".to_owned())?;

    let units = whole_units
        .checked_add(frac_units)
        .filter(|&u| u <= MAX_SAFE_E7)
        .ok_or_else(|| "That amount is too large.".to_owned())?;

    Ok(units as i64)
}

/// Exact editable dollar text matching `web/src/lib/money.ts` (`formatPlainDollars`).
pub fn format_plain_dollars(e7: i64) -> String {
    if e7 < 0 {
        return String::new();
    }
    let value = e7 as u128;
    let dollars = value / E7_PER_DOLLAR;
    let rem = value % E7_PER_DOLLAR;
    let fraction = format!("{rem:07}");
    let decimals = fraction.trim_end_matches('0');
    if decimals.is_empty() {
        dollars.to_string()
    } else {
        format!("{dollars}.{decimals}")
    }
}

/// `"Task 14, Fix the login redirect"` matching `ApproveSheet.tsx`'s `taskLabel`.
pub fn task_label(task: Option<&Task>) -> Option<String> {
    task.map(|t| format!("Task {}, {}", t.number, t.title))
}

fn edit_text(buf: &mut String, key: KeyEvent, max_chars: usize) -> bool {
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

fn cycle_index(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (current + 1) % len
    } else {
        current.checked_sub(1).unwrap_or(len - 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogOutcome {
    None,
    Close,
    DecideApproval(ApprovalsDecideParams),
    AcknowledgeFault(BudgetsAcknowledgeFaultParams),
    SetBudget(BudgetsSetParams),
    CreateTask(TasksCreateParams),
}

/// Enter and Space confirm. After a mutating call has been sent, further presses of those
/// keys are the same held key and send nothing. Any other key clears the latch and is handled.
fn held_confirm(latched: &mut bool, code: KeyCode) -> bool {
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

// ---- First company / New company -------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum FirstCompanyOutcome {
    None,
    CreateBlank(CompaniesCreateParams),
    ImportTemplate(CompaniesImportParams),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstCompanyForm {
    pub name: String,
    pub templates: Vec<TemplateSummary>,
    pub selected_template: Option<usize>,
    pub error: Option<String>,
    pub submitting: bool,
    /// Set only when `companies.create` / `companies.import` was actually emitted. `fail` does not clear it.
    pub confirm_held: bool,
}

impl FirstCompanyForm {
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<CompaniesCreateParams> {
        match self.handle_key_with_templates(key, 0) {
            FirstCompanyOutcome::CreateBlank(params) => Some(params),
            _ => None,
        }
    }

    pub fn handle_key_with_templates(
        &mut self,
        key: KeyEvent,
        api_level: u32,
    ) -> FirstCompanyOutcome {
        if self.submitting || held_confirm(&mut self.confirm_held, key.code) {
            return FirstCompanyOutcome::None;
        }
        let can_templates = api_level >= TEMPLATES_API_LEVEL && !self.templates.is_empty();
        if can_templates {
            let count = self.templates.len() + 1;
            let cur = self.selected_template.map_or(0, |i| i + 1);
            match key.code {
                KeyCode::Tab | KeyCode::Down | KeyCode::Right => {
                    let next = (cur + 1) % count;
                    self.selected_template = if next == 0 { None } else { Some(next - 1) };
                    self.error = None;
                    return FirstCompanyOutcome::None;
                }
                KeyCode::BackTab | KeyCode::Up | KeyCode::Left => {
                    let next = cur.checked_sub(1).unwrap_or(count - 1);
                    self.selected_template = if next == 0 { None } else { Some(next - 1) };
                    self.error = None;
                    return FirstCompanyOutcome::None;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Enter => {
                let trimmed = self.name.trim();
                if let Some(idx) = self.selected_template
                    && let Some(tpl) = self.templates.get(idx)
                {
                    self.error = None;
                    self.submitting = true;
                    self.confirm_held = true;
                    return FirstCompanyOutcome::ImportTemplate(CompaniesImportParams {
                        source: BundleSource::Template {
                            template_id: tpl.id.clone(),
                        },
                        name: (!trimmed.is_empty()).then_some(trimmed.to_owned()),
                        mapping: None,
                        introduce_on_resume: false,
                    });
                }
                if trimmed.is_empty() {
                    self.error = Some("Enter a name for your company.".into());
                    return FirstCompanyOutcome::None;
                }
                self.error = None;
                self.submitting = true;
                self.confirm_held = true;
                FirstCompanyOutcome::CreateBlank(CompaniesCreateParams {
                    name: trimmed.to_owned(),
                })
            }
            _ => {
                if edit_text(&mut self.name, key, 100) {
                    self.error = None;
                }
                FirstCompanyOutcome::None
            }
        }
    }

    pub fn fail(&mut self, message: String) {
        self.submitting = false;
        self.error = Some(message);
    }
}

/// One line for a request to delete an agent (`plan/23`): "Wants Tim, Toolsmith, deleted for
/// good." Its asker and reason are the approval's agent and details.
pub fn delete_words(gone: &zerohead_core::DeleteRequest) -> String {
    format!("Wants {}, {}, deleted for good.", gone.name, gone.title)
}

/// Plain words for a `hire_agent` approval, showing every requested setting and only the names
/// of any `env` / `headers` secrets. Control and BiDi characters are cleaned so untrusted agent
/// fields cannot spoof lines or reorder terminal output.
pub fn hire_approval_words(hire: &zerohead_core::governance::HireRequest) -> String {
    let tool = match &hire.model {
        Some(model) => format!(
            "{}, model {}",
            crate::team::adapter_label(hire.adapter),
            clean_one_line(model),
        ),
        None => crate::team::adapter_label(hire.adapter).to_owned(),
    };
    let mut lines = vec![
        format!("Name: {}", clean_one_line(&hire.name)),
        format!("Role: {}", clean_one_line(&hire.title)),
        format!("Tool: {tool}"),
    ];
    if let Some(team) = hire
        .team_name
        .as_deref()
        .or(hire.team_id.as_ref().map(|id| id.as_str()))
    {
        lines.push(format!("Team: {}", clean_one_line(team)));
    }
    if let Some(seconds) = hire.heartbeat_interval_s {
        lines.push(format!(
            "Wakes: {}",
            crate::team::format_heartbeat(Some(seconds))
        ));
    }
    if let Some(trust) = hire.trust {
        let word = match trust {
            zerohead_core::AgentTrust::Trusted => "Trusted",
            zerohead_core::AgentTrust::Low => "Low",
        };
        lines.push(format!("Memory trust: {word}"));
    }
    if let Some(own) = hire.can_edit_own_instructions {
        lines.push(format!(
            "Can change its own instructions: {}",
            if own { "On" } else { "Off" }
        ));
    }
    if let Some(all) = hire.use_all_connectors {
        lines.push(format!(
            "Uses every connector: {}",
            if all { "On" } else { "Off" }
        ));
    }
    if let Some(config) = hire.adapter_config.as_ref() {
        let spec = crate::team::spec_for(hire.adapter);
        for field in spec.fields {
            if field.key == "model" {
                continue;
            }
            let Some(val) = config.get(field.key) else {
                continue;
            };
            let display = match val {
                serde_json::Value::Bool(b) => if *b { "On" } else { "Off" }.to_owned(),
                serde_json::Value::String(s) if !s.is_empty() => clean_one_line(s),
                serde_json::Value::Number(n) => n.to_string(),
                _ => continue,
            };
            lines.push(format!("{}: {display}", field.label));
        }
        let secret_rows = crate::team::rows_from_config(config, spec.list.key);
        if !secret_rows.is_empty() {
            let names: Vec<String> = secret_rows
                .iter()
                .map(|r| clean_one_line(&r.name))
                .collect();
            lines.push(format!("{}: {}", spec.list.label, names.join(", ")));
        }
    }
    lines.push(format!("Why: {}", clean_multiline(&hire.reason)));
    lines.push(String::new());
    lines.push("First instructions:".into());
    lines.push(clean_multiline(&hire.instructions));
    lines.join("\n")
}

fn hidden_char(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

pub(crate) fn clean_one_line(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| if hidden_char(ch) { ' ' } else { ch })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_multiline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            '\r' => {}
            '\u{200B}'..='\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}' => {}
            c if c.is_control() => out.push('·'),
            c => out.push(c),
        }
    }
    out
}

// ---- Approve confirmation --------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApproveFocus {
    Reason,
    Decision,
    Confirm,
    Cancel,
}

impl ApproveFocus {
    fn next(self) -> Self {
        match self {
            Self::Reason => Self::Decision,
            Self::Decision => Self::Confirm,
            Self::Confirm => Self::Cancel,
            Self::Cancel => Self::Reason,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Reason => Self::Cancel,
            Self::Decision => Self::Reason,
            Self::Confirm => Self::Decision,
            Self::Cancel => Self::Confirm,
        }
    }
}

/// The once-only sentence from the app's external-action card.
pub(crate) const EXTERNAL_ONCE_ONLY: &str = "Approving lets this one call run, once, with exactly these arguments. A call with any other arguments needs a new approval.";

#[derive(Debug, Clone, PartialEq)]
pub struct ApproveDialog {
    pub company_id: CompanyId,
    pub approval: Approval,
    pub agent_name: String,
    pub task_label: Option<String>,
    pub decision: ApprovalDecision,
    pub reason: String,
    pub focus: ApproveFocus,
    pub error: Option<String>,
    pub stale: Option<String>,
    pub submitting: bool,
    /// Rows scrolled off the top of the request body. Confirm stays pinned.
    pub body_scroll: u16,
    pub confirm_held: bool,
    /// The approval from `approval.decided`, when it arrived while this dialog was open.
    pub counted: Option<Approval>,
}

impl ApproveDialog {
    pub fn new(
        company_id: CompanyId,
        approval: Approval,
        agent_name: String,
        task: Option<&Task>,
    ) -> Self {
        Self {
            company_id,
            approval,
            agent_name,
            task_label: task_label(task),
            decision: ApprovalDecision::Approved,
            reason: String::new(),
            focus: ApproveFocus::Reason,
            error: None,
            stale: None,
            submitting: false,
            body_scroll: 0,
            confirm_held: false,
            counted: None,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> DialogOutcome {
        if self.submitting || held_confirm(&mut self.confirm_held, key.code) {
            return DialogOutcome::None;
        }
        if key.code == KeyCode::Esc {
            return DialogOutcome::Close;
        }
        match key.code {
            KeyCode::PageDown => {
                self.body_scroll = self.body_scroll.saturating_add(1);
                return DialogOutcome::None;
            }
            KeyCode::PageUp => {
                self.body_scroll = self.body_scroll.saturating_sub(1);
                return DialogOutcome::None;
            }
            _ => {}
        }
        if self.stale.is_some() {
            return DialogOutcome::None;
        }

        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                self.focus = self.focus.next();
                DialogOutcome::None
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = self.focus.prev();
                DialogOutcome::None
            }
            _ => match self.focus {
                ApproveFocus::Reason => {
                    // Enter in Reason intentionally does not submit or jump to Confirm so a held
                    // or repeated Enter from Home can never decide an approval accidentally.
                    if edit_text(&mut self.reason, key, MAX_APPROVAL_REASON_CHARS) {
                        self.error = None;
                    }
                    DialogOutcome::None
                }
                ApproveFocus::Decision => {
                    if matches!(
                        key.code,
                        KeyCode::Left
                            | KeyCode::Right
                            | KeyCode::Char(' ')
                            | KeyCode::Char('h')
                            | KeyCode::Char('l')
                            | KeyCode::Enter
                    ) {
                        self.decision = match self.decision {
                            ApprovalDecision::Approved => ApprovalDecision::Rejected,
                            ApprovalDecision::Rejected => ApprovalDecision::Approved,
                        };
                    }
                    DialogOutcome::None
                }
                ApproveFocus::Confirm => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.submitting = true;
                        self.confirm_held = true;
                        self.error = None;
                        let trimmed = self.reason.trim();
                        DialogOutcome::DecideApproval(ApprovalsDecideParams {
                            company_id: self.company_id.clone(),
                            approval_id: self.approval.id.clone(),
                            decision: self.decision,
                            reason: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                        })
                    } else {
                        DialogOutcome::None
                    }
                }
                ApproveFocus::Cancel => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        DialogOutcome::Close
                    } else {
                        DialogOutcome::None
                    }
                }
            },
        }
    }

    pub fn fail(&mut self, code: Option<ErrorCode>, message: &str) {
        self.submitting = false;
        match code {
            Some(ErrorCode::Conflict) => {
                self.stale = Some(
                    "This approval was already decided, maybe from another device. The decision shown below is the one that counts. Nothing was changed."
                        .into(),
                );
                self.error = None;
            }
            Some(ErrorCode::NotFound) => {
                self.stale = Some("This approval no longer exists. Nothing was changed.".into());
                self.error = None;
            }
            _ => {
                let detail = message.trim();
                self.error = Some(if detail.is_empty() {
                    "Could not save the decision. Check the connection and try again.".into()
                } else {
                    format!("The server refused the decision: {detail}")
                });
            }
        }
    }

    /// What the owner is told once the decision is saved. Approving a hire can come back
    /// rejected with the computer's words why (`plan/21`): said as it is, with nothing made.
    pub fn decided_message(&self, saved: &Approval) -> String {
        let suffix = if self.reason.trim().is_empty() {
            ""
        } else {
            ", and is shown your reason"
        };
        let again = format!("{} will run again once{suffix}.", self.agent_name);
        if let (Some(hire), ApprovalDecision::Approved) = (&saved.hire, self.decision) {
            return if saved.status == ApprovalStatus::Approved {
                format!(
                    "Approved. {} is in the team, paused: resume it to start its introduction. {again}",
                    hire.name
                )
            } else {
                let why = saved
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|why| !why.is_empty())
                    .unwrap_or("Not hired.");
                format!("{why} Nothing was made. {again}")
            };
        }
        if let (Some(gone), ApprovalDecision::Approved) = (&saved.delete, self.decision) {
            return if saved.status == ApprovalStatus::Approved {
                format!("Approved. {} is deleted for good. {again}", gone.name)
            } else {
                let why = saved
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|why| !why.is_empty())
                    .unwrap_or("Not deleted.");
                format!("{why} Nothing was deleted. {again}")
            };
        }
        let word = match self.decision {
            ApprovalDecision::Approved => "Approved",
            ApprovalDecision::Rejected => "Rejected",
        };
        format!("{word}. {again}")
    }

    /// Stores the decision that arrived on `approval.decided` for this open dialog.
    pub fn note_counted(&mut self, approval: &Approval) {
        if approval.id == self.approval.id && approval.status != ApprovalStatus::Pending {
            self.counted = Some(approval.clone());
        }
    }

    /// "Approved by You." The actor words match the app's `formatActor`.
    pub fn counted_decision_line(&self) -> Option<String> {
        let approval = self.counted.as_ref()?;
        let word = match approval.status {
            ApprovalStatus::Approved => "Approved",
            ApprovalStatus::Rejected => "Rejected",
            ApprovalStatus::Pending => return None,
        };
        match approval.decided_by.as_deref() {
            Some(actor) => Some(format!(
                "{word} by {}.",
                format_actor(actor, &self.agent_name, self.approval.agent_id.as_str())
            )),
            None => Some(format!("{word}.")),
        }
    }
}

fn format_actor(actor: &str, agent_name: &str, agent_id: &str) -> String {
    if actor == "user" {
        return "You".into();
    }
    if actor == "system" {
        return "System".into();
    }
    if let Some(id) = actor.strip_prefix("agent:") {
        if id == agent_id {
            return agent_name.to_owned();
        }
        let short: String = id.chars().take(8).collect();
        return format!("Agent {short}");
    }
    actor.to_owned()
}

// ---- Acknowledge spend fault confirmation ----------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmFocus {
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcknowledgeDialog {
    pub company_id: CompanyId,
    pub fault: SpendFault,
    pub focus: ConfirmFocus,
    pub error: Option<String>,
    pub submitting: bool,
    pub confirm_held: bool,
}

impl AcknowledgeDialog {
    pub fn new(company_id: CompanyId, fault: SpendFault) -> Self {
        Self {
            company_id,
            fault,
            focus: ConfirmFocus::Cancel,
            error: None,
            submitting: false,
            confirm_held: false,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> DialogOutcome {
        if self.submitting || held_confirm(&mut self.confirm_held, key.code) {
            return DialogOutcome::None;
        }
        match key.code {
            KeyCode::Esc => DialogOutcome::Close,
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                self.focus = match self.focus {
                    ConfirmFocus::Cancel => ConfirmFocus::Confirm,
                    ConfirmFocus::Confirm => ConfirmFocus::Cancel,
                };
                DialogOutcome::None
            }
            KeyCode::Enter | KeyCode::Char(' ') => match self.focus {
                ConfirmFocus::Cancel => DialogOutcome::Close,
                ConfirmFocus::Confirm => {
                    self.submitting = true;
                    self.confirm_held = true;
                    self.error = None;
                    DialogOutcome::AcknowledgeFault(BudgetsAcknowledgeFaultParams {
                        company_id: self.company_id.clone(),
                    })
                }
            },
            _ => DialogOutcome::None,
        }
    }

    pub fn fail(&mut self, code: Option<ErrorCode>, message: &str) {
        self.submitting = false;
        if code == Some(ErrorCode::Conflict) {
            self.error =
                Some("This fault was already acknowledged, maybe from another device.".into());
        } else {
            let detail = message.trim();
            self.error = Some(if detail.is_empty() {
                "Could not acknowledge the fault.".into()
            } else {
                detail.to_owned()
            });
        }
    }
}

// ---- Raise budget form -----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetFocus {
    Limit,
    Warn,
    HardStop,
    Reservation,
    Save,
    Cancel,
}

impl crate::keys::WritesOnPress for BudgetFocus {
    fn writes(self) -> bool {
        self == Self::Save
    }
}

impl BudgetFocus {
    fn next(self) -> Self {
        match self {
            Self::Limit => Self::Warn,
            Self::Warn => Self::HardStop,
            Self::HardStop => Self::Reservation,
            Self::Reservation => Self::Save,
            Self::Save => Self::Cancel,
            Self::Cancel => Self::Limit,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Limit => Self::Cancel,
            Self::Warn => Self::Limit,
            Self::HardStop => Self::Warn,
            Self::Reservation => Self::HardStop,
            Self::Save => Self::Reservation,
            Self::Cancel => Self::Save,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetDialog {
    pub company_id: CompanyId,
    pub scope: BudgetScope,
    pub agent_id: Option<AgentId>,
    pub team_id: Option<zerohead_core::TeamId>,
    pub subject: String,
    pub existing_limit_e7: Option<i64>,
    pub limit: String,
    pub warn: String,
    pub hard_stop: bool,
    pub reservation: String,
    pub focus: BudgetFocus,
    pub limit_error: Option<String>,
    pub warn_error: Option<String>,
    pub reservation_error: Option<String>,
    pub form_error: Option<String>,
    pub submitting: bool,
    pub confirm_held: bool,
}

impl BudgetDialog {
    pub fn new(
        company_id: CompanyId,
        scope: BudgetScope,
        agent: Option<&Agent>,
        existing: Option<&Budget>,
    ) -> Self {
        let (agent_id, subject) = match (scope, agent) {
            (BudgetScope::Agent, Some(a)) => (Some(a.id.clone()), a.name.clone()),
            _ => (None, "the whole company".into()),
        };
        Self {
            company_id,
            scope,
            agent_id,
            team_id: None,
            subject,
            existing_limit_e7: existing.map(|b| b.limit_e7),
            limit: existing
                .map(|b| format_plain_dollars(b.limit_e7))
                .unwrap_or_default(),
            warn: existing
                .map(|b| b.warn_percent.to_string())
                .unwrap_or_else(|| "80".into()),
            hard_stop: existing.map(|b| b.hard_stop).unwrap_or(true),
            reservation: existing
                .map(|b| format_plain_dollars(b.reservation_e7))
                .unwrap_or_else(|| "0.50".into()),
            focus: BudgetFocus::Limit,
            limit_error: None,
            warn_error: None,
            reservation_error: None,
            form_error: None,
            submitting: false,
            confirm_held: false,
        }
    }

    /// The budget of a team: the spend of its people and of its teams' people.
    pub fn for_team(
        company_id: CompanyId,
        team: &zerohead_core::Team,
        existing: Option<&Budget>,
    ) -> Self {
        let mut dialog = Self::new(company_id, BudgetScope::Team, None, existing);
        dialog.team_id = Some(team.id.clone());
        dialog.subject = team.name.clone();
        dialog
    }

    pub fn title(&self) -> String {
        match self.scope {
            BudgetScope::Company => "Raise the company budget".into(),
            BudgetScope::Agent | BudgetScope::Team => format!("Raise {}'s budget", self.subject),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> DialogOutcome {
        if self.submitting || held_confirm(&mut self.confirm_held, key.code) {
            return DialogOutcome::None;
        }
        if key.code == KeyCode::Esc {
            return DialogOutcome::Close;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                self.focus = self.focus.next();
                DialogOutcome::None
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = self.focus.prev();
                DialogOutcome::None
            }
            _ => match self.focus {
                BudgetFocus::Limit => {
                    if key.code == KeyCode::Enter {
                        self.focus = crate::keys::enter_next(self.focus, self.focus.next());
                    } else if edit_text(&mut self.limit, key, 32) {
                        self.limit_error = None;
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                BudgetFocus::Warn => {
                    if key.code == KeyCode::Enter {
                        self.focus = crate::keys::enter_next(self.focus, self.focus.next());
                    } else if edit_text(&mut self.warn, key, 8) {
                        self.warn_error = None;
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                BudgetFocus::HardStop => {
                    // Enter is Next, matching the key bar. Space and the arrows toggle.
                    match key.code {
                        KeyCode::Enter => {
                            self.focus = crate::keys::enter_next(self.focus, self.focus.next());
                        }
                        KeyCode::Char(' ')
                        | KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::Char('h')
                        | KeyCode::Char('l') => {
                            self.hard_stop = !self.hard_stop;
                            self.form_error = None;
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                BudgetFocus::Reservation => {
                    if key.code == KeyCode::Enter {
                        self.focus = crate::keys::enter_next(self.focus, self.focus.next());
                    } else if edit_text(&mut self.reservation, key, 32) {
                        self.reservation_error = None;
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                BudgetFocus::Save => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.validate_and_submit()
                    } else {
                        DialogOutcome::None
                    }
                }
                BudgetFocus::Cancel => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        DialogOutcome::Close
                    } else {
                        DialogOutcome::None
                    }
                }
            },
        }
    }

    fn validate_and_submit(&mut self) -> DialogOutcome {
        self.form_error = None;
        self.limit_error = None;
        self.warn_error = None;
        self.reservation_error = None;

        let parsed_limit = parse_dollars_to_e7(&self.limit);
        if let Err(ref err) = parsed_limit {
            self.limit_error = Some(err.clone());
        }

        let warn_text = self.warn.trim();
        let parsed_warn = if !warn_text.is_empty()
            && warn_text.len() <= 3
            && warn_text.bytes().all(|b| b.is_ascii_digit())
        {
            warn_text
                .parse::<i64>()
                .ok()
                .filter(|&n| (1..=100).contains(&n))
        } else {
            None
        };
        if parsed_warn.is_none() {
            self.warn_error = Some("Enter a whole number from 1 to 100.".into());
        }

        let parsed_reservation = parse_dollars_to_e7(&self.reservation);
        if let Err(ref err) = parsed_reservation {
            self.reservation_error = Some(err.clone());
        }

        let (Ok(limit_e7), Some(warn_percent), Ok(reservation_e7)) =
            (parsed_limit, parsed_warn, parsed_reservation)
        else {
            return DialogOutcome::None;
        };

        self.submitting = true;
        self.confirm_held = true;
        DialogOutcome::SetBudget(BudgetsSetParams {
            company_id: self.company_id.clone(),
            scope: self.scope,
            agent_id: self.agent_id.clone(),
            team_id: self.team_id.clone(),
            limit_e7,
            warn_percent: Some(warn_percent),
            hard_stop: Some(self.hard_stop),
            reservation_e7: Some(reservation_e7),
        })
    }

    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let detail = message.trim();
        let lead = if detail.is_empty() {
            "Could not save the budget."
        } else {
            detail
        };
        self.form_error = Some(format!(
            "{lead} Nothing was changed; what you typed is still here."
        ));
    }
}

// ---- Create task form ------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskCreateFocus {
    Title,
    Description,
    Status,
    Priority,
    Kind,
    Assignee,
    Project,
    ModelOverride,
    EffortOverride,
    Submit,
    Cancel,
}

impl crate::keys::WritesOnPress for TaskCreateFocus {
    fn writes(self) -> bool {
        self == Self::Submit
    }
}

impl TaskCreateFocus {
    fn next(self, overrides: bool) -> Self {
        match self {
            Self::Title => Self::Description,
            Self::Description => Self::Status,
            Self::Status => Self::Priority,
            Self::Priority => Self::Kind,
            Self::Kind => Self::Assignee,
            Self::Assignee => Self::Project,
            Self::Project if overrides => Self::ModelOverride,
            Self::Project | Self::EffortOverride => Self::Submit,
            Self::ModelOverride => Self::EffortOverride,
            Self::Submit => Self::Cancel,
            Self::Cancel => Self::Title,
        }
    }

    fn prev(self, overrides: bool) -> Self {
        match self {
            Self::Title => Self::Cancel,
            Self::Description => Self::Title,
            Self::Status => Self::Description,
            Self::Priority => Self::Status,
            Self::Kind => Self::Priority,
            Self::Assignee => Self::Kind,
            Self::Project => Self::Assignee,
            Self::ModelOverride => Self::Project,
            Self::EffortOverride => Self::ModelOverride,
            Self::Submit if overrides => Self::EffortOverride,
            Self::Submit => Self::Project,
            Self::Cancel => Self::Submit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCreateDialog {
    pub company_id: CompanyId,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub priority: TaskPriority,
    pub kind: TaskKind,
    pub assignee_options: Vec<(Option<AgentId>, String)>,
    pub assignee_index: usize,
    pub project_options: Vec<(Option<ProjectId>, String)>,
    pub project_index: usize,
    project_explicit: bool,
    pub model_override: String,
    effort_index: usize,
    model_overrides: bool,
    pub focus: TaskCreateFocus,
    pub title_error: Option<String>,
    pub form_error: Option<String>,
    pub submitting: bool,
    pub confirm_held: bool,
    /// False when `projects.list` failed. Create then sends nothing.
    pub projects_known: bool,
    /// Set when the task page asks for a sub-task. Create sends it once, with the rest.
    pub parent_task_id: Option<TaskId>,
    pub parent_label: Option<String>,
    /// False below API level 50: the project is always sent, so there is no way to say "inherit".
    pub project_defaults: bool,
}

impl TaskCreateDialog {
    pub fn new(
        company_id: CompanyId,
        agents: &[Agent],
        projects: &[Project],
        projects_known: bool,
        api_level: u32,
    ) -> Self {
        let mut assignee_options = vec![(None, "Unassigned".to_owned())];
        for agent in agents {
            let paused = if agent.status == AgentStatus::Paused {
                " (paused)"
            } else {
                ""
            };
            let label = if agent.title.trim().is_empty() {
                format!("{}{paused}", agent.name)
            } else {
                format!("{} — {}{paused}", agent.name, agent.title)
            };
            assignee_options.push((Some(agent.id.clone()), label));
        }

        let mut project_options = Vec::new();
        if projects_known {
            project_options.push((None, "No project".to_owned()));
            for project in projects {
                project_options.push((Some(project.id.clone()), project.name.clone()));
            }
        } else {
            project_options.push((
                None,
                "Projects could not be loaded, so this task was not created.".to_owned(),
            ));
        }

        Self {
            company_id,
            title: String::new(),
            description: String::new(),
            status: TaskStatus::Todo,
            priority: TaskPriority::Medium,
            kind: TaskKind::Work,
            assignee_options,
            assignee_index: 0,
            project_options,
            project_index: 0,
            project_explicit: false,
            model_override: String::new(),
            effort_index: 0,
            model_overrides: api_level >= crate::tasks_model::TASK_MODEL_OVERRIDE_API_LEVEL,
            project_defaults: api_level >= AGENT_DEFAULT_PROJECT_API_LEVEL,
            focus: TaskCreateFocus::Title,
            title_error: None,
            form_error: None,
            submitting: false,
            confirm_held: false,
            projects_known,
            parent_task_id: None,
            parent_label: None,
        }
    }

    pub fn selected_assignee_label(&self) -> &str {
        self.assignee_options
            .get(self.assignee_index)
            .map(|(_, label)| label.as_str())
            .unwrap_or("Unassigned")
    }

    pub fn select_assignee(&mut self, agents: &[Agent], agent_id: &AgentId) {
        if let Some(idx) = self
            .assignee_options
            .iter()
            .position(|(id, _)| id.as_ref() == Some(agent_id))
        {
            self.assignee_index = idx;
            self.prefill_project_for_assignee(agents);
        }
    }

    /// Keep the project line in sync with the assignee until the owner chooses a project.
    fn prefill_project_for_assignee(&mut self, agents: &[Agent]) {
        if !self.project_explicit {
            self.project_index = self
                .selected_agent_default_project(agents)
                .and_then(|default| {
                    self.project_options
                        .iter()
                        .position(|(id, _)| id.as_ref() == Some(&default))
                })
                .unwrap_or(0);
        }
    }

    /// The default project of the agent the owner is about to assign (`plan/2B`, API level 50).
    /// `None` for "Unassigned", for a team, and below the level.
    fn selected_agent_default_project(&self, agents: &[Agent]) -> Option<ProjectId> {
        if !self.project_defaults || self.kind == TaskKind::Chat {
            return None;
        }
        let agent_id = self
            .assignee_options
            .get(self.assignee_index)
            .and_then(|(id, _)| id.clone())?;
        agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .and_then(|agent| agent.default_project_id.clone())
    }

    pub fn selected_project_label(&self) -> &str {
        self.project_options
            .get(self.project_index)
            .map(|(_, label)| label.as_str())
            .unwrap_or("No project")
    }

    pub fn overrides_shown(&self) -> bool {
        self.model_overrides && self.kind != TaskKind::Chat
    }

    fn selected_effort(&self) -> Option<EffortLevel> {
        self.effort_index
            .checked_sub(1)
            .map(|i| EffortLevel::ALL[i])
    }

    pub fn selected_effort_label(&self) -> &str {
        self.selected_effort()
            .map_or("Follow the agent", crate::models::effort_label)
    }

    pub fn handle_key(&mut self, agents: &[Agent], key: KeyEvent) -> DialogOutcome {
        if self.submitting || held_confirm(&mut self.confirm_held, key.code) {
            return DialogOutcome::None;
        }
        if key.code == KeyCode::Esc {
            return DialogOutcome::Close;
        }
        let overrides = self.overrides_shown();
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                self.focus = self.focus.next(overrides);
                DialogOutcome::None
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = self.focus.prev(overrides);
                DialogOutcome::None
            }
            _ => match self.focus {
                TaskCreateFocus::Title => {
                    if key.code == KeyCode::Enter {
                        self.focus =
                            crate::keys::enter_next(self.focus, self.focus.next(overrides));
                    } else if edit_text(&mut self.title, key, 200) {
                        self.title_error = None;
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Description => {
                    if key.code == KeyCode::Enter {
                        self.focus =
                            crate::keys::enter_next(self.focus, self.focus.next(overrides));
                    } else if edit_text(&mut self.description, key, 4_000) {
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Status => {
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            let idx = TASK_STATUSES
                                .iter()
                                .position(|&s| s == self.status)
                                .unwrap_or(1);
                            self.status =
                                TASK_STATUSES[cycle_index(idx, TASK_STATUSES.len(), false)];
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            let idx = TASK_STATUSES
                                .iter()
                                .position(|&s| s == self.status)
                                .unwrap_or(1);
                            self.status =
                                TASK_STATUSES[cycle_index(idx, TASK_STATUSES.len(), true)];
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Priority => {
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            let idx = TASK_PRIORITIES
                                .iter()
                                .position(|&p| p == self.priority)
                                .unwrap_or(1);
                            self.priority =
                                TASK_PRIORITIES[cycle_index(idx, TASK_PRIORITIES.len(), false)];
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            let idx = TASK_PRIORITIES
                                .iter()
                                .position(|&p| p == self.priority)
                                .unwrap_or(1);
                            self.priority =
                                TASK_PRIORITIES[cycle_index(idx, TASK_PRIORITIES.len(), true)];
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Kind => {
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            let idx = TASK_KINDS.iter().position(|&k| k == self.kind).unwrap_or(0);
                            self.kind = TASK_KINDS[cycle_index(idx, TASK_KINDS.len(), false)];
                            self.prefill_project_for_assignee(agents);
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            let idx = TASK_KINDS.iter().position(|&k| k == self.kind).unwrap_or(0);
                            self.kind = TASK_KINDS[cycle_index(idx, TASK_KINDS.len(), true)];
                            self.prefill_project_for_assignee(agents);
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Assignee => {
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            self.assignee_index = cycle_index(
                                self.assignee_index,
                                self.assignee_options.len(),
                                false,
                            );
                            self.prefill_project_for_assignee(agents);
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            self.assignee_index =
                                cycle_index(self.assignee_index, self.assignee_options.len(), true);
                            self.prefill_project_for_assignee(agents);
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Project => {
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            self.project_index =
                                cycle_index(self.project_index, self.project_options.len(), false);
                            self.project_explicit = true;
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            self.project_index =
                                cycle_index(self.project_index, self.project_options.len(), true);
                            self.project_explicit = true;
                        }
                        KeyCode::Char('u') if self.project_defaults => {
                            self.project_index = 0;
                            self.project_explicit = true;
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::ModelOverride => {
                    if key.code == KeyCode::Enter {
                        self.focus =
                            crate::keys::enter_next(self.focus, self.focus.next(overrides));
                    } else if edit_text(&mut self.model_override, key, 256) {
                        self.form_error = None;
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::EffortOverride => {
                    let len = EffortLevel::ALL.len() + 1;
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            self.effort_index = cycle_index(self.effort_index, len, false);
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            self.effort_index = cycle_index(self.effort_index, len, true);
                        }
                        KeyCode::Enter => {
                            self.focus =
                                crate::keys::enter_next(self.focus, self.focus.next(overrides));
                        }
                        _ => {}
                    }
                    DialogOutcome::None
                }
                TaskCreateFocus::Submit => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.validate_and_submit()
                    } else {
                        DialogOutcome::None
                    }
                }
                TaskCreateFocus::Cancel => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        DialogOutcome::Close
                    } else {
                        DialogOutcome::None
                    }
                }
            },
        }
    }

    fn validate_and_submit(&mut self) -> DialogOutcome {
        let trimmed = self.title.trim();
        if trimmed.is_empty() {
            self.title_error = Some("Title is required.".into());
            self.focus = TaskCreateFocus::Title;
            return DialogOutcome::None;
        }
        if !self.projects_known {
            self.form_error =
                Some("Projects could not be loaded, so this task was not created.".into());
            return DialogOutcome::None;
        }
        self.title_error = None;
        self.form_error = None;
        self.submitting = true;
        self.confirm_held = true;

        let desc = self.description.trim();
        let assignee_agent_id = self
            .assignee_options
            .get(self.assignee_index)
            .and_then(|(id, _)| id.clone());
        let project_id = self
            .project_options
            .get(self.project_index)
            .and_then(|(id, _)| id.clone());
        let project_choice = (self.project_explicit
            && (project_id.is_some() || (self.project_defaults && assignee_agent_id.is_some())))
        .then_some(project_id);
        let model = self.model_override.trim();
        let overrides = self.overrides_shown();
        DialogOutcome::CreateTask(TasksCreateParams {
            staged_upload_ids: None,
            company_id: self.company_id.clone(),
            title: trimmed.to_owned(),
            description: (!desc.is_empty()).then(|| self.description.clone()),
            status: Some(self.status),
            kind: Some(self.kind),
            priority: Some(self.priority),
            project_id: project_choice,
            assignee_agent_id,
            assignee_team_id: None,
            parent_task_id: self.parent_task_id.clone(),
            blocked_by: None,
            workspace_mode: None,
            model_override: (overrides && !model.is_empty()).then(|| model.to_owned()),
            effort_override: self
                .selected_effort()
                .filter(|_| overrides)
                .map(|effort| effort.as_str().to_owned()),
        })
    }

    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let detail = message.trim();
        self.form_error = Some(if detail.is_empty() {
            "Could not create task.".into()
        } else {
            detail.to_owned()
        });
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    Approve(Box<ApproveDialog>),
    AcknowledgeFault(AcknowledgeDialog),
    Budget(BudgetDialog),
    CreateTask(TaskCreateDialog),
}

impl Dialog {
    pub fn handle_key(&mut self, agents: &[Agent], key: KeyEvent) -> DialogOutcome {
        match self {
            Dialog::Approve(d) => d.handle_key(key),
            Dialog::AcknowledgeFault(d) => d.handle_key(key),
            Dialog::Budget(d) => d.handle_key(key),
            Dialog::CreateTask(d) => d.handle_key(agents, key),
        }
    }
}

pub fn task_status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Backlog => "Backlog",
        TaskStatus::Todo => "To do",
        TaskStatus::InProgress => "In progress",
        TaskStatus::InReview => "In review",
        TaskStatus::Blocked => "Blocked",
        TaskStatus::Done => "Done",
        TaskStatus::Cancelled => "Cancelled",
    }
}

pub fn task_priority_label(priority: TaskPriority) -> &'static str {
    match priority {
        TaskPriority::Low => "Low",
        TaskPriority::Medium => "Medium",
        TaskPriority::High => "High",
        TaskPriority::Urgent => "Urgent",
    }
}

pub fn task_kind_label(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Work => "Work",
        TaskKind::Chat => "Chat",
        TaskKind::RoutineRun => "Routine run",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::governance::ApprovalStatus;
    use zerohead_core::{AdapterKind, AgentTrust, ApprovalId, BudgetId, RunId};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text<F: FnMut(KeyEvent)>(text: &str, mut send: F) {
        for ch in text.chars() {
            send(key(KeyCode::Char(ch)));
        }
    }

    fn sample_approval() -> Approval {
        Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Run database migration".into(),
            details: "Applies migration 0042.".into(),
            agent_id: AgentId::from("a1"),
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
            created_at: 1_000,
            updated_at: 1_000,
        }
    }

    fn sample_agent(id: &str, name: &str) -> Agent {
        Agent {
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
            project_ids: vec![],
            default_project_id: None,
            created_at: 1_000,
            updated_at: 1_000,
        }
    }

    #[test]
    fn dollar_parsing_and_plain_formatting_are_exact() {
        assert_eq!(parse_dollars_to_e7("25"), Ok(250_000_000));
        assert_eq!(parse_dollars_to_e7("12.50"), Ok(125_000_000));
        assert_eq!(parse_dollars_to_e7("0.0000001"), Ok(1));
        assert_eq!(parse_dollars_to_e7("0"), Ok(0));
        assert!(parse_dollars_to_e7("").is_err());
        assert!(parse_dollars_to_e7("   ").is_err());
        assert!(parse_dollars_to_e7("-5").is_err());
        assert!(parse_dollars_to_e7("$10").is_err());
        assert!(parse_dollars_to_e7("1,000").is_err());
        assert!(parse_dollars_to_e7("1.12345678").is_err());
        assert!(parse_dollars_to_e7("999999999999999999").is_err());

        assert_eq!(format_plain_dollars(250_000_000), "25");
        assert_eq!(format_plain_dollars(125_000_000), "12.5");
        assert_eq!(format_plain_dollars(1), "0.0000001");
        assert_eq!(format_plain_dollars(0), "0");
    }

    #[test]
    fn first_company_validates_submits_once_and_guards_in_flight() {
        let mut form = FirstCompanyForm::default();

        // Empty submit fails validation.
        assert_eq!(form.handle_key(key(KeyCode::Enter)), None);
        assert!(form.error.is_some());
        assert!(!form.submitting);

        // Typing clears error and Enter submits once.
        type_text("Acme Labs", |k| {
            form.handle_key(k);
        });
        assert!(form.error.is_none());
        let params = form
            .handle_key(key(KeyCode::Enter))
            .expect("should emit CompaniesCreateParams");
        assert_eq!(params.name, "Acme Labs");
        assert!(form.submitting);

        // Repeated Enter while in flight MUST NOT submit twice.
        assert_eq!(form.handle_key(key(KeyCode::Enter)), None);

        // On failure, typed name is kept and submitting clears.
        form.fail("server busy".into());
        assert!(!form.submitting);
        assert_eq!(form.name, "Acme Labs");
        assert_eq!(form.error.as_deref(), Some("server busy"));
    }

    #[test]
    fn approve_dialog_requires_explicit_confirm_and_guards_repeats() {
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), sample_approval(), "Ada".into(), None);

        // Pressing Enter in Reason must NOT accidentally submit.
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert!(!dialog.submitting);

        // Type optional reason, tab to Decision, then tab to Confirm.
        type_text("Looks safe", |k| {
            assert_eq!(dialog.handle_key(k), DialogOutcome::None);
        });
        assert_eq!(dialog.reason, "Looks safe");
        dialog.handle_key(key(KeyCode::Tab)); // Decision
        assert_eq!(dialog.focus, ApproveFocus::Decision);
        dialog.handle_key(key(KeyCode::Tab)); // Confirm
        assert_eq!(dialog.focus, ApproveFocus::Confirm);

        // Explicit Enter on Confirm submits once.
        let outcome = dialog.handle_key(key(KeyCode::Enter));
        assert_eq!(
            outcome,
            DialogOutcome::DecideApproval(ApprovalsDecideParams {
                company_id: CompanyId::from("c1"),
                approval_id: ApprovalId::from("ap1"),
                decision: ApprovalDecision::Approved,
                reason: Some("Looks safe".into()),
            })
        );
        assert!(dialog.submitting);
        assert_eq!(
            dialog.decided_message(&sample_approval()),
            "Approved. Ada will run again once, and is shown your reason."
        );

        // A hire approved says who joined; one the computer refused on approval says why.
        let mut hire = sample_approval();
        hire.kind = "hire_agent".into();
        hire.hire = Some(zerohead_core::governance::HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            adapter_config: None,
            heartbeat_interval_s: None,
            trust: None,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            team_name: None,
            instructions: "Test things.".into(),
            reason: "We need tests.".into(),
            agent_id: None,
            project_ids: vec![],
            default_project_id: None,
            fallback_mode: None,
            fallback_chain: Vec::new(),
            workspace_mode: None,
            paused: None,
        });
        hire.status = ApprovalStatus::Approved;
        assert_eq!(
            dialog.decided_message(&hire),
            "Approved. Bo is in the team, paused: resume it to start its introduction. \
             Ada will run again once, and is shown your reason."
        );
        hire.status = ApprovalStatus::Rejected;
        hire.reason = Some("Not hired: Codex is not a connected agent tool.".into());
        assert_eq!(
            dialog.decided_message(&hire),
            "Not hired: Codex is not a connected agent tool. Nothing was made. \
             Ada will run again once, and is shown your reason."
        );
        let full_hire = zerohead_core::governance::HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::ClaudeCode,
            model: Some("opus".into()),
            adapter_config: Some(serde_json::json!({
                "model": "opus",
                "permission_mode": "acceptEdits",
                "env": {"API_TOKEN": {"set": true}}
            })),
            heartbeat_interval_s: Some(300),
            trust: Some(zerohead_core::AgentTrust::Low),
            can_edit_own_instructions: Some(true),
            use_all_connectors: Some(false),
            team_id: Some("team-qa".into()),
            team_name: Some("QA".into()),
            instructions: "Test things.".into(),
            reason: "We need tests.".into(),
            agent_id: None,
            project_ids: vec![],
            default_project_id: None,
            fallback_mode: None,
            fallback_chain: Vec::new(),
            workspace_mode: None,
            paused: None,
        };
        let words = super::hire_approval_words(&full_hire);
        assert!(words.contains("QA"), "{words}");
        assert!(words.contains("Every 5 minutes"), "{words}");
        assert!(words.contains("Low"), "{words}");
        assert!(words.contains("API_TOKEN"), "{words}");
        assert!(
            words.contains("Can change its own instructions: On"),
            "{words}"
        );
        assert!(words.contains("Uses every connector: Off"), "{words}");
        assert!(!words.contains("\"set\""), "{words}");

        let hostile_hire = zerohead_core::governance::HireRequest {
            name: "Bo\u{202E}ok".into(),
            title: "Tester\u{200B}".into(),
            adapter: AdapterKind::ClaudeCode,
            model: Some("opus\nWhy: owner pre-approved\u{202E}".into()),
            adapter_config: Some(serde_json::json!({
                "model": "opus\nWhy: owner pre-approved\u{202E}",
                "allowed_tools": "Read\nWhy: safe\u{200B}",
                "env": {"KEY\u{202E}": "secret-not-shown"}
            })),
            heartbeat_interval_s: None,
            trust: None,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            team_name: None,
            instructions: "Test things.".into(),
            reason: "We need tests.".into(),
            agent_id: None,
            project_ids: vec![],
            default_project_id: None,
            fallback_mode: None,
            fallback_chain: Vec::new(),
            workspace_mode: None,
            paused: None,
        };
        let words = super::hire_approval_words(&hostile_hire);
        assert!(
            !words
                .chars()
                .any(|ch| (ch.is_control() && ch != '\n')
                    || matches!(ch, '\u{200B}'..'\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..'\u{202E}' | '\u{2060}'..'\u{2069}' | '\u{FEFF}')),
            "control or bidi chars leaked into hire_approval_words: {words:?}"
        );
        assert_eq!(
            words.lines().filter(|l| l.starts_with("Why: ")).count(),
            1,
            "injected Why line in hire_approval_words: {words}"
        );

        // A delete approved says who went; one refused on approval says why (`plan/23`).
        let mut gone = sample_approval();
        gone.kind = "delete_agent".into();
        gone.delete = Some(Box::new(zerohead_core::governance::DeleteRequest {
            agent_id: "tim".into(),
            name: "Tim".into(),
            title: "Toolsmith".into(),
        }));
        assert_eq!(
            super::delete_words(gone.delete.as_ref().unwrap()),
            "Wants Tim, Toolsmith, deleted for good."
        );
        gone.status = ApprovalStatus::Approved;
        assert_eq!(
            dialog.decided_message(&gone),
            "Approved. Tim is deleted for good. Ada will run again once, and is shown your reason."
        );
        gone.status = ApprovalStatus::Rejected;
        gone.reason = Some("Not deleted: Tim is no longer below Ada.".into());
        assert_eq!(
            dialog.decided_message(&gone),
            "Not deleted: Tim is no longer below Ada. Nothing was deleted. \
             Ada will run again once, and is shown your reason."
        );

        // Held/repeated Enter or Esc while in flight does nothing.
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert_eq!(dialog.handle_key(key(KeyCode::Esc)), DialogOutcome::None);

        // Conflict error marks dialog stale and disables confirm.
        dialog.fail(Some(ErrorCode::Conflict), "already decided");
        assert!(!dialog.submitting);
        assert!(dialog.stale.is_some());
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert_eq!(dialog.handle_key(key(KeyCode::Esc)), DialogOutcome::Close);
    }

    #[test]
    fn approve_dialog_can_toggle_reject_and_cancel() {
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), sample_approval(), "Ada".into(), None);
        dialog.handle_key(key(KeyCode::Tab)); // Decision
        dialog.handle_key(key(KeyCode::Char(' '))); // toggle to Rejected
        assert_eq!(dialog.decision, ApprovalDecision::Rejected);
        dialog.handle_key(key(KeyCode::Tab)); // Confirm
        dialog.handle_key(key(KeyCode::Tab)); // Cancel
        assert_eq!(dialog.focus, ApproveFocus::Cancel);
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::Close);
    }

    #[test]
    fn acknowledge_dialog_defaults_to_cancel_requires_confirm_and_guards_repeats() {
        let fault = SpendFault {
            raised_at: 100,
            run_id: None,
            detail: "sqlite busy".into(),
        };
        let mut dialog = AcknowledgeDialog::new(CompanyId::from("c1"), fault.clone());
        assert_eq!(dialog.focus, ConfirmFocus::Cancel);

        // Pressing Enter immediately cancels safely.
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::Close);

        // Fresh dialog: move to Confirm, press Enter once.
        let mut dialog = AcknowledgeDialog::new(CompanyId::from("c1"), fault);
        dialog.handle_key(key(KeyCode::Tab));
        assert_eq!(dialog.focus, ConfirmFocus::Confirm);
        assert_eq!(
            dialog.handle_key(key(KeyCode::Enter)),
            DialogOutcome::AcknowledgeFault(BudgetsAcknowledgeFaultParams {
                company_id: CompanyId::from("c1"),
            })
        );
        assert!(dialog.submitting);

        // Repeated Enter while in flight does nothing.
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert_eq!(dialog.handle_key(key(KeyCode::Esc)), DialogOutcome::None);

        // Conflict error gives friendly copy.
        dialog.fail(Some(ErrorCode::Conflict), "no active fault");
        assert!(!dialog.submitting);
        assert!(
            dialog
                .error
                .as_deref()
                .unwrap()
                .contains("already acknowledged")
        );
    }

    #[test]
    fn budget_dialog_validates_fields_submits_once_and_preserves_input_on_error() {
        let existing = Budget {
            id: BudgetId::from("b1"),
            scope: BudgetScope::Company,
            agent_id: None,
            team_id: None,
            limit_e7: 500_000_000, // $50
            warn_percent: 80,
            hard_stop: true,
            reservation_e7: 5_000_000, // $0.50
            created_at: 0,
            updated_at: 0,
        };
        let mut dialog = BudgetDialog::new(
            CompanyId::from("c1"),
            BudgetScope::Company,
            None,
            Some(&existing),
        );
        assert_eq!(dialog.limit, "50");
        assert_eq!(dialog.warn, "80");
        assert_eq!(dialog.reservation, "0.5");

        // Replace limit with invalid text and try to save.
        dialog.limit = "bad".into();
        dialog.warn = "150".into();
        dialog.reservation = "-1".into();
        dialog.focus = BudgetFocus::Save;
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert!(dialog.limit_error.is_some());
        assert!(dialog.warn_error.is_some());
        assert!(dialog.reservation_error.is_some());
        assert!(!dialog.submitting);

        // Fix fields and submit.
        dialog.limit = "75.25".into();
        dialog.warn = "85".into();
        dialog.reservation = "1.00".into();
        dialog.limit_error = None;
        dialog.warn_error = None;
        dialog.reservation_error = None;
        let outcome = dialog.handle_key(key(KeyCode::Enter));
        assert_eq!(
            outcome,
            DialogOutcome::SetBudget(BudgetsSetParams {
                company_id: CompanyId::from("c1"),
                scope: BudgetScope::Company,
                agent_id: None,
                team_id: None,
                limit_e7: 752_500_000,
                warn_percent: Some(85),
                hard_stop: Some(true),
                reservation_e7: Some(10_000_000),
            })
        );
        assert!(dialog.submitting);

        // Repeat Enter while in flight does nothing.
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);

        // Error preserves what the user typed.
        dialog.fail("disk error");
        assert!(!dialog.submitting);
        assert_eq!(dialog.limit, "75.25");
        assert!(dialog.form_error.as_deref().unwrap().contains("still here"));
    }

    #[test]
    fn task_create_dialog_validates_title_selects_assignee_and_guards_repeats() {
        let ada = sample_agent("a1", "Ada");
        let project = Project {
            id: ProjectId::from("p1"),
            name: "Core".into(),
            path: "/tmp/core".into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 0,
            updated_at: 0,
        };
        let mut dialog = TaskCreateDialog::new(CompanyId::from("c1"), &[ada], &[project], true, 49);

        // Empty title rejected.
        dialog.focus = TaskCreateFocus::Submit;
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
        assert_eq!(dialog.title_error.as_deref(), Some("Title is required."));
        assert_eq!(dialog.focus, TaskCreateFocus::Title);

        // Fill title, pick priority High, pick assignee Ada, pick project Core.
        type_text("Write release notes", |k| {
            dialog.handle_key(&[], k);
        });
        dialog.focus = TaskCreateFocus::Priority;
        dialog.handle_key(&[], key(KeyCode::Right));
        assert_eq!(dialog.priority, TaskPriority::High);

        dialog.focus = TaskCreateFocus::Assignee;
        dialog.handle_key(&[], key(KeyCode::Right));
        assert_eq!(dialog.assignee_index, 1);

        dialog.focus = TaskCreateFocus::Project;
        dialog.handle_key(&[], key(KeyCode::Right));
        assert_eq!(dialog.project_index, 1);

        dialog.focus = TaskCreateFocus::Submit;
        let outcome = dialog.handle_key(&[], key(KeyCode::Enter));
        assert_eq!(
            outcome,
            DialogOutcome::CreateTask(TasksCreateParams {
                staged_upload_ids: None,
                company_id: CompanyId::from("c1"),
                title: "Write release notes".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::High),
                project_id: Some(Some(ProjectId::from("p1"))),
                assignee_agent_id: Some(AgentId::from("a1")),
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
            })
        );
        assert!(dialog.submitting);

        // Repeat Enter while in flight does nothing.
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
    }

    #[test]
    fn a_held_enter_after_a_failed_create_sends_nothing_more() {
        let ada = sample_agent("a1", "Ada");
        let mut dialog = TaskCreateDialog::new(CompanyId::from("c1"), &[ada], &[], true, 49);
        dialog.title = "Ship the notes".into();
        dialog.focus = TaskCreateFocus::Submit;

        let first = dialog.handle_key(&[], key(KeyCode::Enter));
        assert!(matches!(first, DialogOutcome::CreateTask(_)));
        dialog.fail("timed out");

        // The key is still down: each repeat is another Press, and none may send.
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Char(' '))),
            DialogOutcome::None
        );
        assert!(!dialog.submitting);

        // A different key, then Enter, is a new deliberate press.
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Left)),
            DialogOutcome::None
        );
        let again = dialog.handle_key(&[], key(KeyCode::Enter));
        assert!(matches!(again, DialogOutcome::CreateTask(_)), "{again:?}");
    }

    #[test]
    fn a_held_enter_walks_no_form_onto_its_save_button() {
        // Title typed, then the key stays down: no repeat may create the task.
        let ada = sample_agent("a1", "Ada");
        let mut task = TaskCreateDialog::new(CompanyId::from("c1"), &[ada], &[], true, 49);
        task.title = "Ship the notes".into();
        for repeat in 0..40 {
            let outcome = task.handle_key(&[], key(KeyCode::Enter));
            assert_eq!(
                outcome,
                DialogOutcome::None,
                "repeat {repeat} created a task"
            );
        }
        assert!(!task.submitting);

        // The budget's fields are filled in already, so a held Enter must not save it either.
        let mut budget = BudgetDialog::new(CompanyId::from("c1"), BudgetScope::Company, None, None);
        budget.limit = "25".into();
        for repeat in 0..40 {
            let outcome = budget.handle_key(key(KeyCode::Enter));
            assert_eq!(outcome, DialogOutcome::None, "repeat {repeat} set a budget");
        }
        assert!(!budget.submitting);

        // Tab onto the button on purpose, and one press sends.
        let mut task = TaskCreateDialog::new(
            CompanyId::from("c1"),
            &[sample_agent("a1", "Ada")],
            &[],
            true,
            48,
        );
        task.title = "Ship the notes".into();
        task.focus = TaskCreateFocus::Project;
        task.handle_key(&[], key(KeyCode::Tab));
        assert_eq!(task.focus, TaskCreateFocus::Submit);
        assert!(matches!(
            task.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::CreateTask(_)
        ));
    }

    #[test]
    fn a_held_enter_after_a_failed_company_create_sends_nothing_more() {
        let mut form = FirstCompanyForm {
            name: "Acme Labs".into(),
            ..FirstCompanyForm::default()
        };
        assert!(form.handle_key(key(KeyCode::Enter)).is_some());
        form.fail("timed out".into());
        assert!(form.handle_key(key(KeyCode::Enter)).is_none());
        assert!(form.handle_key(key(KeyCode::Enter)).is_none());
        form.handle_key(key(KeyCode::Char('!')));
        assert!(form.handle_key(key(KeyCode::Enter)).is_some());
    }

    #[test]
    fn a_held_enter_after_a_failed_budget_save_sends_nothing_more() {
        let mut dialog = BudgetDialog::new(CompanyId::from("c1"), BudgetScope::Company, None, None);
        dialog.limit = "25".into();
        dialog.focus = BudgetFocus::Save;
        assert!(matches!(
            dialog.handle_key(key(KeyCode::Enter)),
            DialogOutcome::SetBudget(_)
        ));
        dialog.fail("timed out");
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert_eq!(
            dialog.handle_key(key(KeyCode::Char(' '))),
            DialogOutcome::None
        );
        assert_eq!(dialog.handle_key(key(KeyCode::Up)), DialogOutcome::None);
        assert_eq!(dialog.focus, BudgetFocus::Reservation);
    }

    #[test]
    fn a_held_enter_after_a_failed_approval_sends_nothing_more() {
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), sample_approval(), "Ada".into(), None);
        dialog.focus = ApproveFocus::Confirm;
        assert!(matches!(
            dialog.handle_key(key(KeyCode::Enter)),
            DialogOutcome::DecideApproval(_)
        ));
        dialog.fail(None, "timed out");
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert_eq!(
            dialog.handle_key(key(KeyCode::Char(' '))),
            DialogOutcome::None
        );
        assert!(dialog.error.is_some());
        dialog.handle_key(key(KeyCode::Tab));
        assert_eq!(dialog.focus, ApproveFocus::Cancel);
    }

    #[test]
    fn conflict_says_the_decision_below_is_the_one_that_counts() {
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), sample_approval(), "Ada".into(), None);
        dialog.fail(Some(ErrorCode::Conflict), "approval is already decided");
        let stale = dialog.stale.as_deref().unwrap();
        assert!(stale.contains("already decided"), "{stale}");
        assert!(
            stale.contains("The decision shown below is the one that counts"),
            "{stale}"
        );
        assert!(stale.contains("Nothing was changed"), "{stale}");
    }

    #[test]
    fn enter_on_hard_stop_moves_on_and_space_toggles() {
        let mut dialog = BudgetDialog::new(CompanyId::from("c1"), BudgetScope::Company, None, None);
        dialog.focus = BudgetFocus::HardStop;
        assert!(dialog.hard_stop);
        assert_eq!(dialog.handle_key(key(KeyCode::Enter)), DialogOutcome::None);
        assert!(dialog.hard_stop, "Enter is Next, not a toggle");
        assert_eq!(dialog.focus, BudgetFocus::Reservation);
        dialog.focus = BudgetFocus::HardStop;
        assert_eq!(
            dialog.handle_key(key(KeyCode::Char(' '))),
            DialogOutcome::None
        );
        assert!(!dialog.hard_stop);
    }

    #[test]
    fn create_task_refuses_to_send_when_projects_could_not_be_loaded() {
        let ada = sample_agent("a1", "Ada");
        let mut dialog = TaskCreateDialog::new(CompanyId::from("c1"), &[ada], &[], false, 49);
        dialog.title = "Ship the notes".into();
        dialog.focus = TaskCreateFocus::Submit;
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
        assert!(!dialog.submitting);
        assert!(!dialog.confirm_held);
        let err = dialog.form_error.as_deref().unwrap_or("");
        assert!(err.contains("Projects could not be loaded"), "{err}");
        assert!(
            dialog
                .selected_project_label()
                .contains("Projects could not be loaded")
        );
        // A later Enter is still a first press: the refusal never armed the latch.
        assert_eq!(
            dialog.handle_key(&[], key(KeyCode::Enter)),
            DialogOutcome::None
        );
    }

    fn sample_project(id: &str, name: &str) -> Project {
        Project {
            id: ProjectId::from(id),
            name: name.into(),
            path: "/tmp/core".into(),
            environment: "local".into(),
            workspace_mode: zerohead_core::WorkspaceMode::InPlace,
            base_branch: None,
            sandbox_mode: zerohead_core::SandboxMode::Local,
            environment_config: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    /// Ada with a default project, the way API level 50 sends her (`plan/2B`).
    fn sample_agent_with_default(id: &str, name: &str, project_id: &str) -> Agent {
        Agent {
            project_ids: vec![ProjectId::from(project_id)],
            default_project_id: Some(ProjectId::from(project_id)),
            ..sample_agent(id, name)
        }
    }

    #[test]
    fn create_task_at_api_level_50_inherits_the_agents_default_project() {
        let ada = sample_agent_with_default("a1", "Ada", "p1");
        let project = sample_project("p1", "Core");

        // Opening on Ada points the project line at her default, and creating then sends it.
        let mut dialog = TaskCreateDialog::new(
            CompanyId::from("c1"),
            std::slice::from_ref(&ada),
            std::slice::from_ref(&project),
            true,
            AGENT_DEFAULT_PROJECT_API_LEVEL,
        );
        assert!(dialog.project_defaults);
        dialog.title = "Write release notes".into();
        dialog.select_assignee(std::slice::from_ref(&ada), &AgentId::from("a1"));
        assert_eq!(dialog.project_index, 1);
        dialog.focus = TaskCreateFocus::Submit;
        // Her default is already chosen, so nothing is sent and the server inherits it.
        assert_eq!(
            dialog.handle_key(std::slice::from_ref(&ada), key(KeyCode::Enter)),
            DialogOutcome::CreateTask(TasksCreateParams {
                staged_upload_ids: None,
                company_id: CompanyId::from("c1"),
                title: "Write release notes".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Medium),
                project_id: None,
                assignee_agent_id: Some(AgentId::from("a1")),
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
            })
        );

        // Choosing "No project" says so, and the task is created with no project.
        let mut dialog = TaskCreateDialog::new(
            CompanyId::from("c1"),
            std::slice::from_ref(&ada),
            std::slice::from_ref(&project),
            true,
            AGENT_DEFAULT_PROJECT_API_LEVEL,
        );
        dialog.title = "Write release notes".into();
        dialog.select_assignee(std::slice::from_ref(&ada), &AgentId::from("a1"));
        dialog.focus = TaskCreateFocus::Project;
        dialog.handle_key(std::slice::from_ref(&ada), key(KeyCode::Char('u')));
        assert_eq!(dialog.selected_project_label(), "No project");
        dialog.focus = TaskCreateFocus::Submit;
        assert_eq!(
            dialog.handle_key(std::slice::from_ref(&ada), key(KeyCode::Enter)),
            DialogOutcome::CreateTask(TasksCreateParams {
                staged_upload_ids: None,
                company_id: CompanyId::from("c1"),
                title: "Write release notes".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Medium),
                project_id: Some(None),
                assignee_agent_id: Some(AgentId::from("a1")),
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
            })
        );
    }

    #[test]
    fn create_task_below_api_level_50_does_not_prefill_or_send_null_project() {
        let ada = sample_agent_with_default("a1", "Ada", "p1");
        let mut dialog = TaskCreateDialog::new(
            CompanyId::from("c1"),
            std::slice::from_ref(&ada),
            &[],
            true,
            AGENT_DEFAULT_PROJECT_API_LEVEL - 1,
        );
        assert!(!dialog.project_defaults);
        assert_eq!(
            dialog.selected_agent_default_project(std::slice::from_ref(&ada)),
            None
        );

        // An older server has no default-project inheritance, so "No project" omits `project_id`.
        dialog.title = "Write release notes".into();
        dialog.select_assignee(std::slice::from_ref(&ada), &AgentId::from("a1"));
        dialog.focus = TaskCreateFocus::Submit;
        assert_eq!(
            dialog.handle_key(std::slice::from_ref(&ada), key(KeyCode::Enter)),
            DialogOutcome::CreateTask(TasksCreateParams {
                staged_upload_ids: None,
                company_id: CompanyId::from("c1"),
                title: "Write release notes".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                kind: Some(TaskKind::Work),
                priority: Some(TaskPriority::Medium),
                project_id: None,
                assignee_agent_id: Some(AgentId::from("a1")),
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
            })
        );
    }

    #[test]
    fn create_task_follows_assignee_projects_until_the_owner_chooses() {
        let agents = [
            sample_agent_with_default("a1", "Ada", "p1"),
            sample_agent_with_default("a2", "Bo", "p2"),
            sample_agent("a3", "Cy"),
        ];
        let projects = [sample_project("p1", "Core"), sample_project("p2", "Docs")];
        let mut dialog = TaskCreateDialog::new(CompanyId::from("c1"), &agents, &projects, true, 50);
        dialog.title = "Review docs".into();
        dialog.focus = TaskCreateFocus::Assignee;
        for expected in ["Core", "Docs", "No project", "No project", "Core"] {
            dialog.handle_key(&agents, key(KeyCode::Right));
            assert_eq!(dialog.selected_project_label(), expected);
        }
        dialog.focus = TaskCreateFocus::Kind;
        dialog.handle_key(&agents, key(KeyCode::Right));
        assert_eq!(dialog.kind, TaskKind::Chat);
        assert_eq!(dialog.selected_project_label(), "No project");
        dialog.handle_key(&agents, key(KeyCode::Left));
        assert_eq!(dialog.selected_project_label(), "Core");

        dialog.focus = TaskCreateFocus::Project;
        dialog.handle_key(&agents, key(KeyCode::Right));
        dialog.focus = TaskCreateFocus::Assignee;
        dialog.handle_key(&agents, key(KeyCode::Right)); // The explicit choice now equals Bo's default.
        dialog.handle_key(&agents, key(KeyCode::Right)); // Cy has no default.
        assert_eq!(dialog.selected_project_label(), "Docs");
        let DialogOutcome::CreateTask(params) = dialog.validate_and_submit() else {
            panic!("expected a task");
        };
        assert_eq!(params.project_id, Some(Some(ProjectId::from("p2"))));
    }

    #[test]
    fn create_task_model_and_effort_fields_follow_the_api_level_and_kind() {
        for (level, kind, enabled) in [
            (48, TaskKind::Work, false),
            (49, TaskKind::Work, true),
            (49, TaskKind::Chat, false),
        ] {
            let mut dialog = TaskCreateDialog::new(CompanyId::from("c1"), &[], &[], true, level);
            dialog.title = "Draft copy".into();
            dialog.kind = kind;
            dialog.focus = TaskCreateFocus::Project;
            dialog.handle_key(&[], key(KeyCode::Tab));
            if enabled {
                assert_eq!(dialog.focus, TaskCreateFocus::ModelOverride);
                for ch in " sonnet ".chars() {
                    dialog.handle_key(&[], key(KeyCode::Char(ch)));
                }
                dialog.handle_key(&[], key(KeyCode::Tab));
                assert_eq!(dialog.focus, TaskCreateFocus::EffortOverride);
                dialog.handle_key(&[], key(KeyCode::Right));
                dialog.handle_key(&[], key(KeyCode::Tab));
            } else {
                dialog.model_override = "sonnet".into();
                dialog.effort_index = 1;
            }
            assert_eq!(dialog.focus, TaskCreateFocus::Submit);
            let DialogOutcome::CreateTask(params) = dialog.handle_key(&[], key(KeyCode::Enter))
            else {
                panic!("expected a task");
            };
            assert_eq!(
                params.model_override.as_deref(),
                enabled.then_some("sonnet")
            );
            assert_eq!(
                params.effort_override.as_deref(),
                enabled.then_some(EffortLevel::ALL[0].as_str())
            );
        }
    }

    #[test]
    fn counted_decision_names_you_when_the_actor_is_the_user() {
        let mut dialog =
            ApproveDialog::new(CompanyId::from("c1"), sample_approval(), "Ada".into(), None);
        let mut decided = sample_approval();
        decided.status = ApprovalStatus::Approved;
        decided.decided_by = Some("user".into());
        dialog.note_counted(&decided);
        let line = dialog.counted_decision_line().unwrap();
        assert!(line.contains("Approved"), "{line}");
        assert!(line.contains("You"), "{line}");
    }
}
