//! Optional Docker/Podman container driver (`SandboxMode::Docker`, `plan/34` §4.2).
//!
//! Uses the installed `docker` CLI with hardened flags and an isolated per-run git clone so host
//! `.git/hooks` and `.git/config` are never mounted into the container.

use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use async_trait::async_trait;
use tokio::process::Command;
use zerohead_core::{DockerSandboxConfig, SandboxMode};

use super::{EnvironmentDriver, ExecPlan, PreparedWorkspace, WorkspaceCtx};
use crate::RunnerError;
use crate::mcp_file::{self, PrivateFile};
use crate::platform;

/// Runs agent commands inside a hardened Docker container.
#[derive(Debug, Clone)]
pub struct DockerDriver {
    pub config: DockerSandboxConfig,
    pub docker_bin: String,
}

impl DockerDriver {
    pub fn new(config: DockerSandboxConfig) -> Self {
        Self {
            config,
            docker_bin: "docker".to_owned(),
        }
    }

    pub fn with_binary(mut self, bin: impl Into<String>) -> Self {
        self.docker_bin = bin.into();
        self
    }

    /// Container name used both for `docker run --name` and crash-recovery orphan cleanup.
    pub fn container_name(run_id: &str) -> String {
        let safe: String = run_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(48)
            .collect();
        format!("zerohead-run-{safe}")
    }

    /// Builds the `docker run` argument vector (pure helper, directly unit-tested).
    pub fn build_run_args(
        &self,
        plan: &ExecPlan,
        workspace: &PreparedWorkspace,
        env_file_path: Option<&Path>,
    ) -> Vec<String> {
        let mut args = vec![
            "run".to_owned(),
            "-i".to_owned(),
            "--rm".to_owned(),
            "--init".to_owned(),
            "--read-only".to_owned(),
            "--tmpfs".to_owned(),
            "/tmp:rw,noexec,nosuid,size=512m".to_owned(),
            "--cap-drop=ALL".to_owned(),
            "--security-opt=no-new-privileges".to_owned(),
        ];

        let memory_mb = self.config.memory_mb.unwrap_or(4096);
        let cpus = self.config.cpus.unwrap_or(2.0);
        let pids_limit = self.config.pids_limit.unwrap_or(256);
        let network = self.config.network.as_deref().unwrap_or("bridge");

        args.push("--memory".to_owned());
        args.push(format!("{memory_mb}m"));
        args.push("--cpus".to_owned());
        args.push(format!("{cpus}"));
        args.push("--pids-limit".to_owned());
        args.push(pids_limit.to_string());
        args.push("--network".to_owned());
        args.push(network.to_owned());

        let name = workspace
            .runtime_handle
            .clone()
            .unwrap_or_else(|| Self::container_name(&plan.run_id));
        args.push("--name".to_owned());
        args.push(name);

        args.push("--label".to_owned());
        args.push(format!("zerohead.run_id={}", plan.run_id));
        if let Some(company_id) = &plan.company_id {
            args.push("--label".to_owned());
            args.push(format!("zerohead.company_id={company_id}"));
        }

        #[cfg(target_os = "linux")]
        {
            args.push("--add-host=host.docker.internal:host-gateway".to_owned());
        }

        #[cfg(unix)]
        {
            if let Some((uid, gid)) = current_uid_gid() {
                args.push("--user".to_owned());
                args.push(format!("{uid}:{gid}"));
            }
        }

        let mount_source = workspace
            .isolated_clone_path
            .as_ref()
            .unwrap_or(&workspace.host_path);
        let mount_plain = platform::plain_path(mount_source.clone());
        args.push("-v".to_owned());
        args.push(format!("{}:/workspace", mount_plain.display()));
        args.push("-w".to_owned());
        args.push("/workspace".to_owned());

        for mount in &self.config.extra_mounts {
            if !mount.trim().is_empty() {
                let spec = if mount.ends_with(":ro") {
                    mount.clone()
                } else {
                    format!("{mount}:ro")
                };
                args.push("-v".to_owned());
                args.push(spec);
            }
        }

        if let Some(env_file) = env_file_path {
            args.push("--env-file".to_owned());
            args.push(
                platform::plain_path(env_file.to_path_buf())
                    .display()
                    .to_string(),
            );
        }

        for file in &plan.private_files {
            if let Some(file_name) = file.path().file_name().and_then(|n| n.to_str()) {
                args.push("-v".to_owned());
                args.push(format!(
                    "{}:/run/zerohead/{file_name}:ro",
                    platform::plain_path(file.path().to_path_buf()).display()
                ));
            }
        }

        args.push(self.config.image.clone());
        args.push(plan.program.clone());
        args.extend(plan.args.iter().cloned());
        args
    }
}

#[cfg(unix)]
fn current_uid_gid() -> Option<(u32, u32)> {
    use std::sync::OnceLock;
    static CACHED: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *CACHED.get_or_init(|| {
        let uid = StdCommand::new("id").arg("-u").output().ok()?;
        let gid = StdCommand::new("id").arg("-g").output().ok()?;
        if !uid.status.success() || !gid.status.success() {
            return None;
        }
        let u = String::from_utf8_lossy(&uid.stdout).trim().parse().ok()?;
        let g = String::from_utf8_lossy(&gid.stdout).trim().parse().ok()?;
        Some((u, g))
    })
}

/// Inspects Docker's default `bridge` network gateway IP on Linux so the MCP-only bridge listener
/// binds only to that interface (never `0.0.0.0`).
pub fn inspect_docker_bridge_gateway(docker_bin: &str) -> Result<String, RunnerError> {
    let output = StdCommand::new(docker_bin)
        .args([
            "network",
            "inspect",
            "bridge",
            "--format",
            "{{(index .IPAM.Config 0).Gateway}}",
        ])
        .output()
        .map_err(|source| RunnerError::Spawn {
            command: docker_bin.to_owned(),
            source,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(RunnerError::Refused(format!(
            "Could not inspect Docker bridge network: {}",
            stderr.trim()
        )));
    }
    let ip = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if ip.is_empty() {
        return Err(RunnerError::Refused(
            "Docker bridge network returned an empty gateway IP.".into(),
        ));
    }
    Ok(ip)
}

#[async_trait]
impl EnvironmentDriver for DockerDriver {
    fn kind(&self) -> SandboxMode {
        SandboxMode::Docker
    }

    async fn check(&self) -> Result<String, RunnerError> {
        let bin = self.docker_bin.clone();
        let output = tokio::task::spawn_blocking(move || {
            StdCommand::new(&bin)
                .args(["info", "--format", "{{.ServerVersion}}"])
                .output()
        })
        .await
        .map_err(|e| RunnerError::Refused(format!("docker check join error: {e}")))?
        .map_err(|source| RunnerError::Spawn {
            command: self.docker_bin.clone(),
            source,
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RunnerError::Refused(format!(
                "Docker is not reachable: {}",
                stderr.trim()
            )));
        }
        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok(if version.is_empty() {
            "Docker is reachable.".to_owned()
        } else {
            format!("Docker {version} is reachable.")
        })
    }

    async fn prepare_workspace(
        &self,
        ctx: &WorkspaceCtx,
    ) -> Result<PreparedWorkspace, RunnerError> {
        let host_plain = platform::plain_path(ctx.host_workspace.clone());
        let handle = Self::container_name(&ctx.run_id);

        if let Some(branch) = &ctx.worktree_branch {
            let clone_dir = ctx.staging_root.join(&ctx.run_id);
            let clone_plain = platform::plain_path(clone_dir.clone());
            let host_for_clone = host_plain.clone();
            let branch_owned = branch.clone();
            tokio::task::spawn_blocking(move || -> Result<(), RunnerError> {
                if let Some(parent) = clone_plain.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        RunnerError::Refused(format!("Could not create sandbox staging dir: {e}"))
                    })?;
                }
                if clone_plain.exists() {
                    let _ = std::fs::remove_dir_all(&clone_plain);
                }
                let output = StdCommand::new("git")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env("LC_ALL", "C")
                    .args([
                        "clone",
                        "--no-hardlinks",
                        "--branch",
                        &branch_owned,
                        &host_for_clone.display().to_string(),
                        &clone_plain.display().to_string(),
                    ])
                    .output()
                    .map_err(|source| RunnerError::Spawn {
                        command: "git".into(),
                        source,
                    })?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(RunnerError::Refused(format!(
                        "Could not prepare isolated container clone: {}",
                        stderr.trim()
                    )));
                }
                Ok(())
            })
            .await
            .map_err(|e| RunnerError::Refused(format!("clone task failed: {e}")))??;

            return Ok(PreparedWorkspace {
                host_path: host_plain,
                exec_cwd: PathBuf::from("/workspace"),
                isolated_clone_path: Some(clone_dir),
                branch: Some(branch.clone()),
                runtime_handle: Some(handle),
                mcp_local_port: ctx.mcp_local_port,
            });
        }

        Ok(PreparedWorkspace {
            host_path: host_plain,
            exec_cwd: PathBuf::from("/workspace"),
            isolated_clone_path: None,
            branch: None,
            runtime_handle: Some(handle),
            mcp_local_port: ctx.mcp_local_port,
        })
    }

    fn build_command(
        &self,
        plan: &ExecPlan,
        workspace: &PreparedWorkspace,
    ) -> Result<(Command, Vec<PrivateFile>), RunnerError> {
        let mut extra_cleanup = Vec::new();
        let env_file_path = if !plan.env.is_empty() {
            let mut body = String::new();
            for (k, v) in &plan.env {
                // Docker --env-file is line-delimited; strip raw newlines defensively.
                let clean = v.replace(['\r', '\n'], " ");
                body.push_str(k);
                body.push('=');
                body.push_str(&clean);
                body.push('\n');
            }
            let file = mcp_file::write_named("zerohead-env-", None, "env", ".env", &body).map_err(
                |e| RunnerError::Refused(format!("Could not write container env file: {e}")),
            )?;
            let path = file.path().to_path_buf();
            extra_cleanup.push(file);
            Some(path)
        } else {
            None
        };

        let args = self.build_run_args(plan, workspace, env_file_path.as_deref());
        let mut command = platform::command(&self.docker_bin, "Install Docker or Podman.")?;
        command.args(args);
        Ok((command, extra_cleanup))
    }

    async fn sync_back(&self, workspace: &PreparedWorkspace) -> Result<(), RunnerError> {
        let Some(clone_dir) = workspace.isolated_clone_path.clone() else {
            return Ok(());
        };
        let Some(branch) = workspace.branch.clone() else {
            let _ = std::fs::remove_dir_all(&clone_dir);
            return Ok(());
        };
        let host_dir = workspace.host_path.clone();

        tokio::task::spawn_blocking(move || -> Result<(), RunnerError> {
            let clone_plain = platform::plain_path(clone_dir);
            let host_plain = platform::plain_path(host_dir);

            // 1. Fetch commits from the isolated container clone back onto the host task branch.
            let fetch = StdCommand::new("git")
                .current_dir(&host_plain)
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("LC_ALL", "C")
                .args([
                    "fetch",
                    &clone_plain.display().to_string(),
                    &format!("refs/heads/{branch}:refs/heads/zerohead-sync-tmp"),
                ])
                .output();
            if let Ok(out) = fetch
                && out.status.success()
            {
                let _ = StdCommand::new("git")
                    .current_dir(&host_plain)
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env("LC_ALL", "C")
                    .args(["merge", "--ff-only", "zerohead-sync-tmp"])
                    .output();
                let _ = StdCommand::new("git")
                    .current_dir(&host_plain)
                    .args(["branch", "-D", "zerohead-sync-tmp"])
                    .output();
            }

            // 2. If the container left uncommitted tracked edits, apply them as a patch.
            let diff = StdCommand::new("git")
                .current_dir(&clone_plain)
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("LC_ALL", "C")
                .args(["diff", "--binary"])
                .output();
            if let Ok(out) = diff
                && out.status.success()
                && !out.stdout.is_empty()
                && let Ok(mut apply) = StdCommand::new("git")
                    .current_dir(&host_plain)
                    .args(["apply", "--allow-empty"])
                    .stdin(std::process::Stdio::piped())
                    .spawn()
            {
                if let Some(mut stdin) = apply.stdin.take() {
                    use std::io::Write;
                    let _ = stdin.write_all(&out.stdout);
                }
                let _ = apply.wait();
            }

            let _ = std::fs::remove_dir_all(&clone_plain);
            Ok(())
        })
        .await
        .map_err(|e| RunnerError::Refused(format!("sync_back join error: {e}")))?
    }

    async fn kill_orphaned(&self, handle: &str) -> Result<bool, RunnerError> {
        let bin = self.docker_bin.clone();
        let container = handle.to_owned();
        let output = tokio::task::spawn_blocking(move || {
            StdCommand::new(&bin)
                .args(["rm", "-f", &container])
                .output()
        })
        .await
        .map_err(|e| RunnerError::Refused(format!("docker rm join error: {e}")))?
        .map_err(|source| RunnerError::Spawn {
            command: self.docker_bin.clone(),
            source,
        })?;
        Ok(output.status.success())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn docker_run_args_include_all_hardening_flags_and_never_leak_secrets() {
        let driver = DockerDriver::new(DockerSandboxConfig {
            image: "zerohead-agent:latest".into(),
            network: Some("none".into()),
            memory_mb: Some(2048),
            cpus: Some(1.5),
            pids_limit: Some(128),
            extra_mounts: vec!["/data/ref:/ref".into()],
        });
        let tmp = tempfile::tempdir().unwrap();
        let ws = PreparedWorkspace {
            host_path: tmp.path().to_path_buf(),
            exec_cwd: PathBuf::from("/workspace"),
            isolated_clone_path: Some(tmp.path().join("clone")),
            branch: Some("zerohead/test-12345678".into()),
            runtime_handle: Some("zerohead-run-r1".into()),
            mcp_local_port: None,
        };
        let plan = ExecPlan {
            run_id: "r1".into(),
            company_id: Some("c1".into()),
            program: "claude".into(),
            args: vec!["--print".into()],
            env: vec![("ANTHROPIC_API_KEY".into(), "sk-secret-value".into())],
            stdin_prompt: "hi".into(),
            cwd: tmp.path().to_path_buf(),
            private_files: Vec::new(),
            timeout: Duration::from_secs(60),
            secrets: vec!["sk-secret-value".into()],
        };
        let env_file = tmp.path().join("env.tmp");
        let args = driver.build_run_args(&plan, &ws, Some(&env_file));

        assert!(args.contains(&"--rm".to_owned()));
        assert!(args.contains(&"--init".to_owned()));
        assert!(args.contains(&"--read-only".to_owned()));
        assert!(args.contains(&"--cap-drop=ALL".to_owned()));
        assert!(args.contains(&"--security-opt=no-new-privileges".to_owned()));
        assert!(args.contains(&"--network".to_owned()));
        assert!(args.contains(&"none".to_owned()));
        assert!(args.contains(&"2048m".to_owned()));
        assert!(args.contains(&"1.5".to_owned()));
        assert!(args.contains(&"128".to_owned()));
        assert!(args.contains(&"/data/ref:/ref:ro".to_owned()));
        assert!(args.contains(&"--env-file".to_owned()));
        // Secret value must NEVER appear in docker CLI arguments.
        assert!(!args.iter().any(|a| a.contains("sk-secret-value")));
    }

    #[tokio::test]
    async fn docker_prepare_workspace_clones_and_syncs_back_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let host_repo = tmp.path().join("host");
        std::fs::create_dir_all(&host_repo).unwrap();

        let git = |dir: &Path, args: &[&str]| {
            let out = StdCommand::new("git")
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&host_repo, &["init", "-b", "main"]);
        std::fs::write(host_repo.join("a.txt"), "one\n").unwrap();
        git(&host_repo, &["add", "."]);
        git(&host_repo, &["commit", "-m", "init"]);
        git(&host_repo, &["checkout", "-b", "zerohead/task-12345678"]);

        let driver = DockerDriver::new(DockerSandboxConfig {
            image: "alpine".into(),
            network: None,
            memory_mb: None,
            cpus: None,
            pids_limit: None,
            extra_mounts: Vec::new(),
        });
        let ws = driver
            .prepare_workspace(&WorkspaceCtx {
                run_id: "r1".into(),
                company_id: "c1".into(),
                host_workspace: host_repo.clone(),
                worktree_branch: Some("zerohead/task-12345678".into()),
                staging_root: tmp.path().join("staging"),
                mcp_local_port: None,
            })
            .await
            .unwrap();
        let clone_dir = ws.isolated_clone_path.as_ref().unwrap();
        assert!(clone_dir.join("a.txt").exists());

        // Simulate agent making a commit inside the isolated clone.
        std::fs::write(clone_dir.join("b.txt"), "from container\n").unwrap();
        git(clone_dir, &["add", "."]);
        git(clone_dir, &["commit", "-m", "container commit"]);

        driver.sync_back(&ws).await.unwrap();
        assert!(host_repo.join("b.txt").exists());
        assert!(!clone_dir.exists());
    }
}
