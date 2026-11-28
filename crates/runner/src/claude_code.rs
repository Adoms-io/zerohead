//! The Claude Code adapter: print mode, streamed JSON on stdout, the prompt on stdin.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::claude_stream::Parser;
use crate::platform;
use crate::{AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, process};

const HINT: &str = "Install Claude Code so `claude` is on PATH, or set `command` in the adapter \
config to the full path of the executable";

/// `--permission-mode` choices from the captured help text.
const PERMISSION_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];

pub struct ClaudeCode;

/// What `RunSpec::config` may hold for this adapter. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The program to run instead of `claude`.
    command: Option<String>,
    model: Option<String>,
    /// Defaults to `bypassPermissions` when omitted.
    permission_mode: Option<String>,
    /// Passed to `--allowedTools` as one argument.
    allowed_tools: Option<String>,
    max_turns: Option<u64>,
    /// When false (the default), `--strict-mcp-config` is set so user MCP servers are not loaded.
    inherit_user_mcp: bool,
    /// Extra arguments, added last.
    args: Vec<String>,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
}

#[async_trait]
impl AgentAdapter for ClaudeCode {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let config = parse_config(&spec.config)?;
        let program = config.command.as_deref().unwrap_or("claude");
        let mut command = platform::command(program, HINT)?;
        command
            .args(arguments(&spec, &config)?)
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        // The prompt is not an argument: print mode reads it from stdin when none is given.
        process::start(command, spec.prompt, spec.timeout, Parser::default())
    }
}

fn parse_config(config: &Value) -> Result<Config, RunnerError> {
    if config.is_null() {
        return Ok(Config::default());
    }
    let config = Config::deserialize(config)
        .map_err(|error| RunnerError::InvalidConfig(error.to_string()))?;
    permission_mode(&config)?;
    Ok(config)
}

fn permission_mode(config: &Config) -> Result<&str, RunnerError> {
    let mode = config
        .permission_mode
        .as_deref()
        .unwrap_or("bypassPermissions");
    if PERMISSION_MODES.contains(&mode) {
        Ok(mode)
    } else {
        Err(RunnerError::InvalidConfig(format!(
            "permission_mode `{mode}` is not one of {}",
            PERMISSION_MODES.join(", ")
        )))
    }
}

fn arguments(spec: &RunSpec, config: &Config) -> Result<Vec<String>, RunnerError> {
    let mut args = vec![
        "-p".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--permission-mode".to_owned(),
        permission_mode(config)?.to_owned(),
    ];
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Some(system_append) = &spec.system_append {
        args.extend(["--append-system-prompt".to_owned(), system_append.clone()]);
    }
    if let Some(session) = &spec.resume_session {
        args.extend(["--resume".to_owned(), session.clone()]);
    }
    if let Some(turns) = config.max_turns {
        args.extend(["--max-turns".to_owned(), turns.to_string()]);
    }
    if let Some(tools) = &config.allowed_tools {
        args.extend(["--allowedTools".to_owned(), tools.clone()]);
    }
    if let Some(mcp) = &spec.mcp {
        args.extend(["--mcp-config".to_owned(), mcp_config(mcp)]);
    }
    if !config.inherit_user_mcp {
        args.push("--strict-mcp-config".to_owned());
    }
    args.extend(config.args.iter().cloned());
    Ok(args)
}

fn mcp_config(mcp: &McpEndpoint) -> String {
    json!({
        "mcpServers": {
            "zerohead": {
                "type": "http",
                "url": mcp.url,
                "headers": {"Authorization": format!("Bearer {}", mcp.token)},
            }
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::{AdapterKind, McpEndpoint, RunSpec, RunnerError};

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            adapter: AdapterKind::ClaudeCode,
            config: json!(null),
            cwd: PathBuf::from("."),
            prompt: "Do the thing".into(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout: Duration::from_secs(60),
        }
    }

    fn line(spec: &RunSpec, config: Value) -> Vec<String> {
        let config = parse_config(&config).unwrap();
        arguments(spec, &config).unwrap()
    }

    #[test]
    fn command_lines() {
        let plain = spec();
        let cases: Vec<(&str, RunSpec, Value, Vec<&str>)> = vec![
            (
                "defaults",
                plain.clone(),
                json!(null),
                vec![
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "bypassPermissions",
                    "--strict-mcp-config",
                ],
            ),
            (
                "model, tools, turns and permission mode",
                plain.clone(),
                json!({
                    "model": "opus",
                    "permission_mode": "dontAsk",
                    "allowed_tools": "Bash",
                    "max_turns": 3,
                }),
                vec![
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--permission-mode",
                    "dontAsk",
                    "--model",
                    "opus",
                    "--max-turns",
                    "3",
                    "--allowedTools",
                    "Bash",
                    "--strict-mcp-config",
                ],
            ),
        ];
        for (name, spec, config, expected) in cases {
            assert_eq!(line(&spec, config), expected, "{name}");
            assert!(
                !line(&spec, json!(null))
                    .iter()
                    .any(|arg| arg == "Do the thing"),
                "the prompt stays off the command line"
            );
        }

        let mut full = spec();
        full.system_append = Some("Be brief.".into());
        full.resume_session = Some("s-1".into());
        full.prompt = "p".repeat(40_000);
        let args = line(
            &full,
            json!({"model": "opus", "args": ["--max-budget-usd", "1"]}),
        );
        assert_eq!(
            &args[6..],
            [
                "--model",
                "opus",
                "--append-system-prompt",
                "Be brief.",
                "--resume",
                "s-1",
                "--strict-mcp-config",
                "--max-budget-usd",
                "1",
            ]
        );
        assert!(args.iter().all(|arg| arg.len() < 1000), "{args:?}");
    }

    #[test]
    fn the_tool_endpoint_is_passed_as_mcp_config() {
        let mut spec = spec();
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "secret".into(),
        });
        let args = line(&spec, json!(null));
        let config_at = args.iter().position(|arg| arg == "--mcp-config").unwrap();
        let config: Value = serde_json::from_str(&args[config_at + 1]).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"zerohead": {
                "type": "http",
                "url": "http://127.0.0.1:4747/mcp",
                "headers": {"Authorization": "Bearer secret"}
            }}})
        );
        assert!(args.ends_with(&["--strict-mcp-config".to_owned()]));

        let inherited = line(&spec, json!({"inherit_user_mcp": true}));
        assert!(!inherited.iter().any(|arg| arg == "--strict-mcp-config"));
        assert!(inherited.iter().any(|arg| arg == "--mcp-config"));
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let error = parse_config(&json!({"typo": true}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("typo"), "{error}");
        assert!(error.contains("invalid adapter config"), "{error}");
        assert!(matches!(
            parse_config(&json!({"args": "not a list"})),
            Err(RunnerError::InvalidConfig(_))
        ));
        let error = parse_config(&json!({"permission_mode": "yolo"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("permission_mode"), "{error}");
        assert!(error.contains("bypassPermissions"), "{error}");
        assert!(parse_config(&Value::Null).unwrap().command.is_none());
        let config = parse_config(&json!({"command": "/bin/fake", "env": {"A": "1"}})).unwrap();
        assert_eq!(config.command.as_deref(), Some("/bin/fake"));
        assert_eq!(config.env["A"], "1");
    }
}
