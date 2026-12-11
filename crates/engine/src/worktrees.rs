//! Per-task Git worktree lifecycle, diffing, merging, PR creation, safe discard, and retention
//! sweep (`plan/34` Phase 1).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use zerohead_core::{
    Actor, Agent, CompanyId, Event, Project, ProjectId, ProjectsInspectGitResult, Task, TaskId,
    TaskWorktree, TasksWorktreeDiscardResult, TasksWorktreeFileDiffResult,
    TasksWorktreeOpenPrResult, WorkspaceMode, WorktreeDiff, WorktreeFileDiff, WorktreeFileStatus,
    WorktreeMergeResult, WorktreeMergeStrategy, WorktreeStatus,
};
use zerohead_runner::platform::plain_path;
use zerohead_store::UpsertTaskWorktree;

use crate::{Engine, EngineError, Result, lock};

/// Maximum changed files returned in `tasks.worktree_diff`.
pub const MAX_DIFF_FILES: usize = 200;
/// Maximum patch size (512 KiB) returned in `tasks.worktree_diff` / `tasks.worktree_file_diff`.
pub const MAX_PATCH_BYTES: usize = 512 * 1024;
/// Retention before cleaning merged or empty clean worktrees (24 hours).
pub const CLEANUP_AFTER_MS: i64 = 24 * 60 * 60 * 1000;
/// Age after which unmerged/dirty finished worktrees emit one Inbox notice (30 days).
pub const STALE_NOTICE_AFTER_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// How often the background worktree retention sweep runs (1 hour check interval; 24h policy).
pub const SWEEP_INTERVAL_MS: i64 = 60 * 60 * 1000;

/// Resolves the effective workspace mode for a task/agent/project (`plan/34` §2.1).
pub fn resolve_workspace_mode(task: &Task, agent: &Agent, project: &Project) -> WorkspaceMode {
    task.workspace_mode
        .or(agent.workspace_mode)
        .unwrap_or(project.workspace_mode)
}

/// Builds a deterministic, case-insensitive-safe branch name: `zerohead/<slug>-<short-id>`.
pub fn branch_name_for_task(task: &Task) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in task.title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    let slug = if slug.is_empty() {
        format!("task-{}", task.number)
    } else {
        slug
    };
    let short_id: String = task
        .id
        .as_str()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let short_id = if short_id.is_empty() {
        task.number.to_string()
    } else {
        short_id
    };
    format!("zerohead/{slug}-{short_id}")
}

/// Runs `git` with `GIT_TERMINAL_PROMPT=0` and `LC_ALL=C` so git never hangs on interactive
/// prompts and output stays parseable. Never overrides `core.autocrlf`.
fn git_cmd(cwd: &Path, args: &[&str]) -> std::io::Result<Output> {
    let plain = plain_path(cwd.to_path_buf());
    Command::new("git")
        .current_dir(plain)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .args(args)
        .output()
}

fn git_stdout(cwd: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = git_cmd(cwd, args).map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Inspects a folder for git repository status, default branch, and dirty working tree.
pub fn inspect_git(path: &Path) -> ProjectsInspectGitResult {
    let plain = plain_path(path.to_path_buf());
    if !plain.is_dir() {
        return ProjectsInspectGitResult {
            is_git_repo: false,
            default_branch: None,
            dirty: None,
        };
    }
    let is_repo = git_stdout(&plain, &["rev-parse", "--is-inside-work-tree"])
        .is_ok_and(|s| s.trim() == "true");
    if !is_repo {
        return ProjectsInspectGitResult {
            is_git_repo: false,
            default_branch: None,
            dirty: None,
        };
    }
    let default_branch = detect_default_branch(&plain);
    let dirty = git_stdout(&plain, &["status", "--porcelain"])
        .ok()
        .map(|s| !s.trim().is_empty());
    ProjectsInspectGitResult {
        is_git_repo: true,
        default_branch,
        dirty,
    }
}

/// Detects the repository's default branch from `origin/HEAD`, current `HEAD`, or `main`/`master`.
pub fn detect_default_branch(repo: &Path) -> Option<String> {
    if let Ok(sym) = git_stdout(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let trimmed = sym.trim();
        if let Some(branch) = trimmed.strip_prefix("origin/")
            && !branch.is_empty()
        {
            return Some(branch.to_owned());
        }
    }
    if let Ok(sym) = git_stdout(repo, &["symbolic-ref", "--short", "HEAD"]) {
        let trimmed = sym.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    for candidate in ["main", "master"] {
        if git_stdout(repo, &["rev-parse", "--verify", candidate]).is_ok() {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn count_dirty_files(dir: &Path) -> u32 {
    git_stdout(dir, &["status", "--porcelain"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u32)
        .unwrap_or(0)
}

fn count_commits_between(repo: &Path, from: &str, to: &str) -> u32 {
    let range = format!("{from}..{to}");
    git_stdout(repo, &["rev-list", "--count", &range])
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0)
}

fn truncate_patch(text: String) -> (String, bool) {
    if text.len() <= MAX_PATCH_BYTES {
        return (text, false);
    }
    let mut end = MAX_PATCH_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n…[patch truncated at 512 KiB]\n");
    (out, true)
}

/// Removes a worktree and its directory with a short retry loop for Windows file locks (`plan/34` §5).
fn remove_worktree_with_retries(repo: &Path, wt_path: &Path) -> std::result::Result<(), String> {
    let wt_plain = plain_path(wt_path.to_path_buf());
    let wt_str = wt_plain.display().to_string();
    let backoffs = [150u64, 250, 350, 450, 500];
    let mut last_err = None;
    for (idx, delay) in backoffs.iter().enumerate() {
        let _ = git_cmd(repo, &["worktree", "remove", "--force", &wt_str]);
        let _ = git_cmd(repo, &["worktree", "prune"]);
        if !wt_plain.exists() {
            return Ok(());
        }
        match std::fs::remove_dir_all(&wt_plain) {
            Ok(()) => {
                let _ = git_cmd(repo, &["worktree", "prune"]);
                return Ok(());
            }
            Err(e) => {
                last_err = Some(e.to_string());
                if idx + 1 < backoffs.len() {
                    std::thread::sleep(Duration::from_millis(*delay));
                }
            }
        }
    }
    if !wt_plain.exists() {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| "could not remove worktree directory".into()))
    }
}

/// Computes a browser-openable compare URL from a GitHub/GitLab/Bitbucket remote URL.
pub fn compare_url_from_remote(remote_url: &str, base: &str, branch: &str) -> Option<String> {
    let trimmed = remote_url.trim().trim_end_matches(".git");
    let https = if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{path}")
    } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_owned()
    } else {
        let rest = trimmed.strip_prefix("ssh://git@")?;
        format!("https://{rest}")
    };
    if https.contains("gitlab.") {
        Some(format!("{https}/-/compare/{base}...{branch}"))
    } else {
        Some(format!("{https}/compare/{base}...{branch}?expand=1"))
    }
}

fn ensure_git_author_args() -> Vec<String> {
    Vec::new()
}

fn git_commit_with_fallback_author(
    repo: &Path,
    message: &str,
) -> std::result::Result<String, String> {
    let plain = plain_path(repo.to_path_buf());
    let has_name = git_stdout(&plain, &["config", "user.name"]).is_ok_and(|s| !s.trim().is_empty());
    let has_email =
        git_stdout(&plain, &["config", "user.email"]).is_ok_and(|s| !s.trim().is_empty());

    let mut cmd = Command::new("git");
    cmd.current_dir(&plain)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    if !has_name {
        cmd.env("GIT_AUTHOR_NAME", "zerohead")
            .env("GIT_COMMITTER_NAME", "zerohead");
    }
    if !has_email {
        cmd.env("GIT_AUTHOR_EMAIL", "zerohead@localhost")
            .env("GIT_COMMITTER_EMAIL", "zerohead@localhost");
    }
    let _ = ensure_git_author_args();
    let out = cmd
        .args(["commit", "-m", message])
        .output()
        .map_err(|e| format!("failed to run git commit: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            "git commit failed".into()
        } else {
            stderr
        });
    }
    git_stdout(&plain, &["rev-parse", "HEAD"]).map(|s| s.trim().to_owned())
}

impl Engine {
    /// Returns the per-project mutex serializing git worktree/merge operations on that repo.
    fn project_git_lock(&self, project_id: &ProjectId) -> Arc<Mutex<()>> {
        let mut map = lock(&self.inner.project_git_locks);
        map.entry(project_id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Prepares or reuses a per-task git worktree before a run starts (`plan/34` §2.4).
    /// Fails closed if the project is not a valid git repository — never silently downgrades.
    pub fn prepare_task_worktree(
        &self,
        company_id: &CompanyId,
        project: &Project,
        task: &Task,
    ) -> Result<TaskWorktree> {
        let repo_lock = self.project_git_lock(&project.id);
        let _guard = lock(&repo_lock);

        let repo_path = plain_path(PathBuf::from(&project.path));
        if !repo_path.is_dir() {
            return Err(EngineError::Invalid(format!(
                "the project folder {} does not exist",
                project.path
            )));
        }
        let info = inspect_git(&repo_path);
        if !info.is_git_repo {
            return Err(EngineError::Invalid(
                "This folder is not a git repository, so it cannot use per-task worktrees.".into(),
            ));
        }

        let db = self.inner.store.company(company_id)?;
        let company_dir = self.inner.store.company_dir(company_id);
        let wt_dir = plain_path(company_dir.join("worktrees").join(task.id.as_str()));

        // Reuse existing active worktree (or self-heal if its directory was removed outside zerohead).
        if let Some(existing) = db.get_task_worktree(&task.id)?
            && existing.status == WorktreeStatus::Active
            && existing.project_id == project.id
        {
            let existing_path = plain_path(PathBuf::from(&existing.path));
            if existing_path.is_dir()
                && git_stdout(&existing_path, &["rev-parse", "--is-inside-work-tree"])
                    .is_ok_and(|s| s.trim() == "true")
            {
                return Ok(existing);
            }
            // Directory vanished: if the branch still exists, prune and re-attach.
            let branch_ref = format!("refs/heads/{}", existing.branch);
            if git_stdout(&repo_path, &["rev-parse", "--verify", &branch_ref]).is_ok() {
                let _ = git_cmd(&repo_path, &["worktree", "prune"]);
                if let Some(parent) = existing_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let path_str = existing_path.display().to_string();
                let mut args = Vec::new();
                #[cfg(windows)]
                {
                    args.push("-c");
                    args.push("core.longpaths=true");
                }
                args.extend(["worktree", "add", &path_str, &existing.branch]);
                git_stdout(&repo_path, &args).map_err(|e| {
                    EngineError::Internal(format!("could not re-attach task worktree: {e}"))
                })?;
                return Ok(existing);
            }
        }

        let base_branch = project
            .base_branch
            .clone()
            .filter(|b| !b.trim().is_empty())
            .or(info.default_branch)
            .ok_or_else(|| {
                EngineError::Invalid(
                    "Could not detect a base branch for this git repository. Make an initial commit first."
                        .into(),
                )
            })?;

        let base_commit = git_stdout(&repo_path, &["rev-parse", "--verify", &base_branch])
            .map_err(|e| {
                EngineError::Invalid(format!(
                    "Base branch `{base_branch}` does not exist in this repository: {e}"
                ))
            })?
            .trim()
            .to_owned();

        let branch = branch_name_for_task(task);
        git_stdout(&repo_path, &["check-ref-format", "--branch", &branch]).map_err(|e| {
            EngineError::Internal(format!("generated invalid branch name `{branch}`: {e}"))
        })?;

        if let Some(parent) = wt_dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _ = git_cmd(&repo_path, &["worktree", "prune"]);
        if wt_dir.exists() {
            let _ = remove_worktree_with_retries(&repo_path, &wt_dir);
        }

        let wt_str = wt_dir.display().to_string();
        let branch_ref = format!("refs/heads/{branch}");
        let branch_exists = git_stdout(&repo_path, &["rev-parse", "--verify", &branch_ref]).is_ok();

        let mut args = Vec::new();
        #[cfg(windows)]
        {
            args.push("-c");
            args.push("core.longpaths=true");
        }
        if branch_exists {
            args.extend(["worktree", "add", &wt_str, &branch]);
        } else {
            args.extend(["worktree", "add", "-b", &branch, &wt_str, &base_commit]);
        }
        git_stdout(&repo_path, &args)
            .map_err(|e| EngineError::Internal(format!("could not create git worktree: {e}")))?;

        let saved = db.upsert_task_worktree(&UpsertTaskWorktree {
            task_id: task.id.clone(),
            project_id: project.id.clone(),
            path: wt_str,
            branch,
            base_branch,
            base_commit,
            status: WorktreeStatus::Active,
        })?;
        self.publish(
            company_id,
            Event::WorktreeUpdated {
                task_id: task.id.clone(),
                worktree: saved.clone(),
            },
        );
        Ok(saved)
    }

    /// Read-only status and diff for a task's worktree (`tasks.worktree_diff`).
    pub fn worktree_diff(
        &self,
        company_id: &CompanyId,
        task_id: &TaskId,
    ) -> Result<Option<WorktreeDiff>> {
        let db = self.inner.store.company(company_id)?;
        let Some(mut wt) = db.get_task_worktree(task_id)? else {
            return Ok(None);
        };
        let project = db.get_project(&wt.project_id)?;
        let repo_path = plain_path(PathBuf::from(&project.path));
        let wt_path = plain_path(PathBuf::from(&wt.path));

        if wt.status == WorktreeStatus::Active && !wt_path.is_dir() {
            wt.status = WorktreeStatus::Missing;
            return Ok(Some(WorktreeDiff {
                worktree: wt,
                ahead: 0,
                behind: 0,
                dirty_count: 0,
                files: Vec::new(),
                files_truncated: false,
                patch: String::new(),
                working_tree_patch: String::new(),
                patch_truncated: false,
            }));
        }

        if wt.status != WorktreeStatus::Active {
            return Ok(Some(WorktreeDiff {
                worktree: wt,
                ahead: 0,
                behind: 0,
                dirty_count: 0,
                files: Vec::new(),
                files_truncated: false,
                patch: String::new(),
                working_tree_patch: String::new(),
                patch_truncated: false,
            }));
        }

        let ahead = count_commits_between(&repo_path, &wt.base_branch, &wt.branch);
        let behind = count_commits_between(&repo_path, &wt.branch, &wt.base_branch);
        let dirty_count = count_dirty_files(&wt_path);

        // Collect changed files against base_commit (including working tree changes).
        let mut files: Vec<WorktreeFileDiff> = Vec::new();
        let mut files_truncated = false;

        let numstat =
            git_stdout(&wt_path, &["diff", "--numstat", &wt.base_commit]).unwrap_or_default();
        let name_status =
            git_stdout(&wt_path, &["diff", "--name-status", &wt.base_commit]).unwrap_or_default();

        let mut status_map = std::collections::HashMap::new();
        for line in name_status.lines() {
            let mut parts = line.split('\t');
            let Some(code) = parts.next() else { continue };
            let status = match code.chars().next() {
                Some('A') => WorktreeFileStatus::Added,
                Some('D') => WorktreeFileStatus::Deleted,
                Some('R') => WorktreeFileStatus::Renamed,
                _ => WorktreeFileStatus::Modified,
            };
            // For rename lines: `R100\told\tnew` -> take the new path.
            let path = if matches!(status, WorktreeFileStatus::Renamed) {
                parts.nth(1).or_else(|| parts.next())
            } else {
                parts.next()
            };
            if let Some(p) = path {
                status_map.insert(p.to_owned(), status);
            }
        }

        for line in numstat.lines() {
            if files.len() >= MAX_DIFF_FILES {
                files_truncated = true;
                break;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            let binary = parts[0] == "-" || parts[1] == "-";
            let insertions = parts[0].parse::<u32>().unwrap_or(0);
            let deletions = parts[1].parse::<u32>().unwrap_or(0);
            let path = parts[2].to_owned();
            let status = status_map
                .get(&path)
                .copied()
                .unwrap_or(WorktreeFileStatus::Modified);
            files.push(WorktreeFileDiff {
                path,
                status,
                insertions,
                deletions,
                binary,
                untracked: false,
            });
        }

        // Add untracked files.
        let untracked = git_stdout(&wt_path, &["ls-files", "--others", "--exclude-standard"])
            .unwrap_or_default();
        for line in untracked.lines() {
            let p = line.trim();
            if p.is_empty() {
                continue;
            }
            if files.len() >= MAX_DIFF_FILES {
                files_truncated = true;
                break;
            }
            files.push(WorktreeFileDiff {
                path: p.to_owned(),
                status: WorktreeFileStatus::Added,
                insertions: 0,
                deletions: 0,
                binary: false,
                untracked: true,
            });
        }

        let range = format!("{}..HEAD", wt.base_commit);
        let committed_raw = git_stdout(&wt_path, &["diff", &range]).unwrap_or_default();
        let (patch, trunc1) = truncate_patch(committed_raw);

        let wt_raw = git_stdout(&wt_path, &["diff", "HEAD"]).unwrap_or_default();
        let (working_tree_patch, trunc2) = truncate_patch(wt_raw);

        Ok(Some(WorktreeDiff {
            worktree: wt,
            ahead,
            behind,
            dirty_count,
            files,
            files_truncated,
            patch,
            working_tree_patch,
            patch_truncated: trunc1 || trunc2,
        }))
    }

    /// Lazy per-file unified diff (`tasks.worktree_file_diff`).
    pub fn worktree_file_diff(
        &self,
        company_id: &CompanyId,
        task_id: &TaskId,
        file_path: &str,
    ) -> Result<TasksWorktreeFileDiffResult> {
        let db = self.inner.store.company(company_id)?;
        let wt = db
            .get_task_worktree(task_id)?
            .ok_or_else(|| EngineError::Invalid("This task has no worktree.".into()))?;
        let wt_path = plain_path(PathBuf::from(&wt.path));
        if !wt_path.is_dir() {
            return Err(EngineError::Invalid(
                "The task's worktree folder is missing.".into(),
            ));
        }

        // Reject path traversal.
        if file_path.is_empty()
            || Path::new(file_path).components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::RootDir
                )
            })
        {
            return Err(EngineError::Invalid("Invalid file path.".into()));
        }

        let raw =
            git_stdout(&wt_path, &["diff", &wt.base_commit, "--", file_path]).unwrap_or_default();
        if !raw.is_empty() {
            let binary = raw.contains("Binary files ") && raw.contains(" differ");
            let (patch, truncated) = truncate_patch(raw);
            return Ok(TasksWorktreeFileDiffResult {
                path: file_path.to_owned(),
                patch,
                binary,
                truncated,
            });
        }

        // Possibly an untracked file: read contents safely.
        let full = wt_path.join(file_path);
        if full.is_file() {
            let bytes = std::fs::read(&full)?;
            if bytes.iter().take(8000).any(|&b| b == 0) {
                return Ok(TasksWorktreeFileDiffResult {
                    path: file_path.to_owned(),
                    patch: format!("Binary untracked file: {file_path}"),
                    binary: true,
                    truncated: false,
                });
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut synthetic = format!("--- /dev/null\n+++ b/{file_path}\n");
            for line in text.lines() {
                synthetic.push('+');
                synthetic.push_str(line);
                synthetic.push('\n');
            }
            let (patch, truncated) = truncate_patch(synthetic);
            return Ok(TasksWorktreeFileDiffResult {
                path: file_path.to_owned(),
                patch,
                binary: false,
                truncated,
            });
        }

        Ok(TasksWorktreeFileDiffResult {
            path: file_path.to_owned(),
            patch: String::new(),
            binary: false,
            truncated: false,
        })
    }

    /// Merges a task's worktree branch into its base branch (`tasks.worktree_merge`).
    /// Fail-closed pre-flight checks prevent clobbering dirty files; conflicts abort cleanly.
    pub fn worktree_merge(
        &self,
        company_id: &CompanyId,
        task_id: &TaskId,
        strategy: WorktreeMergeStrategy,
        commit_message: Option<&str>,
        cleanup: bool,
    ) -> Result<WorktreeMergeResult> {
        let db = self.inner.store.company(company_id)?;
        let task = db.get_task(task_id)?;
        let wt = db
            .get_task_worktree(task_id)?
            .ok_or_else(|| EngineError::Invalid("This task has no worktree.".into()))?;
        if wt.status != WorktreeStatus::Active {
            return Err(EngineError::Conflict(
                "This worktree is no longer active.".into(),
            ));
        }
        let project = db.get_project(&wt.project_id)?;
        let repo_lock = self.project_git_lock(&project.id);
        let _guard = lock(&repo_lock);

        let repo_path = plain_path(PathBuf::from(&project.path));
        let wt_path = plain_path(PathBuf::from(&wt.path));
        if !wt_path.is_dir() {
            return Err(EngineError::Conflict(
                "The task's worktree folder is missing.".into(),
            ));
        }

        // Pre-flight 1: task worktree must be clean.
        let wt_dirty = count_dirty_files(&wt_path);
        if wt_dirty > 0 {
            return Err(EngineError::Conflict(format!(
                "Cannot merge: the task worktree has {wt_dirty} uncommitted file(s). Commit or discard them first."
            )));
        }

        // Pre-flight 2: main checkout must be clean and on base_branch.
        let main_dirty = count_dirty_files(&repo_path);
        if main_dirty > 0 {
            return Err(EngineError::Conflict(format!(
                "Cannot merge: your main checkout at {} has {main_dirty} uncommitted file(s).",
                project.path
            )));
        }
        let current_branch = git_stdout(&repo_path, &["symbolic-ref", "--short", "HEAD"])
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if current_branch != wt.base_branch {
            return Err(EngineError::Conflict(format!(
                "Cannot merge: {} is currently on branch `{current_branch}` instead of `{}`.",
                project.path, wt.base_branch
            )));
        }

        let ahead = count_commits_between(&repo_path, &wt.base_branch, &wt.branch);
        if ahead == 0 {
            return Err(EngineError::Conflict(
                "There are no new commits on this worktree branch to merge.".into(),
            ));
        }

        let default_msg = format!("Task #{}: {}", task.number, task.title);
        let msg = commit_message
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(&default_msg);

        let merge_result = match strategy {
            WorktreeMergeStrategy::Squash => {
                let out = git_cmd(&repo_path, &["merge", "--squash", &wt.branch])
                    .map_err(|e| EngineError::Internal(format!("git merge failed: {e}")))?;
                if !out.status.success() {
                    let conflicts = collect_conflicts_and_abort(&repo_path);
                    return Ok(WorktreeMergeResult {
                        merged: false,
                        commit_sha: None,
                        conflicts,
                        worktree: wt,
                    });
                }
                git_commit_with_fallback_author(&repo_path, msg)
            }
            WorktreeMergeStrategy::MergeCommit => {
                let out = git_cmd(&repo_path, &["merge", "--no-ff", "--no-commit", &wt.branch])
                    .map_err(|e| EngineError::Internal(format!("git merge failed: {e}")))?;
                if !out.status.success() {
                    let conflicts = collect_conflicts_and_abort(&repo_path);
                    return Ok(WorktreeMergeResult {
                        merged: false,
                        commit_sha: None,
                        conflicts,
                        worktree: wt,
                    });
                }
                git_commit_with_fallback_author(&repo_path, msg)
            }
            WorktreeMergeStrategy::FastForward => {
                let out = git_cmd(&repo_path, &["merge", "--ff-only", &wt.branch])
                    .map_err(|e| EngineError::Internal(format!("git merge failed: {e}")))?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    return Err(EngineError::Conflict(format!(
                        "Fast-forward merge failed: {stderr}"
                    )));
                }
                git_stdout(&repo_path, &["rev-parse", "HEAD"]).map(|s| s.trim().to_owned())
            }
        };

        let commit_sha = merge_result.map_err(EngineError::Internal)?;

        if cleanup {
            let _ = remove_worktree_with_retries(&repo_path, &wt_path);
            let _ = git_cmd(&repo_path, &["branch", "-D", &wt.branch]);
        }

        let updated = db.set_task_worktree_status(task_id, WorktreeStatus::Merged, cleanup)?;
        let _ = db.add_activity(
            &Actor::User,
            "task.worktree_merged",
            "task",
            task_id.as_str(),
            json!({
                "branch": wt.branch,
                "base_branch": wt.base_branch,
                "commit_sha": commit_sha,
                "cleaned": cleanup,
            }),
        );
        self.publish(
            company_id,
            Event::WorktreeUpdated {
                task_id: task_id.clone(),
                worktree: updated.clone(),
            },
        );
        Ok(WorktreeMergeResult {
            merged: true,
            commit_sha: Some(commit_sha),
            conflicts: Vec::new(),
            worktree: updated,
        })
    }

    /// Pushes the task's branch and opens a PR with `gh` or returns a compare URL (`tasks.worktree_open_pr`).
    pub fn worktree_open_pr(
        &self,
        company_id: &CompanyId,
        task_id: &TaskId,
        title: Option<&str>,
        body: Option<&str>,
        draft: bool,
    ) -> Result<TasksWorktreeOpenPrResult> {
        let db = self.inner.store.company(company_id)?;
        let task = db.get_task(task_id)?;
        let mut wt = db
            .get_task_worktree(task_id)?
            .ok_or_else(|| EngineError::Invalid("This task has no worktree.".into()))?;
        if wt.status != WorktreeStatus::Active {
            return Err(EngineError::Conflict(
                "This worktree is no longer active.".into(),
            ));
        }
        let project = db.get_project(&wt.project_id)?;
        let repo_path = plain_path(PathBuf::from(&project.path));

        git_stdout(&repo_path, &["push", "-u", "origin", &wt.branch]).map_err(|e| {
            EngineError::Invalid(format!(
                "Could not push branch `{}` to origin: {e}",
                wt.branch
            ))
        })?;

        let pr_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("Task #{}: {}", task.number, task.title));
        let pr_body = body.unwrap_or(&task.description);

        // Try `gh pr create` when installed & authenticated.
        let mut gh_args = vec![
            "pr",
            "create",
            "--base",
            &wt.base_branch,
            "--head",
            &wt.branch,
            "--title",
            &pr_title,
            "--body",
            pr_body,
        ];
        if draft {
            gh_args.push("--draft");
        }
        let pr_url = Command::new("gh")
            .current_dir(&repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(&gh_args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| {
                let s = String::from_utf8_lossy(&out.stdout);
                s.lines()
                    .rev()
                    .find(|l| l.starts_with("http://") || l.starts_with("https://"))
                    .map(|l| l.trim().to_owned())
            });

        if let Some(url) = &pr_url {
            wt = db.set_task_worktree_pr_url(task_id, url)?;
            self.publish(
                company_id,
                Event::WorktreeUpdated {
                    task_id: task_id.clone(),
                    worktree: wt.clone(),
                },
            );
        }

        let compare_url = git_stdout(&repo_path, &["remote", "get-url", "origin"])
            .ok()
            .and_then(|remote| compare_url_from_remote(&remote, &wt.base_branch, &wt.branch));

        Ok(TasksWorktreeOpenPrResult {
            branch: wt.branch.clone(),
            pushed: true,
            pr_url,
            compare_url,
            worktree: wt,
        })
    }

    /// Discards a task's worktree (`tasks.worktree_discard`).
    /// With `force == false`, refuses if dirty files or unmerged commits remain, returning their counts.
    pub fn worktree_discard(
        &self,
        company_id: &CompanyId,
        task_id: &TaskId,
        force: bool,
    ) -> Result<TasksWorktreeDiscardResult> {
        let db = self.inner.store.company(company_id)?;
        let wt = db
            .get_task_worktree(task_id)?
            .ok_or_else(|| EngineError::Invalid("This task has no worktree.".into()))?;
        let project = db.get_project(&wt.project_id)?;
        let repo_lock = self.project_git_lock(&project.id);
        let _guard = lock(&repo_lock);

        let repo_path = plain_path(PathBuf::from(&project.path));
        let wt_path = plain_path(PathBuf::from(&wt.path));

        let dirty_files = if wt_path.is_dir() {
            count_dirty_files(&wt_path)
        } else {
            0
        };
        let unmerged_commits = if wt.status == WorktreeStatus::Merged {
            0
        } else {
            count_commits_between(&repo_path, &wt.base_branch, &wt.branch)
        };

        if !force && (dirty_files > 0 || unmerged_commits > 0) {
            return Ok(TasksWorktreeDiscardResult {
                discarded: false,
                dirty_files,
                unmerged_commits,
                worktree: wt,
            });
        }

        if wt_path.exists() {
            remove_worktree_with_retries(&repo_path, &wt_path).map_err(EngineError::Internal)?;
        } else {
            let _ = git_cmd(&repo_path, &["worktree", "prune"]);
        }
        let _ = git_cmd(&repo_path, &["branch", "-D", &wt.branch]);

        let updated = db.set_task_worktree_status(task_id, WorktreeStatus::Discarded, true)?;
        let _ = db.add_activity(
            &Actor::User,
            "task.worktree_discarded",
            "task",
            task_id.as_str(),
            json!({
                "branch": wt.branch,
                "dirty_files": dirty_files,
                "unmerged_commits": unmerged_commits,
                "forced": force,
            }),
        );
        self.publish(
            company_id,
            Event::WorktreeUpdated {
                task_id: task_id.clone(),
                worktree: updated.clone(),
            },
        );
        Ok(TasksWorktreeDiscardResult {
            discarded: true,
            dirty_files,
            unmerged_commits,
            worktree: updated,
        })
    }

    /// Periodic safe retention sweep (`plan/34` §2.5).
    /// Never auto-deletes dirty files or unmerged commits; surfaces a 30-day stale Inbox notice.
    pub(crate) fn sweep_worktrees(&self, now: i64) {
        {
            let mut last = lock(&self.inner.last_worktree_sweep_ms);
            if now.saturating_sub(*last) < SWEEP_INTERVAL_MS {
                return;
            }
            *last = now;
        }
        let companies = match self.inner.store.list_companies() {
            Ok(c) => c,
            Err(_) => return,
        };
        for company in companies {
            let Ok(db) = self.inner.store.company(&company.id) else {
                continue;
            };
            let Ok(candidates) = db.list_uncleaned_closed_worktrees() else {
                continue;
            };
            let mut stale_ids = Vec::new();
            for (wt, closed_at, stale_notified_at) in candidates {
                let age = now.saturating_sub(closed_at);
                if age < CLEANUP_AFTER_MS {
                    continue;
                }
                let Ok(project) = db.get_project(&wt.project_id) else {
                    continue;
                };
                let repo_path = plain_path(PathBuf::from(&project.path));
                let wt_path = plain_path(PathBuf::from(&wt.path));
                let dirty = if wt_path.is_dir() {
                    count_dirty_files(&wt_path)
                } else {
                    0
                };
                let unmerged = if wt.status == WorktreeStatus::Merged {
                    0
                } else {
                    count_commits_between(&repo_path, &wt.base_branch, &wt.branch)
                };

                if dirty == 0 && unmerged == 0 {
                    let repo_lock = self.project_git_lock(&project.id);
                    let _guard = lock(&repo_lock);
                    if remove_worktree_with_retries(&repo_path, &wt_path).is_ok() {
                        let _ = git_cmd(&repo_path, &["branch", "-D", &wt.branch]);
                        let next_status = if wt.status == WorktreeStatus::Merged {
                            WorktreeStatus::Merged
                        } else {
                            WorktreeStatus::Discarded
                        };
                        if let Ok(updated) =
                            db.set_task_worktree_status(&wt.task_id, next_status, true)
                        {
                            self.publish(
                                &company.id,
                                Event::WorktreeUpdated {
                                    task_id: wt.task_id.clone(),
                                    worktree: updated,
                                },
                            );
                        }
                    }
                } else if age >= STALE_NOTICE_AFTER_MS && stale_notified_at.is_none() {
                    stale_ids.push(wt.task_id.clone());
                }
            }

            if !stale_ids.is_empty()
                && let Ok(item) = db.record_stale_worktrees_inbox_notice(stale_ids.len())
            {
                let _ = db.mark_worktrees_stale_notified(&stale_ids);
                self.publish(
                    &company.id,
                    Event::InboxUpdated {
                        item: Box::new(item),
                    },
                );
            }
        }
    }
}

/// Collects conflicting file paths and cleanly resets/aborts the merge so `project.path` is never
/// left with conflict markers.
fn collect_conflicts_and_abort(repo: &Path) -> Vec<String> {
    let conflicts: Vec<String> = git_stdout(repo, &["diff", "--name-only", "--diff-filter=U"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let _ = git_cmd(repo, &["merge", "--abort"]);
    let _ = git_cmd(repo, &["reset", "--merge"]);
    let _ = git_cmd(repo, &["reset", "--hard", "HEAD"]);
    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{TaskKind, TaskPriority, TaskStatus};

    #[test]
    fn branch_name_is_lowercase_ascii_and_bounded() {
        let task = Task {
            id: TaskId::from("ABCDEF1234567890"),
            number: 7,
            title: "Fix Auth Redirect / OAuth 2.0 Flow!!!".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: None,
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            blocked_by: Vec::new(),
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            created_at: 0,
            updated_at: 0,
        };
        assert_eq!(
            branch_name_for_task(&task),
            "zerohead/fix-auth-redirect-oauth-2-0-flow-abcdef12"
        );
    }

    #[test]
    fn compare_url_parses_ssh_and_https_remotes() {
        assert_eq!(
            compare_url_from_remote(
                "git@github.com:Adoms-io/zerohead.git",
                "main",
                "zerohead/fix-1"
            ),
            Some(
                "https://github.com/Adoms-io/zerohead/compare/main...zerohead/fix-1?expand=1"
                    .into()
            )
        );
        assert_eq!(
            compare_url_from_remote("https://gitlab.com/org/repo.git", "main", "zerohead/fix-1"),
            Some("https://gitlab.com/org/repo/-/compare/main...zerohead/fix-1".into())
        );
    }
}
