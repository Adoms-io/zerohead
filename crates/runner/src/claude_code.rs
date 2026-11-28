//! The Claude Code adapter: runs the `claude` CLI in print mode with streamed JSON output.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use tokio::process::Command;

use crate::claude_stream::Parser;
use crate::{AdapterKind, AgentAdapter, RunHandle, RunSpec, RunnerError, process};

pub struct ClaudeCode;

/// What `RunSpec::config` may hold for this adapter.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Config {
    /// The program to run instead of `claude`.
    command: Option<String>,
    model: Option<String>,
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
        let mut command = Command::new(config.command.as_deref().unwrap_or("claude"));
        command
            .args(arguments(&spec, &config))
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        process::start(command, spec.timeout, Parser::default())
    }
}

fn parse_config(config: &serde_json::Value) -> Result<Config, RunnerError> {
    if config.is_null() {
        return Ok(Config::default());
    }
    Config::deserialize(config).map_err(|error| RunnerError::InvalidConfig(error.to_string()))
}

fn arguments(spec: &RunSpec, config: &Config) -> Vec<String> {
    let mut args = vec![
        "-p".to_owned(),
        spec.prompt.clone(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
    ];
    if let Some(mcp) = &spec.mcp {
        let servers = json!({
            "mcpServers": {
                "zerohead": {
                    "type": "http",
                    "url": mcp.url,
                    "headers": {"Authorization": format!("Bearer {}", mcp.token)},
                }
            }
        });
        args.extend(["--mcp-config".to_owned(), servers.to_string()]);
    }
    if let Some(system_append) = &spec.system_append {
        args.extend(["--append-system-prompt".to_owned(), system_append.clone()]);
    }
    if let Some(session) = &spec.resume_session {
        args.extend(["--resume".to_owned(), session.clone()]);
    }
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    args.extend(config.args.iter().cloned());
    args
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::McpEndpoint;

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            adapter: AdapterKind::ClaudeCode,
            config: json!({}),
            cwd: PathBuf::from("."),
            prompt: "Do the thing".into(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout: Duration::from_secs(60),
        }
    }

    #[test]
    fn the_plain_command_line() {
        let args = arguments(&spec(), &Config::default());
        assert_eq!(
            args,
            [
                "-p",
                "Do the thing",
                "--output-format",
                "stream-json",
                "--verbose"
            ]
        );
    }

    #[test]
    fn the_tool_endpoint_is_passed_as_mcp_config() {
        let mut spec = spec();
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "secret".into(),
        });
        let args = arguments(&spec, &Config::default());
        assert_eq!(args[5], "--mcp-config");
        let config: serde_json::Value = serde_json::from_str(&args[6]).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"zerohead": {
                "type": "http",
                "url": "http://127.0.0.1:4747/mcp",
                "headers": {"Authorization": "Bearer secret"}
            }}})
        );
        assert_eq!(args.len(), 7);
    }

    #[test]
    fn optional_settings_add_their_flags() {
        let mut spec = spec();
        spec.system_append = Some("Be brief.".into());
        spec.resume_session = Some("s-1".into());
        let config = parse_config(&json!({"model": "opus", "args": ["--max-turns", "5"]})).unwrap();
        let args = arguments(&spec, &config);
        assert_eq!(
            args[5..],
            [
                "--append-system-prompt",
                "Be brief.",
                "--resume",
                "s-1",
                "--model",
                "opus",
                "--max-turns",
                "5"
            ]
        );
    }

    #[test]
    fn config_may_be_null_but_not_the_wrong_shape() {
        assert!(
            parse_config(&serde_json::Value::Null)
                .unwrap()
                .command
                .is_none()
        );
        let config = parse_config(&json!({"command": "/bin/fake", "env": {"A": "1"}})).unwrap();
        assert_eq!(config.command.as_deref(), Some("/bin/fake"));
        assert_eq!(config.env["A"], "1");
        assert!(matches!(
            parse_config(&json!({"args": "not a list"})),
            Err(RunnerError::InvalidConfig(_))
        ));
    }
}
