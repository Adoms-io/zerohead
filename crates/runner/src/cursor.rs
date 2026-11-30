//! The Cursor adapter: `cursor-agent -p --output-format stream-json`, the prompt on stdin.
//!
//! zerohead's tools reach the agent through one static entry in the owner's `~/.cursor/mcp.json`
//! that names two environment variables (see [`crate::cursor_config`]); each run sets them. The
//! owner's sign-in is never touched: the run uses the owner's own Cursor folder as it is.

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::codex::prompt_text;
use crate::cursor_config::{self, TOKEN_ENV, URL_ENV};
use crate::cursor_stream::Parser;
use crate::platform;
use crate::redact::for_run;
use crate::{AdapterKind, AgentAdapter, RunHandle, RunSpec, RunnerError, process};

const HINT: &str = "Install Cursor's command-line agent so `cursor-agent` is on PATH (see \
cursor.com/cli), or set `command` in the adapter config to the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str = "command, model, env, secrets";

pub struct Cursor;

/// What `RunSpec::config` may hold for this adapter. Every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The program to run instead of `cursor-agent`.
    command: Option<String>,
    /// Passed to `--model`.
    model: Option<String>,
    /// Extra environment variables. `CURSOR_API_KEY` goes here.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[async_trait]
impl AgentAdapter for Cursor {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Cursor
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let config = parse_config(&spec.config)?;
        resume_id(&spec)?;
        let program = config.command.as_deref().unwrap_or("cursor-agent");
        // Reject the config and resolve the executable before touching the owner's settings, so
        // a bad config or a missing command changes nothing.
        let mut command = platform::command(program, HINT)?;
        command
            .args(arguments(&spec, &config))
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        match &spec.mcp {
            Some(mcp) => {
                // The agent's own copy of the home folder decides which settings file it reads.
                let home = home_of(&config, &spec).ok_or_else(|| {
                    RunnerError::InvalidConfig(
                        "could not find the home folder, so Cursor's settings cannot be found"
                            .to_owned(),
                    )
                })?;
                cursor_config::ensure_entry(&home.join(".cursor"))
                    .map_err(RunnerError::InvalidConfig)?;
                command.env(URL_ENV, &mcp.url).env(TOKEN_ENV, &mcp.token);
            }
            None => {
                command.env_remove(URL_ENV).env_remove(TOKEN_ENV);
            }
        }
        let secrets = for_run(&spec, &config.secrets);
        // The prompt is not an argument: it cannot start a flag, and it is not in the process list.
        process::start(
            command,
            prompt_text(&spec),
            spec.timeout,
            Parser::default(),
            secrets,
            None,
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
    if let Some(model) = &config.model {
        // A value that starts with `-` would be read as another flag.
        if model.trim().is_empty() || model.starts_with('-') || model.chars().any(char::is_control)
        {
            return Err(RunnerError::InvalidConfig(
                "model must be a model name: not empty, not starting with `-`".to_owned(),
            ));
        }
    }
    Ok(config)
}

/// The saved session to resume, when it looks like one the CLI gave out.
fn resume_id(spec: &RunSpec) -> Result<Option<&str>, RunnerError> {
    let Some(id) = spec.resume_session.as_deref() else {
        return Ok(None);
    };
    let fine = !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    if fine {
        Ok(Some(id))
    } else {
        Err(RunnerError::InvalidConfig(
            "the saved Cursor session id is not a valid id, so the run cannot resume it".to_owned(),
        ))
    }
}

fn arguments(spec: &RunSpec, config: &Config) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        // Nobody is there to answer a prompt. `--force` runs every action, MCP tools included.
        "--force",
        // Trusting the workspace is asked in a prompt otherwise.
        "--trust",
    ]
    .map(str::to_owned)
    .to_vec();
    if spec.mcp.is_some() {
        // A server must be approved before it loads, and the CLI can approve all or none. Only a
        // run that has zerohead's tools asks for it.
        args.push("--approve-mcps".to_owned());
    }
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Ok(Some(session)) = resume_id(spec) {
        args.extend(["--resume".to_owned(), session.to_owned()]);
    }
    args
}

/// The home folder this run's agent sees: what the run's own environment says, else the
/// server's.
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

/// Windows ignores the case of a variable's name.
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
    use crate::McpEndpoint;

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Cursor,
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
        arguments(spec, &parse_config(&config).unwrap())
    }

    #[test]
    fn command_lines_golden() {
        assert_eq!(
            line(&spec(), json!(null)),
            ["-p", "--output-format", "stream-json", "--force", "--trust"]
        );

        let mut full = spec();
        full.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "sekret-token-should-not-leak".into(),
        });
        full.resume_session = Some("c6b62c6f-7ead-4fd6-9922-e952131177ff".into());
        full.system_append = Some("Be brief.".into());
        assert_eq!(
            line(
                &full,
                json!({"model": "gpt-5", "env": {"CURSOR_API_KEY": "key"}})
            ),
            [
                "-p",
                "--output-format",
                "stream-json",
                "--force",
                "--trust",
                "--approve-mcps",
                "--model",
                "gpt-5",
                "--resume",
                "c6b62c6f-7ead-4fd6-9922-e952131177ff",
            ]
        );
    }

    #[test]
    fn nothing_secret_or_free_form_is_an_argument() {
        let mut full = spec();
        full.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "sekret-token-should-not-leak".into(),
        });
        full.prompt = "--force secret".into();
        let args = line(&full, json!({"env": {"CURSOR_API_KEY": "sk-owner-key"}}));
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("sekret") || arg.contains("sk-owner"))
        );
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("secret") || arg.contains("4747"))
        );
        assert!(!args.contains(&"--api-key".to_owned()));
    }

    #[test]
    fn free_form_args_unknown_keys_and_bad_values_are_rejected() {
        let error = parse_config(&json!({"args": ["--api-key", "x"]}))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("free-form arguments are not supported"),
            "{error}"
        );
        for key in ["command", "model", "env", "secrets"] {
            assert!(error.contains(key), "{key} missing from {error}");
        }
        for bad in [
            json!({"typo": 1}),
            json!({"sandbox": "enabled"}),
            json!({"force": false}),
            json!({"model": 3}),
            json!({"env": ["A=1"]}),
            json!({"env": {"A": 1}}),
        ] {
            assert!(parse_config(&bad).is_err(), "{bad}");
        }
        for bad in ["", "  ", "--force", "-x", "a\nb"] {
            let error = parse_config(&json!({"model": bad}))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("model must be a model name"),
                "{bad:?}: {error}"
            );
        }
        assert!(parse_config(&Value::Null).unwrap().command.is_none());
        assert!(parse_config(&json!({"model": "sonnet-4-thinking", "command": "agent"})).is_ok());
    }

    #[test]
    fn a_resume_id_that_could_be_a_flag_is_refused() {
        for bad in ["", "-x", "--force", "a b", "a;b", &"x".repeat(129)] {
            let mut run = spec();
            run.resume_session = Some(bad.to_owned());
            assert!(resume_id(&run).is_err(), "{bad:?}");
        }
        let mut run = spec();
        run.resume_session = Some("abc-123_X.y:z".into());
        assert_eq!(resume_id(&run).unwrap(), Some("abc-123_X.y:z"));
        assert_eq!(resume_id(&spec()).unwrap(), None);
    }

    #[test]
    fn the_home_folder_is_the_runs_own_before_the_servers() {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let config = parse_config(&json!({"env": {name: "/from/config"}})).unwrap();
        let mut run = spec();
        assert_eq!(home_of(&config, &run), Some(PathBuf::from("/from/config")));
        run.env.push((name.to_owned(), "/from/spec".to_owned()));
        assert_eq!(home_of(&config, &run), Some(PathBuf::from("/from/spec")));
        let plain = Config::default();
        assert_eq!(
            home_of(&plain, &spec()),
            std::env::home_dir(),
            "falls back to the server's"
        );
    }
}
