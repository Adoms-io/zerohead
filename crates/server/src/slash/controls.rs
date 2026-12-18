//! Zero-token reads and validation of requested control actions. The surface owns dispatch.
use serde_json::{Value, json};
use zerohead_core::{EffortLevel, parse_enum};
use zerohead_engine::{agent_config, fallback::overlay_task_overrides, openrouter};

use super::*;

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

pub(super) fn resolve(
    state: &AppState,
    ctx: &Context,
    p: &SlashExecuteParams,
    name: &str,
    args: &str,
    remote: bool,
) -> Outcome<Option<SlashOutcome>> {
    let notice = |notice: String| Ok(Some(SlashOutcome::ControlNotice { notice }));
    let cmd = canonical(name);
    if !args.is_empty() && matches!(cmd, "cost" | "stop" | "new") {
        return Err(RpcError::invalid("This command takes no arguments.").into());
    }
    if cmd == "harness" {
        if args.is_empty() {
            let names: Vec<_> = state
                .store
                .list_harness_connections()?
                .iter()
                .map(|c| enum_str(&c.harness))
                .collect();
            return notice(if names.is_empty() {
                "No connected agent tools.".into()
            } else {
                names.join(", ")
            });
        }
        let adapter = parse_enum::<AdapterKind>(args)
            .filter(|k| zerohead_runner::harness::HARNESSES.contains(k))
            .ok_or_else(|| RpcError::invalid("Unknown harness."))?;
        if state.store.harness_connection(adapter)?.is_none() {
            return Err(RpcError::invalid("Connect this tool first.").into());
        }
    }
    if cmd == "company"
        && !args.is_empty()
        && !args.eq_ignore_ascii_case("off")
        && state
            .store
            .list_companies()?
            .iter()
            .filter(|c| c.name.eq_ignore_ascii_case(args))
            .count()
            != 1
    {
        return Err(RpcError::invalid("Choose one existing company or off.").into());
    }
    if !matches!(cmd, "model" | "effort" | "mode") {
        return Ok(None);
    }
    if cmd == "mode" && ctx.surface == SlashSurface::Chat {
        return notice("Standalone Chat always runs read-only and sandboxed.".into());
    }
    let Some(adapter) = ctx.adapter else {
        if args.is_empty() {
            return notice("Choose a chat or agent first.".into());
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
        return notice(format!(
            "{cmd}: {}{}",
            line(current),
            if overridden && cmd != "mode" {
                " (task settings applied)"
            } else {
                ""
            }
        ));
    }
    if cmd == "mode" && remote {
        return Err(RpcError::conflict("Change execution mode on the computer itself.").into());
    }
    // A confirmed action targets the agent default. A task's own overrides stay in force.
    if let Some(agent) = &ctx.agent {
        config = agent.adapter_config.clone();
    }
    config[key] = json!(value);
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
    if let Some(agent) = &ctx.agent
        && p.confirm_agent_update != Some(true)
    {
        let mut action_payload = p.clone();
        action_payload.agent_id = Some(agent.id.clone());
        action_payload.confirm_agent_update = Some(true);
        let suffix = if overridden && cmd != "mode" {
            " Task overrides will remain in effect."
        } else {
            ""
        };
        return Ok(Some(SlashOutcome::ConfirmRequired {
            summary: format!(
                "Change {}'s default {cmd} to {value}?{suffix}",
                line(&agent.name)
            ),
            action_payload,
        }));
    }
    Ok(None)
}
