//! Automatic fallback models in the terminal UI (`plan/32`, API level 33).

use zerohead_core::{AdapterKind, Agent, FallbackMode, FallbackReason, FallbackTarget, Run};

/// From this level the computer supports automatic fallback models and adapter cooldowns.
pub const FALLBACK_MODELS_API_LEVEL: u32 = 34;

pub fn adapter_name(adapter: AdapterKind) -> &'static str {
    match adapter {
        AdapterKind::ClaudeCode => "Claude Code",
        AdapterKind::Codex => "Codex",
        AdapterKind::Opencode => "OpenCode",
        AdapterKind::Cursor => "Cursor",
        AdapterKind::Pi => "Pi",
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
            fallback_reason: None,
            fallback_index: None,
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
            fallback_chain: vec![],
            fallback_mode: None,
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
}
