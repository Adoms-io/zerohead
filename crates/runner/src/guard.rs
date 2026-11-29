//! Rejects free-form `args` that would override a setting the adapter owns.
//!
//! Permission, sandbox, MCP, output format, settings sources and the working directory have
//! their own config keys. An `args` entry cannot set them again.

use crate::RunnerError;

const CLAUDE: &[&str] = &[
    "--mcp-config",
    "--strict-mcp-config",
    "--permission-mode",
    "--dangerously-skip-permissions",
    "--output-format",
    "--setting-sources",
    "--settings",
    "--permission-prompts",
    "--add-dir",
    "--worktree",
];

const CODEX: &[&str] = &[
    "--dangerously-bypass-approvals-and-sandbox",
    "--sandbox",
    "-s",
    "--approve-for-me",
    "--ask-for-approval",
    "-a",
    "--json",
    "--cd",
    "-C",
    "--add-dir",
    "--worktree",
    "--ignore-user-config",
    "--profile",
    "-p",
];

pub(crate) fn reject_claude(args: &[String]) -> Result<(), RunnerError> {
    for arg in args {
        if let Some(flag) = named(arg, CLAUDE) {
            return Err(cannot(flag));
        }
    }
    Ok(())
}

pub(crate) fn reject_codex(args: &[String]) -> Result<(), RunnerError> {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some(config) = as_config(arg) {
            let (flag, key) = match config {
                Config::Inline { flag, key } => (flag, key.to_owned()),
                Config::Next { flag } => {
                    let Some(next) = args.get(index + 1).filter(|value| !value.is_empty()) else {
                        return Err(RunnerError::InvalidConfig(format!(
                            "args cannot set `{flag}` without a value"
                        )));
                    };
                    index += 1;
                    (flag, key_of(next).to_owned())
                }
            };
            if key.is_empty() {
                return Err(RunnerError::InvalidConfig(format!(
                    "args cannot set `{flag}` without a value"
                )));
            }
            if blocked_key(&key) {
                return Err(cannot(&format!("{flag} {key}")));
            }
            index += 1;
            continue;
        }
        if let Some(flag) = named(arg, CODEX) {
            return Err(cannot(flag));
        }
        index += 1;
    }
    Ok(())
}

enum Config<'a> {
    Inline { flag: &'a str, key: &'a str },
    Next { flag: &'a str },
}

fn as_config(arg: &str) -> Option<Config<'_>> {
    for flag in ["--config", "-c"] {
        if arg == flag {
            return Some(Config::Next { flag });
        }
        let prefix = format!("{flag}=");
        if let Some(rest) = arg.strip_prefix(&prefix) {
            return Some(Config::Inline {
                flag,
                key: key_of(rest),
            });
        }
    }
    None
}

fn key_of(assignment: &str) -> &str {
    assignment.split('=').next().unwrap_or(assignment)
}

/// Per-server MCP config, the sandbox, and the approval policy are owned by the adapter.
/// `default_tools_approval_mode` lives under `mcp_servers`, so it is covered here too.
fn blocked_key(key: &str) -> bool {
    key.starts_with("mcp_servers")
        || key.starts_with("sandbox")
        || key.starts_with("approval_policy")
}

fn named<'a>(arg: &str, flags: &'a [&'a str]) -> Option<&'a str> {
    flags.iter().copied().find(|&flag| {
        arg == flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
    })
}

fn cannot(arg: &str) -> RunnerError {
    RunnerError::InvalidConfig(format!("args cannot set `{arg}`; the adapter sets it"))
}
