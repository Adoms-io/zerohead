//! What a run needs to use the zerohead CLI (`zerohead agent …`, `plan/05` §5): two variables.
//!
//! - `ZEROHEAD_AGENT_SESSION`: a file private to the current user holding the run's tool endpoint
//!   and its token (`{"url": …, "token": …}`), made like the MCP config (`mcp_file`) in the
//!   user's temporary folder, never in the agent's working folder, and removed when the run ends.
//! - `ZEROHEAD_BIN`: the zerohead program, so an agent whose `PATH` lacks it can still run it.
//!   The engine may name it in `RunSpec.env` (its tests do); otherwise it is this program.
//!
//! The token is in neither variable. A run with no tool endpoint gets neither, and an inherited
//! value is cleared.

use serde_json::json;
use tokio::process::Command;

use crate::mcp_file::{self, PrivateFile};
use crate::{RunSpec, RunnerError, platform};

pub const SESSION_VAR: &str = "ZEROHEAD_AGENT_SESSION";
pub const BIN_VAR: &str = "ZEROHEAD_BIN";

/// Sets both variables on `command` and returns the file, which the run keeps until it ends.
/// Call it after everything that can refuse the run, just before the process starts.
pub(crate) fn add(
    command: &mut Command,
    spec: &RunSpec,
) -> Result<Option<PrivateFile>, RunnerError> {
    let Some(mcp) = &spec.mcp else {
        command.env_remove(SESSION_VAR).env_remove(BIN_VAR);
        return Ok(None);
    };
    let contents = json!({"url": mcp.url, "token": mcp.token}).to_string();
    let file = mcp_file::write_named("zerohead-session-", None, "session", ".json", &contents)
        .map_err(|error| {
            RunnerError::InvalidConfig(format!(
                "could not create the private session file: {error}"
            ))
        })?;
    command.env(SESSION_VAR, platform::plain_path(file.path().to_path_buf()));
    match spec.env.iter().find(|(name, _)| name == BIN_VAR) {
        Some((_, named)) => command.env(BIN_VAR, named),
        None => match std::env::current_exe() {
            Ok(program) => command.env(BIN_VAR, platform::plain_path(program)),
            Err(_) => command.env_remove(BIN_VAR),
        },
    };
    Ok(Some(file))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::{AdapterKind, McpEndpoint, process};

    fn spec() -> RunSpec {
        RunSpec {
            run_id: "run-1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Process,
            config: serde_json::Value::Null,
            cwd: std::env::temp_dir(),
            prompt: String::new(),
            system_append: None,
            mcp: Some(McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                token: ["made", "up", "token"].join("-"),
            }),
            env: Vec::new(),
            resume_session: None,
            timeout: Duration::from_secs(5),
        }
    }

    /// A program that cannot start still leaves no session file behind.
    #[tokio::test]
    async fn a_run_that_fails_to_start_removes_the_session_file() {
        let folder = tempfile::tempdir().unwrap();
        // A folder is not a program, so the spawn itself fails.
        let mut command = Command::new(folder.path());
        let file = add(&mut command, &spec()).unwrap();
        let path = command
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == SESSION_VAR)
            .and_then(|(_, value)| value)
            .map(PathBuf::from)
            .unwrap();
        assert!(path.exists());
        let started = process::start(
            command,
            String::new(),
            Duration::from_secs(5),
            crate::claude_stream::Parser::default(),
            Vec::new(),
            file.into_iter().collect(),
        );
        assert!(matches!(started, Err(RunnerError::Spawn { .. })));
        assert!(!path.exists(), "the session file remains");
        assert!(
            !path.parent().unwrap().exists(),
            "the session folder remains"
        );
    }
}
