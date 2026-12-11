//! Execution environment drivers (`plan/34` Phase 2): decouples *which agent CLI runs*
//! (`AgentAdapter` / `ExecPlan`) from *where it runs* (`LocalDriver`, `DockerDriver`, `SshDriver`).

mod docker;
mod local;
mod ssh;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::Command;
use zerohead_core::{DockerSandboxConfig, SandboxMode, SshSandboxConfig};

use crate::mcp_file::PrivateFile;
use crate::process::{self, StreamParser};
use crate::{RunHandle, RunnerError};

pub use docker::{DockerDriver, inspect_docker_bridge_gateway};
pub use local::LocalDriver;
pub use ssh::SshDriver;

/// Platform-neutral command execution plan produced by an adapter.
#[derive(Debug)]
pub struct ExecPlan {
    pub run_id: String,
    pub company_id: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdin_prompt: String,
    pub cwd: PathBuf,
    pub private_files: Vec<PrivateFile>,
    pub timeout: Duration,
    pub secrets: Vec<String>,
}

/// Input to [`EnvironmentDriver::prepare_workspace`].
#[derive(Debug, Clone)]
pub struct WorkspaceCtx {
    pub run_id: String,
    pub company_id: String,
    pub host_workspace: PathBuf,
    pub worktree_branch: Option<String>,
    pub staging_root: PathBuf,
    pub mcp_local_port: Option<u16>,
}

/// Prepared execution workspace returned by [`EnvironmentDriver::prepare_workspace`].
#[derive(Debug, Clone)]
pub struct PreparedWorkspace {
    pub host_path: PathBuf,
    pub exec_cwd: PathBuf,
    /// When running inside Docker on a git worktree, an isolated clone mounted into the
    /// container so host `.git/hooks` and `.git/config` are never exposed.
    pub isolated_clone_path: Option<PathBuf>,
    pub branch: Option<String>,
    /// Container name or remote handle recorded for crash recovery (`Engine::recover`).
    pub runtime_handle: Option<String>,
    /// Local MCP port to reverse-forward (SSH) or bridge (Docker).
    pub mcp_local_port: Option<u16>,
}

/// Abstraction over where an agent process executes.
#[async_trait]
pub trait EnvironmentDriver: Send + Sync {
    fn kind(&self) -> SandboxMode;
    async fn check(&self) -> Result<String, RunnerError>;
    async fn prepare_workspace(&self, ctx: &WorkspaceCtx)
    -> Result<PreparedWorkspace, RunnerError>;
    fn build_command(
        &self,
        plan: &ExecPlan,
        workspace: &PreparedWorkspace,
    ) -> Result<(Command, Vec<PrivateFile>), RunnerError>;
    async fn sync_back(&self, workspace: &PreparedWorkspace) -> Result<(), RunnerError>;
    async fn kill_orphaned(&self, handle: &str) -> Result<bool, RunnerError>;
}

/// Starts an [`ExecPlan`] through an [`EnvironmentDriver`] using the given stream parser.
#[allow(dead_code)]
pub(crate) fn start_in_environment<P: StreamParser + Default>(
    driver: &dyn EnvironmentDriver,
    mut plan: ExecPlan,
    workspace: &PreparedWorkspace,
    parser: P,
) -> Result<RunHandle, RunnerError> {
    let (command, mut extra_cleanup) = driver.build_command(&plan, workspace)?;
    let mut cleanup = std::mem::take(&mut plan.private_files);
    cleanup.append(&mut extra_cleanup);
    process::start(
        command,
        plan.stdin_prompt,
        plan.timeout,
        parser,
        plan.secrets,
        cleanup,
    )
}

/// Builds the appropriate [`EnvironmentDriver`] from a project's sandbox mode and JSON config.
pub fn driver_for(
    kind: SandboxMode,
    config: Option<&serde_json::Value>,
) -> Result<Arc<dyn EnvironmentDriver>, RunnerError> {
    match kind {
        SandboxMode::Local => Ok(Arc::new(LocalDriver)),
        SandboxMode::Docker => {
            let value = config.cloned().unwrap_or_else(|| serde_json::json!({}));
            let cfg: DockerSandboxConfig = serde_json::from_value(value).map_err(|e| {
                RunnerError::InvalidConfig(format!("invalid docker sandbox config: {e}"))
            })?;
            if cfg.image.trim().is_empty() {
                return Err(RunnerError::InvalidConfig(
                    "docker sandbox requires a non-empty image".into(),
                ));
            }
            Ok(Arc::new(DockerDriver::new(cfg)))
        }
        SandboxMode::Ssh => {
            let value = config.cloned().unwrap_or_else(|| serde_json::json!({}));
            let cfg: SshSandboxConfig = serde_json::from_value(value).map_err(|e| {
                RunnerError::InvalidConfig(format!("invalid ssh sandbox config: {e}"))
            })?;
            if cfg.host.trim().is_empty() || cfg.remote_path.trim().is_empty() {
                return Err(RunnerError::InvalidConfig(
                    "ssh sandbox requires both host and remote_path".into(),
                ));
            }
            Ok(Arc::new(SshDriver::new(cfg)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_driver_checks_and_builds_plain_command() {
        let driver = LocalDriver;
        assert_eq!(driver.kind(), SandboxMode::Local);
        assert!(driver.check().await.is_ok());

        let tmp = tempfile::tempdir().unwrap();
        let ctx = WorkspaceCtx {
            run_id: "r1".into(),
            company_id: "c1".into(),
            host_workspace: tmp.path().to_path_buf(),
            worktree_branch: None,
            staging_root: tmp.path().join("staging"),
            mcp_local_port: None,
        };
        let ws = driver.prepare_workspace(&ctx).await.unwrap();
        assert_eq!(ws.exec_cwd, tmp.path());
        assert!(ws.isolated_clone_path.is_none());

        let plan = ExecPlan {
            run_id: "r1".into(),
            company_id: Some("c1".into()),
            program: "echo".into(),
            args: vec!["hello".into()],
            env: vec![("FOO".into(), "bar".into())],
            stdin_prompt: String::new(),
            cwd: tmp.path().to_path_buf(),
            private_files: Vec::new(),
            timeout: Duration::from_secs(5),
            secrets: Vec::new(),
        };
        let (cmd, extra) = driver.build_command(&plan, &ws).unwrap();
        assert!(extra.is_empty());
        assert!(
            cmd.as_std()
                .get_program()
                .to_string_lossy()
                .ends_with("echo")
        );
        assert!(!driver.kill_orphaned("ignored").await.unwrap());
    }

    #[test]
    fn driver_for_validates_docker_and_ssh_configs() {
        assert!(driver_for(SandboxMode::Local, None).is_ok());
        assert!(driver_for(SandboxMode::Docker, None).is_err());
        assert!(
            driver_for(
                SandboxMode::Docker,
                Some(&serde_json::json!({"image": "zerohead-agent:latest"}))
            )
            .is_ok()
        );
        assert!(driver_for(SandboxMode::Ssh, None).is_err());
        assert!(
            driver_for(
                SandboxMode::Ssh,
                Some(&serde_json::json!({"host": "dev.example", "remote_path": "/srv/repo"}))
            )
            .is_ok()
        );
    }
}
