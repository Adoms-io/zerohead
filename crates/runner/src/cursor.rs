//! The Cursor adapter: `cursor-agent -p --output-format stream-json`, the prompt on stdin.
//!
//! zerohead's tools reach the agent through one static entry in the owner's `~/.cursor/mcp.json`
//! that names two environment variables (see [`crate::cursor_config`]); each run sets them. Before
//! each run only that server is approved, with the CLI's own `mcp enable zerohead`, and a project
//! file that would take its place or read its token stops the run. The owner's sign-in is never
//! touched: the run uses the owner's own Cursor folder as it is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::codex::prompt_text;
use crate::cursor_config::{self, SERVER, TOKEN_ENV, URL_ENV};
use crate::cursor_stream::Parser;
use crate::platform;
use crate::redact::{for_run, redact};
use crate::summary::shorten;
use crate::{AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, process};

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
        // Reject the config and resolve the executable before touching anything, so a bad
        // config or a missing command changes nothing.
        let mut command = platform::command(program, HINT)?;
        command
            .args(arguments(&spec, &config))
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        let secrets = for_run(&spec, &config.secrets);
        match &spec.mcp {
            Some(mcp) => {
                // The agent's own copy of the home folder decides which settings file it reads.
                let home = home_of(&config, &spec).ok_or_else(|| {
                    RunnerError::Refused(
                        "could not find the home folder, so Cursor's settings cannot be found. \
                         The run was not started"
                            .to_owned(),
                    )
                })?;
                let cwd = spec.cwd.clone();
                // File reads, an fsync and a lock: not on an executor thread.
                tokio::task::spawn_blocking(move || prepare_settings(&home, &cwd))
                    .await
                    .map_err(|error| {
                        RunnerError::Refused(format!("settings check failed: {error}"))
                    })?
                    .map_err(RunnerError::Refused)?;
                command.env(URL_ENV, &mcp.url).env(TOKEN_ENV, &mcp.token);
                approve(program, &config, &spec, mcp, &secrets).await?;
            }
            None => {
                command.env_remove(URL_ENV).env_remove(TOKEN_ENV);
            }
        }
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

/// How long `mcp enable` may take. It only records an approval.
const APPROVAL_TIME: Duration = Duration::from_secs(60);

/// Everything that is read or written under the owner's home folder and the project, before the
/// approval and the run. Runs on a blocking thread.
fn prepare_settings(home: &Path, cwd: &Path) -> Result<(), String> {
    let cursor_dir = home.join(".cursor");
    cursor_config::guard(&cursor_dir)?;
    // First what could take the place of zerohead's server: nothing is written if it is there.
    cursor_config::check_project_files(cwd, &cursor_config::file_in(&cursor_dir))?;
    cursor_config::ensure_entry(&cursor_dir).map(drop)
}

/// Approves zerohead's server, and only that one, with Cursor's own command, in the run's folder
/// and with the run's environment. The run does not start if it fails.
async fn approve(
    program: &str,
    config: &Config,
    spec: &RunSpec,
    mcp: &McpEndpoint,
    secrets: &[String],
) -> Result<(), RunnerError> {
    let mut enable = platform::command(program, HINT)?;
    enable
        .args(["mcp", "enable", SERVER])
        .current_dir(&spec.cwd)
        .envs(&config.env)
        .envs(spec.env.iter().map(|(name, value)| (name, value)))
        .env(URL_ENV, &mcp.url)
        .env(TOKEN_ENV, &mcp.token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let refused = |why: String| {
        RunnerError::Refused(format!(
            "zerohead could not approve its MCP server in Cursor (`cursor-agent mcp enable \
             {SERVER}`): {why}. The run was not started."
        ))
    };
    let output = match tokio::time::timeout(APPROVAL_TIME, enable.output()).await {
        Err(_) => {
            return Err(refused(format!(
                "it took longer than {} s",
                APPROVAL_TIME.as_secs()
            )));
        }
        Ok(Err(error)) => return Err(refused(error.to_string())),
        Ok(Ok(output)) => output,
    };
    if output.status.success() {
        return Ok(());
    }
    let said = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let said = shorten(&redact(
        &said.split_whitespace().collect::<Vec<_>>().join(" "),
        secrets,
    ));
    let exit = match output.status.code() {
        Some(code) => format!("exited with code {code}"),
        None => "was stopped by a signal".to_owned(),
    };
    Err(refused(if said.is_empty() {
        exit
    } else {
        format!("{exit}: {said}")
    }))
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
    if let Some(model) = &config.model
        && let Some(problem) = model_problem(model)
    {
        return Err(RunnerError::InvalidConfig(problem.to_owned()));
    }
    Ok(config)
}

/// Why `model` cannot be passed to `--model`, or `None`. The engine checks a saved setting with
/// this too, so a name the runner would refuse cannot be saved.
pub fn model_problem(model: &str) -> Option<&'static str> {
    // A value that starts with `-` would be read as another flag.
    if model.trim().is_empty() || model.starts_with('-') || model.chars().any(char::is_control) {
        Some("model must be a model name: not empty, not starting with `-`, on one line")
    } else {
        None
    }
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
        // Nobody is there to answer a prompt. `--force` runs every action, MCP tools included,
        // without asking and with Cursor's sandbox off.
        "--force",
        // Trusting the workspace is asked in a prompt otherwise.
        "--trust",
    ]
    .map(str::to_owned)
    .to_vec();
    // No `--approve-mcps`: that would start every MCP server there is, the project's included.
    // zerohead's own server is approved before the run with `mcp enable` (see `approve`).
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
