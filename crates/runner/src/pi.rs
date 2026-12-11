//! The Pi coding agent adapter: `pi --mode json`, with a private per-run `--agent-dir` for the
//! MCP server configuration and the bearer token in an environment variable.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::RunEvent;
use crate::pi_stream::Parser;
use crate::process::StreamParser;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, agent_session,
    mcp_file, platform, process,
};

const HINT: &str = "Install Pi so `pi` is on PATH, or set `command` in the adapter config to \
the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str =
    "command, provider, model, effort, thinking, tools, exclude_tools, session_dir, env, secrets";

/// `--thinking` levels from the captured Pi 1.7.0 help text.
const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The Pi stream parser without its `Session` event. A run's private agent folder is deleted when
/// the run ends, and the session file with it, so there is nothing a later run could resume.
#[derive(Default)]
struct NoSession(Parser);

impl StreamParser for NoSession {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent> {
        let mut events = self.0.on_line(line);
        events.retain(|event| !matches!(event, RunEvent::Session { .. }));
        events
    }

    fn result_text(&self) -> Option<String> {
        self.0.result_text()
    }

    fn failure_message(&self) -> Option<String> {
        self.0.failure_message()
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.0.zero_exit_succeeds()
    }
}

/// Environment variable holding this run's MCP bearer token. Referenced by `${ZEROHEAD_MCP_TOKEN}`
/// in the per-run `mcp.json`; the secret is never written into the file or arguments.
const MCP_TOKEN_ENV: &str = "ZEROHEAD_MCP_TOKEN";

pub struct Pi;

/// What `RunSpec::config` may hold for this adapter. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The program to run instead of `pi`.
    command: Option<String>,
    /// Passed to `--provider`. Requires `model` (per `pi --help`).
    provider: Option<String>,
    /// Passed to `--model` (`provider/id` and optional `:<thinking>`).
    model: Option<String>,
    /// Unified effort level, passed to `--thinking` (takes precedence over legacy `thinking`).
    effort: Option<String>,
    /// Legacy alias for `effort`, passed to `--thinking`.
    thinking: Option<String>,
    /// Passed to `--tools` (comma-separated allowlist).
    tools: Option<String>,
    /// Passed to `--exclude-tools` (comma-separated denylist).
    exclude_tools: Option<String>,
    /// Passed to `--session-dir`. zerohead cannot resume a Pi session (the run's agent folder is
    /// deleted), so this only chooses where Pi writes its session file.
    session_dir: Option<String>,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[async_trait]
impl AgentAdapter for Pi {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Pi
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
        let program = config.command.as_deref().unwrap_or("pi");
        // Reject the config and resolve the executable before creating any private directory.
        let mut command = platform::command_with_env(program, HINT, env.as_ref())?;
        // A private agent folder for this run, with only what zerohead writes. The owner's own Pi
        // folder (sign-in, settings) is never read, copied, linked or written.
        let agent_dir = mcp_file::write_named(
            "zerohead-pi-",
            None,
            "mcp",
            ".json",
            &mcp_config(spec.mcp.as_ref()),
        )
        .map_err(|error| {
            RunnerError::InvalidConfig(format!(
                "could not create the private Pi agent directory: {error}"
            ))
        })?;
        command
            .args(arguments(&spec, &config, agent_dir.dir()))
            .current_dir(&spec.cwd)
            // The flag wins anyway; not inheriting the owner's value keeps them apart.
            .env_remove("PI_CODING_AGENT_DIR")
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        match &spec.mcp {
            Some(mcp) => {
                command.env(MCP_TOKEN_ENV, &mcp.token);
            }
            None => {
                command.env_remove(MCP_TOKEN_ENV);
            }
        }
        let secrets = for_run(&spec, &config.secrets);
        let session = agent_session::add(&mut command, &spec)?;
        // Prompt is passed after `--` so a leading dash is never parsed as a flag; stdin is closed.
        process::start_with_env(
            &spec,
            env.as_ref(),
            command,
            String::new(),
            NoSession::default(),
            secrets,
            std::iter::once(agent_dir).chain(session).collect(),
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
    if config.provider.is_some() && config.model.is_none() {
        return Err(RunnerError::InvalidConfig(
            "`provider` requires `model` for the pi adapter".to_owned(),
        ));
    }
    if let Some(level) = config.effort.as_deref()
        && !THINKING_LEVELS.contains(&level)
    {
        return Err(RunnerError::InvalidConfig(format!(
            "effort `{level}` is not one of {}",
            THINKING_LEVELS.join(", ")
        )));
    }
    if let Some(level) = config.thinking.as_deref()
        && !THINKING_LEVELS.contains(&level)
    {
        return Err(RunnerError::InvalidConfig(format!(
            "thinking `{level}` is not one of {}",
            THINKING_LEVELS.join(", ")
        )));
    }
    Ok(config)
}

fn arguments(spec: &RunSpec, config: &Config, agent_dir: &Path) -> Vec<String> {
    let mut args = vec!["--mode".to_owned(), "json".to_owned()];
    if let Some(provider) = &config.provider {
        args.extend(["--provider".to_owned(), provider.clone()]);
    }
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Some(thinking) = config.effort.as_deref().or(config.thinking.as_deref()) {
        args.extend(["--thinking".to_owned(), thinking.to_owned()]);
    }
    if let Some(tools) = &config.tools {
        args.extend(["--tools".to_owned(), tools.clone()]);
    }
    if let Some(exclude) = &config.exclude_tools {
        args.extend(["--exclude-tools".to_owned(), exclude.clone()]);
    }
    if let Some(system_append) = &spec.system_append {
        args.extend(["--append-system-prompt".to_owned(), system_append.clone()]);
    }
    // `spec.resume_session` is ignored on purpose: see `NoSession`.
    if let Some(session_dir) = &config.session_dir {
        args.extend(["--session-dir".to_owned(), session_dir.clone()]);
    }
    args.extend([
        "--agent-dir".to_owned(),
        agent_dir.to_string_lossy().into_owned(),
    ]);
    if spec.mcp.is_none() {
        args.push("--no-mcp".to_owned());
    }
    args.push("--".to_owned());
    args.push(spec.prompt.clone());
    args
}

/// Pi `mcp.json`. The bearer token stays in `ZEROHEAD_MCP_TOKEN`, never in the file. Without an
/// endpoint the file names no server.
pub(crate) fn mcp_config(mcp: Option<&McpEndpoint>) -> String {
    let servers = match mcp {
        Some(mcp) => json!({
            "zerohead": {
                "type": "http",
                "url": mcp.url,
                "headers": {
                    "Authorization": format!("Bearer ${{{MCP_TOKEN_ENV}}}")
                }
            }
        }),
        None => json!({}),
    };
    json!({ "mcpServers": servers }).to_string()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Pi,
            config: json!(null),
            cwd: PathBuf::from("/work/project"),
            prompt: "Do the thing".into(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout: Duration::from_secs(60),
        }
    }

    fn line(spec: &RunSpec, config: Value, agent_dir: &Path) -> Vec<String> {
        let config = parse_config(&config).unwrap();
        arguments(spec, &config, agent_dir)
    }

    #[test]
    fn command_lines_golden() {
        let plain = spec();
        assert_eq!(
            line(&plain, json!(null), Path::new("/tmp/zerohead-pi-1")),
            [
                "--mode",
                "json",
                "--agent-dir",
                "/tmp/zerohead-pi-1",
                "--no-mcp",
                "--",
                "Do the thing"
            ]
        );

        let mut full = spec();
        full.system_append = Some("Be brief.".into());
        full.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "sekret-token-should-not-leak".into(),
        });
        // Ignored: a Pi run cannot be resumed.
        full.resume_session = Some("sess-1".into());
        full.prompt = "- leading dash".into();
        assert_eq!(
            line(
                &full,
                json!({
                    "provider": "openai",
                    "model": "gpt-5",
                    "thinking": "high",
                    "tools": "read,bash",
                    "exclude_tools": "write",
                    "session_dir": "/sessions",
                }),
                Path::new("/tmp/zerohead-pi-123")
            ),
            [
                "--mode",
                "json",
                "--provider",
                "openai",
                "--model",
                "gpt-5",
                "--thinking",
                "high",
                "--tools",
                "read,bash",
                "--exclude-tools",
                "write",
                "--append-system-prompt",
                "Be brief.",
                "--session-dir",
                "/sessions",
                "--agent-dir",
                "/tmp/zerohead-pi-123",
                "--",
                "- leading dash",
            ]
        );
    }

    #[test]
    fn mcp_config_uses_env_placeholder_never_the_token() {
        let token = "sekret-token-should-not-leak";
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: token.into(),
        };
        let raw = mcp_config(Some(&mcp));
        assert!(!raw.contains(token), "{raw}");
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed,
            json!({
                "mcpServers": {
                    "zerohead": {
                        "type": "http",
                        "url": "http://127.0.0.1:4747/mcp",
                        "headers": {
                            "Authorization": "Bearer ${ZEROHEAD_MCP_TOKEN}"
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn mcp_config_without_an_endpoint_names_no_server() {
        let parsed: Value = serde_json::from_str(&mcp_config(None)).unwrap();
        assert_eq!(parsed, json!({"mcpServers": {}}));
    }

    #[test]
    fn the_session_event_is_dropped_and_the_rest_of_the_stream_is_kept() {
        let mut parser = NoSession::default();
        let events = parser.on_line(
            r#"{"type":"session","version":3,"id":"s1","timestamp":"2026-01-01T00:00:00Z","cwd":"/"}"#,
        );
        assert!(events.is_empty(), "{events:?}");
        parser.on_line(r#"{"type":"agent_end","messages":[],"willRetry":false}"#);
        parser.on_line(r#"{"type":"agent_settled","aborted":false}"#);
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn config_validation_rejects_args_bad_thinking_and_provider_without_model() {
        let err = parse_config(&json!({"args": ["--approve"]}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("free-form arguments are not supported"),
            "{err}"
        );
        for key in [
            "command",
            "provider",
            "model",
            "thinking",
            "tools",
            "exclude_tools",
            "session_dir",
            "env",
            "secrets",
        ] {
            assert!(err.contains(key), "{key} missing from {err}");
        }
        let err = parse_config(&json!({"provider": "openai"}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("model"), "{err}");
        let err = parse_config(&json!({"thinking": "galaxy"}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("thinking"), "{err}");
        let err = parse_config(&json!({"typo": 1})).unwrap_err().to_string();
        assert!(err.contains("typo"), "{err}");
        assert!(parse_config(&Value::Null).unwrap().command.is_none());
    }

    #[test]
    fn effort_maps_to_thinking_and_falls_back_to_legacy_thinking() {
        let run = spec();
        let dir = PathBuf::from("/tmp/pi-agent");

        let cfg = parse_config(&json!({"effort": "xhigh"})).unwrap();
        let args = arguments(&run, &cfg, &dir);
        let pos = args
            .iter()
            .position(|a| a == "--thinking")
            .expect("--thinking");
        assert_eq!(args[pos + 1], "xhigh");

        let both = parse_config(&json!({"effort": "high", "thinking": "low"})).unwrap();
        let args = arguments(&run, &both, &dir);
        let pos = args
            .iter()
            .position(|a| a == "--thinking")
            .expect("--thinking");
        assert_eq!(args[pos + 1], "high");

        let legacy = parse_config(&json!({"thinking": "medium"})).unwrap();
        let args = arguments(&run, &legacy, &dir);
        let pos = args
            .iter()
            .position(|a| a == "--thinking")
            .expect("--thinking");
        assert_eq!(args[pos + 1], "medium");

        // Pi supports off..max, and rejects `ultra`.
        for ok in ["off", "minimal", "low", "medium", "high", "xhigh", "max"] {
            assert!(parse_config(&json!({"effort": ok})).is_ok(), "{ok}");
        }
        assert!(parse_config(&json!({"effort": "ultra"})).is_err());
    }
}
