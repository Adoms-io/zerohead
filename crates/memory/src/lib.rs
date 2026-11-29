use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

const MAX_PAGE_BYTES: usize = 256 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_PAGE_TEMP_ID: AtomicU64 = AtomicU64::new(1);
/// Matches the names `atomic_write_page` gives its temporary files.
const PAGE_TEMP_EXCLUDE: &str = ".*.zerohead-*.tmp\n";

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("git is not installed or could not be started")]
    GitUnavailable,
    #[error("git operation failed: {0}")]
    Git(String),
    #[error("invalid memory page path: {0}")]
    InvalidPath(String),
    #[error("page exceeds the 256 KiB limit")]
    PageTooLarge,
    #[error("memory page not found: {0}")]
    NotFound(String),
    #[error("change not found: {0}")]
    ChangeNotFound(String),
    #[error("proposal not found: {0}")]
    ProposalNotFound(String),
    #[error("undo conflicts with later changes")]
    Conflict,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("this commit cannot be undone")]
    CannotUndo,
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Page {
    pub path: String,
    pub title: String,
    pub content: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageInfo {
    pub path: String,
    pub title: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathAction {
    Added,
    Modified,
    Deleted,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedPath {
    pub path: String,
    pub action: PathAction,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub author_name: String,
    pub author_id: String,
    pub message: String,
    pub changed_at: i64,
    pub paths: Vec<ChangedPath>,
    pub changed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub path: String,
    pub content: String,
    pub author: Author,
    pub message: String,
    pub created_at: i64,
}

pub struct MemoryRepo {
    repo: PathBuf,
    index: PathBuf,
    pending: PathBuf,
    git_program: PathBuf,
    gate: Mutex<()>,
}

impl MemoryRepo {
    /// Opens or initializes a company's memory directory and synchronizes it with git.
    pub fn open(company_dir: &Path) -> Result<Self, MemoryError> {
        Self::open_with_git(company_dir, "git")
    }

    /// Opens or initializes a company's memory directory using an explicit `git` executable path.
    pub fn open_with_git(
        company_dir: &Path,
        git_program: impl Into<PathBuf>,
    ) -> Result<Self, MemoryError> {
        let git_program = git_program.into();
        let company_dir = company_dir.to_path_buf();
        fs::create_dir_all(&company_dir)?;
        let repo = company_dir.join("memory");
        let index = company_dir.join("memory-index.sqlite");
        let pending = company_dir.join("memory-pending");
        fs::create_dir_all(&pending)?;
        if fs::symlink_metadata(&pending)?.file_type().is_symlink() {
            return Err(MemoryError::InvalidPath(
                "memory-pending is a symlink".into(),
            ));
        }
        fs::create_dir_all(&repo)?;
        ensure_repo_root(&repo)?;
        let git_dir = fs::symlink_metadata(repo.join(".git"));
        if matches!(git_dir, Ok(ref metadata) if metadata.file_type().is_symlink() || !metadata.is_dir())
        {
            return Err(MemoryError::InvalidPath(
                "memory .git directory is not a real directory".into(),
            ));
        }
        for folder in ["decisions", "skills", "knowledge", "handoffs"] {
            fs::create_dir_all(repo.join(folder))?;
        }
        if !repo.join(".git").exists() {
            fs::create_dir_all(repo.join(".git"))?;
        }
        init_git_isolation_files(&repo)?;
        if !repo.join(".git/HEAD").exists() {
            git_run(&repo, &git_program, &["init", "-b", "main"], None)?;
            git_run(
                &repo,
                &git_program,
                &[
                    "-c",
                    "user.name=zerohead",
                    "-c",
                    "user.email=zerohead@zerohead.local",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.autocrlf=false",
                    "commit",
                    "--allow-empty",
                    "-m",
                    "Initialize memory",
                ],
                None,
            )?;
        }
        let result = Self {
            repo,
            index,
            pending,
            git_program,
            gate: Mutex::new(()),
        };
        result.init_index()?;
        result.sync_external()?;
        result.reindex_if_stale()?;
        Ok(result)
    }

    /// Path to the company's memory git repository on disk, for server-side logging.
    pub fn repo_path(&self) -> &Path {
        &self.repo
    }

    pub fn read(&self, path: &str) -> Result<Page, MemoryError> {
        let path = validate_path(path)?;
        let _guard = self.lock()?;
        let full = self.repo.join(&path);
        ensure_repo_root(&self.repo)?;
        ensure_no_symlink(&self.repo, &path, &full)?;
        let content = fs::read_to_string(&full).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MemoryError::NotFound(path.clone())
            } else {
                MemoryError::Io(e)
            }
        })?;
        Ok(Page {
            title: title_for(&path, &content),
            path,
            content,
        })
    }

    pub fn list(&self, folder: Option<&str>) -> Result<Vec<PageInfo>, MemoryError> {
        let _guard = self.lock()?;
        ensure_repo_root(&self.repo)?;
        let mut pages = Vec::new();
        let folders: Vec<PathBuf> = match folder {
            Some(f) => {
                let f = f.trim_end_matches('/');
                if !["decisions", "skills", "knowledge", "handoffs"].contains(&f) {
                    return Err(MemoryError::InvalidPath(f.into()));
                }
                vec![self.repo.join(f)]
            }
            None => ["decisions", "skills", "knowledge", "handoffs"]
                .iter()
                .map(|f| self.repo.join(f))
                .collect(),
        };
        for root in folders {
            collect_pages(&self.repo, &root, &mut pages)?;
        }
        pages.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(pages)
    }

    pub fn write(
        &self,
        path: &str,
        content: &str,
        author: &Author,
        message: &str,
    ) -> Result<Change, MemoryError> {
        let path = validate_path(path)?;
        check_size(content)?;
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        let full = self.repo.join(&path);
        ensure_page_parent_no_symlink(&self.repo, &path, &full)?;
        self.sync_external_locked()?;
        if git_output(
            &self.repo,
            &self.git_program,
            &["show", &format!("HEAD:{path}")],
            None,
        )
        .ok()
        .map(|o| o.stdout.as_slice() == content.as_bytes())
        .unwrap_or(false)
        {
            return self.no_change(author, message, &path);
        }
        atomic_write_page(&self.repo, &path, content.as_bytes())?;
        self.commit_paths(author, message, &[path])
    }

    pub fn delete(
        &self,
        path: &str,
        author: &Author,
        message: &str,
    ) -> Result<Change, MemoryError> {
        let path = validate_path(path)?;
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        let full = self.repo.join(&path);
        ensure_no_symlink(&self.repo, &path, &full)?;
        if fs::symlink_metadata(&full).is_err() {
            return Err(MemoryError::NotFound(path));
        }
        self.sync_external_locked()?;
        fs::remove_file(full)?;
        self.commit_paths(author, message, &[path])
    }

    pub fn changes(&self, limit: usize, before: Option<&str>) -> Result<Vec<Change>, MemoryError> {
        let _guard = self.lock()?;
        if let Some(id) = before {
            ensure_commit(&self.repo, &self.git_program, id)?;
            let parents = git_text(
                &self.repo,
                &self.git_program,
                &["rev-list", "--parents", "-n", "1", id],
            )?;
            if parents.split_whitespace().count() < 2 {
                return Ok(Vec::new());
            }
        }
        let mut args = vec![
            "log",
            "--format=%H%x00%an%x00%ae%x00%at%x00%s",
            "--name-status",
            "-z",
        ];
        let before_owned;
        if let Some(id) = before {
            before_owned = format!("{id}^");
            args.push(&before_owned);
        }
        let out = git_output(&self.repo, &self.git_program, &args, None)?;
        parse_log(&self.repo, &self.git_program, &out.stdout, limit)
    }

    pub fn change_diff(&self, change_id: &str) -> Result<String, MemoryError> {
        let _guard = self.lock()?;
        ensure_commit(&self.repo, &self.git_program, change_id)?;
        let out = git_output(
            &self.repo,
            &self.git_program,
            &["show", "--format=", "--no-ext-diff", change_id],
            None,
        )?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn undo(&self, change_id: &str, author: &Author) -> Result<Change, MemoryError> {
        validate_author(author)?;
        let _guard = self.lock()?;
        self.sync_external_locked()?;
        ensure_commit(&self.repo, &self.git_program, change_id)?;
        let parents = git_text(
            &self.repo,
            &self.git_program,
            &["rev-list", "--parents", "-n", "1", change_id],
        )?;
        if parents.split_whitespace().count() != 2 {
            return Err(MemoryError::CannotUndo);
        }
        let original = self.get_change(change_id)?;
        let revert = git_output(
            &self.repo,
            &self.git_program,
            &["revert", "--no-edit", "--no-commit", change_id],
            Some(author),
        );
        if let Err(error) = revert {
            let conflict = self.repo.join(".git/REVERT_HEAD").exists();
            let _ = git_run(&self.repo, &self.git_program, &["revert", "--abort"], None);
            return if conflict {
                Err(MemoryError::Conflict)
            } else {
                Err(error)
            };
        }
        let msg = format!("Undo: {}", original.message);
        match self.commit_all(author, &msg) {
            Ok(change) => Ok(change),
            Err(e) => {
                let _ = git_run(&self.repo, &self.git_program, &["revert", "--abort"], None);
                Err(e)
            }
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, MemoryError> {
        self.search_with_join(query, limit, " AND ")
    }

    fn search_with_join(
        &self,
        query: &str,
        limit: usize,
        joiner: &str,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        let _guard = self.lock()?;
        let mut seen = std::collections::BTreeSet::new();
        let mut words = Vec::new();
        let mut current = String::new();
        for ch in query.chars() {
            if ch.is_alphanumeric() || ch == '_' {
                current.push(ch);
            } else if !current.is_empty() {
                let word = std::mem::take(&mut current);
                if seen.insert(word.to_lowercase()) {
                    words.push(word);
                }
            }
        }
        if !current.is_empty() && seen.insert(current.to_lowercase()) {
            words.push(current);
        }
        words.truncate(64);
        let tokens = words
            .into_iter()
            .map(|word| format!("\"{word}\""))
            .collect::<Vec<_>>()
            .join(joiner);
        if tokens.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare("SELECT path,title,snippet(pages, 2, '[', ']', '…', 12), bm25(pages) FROM pages WHERE pages MATCH ?1 ORDER BY bm25(pages), path LIMIT ?2")?;
        let rows = stmt.query_map(params![tokens, limit as i64], |r| {
            Ok(SearchHit {
                path: r.get(0)?,
                title: r.get(1)?,
                snippet: r.get(2)?,
                score: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn summary_for(&self, text: &str, max_chars: usize) -> Result<String, MemoryError> {
        if max_chars == 0 {
            return Ok(String::new());
        }
        // Task titles and descriptions contain many words that will not all appear in any one
        // page; OR with bm25 ranks pages matching more of the terms first.
        let hits = self.search_with_join(text, 20, " OR ")?;
        let recent = self.recent_decisions(3)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut output = String::new();
        for page in hits
            .into_iter()
            .map(|h| (h.path, h.title, h.snippet))
            .chain(recent)
        {
            if !seen.insert(page.0.clone()) {
                continue;
            }
            let entry = format!("{} ({})\n{}\n\n", page.1, page.0, page.2);
            if output.chars().count() + entry.chars().count() <= max_chars {
                output.push_str(&entry);
            } else if output.is_empty() {
                output.extend(entry.chars().take(max_chars));
            } else {
                break;
            }
        }
        Ok(output)
    }

    pub fn propose(
        &self,
        path: &str,
        content: &str,
        author: &Author,
        message: &str,
    ) -> Result<Proposal, MemoryError> {
        let path = validate_path(path)?;
        check_size(content)?;
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        let proposal = Proposal {
            id: new_id(),
            path,
            content: content.into(),
            author: author.clone(),
            message: message.into(),
            created_at: now_ms(),
        };
        ensure_pending_root(&self.pending)?;
        let target = self.pending.join(format!("{}.json", proposal.id));
        let temp = self.pending.join(format!("{}.tmp", proposal.id));
        let bytes = serde_json::to_vec_pretty(&proposal)?;
        let mut temporary = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        temporary.write_all(&bytes)?;
        temporary.sync_all()?;
        drop(temporary);
        fs::rename(temp, target)?;
        Ok(proposal)
    }
    pub fn proposals(&self) -> Result<Vec<Proposal>, MemoryError> {
        let _guard = self.lock()?;
        ensure_pending_root(&self.pending)?;
        let mut all: Vec<Proposal> = Vec::new();
        for entry in fs::read_dir(&self.pending)? {
            let path = entry?.path();
            if path.extension().and_then(|x| x.to_str()) == Some("json") {
                if fs::symlink_metadata(&path)?.file_type().is_symlink() {
                    continue;
                }
                match fs::read(&path).and_then(|bytes| {
                    serde_json::from_slice::<Proposal>(&bytes).map_err(std::io::Error::other)
                }) {
                    Ok(proposal) => all.push(proposal),
                    Err(_) => {
                        let invalid = path.with_extension("invalid");
                        let _ = fs::rename(path, invalid);
                    }
                }
            }
        }
        all.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        Ok(all)
    }
    pub fn approve(&self, proposal_id: &str, approver: &Author) -> Result<Change, MemoryError> {
        validate_proposal_id(proposal_id)?;
        validate_author(approver)?;
        let _guard = self.lock()?;
        ensure_pending_root(&self.pending)?;
        let path = self.pending.join(format!("{proposal_id}.json"));
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(MemoryError::InvalidPath(
                "proposal file is a symlink".into(),
            ));
        }
        let proposal: Proposal = serde_json::from_slice(&fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MemoryError::ProposalNotFound(proposal_id.into())
            } else {
                MemoryError::Io(e)
            }
        })?)?;
        let proposal_path = validate_path(&proposal.path)?;
        check_size(&proposal.content)?;
        validate_author(&proposal.author)?;
        validate_message(&proposal.message)?;
        self.sync_external_locked()?;
        let file = self.repo.join(&proposal_path);
        ensure_page_parent_no_symlink(&self.repo, &proposal_path, &file)?;
        let previous = git_output(
            &self.repo,
            &self.git_program,
            &["show", &format!("HEAD:{proposal_path}")],
            None,
        )
        .ok()
        .map(|output| output.stdout);
        atomic_write_page(&self.repo, &proposal_path, proposal.content.as_bytes())?;
        let message = format!(
            "{}\n\nApproved by {} ({})",
            proposal.message, approver.name, approver.id
        );
        let change = match self.commit_paths(
            &proposal.author,
            &message,
            std::slice::from_ref(&proposal_path),
        ) {
            Ok(change) => change,
            Err(error) => {
                if let Some(bytes) = previous {
                    let _ = atomic_write_page(&self.repo, &proposal_path, &bytes);
                    let _ = git_run(
                        &self.repo,
                        &self.git_program,
                        &["add", "--", &proposal_path],
                        None,
                    );
                } else {
                    let _ = fs::remove_file(&file);
                    let _ = git_run(
                        &self.repo,
                        &self.git_program,
                        &["reset", "--", &proposal_path],
                        None,
                    );
                }
                return Err(error);
            }
        };
        fs::remove_file(path)?;
        Ok(change)
    }
    pub fn reject(
        &self,
        proposal_id: &str,
        _approver: &Author,
        _reason: &str,
    ) -> Result<(), MemoryError> {
        validate_proposal_id(proposal_id)?;
        let _guard = self.lock()?;
        ensure_pending_root(&self.pending)?;
        let path = self.pending.join(format!("{proposal_id}.json"));
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(MemoryError::InvalidPath(
                "proposal file is a symlink".into(),
            ));
        }
        fs::remove_file(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MemoryError::ProposalNotFound(proposal_id.into())
            } else {
                MemoryError::Io(e)
            }
        })
    }
    pub fn sync_external(&self) -> Result<Option<Change>, MemoryError> {
        let _guard = self.lock()?;
        self.sync_external_locked()
    }
    fn sync_external_locked(&self) -> Result<Option<Change>, MemoryError> {
        let out = git_output(
            &self.repo,
            &self.git_program,
            &["status", "--porcelain", "--untracked-files=all"],
            None,
        )?;
        if out.stdout.is_empty() {
            return Ok(None);
        }
        let author = Author {
            name: "user".into(),
            id: "user".into(),
        };
        let change = self.commit_all(&author, "Edited outside zerohead")?;
        Ok(Some(change))
    }
    pub fn reindex(&self) -> Result<(), MemoryError> {
        let _guard = self.lock()?;
        self.reindex_locked()
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, ()>, MemoryError> {
        self.gate
            .lock()
            .map_err(|_| MemoryError::Git("memory repository lock poisoned".into()))
    }
    fn init_index(&self) -> Result<(), MemoryError> {
        let c = Connection::open(&self.index)?;
        c.execute_batch("CREATE VIRTUAL TABLE IF NOT EXISTS pages USING fts5(path,title,body, tokenize='unicode61'); CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);")?;
        Ok(())
    }
    fn reindex_if_stale(&self) -> Result<(), MemoryError> {
        let conn = Connection::open(&self.index)?;
        let saved: Option<String> = conn
            .query_row("SELECT value FROM metadata WHERE key='head'", [], |r| {
                r.get(0)
            })
            .optional()?;
        drop(conn);
        let head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        if saved.as_deref() != Some(head.trim()) {
            self.reindex_locked()?;
        }
        Ok(())
    }
    fn reindex_locked(&self) -> Result<(), MemoryError> {
        ensure_repo_root(&self.repo)?;
        let mut conn = Connection::open(&self.index)?;
        let transaction = conn.transaction()?;
        transaction.execute("DELETE FROM pages", [])?;
        let mut pages = Vec::new();
        for folder in ["decisions", "skills", "knowledge", "handoffs"] {
            collect_pages(&self.repo, &self.repo.join(folder), &mut pages)?;
        }
        for p in pages {
            let content = fs::read_to_string(self.repo.join(&p.path))?;
            transaction.execute(
                "INSERT INTO pages(path,title,body) VALUES(?1,?2,?3)",
                params![p.path, p.title, content],
            )?;
        }
        let head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        transaction.execute(
            "INSERT OR REPLACE INTO metadata(key,value) VALUES('head',?1)",
            [head.trim()],
        )?;
        transaction.commit()?;
        Ok(())
    }
    fn commit_paths(
        &self,
        author: &Author,
        message: &str,
        paths: &[String],
    ) -> Result<Change, MemoryError> {
        let mut add = vec!["add", "--"];
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        add.extend(refs);
        git_run(&self.repo, &self.git_program, &add, None).map_err(|e| {
            wrap_git_error(
                &format!(
                    "stage paths (git_dir_exists={})",
                    self.repo.join(".git").exists()
                ),
                e,
            )
        })?;
        self.commit_selected(author, message, paths)
    }
    fn commit_all(&self, author: &Author, message: &str) -> Result<Change, MemoryError> {
        let status = git_output(
            &self.repo,
            &self.git_program,
            &["status", "--porcelain"],
            None,
        )?;
        if status.stdout.is_empty() {
            return self.no_change(author, message, "");
        };
        let subject = message.lines().next().unwrap_or("Memory update");
        let body = message.lines().skip(1).collect::<Vec<_>>().join("\n");
        let full = if body.trim().is_empty() {
            format!("{subject}\n\nZerohead-Author-Id: {}", author.id)
        } else {
            format!("{subject}\n\n{body}\n\nZerohead-Author-Id: {}", author.id)
        };
        let author_email = email_for(&author.id);
        git_run(&self.repo, &self.git_program, &["add", "-A", "--"], None)
            .map_err(|e| wrap_git_error("stage all", e))?;
        let env = vec![
            ("GIT_AUTHOR_NAME", author.name.as_str()),
            ("GIT_AUTHOR_EMAIL", author_email.as_str()),
            ("GIT_COMMITTER_NAME", author.name.as_str()),
            ("GIT_COMMITTER_EMAIL", author_email.as_str()),
        ];
        git_run(
            &self.repo,
            &self.git_program,
            &["commit", "--no-verify", "-m", &full],
            Some((&env, author)),
        )
        .map_err(|e| wrap_git_error("commit", e))?;
        self.reindex_locked()?;
        let id = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        self.get_change(id.trim())
    }
    fn commit_selected(
        &self,
        author: &Author,
        message: &str,
        paths: &[String],
    ) -> Result<Change, MemoryError> {
        let status = git_output(
            &self.repo,
            &self.git_program,
            &["status", "--porcelain"],
            None,
        )?;
        if status.stdout.is_empty() {
            return self.no_change(author, message, "");
        }
        let subject = message.lines().next().unwrap_or("Memory update");
        let body = message.lines().skip(1).collect::<Vec<_>>().join("\n");
        let full = if body.trim().is_empty() {
            format!("{subject}\n\nZerohead-Author-Id: {}", author.id)
        } else {
            format!("{subject}\n\n{body}\n\nZerohead-Author-Id: {}", author.id)
        };
        let author_email = email_for(&author.id);
        let env = [
            ("GIT_AUTHOR_NAME", author.name.as_str()),
            ("GIT_AUTHOR_EMAIL", author_email.as_str()),
            ("GIT_COMMITTER_NAME", author.name.as_str()),
            ("GIT_COMMITTER_EMAIL", author_email.as_str()),
        ];
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let mut args = vec!["commit", "--no-verify", "--only", "-m", &full, "--"];
        args.extend(refs);
        git_run(&self.repo, &self.git_program, &args, Some((&env, author)))
            .map_err(|e| wrap_git_error("commit", e))?;
        self.reindex_locked()?;
        let id = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        self.get_change(id.trim())
    }
    fn no_change(&self, a: &Author, m: &str, path: &str) -> Result<Change, MemoryError> {
        let head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        Ok(Change {
            id: head.trim().into(),
            author_name: a.name.clone(),
            author_id: a.id.clone(),
            message: m.into(),
            changed_at: now_ms(),
            paths: if path.is_empty() {
                vec![]
            } else {
                vec![ChangedPath {
                    path: path.into(),
                    action: PathAction::Modified,
                }]
            },
            changed: false,
        })
    }
    fn get_change(&self, id: &str) -> Result<Change, MemoryError> {
        let out = git_output(
            &self.repo,
            &self.git_program,
            &[
                "log",
                "-1",
                "--format=%H%x00%an%x00%ae%x00%at%x00%s",
                "--name-status",
                "-z",
                id,
            ],
            None,
        )?;
        parse_log(&self.repo, &self.git_program, &out.stdout, 1)?
            .into_iter()
            .next()
            .ok_or_else(|| MemoryError::ChangeNotFound(id.into()))
    }
    fn recent_decisions(&self, n: usize) -> Result<Vec<(String, String, String)>, MemoryError> {
        let output = git_output(
            &self.repo,
            &self.git_program,
            &["log", "-z", "--format=", "--name-only", "--", "decisions/"],
            None,
        )?;
        let paths = String::from_utf8_lossy(&output.stdout);
        let mut seen = std::collections::BTreeSet::new();
        let mut result = Vec::new();
        for p in paths
            .split('\0')
            .map(str::trim)
            .filter(|p| p.ends_with(".md"))
        {
            if !seen.insert(p.to_string()) {
                continue;
            }
            if let Ok(page) = self.read(p) {
                result.push((page.path, page.title, excerpt(&page.content)));
                if result.len() >= n {
                    break;
                }
            }
        }
        Ok(result)
    }
}

fn wrap_git_error(context: &str, error: MemoryError) -> MemoryError {
    match error {
        MemoryError::Git(detail) => MemoryError::Git(format!("{context}: {detail}")),
        other => other,
    }
}

fn redact_repo_path(repo: &Path, text: &str) -> String {
    let raw = repo.to_string_lossy();
    let mut out = if raw.is_empty() {
        text.to_owned()
    } else {
        text.replace(raw.as_ref(), "<memory>")
    };
    let slash = raw.replace('\\', "/");
    if !slash.is_empty() && slash != raw {
        out = out.replace(&slash, "<memory>");
    }
    out
}

fn git_output(
    repo: &Path,
    git_program: &Path,
    args: &[&str],
    _author: Option<&Author>,
) -> Result<Output, MemoryError> {
    let mut cmd = git_command(repo, git_program, args);
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            MemoryError::GitUnavailable
        } else {
            MemoryError::Io(e)
        }
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(MemoryError::Git(redact_repo_path(repo, stderr.trim())));
    }
    Ok(out)
}
fn git_run(
    repo: &Path,
    git_program: &Path,
    args: &[&str],
    extra: Option<(&[(&str, &str)], &Author)>,
) -> Result<(), MemoryError> {
    let mut cmd = git_command(repo, git_program, args);
    if let Some((env, _)) = extra {
        for (k, v) in env {
            cmd.env(k, v);
        }
    }
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            MemoryError::GitUnavailable
        } else {
            MemoryError::Io(e)
        }
    })?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(MemoryError::Git(redact_repo_path(repo, stderr.trim())))
    }
}
fn git_command(repo: &Path, git_program: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(git_program);
    cmd.env_clear();
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name == "GIT_EXEC_PATH" || !name.starts_with("GIT_") {
            cmd.env(key, value);
        }
    }
    cmd.arg("-C")
        .arg(repo)
        .args([
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.quotepath=false",
            "-c",
            "core.hooksPath=.git/zerohead-hooks",
            "-c",
            "core.excludesFile=",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("LANGUAGE", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join(".git/zerohead-empty-config"));
    cmd
}
fn init_git_isolation_files(repo: &Path) -> Result<(), MemoryError> {
    fs::write(repo.join(".git/zerohead-empty-config"), [])?;
    fs::create_dir_all(repo.join(".git/zerohead-hooks"))?;
    // A crash between creating a page's temporary file and renaming it leaves the
    // temporary file behind. Git must never commit one as an outside edit.
    fs::create_dir_all(repo.join(".git/info"))?;
    fs::write(repo.join(".git/info/exclude"), PAGE_TEMP_EXCLUDE)?;
    Ok(())
}
fn git_text(repo: &Path, git_program: &Path, args: &[&str]) -> Result<String, MemoryError> {
    Ok(String::from_utf8_lossy(&git_output(repo, git_program, args, None)?.stdout).into_owned())
}
/// Validates a memory page path and returns the exact path string the memory crate will operate on.
pub fn validate_path(path: &str) -> Result<String, MemoryError> {
    let fail = || MemoryError::InvalidPath(path.into());
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || !path.ends_with(".md") {
        return Err(fail());
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() < 2 || !["decisions", "skills", "knowledge", "handoffs"].contains(&parts[0]) {
        return Err(fail());
    }
    for p in &parts {
        if p.is_empty()
            || *p == "."
            || *p == ".."
            || p.starts_with('.')
            || p.ends_with(['.', ' '])
            || p.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c))
            || is_reserved_device(p)
        {
            return Err(fail());
        }
    }
    let p = Path::new(path);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(fail());
    }
    Ok(path.into())
}
fn is_reserved_device(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(['.', ' '])
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}
fn ensure_no_symlink(repo: &Path, path: &str, full: &Path) -> Result<(), MemoryError> {
    ensure_repo_root(repo)?;
    let relative = full
        .strip_prefix(repo)
        .map_err(|_| MemoryError::InvalidPath(path.into()))?;
    let mut current = repo.to_path_buf();
    for component in relative.components() {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(MemoryError::InvalidPath(path.into()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(MemoryError::Io(e)),
        }
    }
    Ok(())
}
fn ensure_page_parent_no_symlink(repo: &Path, path: &str, full: &Path) -> Result<(), MemoryError> {
    ensure_repo_root(repo)?;
    let relative = full
        .strip_prefix(repo)
        .map_err(|_| MemoryError::InvalidPath(path.into()))?;
    let mut parent = repo.to_path_buf();
    for component in relative.parent().into_iter().flat_map(Path::components) {
        parent.push(component.as_os_str());
        match fs::symlink_metadata(&parent) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(MemoryError::InvalidPath(path.into()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(MemoryError::Io(e)),
        }
    }
    Ok(())
}
fn atomic_write_page(repo: &Path, path: &str, bytes: &[u8]) -> Result<(), MemoryError> {
    let full = repo.join(path);
    let parent = full
        .parent()
        .ok_or_else(|| MemoryError::InvalidPath(path.into()))?;
    fs::create_dir_all(parent)?;
    ensure_page_parent_no_symlink(repo, path, &full)?;

    let file_name = full
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| MemoryError::InvalidPath(path.into()))?;
    let mut temporary_path = None;
    let mut temporary = None;
    for _ in 0..128 {
        let id = NEXT_PAGE_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.zerohead-{}-{id}.tmp",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary_path = Some(candidate);
                temporary = Some(file);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    let temporary_path = temporary_path.ok_or_else(|| {
        MemoryError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create a unique page temporary file",
        ))
    })?;
    let result = (|| {
        let mut file = temporary.expect("temporary file is set with its path");
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);

        // Recheck the containing directories and inspect the destination immediately
        // before rename. Rename replaces a leaf symlink or hard link without following it.
        ensure_page_parent_no_symlink(repo, path, &full)?;
        match fs::symlink_metadata(&full) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                return Err(MemoryError::InvalidPath(path.into()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs::rename(&temporary_path, &full)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}
fn ensure_repo_root(repo: &Path) -> Result<(), MemoryError> {
    if fs::symlink_metadata(repo)?.file_type().is_symlink() {
        return Err(MemoryError::InvalidPath("memory root is a symlink".into()));
    }
    Ok(())
}
fn ensure_pending_root(pending: &Path) -> Result<(), MemoryError> {
    if fs::symlink_metadata(pending)?.file_type().is_symlink() {
        return Err(MemoryError::InvalidPath(
            "memory-pending is a symlink".into(),
        ));
    }
    Ok(())
}
fn validate_proposal_id(id: &str) -> Result<(), MemoryError> {
    let mut parts = id.strip_prefix("proposal-").unwrap_or("").split('-');
    if parts
        .next()
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none()
    {
        Ok(())
    } else {
        Err(MemoryError::InvalidInput("invalid proposal id".into()))
    }
}
fn validate_author(author: &Author) -> Result<(), MemoryError> {
    if author.name.chars().any(char::is_control)
        || author.id.chars().any(char::is_control)
        || author.name.contains('\0')
        || author.id.contains('\0')
    {
        Err(MemoryError::InvalidInput(
            "author fields contain control characters".into(),
        ))
    } else {
        Ok(())
    }
}
fn validate_message(message: &str) -> Result<(), MemoryError> {
    if message.contains('\0') {
        Err(MemoryError::InvalidInput("message contains NUL".into()))
    } else {
        Ok(())
    }
}
fn check_size(content: &str) -> Result<(), MemoryError> {
    if content.len() > MAX_PAGE_BYTES {
        Err(MemoryError::PageTooLarge)
    } else {
        Ok(())
    }
}
fn title_for(path: &str, content: &str) -> String {
    content
        .lines()
        .find_map(|l| {
            l.strip_prefix("# ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
                .to_string()
        })
}
fn collect_pages(repo: &Path, dir: &Path, out: &mut Vec<PageInfo>) -> Result<(), MemoryError> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) if !meta.file_type().is_symlink() => meta,
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_dir() {
        return Ok(());
    }
    for e in fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        if p.file_name().and_then(|s| s.to_str()) == Some(".git") {
            continue;
        }
        let metadata = fs::symlink_metadata(&p)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_pages(repo, &p, out)?
        } else if p.extension().and_then(|s| s.to_str()) == Some("md") {
            let rel = p
                .strip_prefix(repo)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let body = fs::read_to_string(&p)?;
            out.push(PageInfo {
                title: title_for(&rel, &body),
                path: rel,
            });
        }
    }
    Ok(())
}
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn new_id() -> String {
    format!(
        "proposal-{}-{}",
        now_ms(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}
fn email_for(id: &str) -> String {
    let mut safe = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    while safe.contains("--") {
        safe = safe.replace("--", "-")
    }
    format!("{}@zerohead.local", safe.trim_matches('-'))
}
fn excerpt(s: &str) -> String {
    let compact = s.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(240).collect()
}
fn ensure_commit(repo: &Path, git_program: &Path, id: &str) -> Result<(), MemoryError> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(MemoryError::ChangeNotFound(id.into()));
    }
    git_output(
        repo,
        git_program,
        &["cat-file", "-e", &format!("{id}^{{commit}}")],
        None,
    )
    .map_err(|error| match error {
        MemoryError::GitUnavailable => MemoryError::GitUnavailable,
        _ => MemoryError::ChangeNotFound(id.into()),
    })?;
    Ok(())
}
fn parse_log(
    repo: &Path,
    git_program: &Path,
    data: &[u8],
    limit: usize,
) -> Result<Vec<Change>, MemoryError> {
    let text = String::from_utf8_lossy(data);
    let mut changes = Vec::new();
    let fields: Vec<&str> = text.split('\0').filter(|s| !s.is_empty()).collect();
    let mut i = 0;
    while i + 4 < fields.len() && changes.len() < limit {
        let id = fields[i];
        if !id.chars().all(|c| c.is_ascii_hexdigit()) {
            i += 1;
            continue;
        }
        let name = fields[i + 1].to_string();
        let email = fields[i + 2];
        let ts = fields[i + 3].parse::<i64>().unwrap_or(0) * 1000;
        let message = fields[i + 4].trim().to_string();
        i += 5;
        let mut paths = Vec::new();
        while i < fields.len() && fields[i].len() != 40 && fields[i].len() != 64 {
            let status = fields[i].trim();
            if !matches!(
                status.chars().next(),
                Some('A' | 'M' | 'D' | 'R' | 'C' | 'T' | 'U')
            ) {
                break;
            }
            i += 1;
            if i >= fields.len() {
                break;
            }
            let first_path = fields[i].to_string();
            i += 1;
            match status.chars().next().unwrap_or('M') {
                'A' => paths.push(ChangedPath {
                    path: first_path,
                    action: PathAction::Added,
                }),
                'D' => paths.push(ChangedPath {
                    path: first_path,
                    action: PathAction::Deleted,
                }),
                'R' | 'C' if i < fields.len() => {
                    let second_path = fields[i].to_string();
                    i += 1;
                    paths.push(ChangedPath {
                        path: first_path,
                        action: PathAction::Deleted,
                    });
                    paths.push(ChangedPath {
                        path: second_path,
                        action: PathAction::Added,
                    });
                }
                _ => paths.push(ChangedPath {
                    path: first_path,
                    action: PathAction::Modified,
                }),
            }
        }
        let aid = git_id_from_email(email);
        if !paths.is_empty() {
            changes.push(Change {
                id: id.into(),
                author_name: name,
                author_id: author_id_from_commit(repo, git_program, id).unwrap_or(aid),
                message,
                changed_at: ts,
                paths,
                changed: true,
            });
        }
    }
    Ok(changes)
}
fn git_id_from_email(email: &str) -> String {
    let s = email.strip_suffix("@zerohead.local").unwrap_or(email);
    if s == "user" {
        return "user".into();
    }
    if s.starts_with("agent-") {
        format!("agent:{}", s.trim_start_matches("agent-").replace('-', ""))
    } else {
        s.into()
    }
}

fn author_id_from_commit(repo: &Path, git_program: &Path, id: &str) -> Option<String> {
    let text = git_text(repo, git_program, &["show", "-s", "--format=%B", id]).ok()?;
    text.lines().rev().find_map(|line| {
        line.strip_prefix("Zerohead-Author-Id: ")
            .map(str::to_string)
    })
}

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn git_command_clears_inherited_git_environment_and_sets_isolation_flags() {
        let command = git_command(Path::new("memory"), Path::new("git"), &["status"]);
        let envs: Vec<_> = command.get_envs().collect();
        assert!(
            envs.iter()
                .filter(|(key, _)| key.to_string_lossy().starts_with("GIT_"))
                .all(|(key, _)| [
                    "GIT_TERMINAL_PROMPT",
                    "GIT_CONFIG_NOSYSTEM",
                    "GIT_CONFIG_GLOBAL"
                ]
                .contains(&key.to_string_lossy().as_ref()))
        );
        for required in [
            "GIT_TERMINAL_PROMPT",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_CONFIG_GLOBAL",
        ] {
            let value = envs
                .iter()
                .find(|(key, _)| *key == std::ffi::OsStr::new(required))
                .and_then(|(_, value)| *value)
                .unwrap_or_else(|| panic!("{required} is not set"));
            assert!(value != std::ffi::OsStr::new(""), "{required}");
        }
        let args: Vec<_> = command
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        for flag in [
            "core.autocrlf=false",
            "core.quotepath=false",
            "core.hooksPath=.git/zerohead-hooks",
            "core.excludesFile=",
            "commit.gpgsign=false",
            "tag.gpgsign=false",
        ] {
            assert!(args.iter().any(|a| a == flag), "{flag}");
        }
        assert!(args.contains(&"status".into()));
    }

    #[test]
    fn git_command_builder_sets_c_locale() {
        let command = git_command(Path::new("memory"), Path::new("git"), &["status"]);
        let envs: Vec<_> = command.get_envs().collect();
        for name in ["LC_ALL", "LANGUAGE"] {
            let value = envs
                .iter()
                .find(|(key, _)| *key == std::ffi::OsStr::new(name))
                .and_then(|(_, value)| *value);
            assert_eq!(value, Some(std::ffi::OsStr::new("C")), "{name}");
        }
    }
}
