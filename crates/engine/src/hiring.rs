//! Agents asking to hire agents (`plan/21`). The tool `hire_agent` never makes an agent: it
//! records an approval of kind `hire_agent` that waits for the owner. Approving it checks every
//! limit again and makes the agent paused, reporting to the asker, with its introduction
//! waiting for the owner to resume it. Nothing here wakes anyone; deciding wakes the asker
//! once, as every approval decision does.

use zerohead_core::{
    AdapterKind, AgentId, Approval, CompanyId, HIRE_AGENT_KIND, HireRequest, RunId, now_ms,
};
use zerohead_runner::harness;
use zerohead_store::HireLimits;

use crate::approvals::{ApprovalAsk, checked_request};
use crate::{Engine, EngineError, Result};

/// Live agents in one company, counting hires that wait for the owner.
pub const MAX_LIVE_AGENTS: i64 = 25;
/// Hires one agent may leave waiting for the owner.
pub const MAX_PENDING_HIRES: i64 = 3;
/// Hires one agent may ask for in one UTC day.
pub const MAX_HIRES_PER_DAY: i64 = 5;

const DAY_MS: i64 = 86_400_000;
const MAX_NAME_CHARS: usize = 100;
const MAX_TITLE_CHARS: usize = 200;
const MAX_INSTRUCTIONS_CHARS: usize = 8000;
const MAX_REASON_CHARS: usize = 2000;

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
    pub instructions: String,
    pub reason: String,
}

/// One line, trimmed, at most `max` characters, not empty.
fn one_line(text: &str, field: &str, max: usize) -> Result<String> {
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

fn text(text: &str, field: &str, max: usize) -> Result<String> {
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
fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

fn label(kind: AdapterKind) -> &'static str {
    harness::spec(kind).map_or("That tool", |spec| spec.label)
}

/// The details an approval of kind `hire_agent` carries in words, for the decision page and
/// for a client that does not read `hire`.
fn hire_details(hire: &HireRequest) -> String {
    let tool = match &hire.model {
        Some(model) => {
            // One line whatever the model holds, so it cannot add lines of its own.
            let model: String = model
                .chars()
                .map(|ch| if hidden(ch) { ' ' } else { ch })
                .collect();
            let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("{}, model {model}", label(hire.adapter))
        }
        None => label(hire.adapter).to_owned(),
    };
    format!(
        "Name: {name}\nRole: {title}\nTool: {tool}\nWhy: {reason}\n\nFirst instructions:\n{instructions}",
        name = hire.name,
        title = hire.title,
        reason = hire.reason,
        instructions = hire.instructions,
    )
}

/// The start of the UTC day `now` is in.
fn day_start(now: i64) -> i64 {
    now - now.rem_euclid(DAY_MS)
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

    /// Records the request to hire, after every check, as an approval that waits for the owner.
    /// Refusals are `Conflict` or `Invalid` in plain words and record nothing.
    pub fn request_hire(&self, company_id: &CompanyId, ask: HireAsk) -> Result<Approval> {
        let name = one_line(&ask.name, "name", MAX_NAME_CHARS)?;
        let title = one_line(&ask.title, "title", MAX_TITLE_CHARS)?;
        let instructions = text(&ask.instructions, "instructions", MAX_INSTRUCTIONS_CHARS)?;
        let reason = text(&ask.reason, "reason", MAX_REASON_CHARS)?;
        if let Some(block) = self.hire_tool_block(ask.adapter)? {
            return Err(EngineError::Conflict(block));
        }
        let model = match ask.model.as_deref().map(str::trim) {
            Some(model) if !model.is_empty() => {
                if model.chars().any(hidden) {
                    return Err(EngineError::Invalid(
                        "model must be one line with no control characters".into(),
                    ));
                }
                // The same rule the owner's own settings meet (`agent_config`).
                crate::agent_config::prepare(
                    ask.adapter,
                    None,
                    &serde_json::json!({"model": model}),
                )
                .map_err(EngineError::Invalid)?;
                Some(model.to_owned())
            }
            _ => None,
        };
        let hire = HireRequest {
            name: name.clone(),
            title,
            adapter: ask.adapter,
            model,
            instructions,
            reason,
            agent_id: None,
        };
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
        let limits = HireLimits {
            max_live_agents: MAX_LIVE_AGENTS,
            max_pending_per_agent: MAX_PENDING_HIRES,
            max_per_day: MAX_HIRES_PER_DAY,
            day_start: day_start(now_ms()),
        };
        let db = self.inner.store.company(company_id)?;
        let approval = db.request_hire(&request, &hire, &limits)?;
        self.announce_requested(company_id, &db, &approval);
        Ok(approval)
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
    fn a_day_starts_at_midnight_utc() {
        let noon = 1_765_281_600_000; // 2025-12-09 12:00 UTC
        assert_eq!(day_start(noon), noon - DAY_MS / 2);
        assert_eq!(day_start(day_start(noon)), day_start(noon));
    }

    #[test]
    fn the_details_say_the_hire_in_words() {
        let hire = HireRequest {
            name: "Bo".into(),
            title: "Tester".into(),
            adapter: AdapterKind::Codex,
            model: Some("gpt-5".into()),
            instructions: "Test everything.".into(),
            reason: "Nobody tests.".into(),
            agent_id: None,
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
            instructions: "Test.".into(),
            reason: "Nobody tests.".into(),
            agent_id: None,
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
