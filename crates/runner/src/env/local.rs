//! Default local execution driver (`SandboxMode::Local`).

use async_trait::async_trait;
use tokio::process::Command;
use zerohead_core::SandboxMode;

use super::{EnvironmentDriver, ExecPlan, PreparedWorkspace, WorkspaceCtx};
use crate::RunnerError;
use crate::mcp_file::PrivateFile;
use crate::platform;

/// Runs agent commands directly on this computer via `platform::command`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalDriver;

#[async_trait]
impl EnvironmentDriver for LocalDriver {
    fn kind(&self) -> SandboxMode {
        SandboxMode::Local
    }

    async fn check(&self) -> Result<String, RunnerError> {
        Ok("Local environment ready.".to_owned())
    }

    async fn prepare_workspace(
        &self,
        ctx: &WorkspaceCtx,
    ) -> Result<PreparedWorkspace, RunnerError> {
        let plain = platform::plain_path(ctx.host_workspace.clone());
        Ok(PreparedWorkspace {
            run_id: ctx.run_id.clone(),
            host_path: plain.clone(),
            exec_cwd: plain,
            isolated_clone_path: None,
            branch: ctx.worktree_branch.clone(),
            runtime_handle: None,
            mcp_local_port: ctx.mcp_local_port,
        })
    }

    fn build_command(
        &self,
        plan: &ExecPlan,
        workspace: &PreparedWorkspace,
    ) -> Result<(Command, Vec<PrivateFile>), RunnerError> {
        let mut command =
            platform::command(&plan.program, "Check that the agent CLI is installed.")?;
        command.args(&plan.args);
        command.current_dir(platform::plain_path(workspace.exec_cwd.clone()));
        for (key, value) in &plan.env {
            command.env(key, value);
        }
        Ok((command, Vec::new()))
    }

    async fn sync_back(&self, _workspace: &PreparedWorkspace) -> Result<(), RunnerError> {
        Ok(())
    }

    async fn kill_orphaned(&self, _handle: &str) -> Result<bool, RunnerError> {
        Ok(false)
    }
}
