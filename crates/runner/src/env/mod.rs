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
    pub run_id: String,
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

/// Active sandbox driver and prepared workspace passed to [`crate::AgentAdapter::start_in_environment`].
#[derive(Clone)]
pub struct RunEnvironment {
    pub driver: Arc<dyn EnvironmentDriver>,
    pub workspace: PreparedWorkspace,
    pub company_id: Option<String>,
}

impl std::fmt::Debug for RunEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunEnvironment")
            .field("kind", &self.driver.kind())
            .field("workspace", &self.workspace)
            .field("company_id", &self.company_id)
            .finish()
    }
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

/// Converts a built adapter [`Command`] into an [`ExecPlan`] and executes it through the
/// provided [`RunEnvironment`]. Rewrites mounted [`PrivateFile`] paths for Docker containers.
pub(crate) fn start_command_in_environment<P: StreamParser + Default>(
    env: &RunEnvironment,
    spec: &crate::RunSpec,
    command: Command,
    prompt: String,
    parser: P,
    secrets: Vec<String>,
    cleanup: Vec<PrivateFile>,
) -> Result<RunHandle, RunnerError> {
    let std_cmd = command.as_std();
    let program = std_cmd.get_program().to_string_lossy().into_owned();
    let mut args: Vec<String> = std_cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut env_vars: Vec<(String, String)> = std_cmd
        .get_envs()
        .filter_map(|(k, v)| {
            v.map(|val| {
                (
                    k.to_string_lossy().into_owned(),
                    val.to_string_lossy().into_owned(),
                )
            })
        })
        .collect();

    if env.driver.kind() == SandboxMode::Docker {
        // Rewrite host PrivateFile paths to their container read-only mount target `/run/zerohead/<name>`.
        for file in &cleanup {
            let host_plain = crate::platform::plain_path(file.path().to_path_buf());
            let host_str = file.path().to_string_lossy().into_owned();
            let host_plain_str = host_plain.to_string_lossy().into_owned();
            if let Some(name) = file.path().file_name().and_then(|n| n.to_str()) {
                let container_path = format!("/run/zerohead/{name}");
                for arg in &mut args {
                    if *arg == host_str || *arg == host_plain_str {
                        *arg = container_path.clone();
                    }
                }
                for (_, val) in &mut env_vars {
                    if *val == host_str || *val == host_plain_str {
                        *val = container_path.clone();
                    }
                }
            }
        }
    }

    let plan = ExecPlan {
        run_id: spec.run_id.clone(),
        company_id: env.company_id.clone(),
        program,
        args,
        env: env_vars,
        stdin_prompt: prompt,
        cwd: spec.cwd.clone(),
        private_files: cleanup,
        timeout: spec.timeout,
        secrets,
    };
    start_in_environment(env.driver.as_ref(), plan, &env.workspace, parser)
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
            let driver = DockerDriver::new(cfg);
            driver.validate()?;
            Ok(Arc::new(driver))
        }
        SandboxMode::Ssh => {
            let value = config.cloned().unwrap_or_else(|| serde_json::json!({}));
            let cfg: SshSandboxConfig = serde_json::from_value(value).map_err(|e| {
                RunnerError::InvalidConfig(format!("invalid ssh sandbox config: {e}"))
            })?;
            let driver = SshDriver::new(cfg);
            driver.validate()?;
            Ok(Arc::new(driver))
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
