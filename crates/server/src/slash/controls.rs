//! Zero-token reads, validation, and synchronous execution of control-plane slash commands.
use serde_json::{Value, json};
use zerohead_core::{
    Actor, EffortLevel, Event, InstallEvent, RunStatus, StandaloneChatId, UsageWindow, parse_enum,
};
use zerohead_engine::{agent_config, fallback::overlay_task_overrides, openrouter};
use zerohead_store::{RunFilter, StandaloneChatPatch, StoreError};

use super::*;

pub(super) enum ControlStep {
    Done(SlashOutcome),
    DispatchReady,
    CompactChat {
        chat_id: StandaloneChatId,
        focus: Option<String>,
        invocation: SlashInvocation,
    },
}

const COMMANDS: &[(&str, &[&str], &str)] = &[
    ("model", &["m"], "Choose a model"),
    ("effort", &["thinking"], "Choose reasoning effort"),
    ("harness", &["adapter"], "Choose an agent tool"),
    ("new", &["clear", "reset"], "Start a new context"),
    ("compact", &["compress"], "Summarize earlier messages"),
    ("mode", &[], "Show or change the execution mode"),
    ("company", &[], "Choose read-only company context"),
    ("cost", &["usage"], "Show usage and cost"),
    ("stop", &["cancel"], "Stop the active run"),
    ("skills", &["help"], "List skills and commands"),
];

fn canonical(name: &str) -> &str {
    COMMANDS
        .iter()
        .find(|(_, aliases, _)| aliases.contains(&name))
        .map_or(name, |(cmd, _, _)| *cmd)
}

pub(super) fn entries(surface: SlashSurface) -> Vec<SlashEntry> {
    let mut entries = Vec::new();
    for &(cmd, aliases, description) in COMMANDS {
        let supported = match surface {
            SlashSurface::Chat => true,
            SlashSurface::Bridge => cmd == "skills",
            SlashSurface::Assistants => !matches!(cmd, "harness" | "compact" | "company"),
            SlashSurface::Tasks | SlashSurface::HomeDock => {
                !matches!(cmd, "harness" | "compact" | "company" | "new")
            }
        };
        if !supported {
            continue;
        }
        for name in std::iter::once(cmd).chain(aliases.iter().copied()) {
            let kind = if matches!(cmd, "model" | "effort" | "mode" | "harness") {
                SlashKind::ModelCommand
            } else {
                SlashKind::SessionCommand
            };
            let mut entry = basic(name, kind, SlashExecutionMode::ControlPlane);
            entry.description = description.into();
            if matches!(cmd, "model" | "effort" | "harness" | "company") {
                entry.picker = Some(cmd.into());
            }
            entries.push(entry);
        }
    }
    if surface == SlashSurface::Bridge {
        for name in [
            "status",
            "inbox",
            "companies",
            "use",
            "pause",
            "resume",
            "pair",
            "note",
        ] {
            entries.push(basic(
                name,
                SlashKind::SessionCommand,
                SlashExecutionMode::ControlPlane,
            ));
        }
    }
    entries
}

fn mode(adapter: AdapterKind, arg: &str) -> Outcome<(&'static str, &str)> {
    let (key, value) = match adapter {
        AdapterKind::ClaudeCode => (
            "permission_mode",
            match arg {
                "ask" => "manual",
                "accept-edits" => "acceptEdits",
                _ => arg,
            },
        ),
        AdapterKind::Antigravity => ("mode", arg),
        AdapterKind::Codex => (
            "sandbox",
            match arg {
                "ask" | "plan" => "read-only",
                "accept-edits" => "workspace-write",
                _ => arg,
            },
        ),
        _ => return Err(RpcError::invalid("This tool has no configurable execution mode.").into()),
    };
    if !matches!(
        arg,
        "" | "ask" | "plan" | "auto" | "accept-edits" | "read-only" | "workspace-write"
    ) {
        return Err(RpcError::invalid("Unknown execution mode.").into());
    }
    Ok((key, value))
}

fn validate_model(
    state: &AppState,
    adapter: AdapterKind,
    config: &Value,
    cmd: &str,
) -> Outcome<()> {
    let model = config["model"].as_str();
    let slug = openrouter::model_slug(adapter, config);
    let models = if let Some(slug) = slug {
        if let Some(reason) = openrouter::slug_problem(slug) {
            return Err(RpcError::invalid(reason).into());
        }
        crate::openrouter::cached_openrouter_models(&state.store)?.models
    } else {
        state.harnesses.cached_models(adapter)?.models
    };
    let selected = match slug.or(model) {
        Some(id) => models
            .iter()
            .find(|m| m.id == id || m.resolved_id.as_deref() == Some(id)),
        None => models.iter().find(|m| m.is_default),
    };
    if cmd == "model"
        && let Some(id) = model
    {
        if let Some(reason) = zerohead_runner::cursor_model_problem(id) {
            return Err(RpcError::invalid(reason).into());
        }
        let custom = matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode)
            && id.contains('/')
            && id
                .split('/')
                .all(|part| !part.is_empty() && part != ".." && part != ".");
        if id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@.+_:/-".contains(&b))
            || (selected.is_none() && !custom)
        {
            return Err(
                RpcError::invalid("Unknown model ID. Choose a model from the catalog.").into(),
            );
        }
    }
    if let Some(m) = selected
        && let Some(effort) = config["effort"].as_str().and_then(EffortLevel::from_name)
        && !m.effort_levels.contains(&effort)
    {
        return Err(RpcError::invalid("That model does not support this effort level.").into());
    }
    Ok(())
}

fn map_store(err: StoreError) -> RpcError {
    match err {
        StoreError::NotFound(what) => RpcError::not_found(what),
        StoreError::Conflict(msg) => RpcError::conflict(msg),
        StoreError::Invalid(msg) => RpcError::invalid(msg),
        other => RpcError::internal(other.to_string()),
    }
}

fn plain_notice(notice: String) -> ControlStep {
    ControlStep::Done(SlashOutcome::ControlNotice {
        notice,
        updated_chat: None,
        message: None,
        created_thread_id: None,
    })
}

fn emit_chat_notice(
    state: &AppState,
    chat_id: &StandaloneChatId,
    notice: String,
    invocation: &SlashInvocation,
) -> Outcome<ControlStep> {
    let (summary, msg) = state
        .store
        .append_standalone_chat_notice(chat_id, &notice, invocation)
        .map_err(map_store)?;
    state
        .standalone_chat
        .emit(InstallEvent::StandaloneChatUpdated {
            chat: Box::new(summary.clone()),
            message: Some(msg.clone()),
        });
    Ok(ControlStep::Done(SlashOutcome::ControlNotice {
        notice,
        updated_chat: Some(Box::new(summary)),
        message: Some(Box::new(msg)),
        created_thread_id: None,
    }))
}

fn finish_notice(
    state: &AppState,
    ctx: &Context,
    notice: String,
    invocation: &SlashInvocation,
) -> Outcome<ControlStep> {
    if ctx.surface == SlashSurface::Chat
        && let Some(chat) = &ctx.chat
    {
        return emit_chat_notice(state, &chat.id, notice, invocation);
    }
    Ok(plain_notice(notice))
}

fn format_cost(
    input_tokens: u64,
    output_tokens: u64,
    cost_e7: i64,
    priced_count: u64,
    unpriced_count: u64,
    windows: &[UsageWindow],
) -> String {
    let cost_part = if priced_count == 0 && unpriced_count > 0 {
        "Cost: unavailable (unpriced)".to_owned()
    } else {
        let dollars = cost_e7 as f64 / 10_000_000.0;
        if unpriced_count > 0 {
            format!("Cost: ${dollars:.4} (+ {unpriced_count} unpriced)")
        } else {
            format!("Cost: ${dollars:.4}")
        }
    };
    let mut out = format!("Tokens: {input_tokens} in / {output_tokens} out · {cost_part}");
    for w in windows {
        out.push_str(&format!(" · {}: {:.0}%", line(&w.label), w.used_pct));
    }
    out
}

fn format_skills_list(state: &AppState, ctx: &Context, filter: &str) -> Outcome<String> {
    let needle = filter.trim().to_ascii_lowercase();
    let entries = ctx.candidates(state, None)?;
    let shared_surface = matches!(
        ctx.surface,
        SlashSurface::Tasks | SlashSurface::Assistants | SlashSurface::HomeDock
    );
    let mut lines = Vec::new();
    for c in entries {
        let e = c.entry;
        if e.kind != SlashKind::Skill {
            continue;
        }
        // On shared task/assistant surfaces, never persist personal, team-scoped, or agent-scoped
        // skill metadata into comments that can later be read after reassignment.
        if shared_surface
            && (matches!(
                e.skill_scope,
                Some(
                    SkillScope::Personal
                        | SkillScope::PersonalExternal
                        | SkillScope::Team
                        | SkillScope::Agent
                )
            ) || (e.skill_scope == Some(SkillScope::External) && e.team_id.is_some()))
        {
            continue;
        }
        // Never fall back to body-derived `when_to_use` excerpts in persisted notices or bridge listings.
        let desc = c.explicit_description.as_deref().unwrap_or("");
        if !needle.is_empty()
            && !e.name.to_ascii_lowercase().contains(&needle)
            && !e.qualified_name.to_ascii_lowercase().contains(&needle)
            && !e.label.to_ascii_lowercase().contains(&needle)
            && !desc.to_ascii_lowercase().contains(&needle)
        {
            continue;
        }
        let display = if e.requires_qualification {
            &e.qualified_name
        } else {
            &e.name
        };
        if desc.is_empty() {
            lines.push(format!("/{display}"));
        } else {
            lines.push(format!("/{display} — {desc}"));
        }
        if lines.len() >= 15 {
            break;
        }
    }
    if lines.is_empty() {
        Ok(if needle.is_empty() {
            "No skills available.".into()
        } else {
            format!("No skills matching `{}`.", line(filter))
        })
    } else {
        Ok(lines.join("\n"))
    }
}

pub(super) fn resolve(
    state: &AppState,
    ctx: &Context,
    p: &SlashExecuteParams,
    name: &str,
    args: &str,
    remote: bool,
    invocation: &SlashInvocation,
) -> Outcome<ControlStep> {
    let cmd = canonical(name);
    // Built-in bridge commands are executed by `crate::chat::router`.
    if ctx.surface == SlashSurface::Bridge && cmd != "skills" {
        return Ok(ControlStep::DispatchReady);
    }
    if !args.is_empty() && matches!(cmd, "cost" | "stop" | "new") {
        return Err(RpcError::invalid("This command takes no arguments.").into());
    }

    match cmd {
        "skills" => {
            let text = format_skills_list(state, ctx, args)?;
            return finish_notice(state, ctx, text, invocation);
        }
        "compact" => {
            let Some(chat) = &ctx.chat else {
                return Err(RpcError::invalid("Choose a chat first.").into());
            };
            let focus = (!args.trim().is_empty()).then(|| args.trim().to_owned());
            return Ok(ControlStep::CompactChat {
                chat_id: chat.id.clone(),
                focus,
                invocation: invocation.clone(),
            });
        }
        "new" => {
            if ctx.surface == SlashSurface::Chat {
                let Some(chat) = &ctx.chat else {
                    return Err(RpcError::invalid("Choose a chat first.").into());
                };
                state
                    .store
                    .reset_standalone_chat_context(&chat.id)
                    .map_err(map_store)?;
                return emit_chat_notice(
                    state,
                    &chat.id,
                    "New context started.".into(),
                    invocation,
                );
            }
            if ctx.surface == SlashSurface::Assistants {
                let company_id = ctx
                    .company
                    .as_ref()
                    .ok_or_else(|| RpcError::invalid("Choose a company first."))?;
                let agent = ctx
                    .agent
                    .as_ref()
                    .ok_or_else(|| RpcError::invalid("Choose an assistant first."))?;
                let db = state.store.company(company_id)?;
                let thread = db.create_empty_chat_thread(&agent.id).map_err(map_store)?;
                state.engine.publish(
                    company_id,
                    Event::TaskCreated {
                        task: thread.clone(),
                    },
                );
                return Ok(ControlStep::Done(SlashOutcome::ControlNotice {
                    notice: "Started a new assistant thread.".into(),
                    updated_chat: None,
                    message: None,
                    created_thread_id: Some(thread.id),
                }));
            }
            return Err(RpcError::invalid("This command is unavailable here.").into());
        }
        "cost" => {
            let windows: Vec<UsageWindow> = state
                .store
                .list_usage_windows()
                .unwrap_or_default()
                .into_iter()
                .filter(|w| ctx.adapter.is_some_and(|a| w.adapter == a))
                .collect();
            if ctx.surface == SlashSurface::Chat {
                let Some(chat) = &ctx.chat else {
                    return Err(RpcError::invalid("Choose a chat first.").into());
                };
                let totals = state
                    .store
                    .standalone_chat_cost(&chat.id)
                    .map_err(map_store)?;
                let text = format_cost(
                    totals.input_tokens,
                    totals.output_tokens,
                    totals.cost_e7,
                    totals.priced_count,
                    totals.unpriced_count,
                    &windows,
                );
                return emit_chat_notice(state, &chat.id, text, invocation);
            }
            let company_id = ctx
                .company
                .as_ref()
                .ok_or_else(|| RpcError::invalid("Choose a company first."))?;
            let db = state.store.company(company_id)?;
            let totals = db.entity_cost_totals(
                ctx.task.as_ref().map(|t| &t.id),
                ctx.agent.as_ref().map(|a| &a.id),
            )?;
            return Ok(plain_notice(format_cost(
                totals.input_tokens,
                totals.output_tokens,
                totals.cost_e7,
                totals.priced_count,
                totals.unpriced_count,
                &windows,
            )));
        }
        "stop" => {
            if ctx.surface == SlashSurface::Chat {
                let Some(chat) = &ctx.chat else {
                    return Err(RpcError::invalid("Choose a chat first.").into());
                };
                let cancelled = state.standalone_chat.cancel_chat(&chat.id);
                let text = if cancelled {
                    "Stopping the active reply."
                } else {
                    "No reply is currently running."
                };
                return emit_chat_notice(state, &chat.id, text.into(), invocation);
            }
            if ctx.task.is_none() && ctx.agent.is_none() {
                return Err(RpcError::invalid("Choose a task or agent to stop.").into());
            }
            let company_id = ctx
                .company
                .as_ref()
                .ok_or_else(|| RpcError::invalid("Choose a company first."))?;
            let db = state.store.company(company_id)?;
            let mut stopped = 0usize;
            for status in [RunStatus::Running, RunStatus::Queued] {
                let runs = db.list_runs(
                    &RunFilter {
                        agent_id: ctx
                            .task
                            .is_none()
                            .then(|| ctx.agent.as_ref().map(|a| a.id.clone()))
                            .flatten(),
                        task_id: ctx.task.as_ref().map(|t| t.id.clone()),
                        status: Some(status),
                        ..Default::default()
                    },
                    20,
                )?;
                for run in runs {
                    if state.engine.cancel_run(company_id, &run.id).is_ok() {
                        stopped += 1;
                    }
                }
            }
            let text = if stopped == 0 {
                "No active run to stop.".into()
            } else if stopped == 1 {
                "Stopped 1 active run.".into()
            } else {
                format!("Stopped {stopped} active runs.")
            };
            return Ok(plain_notice(text));
        }
        "harness" => {
            if args.is_empty() {
                let names: Vec<_> = state
                    .store
                    .list_harness_connections()?
                    .iter()
                    .map(|c| enum_str(&c.harness))
                    .collect();
                let text = if names.is_empty() {
                    "No connected agent tools.".into()
                } else {
                    names.join(", ")
                };
                return finish_notice(state, ctx, text, invocation);
            }
            let adapter = parse_enum::<AdapterKind>(args)
                .filter(|k| zerohead_runner::harness::HARNESSES.contains(k))
                .ok_or_else(|| RpcError::invalid("Unknown harness."))?;
            if state.store.harness_connection(adapter)?.is_none() {
                return Err(RpcError::invalid("Connect this tool first.").into());
            }
            let Some(chat) = &ctx.chat else {
                return Ok(ControlStep::DispatchReady);
            };
            let changing = adapter != chat.adapter;
            state
                .store
                .update_standalone_chat(
                    &chat.id,
                    StandaloneChatPatch {
                        adapter: Some(adapter),
                        model: changing.then_some(None),
                        effort: changing.then_some(None),
                        ..Default::default()
                    },
                )
                .map_err(map_store)?;
            let text = format!("Switched tool to {}.", enum_str(&adapter));
            return emit_chat_notice(state, &chat.id, text, invocation);
        }
        "company" => {
            let companies = state.store.list_companies()?;
            if args.is_empty() {
                let current = ctx
                    .chat
                    .as_ref()
                    .and_then(|c| c.company_id.as_ref())
                    .and_then(|id| companies.iter().find(|co| &co.id == id))
                    .map(|co| co.name.as_str())
                    .unwrap_or("Independent (no company)");
                let text = if companies.is_empty() {
                    format!("Company: {current}")
                } else {
                    let names: Vec<_> = companies.iter().map(|c| c.name.as_str()).collect();
                    format!("Company: {current} · Available: {}", names.join(", "))
                };
                return finish_notice(state, ctx, text, invocation);
            }
            let target = if args.eq_ignore_ascii_case("off") {
                None
            } else {
                let matches: Vec<_> = companies
                    .iter()
                    .filter(|c| c.name.eq_ignore_ascii_case(args))
                    .collect();
                if matches.len() != 1 {
                    return Err(RpcError::invalid("Choose one existing company or off.").into());
                }
                Some(matches[0].clone())
            };
            let Some(chat) = &ctx.chat else {
                return Ok(ControlStep::DispatchReady);
            };
            state
                .store
                .update_standalone_chat(
                    &chat.id,
                    StandaloneChatPatch {
                        company_id: Some(target.as_ref().map(|c| c.id.clone())),
                        ..Default::default()
                    },
                )
                .map_err(map_store)?;
            let text = match target {
                Some(co) => format!("Attached read-only company context: {}.", line(&co.name)),
                None => "Switched to independent chat (no company context).".into(),
            };
            return emit_chat_notice(state, &chat.id, text, invocation);
        }
        "model" | "effort" | "mode" => {}
        _ => return Ok(ControlStep::DispatchReady),
    }

    if cmd == "mode" && ctx.surface == SlashSurface::Chat {
        return finish_notice(
            state,
            ctx,
            "Standalone Chat always runs read-only and sandboxed.".into(),
            invocation,
        );
    }
    let Some(adapter) = ctx.adapter else {
        if args.is_empty() {
            return Ok(plain_notice("Choose a chat or agent first.".into()));
        }
        return Err(RpcError::invalid("Choose a chat or agent first.").into());
    };
    if !zerohead_runner::harness::HARNESSES.contains(&adapter) {
        return Err(RpcError::invalid("This adapter has no model settings.").into());
    }
    let (mut config, overridden) = if let Some(agent) = &ctx.agent {
        overlay_task_overrides(agent, ctx.task.as_ref())
    } else if let Some(chat) = &ctx.chat {
        (
            crate::standalone_chat::build_config_json(adapter, chat.model.as_deref(), chat.effort),
            false,
        )
    } else {
        return Err(RpcError::invalid("Choose a chat or agent first.").into());
    };
    let (key, value) = match cmd {
        "mode" => mode(adapter, args)?,
        "effort" if !args.is_empty() => (
            "effort",
            EffortLevel::from_name(args)
                .ok_or_else(|| RpcError::invalid("Unknown effort level."))?
                .as_str(),
        ),
        _ => (cmd, args),
    };
    if args.is_empty() {
        let current = config[key]
            .as_str()
            .or_else(|| {
                (key == "effort")
                    .then(|| config["thinking"].as_str())
                    .flatten()
            })
            .unwrap_or("default");
        let text = format!(
            "{cmd}: {}{}",
            line(current),
            if overridden && cmd != "mode" {
                " (task settings applied)"
            } else {
                ""
            }
        );
        return finish_notice(state, ctx, text, invocation);
    }
    if cmd == "mode" && remote {
        return Err(RpcError::conflict("Change execution mode on the computer itself.").into());
    }
    // A confirmed action targets the agent default. A task's own overrides stay in force.
    if let Some(agent) = &ctx.agent {
        config = agent.adapter_config.clone();
    }
    config[key] = json!(value);
    // Setting a Codex sandbox mode must clear the bypass flag, which otherwise takes precedence.
    if cmd == "mode"
        && adapter == AdapterKind::Codex
        && let Some(obj) = config.as_object_mut()
    {
        obj.remove("bypass_approvals_and_sandbox");
    }
    // Older saved configs can contain this server-only key.
    if let Some(obj) = config.as_object_mut() {
        obj.remove("secrets");
    }
    agent_config::check_strings(&config).map_err(RpcError::invalid)?;
    let existing = ctx.agent.as_ref().map(|a| &a.adapter_config);
    let config = agent_config::prepare(adapter, existing, &config).map_err(RpcError::invalid)?;
    if cmd != "mode" {
        validate_model(state, adapter, &config, cmd)?;
    }

    if let Some(chat) = &ctx.chat {
        let patch = match cmd {
            "model" => StandaloneChatPatch {
                model: Some(Some(value.to_owned())),
                ..Default::default()
            },
            "effort" => StandaloneChatPatch {
                effort: Some(EffortLevel::from_name(value)),
                ..Default::default()
            },
            _ => StandaloneChatPatch::default(),
        };
        state
            .store
            .update_standalone_chat(&chat.id, patch)
            .map_err(map_store)?;
        let text = match cmd {
            "model" => format!("Model switched to {}.", line(value)),
            "effort" => format!("Effort set to {}.", line(value)),
            _ => format!("Updated {cmd} to {}.", line(value)),
        };
        return emit_chat_notice(state, &chat.id, text, invocation);
    }

    if let Some(agent) = &ctx.agent {
        if p.confirm_agent_update != Some(true) {
            let mut action_payload = p.clone();
            action_payload.agent_id = Some(agent.id.clone());
            action_payload.confirm_agent_update = Some(true);
            let suffix = if overridden && cmd != "mode" {
                " Task overrides will remain in effect."
            } else {
                ""
            };
            return Ok(ControlStep::Done(SlashOutcome::ConfirmRequired {
                summary: format!(
                    "Change {}'s default {cmd} to {value}?{suffix}",
                    line(&agent.name)
                ),
                action_payload,
            }));
        }
        let company_id = ctx
            .company
            .as_ref()
            .ok_or_else(|| RpcError::invalid("Choose a company first."))?;
        let db = state.store.company(company_id)?;
        let mut updated = db.get_working_agent(&agent.id).map_err(map_store)?;
        updated.adapter_config = config;
        db.save_agent(&updated).map_err(map_store)?;
        db.add_activity(
            &Actor::User,
            "agent.updated",
            "agent",
            updated.id.as_str(),
            json!({}),
        )?;
        state.engine.announce_agent_updated(
            company_id,
            updated.clone(),
            zerohead_store::TeamsChanged::default(),
        );
        let suffix = if overridden && cmd != "mode" {
            " Task overrides remain in effect."
        } else {
            ""
        };
        return Ok(plain_notice(format!(
            "Updated {}'s default {cmd} to {value}.{suffix}",
            line(&updated.name)
        )));
    }

    Ok(ControlStep::DispatchReady)
}
