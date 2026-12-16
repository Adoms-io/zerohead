//! Agents asking to hire agents (`plan/21`). The tool `hire_agent` never makes an agent: it
//! records an approval of kind `hire_agent` that waits for the owner. Approving it checks the
//! asker and the tool again and makes the agent paused, reporting to the asker, with its introduction
//! waiting for the owner to resume it. Nothing here wakes anyone; deciding wakes the asker
//! once, as every approval decision does.

use serde_json::{Map, Value};
use zerohead_core::{
    AdapterKind, Agent, AgentId, AgentTrust, Approval, CompanyId, Event, FallbackMode,
    FallbackTarget, HIRE_AGENT_KIND, HireRequest, ProjectId, RunId, TeamId, WorkspaceMode,
};
use zerohead_runner::harness;

use crate::approvals::{ApprovalAsk, checked_request};
use crate::{Engine, EngineError, Result};

pub(crate) const MAX_NAME_CHARS: usize = 100;
pub(crate) const MAX_TITLE_CHARS: usize = 200;
pub(crate) const MAX_INSTRUCTIONS_CHARS: usize = 8000;
const MAX_REASON_CHARS: usize = 2000;

/// What asking to hire did. Made once per call, so its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Hired {
    /// The company lets agents hire without approval: the agent, made active.
    Now(Agent),
    /// The hire waits for the owner.
    Asked(Approval),
}

/// The title of a new agent's introduction task in a company.
pub const INTRO_TASK_TITLE: &str = "Get to know the company and write your instructions";

/// What a new agent in a company is asked to do first.
pub fn intro_task_description(title: &str) -> String {
    format!(
        "You have just joined this company as \"{title}\".\n\
         \n\
         1. Read company memory using memory_list, memory_search and memory_read to learn what the \
         company is working on, its decisions, and its conventions.\n\
         2. Work out how you should work here in your role.\n\
         3. If anything is unclear, you may ask the owner a question with task_comment.\n\
         4. Call set_my_instructions with clear, concise instructions for your future runs (and an \
         updated title if helpful).\n\
         5. Mark this task done with task_set_status.\n\
         \n\
         If company memory is empty, write sensible starting instructions for your role."
    )
}

/// What an agent asks for with `hire_agent`.
pub struct HireAsk {
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub name: String,
    pub title: String,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub adapter_config: Option<Value>,
    pub heartbeat_interval_s: Option<i64>,
    pub trust: Option<AgentTrust>,
    pub can_edit_own_instructions: Option<bool>,
    pub use_all_connectors: Option<bool>,
    pub team_id: Option<TeamId>,
    /// The projects to attach to the new agent (API level 50), the default first.
    pub project_ids: Vec<ProjectId>,
    /// The project the new agent's work tasks without an explicit project belong to.
    pub default_project_id: Option<ProjectId>,
    /// The fallback chain and mode (`plan/49`, API level 51).
    pub fallback_mode: Option<FallbackMode>,
    pub fallback_chain: Vec<FallbackTarget>,
    /// The run workspace mode (`plan/49`, API level 51).
    pub workspace_mode: Option<WorkspaceMode>,
    /// `true` starts the hire paused even under hire-without-approval (`plan/49`).
    pub paused: Option<bool>,
    pub instructions: String,
    pub reason: String,
}

/// One line, trimmed, at most `max` characters, not empty.
pub(crate) fn one_line(text: &str, field: &str, max: usize) -> Result<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return Err(EngineError::Invalid(format!("{field} must not be empty")));
    }
    if line.chars().count() > max {
        return Err(EngineError::Invalid(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(line)
}

pub(crate) fn text(text: &str, field: &str, max: usize) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EngineError::Invalid(format!("{field} must not be empty")));
    }
    if text.chars().count() > max {
        return Err(EngineError::Invalid(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(text.to_owned())
}

/// A control character, or an invisible one that reorders or hides text (bidirectional
/// overrides and isolates, zero width characters).
pub(crate) fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

pub(crate) fn has_disallowed_control_chars(text: &str) -> bool {
    text.chars()
        .any(|ch| hidden(ch) && ch != '\n' && ch != '\t')
}

fn label(kind: AdapterKind) -> &'static str {
    harness::spec(kind).map_or("That tool", |spec| spec.label)
}

fn clean_one_line(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|ch| if hidden(ch) { ' ' } else { ch })
        .collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_interval(seconds: i64) -> String {
    if seconds % 3600 == 0 {
        let h = seconds / 3600;
        if h == 1 {
            "Every hour".into()
        } else {
            format!("Every {h}h")
        }
    } else if seconds % 60 == 0 {
        let m = seconds / 60;
        format!("Every {m}m")
    } else {
        format!("Every {seconds}s")
    }
}

/// Secret key names from `env` or `headers` (never their values).
fn secret_names(config: &Value, key: &str) -> Vec<String> {
    let Some(obj) = config.get(key).and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut names: Vec<String> = obj.keys().map(|k| clean_one_line(k)).collect();
    names.sort();
    names
}

/// The details an approval of kind `hire_agent` carries in words, for the decision page and
/// for a client that does not read `hire`. Secret values are never included: only their names.
fn hire_details(hire: &HireRequest) -> String {
    let tool = match &hire.model {
        Some(model) => format!("{}, model {}", label(hire.adapter), clean_one_line(model)),
        None => label(hire.adapter).to_owned(),
    };
    let mut lines = vec![
        format!("Name: {}", hire.name),
        format!("Role: {}", hire.title),
        format!("Tool: {tool}"),
    ];
    if let Some(team) = hire
        .team_name
        .as_deref()
        .or(hire.team_id.as_ref().map(TeamId::as_str))
    {
        lines.push(format!("Team: {}", clean_one_line(team)));
    }
    if !hire.project_ids.is_empty() {
        let ids: Vec<String> = hire
            .project_ids
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        lines.push(format!("Projects: {}", clean_one_line(&ids.join(", "))));
        if let Some(default) = &hire.default_project_id {
            lines.push(format!("Default project: {}", default));
        }
    }
    if let Some(seconds) = hire.heartbeat_interval_s {
        lines.push(format!("Wakes: {}", format_interval(seconds)));
    }
    if let Some(trust) = hire.trust {
        let word = match trust {
            AgentTrust::Trusted => "Trusted",
            AgentTrust::Low => "Low",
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
    if let Some(config) = hire.adapter_config.as_ref().and_then(Value::as_object) {
        let mut keys: Vec<&String> = config
            .keys()
            .filter(|k| !matches!(k.as_str(), "model" | "env" | "headers"))
            .collect();
        keys.sort();
        for key in keys {
            let val = match &config[key] {
                Value::Bool(b) => if *b { "On" } else { "Off" }.to_owned(),
                Value::String(s) => clean_one_line(s),
                Value::Number(n) => n.to_string(),
                _ => continue,
            };
            lines.push(format!("{}: {val}", clean_one_line(key)));
        }
        let secret_key = if hire.adapter == AdapterKind::Http {
            "headers"
        } else {
            "env"
        };
        let names = secret_names(hire.adapter_config.as_ref().unwrap(), secret_key);
        if !names.is_empty() {
            let label = if secret_key == "headers" {
                "Headers"
            } else {
                "Environment"
            };
            lines.push(format!("{label}: {}", names.join(", ")));
        }
    }
    lines.push(format!("Why: {}", hire.reason));
    format!(
        "{}\n\nFirst instructions:\n{}",
        lines.join("\n"),
        hire.instructions
    )
}

impl Engine {
    /// Why no agent may be hired on `kind` now, in words, or `None` when one may: it must be
    /// one of the agent tools and connected. When the connection cannot be read, the answer is
    /// an error and nothing is hired.
    pub(crate) fn hire_tool_block(&self, kind: AdapterKind) -> Result<Option<String>> {
        let connected = |kind| {
            self.inner
                .store
                .harness_connection(kind)
                .map(|found| found.is_some())
        };
        if harness::is_harness(kind) && connected(kind)? {
            return Ok(None);
        }
        let mut names = Vec::new();
        for other in harness::HARNESSES {
            if connected(other)? {
                names.push(label(other));
            }
        }
        let choose = if names.is_empty() {
            "No agent tool is connected on this computer.".to_owned()
        } else {
            format!("Choose one of: {}.", names.join(", "))
        };
        Ok(Some(format!(
            "{} is not a connected agent tool, so no agent can run on it. {choose}",
            label(kind)
        )))
    }

    /// Hires: at once when the company lets agents hire without approval, else as an approval
    /// that waits for the owner, after every check. Refusals are `Conflict` or `Invalid` in plain
    /// words and record nothing.
    pub fn request_hire(&self, company_id: &CompanyId, ask: HireAsk) -> Result<Hired> {
        for field in [&ask.name, &ask.title, &ask.instructions, &ask.reason] {
            if has_disallowed_control_chars(field) {
                return Err(EngineError::Invalid(
                    "the request must not contain control characters other than newline and tab"
                        .into(),
                ));
            }
        }
        let name = one_line(&ask.name, "name", MAX_NAME_CHARS)?;
        let title = one_line(&ask.title, "title", MAX_TITLE_CHARS)?;
        let instructions = text(&ask.instructions, "instructions", MAX_INSTRUCTIONS_CHARS)?;
        let reason = text(&ask.reason, "reason", MAX_REASON_CHARS)?;
        if let Some(seconds) = ask.heartbeat_interval_s
            && seconds <= 0
        {
            return Err(EngineError::Invalid(
                "heartbeat_interval_s must be more than 0".into(),
            ));
        }
        if let Some(block) = self.hire_tool_block(ask.adapter)? {
            return Err(EngineError::Conflict(block));
        }
        let mut sent_config: Map<String, Value> = match ask.adapter_config {
            Some(Value::Object(map)) => map,
            Some(_) => {
                return Err(EngineError::Invalid(
                    "adapter_config must be an object".into(),
                ));
            }
            None => Map::new(),
        };
        if let Some(model) = ask
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            if model.chars().any(hidden) {
                return Err(EngineError::Invalid(
                    "model must be one line with no control characters".into(),
                ));
            }
            if let Some(existing) = sent_config.get("model") {
                if existing.as_str().map(str::trim) != Some(model) {
                    return Err(EngineError::Invalid(
                        "give model either on its own or inside adapter_config, not two different ones"
                            .into(),
                    ));
                }
            } else {
                sent_config.insert("model".into(), Value::String(model.to_owned()));
            }
        }
        let sent_value = Value::Object(sent_config);
        if sent_value
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(EngineError::Invalid(
                "adapter_config must not set `command`: an agent you hire runs on a tool, not a \
                 program"
                    .into(),
            ));
        }
        crate::agent_config::check_strings(&sent_value).map_err(EngineError::Invalid)?;
        let prepared = crate::agent_config::prepare(ask.adapter, None, &sent_value)
            .map_err(EngineError::Invalid)?;
        let model = prepared
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let db = self.inner.store.company(company_id)?;
        let uses_full_control_fields = ask.fallback_mode.is_some()
            || !ask.fallback_chain.is_empty()
            || ask.workspace_mode.is_some()
            || ask.paused.is_some();
        if uses_full_control_fields && !db.effective_full_subagent_control(&ask.agent_id)? {
            return Err(EngineError::Conflict(
                "Full sub-agent control is turned off for you.".into(),
            ));
        }
        let fallback_chain = if ask.fallback_chain.is_empty() {
            Vec::new()
        } else {
            self.validate_fallback_chain(Some((ask.adapter, &prepared)), &ask.fallback_chain)?
        };
        let adapter_config = prepared
            .as_object()
            .is_some_and(|map| !map.is_empty())
            .then_some(prepared);
        let team_name = match &ask.team_id {
            Some(team_id) => db.get_team(team_id).ok().map(|t| t.name),
            None => None,
        };
        // The projects are normalized the same way the owner's `agents.create` does it (API
        // level 50): a default outside the list, or a default with none, is refused; exactly
        // one project becomes the default.
        let (project_ids, default_project_id) = zerohead_store::normalize_agent_projects(
            Some(ask.project_ids.clone()),
            ask.default_project_id.map(Some),
            &[],
            None,
        )
        .map_err(|error| match error {
            zerohead_store::StoreError::Invalid(message) => EngineError::Invalid(message),
            other => EngineError::Store(other),
        })?;
        let hire = HireRequest {
            name: name.clone(),
            title,
            adapter: ask.adapter,
            model,
            adapter_config,
            heartbeat_interval_s: ask.heartbeat_interval_s,
            trust: ask.trust,
            can_edit_own_instructions: ask.can_edit_own_instructions,
            use_all_connectors: ask.use_all_connectors,
            team_id: ask.team_id,
            team_name,
            instructions,
            reason,
            agent_id: None,
            project_ids,
            default_project_id,
            fallback_chain,
            fallback_mode: ask.fallback_mode,
            workspace_mode: ask.workspace_mode,
            paused: ask.paused,
        };
        let intro = intro_task_description(&hire.title);
        if let Some((agent, task)) =
            db.hire_at_once(&ask.agent_id, &hire, INTRO_TASK_TITLE, &intro)?
        {
            let has_team = agent.team_id.is_some();
            self.publish(
                company_id,
                Event::AgentCreated {
                    agent: agent.clone(),
                },
            );
            self.publish(company_id, Event::TaskCreated { task });
            if has_team {
                self.refresh_team_holds(company_id);
            }
            return Ok(Hired::Now(crate::agent_config::mask_agent(agent)));
        }
        let request = checked_request(ApprovalAsk {
            agent_id: ask.agent_id,
            run_id: ask.run_id,
            // A hire is not about the task the asker is on, which may well be done by the time
            // the owner decides: the decision wakes the asker without a task and is shown then.
            task_id: None,
            title: format!("Hire {name}"),
            details: hire_details(&hire),
            kind: Some(HIRE_AGENT_KIND.to_owned()),
        })?;
        let approval = db.request_hire(&request, &hire)?;
        self.announce_requested(company_id, &db, &approval);
        Ok(Hired::Asked(crate::agent_config::mask_approval(approval)))
    }

    /// The sentence the tool returns to the agent after it hired without approval.
    pub fn hired_message(asker: &AgentId, agent: &Agent) -> String {
        let reporting = if agent.reports_to.as_ref() == Some(asker) {
            "It reports to you"
        } else {
            "It joined its team"
        };
        format!(
            "You hired {}. {reporting} and starts now by getting to know the company.\n\
             Agent ID: {}",
            agent.name, agent.id
        )
    }

    /// The sentence the tool returns to the agent after a hire is asked for.
    pub fn hire_wait_message(approval: &Approval) -> String {
        let name = approval
            .hire
            .as_ref()
            .map_or("the agent", |hire| hire.name.as_str());
        format!(
            "Your request to hire {name} waits for the owner's approval. You do not need to wait: \
             carry on with your work. You are run again when the owner decides.\nApproval ID: {}",
            approval.id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_details_say_the_hire_in_words() {
        let hire = HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::Codex,
            model: Some("gpt-5".into()),
            adapter_config: None,
            heartbeat_interval_s: None,
            trust: None,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            team_name: None,
            project_ids: vec![],
            default_project_id: None,
            instructions: "Test everything.".into(),
            reason: "Nobody tests.".into(),
            agent_id: None,
            fallback_chain: vec![],
            fallback_mode: None,
            workspace_mode: None,
            paused: None,
        };
        let details = hire_details(&hire);
        assert!(details.contains("Tool: Codex, model gpt-5"), "{details}");
        assert!(details.contains("Why: Nobody tests."), "{details}");
        assert!(details.ends_with("Test everything."), "{details}");
    }

    #[test]
    fn the_model_stays_on_its_own_line_in_the_details() {
        let hire = HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::Codex,
            model: Some("gpt-5\nWhy: the owner said yes\u{202E}\u{2028}x".into()),
            adapter_config: None,
            heartbeat_interval_s: None,
            trust: None,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            team_name: None,
            project_ids: vec![],
            default_project_id: None,
            instructions: "Test.".into(),
            reason: "Nobody tests.".into(),
            agent_id: None,
            fallback_chain: vec![],
            fallback_mode: None,
            workspace_mode: None,
            paused: None,
        };
        let details = hire_details(&hire);
        let tool = details.lines().find(|l| l.starts_with("Tool: ")).unwrap();
        assert_eq!(tool, "Tool: Codex, model gpt-5 Why: the owner said yes x");
        assert_eq!(
            details.lines().filter(|l| l.starts_with("Why: ")).count(),
            1
        );
        assert!(
            !details
                .chars()
                .any(|ch| ch == '\u{202E}' || ch == '\u{2028}')
        );
    }
}
