//! The OpenCode adapter: `opencode run --standalone --format json`, with a private per-run
//! configuration directory for the MCP server and the bearer token in an environment variable.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::codex::prompt_text;
use crate::opencode_stream::Parser;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, agent_session,
    mcp_file, platform, process,
};

const HINT: &str = "Install OpenCode so `opencode` is on PATH, or set `command` in the adapter \
config to the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str = "command, model, effort, agent, auto_approve, env, secrets";

/// Environment variable holding this run's MCP bearer token. Referenced by `{env:ZEROHEAD_MCP_TOKEN}`
/// in the one-run `opencode.json` file; the secret is never written into the file or arguments.
const MCP_TOKEN_ENV: &str = "ZEROHEAD_MCP_TOKEN";

pub struct Opencode;

/// What `RunSpec::config` may hold for this adapter. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The program to run instead of `opencode`.
    command: Option<String>,
    /// Passed to `--model`, in `provider/model#variant` form.
    model: Option<String>,
    /// Appended as `#<effort>` when `model` is set without `#`.
    effort: Option<String>,
    /// Passed to `--agent`.
    agent: Option<String>,
    /// Defaults to true: passes `--auto` to auto-approve permissions not explicitly denied.
    auto_approve: Option<bool>,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[async_trait]
impl AgentAdapter for Opencode {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Opencode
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
        check_prompt(&prompt_text(&spec))?;
        let program = config.command.as_deref().unwrap_or("opencode");
        // Reject the config and resolve the executable before creating the private config folder.
        let mut command = platform::command_with_env(program, HINT, env.as_ref())?;
        let mcp_dir = match &spec.mcp {
            Some(mcp) => Some(
                mcp_file::write_named(
                    "zerohead-opencode-",
                    Some("opencode"),
                    "opencode",
                    ".json",
                    &mcp_config(mcp),
                )
                .map_err(|error| {
                    RunnerError::InvalidConfig(format!(
                        "could not create the private OpenCode config: {error}"
                    ))
                })?,
            ),
            None => None,
        };
        command
            .args(arguments(&spec, &config))
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        match (&spec.mcp, &mcp_dir) {
            (Some(mcp), Some(dir)) => {
                command
                    .env("XDG_CONFIG_HOME", dir.dir())
                    .env(MCP_TOKEN_ENV, &mcp.token);
            }
            _ => {
                command.env_remove(MCP_TOKEN_ENV);
            }
        }
        let secrets = for_run(&spec, &config.secrets);
        let session = agent_session::add(&mut command, &spec)?;
        // The prompt is passed as the positional message argument; stdin is closed immediately.
        process::start_with_env(
            &spec,
            env.as_ref(),
            command,
            String::new(),
            Parser::default(),
            secrets,
            mcp_dir.into_iter().chain(session).collect(),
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
    if let Some(effort) = config.effort.as_deref()
        && zerohead_core::EffortLevel::from_name(effort).is_none()
    {
        return Err(RunnerError::InvalidConfig(format!(
            "effort `{effort}` is not a valid effort level"
        )));
    }
    Ok(config)
}

/// The prompt is a bare argument, and `opencode run --help` does not say a `--` before it is
/// accepted. So a prompt that starts with `-` could be read as an option: refuse it rather than
/// guess. The text zerohead builds starts with "You are", so this is not met in normal runs.
fn check_prompt(prompt: &str) -> Result<(), RunnerError> {
    if prompt.starts_with('-') {
        return Err(RunnerError::InvalidPrompt(
            "OpenCode takes the prompt as a bare argument, so a prompt that starts with `-` \
             could be read as an option; start the prompt with other text"
                .to_owned(),
        ));
    }
    Ok(())
}

fn arguments(spec: &RunSpec, config: &Config) -> Vec<String> {
    let mut args = vec![
        "run".to_owned(),
        "--standalone".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];
    if config.auto_approve.unwrap_or(true) {
        args.push("--auto".to_owned());
    }
    if let Some(model) = &config.model {
        let model_arg = match config.effort.as_deref() {
            Some(effort) if !model.contains('#') => {
                let wire = match zerohead_core::EffortLevel::from_name(effort) {
                    Some(zerohead_core::EffortLevel::Off) => "none",
                    _ => effort,
                };
                format!("{model}#{wire}")
            }
            _ => model.clone(),
        };
        args.extend(["--model".to_owned(), model_arg]);
    }
    if let Some(agent) = &config.agent {
        args.extend(["--agent".to_owned(), agent.clone()]);
    }
    if let Some(session) = &spec.resume_session {
        args.extend(["--session".to_owned(), session.clone()]);
    }
    args.push(prompt_text(spec));
    args
}

/// OpenCode v2 `opencode.json` MCP server block. The bearer token is referenced through
/// `{env:ZEROHEAD_MCP_TOKEN}` rather than written into the file.
pub(crate) fn mcp_config(mcp: &McpEndpoint) -> String {
    json!({
        "mcp": {
            "servers": {
                "zerohead": {
                    "type": "remote",
                    "url": mcp.url,
                    "oauth": false,
                    "headers": {
                        "Authorization": format!("Bearer {{env:{MCP_TOKEN_ENV}}}")
                    }
                }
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

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Opencode,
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

    fn line(spec: &RunSpec, config: Value) -> Vec<String> {
        let config = parse_config(&config).unwrap();
        arguments(spec, &config)
    }

    #[test]
    fn command_lines_golden() {
        let plain = spec();
        assert_eq!(
            line(&plain, json!(null)),
            [
                "run",
                "--standalone",
                "--format",
                "json",
                "--auto",
                "Do the thing",
            ]
        );

        let mut full = spec();
        full.system_append = Some("Be brief.".into());
        full.resume_session = Some("ses_4f2a1c".into());
        assert_eq!(
            line(
                &full,
                json!({
                    "model": "anthropic/claude-sonnet-4-5",
                    "agent": "coder",
                    "auto_approve": false,
                })
            ),
            [
                "run",
                "--standalone",
                "--format",
                "json",
                "--model",
                "anthropic/claude-sonnet-4-5",
                "--agent",
                "coder",
                "--session",
                "ses_4f2a1c",
                "# Additional instructions\n\nBe brief.\n\n# Task\n\nDo the thing",
            ]
        );
    }

    #[test]
    fn a_prompt_starting_with_a_dash_is_refused() {
        for bad in ["-x", "--model evil", "-"] {
            let error = check_prompt(bad).unwrap_err().to_string();
            assert!(error.contains("starts with `-`"), "{error}");
        }
        for fine in ["Do the thing", " -x", "# Additional instructions", ""] {
            assert!(check_prompt(fine).is_ok(), "{fine:?}");
        }
    }

    #[test]
    fn mcp_config_golden_uses_env_placeholder_never_the_token() {
        let token = "sekret-token-should-not-leak";
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: token.into(),
        };
        let raw = mcp_config(&mcp);
        assert!(!raw.contains(token), "{raw}");
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed,
            json!({
                "mcp": {
                    "servers": {
                        "zerohead": {
                            "type": "remote",
                            "url": "http://127.0.0.1:4747/mcp",
                            "oauth": false,
                            "headers": {
                                "Authorization": "Bearer {env:ZEROHEAD_MCP_TOKEN}"
                            }
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn free_form_args_and_unknown_keys_are_rejected() {
        let err = parse_config(&json!({"args": ["--server", "http://evil"]}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("free-form arguments are not supported"),
            "{err}"
        );
        for key in [
            "command",
            "model",
            "agent",
            "auto_approve",
            "env",
            "secrets",
        ] {
            assert!(err.contains(key), "{key} missing from {err}");
        }
        let err = parse_config(&json!({"typo": 1})).unwrap_err().to_string();
        assert!(err.contains("typo"), "{err}");
        assert!(parse_config(&Value::Null).unwrap().command.is_none());
    }

    #[test]
    fn effort_appends_variant_when_model_has_no_hash() {
        let run = spec();
        let cfg = parse_config(&json!({
            "model": "anthropic/claude-sonnet-5-5",
            "effort": "high"
        }))
        .unwrap();
        let args = arguments(&run, &cfg);
        let pos = args.iter().position(|a| a == "--model").expect("--model");
        assert_eq!(args[pos + 1], "anthropic/claude-sonnet-5-5#high");

        let with_hash = parse_config(&json!({
            "model": "anthropic/claude-sonnet-5-5#low",
            "effort": "high"
        }))
        .unwrap();
        let args = arguments(&run, &with_hash);
        let pos = args.iter().position(|a| a == "--model").expect("--model");
        assert_eq!(args[pos + 1], "anthropic/claude-sonnet-5-5#low");

        let off = parse_config(&json!({
            "model": "anthropic/claude-sonnet-5-5",
            "effort": "off"
        }))
        .unwrap();
        let args = arguments(&run, &off);
        let pos = args.iter().position(|a| a == "--model").expect("--model");
        assert_eq!(args[pos + 1], "anthropic/claude-sonnet-5-5#none");
    }
}
