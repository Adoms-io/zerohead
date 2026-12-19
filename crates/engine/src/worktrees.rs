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
    let alnum: Vec<char> = task
        .id
        .as_str()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    // Use the trailing random hex characters of UUIDv7 (not the timestamp prefix) so two tasks
    // created within the same minute never collide.
    let short_id: String = if alnum.len() > 8 {
        alnum[alnum.len() - 8..].iter().collect()
    } else {
        alnum.into_iter().collect()
    };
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

fn count_dirty_files(dir: &Path) -> std::result::Result<u32, String> {
    let out = git_stdout(dir, &["status", "--porcelain"])?;
    Ok(out.lines().filter(|l| !l.trim().is_empty()).count() as u32)
}

fn count_commits_between(repo: &Path, from: &str, to: &str) -> std::result::Result<u32, String> {
    let range = format!("{from}..{to}");
    let out = git_stdout(repo, &["rev-list", "--count", &range])?;
    out.trim()
        .parse::<u32>()
        .map_err(|e| format!("could not parse commit count for `{range}`: {e}"))
}

/// Validates a git branch name (rejects leading `-`, control chars, and invalid ref formats).
pub fn validate_branch_name(repo: Option<&Path>, branch: &str) -> std::result::Result<(), String> {
    let trimmed = branch.trim();
    if trimmed.is_empty() {
        return Err("Branch name must not be empty.".into());
    }
    if trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        || trimmed.contains("..")
        || trimmed.contains("@{")
        || trimmed.ends_with(".lock")
        || trimmed.ends_with('/')
        || trimmed.starts_with('/')
    {
        return Err(format!("Invalid git branch name `{trimmed}`."));
    }
    if let Some(repo_path) = repo {
        git_stdout(repo_path, &["check-ref-format", "--branch", trimmed])
            .map_err(|e| format!("Invalid git branch name `{trimmed}`: {e}"))?;
    }
    Ok(())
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

fn encode_url_branch(branch: &str) -> String {
    let mut out = String::with_capacity(branch.len());
    for byte in branch.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Computes a browser-openable compare URL from a GitHub/GitLab/Bitbucket remote URL,
/// stripping any embedded credentials (`user:pass@`) and SSH port numbers.
pub fn compare_url_from_remote(remote_url: &str, base: &str, branch: &str) -> Option<String> {
    let trimmed = remote_url.trim().trim_end_matches(".git");
    let https = if let Some(rest) = trimmed.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{}", path.trim_start_matches('/'))
    } else if let Some(scheme_rest) = trimmed
        .strip_prefix("https://")
        .map(|r| ("https", r))
        .or_else(|| trimmed.strip_prefix("http://").map(|r| ("http", r)))
    {
        let (scheme, rest) = scheme_rest;
        let (authority, path) = rest.split_once('/')?;
        // Strip any embedded `user:pass@` credentials from the authority.
        let host = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        if host.is_empty() {
            return None;
        }
        format!("{scheme}://{host}/{path}")
    } else {
        let rest = trimmed.strip_prefix("ssh://")?;
        let (authority, path) = rest.split_once('/')?;
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        let host = host_port
            .split_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port);
        if host.is_empty() {
            return None;
        }
        format!("https://{host}/{path}")
    };
    let enc_base = encode_url_branch(base);
    let enc_branch = encode_url_branch(branch);
    if https.contains("gitlab.") {
        Some(format!("{https}/-/compare/{enc_base}...{enc_branch}"))
    } else {
        Some(format!(
            "{https}/compare/{enc_base}...{enc_branch}?expand=1"
        ))
    }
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

        validate_branch_name(Some(&repo_path), &base_branch).map_err(EngineError::Invalid)?;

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
            // Fail closed: never wipe an existing worktree directory that still has dirty files
            // or whose git status cannot be inspected.
            if wt_dir.is_dir() {
                let dirty = count_dirty_files(&wt_dir).map_err(|e| {
                    EngineError::Conflict(format!(
                        "Existing worktree directory at {} could not be verified clean: {e}",
                        wt_dir.display()
                    ))
                })?;
                if dirty > 0 {
                    return Err(EngineError::Conflict(format!(
                        "Existing worktree directory at {} has {dirty} uncommitted file(s); refusing to remove it.",
                        wt_dir.display()
                    )));
                }
            }
            remove_worktree_with_retries(&repo_path, &wt_dir).map_err(EngineError::Internal)?;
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

        let ahead = count_commits_between(&repo_path, &wt.base_branch, &wt.branch).unwrap_or(0);
        let behind = count_commits_between(&repo_path, &wt.branch, &wt.base_branch).unwrap_or(0);
        let dirty_count = count_dirty_files(&wt_path).unwrap_or(0);

        // Collect changed files against base_commit using -z and core.quotePath=false so
        // renamed and special-character paths parse accurately.
        let mut files: Vec<WorktreeFileDiff> = Vec::new();
        let mut files_truncated = false;

        let numstat = git_stdout(
            &wt_path,
            &[
                "-c",
                "core.quotePath=false",
                "diff",
                "--numstat",
                "-z",
                &wt.base_commit,
            ],
        )
        .unwrap_or_default();
        let name_status = git_stdout(
            &wt_path,
            &[
                "-c",
                "core.quotePath=false",
                "diff",
                "--name-status",
                "-z",
                &wt.base_commit,
            ],
        )
        .unwrap_or_default();

        let mut status_map = std::collections::HashMap::new();
        let mut ns_iter = name_status.split('\0');
        while let Some(code) = ns_iter.next() {
            if code.is_empty() {
                continue;
            }
            let status = match code.chars().next() {
                Some('A') => WorktreeFileStatus::Added,
                Some('D') => WorktreeFileStatus::Deleted,
                Some('R') => WorktreeFileStatus::Renamed,
                _ => WorktreeFileStatus::Modified,
            };
            if matches!(status, WorktreeFileStatus::Renamed) {
                let _old = ns_iter.next();
                if let Some(new_path) = ns_iter.next() {
                    status_map.insert(new_path.to_owned(), status);
                }
            } else if let Some(p) = ns_iter.next() {
                status_map.insert(p.to_owned(), status);
            }
        }

        let mut num_iter = numstat.split('\0');
        while let Some(entry) = num_iter.next() {
            if entry.is_empty() {
                continue;
            }
            if files.len() >= MAX_DIFF_FILES {
                files_truncated = true;
                break;
            }
            let parts: Vec<&str> = entry.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            let binary = parts[0] == "-" || parts[1] == "-";
            let insertions = parts[0].parse::<u32>().unwrap_or(0);
            let deletions = parts[1].parse::<u32>().unwrap_or(0);
            // In `-z --numstat`, a rename has an empty third field followed by NUL old NUL new.
            let path = if parts[2].is_empty() {
                let _old = num_iter.next();
                match num_iter.next() {
                    Some(new_path) => new_path.to_owned(),
                    None => continue,
                }
            } else {
                parts[2].to_owned()
            };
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

        // Add untracked files using -z.
        let untracked = git_stdout(
            &wt_path,
            &[
                "-c",
                "core.quotePath=false",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
            ],
        )
        .unwrap_or_default();
        for p in untracked.split('\0') {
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

        // Reject path traversal, prefixes (Windows drive letters), and NUL bytes.
        if file_path.is_empty()
            || file_path.contains('\0')
            || Path::new(file_path).components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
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

        // Possibly an untracked file: refuse symlinks, verify canonical containment, and stream
        // at most MAX_PATCH_BYTES + 1 bytes so huge files cannot exhaust memory.
        let full = wt_path.join(file_path);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(EngineError::Invalid(
                        "Symlinks cannot be read from a worktree diff.".into(),
                    ));
                }
                if !meta.is_file() {
                    return Ok(TasksWorktreeFileDiffResult {
                        path: file_path.to_owned(),
                        patch: String::new(),
                        binary: false,
                        truncated: false,
                    });
                }
                let canon_wt = std::fs::canonicalize(&wt_path)?;
                let canon_full = std::fs::canonicalize(&full)?;
                if !canon_full.starts_with(&canon_wt) {
                    return Err(EngineError::Invalid("Invalid file path.".into()));
                }
                use std::io::Read as _;
                let file = std::fs::File::open(&canon_full)?;
                let mut bytes = Vec::new();
                file.take((MAX_PATCH_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                let read_truncated = bytes.len() > MAX_PATCH_BYTES;
                if read_truncated {
                    bytes.truncate(MAX_PATCH_BYTES);
                }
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
                let (mut patch, patch_truncated) = truncate_patch(synthetic);
                if read_truncated && !patch_truncated {
                    patch.push_str("\n…[file truncated at 512 KiB]\n");
                }
                return Ok(TasksWorktreeFileDiffResult {
                    path: file_path.to_owned(),
                    patch,
                    binary: false,
                    truncated: read_truncated || patch_truncated,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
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
        if task.checkout_run_id.is_some() {
            return Err(EngineError::Conflict(
                "Cannot merge while a run is active on this task.".into(),
            ));
        }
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

        // Pre-flight 1: task worktree must be clean (fail-closed).
        let wt_dirty = count_dirty_files(&wt_path).map_err(|e| {
            EngineError::Conflict(format!("Cannot verify task worktree cleanliness: {e}"))
        })?;
        if wt_dirty > 0 {
            return Err(EngineError::Conflict(format!(
                "Cannot merge: the task worktree has {wt_dirty} uncommitted file(s). Commit or discard them first."
            )));
        }

        // Pre-flight 2: main checkout must be clean and on base_branch (fail-closed).
        let main_dirty = count_dirty_files(&repo_path).map_err(|e| {
            EngineError::Conflict(format!("Cannot verify main checkout cleanliness: {e}"))
        })?;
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

        let ahead =
            count_commits_between(&repo_path, &wt.base_branch, &wt.branch).map_err(|e| {
                EngineError::Conflict(format!(
                    "Cannot determine commits ahead of base branch: {e}"
                ))
            })?;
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
                match git_commit_with_fallback_author(&repo_path, msg) {
                    Ok(sha) => Ok(sha),
                    Err(e) => {
                        let _ = collect_conflicts_and_abort(&repo_path);
                        Err(e)
                    }
                }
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
                match git_commit_with_fallback_author(&repo_path, msg) {
                    Ok(sha) => Ok(sha),
                    Err(e) => {
                        let _ = collect_conflicts_and_abort(&repo_path);
                        Err(e)
                    }
                }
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

        let cleaned = if cleanup {
            if remove_worktree_with_retries(&repo_path, &wt_path).is_ok() {
                let _ = git_cmd(&repo_path, &["branch", "-D", &wt.branch]);
                true
            } else {
                false
            }
        } else {
            false
        };

        let updated = db.set_task_worktree_status(task_id, WorktreeStatus::Merged, cleaned)?;
        let _ = db.add_activity(
            &Actor::User,
            "task.worktree_merged",
            "task",
            task_id.as_str(),
            json!({
                "branch": wt.branch,
                "base_branch": wt.base_branch,
                "commit_sha": commit_sha,
                "cleaned": cleaned,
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
        let repo_lock = self.project_git_lock(&project.id);
        let _guard = lock(&repo_lock);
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

        // Try `gh pr create` non-interactively when installed & authenticated.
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
            .env("GH_PROMPT_DISABLED", "1")
            .stdin(std::process::Stdio::null())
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
        let task = db.get_task(task_id)?;
        if task.checkout_run_id.is_some() {
            return Err(EngineError::Conflict(
                "Cannot discard while a run is active on this task.".into(),
            ));
        }
        let wt = db
            .get_task_worktree(task_id)?
            .ok_or_else(|| EngineError::Invalid("This task has no worktree.".into()))?;
        let project = db.get_project(&wt.project_id)?;
        let repo_lock = self.project_git_lock(&project.id);
        let _guard = lock(&repo_lock);

        let repo_path = plain_path(PathBuf::from(&project.path));
        let wt_path = plain_path(PathBuf::from(&wt.path));

        let dirty_files = if wt_path.is_dir() {
            match count_dirty_files(&wt_path) {
                Ok(n) => n,
                Err(_) if force => 0,
                Err(e) => {
                    return Err(EngineError::Conflict(format!(
                        "Cannot verify task worktree cleanliness before discarding: {e}"
                    )));
                }
            }
        } else {
            0
        };
        let unmerged_commits = if wt.status == WorktreeStatus::Merged {
            0
        } else {
            match count_commits_between(&repo_path, &wt.base_branch, &wt.branch) {
                Ok(n) => n,
                Err(_) if force => 0,
                Err(e) => {
                    return Err(EngineError::Conflict(format!(
                        "Cannot verify unmerged commits before discarding: {e}"
                    )));
                }
            }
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
    /// Runs off `tick_lock` on an hourly background task. Never auto-deletes dirty files,
    /// unmerged commits, or worktrees whose git status cannot be verified; surfaces a 30-day
    /// stale Inbox notice.
    pub fn sweep_worktrees(&self, now: i64) {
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
                let repo_lock = self.project_git_lock(&project.id);
                let _guard = lock(&repo_lock);
                let repo_path = plain_path(PathBuf::from(&project.path));
                let wt_path = plain_path(PathBuf::from(&wt.path));
                // Fail-closed: if git status or rev-list fails, never auto-delete.
                let Ok(dirty) = (if wt_path.is_dir() {
                    count_dirty_files(&wt_path)
                } else {
                    Ok(0)
                }) else {
                    continue;
                };
                let Ok(unmerged) = (if wt.status == WorktreeStatus::Merged {
                    Ok(0)
                } else {
                    count_commits_between(&repo_path, &wt.base_branch, &wt.branch)
                }) else {
                    continue;
                };

                if dirty == 0 && unmerged == 0 {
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
    // Remove leftover squash commit message if a squash merge conflicted or failed to commit.
    let _ = std::fs::remove_file(repo.join(".git").join("SQUASH_MSG"));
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
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            created_at: 0,
            updated_at: 0,
            invoked_skill_path: None,
            invocation: None,
        };
        assert_eq!(
            branch_name_for_task(&task),
            "zerohead/fix-auth-redirect-oauth-2-0-flow-34567890"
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
        // Strips embedded credentials from HTTPS remotes and handles ssh:// with port.
        assert_eq!(
            compare_url_from_remote(
                "https://ghp_secret:x-oauth-basic@github.com/Adoms-io/zerohead.git",
                "main",
                "zerohead/fix#1"
            ),
            Some(
                "https://github.com/Adoms-io/zerohead/compare/main...zerohead/fix%231?expand=1"
                    .into()
            )
        );
        assert_eq!(
            compare_url_from_remote(
                "ssh://git@github.com:22/Adoms-io/zerohead.git",
                "main",
                "zerohead/fix-2"
            ),
            Some(
                "https://github.com/Adoms-io/zerohead/compare/main...zerohead/fix-2?expand=1"
                    .into()
            )
        );
    }

    #[test]
    fn worktree_file_diff_refuses_symlinks_pointing_outside_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let repo = tmp.path().join("repo");
        let outside = tmp.path().join("secret.txt");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(&outside, "top-secret-contents\n").unwrap();

        let git = |dir: &Path, args: &[&str]| {
            let out = Command::new("git")
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{:?}", args);
        };
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);

        let store = Arc::new(zerohead_store::Store::open(&home).unwrap());
        let engine = Engine::new(store.clone(), crate::EngineConfig::default());
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let project = db
            .create_project_with_options(
                "Repo",
                repo.to_str().unwrap(),
                WorkspaceMode::Worktree,
                Some("main"),
                zerohead_core::SandboxMode::Local,
                None,
            )
            .unwrap();
        let task = db
            .create_task(zerohead_store::NewTask {
                title: "Symlink test".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: Some(project.id.clone()),
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                blocked_by: Vec::new(),
                created_by: Actor::User,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let _wt = engine
            .prepare_task_worktree(&company.id, &project, &task)
            .unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, Path::new(&_wt.path).join("escape.txt")).unwrap();
            let err = engine
                .worktree_file_diff(&company.id, &task.id, "escape.txt")
                .unwrap_err();
            assert!(
                err.to_string().to_lowercase().contains("symlink"),
                "expected symlink refusal, got: {err}"
            );
        }
    }
}
