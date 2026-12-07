//! Composio triggers (`plan/11` §6, API level 12): the words of `web/src/lib/triggers.ts` and
//! the form that adds or changes a trigger. Every limit is the engine's; this only shows and
//! asks. The screen is a Composio app's page in Connectors (`connectors.rs`, `composio_ui.rs`).

use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Map, Value};
use zerohead_core::triggers::{
    TRIGGER_DEFAULT_PER_DAY, TRIGGER_DEFAULT_PER_HOUR, Trigger, TriggerCap, TriggerEvent,
    TriggerOutcome, TriggerResume, TriggerRule, TriggerType, TriggersCreateParams,
    TriggersUpdateParams,
};
use zerohead_core::{Agent, CompanyId, ConnectorId, TaskId, TriggerId};

use crate::keys::{WritesOnPress, cycle, edit_line, enter_next, held_confirm};

// ---- Words -----------------------------------------------------------------------

/// What became of one event.
pub fn describe_outcome(
    event: &TriggerEvent,
    task_number: impl Fn(&TaskId) -> Option<i64>,
) -> String {
    let n = event.task_id.as_ref().and_then(&task_number);
    let detail = event.detail.as_deref().filter(|d| !d.is_empty());
    match event.outcome {
        TriggerOutcome::Recorded => match detail {
            Some(d) => format!("Recorded: {d}"),
            None => "Recorded".into(),
        },
        TriggerOutcome::AddedToTask => match n {
            Some(n) => format!("Added to task #{n}"),
            None => "Added to a task".into(),
        },
        TriggerOutcome::CreatedTask => match n {
            Some(n) => format!("Created task #{n}"),
            None => "Created a task".into(),
        },
        TriggerOutcome::HeldByCap => "Held by its cap".into(),
        TriggerOutcome::OwnAction => "Recorded: it came from an agent's own action".into(),
        TriggerOutcome::NotHandled => match detail {
            Some(d) => format!("Not handled: {d}"),
            None => "Not handled".into(),
        },
    }
}

pub fn describe_rule(trigger: &Trigger, agent_name: Option<&str>) -> String {
    match (trigger.rule, agent_name) {
        (TriggerRule::Record, _) => "Records events".into(),
        (TriggerRule::CreateTask, Some(name)) => format!("Creates a task for {name}"),
        (TriggerRule::CreateTask, None) => "Creates a task".into(),
    }
}

fn tasks(n: u32) -> String {
    if n == 1 {
        "1 task".into()
    } else {
        format!("{n} tasks")
    }
}

pub fn describe_today(trigger: &Trigger) -> String {
    format!(
        "{} of {} today",
        trigger.tasks_today,
        tasks(trigger.per_day)
    )
}

/// Only a trigger that creates tasks and is not paused shows a hold.
pub fn shows_hold(trigger: &Trigger) -> bool {
    trigger.held.is_some() && trigger.rule == TriggerRule::CreateTask && !trigger.paused
}

fn limit_words(trigger: &Trigger) -> Option<String> {
    let held = trigger.held.as_ref()?;
    let when = match held.cap {
        TriggerCap::Day => "today",
        TriggerCap::Hour => "this hour",
    };
    Some(format!("reached its limit of {} {when}", tasks(held.limit)))
}

/// The hold and how it ends; `None` when the trigger is not held (or the hold is not shown).
pub fn describe_hold(trigger: &Trigger) -> Option<String> {
    let limit = limit_words(trigger)?;
    let held = trigger.held.as_ref()?;
    if !shows_hold(trigger) {
        return None;
    }
    let ends = match (trigger.resume, held.cap) {
        (TriggerResume::Owner, _) => "creates no task until you let it",
        (TriggerResume::Auto, TriggerCap::Day) => "creates tasks again when the day starts (UTC)",
        (TriggerResume::Auto, TriggerCap::Hour) => "creates tasks again within the hour",
    };
    Some(format!("R{}. It records events and {ends}.", &limit[1..]))
}

/// Home's line: "Gmail: new email reached its limit of 30 tasks today".
pub fn held_trigger_sentence(trigger: &Trigger, app_name: &str) -> String {
    let mut chars = trigger.name.chars();
    let name = match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect::<String>(),
        None => String::new(),
    };
    format!(
        "{app_name}: {name} {}",
        limit_words(trigger).unwrap_or_else(|| "is held".into())
    )
}

/// Home's line under it.
pub fn held_trigger_meta(trigger: &Trigger) -> &'static str {
    match trigger.resume {
        TriggerResume::Owner => "It keeps recording events and creates no task until you let it.",
        TriggerResume::Auto => {
            "It keeps recording events and creates tasks again when the hour or day turns."
        }
    }
}

pub const INTRO_START: &str = "A trigger takes events from ";
pub const INTRO_END: &str = ", such as a new email. It records each one, or creates one task for an agent and adds later events to that task while it is open.";
/// Shown with "Create a task", before the agent is chosen.
pub const CREATE_TASK_NOTE: &str = "An event then starts a run of the agent you choose. One task at a time: while it is open, later events are added to it and wake nobody. The caps below hold the trigger when they are reached.";
pub const RULES: [&str; 2] = ["Record it", "Create a task"];
pub const RESUMES: [&str; 2] = ["Wait for me", "Start again when the hour or day turns"];

// ---- The config form, from the type's JSON schema --------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigKind {
    Text,
    Number,
    Boolean,
    List,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigField {
    pub name: String,
    pub label: String,
    pub description: String,
    pub kind: ConfigKind,
    pub required: bool,
    pub initial: String,
}

/// The fields of a type's config: only the top level; required ones first.
pub fn config_fields(schema: &Value) -> Vec<ConfigField> {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let fields: Vec<ConfigField> = properties
        .iter()
        .map(|(name, prop)| {
            let kind = match prop.get("type").and_then(Value::as_str) {
                Some("integer" | "number") => ConfigKind::Number,
                Some("boolean") => ConfigKind::Boolean,
                Some("array") => ConfigKind::List,
                _ => ConfigKind::Text,
            };
            let initial = match prop.get("default") {
                None | Some(Value::Null) => String::new(),
                Some(Value::Array(items)) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
                Some(other) => plain(other),
            };
            let title = prop
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty());
            ConfigField {
                name: name.clone(),
                label: title.unwrap_or(name).to_owned(),
                description: prop
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                kind,
                required: required.contains(&name.as_str()),
                initial,
            }
        })
        .collect();
    let (mut first, rest): (Vec<_>, Vec<_>) = fields.into_iter().partition(|f| f.required);
    first.extend(rest);
    first
}

/// A value as the app's `String(value)` writes it.
fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The config to send, and the labels of required or unreadable fields. Empty fields are left
/// out. A number is sent as a whole number when it is one.
pub fn build_trigger_config(fields: &[ConfigField], values: &[String]) -> (Value, Vec<String>) {
    let mut config = Map::new();
    let mut missing = Vec::new();
    for (field, value) in fields.iter().zip(values) {
        let text = value.trim();
        if text.is_empty() {
            if field.required {
                missing.push(field.label.clone());
            }
            continue;
        }
        let value = match field.kind {
            ConfigKind::Number => {
                if let Ok(n) = text.parse::<i64>() {
                    Value::from(n)
                } else if let Some(n) = text
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .and_then(serde_json::Number::from_f64)
                {
                    Value::Number(n)
                } else {
                    missing.push(field.label.clone());
                    continue;
                }
            }
            ConfigKind::Boolean => Value::Bool(text == "true"),
            ConfigKind::List => Value::Array(
                text.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.to_owned()))
                    .collect(),
            ),
            ConfigKind::Text => Value::String(text.to_owned()),
        };
        config.insert(field.name.clone(), value);
    }
    (Value::Object(config), missing)
}

// ---- The form that adds or changes a trigger -------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    Text(String),
    /// A choice among `options`; for a yes/no config field the options are "Not set", "Yes", "No".
    Choice {
        options: Vec<String>,
        index: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub hint: String,
    pub value: FieldValue,
    /// Shown and sent only for "Create a task".
    pub create_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Field(usize),
    Send,
    Cancel,
}

impl WritesOnPress for Focus {
    fn writes(self) -> bool {
        self == Focus::Send
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Purpose {
    Add {
        connector_id: ConnectorId,
        slug: String,
        config: Vec<ConfigField>,
    },
    Change {
        trigger: Box<Trigger>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TriggerForm {
    pub purpose: Purpose,
    pub title: String,
    /// The type's description (Add), or the trigger's name (Change).
    pub intro: String,
    pub fields: Vec<Field>,
    /// Where Rule is in `fields`; the agent follows it.
    rule_at: usize,
    agent_ids: Vec<zerohead_core::AgentId>,
    pub focus: Focus,
    pub error: Option<String>,
    pub submitting: bool,
    pub held: bool,
}

/// What a key did to the form.
#[derive(Debug, Clone, PartialEq)]
pub enum FormOutcome {
    Stay,
    Close,
    Create(Box<TriggersCreateParams>),
    Update(Box<TriggersUpdateParams>),
}

fn text(label: &str, hint: &str, value: &str, create_only: bool) -> Field {
    Field {
        label: label.to_owned(),
        hint: hint.to_owned(),
        value: FieldValue::Text(value.to_owned()),
        create_only,
    }
}

fn choice(label: &str, options: Vec<String>, index: usize, create_only: bool) -> Field {
    Field {
        label: label.to_owned(),
        hint: String::new(),
        value: FieldValue::Choice { options, index },
        create_only,
    }
}

impl TriggerForm {
    /// Add a trigger of this type (`TriggersCard.tsx`'s Add trigger).
    pub fn add(connector_id: ConnectorId, kind: &TriggerType, agents: &[Agent]) -> Self {
        let config = config_fields(&kind.config);
        let mut fields: Vec<Field> = config
            .iter()
            .map(|f| {
                let label = if f.required {
                    f.label.clone()
                } else {
                    format!("{} (optional)", f.label)
                };
                let hint = if f.kind == ConfigKind::List {
                    format!("{} Separate items with commas.", f.description)
                        .trim()
                        .to_owned()
                } else {
                    f.description.clone()
                };
                match f.kind {
                    ConfigKind::Boolean => {
                        let index = match f.initial.as_str() {
                            "true" => 1,
                            "false" => 2,
                            _ => 0,
                        };
                        Field {
                            hint,
                            ..choice(
                                &label,
                                vec!["Not set".into(), "Yes".into(), "No".into()],
                                index,
                                false,
                            )
                        }
                    }
                    _ => text(&label, &hint, &f.initial, false),
                }
            })
            .collect();
        let rule_at = fields.len();
        fields.extend(Self::rule_fields(agents, None));
        Self {
            purpose: Purpose::Add {
                connector_id,
                slug: kind.slug.clone(),
                config,
            },
            title: format!("Add a trigger: {}", kind.name),
            intro: kind.description.clone(),
            fields,
            rule_at,
            agent_ids: agents.iter().map(|a| a.id.clone()).collect(),
            focus: Focus::Field(0),
            error: None,
            submitting: false,
            held: false,
        }
    }

    /// Change what a trigger does with an event. Its type and config stay as they are.
    pub fn change(trigger: &Trigger, agents: &[Agent]) -> Self {
        Self {
            title: "Change the trigger".into(),
            intro: trigger.name.clone(),
            fields: Self::rule_fields(agents, Some(trigger)),
            rule_at: 0,
            agent_ids: agents.iter().map(|a| a.id.clone()).collect(),
            purpose: Purpose::Change {
                trigger: Box::new(trigger.clone()),
            },
            focus: Focus::Field(0),
            error: None,
            submitting: false,
            held: false,
        }
    }

    fn rule_fields(agents: &[Agent], trigger: Option<&Trigger>) -> Vec<Field> {
        let mut names = vec!["Choose…".to_owned()];
        names.extend(agents.iter().map(|a| crate::memory_ui::clean(&a.name)));
        let agent_index = trigger
            .and_then(|t| t.agent_id.as_ref())
            .and_then(|id| agents.iter().position(|a| &a.id == id))
            .map_or(0, |i| i + 1);
        let rule = trigger.map_or(TriggerRule::Record, |t| t.rule);
        let resume = trigger.map_or(TriggerResume::Owner, |t| t.resume);
        vec![
            choice(
                "When an event comes",
                RULES.iter().map(|s| (*s).to_owned()).collect(),
                usize::from(rule == TriggerRule::CreateTask),
                false,
            ),
            choice("Agent", names, agent_index, true),
            text(
                "Task title (optional)",
                "Use {field} for a field of the event, such as `New email from {sender}`.",
                trigger.and_then(|t| t.template.as_deref()).unwrap_or(""),
                true,
            ),
            text(
                "Tasks an hour, at most",
                "",
                &trigger
                    .map_or(TRIGGER_DEFAULT_PER_HOUR, |t| t.per_hour)
                    .to_string(),
                true,
            ),
            text(
                "Tasks a day, at most",
                "60 at most.",
                &trigger
                    .map_or(TRIGGER_DEFAULT_PER_DAY, |t| t.per_day)
                    .to_string(),
                true,
            ),
            choice(
                "At a cap",
                RESUMES.iter().map(|s| (*s).to_owned()).collect(),
                usize::from(resume == TriggerResume::Auto),
                true,
            ),
        ]
    }

    fn choice_index(&self, at: usize) -> usize {
        match &self.fields[at].value {
            FieldValue::Choice { index, .. } => *index,
            FieldValue::Text(_) => 0,
        }
    }

    fn text_of(&self, at: usize) -> &str {
        match &self.fields[at].value {
            FieldValue::Text(t) => t,
            FieldValue::Choice { .. } => "",
        }
    }

    pub fn creates_tasks(&self) -> bool {
        self.choice_index(self.rule_at) == 1
    }

    pub fn shown(&self, i: usize) -> bool {
        !self.fields[i].create_only || self.creates_tasks()
    }

    fn ring(&self) -> Vec<Focus> {
        let mut ring: Vec<Focus> = (0..self.fields.len())
            .filter(|i| self.shown(*i))
            .map(Focus::Field)
            .collect();
        ring.extend([Focus::Send, Focus::Cancel]);
        ring
    }

    fn step(&mut self, forward: bool) -> Focus {
        let ring = self.ring();
        let at = ring.iter().position(|f| *f == self.focus).unwrap_or(0);
        ring[cycle(at, ring.len(), forward)]
    }

    pub fn send_label(&self) -> &'static str {
        match self.purpose {
            Purpose::Add { .. } => "Add trigger",
            Purpose::Change { .. } => "Save",
        }
    }

    pub fn busy_label(&self) -> &'static str {
        match self.purpose {
            Purpose::Add { .. } => "Adding…",
            Purpose::Change { .. } => "Saving…",
        }
    }

    pub fn key(&mut self, key: KeyEvent, company_id: &CompanyId) -> FormOutcome {
        if self.submitting || held_confirm(&mut self.held, key.code) {
            return FormOutcome::Stay;
        }
        match key.code {
            KeyCode::Esc => return FormOutcome::Close,
            KeyCode::Tab | KeyCode::Down => {
                self.focus = self.step(true);
                return FormOutcome::Stay;
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.focus = self.step(false);
                return FormOutcome::Stay;
            }
            _ => {}
        }
        match self.focus {
            Focus::Send if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) => {
                self.send(company_id)
            }
            Focus::Cancel if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) => {
                FormOutcome::Close
            }
            Focus::Send | Focus::Cancel => {
                if matches!(key.code, KeyCode::Left | KeyCode::Right) {
                    self.focus = if self.focus == Focus::Send {
                        Focus::Cancel
                    } else {
                        Focus::Send
                    };
                }
                FormOutcome::Stay
            }
            Focus::Field(i) => {
                if key.code == KeyCode::Enter {
                    // On to the next field, never onto the button that sends.
                    let next = self.step(true);
                    self.focus = enter_next(self.focus, next);
                    return FormOutcome::Stay;
                }
                // The task title takes 200 characters, as the app's; other fields 500.
                let max = if i == self.rule_at + 2 { 200 } else { 500 };
                match &mut self.fields[i].value {
                    FieldValue::Text(value) => {
                        if edit_line(value, key, max) {
                            self.error = None;
                        }
                    }
                    FieldValue::Choice { options, index } => match key.code {
                        KeyCode::Left => *index = cycle(*index, options.len(), false),
                        KeyCode::Right | KeyCode::Char(' ') => {
                            *index = cycle(*index, options.len(), true)
                        }
                        _ => {}
                    },
                }
                FormOutcome::Stay
            }
        }
    }

    fn reject(&mut self, message: impl Into<String>) -> FormOutcome {
        self.error = Some(message.into());
        FormOutcome::Stay
    }

    /// The caps, as whole numbers from 0 to 60 (the engine checks them again).
    fn caps(&self) -> Option<(u32, u32)> {
        let at = self.rule_at;
        let read = |i: usize| {
            self.text_of(i)
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n <= 60)
        };
        Some((read(at + 3)?, read(at + 4)?))
    }

    fn chosen_agent(&self) -> Option<zerohead_core::AgentId> {
        let index = self.choice_index(self.rule_at + 1);
        index
            .checked_sub(1)
            .and_then(|i| self.agent_ids.get(i).cloned())
    }

    fn template(&self) -> Option<String> {
        let t = self.text_of(self.rule_at + 2).trim();
        (!t.is_empty()).then(|| t.to_owned())
    }

    fn resume(&self) -> TriggerResume {
        if self.choice_index(self.rule_at + 5) == 1 {
            TriggerResume::Auto
        } else {
            TriggerResume::Owner
        }
    }

    fn send(&mut self, company_id: &CompanyId) -> FormOutcome {
        self.error = None;
        let creates = self.creates_tasks();
        let rule = if creates {
            TriggerRule::CreateTask
        } else {
            TriggerRule::Record
        };
        let caps = if creates {
            match self.caps() {
                Some(caps) => Some(caps),
                None => return self.reject("The caps are whole numbers from 0 to 60."),
            }
        } else {
            None
        };
        let outcome = match &self.purpose {
            Purpose::Add {
                connector_id,
                slug,
                config,
            } => {
                let values: Vec<String> = (0..config.len())
                    .map(|i| match &self.fields[i].value {
                        FieldValue::Text(t) => t.clone(),
                        FieldValue::Choice { index, .. } => match index {
                            1 => "true".into(),
                            2 => "false".into(),
                            _ => String::new(),
                        },
                    })
                    .collect();
                let (config, missing) = build_trigger_config(config, &values);
                if !missing.is_empty() {
                    return self.reject(format!("Fill in: {}.", missing.join(", ")));
                }
                let agent = self.chosen_agent();
                if creates && agent.is_none() {
                    return self.reject("Choose the agent its tasks go to.");
                }
                FormOutcome::Create(Box::new(TriggersCreateParams {
                    company_id: company_id.clone(),
                    connector_id: connector_id.clone(),
                    slug: slug.clone(),
                    config,
                    rule,
                    agent_id: if creates { agent } else { None },
                    template: if creates { self.template() } else { None },
                    per_hour: caps.map(|c| c.0),
                    per_day: caps.map(|c| c.1),
                    resume: creates.then(|| self.resume()),
                }))
            }
            Purpose::Change { trigger } => {
                let agent = self.chosen_agent();
                // "Choose…" keeps the agent only when it is not live (archived, so the list
                // cannot show it); a live agent un-chosen is refused, as when adding.
                let kept = trigger
                    .agent_id
                    .as_ref()
                    .is_some_and(|id| !self.agent_ids.contains(id));
                if creates && agent.is_none() && !kept {
                    return self.reject("Choose the agent its tasks go to.");
                }
                let mut params = TriggersUpdateParams {
                    company_id: company_id.clone(),
                    trigger_id: trigger.id.clone(),
                    paused: None,
                    rule: (rule != trigger.rule).then_some(rule),
                    agent_id: None,
                    template: None,
                    per_hour: None,
                    per_day: None,
                    resume: None,
                    release: None,
                };
                if creates {
                    if agent.is_some() && agent != trigger.agent_id {
                        params.agent_id = Some(agent);
                    }
                    let template = self.template();
                    if template != trigger.template {
                        params.template = Some(template);
                    }
                    if let Some((hour, day)) = caps {
                        params.per_hour = (hour != trigger.per_hour).then_some(hour);
                        params.per_day = (day != trigger.per_day).then_some(day);
                    }
                    let resume = self.resume();
                    params.resume = (resume != trigger.resume).then_some(resume);
                }
                let nothing = params.rule.is_none()
                    && params.agent_id.is_none()
                    && params.template.is_none()
                    && params.per_hour.is_none()
                    && params.per_day.is_none()
                    && params.resume.is_none();
                if nothing {
                    return self.reject("Nothing has changed.");
                }
                FormOutcome::Update(Box::new(params))
            }
        };
        self.submitting = true;
        self.held = true;
        outcome
    }

    /// The call failed: the form stays and the next deliberate press sends again.
    pub fn fail(&mut self, message: &str, fallback: &str) {
        self.submitting = false;
        self.error = Some(if message.trim().is_empty() {
            fallback.to_owned()
        } else {
            message.trim().to_owned()
        });
    }
}

/// The trigger this id names, for the screens.
pub fn find<'a>(triggers: &'a [Trigger], id: &TriggerId) -> Option<&'a Trigger> {
    triggers.iter().find(|t| &t.id == id)
}

#[cfg(test)]
pub(crate) mod sample {
    use zerohead_core::triggers::{Trigger, TriggerCap, TriggerHold, TriggerResume, TriggerRule};
    use zerohead_core::{AgentId, ConnectorId, TriggerId};

    pub fn trigger(id: &str, connector: &str) -> Trigger {
        Trigger {
            id: TriggerId::from(id),
            connector_id: ConnectorId::from(connector),
            toolkit: "gmail".into(),
            slug: "GMAIL_NEW_GMAIL_MESSAGE".into(),
            name: "New email".into(),
            config: serde_json::json!({}),
            rule: TriggerRule::CreateTask,
            agent_id: Some(AgentId::from("a1")),
            template: None,
            per_hour: 6,
            per_day: 30,
            resume: TriggerResume::Owner,
            paused: false,
            held: Some(TriggerHold {
                cap: TriggerCap::Day,
                limit: 30,
                since: 5,
            }),
            tasks_today: 30,
            open_task_id: None,
            last_event_at: None,
            created_at: 1,
            updated_at: 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use serde_json::json;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn event(outcome: TriggerOutcome, task: Option<&str>, detail: Option<&str>) -> TriggerEvent {
        TriggerEvent {
            id: zerohead_core::TriggerEventId::from("e1"),
            trigger_id: None,
            event_type: "x".into(),
            received_at: 1,
            summary: "s".into(),
            outcome,
            task_id: task.map(TaskId::from),
            detail: detail.map(str::to_owned),
            payload: json!({}),
        }
    }

    #[test]
    fn the_words_are_the_apps() {
        let number = |id: &TaskId| (id.as_str() == "t1").then_some(12);
        assert_eq!(
            describe_outcome(
                &event(TriggerOutcome::CreatedTask, Some("t1"), None),
                number
            ),
            "Created task #12"
        );
        assert_eq!(
            describe_outcome(
                &event(TriggerOutcome::AddedToTask, Some("t9"), None),
                number
            ),
            "Added to a task"
        );
        assert_eq!(
            describe_outcome(
                &event(
                    TriggerOutcome::NotHandled,
                    None,
                    Some("The connector is off.")
                ),
                number
            ),
            "Not handled: The connector is off."
        );
        assert_eq!(
            describe_outcome(&event(TriggerOutcome::Recorded, None, None), number),
            "Recorded"
        );
        let mut t = sample::trigger("g1", "k1");
        assert_eq!(describe_rule(&t, Some("Ada")), "Creates a task for Ada");
        assert_eq!(describe_today(&t), "30 of 30 tasks today");
        assert_eq!(
            describe_hold(&t).as_deref(),
            Some(
                "Reached its limit of 30 tasks today. It records events and creates no task until you let it."
            )
        );
        assert_eq!(
            held_trigger_sentence(&t, "Gmail"),
            "Gmail: new email reached its limit of 30 tasks today"
        );
        t.resume = TriggerResume::Auto;
        t.held.as_mut().unwrap().cap = TriggerCap::Hour;
        t.held.as_mut().unwrap().limit = 1;
        assert_eq!(
            describe_hold(&t).as_deref(),
            Some(
                "Reached its limit of 1 task this hour. It records events and creates tasks again within the hour."
            )
        );
        // A paused trigger, or one that records, shows no hold.
        t.paused = true;
        assert!(describe_hold(&t).is_none());
        t.paused = false;
        t.rule = TriggerRule::Record;
        assert!(!shows_hold(&t));
        assert_eq!(describe_rule(&t, Some("Ada")), "Records events");
    }

    #[test]
    fn the_config_form_follows_the_schema() {
        let schema = json!({
            "properties": {
                "labels": {"type": "array", "default": ["a", "b"]},
                "interval": {"type": "integer", "title": "Every", "default": 5},
                "query": {"type": "string", "description": "What to watch"},
                "unread": {"type": "boolean"}
            },
            "required": ["query"]
        });
        let fields = config_fields(&schema);
        assert_eq!(fields[0].name, "query");
        assert!(fields[0].required);
        let every = fields.iter().find(|f| f.name == "interval").unwrap();
        assert_eq!(
            (every.label.as_str(), every.initial.as_str()),
            ("Every", "5")
        );
        let labels = fields.iter().find(|f| f.name == "labels").unwrap();
        assert_eq!(labels.initial, "a, b");
        let values: Vec<String> = fields
            .iter()
            .map(|f| match f.name.as_str() {
                "query" => "is:unread".into(),
                "interval" => "5".into(),
                "labels" => "x, , y".into(),
                _ => "true".into(),
            })
            .collect();
        let (config, missing) = build_trigger_config(&fields, &values);
        assert!(missing.is_empty());
        assert_eq!(
            config,
            json!({"query": "is:unread", "interval": 5, "labels": ["x", "y"], "unread": true})
        );
        assert_eq!(
            config["interval"].to_string(),
            "5",
            "a whole number stays whole"
        );
        let empty: Vec<String> = fields.iter().map(|_| String::new()).collect();
        let (_, missing) = build_trigger_config(&fields, &empty);
        assert_eq!(missing, ["query"]);
    }

    fn agent(id: &str, name: &str) -> Agent {
        crate::connectors::tests::agent(id, name)
    }

    #[test]
    fn adding_a_trigger_that_creates_tasks_needs_an_agent_and_sends_once() {
        let company = CompanyId::from("c1");
        let kind = TriggerType {
            slug: "GMAIL_NEW".into(),
            name: "New email".into(),
            description: "A new email arrives.".into(),
            config: json!({"properties": {"query": {"type": "string"}}, "required": ["query"]}),
        };
        let agents = [agent("a1", "Ada")];
        let mut form = TriggerForm::add(ConnectorId::from("k1"), &kind, &agents);
        // Record it: the task fields are hidden.
        assert!(!form.shown(form.rule_at + 1));
        for ch in "is:unread".chars() {
            form.key(press(KeyCode::Char(ch)), &company);
        }
        // Enter walks the fields and never lands on Add trigger.
        for _ in 0..10 {
            assert_eq!(form.key(press(KeyCode::Enter), &company), FormOutcome::Stay);
            assert_ne!(form.focus, Focus::Send);
        }
        // Switch to Create a task: the agent is asked for.
        form.focus = Focus::Field(form.rule_at);
        form.key(press(KeyCode::Right), &company);
        assert!(form.creates_tasks() && form.shown(form.rule_at + 1));
        form.focus = Focus::Send;
        assert_eq!(form.key(press(KeyCode::Enter), &company), FormOutcome::Stay);
        assert_eq!(
            form.error.as_deref(),
            Some("Choose the agent its tasks go to.")
        );
        form.focus = Focus::Field(form.rule_at + 1);
        form.key(press(KeyCode::Right), &company);
        form.focus = Focus::Send;
        let FormOutcome::Create(params) = form.key(press(KeyCode::Enter), &company) else {
            panic!("nothing sent")
        };
        assert_eq!(params.rule, TriggerRule::CreateTask);
        assert_eq!(params.agent_id.as_ref().map(|a| a.as_str()), Some("a1"));
        assert_eq!((params.per_hour, params.per_day), (Some(6), Some(30)));
        assert_eq!(params.config, json!({"query": "is:unread"}));
        // Held, the same key sends nothing more.
        for _ in 0..5 {
            assert_eq!(form.key(press(KeyCode::Enter), &company), FormOutcome::Stay);
        }
    }

    #[test]
    fn a_task_title_stops_at_200_and_a_live_agent_cannot_be_unchosen() {
        let company = CompanyId::from("c1");
        let agents = [agent("a1", "Ada")];
        let t = sample::trigger("g1", "k1");
        let mut form = TriggerForm::change(&t, &agents);
        // `TriggersCard.tsx`: the task title takes 200 characters.
        let title = form.rule_at + 2;
        form.focus = Focus::Field(title);
        for _ in 0..250 {
            form.key(press(KeyCode::Char('w')), &company);
        }
        assert_eq!(form.text_of(title).chars().count(), 200);
        // Ada is live: choosing "Choose…" again is refused, not a silent keep.
        form.focus = Focus::Field(form.rule_at + 1);
        form.key(press(KeyCode::Left), &company);
        assert_eq!(form.choice_index(form.rule_at + 1), 0);
        form.focus = Focus::Send;
        assert_eq!(form.key(press(KeyCode::Enter), &company), FormOutcome::Stay);
        assert_eq!(
            form.error.as_deref(),
            Some("Choose the agent its tasks go to.")
        );
    }

    #[test]
    fn changing_a_trigger_sends_only_what_changed() {
        let company = CompanyId::from("c1");
        let agents = [agent("a1", "Ada")];
        let t = sample::trigger("g1", "k1");
        let mut form = TriggerForm::change(&t, &agents);
        form.focus = Focus::Send;
        assert_eq!(form.key(press(KeyCode::Enter), &company), FormOutcome::Stay);
        assert_eq!(form.error.as_deref(), Some("Nothing has changed."));
        form.focus = Focus::Field(4);
        form.key(press(KeyCode::Backspace), &company);
        form.focus = Focus::Send;
        let FormOutcome::Update(params) = form.key(press(KeyCode::Enter), &company) else {
            panic!("nothing sent")
        };
        assert_eq!(params.per_hour, None);
        assert_eq!(params.per_day, Some(3));
        assert!(params.rule.is_none() && params.agent_id.is_none() && params.release.is_none());
    }
}
