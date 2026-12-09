//! The Claude Code adapter: print mode, streamed JSON on stdout, the prompt on stdin.

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::claude_stream::Parser;
use crate::platform;
use crate::redact::for_run;
use crate::{
    AdapterKind, AgentAdapter, McpEndpoint, RunHandle, RunSpec, RunnerError, agent_session,
    mcp_file, process,
};

const HINT: &str = "Install Claude Code so `claude` is on PATH, or set `command` in the adapter \
config to the full path of the executable";

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str = "command, model, permission_mode, allowed_tools, max_turns, \
inherit_user_mcp, inherit_user_settings, env, secrets";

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
    /// When false (the default), `--setting-sources project,local` is set so the owner's user
    /// settings, plugins and hooks are not loaded.
    inherit_user_settings: bool,
    /// Extra environment variables.
    env: BTreeMap<String, String>,
    /// Redacted from output, in addition to the MCP token.
    secrets: Vec<String>,
}

#[async_trait]
impl AgentAdapter for ClaudeCode {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let config = parse_config(&spec.config)?;
        let program = config.command.as_deref().unwrap_or("claude");
        // Reject the config and resolve the executable before creating the file, so a bad
        // config or a missing command leaves nothing behind.
        let mut command = platform::command(program, HINT)?;
        let mcp_file = match &spec.mcp {
            Some(mcp) => Some(mcp_file::write(&mcp_config(mcp)).map_err(|error| {
                RunnerError::InvalidConfig(format!(
                    "could not create the private MCP config: {error}"
                ))
            })?),
            None => None,
        };
        let mcp_path = mcp_file.as_ref().map(|file| file.path().to_path_buf());
        command
            .args(arguments(&spec, &config, mcp_path.as_deref())?)
            .current_dir(&spec.cwd)
            .envs(&config.env)
            .envs(spec.env.iter().map(|(name, value)| (name, value)));
        let secrets = for_run(&spec, &config.secrets);
        let session = agent_session::add(&mut command, &spec)?;
        // The prompt is not an argument: print mode reads it from stdin when none is given.
        process::start(
            command,
            spec.prompt,
            spec.timeout,
            Parser::default(),
            secrets,
            mcp_file.into_iter().chain(session).collect(),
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

fn arguments(
    spec: &RunSpec,
    config: &Config,
    mcp_path: Option<&Path>,
) -> Result<Vec<String>, RunnerError> {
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
    if let Some(path) = mcp_path {
        args.extend([
            "--mcp-config".to_owned(),
            path.to_string_lossy().into_owned(),
        ]);
    }
    // User settings are where personal plugins and hooks live. Project and local still load.
    if !config.inherit_user_settings {
        args.extend(["--setting-sources".to_owned(), "project,local".to_owned()]);
    }
    if !config.inherit_user_mcp {
        args.push("--strict-mcp-config".to_owned());
    }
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
    use crate::{AdapterKind, McpEndpoint, RunSpec};

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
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
        arguments(spec, &config, None).unwrap()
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
                    "--setting-sources",
                    "project,local",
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
                    "--setting-sources",
                    "project,local",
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
        let args = line(&full, json!({"model": "opus"}));
        assert_eq!(
            &args[6..],
            [
                "--model",
                "opus",
                "--append-system-prompt",
                "Be brief.",
                "--resume",
                "s-1",
                "--setting-sources",
                "project,local",
                "--strict-mcp-config",
            ]
        );
        assert!(args.iter().all(|arg| arg.len() < 1000), "{args:?}");
    }

    #[test]
    fn the_tool_endpoint_is_a_private_file_and_not_an_argument() {
        let mut spec = spec();
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: "secret".into(),
        });
        let file = mcp_file::write(&mcp_config(spec.mcp.as_ref().unwrap())).unwrap();
        let config = parse_config(&json!(null)).unwrap();
        let args = arguments(&spec, &config, Some(file.path())).unwrap();
        assert!(args.iter().all(|arg| !arg.contains("secret")), "{args:?}");
        let config_at = args.iter().position(|arg| arg == "--mcp-config").unwrap();
        assert_eq!(args[config_at + 1], file.path().to_string_lossy());
        assert!(
            args.windows(2).any(|pair| {
                pair == ["--setting-sources".to_owned(), "project,local".to_owned()]
            })
        );
        assert!(args.ends_with(&["--strict-mcp-config".to_owned()]));
        let text = std::fs::read_to_string(file.path()).unwrap();
        assert!(text.contains("Bearer secret"), "{text}");
        assert!(text.contains("http://127.0.0.1:4747/mcp"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(file.dir()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the config file is current-user only");
            assert_eq!(dir_mode, 0o700, "the config directory is current-user only");
        }
        let path = file.path().to_path_buf();
        let dir = file.dir().to_path_buf();
        drop(file);
        assert!(!path.exists());
        assert!(!dir.exists());

        let inherited = parse_config(&json!({
            "inherit_user_mcp": true,
            "inherit_user_settings": true,
        }))
        .unwrap();
        let args = arguments(&spec, &inherited, Some(Path::new("/tmp/mcp.json"))).unwrap();
        assert!(!args.iter().any(|arg| arg == "--strict-mcp-config"));
        assert!(!args.iter().any(|arg| arg == "--setting-sources"));
        assert!(args.iter().any(|arg| arg == "--mcp-config"));
        assert!(args.iter().all(|arg| !arg.contains("secret")));
    }

    #[test]
    fn free_form_args_are_rejected() {
        let spellings = [
            json!(["--mcp-config", "value"]),
            json!(["--dangerously-skip-permissions"]),
            json!(["--permission-mode=bypassPermissions"]),
            json!(["-w"]),
            json!(["-w", "my-wt"]),
            json!(["-pw"]),
            json!(["--allow-dangerously-skip-permissions"]),
            json!(["--permission-prompt-tool", "bash"]),
            json!(["--max-budget-usd", "1"]),
            json!("not a list"),
        ];
        for args in spellings {
            let error = parse_config(&json!({"args": args}))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("free-form arguments are not supported"),
                "{args}: {error}"
            );
            for key in [
                "command",
                "model",
                "permission_mode",
                "allowed_tools",
                "max_turns",
                "inherit_user_mcp",
                "inherit_user_settings",
                "env",
                "secrets",
            ] {
                assert!(error.contains(key), "{key} missing from {error}");
            }
        }
    }

    #[test]
    fn unknown_keys_and_bad_values_are_rejected() {
        let error = parse_config(&json!({"typo": true}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("typo"), "{error}");
        assert!(error.contains("invalid adapter config"), "{error}");
        let error = parse_config(&json!({"args": "not a list"}))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("free-form arguments are not supported"),
            "{error}"
        );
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
