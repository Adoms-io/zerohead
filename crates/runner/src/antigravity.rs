//! The Antigravity (`agy`) adapter: print mode, streamed JSON on stdout, the prompt on stdin,
//! and per-run zerohead `/mcp` wired through a private `0600` `--settings` JSON file.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use zerohead_core::EffortLevel;

use crate::antigravity_stream::Parser;
use crate::codex::prompt_text;
use crate::platform;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, agent_session,
    mcp_file, process,
};

const HINT: &str = "Install Antigravity CLI so `agy` is on PATH, or set `command` in the adapter \
config to the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str =
    "command, model, effort, mode, skip_permissions, sandbox, disable_slash_commands, env, secrets";

/// `--mode` choices accepted by `agy`.
const MODES: &[&str] = &["auto", "accept-edits", "plan"];

/// Effort levels accepted by `agy --effort` (`EffortLevel::Off` maps to `"none"`).
const EFFORTS: &[EffortLevel] = &[
    EffortLevel::Off,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
    EffortLevel::Max,
];

pub struct Antigravity;

/// What `RunSpec::config` may hold for this adapter. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The program to run instead of `agy`.
    command: Option<String>,
    /// Passed to `--model`.
    model: Option<String>,
    /// Unified effort level (`off` maps to `agy --effort none`).
    effort: Option<String>,
    /// Passed to `--mode`. Defaults to `"auto"`.
    mode: Option<String>,
    /// Passes `--dangerously-skip-permissions`. Defaults to `true` for unattended runs.
    skip_permissions: Option<bool>,
    /// Passes `--sandbox` when true.
    sandbox: bool,
    /// Passes `--disable-slash-commands` when true.
    disable_slash_commands: bool,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[async_trait]
impl AgentAdapter for Antigravity {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Antigravity
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let config = parse_config(&spec.config)?;
        validate_resume_id(spec.resume_session.as_deref())?;
        let program = config.command.as_deref().unwrap_or("agy");
        // Reject the config and resolve the executable before creating any temp file.
        let mut command = platform::command(program, HINT)?;
        let settings_file = match &spec.mcp {
            Some(mcp) => Some(
                mcp_file::write_named(
                    "zerohead-agy-",
                    None,
                    "settings",
                    ".json",
                    &mcp_settings(mcp),
                )
                .map_err(|error| {
                    RunnerError::InvalidConfig(format!(
                        "could not create the private Antigravity MCP settings file: {error}"
                    ))
                })?,
            ),
            None => None,
        };
        let settings_path = settings_file.as_ref().map(|file| file.path().to_path_buf());
        command
            .args(arguments(&spec, &config, settings_path.as_deref())?)
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        let secrets = for_run(&spec, &config.secrets);
        let session = agent_session::add(&mut command, &spec)?;
        process::start(
            command,
            prompt_text(&spec),
            spec.timeout,
            Parser::default(),
            secrets,
            settings_file.into_iter().chain(session).collect(),
        )
    }
}

fn parse_config(config: &Value) -> Result<Config, RunnerError> {
    if config.is_null() {
        return Ok(Config::default());
    }
    if config.get("args").is_some() {
        return Err(RunnerError::InvalidConfig(format!(
            "free-form arguments are not supported; the config keys are {CONFIG_KEYS}"
        )));
    }
    let config = Config::deserialize(config)
        .map_err(|error| RunnerError::InvalidConfig(error.to_string()))?;
    mode(&config)?;
    if let Some(model) = config.model.as_deref()
        && let Some(problem) = crate::cursor::model_problem(model)
    {
        return Err(RunnerError::InvalidConfig(format!("model {problem}")));
    }
    if let Some(effort) = config.effort.as_deref() {
        agy_effort_arg(effort)?;
    }
    Ok(config)
}

fn mode(config: &Config) -> Result<&str, RunnerError> {
    let m = config.mode.as_deref().unwrap_or("auto");
    if MODES.contains(&m) {
        Ok(m)
    } else {
        Err(RunnerError::InvalidConfig(format!(
            "mode `{m}` is not one of {}",
            MODES.join(", ")
        )))
    }
}

/// Maps a zerohead [`EffortLevel`] name to the value `agy --effort` expects.
fn agy_effort_arg(raw: &str) -> Result<&'static str, RunnerError> {
    let Some(level) = EffortLevel::from_name(raw) else {
        return Err(RunnerError::InvalidConfig(format!(
            "effort `{raw}` is not a valid effort level"
        )));
    };
    if !EFFORTS.contains(&level) {
        return Err(RunnerError::InvalidConfig(format!(
            "effort `{raw}` is not supported by Antigravity (use off, low, medium, high, xhigh, or max)"
        )));
    }
    Ok(match level {
        EffortLevel::Off => "none",
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Xhigh => "xhigh",
        EffortLevel::Max => "max",
        EffortLevel::Minimal | EffortLevel::Ultra => unreachable!(),
    })
}

fn validate_resume_id(session: Option<&str>) -> Result<(), RunnerError> {
    let Some(id) = session else {
        return Ok(());
    };
    if id.is_empty()
        || id.len() > 128
        || id.starts_with('-')
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
    {
        return Err(RunnerError::InvalidConfig(
            "resume_session is not a valid Antigravity conversation ID".to_owned(),
        ));
    }
    Ok(())
}

fn arguments(
    spec: &RunSpec,
    config: &Config,
    settings_path: Option<&Path>,
) -> Result<Vec<String>, RunnerError> {
    let mut args = vec![
        "-p".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--mode".to_owned(),
        mode(config)?.to_owned(),
    ];
    if config.skip_permissions.unwrap_or(true) {
        args.push("--dangerously-skip-permissions".to_owned());
    }
    if config.sandbox {
        args.push("--sandbox".to_owned());
    }
    if config.disable_slash_commands {
        args.push("--disable-slash-commands".to_owned());
    }
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Some(effort) = &config.effort {
        args.extend(["--effort".to_owned(), agy_effort_arg(effort)?.to_owned()]);
    }
    if let Some(session) = &spec.resume_session {
        args.extend(["--resume".to_owned(), session.clone()]);
    }
    if let Some(path) = settings_path {
        args.extend(["--settings".to_owned(), path.to_string_lossy().into_owned()]);
    }
    Ok(args)
}

fn mcp_settings(mcp: &McpEndpoint) -> String {
    json!({
        "mcpServers": {
            "zerohead": {
                "url": mcp.url,
                "headers": {
                    "Authorization": format!("Bearer {}", mcp.token),
                },
            }
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".to_owned(),
            agent_id: "a1".to_owned(),
            task_id: Some("t1".to_owned()),
            adapter: AdapterKind::Antigravity,
            config: json!({}),
            cwd: PathBuf::from("/tmp"),
            prompt: "hello".to_owned(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout: Duration::from_secs(30),
        }
    }

    #[test]
    fn default_arguments_match_expected_flags() {
        let s = spec();
        let cfg = parse_config(&json!({})).unwrap();
        let args = arguments(&s, &cfg, None).unwrap();
        assert_eq!(
            args,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--mode",
                "auto",
                "--dangerously-skip-permissions",
            ]
        );
    }

    #[test]
    fn maps_off_effort_to_none_and_passes_optional_flags() {
        let mut s = spec();
        s.resume_session = Some("conv-42".to_owned());
        let cfg = parse_config(&json!({
            "model": "gemini-4-neon",
            "effort": "off",
            "mode": "plan",
            "skip_permissions": false,
            "sandbox": true,
            "disable_slash_commands": true
        }))
        .unwrap();
        let path = Path::new("/tmp/settings.json");
        let args = arguments(&s, &cfg, Some(path)).unwrap();
        assert_eq!(
            args,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--mode",
                "plan",
                "--sandbox",
                "--disable-slash-commands",
                "--model",
                "gemini-4-neon",
                "--effort",
                "none",
                "--resume",
                "conv-42",
                "--settings",
                "/tmp/settings.json",
            ]
        );
    }

    #[test]
    fn rejects_unsupported_effort_mode_and_args() {
        assert!(parse_config(&json!({"effort": "minimal"})).is_err());
        assert!(parse_config(&json!({"effort": "ultra"})).is_err());
        assert!(parse_config(&json!({"mode": "yolo"})).is_err());
        assert!(parse_config(&json!({"args": ["--foo"]})).is_err());
        assert!(parse_config(&json!({"model": "--bad"})).is_err());
        assert!(validate_resume_id(Some("-bad")).is_err());
        assert!(validate_resume_id(Some("bad id with space")).is_err());
    }

    #[test]
    fn mcp_settings_uses_bearer_header_and_streamable_http_url() {
        let raw = mcp_settings(&McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".to_owned(),
            token: "secret-token-123".to_owned(),
        });
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            val["mcpServers"]["zerohead"]["url"],
            "http://127.0.0.1:4747/mcp"
        );
        assert_eq!(
            val["mcpServers"]["zerohead"]["headers"]["Authorization"],
            "Bearer secret-token-123"
        );
    }
}
