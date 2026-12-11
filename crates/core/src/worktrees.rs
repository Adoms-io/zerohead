//! Per-task Git worktrees and optional execution sandboxes (`plan/34`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::*;

/// How a run accesses a project's git repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkspaceMode {
    /// Run directly in the project's folder.
    #[default]
    InPlace,
    /// Run in an isolated per-task git worktree (`<company dir>/worktrees/<task-id>`).
    Worktree,
}

/// Where a project's agent runs execute (`plan/34` Phase 2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SandboxMode {
    /// Directly on this computer (default).
    #[default]
    Local,
    /// Inside an isolated Docker/Podman container.
    Docker,
    /// On a remote machine over SSH.
    Ssh,
}

impl SandboxMode {
    pub fn as_environment_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Docker => "docker",
            Self::Ssh => "ssh",
        }
    }

    pub fn from_environment_str(value: &str) -> Self {
        match value {
            "docker" => Self::Docker,
            "ssh" => Self::Ssh,
            _ => Self::Local,
        }
    }
}

/// Lifecycle state of a task's git worktree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorktreeStatus {
    #[default]
    Active,
    Merged,
    Discarded,
    Missing,
}

/// One task's isolated git worktree record (`task_worktrees`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskWorktree {
    pub task_id: TaskId,
    pub project_id: ProjectId,
    pub path: String,
    pub branch: String,
    pub base_branch: String,
    pub base_commit: String,
    pub status: WorktreeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pr_url: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cleaned_at: Option<i64>,
}

/// Single-letter git file status in a worktree diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum WorktreeFileStatus {
    #[serde(rename = "A")]
    Added,
    #[serde(rename = "M")]
    Modified,
    #[serde(rename = "D")]
    Deleted,
    #[serde(rename = "R")]
    Renamed,
}

/// One changed file in a task's worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeFileDiff {
    pub path: String,
    pub status: WorktreeFileStatus,
    pub insertions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub untracked: bool,
}

/// Read-only status and diff for a task's worktree (`tasks.worktree_diff`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeDiff {
    pub worktree: TaskWorktree,
    pub ahead: u32,
    pub behind: u32,
    pub dirty_count: u32,
    pub files: Vec<WorktreeFileDiff>,
    #[serde(default)]
    pub files_truncated: bool,
    /// Unified diff of commits on the task branch against `base_commit`.
    pub patch: String,
    /// Unified diff of uncommitted working-tree changes, kept apart from committed changes.
    #[serde(default)]
    pub working_tree_patch: String,
    #[serde(default)]
    pub patch_truncated: bool,
}

/// How to land a task's worktree branch into its base branch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorktreeMergeStrategy {
    #[default]
    Squash,
    MergeCommit,
    FastForward,
}

/// Optional container sandbox settings stored in `projects.environment_config` when
/// `sandbox_mode = "docker"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct DockerSandboxConfig {
    pub image: String,
    /// `"bridge"` (default) or `"none"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Memory limit in MiB (default 4096).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
    /// CPU limit (default 2.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<f64>,
    /// PIDs limit (default 256).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pids_limit: Option<u32>,
    /// Optional explicit read-only host mounts (`host_path:container_path`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_mounts: Vec<String>,
}

/// Optional SSH sandbox settings stored in `projects.environment_config` when
/// `sandbox_mode = "ssh"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SshSandboxConfig {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub remote_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

// RPC params and results

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectsInspectGitParams {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectsInspectGitResult {
    pub is_git_repo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dirty: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeDiffParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeDiffResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diff: Option<WorktreeDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeFileDiffParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeFileDiffResult {
    pub path: String,
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TasksWorktreeMergeParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    #[serde(default)]
    pub strategy: Option<WorktreeMergeStrategy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_message: Option<String>,
    /// Remove the worktree directory and local branch after merging (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorktreeMergeResult {
    pub merged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    pub worktree: TaskWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TasksWorktreeOpenPrParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeOpenPrResult {
    pub branch: String,
    pub pushed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compare_url: Option<String>,
    pub worktree: TaskWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeDiscardParams {
    pub company_id: CompanyId,
    pub task_id: TaskId,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TasksWorktreeDiscardResult {
    pub discarded: bool,
    pub dirty_files: u32,
    pub unmerged_commits: u32,
    pub worktree: TaskWorktree,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct EnvironmentsCheckParams {
    pub kind: SandboxMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EnvironmentsCheckResult {
    pub ok: bool,
    pub detail: String,
}
