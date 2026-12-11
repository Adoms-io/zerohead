//! The `process` adapter: runs any script or executable with the prompt on stdin and plain lines
//! on stdout.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::codex::prompt_text;
use crate::process::StreamParser;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, RunEvent, RunHandle, RunSpec, RunnerError, agent_session, mcp_file,
    platform, process,
};

const HINT: &str = "Set `command` in the adapter config to an executable on PATH or its full path";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str = "command, env, secrets";

pub const RUN_ID_ENV: &str = "ZEROHEAD_RUN_ID";
pub const AGENT_ID_ENV: &str = "ZEROHEAD_AGENT_ID";
pub const TASK_ID_ENV: &str = "ZEROHEAD_TASK_ID";
pub const MCP_URL_ENV: &str = "ZEROHEAD_MCP_URL";
pub const MCP_TOKEN_FILE_ENV: &str = "ZEROHEAD_MCP_TOKEN_FILE";

pub struct Process;

/// What `RunSpec::config` may hold for this adapter.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Required program or script to run. No free-form arguments; wrap in a script if needed.
    command: Option<String>,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[derive(Debug, Default)]
struct PlainParser {
    last_text: Option<String>,
}

impl StreamParser for PlainParser {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent> {
        if !line.trim().is_empty() || self.last_text.is_none() {
            self.last_text = Some(line.to_owned());
        }
        vec![RunEvent::Text {
            text: line.to_owned(),
        }]
    }

    fn result_text(&self) -> Option<String> {
        self.last_text.clone()
    }

    fn failure_message(&self) -> Option<String> {
        None
    }

    fn zero_exit_succeeds(&self) -> bool {
        true
    }
}

#[async_trait]
impl AgentAdapter for Process {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Process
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
        let program = config
            .command
            .as_deref()
            .expect("validated by parse_config");
        // Reject the config and resolve the executable before creating the private token file,
        // so a bad config or missing command leaves nothing behind.
        let mut command = platform::command_with_env(program, HINT, env.as_ref())?;
        let token_file = match &spec.mcp {
            Some(mcp) => Some(
                mcp_file::write_named("zerohead-token-", None, "token", "", &mcp.token).map_err(
                    |error| {
                        RunnerError::InvalidConfig(format!(
                            "could not create the private token file: {error}"
                        ))
                    },
                )?,
            ),
            None => None,
        };
        command
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .env(RUN_ID_ENV, &spec.run_id)
            .env(AGENT_ID_ENV, &spec.agent_id);
        // Absent, not empty, when the run has no task. Also clears a value the server inherited.
        match &spec.task_id {
            Some(task_id) => command.env(TASK_ID_ENV, task_id),
            None => command.env_remove(TASK_ID_ENV),
        };
        match (&spec.mcp, &token_file) {
            (Some(mcp), Some(file)) => {
                command
                    .env(MCP_URL_ENV, &mcp.url)
                    .env(MCP_TOKEN_FILE_ENV, file.path());
            }
            _ => {
                command
                    .env_remove(MCP_URL_ENV)
                    .env_remove(MCP_TOKEN_FILE_ENV);
            }
        }
        let prompt = prompt_text(&spec);
        let secrets = for_run(&spec, &config.secrets);
        let session = agent_session::add(&mut command, &spec)?;
        process::start_with_env(
            &spec,
            env.as_ref(),
            command,
            prompt,
            PlainParser::default(),
            secrets,
            token_file.into_iter().chain(session).collect(),
        )
    }
}

fn parse_config(config: &Value) -> Result<Config, RunnerError> {
    if config.get("args").is_some() {
        return Err(RunnerError::InvalidConfig(format!(
            "free-form arguments are not supported; the config keys are {CONFIG_KEYS}"
        )));
    }
    if config.is_null() {
        return Err(RunnerError::InvalidConfig(
            "`command` is required for the process adapter".to_owned(),
        ));
    }
    let config = Config::deserialize(config)
        .map_err(|error| RunnerError::InvalidConfig(error.to_string()))?;
    let Some(command) = config.command.as_deref() else {
        return Err(RunnerError::InvalidConfig(
            "`command` is required for the process adapter".to_owned(),
        ));
    };
    if command.trim().is_empty() {
        return Err(RunnerError::InvalidConfig(
            "`command` must not be empty".to_owned(),
        ));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn command_is_required_and_free_form_args_are_rejected() {
        for bad in [json!(null), json!({}), json!({"command": "   "})] {
            let error = parse_config(&bad).unwrap_err().to_string();
            assert!(error.contains("command"), "{bad}: {error}");
            assert!(error.contains("invalid adapter config"), "{bad}: {error}");
        }
        let error = parse_config(&json!({"command": "/bin/true", "args": ["--flag"]}))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("free-form arguments are not supported"),
            "{error}"
        );
        for key in ["command", "env", "secrets"] {
            assert!(error.contains(key), "{key} missing from {error}");
        }
        let error = parse_config(&json!({"command": "/bin/true", "typo": 1}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("typo"), "{error}");

        let ok = parse_config(&json!({"command": "/bin/script", "env": {"K": "V"}})).unwrap();
        assert_eq!(ok.command.as_deref(), Some("/bin/script"));
        assert_eq!(ok.env["K"], "V");
        assert!(parse_config(&Value::Null).is_err());
    }

    #[test]
    fn plain_parser_turns_every_line_into_text_and_keeps_the_last_result() {
        let mut parser = PlainParser::default();
        assert_eq!(
            parser.on_line("first"),
            vec![RunEvent::Text {
                text: "first".into()
            }]
        );
        assert_eq!(
            parser.on_line("second"),
            vec![RunEvent::Text {
                text: "second".into()
            }]
        );
        assert_eq!(
            parser.on_line(""),
            vec![RunEvent::Text {
                text: String::new()
            }]
        );
        assert_eq!(parser.result_text().as_deref(), Some("second"));
        assert!(parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());
    }
}
