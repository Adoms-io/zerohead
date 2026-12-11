//! Optional remote SSH execution driver (`SandboxMode::Ssh`, `plan/34` §4.3).
//!
//! Uses the system `ssh` client with `BatchMode=yes`, `ServerAliveInterval=30`,
//! `ExitOnForwardFailure=yes`, and reverse loopback forwarding (`-R 127.0.0.1:<port>:127.0.0.1:<port>`)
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

    /// Strictly validates SSH configuration to prevent option/argument injection.
    pub fn validate(&self) -> Result<(), RunnerError> {
        let host = self.config.host.trim();
        if host.is_empty() {
            return Err(RunnerError::InvalidConfig(
                "ssh sandbox requires a non-empty host".into(),
            ));
        }
        if host.starts_with('-')
            || !host.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']')
            })
        {
            return Err(RunnerError::InvalidConfig(format!(
                "invalid ssh host `{host}`: must not start with `-` or contain whitespace/control/special characters"
            )));
        }

        if let Some(user) = &self.config.user {
            let u = user.trim();
            if !u.is_empty()
                && (u.starts_with('-')
                    || !u
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
            {
                return Err(RunnerError::InvalidConfig(format!(
                    "invalid ssh user `{u}`: must not start with `-` or contain special characters"
                )));
            }
        }

        if let Some(port) = self.config.port
            && port == 0
        {
            return Err(RunnerError::InvalidConfig(
                "ssh port must be between 1 and 65535".into(),
            ));
        }

        if let Some(identity) = &self.config.identity_file {
            let id = identity.trim();
            if !id.is_empty()
                && (id.starts_with('-') || id.chars().any(|c| c == '\0' || c == '\r' || c == '\n'))
            {
                return Err(RunnerError::InvalidConfig(
                    "invalid ssh identity_file: must not start with `-` or contain control characters"
                        .into(),
                ));
            }
        }

        if self.config.remote_path.trim().is_empty()
            || self
                .config
                .remote_path
                .chars()
                .any(|c| c == '\0' || c == '\r' || c == '\n')
        {
            return Err(RunnerError::InvalidConfig(
                "invalid ssh remote_path: must be non-empty and contain no newlines or NUL bytes"
                    .into(),
            ));
        }

        Ok(())
    }

    fn destination(&self) -> String {
        let host = self.config.host.trim();
        match &self.config.user {
            Some(user) if !user.trim().is_empty() => format!("{}@{host}", user.trim()),
            _ => host.to_owned(),
        }
    }

    /// Builds the `ssh` argument list (pure helper, directly unit-tested).
    pub fn build_ssh_args(
        &self,
        plan: &ExecPlan,
        workspace: &PreparedWorkspace,
    ) -> Result<Vec<String>, RunnerError> {
        self.validate()?;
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
            args.push(identity.trim().to_owned());
        }
        if let Some(mcp_port) = workspace.mcp_local_port {
            args.push("-R".to_owned());
            args.push(format!("127.0.0.1:{mcp_port}:127.0.0.1:{mcp_port}"));
        }
        args.push("--".to_owned());
        args.push(self.destination());

        let mut remote_cmd = format!("cd -- {} && ", shell_quote(&self.config.remote_path));
        if !plan.env.is_empty() {
            remote_cmd.push_str("env");
            for (k, v) in &plan.env {
                validate_env_key(k)?;
                remote_cmd.push(' ');
                remote_cmd.push_str(&shell_quote(&format!("{k}={v}")));
            }
            remote_cmd.push(' ');
        }
        remote_cmd.push_str(&shell_quote(&plan.program));
        for arg in &plan.args {
            remote_cmd.push(' ');
            remote_cmd.push_str(&shell_quote(arg));
        }
        args.push(remote_cmd);
        Ok(args)
    }
}

fn validate_env_key(key: &str) -> Result<(), RunnerError> {
    if key.is_empty()
        || !key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(RunnerError::InvalidConfig(format!(
            "invalid environment variable name `{key}`"
        )));
    }
    Ok(())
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
        self.validate()?;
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
                cmd.args(["-i", id.trim()]);
            }
            cmd.arg("--");
            cmd.arg(&dest);
            cmd.arg(format!("test -d -- {}", shell_quote(&remote_path)));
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
        self.validate()?;
        Ok(PreparedWorkspace {
            run_id: ctx.run_id.clone(),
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
        let args = self.build_ssh_args(plan, workspace)?;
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

    fn sample_ws() -> PreparedWorkspace {
        PreparedWorkspace {
            run_id: "r1".into(),
            host_path: PathBuf::from("/local"),
            exec_cwd: PathBuf::from("/srv/my repo"),
            isolated_clone_path: None,
            branch: None,
            runtime_handle: None,
            mcp_local_port: Some(4747),
        }
    }

    fn sample_plan() -> ExecPlan {
        ExecPlan {
            run_id: "r1".into(),
            company_id: None,
            program: "claude".into(),
            args: vec!["--model".into(), "sonnet".into()],
            env: vec![("ZEROHEAD_RUN_ID".into(), "r1".into())],
            stdin_prompt: String::new(),
            cwd: PathBuf::from("/local"),
            private_files: Vec::new(),
            timeout: Duration::from_secs(30),
            secrets: Vec::new(),
        }
    }

    #[test]
    fn ssh_args_enable_batch_mode_reverse_forward_separator_and_quote_remote_command() {
        let driver = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: Some("deploy".into()),
            port: Some(2222),
            remote_path: "/srv/my repo".into(),
            identity_file: Some("/home/u/.ssh/id_ed25519".into()),
        });
        let args = driver.build_ssh_args(&sample_plan(), &sample_ws()).unwrap();
        assert!(args.contains(&"BatchMode=yes".to_owned()));
        assert!(args.contains(&"ServerAliveInterval=30".to_owned()));
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_owned()));
        assert!(args.contains(&"127.0.0.1:4747:127.0.0.1:4747".to_owned()));
        let sep_idx = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(args[sep_idx + 1], "deploy@build.internal");
        let remote_cmd = args.last().unwrap();
        assert_eq!(
            remote_cmd,
            "cd -- '/srv/my repo' && env 'ZEROHEAD_RUN_ID=r1' 'claude' '--model' 'sonnet'"
        );
    }

    #[test]
    fn ssh_rejects_option_injection_in_host_and_user() {
        let bad_host = SshDriver::new(SshSandboxConfig {
            host: "-oProxyCommand=id".into(),
            user: None,
            port: None,
            remote_path: "/srv/repo".into(),
            identity_file: None,
        });
        assert!(bad_host.validate().is_err());
        assert!(
            bad_host
                .build_ssh_args(&sample_plan(), &sample_ws())
                .is_err()
        );

        let bad_user = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: Some("-oProxyCommand=id".into()),
            port: None,
            remote_path: "/srv/repo".into(),
            identity_file: None,
        });
        assert!(bad_user.validate().is_err());
        assert!(
            bad_user
                .build_ssh_args(&sample_plan(), &sample_ws())
                .is_err()
        );

        let space_host = SshDriver::new(SshSandboxConfig {
            host: "build.internal -oProxyCommand=id".into(),
            user: None,
            port: None,
            remote_path: "/srv/repo".into(),
            identity_file: None,
        });
        assert!(space_host.validate().is_err());

        let bad_port = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: None,
            port: Some(0),
            remote_path: "/srv/repo".into(),
            identity_file: None,
        });
        assert!(bad_port.validate().is_err());

        let bad_identity = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: None,
            port: None,
            remote_path: "/srv/repo".into(),
            identity_file: Some("-oProxyCommand=id".into()),
        });
        assert!(bad_identity.validate().is_err());

        let bad_path = SshDriver::new(SshSandboxConfig {
            host: "build.internal".into(),
            user: None,
            port: None,
            remote_path: "/srv/repo\nwhoami".into(),
            identity_file: None,
        });
        assert!(bad_path.validate().is_err());
    }
}
