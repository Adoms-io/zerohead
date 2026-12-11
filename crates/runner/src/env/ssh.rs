//! Optional remote SSH execution driver (`SandboxMode::Ssh`, `plan/34` §4.3).
//!
//! Uses the system `ssh` client with `BatchMode=yes`, `ServerAliveInterval=30`,
//! `ExitOnForwardFailure=yes`, and reverse loopback forwarding (`-R 127.0.0.1:0:127.0.0.1:<port>`)
//! so the remote agent reaches zerohead's MCP endpoint without binding anything publicly.

use std::path::PathBuf;
use std::process::Command as StdCommand;

use async_trait::async_trait;
use tokio::process::Command;
use zerohead_core::{SandboxMode, SshSandboxConfig};

use super::{EnvironmentDriver, ExecPlan, PreparedWorkspace, WorkspaceCtx};
use crate::RunnerError;
use crate::mcp_file::PrivateFile;
use crate::platform;

/// Runs agent commands on a remote host over SSH.
#[derive(Debug, Clone)]
pub struct SshDriver {
    pub config: SshSandboxConfig,
    pub ssh_bin: String,
}

impl SshDriver {
    pub fn new(config: SshSandboxConfig) -> Self {
        Self {
            config,
            ssh_bin: "ssh".to_owned(),
        }
    }

    pub fn with_binary(mut self, bin: impl Into<String>) -> Self {
        self.ssh_bin = bin.into();
        self
    }

    fn destination(&self) -> String {
        match &self.config.user {
            Some(user) if !user.trim().is_empty() => format!("{user}@{}", self.config.host),
            _ => self.config.host.clone(),
        }
    }

    /// Builds the `ssh` argument list (pure helper, directly unit-tested).
    pub fn build_ssh_args(&self, plan: &ExecPlan, workspace: &PreparedWorkspace) -> Vec<String> {
        let mut args = vec![
            "-o".to_owned(),
            "BatchMode=yes".to_owned(),
            "-o".to_owned(),
            "ServerAliveInterval=30".to_owned(),
            "-o".to_owned(),
            "ExitOnForwardFailure=yes".to_owned(),
        ];
        if let Some(port) = self.config.port {
            args.push("-p".to_owned());
            args.push(port.to_string());
        }
        if let Some(identity) = &self.config.identity_file
            && !identity.trim().is_empty()
        {
            args.push("-i".to_owned());
            args.push(identity.clone());
        }
        if let Some(mcp_port) = workspace.mcp_local_port {
            args.push("-R".to_owned());
            args.push(format!("127.0.0.1:0:127.0.0.1:{mcp_port}"));
        }
        args.push(self.destination());

        let mut remote_cmd = format!("cd {} && ", shell_quote(&self.config.remote_path));
        remote_cmd.push_str(&shell_quote(&plan.program));
        for arg in &plan.args {
            remote_cmd.push(' ');
            remote_cmd.push_str(&shell_quote(arg));
        }
        args.push(remote_cmd);
        args
    }
}

fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_owned();
    }
    let escaped = s.replace('\'', "'\"'\"'");
    format!("'{escaped}'")
}

#[async_trait]
impl EnvironmentDriver for SshDriver {
    fn kind(&self) -> SandboxMode {
        SandboxMode::Ssh
    }

    async fn check(&self) -> Result<String, RunnerError> {
        let bin = self.ssh_bin.clone();
        let dest = self.destination();
        let port = self.config.port;
        let identity = self.config.identity_file.clone();
        let remote_path = self.config.remote_path.clone();

        let output = tokio::task::spawn_blocking(move || {
            let mut cmd = StdCommand::new(&bin);
            cmd.args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=30",
            ]);
            if let Some(p) = port {
                cmd.args(["-p", &p.to_string()]);
            }
            if let Some(id) = identity
                && !id.trim().is_empty()
            {
                cmd.args(["-i", &id]);
            }
            cmd.arg(&dest);
            cmd.arg(format!("test -d {}", shell_quote(&remote_path)));
            cmd.output()
        })
        .await
        .map_err(|e| RunnerError::Refused(format!("ssh check join error: {e}")))?
        .map_err(|source| RunnerError::Spawn {
            command: self.ssh_bin.clone(),
            source,
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RunnerError::Refused(format!(
                "SSH host `{}` is not reachable or `{}` does not exist: {}",
                self.destination(),
                self.config.remote_path,
                stderr.trim()
            )));
        }
        Ok(format!(
            "SSH host `{}` and `{}` are reachable.",
            self.destination(),
            self.config.remote_path
        ))
    }

    async fn prepare_workspace(
        &self,
        ctx: &WorkspaceCtx,
    ) -> Result<PreparedWorkspace, RunnerError> {
        Ok(PreparedWorkspace {
            host_path: platform::plain_path(ctx.host_workspace.clone()),
            exec_cwd: PathBuf::from(&self.config.remote_path),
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
        let args = self.build_ssh_args(plan, workspace);
        let mut command = platform::command(&self.ssh_bin, "Install an OpenSSH client.")?;
        command.args(args);
        Ok((command, Vec::new()))
    }

    async fn sync_back(&self, _workspace: &PreparedWorkspace) -> Result<(), RunnerError> {
        Ok(())
    }

    async fn kill_orphaned(&self, _handle: &str) -> Result<bool, RunnerError> {
        // SSH child processes are terminated by local process-tree cleanup, closing the tunnel.
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn ssh_args_enable_batch_mode_reverse_forward_and_quote_remote_command() {
        let driver = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: Some("deploy".into()),
            port: Some(2222),
            remote_path: "/srv/my repo".into(),
            identity_file: Some("/home/u/.ssh/id_ed25519".into()),
        });
        let ws = PreparedWorkspace {
            host_path: PathBuf::from("/local"),
            exec_cwd: PathBuf::from("/srv/my repo"),
            isolated_clone_path: None,
            branch: None,
            runtime_handle: None,
            mcp_local_port: Some(4747),
        };
        let plan = ExecPlan {
            run_id: "r1".into(),
            company_id: None,
            program: "claude".into(),
            args: vec!["--model".into(), "sonnet".into()],
            env: Vec::new(),
            stdin_prompt: String::new(),
            cwd: PathBuf::from("/local"),
            private_files: Vec::new(),
            timeout: Duration::from_secs(30),
            secrets: Vec::new(),
        };
        let args = driver.build_ssh_args(&plan, &ws);
        assert!(args.contains(&"BatchMode=yes".to_owned()));
        assert!(args.contains(&"ServerAliveInterval=30".to_owned()));
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_owned()));
        assert!(args.contains(&"127.0.0.1:0:127.0.0.1:4747".to_owned()));
        assert!(args.contains(&"deploy@build.internal".to_owned()));
        let remote_cmd = args.last().unwrap();
        assert_eq!(
            remote_cmd,
            "cd '/srv/my repo' && 'claude' '--model' 'sonnet'"
        );
    }
}
