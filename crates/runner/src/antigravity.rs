//! The Antigravity (`agy`) adapter: `--input-format stream-json --output-format stream-json`,
//! sending one NDJSON user turn on stdin and wiring zerohead's `/mcp` through a static,
//! secret-free `stdio` entry in `~/.gemini/config/mcp_config.json` (`zerohead agent mcp-stdio`)
//! backed by the run's private `0600` `ZEROHEAD_AGENT_SESSION` file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use zerohead_core::EffortLevel;

use crate::antigravity_config;
use crate::antigravity_stream::Parser;
use crate::codex::prompt_text;
use crate::platform;
use crate::redact::for_run;
use crate::{AdapterKind, AgentAdapter, RunHandle, RunSpec, RunnerError, agent_session, process};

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

/// Effort suffixes that `agy models` prints on variant IDs and that conflict with `--effort=...`.
const EFFORT_SUFFIXES: &[&str] = &["-low", "-medium", "-high", "-xhigh", "-max", "-none"];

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
        self.start_in_environment(spec, None).await
    }

    async fn start_in_environment(
        &self,
        spec: RunSpec,
        env: Option<crate::env::RunEnvironment>,
    ) -> Result<RunHandle, RunnerError> {
        let config = parse_config(&spec.config)?;
        validate_resume_id(spec.resume_session.as_deref())?;
        let program = config.command.as_deref().unwrap_or("agy");
        // Reject the config and resolve the executable before touching settings or temp files.
        let mut command = platform::command_with_env(program, HINT, env.as_ref())?;
        command
            .args(arguments(&spec, &config)?)
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        let secrets = for_run(&spec, &config.secrets);
        if spec.mcp.is_some() && env.is_none() {
            let home = home_of(&config, &spec).ok_or_else(|| {
                RunnerError::Refused(
                    "could not find the home folder, so Antigravity's settings cannot be found. \
                     The run was not started"
                        .to_owned(),
                )
            })?;
            tokio::task::spawn_blocking(move || {
                let dir = home.join(".gemini").join("config");
                antigravity_config::guard(&dir)?;
                antigravity_config::ensure_entry(&dir).map(drop)
            })
            .await
            .map_err(|error| RunnerError::Refused(format!("settings check failed: {error}")))?
            .map_err(RunnerError::Refused)?;
        }
        let session = agent_session::add(&mut command, &spec)?;
        let prompt = prompt_stdin(&spec);
        process::start_with_env(
            &spec,
            env.as_ref(),
            command,
            prompt,
            Parser::default(),
            secrets,
            session.into_iter().collect(),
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
        return Err(RunnerError::InvalidConfig(problem.to_owned()));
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

/// Strips a trailing effort suffix (`-low`, `-medium`, `-high`, `-xhigh`, `-max`, `-none`) when
/// `--effort` is explicitly passed, so `agy` does not exit 1 with
/// `--model ... conflicts with --effort=...`.
fn strip_effort_suffix(model: &str) -> &str {
    for suffix in EFFORT_SUFFIXES {
        if let Some(base) = model.strip_suffix(suffix)
            && !base.is_empty()
        {
            return base;
        }
    }
    model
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

/// Formats the run prompt as one NDJSON `user` message for `agy --input-format stream-json`.
fn prompt_stdin(spec: &RunSpec) -> String {
    let mut line = json!({
        "event": "user",
        "message": { "content": prompt_text(spec) },
    })
    .to_string();
    line.push('\n');
    line
}

fn arguments(spec: &RunSpec, config: &Config) -> Result<Vec<String>, RunnerError> {
    let mut args = vec![
        "--input-format".to_owned(),
        "stream-json".to_owned(),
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
        let model_arg = if config.effort.is_some() {
            strip_effort_suffix(model)
        } else {
            model.as_str()
        };
        args.extend(["--model".to_owned(), model_arg.to_owned()]);
    }
    if let Some(effort) = &config.effort {
        args.extend(["--effort".to_owned(), agy_effort_arg(effort)?.to_owned()]);
    }
    if let Some(session) = &spec.resume_session {
        args.extend(["--resume".to_owned(), session.clone()]);
    }
    Ok(args)
}

fn home_of(config: &Config, spec: &RunSpec) -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    spec.env
        .iter()
        .rev()
        .find(|(key, _)| key_is(key, name))
        .map(|(_, value)| value.as_str())
        .or_else(|| {
            config
                .env
                .iter()
                .find(|(key, _)| key_is(key, name))
                .map(|(_, value)| value.as_str())
        })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
}

fn key_is(key: &str, name: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case(name)
    } else {
        key == name
    }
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
    fn default_arguments_use_stream_json_input_and_output_without_dash_p() {
        let s = spec();
        let cfg = parse_config(&json!({})).unwrap();
        let args = arguments(&s, &cfg).unwrap();
        assert_eq!(
            args,
            vec![
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--mode",
                "auto",
                "--dangerously-skip-permissions",
            ]
        );
        assert!(!args.iter().any(|a| a == "-p" || a == "--settings"));
    }

    #[test]
    fn maps_off_effort_to_none_and_strips_conflicting_model_suffix() {
        let mut s = spec();
        s.resume_session = Some("conv-42".to_owned());
        let cfg = parse_config(&json!({
            "model": "gemini-4-neon-high",
            "effort": "off",
            "mode": "plan",
            "skip_permissions": false,
            "sandbox": true,
            "disable_slash_commands": true
        }))
        .unwrap();
        let args = arguments(&s, &cfg).unwrap();
        assert_eq!(
            args,
            vec![
                "--input-format",
                "stream-json",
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
            ]
        );
    }

    #[test]
    fn keeps_model_suffix_when_effort_is_unset() {
        let s = spec();
        let cfg = parse_config(&json!({
            "model": "gemini-4-neon-xhigh"
        }))
        .unwrap();
        let args = arguments(&s, &cfg).unwrap();
        assert!(
            args.windows(2)
                .any(|w| w == ["--model", "gemini-4-neon-xhigh"])
        );
    }

    #[test]
    fn prompt_stdin_writes_ndjson_user_event() {
        let mut s = spec();
        s.system_append = Some("System note".to_owned());
        let raw = prompt_stdin(&s);
        assert!(raw.ends_with('\n'));
        let val: Value = serde_json::from_str(raw.trim_end()).unwrap();
        assert_eq!(val["event"], "user");
        assert_eq!(
            val["message"]["content"],
            "# Additional instructions\n\nSystem note\n\n# Task\n\nhello"
        );
    }

    #[test]
    fn rejects_unsupported_effort_mode_and_args_without_duplicate_model_prefix() {
        assert!(parse_config(&json!({"effort": "minimal"})).is_err());
        assert!(parse_config(&json!({"effort": "ultra"})).is_err());
        assert!(parse_config(&json!({"mode": "yolo"})).is_err());
        assert!(parse_config(&json!({"args": ["--foo"]})).is_err());
        let err = parse_config(&json!({"model": "--bad"})).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("model must be"), "{msg}");
        assert!(!msg.contains("model model"), "{msg}");
        assert!(validate_resume_id(Some("-bad")).is_err());
        assert!(validate_resume_id(Some("bad id with space")).is_err());
    }
}
