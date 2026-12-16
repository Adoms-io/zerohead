//! Automatic fallback models in the terminal UI (`plan/32`, API level 33).

use crossterm::event::{KeyCode, KeyEvent};
use zerohead_core::harness::{HarnessInfo, HarnessState};
use zerohead_core::rpc::AgentsUpdateParams;
use zerohead_core::{
    AdapterKind, Agent, AgentId, CompanyId, FallbackMode, FallbackReason, FallbackTarget,
    MAX_FALLBACK_CHAIN, ModelSource, Run,
};

use crate::browse::Call;

/// From this level the computer supports automatic fallback models and adapter cooldowns.
pub const FALLBACK_MODELS_API_LEVEL: u32 = 34;

pub fn adapter_name(adapter: AdapterKind) -> &'static str {
    match adapter {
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

pub fn is_paid_fallback_target(target: &FallbackTarget) -> bool {
    let model = target.model.as_deref().unwrap_or("").trim();
    match target.adapter {
        AdapterKind::Pi => {
            target.provider.as_deref() == Some("openrouter") || model.starts_with("openrouter/")
        }
        AdapterKind::Opencode => model.starts_with("openrouter/"),
        _ => false,
    }
}

pub fn format_fallback_target(target: &FallbackTarget) -> String {
    let model = target
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effort = target
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if is_paid_fallback_target(target) {
        let slug = model
            .map(|m| m.strip_prefix("openrouter/").unwrap_or(m))
            .unwrap_or("default");
        return match effort {
            Some(e) => format!("OpenRouter ({slug} · {e})"),
            None => format!("OpenRouter ({slug})"),
        };
    }
    let base = adapter_name(target.adapter);
    match (model, effort) {
        (Some(m), Some(e)) => format!("{base} ({m} · {e})"),
        (Some(m), None) => format!("{base} ({m})"),
        (None, Some(e)) => format!("{base} ({e})"),
        (None, None) => base.to_owned(),
    }
}

pub fn summarize_agent_fallback(agent: &Agent, company_default: &[FallbackTarget]) -> String {
    match agent.fallback_mode.unwrap_or(FallbackMode::Inherit) {
        FallbackMode::Off => "Off".to_owned(),
        FallbackMode::Custom => {
            if agent.fallback_chain.is_empty() {
                "None".to_owned()
            } else {
                agent
                    .fallback_chain
                    .iter()
                    .map(format_fallback_target)
                    .collect::<Vec<_>>()
                    .join(" → ")
            }
        }
        FallbackMode::Inherit => {
            if !agent.fallback_chain.is_empty() {
                agent
                    .fallback_chain
                    .iter()
                    .map(format_fallback_target)
                    .collect::<Vec<_>>()
                    .join(" → ")
            } else if company_default.is_empty() {
                "Follows company default (none)".to_owned()
            } else {
                let names = company_default
                    .iter()
                    .map(format_fallback_target)
                    .collect::<Vec<_>>()
                    .join(" → ");
                format!("Follows company default ({names})")
            }
        }
    }
}

pub fn format_cooldown_reason(reason: FallbackReason) -> &'static str {
    match reason {
        FallbackReason::AuthExpired => "Signed out",
        FallbackReason::QuotaOverloaded => "Rate-limited",
        FallbackReason::UsageWindow => "Usage window full",
    }
}

pub fn format_fallback_run_sentence(
    run: &Run,
    primary_adapter: Option<AdapterKind>,
) -> Option<String> {
    let eff_adapter = run.effective_adapter?;
    let reason = run.fallback_reason?;
    // A run whose model source is known is a fallback only when the source says so (plan/49);
    // with no source (an older computer) the reason still decides.
    if run
        .model_source
        .is_some_and(|source| !matches!(source, ModelSource::Fallback))
    {
        return None;
    }
    let target = FallbackTarget {
        adapter: eff_adapter,
        model: run.effective_model.clone(),
        provider: None,
        effort: run.effective_effort.clone(),
    };
    let eff = format_fallback_target(&target);
    let primary = primary_adapter.map_or("its primary tool", adapter_name);
    Some(match reason {
        FallbackReason::UsageWindow => {
            format!("Ran on {eff} instead of {primary} because {primary}'s usage window was full.")
        }
        FallbackReason::AuthExpired => {
            format!("Ran on {eff} instead of {primary} because {primary} was signed out.")
        }
        FallbackReason::QuotaOverloaded => {
            format!("Ran on {eff} instead of {primary} because {primary} was rate-limited.")
        }
    })
}

/// Plain-language sentence for a run that ran a task's model or effort override
/// (`plan/49`, API level 49). Returns `None` for runs that did not come from a task override.
pub fn format_task_override_run_sentence(
    run: &Run,
    primary_adapter: Option<AdapterKind>,
) -> Option<String> {
    if !matches!(run.model_source, Some(ModelSource::TaskOverride)) {
        return None;
    }
    let eff_adapter = run.effective_adapter.or(primary_adapter)?;
    let target = FallbackTarget {
        adapter: eff_adapter,
        model: run.effective_model.clone(),
        provider: None,
        effort: run.effective_effort.clone(),
    };
    let eff = format_fallback_target(&target);
    let primary = primary_adapter.map_or("its primary tool", adapter_name);
    Some(format!(
        "Ran on {eff} from the task's override instead of {primary}."
    ))
}

pub fn is_harness_adapter(adapter: AdapterKind) -> bool {
    matches!(
        adapter,
        AdapterKind::ClaudeCode
            | AdapterKind::Codex
            | AdapterKind::Opencode
            | AdapterKind::Cursor
            | AdapterKind::Pi
            | AdapterKind::Antigravity
    )
}

pub fn mode_label(mode: FallbackMode) -> &'static str {
    match mode {
        FallbackMode::Inherit => "Follow company default",
        FallbackMode::Custom => "Custom list",
        FallbackMode::Off => "Off (never fall back)",
    }
}

/// Interactive fallback mode & chain editor dialog for an agent in the TUI (`plan/32` M6).
#[derive(Debug, Clone)]
pub struct FallbackDialog {
    pub agent_id: AgentId,
    pub agent_name: String,
    pub primary_adapter: AdapterKind,
    pub mode: FallbackMode,
    pub chain: Vec<FallbackTarget>,
    /// Connected harness adapters available to add as fallback targets.
    pub available: Vec<AdapterKind>,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum FallbackKey {
    Stay,
    Close,
    Send(Box<Call>),
}

impl FallbackDialog {
    pub fn new(agent: &Agent, harnesses: &[HarnessInfo]) -> Self {
        let mut available: Vec<AdapterKind> = harnesses
            .iter()
            .filter(|h| {
                h.state == HarnessState::Connected
                    && is_harness_adapter(h.harness)
                    && h.harness != agent.adapter
            })
            .map(|h| h.harness)
            .collect();
        if available.is_empty() {
            for kind in [
                AdapterKind::ClaudeCode,
                AdapterKind::Codex,
                AdapterKind::Cursor,
                AdapterKind::Opencode,
                AdapterKind::Pi,
                AdapterKind::Antigravity,
            ] {
                if kind != agent.adapter {
                    available.push(kind);
                }
            }
        }
        Self {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            primary_adapter: agent.adapter,
            mode: agent.fallback_mode.unwrap_or(FallbackMode::Inherit),
            chain: agent.fallback_chain.clone(),
            available,
            submitting: false,
            error: None,
        }
    }

    pub fn fail(&mut self, message: String) {
        self.submitting = false;
        self.error = Some(message);
    }
}

pub fn fallback_key(d: &mut FallbackDialog, key: KeyEvent, company_id: &CompanyId) -> FallbackKey {
    if d.submitting {
        return FallbackKey::Stay;
    }
    match key.code {
        KeyCode::Esc => FallbackKey::Close,
        KeyCode::Left | KeyCode::BackTab => {
            d.error = None;
            d.mode = match d.mode {
                FallbackMode::Inherit => FallbackMode::Off,
                FallbackMode::Custom => FallbackMode::Inherit,
                FallbackMode::Off => FallbackMode::Custom,
            };
            FallbackKey::Stay
        }
        KeyCode::Right | KeyCode::Tab | KeyCode::Char(' ') | KeyCode::Char('m') => {
            d.error = None;
            d.mode = match d.mode {
                FallbackMode::Inherit => FallbackMode::Custom,
                FallbackMode::Custom => FallbackMode::Off,
                FallbackMode::Off => FallbackMode::Inherit,
            };
            FallbackKey::Stay
        }
        KeyCode::Char('a') => {
            d.error = None;
            if d.chain.len() >= MAX_FALLBACK_CHAIN {
                d.error = Some(format!(
                    "At most {MAX_FALLBACK_CHAIN} fallback models allowed."
                ));
                return FallbackKey::Stay;
            }
            if let Some(&next) = d
                .available
                .iter()
                .find(|&&a| !d.chain.iter().any(|t| t.adapter == a && t.model.is_none()))
            {
                if d.mode == FallbackMode::Off {
                    d.mode = FallbackMode::Custom;
                }
                d.chain.push(FallbackTarget {
                    adapter: next,
                    model: None,
                    provider: None,
                    effort: None,
                });
            } else {
                d.error = Some("All connected backup tools are already in the list.".into());
            }
            FallbackKey::Stay
        }
        KeyCode::Char('d') | KeyCode::Backspace => {
            d.error = None;
            d.chain.pop();
            FallbackKey::Stay
        }
        KeyCode::Enter => {
            d.error = None;
            d.submitting = true;
            FallbackKey::Send(Box::new(Call::UpdateAgent(AgentsUpdateParams {
                company_id: company_id.clone(),
                agent_id: d.agent_id.clone(),
                name: None,
                title: None,
                reports_to: None,
                adapter: None,
                adapter_config: None,
                status: None,
                trust: None,
                heartbeat_interval_s: None,
                instructions: None,
                independent: None,
                can_edit_own_instructions: None,
                use_all_connectors: None,
                team_id: None,
                fallback_chain: Some(d.chain.clone()),
                workspace_mode: None,
                fallback_mode: Some(Some(d.mode)),
                full_subagent_control: None,
                project_ids: None,
                default_project_id: None,
            })))
        }
        _ => FallbackKey::Stay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{AgentId, AgentStatus, AgentTrust, RunId, RunStatus};

    fn sample_run() -> Run {
        Run {
            id: RunId::from("r1"),
            agent_id: AgentId::from("a1"),
            task_id: None,
            status: RunStatus::Succeeded,
            started_at: Some(1),
            finished_at: Some(2),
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
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn formats_fallback_sentences_for_all_reasons() {
        let mut r = sample_run();
        assert_eq!(
            format_fallback_run_sentence(&r, Some(AdapterKind::ClaudeCode)),
            None
        );

        r.effective_adapter = Some(AdapterKind::Codex);
        r.effective_model = Some("o3".into());
        r.fallback_reason = Some(FallbackReason::UsageWindow);
        assert_eq!(
            format_fallback_run_sentence(&r, Some(AdapterKind::ClaudeCode)).as_deref(),
            Some(
                "Ran on Codex (o3) instead of Claude Code because Claude Code's usage window was full."
            )
        );

        r.effective_adapter = Some(AdapterKind::Pi);
        r.effective_model = Some("openrouter/anthropic/claude-sonnet-4-5".into());
        r.fallback_reason = Some(FallbackReason::AuthExpired);
        assert_eq!(
            format_fallback_run_sentence(&r, Some(AdapterKind::ClaudeCode)).as_deref(),
            Some(
                "Ran on OpenRouter (anthropic/claude-sonnet-4-5) instead of Claude Code because Claude Code was signed out."
            )
        );

        r.effective_adapter = Some(AdapterKind::Codex);
        r.effective_model = None;
        r.fallback_reason = Some(FallbackReason::QuotaOverloaded);
        assert_eq!(
            format_fallback_run_sentence(&r, Some(AdapterKind::ClaudeCode)).as_deref(),
            Some("Ran on Codex instead of Claude Code because Claude Code was rate-limited.")
        );
    }

    #[test]
    fn summarizes_agent_fallback_modes() {
        let mut agent = Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from("a1"),
            name: "Ada".into(),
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
            full_subagent_control: None,
            fallback_chain: vec![],
            fallback_mode: None,
            workspace_mode: None,
            created_at: 1,
            updated_at: 1,
        };
        let default = vec![FallbackTarget {
            adapter: AdapterKind::Codex,
            model: Some("o3".into()),
            provider: None,
            effort: None,
        }];
        assert_eq!(
            summarize_agent_fallback(&agent, &default),
            "Follows company default (Codex (o3))"
        );
        agent.fallback_mode = Some(FallbackMode::Off);
        assert_eq!(summarize_agent_fallback(&agent, &default), "Off");
        agent.fallback_mode = Some(FallbackMode::Custom);
        agent.fallback_chain = vec![FallbackTarget {
            adapter: AdapterKind::Codex,
            model: Some("o3".into()),
            provider: None,
            effort: Some("high".into()),
        }];
        assert_eq!(
            summarize_agent_fallback(&agent, &default),
            "Codex (o3 · high)"
        );
    }

    #[test]
    fn fallback_dialog_cycles_mode_adds_removes_targets_and_saves_update() {
        use crossterm::event::KeyModifiers;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let agent = Agent {
            project_ids: Vec::new(),
            default_project_id: None,
            id: AgentId::from("a1"),
            name: "Ada".into(),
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
            full_subagent_control: None,
            fallback_chain: vec![],
            fallback_mode: None,
            workspace_mode: None,
            created_at: 1,
            updated_at: 1,
        };
        let company = CompanyId::from("c1");
        let mut d = FallbackDialog::new(&agent, &[]);
        assert_eq!(d.mode, FallbackMode::Inherit);

        // Cycle mode: Inherit -> Custom -> Off -> Inherit
        fallback_key(&mut d, press(KeyCode::Right), &company);
        assert_eq!(d.mode, FallbackMode::Custom);
        fallback_key(&mut d, press(KeyCode::Right), &company);
        assert_eq!(d.mode, FallbackMode::Off);

        // Adding a target while Off switches to Custom and adds first available backup (Codex).
        fallback_key(&mut d, press(KeyCode::Char('a')), &company);
        assert_eq!(d.mode, FallbackMode::Custom);
        assert_eq!(d.chain.len(), 1);
        assert_eq!(d.chain[0].adapter, AdapterKind::Codex);

        // Save sends Call::UpdateAgent with fallback_mode and fallback_chain.
        let sent = fallback_key(&mut d, press(KeyCode::Enter), &company);
        let FallbackKey::Send(call) = sent else {
            panic!("expected Send");
        };
        let Call::UpdateAgent(params) = *call else {
            panic!("expected UpdateAgent");
        };
        assert_eq!(params.fallback_mode, Some(Some(FallbackMode::Custom)));
        assert_eq!(params.fallback_chain.as_ref().map(Vec::len), Some(1));
    }
}
