//! The Pi coding agent adapter: `pi --mode json`, with a private per-run `--agent-dir` for the
//! MCP server configuration and the bearer token in an environment variable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pi_stream::Parser;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, mcp_file, platform,
    process,
};

const HINT: &str = "Install Pi so `pi` is on PATH, or set `command` in the adapter config to \
the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str =
    "command, provider, model, thinking, tools, exclude_tools, session_dir, env, secrets";

/// `--thinking` levels from the captured Pi 1.7.0 help text.
const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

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
    /// Passed to `--thinking`.
    thinking: Option<String>,
    /// Passed to `--tools` (comma-separated allowlist).
    tools: Option<String>,
    /// Passed to `--exclude-tools` (comma-separated denylist).
    exclude_tools: Option<String>,
    /// Passed to `--session-dir` so sessions persist outside the throwaway `--agent-dir`.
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
        let config = parse_config(&spec.config)?;
        let program = config.command.as_deref().unwrap_or("pi");
        // Reject the config and resolve the executable before creating any private directory.
        let mut command = platform::command(program, HINT)?;
        let agent_dir = match &spec.mcp {
            Some(mcp) => {
                let mut dir =
                    mcp_file::write_named("zerohead-pi-", None, "mcp", ".json", &mcp_config(mcp))
                        .map_err(|error| {
                        RunnerError::InvalidConfig(format!(
                            "could not create the private Pi agent directory: {error}"
                        ))
                    })?;
                copy_existing_auth(&mut dir, &config.env, &spec.env);
                Some(dir)
            }
            None => None,
        };
        let agent_dir_path = agent_dir.as_ref().map(|dir| dir.dir().to_path_buf());
        command
            .args(arguments(&spec, &config, agent_dir_path.as_deref()))
            .current_dir(&spec.cwd)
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
        // Prompt is passed after `--` so a leading dash is never parsed as a flag; stdin is closed.
        process::start(
            command,
            String::new(),
            spec.timeout,
            Parser::default(),
            secrets,
            agent_dir,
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

fn arguments(spec: &RunSpec, config: &Config, agent_dir: Option<&Path>) -> Vec<String> {
    let mut args = vec!["--mode".to_owned(), "json".to_owned()];
    if let Some(provider) = &config.provider {
        args.extend(["--provider".to_owned(), provider.clone()]);
    }
    if let Some(model) = &config.model {
        args.extend(["--model".to_owned(), model.clone()]);
    }
    if let Some(thinking) = &config.thinking {
        args.extend(["--thinking".to_owned(), thinking.clone()]);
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
    if let Some(session) = &spec.resume_session {
        args.extend(["--session".to_owned(), session.clone()]);
    }
    if let Some(session_dir) = &config.session_dir {
        args.extend(["--session-dir".to_owned(), session_dir.clone()]);
    }
    match agent_dir {
        Some(dir) => args.extend(["--agent-dir".to_owned(), dir.to_string_lossy().into_owned()]),
        None => args.push("--no-mcp".to_owned()),
    }
    args.push("--".to_owned());
    args.push(spec.prompt.clone());
    args
}

/// Pi `mcp.json` server block. The bearer token stays in `ZEROHEAD_MCP_TOKEN`, never in the file.
pub(crate) fn mcp_config(mcp: &McpEndpoint) -> String {
    json!({
        "mcpServers": {
            "zerohead": {
                "type": "http",
                "url": mcp.url,
                "headers": {
                    "Authorization": format!("Bearer ${{{MCP_TOKEN_ENV}}}")
                }
            }
        }
    })
    .to_string()
}

/// Copies the owner's existing `auth.json` (if present as a regular file) into the per-run
/// `--agent-dir` so a user signed in with `pi auth login` stays signed in without zerohead
/// modifying `~/.pi/agent/mcp.json` or writing `.pi/mcp.json` into the project tree.
fn copy_existing_auth(
    private_dir: &mut mcp_file::PrivateFile,
    config_env: &BTreeMap<String, String>,
    spec_env: &[(String, String)],
) {
    let Some(source_dir) = existing_agent_dir(config_env, spec_env) else {
        return;
    };
    let auth_path = source_dir.join("auth.json");
    let Ok(meta) = std::fs::symlink_metadata(&auth_path) else {
        return;
    };
    if !meta.file_type().is_file() {
        return;
    }
    if let Ok(bytes) = std::fs::read(&auth_path) {
        let _ = private_dir.add_file("auth", ".json", &bytes);
    }
}

fn existing_agent_dir(
    config_env: &BTreeMap<String, String>,
    spec_env: &[(String, String)],
) -> Option<PathBuf> {
    if let Some((_, dir)) = spec_env
        .iter()
        .rev()
        .find(|(k, _)| k == "PI_CODING_AGENT_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = config_env.get("PI_CODING_AGENT_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var_os("PI_CODING_AGENT_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".pi").join("agent"))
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

    fn line(spec: &RunSpec, config: Value, agent_dir: Option<&Path>) -> Vec<String> {
        let config = parse_config(&config).unwrap();
        arguments(spec, &config, agent_dir)
    }

    #[test]
    fn command_lines_golden() {
        let plain = spec();
        assert_eq!(
            line(&plain, json!(null), None),
            ["--mode", "json", "--no-mcp", "--", "Do the thing"]
        );

        let mut full = spec();
        full.system_append = Some("Be brief.".into());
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
                Some(Path::new("/tmp/zerohead-pi-123"))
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
                "--session",
                "sess-1",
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
        let raw = mcp_config(&mcp);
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
    fn copies_existing_auth_json_into_private_dir_and_removes_it_on_drop() {
        let fake_home = tempfile::tempdir().unwrap();
        std::fs::write(fake_home.path().join("auth.json"), r#"{"provider":"ok"}"#).unwrap();
        let mut private =
            mcp_file::write_named("zerohead-pi-", None, "mcp", ".json", "{}").unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "PI_CODING_AGENT_DIR".into(),
            fake_home.path().to_string_lossy().into_owned(),
        );
        copy_existing_auth(&mut private, &env, &[]);
        let copied = private.dir().join("auth.json");
        assert_eq!(
            std::fs::read_to_string(&copied).unwrap(),
            r#"{"provider":"ok"}"#
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&copied).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let dir = private.dir().to_path_buf();
        drop(private);
        assert!(!copied.exists());
        assert!(!dir.exists());
        // Original auth.json is untouched.
        assert!(fake_home.path().join("auth.json").exists());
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
}
