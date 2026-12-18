use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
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

pub mod frontmatter;
pub mod notes;
pub mod people;
pub mod phonetic;
pub mod skills;
pub mod trigram;

pub use frontmatter::{slugify, split_frontmatter, validate_handle_key};
pub use notes::{
    NoteFrontmatter, NoteMeta, ParsedNote, derive_note_title, format_utc_date, format_utc_iso,
    is_note_path, parse_note_document, parse_utc_iso_ms, render_note_document,
};
pub use people::{
    DEFAULT_MAX_CANDIDATES, ParsedPerson, PersonFrontmatter, PersonMatch, PersonMeta,
    PersonResolution, extract_mentions, is_person_path, parse_person_document, person_slug,
    render_person_document, resolve_mentions, resolve_person,
};
pub use skills::{
    MAX_SKILL_CONNECTOR_CHARS, MAX_SKILL_CONNECTORS, MAX_SKILL_DESCRIPTION_CHARS,
    MAX_SKILL_NAME_CHARS, MAX_SKILL_TRIGGER_CHARS, MAX_SKILL_TRIGGERS, MAX_SKILL_WHEN_TO_USE_CHARS,
    ParsedSkill, SkillAppliesTo, SkillArgument, SkillFrontmatter, SkillMeta,
    is_personal_skill_path, is_reserved_bridge_command, is_reserved_slash_command, is_skill_path,
    parse_skill_document, render_skill_document, skill_slug, skill_team_id,
    substitute_skill_arguments, validate_frontmatter, validate_skill_document,
};

const MAX_PAGE_BYTES: usize = 256 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_PAGE_TEMP_ID: AtomicU64 = AtomicU64::new(1);
/// How often a search picks fresh snippet markers before it gives up on highlighting.
const SNIPPET_MARKER_ATTEMPTS: usize = 3;
const MAX_SNIPPET_PIECE_CHARS: usize = 2_000;
const MAX_SNIPPET_CHARS: usize = 4_000;
/// Matches the names `atomic_write_page` gives its temporary files.
const PAGE_TEMP_EXCLUDE: &str = ".*.zerohead-*.tmp\n";
const INDEX_VERSION: &str = "6";
/// The top folders of a memory. `teams/<team id>/` holds each team's pages (`plan/22` §6).
pub const TOP_FOLDERS: [&str; 7] = [
    "decisions",
    "skills",
    "knowledge",
    "handoffs",
    "teams",
    "notes",
    "people",
];
/// Base revision value meaning "this page must not exist yet".
pub const REVISION_ABSENT: &str = "absent";

/// Computes the short revision token for a page's byte content (16 lowercase hex chars of SHA-256).
pub fn revision_for(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("git is not installed or could not be started")]
    GitUnavailable,
    #[error("git operation failed: {0}")]
    Git(String),
    #[error("invalid memory page path: {0}")]
    InvalidPath(String),
    /// The memory store itself is in a state it cannot be used in (not the caller's input).
    #[error("memory store is unavailable: {0}")]
    Unavailable(String),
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
    #[error("page changed since the given base revision")]
    RevisionConflict,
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
    pub revision: String,
    pub changed_at: Option<i64>,
    pub changed_by: Option<Author>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageInfo {
    pub path: String,
    pub title: String,
    pub changed_at: Option<i64>,
    pub changed_by: Option<Author>,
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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteResult {
    pub change: Change,
    pub revision: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnippetPart {
    pub text: String,
    pub matched: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub path: String,
    pub title: String,
    pub snippet: Vec<SnippetPart>,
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
    /// Revision of the page when the proposal was made, or [`REVISION_ABSENT`]. Approving it
    /// after the page changed is a conflict. `None` for proposals saved before this existed.
    #[serde(default)]
    pub base_revision: Option<String>,
}

pub struct MemoryRepo {
    repo: PathBuf,
    index: PathBuf,
    pending: PathBuf,
    git_program: PathBuf,
    gate: Mutex<()>,
    folders: &'static [&'static str],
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
        Self::open_named(company_dir, "memory", &TOP_FOLDERS, git_program.into())
    }

    /// Install-owned git repository with its rebuildable index outside the working tree.
    pub fn open_personal_skills(data_dir: &Path) -> Result<Self, MemoryError> {
        Self::open_named(data_dir, "skills", &["skills"], "git".into())
    }

    fn open_named(
        parent: &Path,
        name: &str,
        folders: &'static [&'static str],
        git_program: PathBuf,
    ) -> Result<Self, MemoryError> {
        fs::create_dir_all(parent)?;
        let repo = parent.join(name);
        let index = parent.join(format!("{name}-index.sqlite"));
        let pending = parent.join(format!("{name}-pending"));
        fs::create_dir_all(&pending)?;
        if fs::symlink_metadata(&pending)?.file_type().is_symlink() {
            return Err(MemoryError::Unavailable(format!(
                "{name}-pending is a symlink"
            )));
        }
        fs::create_dir_all(&repo)?;
        ensure_repo_root(&repo)?;
        let git_dir = fs::symlink_metadata(repo.join(".git"));
        if matches!(git_dir, Ok(ref metadata) if metadata.file_type().is_symlink() || !metadata.is_dir())
        {
            return Err(MemoryError::Unavailable(
                "memory .git directory is not a real directory".into(),
            ));
        }
        for folder in folders {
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
            folders,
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
        let revision = revision_for(content.as_bytes());
        let (changed_at, changed_by) = self.page_meta_for(&path)?;
        Ok(Page {
            title: title_for(&path, &content),
            path,
            content,
            revision,
            changed_at,
            changed_by,
        })
    }

    pub fn list(&self, folder: Option<&str>) -> Result<Vec<PageInfo>, MemoryError> {
        let _guard = self.lock()?;
        ensure_repo_root(&self.repo)?;
        let mut pages = Vec::new();
        let folders: Vec<PathBuf> = match folder {
            Some(f) => {
                let f = f.trim_end_matches('/');
                if !self.folders.contains(&f) {
                    return Err(MemoryError::InvalidPath(f.into()));
                }
                vec![self.repo.join(f)]
            }
            None => self.folders.iter().map(|f| self.repo.join(f)).collect(),
        };
        for root in folders {
            collect_pages(&self.repo, &root, &mut pages)?;
        }
        let meta = self.all_page_meta()?;
        for page in &mut pages {
            if let Some((changed_at, author)) = meta.get(&page.path) {
                page.changed_at = Some(*changed_at);
                page.changed_by = Some(author.clone());
            }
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
        self.write_checked(path, content, author, message, None)
            .map(|res| res.change)
    }

    pub fn write_checked(
        &self,
        path: &str,
        content: &str,
        author: &Author,
        message: &str,
        base_revision: Option<&str>,
    ) -> Result<WriteResult, MemoryError> {
        let path = validate_path(path)?;
        check_size(content)?;
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        let full = self.repo.join(&path);
        ensure_page_parent_no_symlink(&self.repo, &path, &full)?;
        self.sync_external_locked()?;
        if let Some(expected) = base_revision
            && page_revision(&full, &path)? != expected
        {
            return Err(MemoryError::RevisionConflict);
        }
        let revision = revision_for(content.as_bytes());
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
            return Ok(WriteResult {
                change: self.no_change(author, message, &path)?,
                revision,
            });
        }
        atomic_write_page(&self.repo, &path, content.as_bytes())?;
        let change = self.commit_paths(author, message, &[path])?;
        Ok(WriteResult { change, revision })
    }

    /// Writes multiple memory pages in a single git commit (used by `skills.import`).
    pub fn write_many(
        &self,
        files: &[(String, String)],
        author: &Author,
        message: &str,
    ) -> Result<Change, MemoryError> {
        validate_author(author)?;
        validate_message(message)?;
        if files.is_empty() {
            let _guard = self.lock()?;
            return self.no_change(author, message, "");
        }
        let mut validated = Vec::with_capacity(files.len());
        for (raw_path, content) in files {
            let path = validate_path(raw_path)?;
            check_size(content)?;
            validated.push((path, content.as_str()));
        }
        let _guard = self.lock()?;
        self.sync_external_locked()?;
        self.write_and_commit_batch_locked(&validated, author, message)
    }

    /// Atomically allocates unique `people/<slug>.md` paths (for `new_people`) and a unique
    /// `notes/YYYY-MM-DD-<slug>.md` path under `MemoryRepo`'s lock, merges created people paths
    /// into the note's frontmatter, writes all files, and commits them in a single git commit.
    #[allow(clippy::too_many_arguments)]
    pub fn write_capture(
        &self,
        new_people: &[(PersonFrontmatter, Option<String>)],
        mut note_fm: NoteFrontmatter,
        note_title: &str,
        note_body: &str,
        author: &Author,
        message: &str,
    ) -> Result<CaptureWriteResult, MemoryError> {
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        self.sync_external_locked()?;

        let mut planned_paths: HashSet<String> = HashSet::new();
        let mut to_write: Vec<(String, String)> = Vec::with_capacity(new_people.len() + 1);
        let mut created_people: Vec<String> = Vec::with_capacity(new_people.len());

        for (person_fm, notes) in new_people {
            for key in person_fm.handles.keys() {
                validate_handle_key(key.trim()).map_err(MemoryError::InvalidInput)?;
            }
            let base_slug = slugify(&person_fm.name, 60);
            let path =
                allocate_unique_path(&self.repo, &format!("people/{base_slug}"), &planned_paths)?;
            let content = render_person_document(person_fm, notes.as_deref());
            check_size(&content)?;
            planned_paths.insert(path.clone());
            created_people.push(path.clone());
            to_write.push((path, content));
        }

        for path in &created_people {
            if !note_fm.people.iter().any(|p| p == path) {
                note_fm.people.push(path.clone());
            }
        }

        let date = format_utc_date(note_fm.captured_at);
        let note_slug = slugify(note_title, 60);
        let note_path = allocate_unique_path(
            &self.repo,
            &format!("notes/{date}-{note_slug}"),
            &planned_paths,
        )?;
        let note_content = render_note_document(&note_fm, note_title, note_body);
        check_size(&note_content)?;
        let revision = revision_for(note_content.as_bytes());
        to_write.push((note_path.clone(), note_content));

        let batch: Vec<(String, &str)> = to_write
            .iter()
            .map(|(path, content)| (path.clone(), content.as_str()))
            .collect();
        let change = self.write_and_commit_batch_locked(&batch, author, message)?;
        Ok(CaptureWriteResult {
            note_path,
            revision,
            created_people,
            change,
        })
    }

    /// Reads all indexed note metadata rows directly from `memory-index.sqlite`.
    pub fn list_notes_meta(&self) -> Result<Vec<NoteMeta>, MemoryError> {
        let _guard = self.lock()?;
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare(
            "SELECT path, captured_at, source, people_json, tags_json, audio_duration_s, \
             disambiguation_pending \
             FROM notes_meta ORDER BY captured_at DESC, path",
        )?;
        let rows = stmt.query_map([], |r| {
            let people_raw: String = r.get(3)?;
            let tags_raw: String = r.get(4)?;
            let dur: Option<i64> = r.get(5)?;
            let pending: i64 = r.get(6)?;
            Ok(NoteMeta {
                path: r.get(0)?,
                captured_at: r.get(1)?,
                source: r.get(2)?,
                people: serde_json::from_str(&people_raw).unwrap_or_default(),
                tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
                audio_duration_s: dur.and_then(|d| u32::try_from(d).ok()),
                disambiguation_pending: pending != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Reads all indexed person metadata rows directly from `memory-index.sqlite`.
    pub fn list_people_meta(&self) -> Result<Vec<PersonMeta>, MemoryError> {
        let _guard = self.lock()?;
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare(
            "SELECT path, slug, name, aliases_json, email, phone, role, handles_json \
             FROM people_meta ORDER BY slug, path",
        )?;
        let rows = stmt.query_map([], |r| {
            let aliases_raw: String = r.get(3)?;
            let handles_raw: String = r.get(7)?;
            Ok(PersonMeta {
                path: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                aliases: serde_json::from_str(&aliases_raw).unwrap_or_default(),
                email: r.get(4)?,
                phone: r.get(5)?,
                role: r.get(6)?,
                handles: serde_json::from_str(&handles_raw).unwrap_or_default(),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Indexed timestamps for catalog views without loading any page bodies.
    pub fn page_change_times(&self) -> Result<HashMap<String, i64>, MemoryError> {
        let _guard = self.lock()?;
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare("SELECT path, changed_at FROM page_meta")?;
        Ok(stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Reads all indexed skill metadata rows directly from `memory-index.sqlite`.
    pub fn list_skills_meta(&self) -> Result<Vec<SkillMeta>, MemoryError> {
        let _guard = self.lock()?;
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare(
            "SELECT path, slug, name, description, when_to_use, triggers_json, \
             applies_to_json, required_connectors_json, body_bytes, frontmatter_error, \
             slash, user_invocable, argument_hint, arguments_json, surfaces_json, default_model, default_effort \
             FROM skills_meta ORDER BY path",
        )?;
        let rows = stmt.query_map([], |r| {
            let triggers_raw: String = r.get(5)?;
            let applies_raw: String = r.get(6)?;
            let connectors_raw: String = r.get(7)?;
            Ok(SkillMeta {
                path: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                description: r.get(3)?,
                when_to_use: r.get(4)?,
                triggers: serde_json::from_str(&triggers_raw).unwrap_or_default(),
                applies_to: SkillAppliesTo::from_json_str(&applies_raw),
                required_connectors: serde_json::from_str(&connectors_raw).unwrap_or_default(),
                body_bytes: r.get(8)?,
                frontmatter_error: r.get(9)?,
                slash: r.get(10)?,
                user_invocable: r.get(11)?,
                argument_hint: r.get(12)?,
                arguments: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
                surfaces: serde_json::from_str(&r.get::<_, String>(14)?).unwrap_or_default(),
                default_model: r.get(15)?,
                default_effort: r.get(16)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// FTS5 BM25 search restricted to skill paths (`skills/...` and `teams/*/skills/...`).
    /// Returns `(path, bm25_score)` ordered by best match first (most negative BM25).
    pub fn search_skills(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(String, f64)>, MemoryError> {
        let _guard = self.lock()?;
        let tokens = tokenize_fts_query(query, " OR ");
        if tokens.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = Connection::open(&self.index)?;
        let mut stmt = conn.prepare(
            "SELECT pages.path, bm25(pages) FROM pages \
             INNER JOIN skills_meta ON skills_meta.path = pages.path \
             WHERE pages MATCH ?1 \
             ORDER BY bm25(pages), pages.path LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![tokens, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete(
        &self,
        path: &str,
        author: &Author,
        message: &str,
    ) -> Result<Change, MemoryError> {
        self.delete_checked(path, author, message, None)
    }

    pub fn delete_checked(
        &self,
        path: &str,
        author: &Author,
        message: &str,
        base_revision: Option<&str>,
    ) -> Result<Change, MemoryError> {
        let path = validate_path(path)?;
        validate_author(author)?;
        validate_message(message)?;
        let _guard = self.lock()?;
        let full = self.repo.join(&path);
        ensure_no_symlink(&self.repo, &path, &full)?;
        self.sync_external_locked()?;
        match fs::symlink_metadata(&full) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if base_revision.is_some_and(|expected| expected != REVISION_ABSENT) {
                    return Err(MemoryError::RevisionConflict);
                }
                return Err(MemoryError::NotFound(path));
            }
            Err(error) => return Err(error.into()),
            Ok(meta) if meta.is_dir() => return Err(MemoryError::InvalidPath(path)),
            Ok(_) => {
                if let Some(expected) = base_revision {
                    if expected == REVISION_ABSENT {
                        return Err(MemoryError::RevisionConflict);
                    }
                    let current = fs::read(&full)?;
                    if revision_for(&current) != expected {
                        return Err(MemoryError::RevisionConflict);
                    }
                }
            }
        }
        fs::remove_file(full)?;
        self.commit_paths(author, message, &[path])
    }

    pub fn changes(&self, limit: usize, before: Option<&str>) -> Result<Vec<Change>, MemoryError> {
        self.changes_for_path(limit, before, None)
    }

    pub fn changes_for_path(
        &self,
        limit: usize,
        before: Option<&str>,
        path: Option<&str>,
    ) -> Result<Vec<Change>, MemoryError> {
        let validated_path = path.map(validate_path).transpose()?;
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
            "--format=%H%x00%an%x00%ae%x00%at%x00%s%x00%B",
            "--name-status",
            "-z",
        ];
        if validated_path.is_some() {
            args.push("--full-diff");
        }
        let before_owned;
        if let Some(id) = before {
            before_owned = format!("{id}^");
            args.push(&before_owned);
        }
        if let Some(ref p) = validated_path {
            args.push("--");
            args.push(p);
        }
        let out = git_output(&self.repo, &self.git_program, &args, None)?;
        Ok(parse_log(&out.stdout, limit))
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
        if self.folders == ["skills"]
            && (original.paths.is_empty()
                || original
                    .paths
                    .iter()
                    .any(|p| !is_personal_skill_path(&p.path)))
        {
            return Err(MemoryError::CannotUndo);
        }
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
        self.search_with_join(query, limit, " AND ", "", false, false)
    }

    /// `skip`: a path prefix whose pages are left out before the limit applies ("" for none).
    fn search_with_join(
        &self,
        query: &str,
        limit: usize,
        joiner: &str,
        skip: &str,
        exclude_skills: bool,
        exclude_notes: bool,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        self.search_with_markers(
            query,
            limit,
            joiner,
            skip,
            exclude_skills,
            exclude_notes,
            &mut random_nonce,
        )
    }

    /// Test hook: `search` with the source of marker values replaced.
    #[doc(hidden)]
    pub fn search_with_marker_source_for_test(
        &self,
        query: &str,
        limit: usize,
        marker_source: &mut dyn FnMut() -> String,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        self.search_with_markers(query, limit, " AND ", "", false, false, marker_source)
    }

    #[allow(clippy::too_many_arguments)]
    fn search_with_markers(
        &self,
        query: &str,
        limit: usize,
        joiner: &str,
        skip: &str,
        exclude_skills: bool,
        exclude_notes: bool,
        marker_nonce: &mut dyn FnMut() -> String,
    ) -> Result<Vec<SearchHit>, MemoryError> {
        let _guard = self.lock()?;
        let tokens = tokenize_fts_query(query, joiner);
        if tokens.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = Connection::open(&self.index)?;
        for _ in 0..SNIPPET_MARKER_ATTEMPTS {
            let nonce = marker_nonce();
            let open = format!("\u{001e}ZH_M_S_{nonce}\u{001f}");
            let close = format!("\u{001e}ZH_M_E_{nonce}\u{001f}");
            if let Some(hits) = run_search(
                &conn,
                &tokens,
                limit,
                skip,
                exclude_skills,
                exclude_notes,
                &open,
                &close,
            )? {
                return Ok(hits);
            }
        }
        // Every attempt met a page holding the markers. Give up on highlighting rather than
        // retry for as long as a page likes: the text comes back as one unmarked piece.
        Ok(run_search(
            &conn,
            &tokens,
            limit,
            skip,
            exclude_skills,
            exclude_notes,
            "",
            "",
        )?
        .unwrap_or_default())
    }

    pub fn summary_for(&self, text: &str, max_chars: usize) -> Result<String, MemoryError> {
        self.summary_for_paths(text, max_chars, &|_| true)
    }

    /// `summary_for` with only the pages whose path `shown` lets through, left out before the
    /// characters are counted (a team's pages for agents outside it, `plan/22` §6).
    pub fn summary_for_paths(
        &self,
        text: &str,
        max_chars: usize,
        shown: &dyn Fn(&str) -> bool,
    ) -> Result<String, MemoryError> {
        if max_chars == 0 {
            return Ok(String::new());
        }
        // Task titles and descriptions contain many words that will not all appear in any one
        // page; OR with bm25 ranks pages matching more of the terms first.
        // Handoff pages are progress notes an older zerohead wrote after each run; they stay in
        // memory and in search, but a run's summary is for lasting facts, so they are left out
        // before the 40 best are taken. Skill pages are also left out because they are listed in
        // `## Available skills` (`plan/33` §3).
        // Raw captured notes stay in memory and in search, but are left out of generic
        // task-prompt summaries to protect prompt budgets while keeping `people/` available.
        let hits = self.search_with_join(text, 40, " OR ", "handoffs/", true, true)?;
        let recent = self.recent_decisions(3)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut output = String::new();
        for page in hits
            .into_iter()
            .map(|h| {
                let plain: String = h.snippet.into_iter().map(|p| p.text).collect();
                (h.path, h.title, plain)
            })
            .chain(recent)
        {
            if is_skill_path(&page.0)
                || is_note_path(&page.0)
                || !shown(&page.0)
                || !seen.insert(page.0.clone())
            {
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
        let full = self.repo.join(&path);
        ensure_page_parent_no_symlink(&self.repo, &path, &full)?;
        let base_revision = Some(page_revision(&full, &path)?);
        let proposal = Proposal {
            id: new_id(),
            path,
            content: content.into(),
            author: author.clone(),
            message: message.into(),
            created_at: now_ms(),
            base_revision,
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
            return Err(MemoryError::Unavailable(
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
        if let Some(base) = &proposal.base_revision
            && page_revision(&file, &proposal_path)? != *base
        {
            return Err(MemoryError::RevisionConflict);
        }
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
            return Err(MemoryError::Unavailable(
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
        let mut status = vec!["status", "--porcelain", "--untracked-files=all"];
        if self.folders == ["skills"] {
            status.extend(["--", "skills/"]);
        }
        let out = git_output(&self.repo, &self.git_program, &status, None)?;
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
        init_index_conn(&c)
    }
    fn page_meta_for(&self, path: &str) -> Result<(Option<i64>, Option<Author>), MemoryError> {
        let conn = Connection::open(&self.index)?;
        let row: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT changed_at, author_name, author_id FROM page_meta WHERE path = ?1",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(match row {
            Some((changed_at, name, id)) => (Some(changed_at), Some(Author { name, id })),
            None => (None, None),
        })
    }
    fn all_page_meta(&self) -> Result<HashMap<String, (i64, Author)>, MemoryError> {
        let conn = Connection::open(&self.index)?;
        let mut stmt =
            conn.prepare("SELECT path, changed_at, author_name, author_id FROM page_meta")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                Author {
                    name: r.get(2)?,
                    id: r.get(3)?,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (path, changed_at, author) = row?;
            out.insert(path, (changed_at, author));
        }
        Ok(out)
    }
    fn reindex_if_stale(&self) -> Result<(), MemoryError> {
        let conn = Connection::open(&self.index)?;
        let saved_head: Option<String> = conn
            .query_row("SELECT value FROM metadata WHERE key='head'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let saved_version: Option<String> = conn
            .query_row(
                "SELECT value FROM metadata WHERE key='index_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        drop(conn);
        let head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        if saved_head.as_deref() != Some(head.trim())
            || saved_version.as_deref() != Some(INDEX_VERSION)
        {
            self.reindex_locked()?;
        }
        Ok(())
    }
    fn reindex_locked(&self) -> Result<(), MemoryError> {
        ensure_repo_root(&self.repo)?;
        let mut conn = Connection::open(&self.index)?;
        init_index_conn(&conn)?;
        let mut pages = Vec::new();
        for folder in self.folders {
            collect_pages(&self.repo, &self.repo.join(folder), &mut pages)?;
        }
        let live_paths: HashSet<String> = pages.iter().map(|p| p.path.clone()).collect();
        let last_changes = self.scan_last_changes_locked(&live_paths)?;
        let head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;

        let transaction = conn.transaction()?;
        transaction.execute("DELETE FROM pages", [])?;
        transaction.execute("DELETE FROM page_meta", [])?;
        // Recreate the derived schema and its contents in the same transaction, including
        // when an older installation has a skills_meta table without the new columns.
        transaction.execute_batch("DROP TABLE IF EXISTS skills_meta")?;
        transaction.execute_batch(SKILLS_META_DDL)?;
        transaction.execute("DELETE FROM notes_meta", [])?;
        transaction.execute("DELETE FROM people_meta", [])?;
        let now_fallback = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        for p in pages {
            let content = fs::read_to_string(self.repo.join(&p.path))?;
            transaction.execute(
                "INSERT INTO pages(path,title,body) VALUES(?1,?2,?3)",
                params![p.path, p.title, content],
            )?;
            let fallback_ts = last_changes
                .get(&p.path)
                .map(|(ts, _, _)| *ts)
                .unwrap_or(now_fallback);
            upsert_typed_meta(&transaction, &p.path, &content, fallback_ts)?;
            if let Some((changed_at, author_name, author_id)) = last_changes.get(&p.path) {
                transaction.execute(
                    "INSERT INTO page_meta(path,changed_at,author_name,author_id) VALUES(?1,?2,?3,?4)",
                    params![p.path, changed_at, author_name, author_id],
                )?;
            }
        }
        transaction.execute(
            "INSERT OR REPLACE INTO metadata(key,value) VALUES('head',?1)",
            [head.trim()],
        )?;
        transaction.execute(
            "INSERT OR REPLACE INTO metadata(key,value) VALUES('index_version',?1)",
            [INDEX_VERSION],
        )?;
        transaction.commit()?;
        Ok(())
    }
    fn scan_last_changes_locked(
        &self,
        live_paths: &HashSet<String>,
    ) -> Result<HashMap<String, (i64, String, String)>, MemoryError> {
        let mut found = HashMap::new();
        if live_paths.is_empty() {
            return Ok(found);
        }
        let out = git_output(
            &self.repo,
            &self.git_program,
            &[
                "log",
                "--format=%H%x00%an%x00%ae%x00%at%x00%s%x00%B",
                "--name-status",
                "-z",
            ],
            None,
        )?;
        for change in parse_log(&out.stdout, usize::MAX) {
            for touched in change.paths {
                if live_paths.contains(&touched.path) && !found.contains_key(&touched.path) {
                    found.insert(
                        touched.path,
                        (
                            change.changed_at,
                            change.author_name.clone(),
                            change.author_id.clone(),
                        ),
                    );
                }
            }
            if found.len() >= live_paths.len() {
                break;
            }
        }
        Ok(found)
    }
    fn apply_change_to_index_locked(
        &self,
        change: &Change,
        previous_head: Option<&str>,
    ) -> Result<(), MemoryError> {
        let mut conn = Connection::open(&self.index)?;
        init_index_conn(&conn)?;
        let saved_head: Option<String> = conn
            .query_row("SELECT value FROM metadata WHERE key='head'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let saved_version: Option<String> = conn
            .query_row(
                "SELECT value FROM metadata WHERE key='index_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if saved_version.as_deref() != Some(INDEX_VERSION)
            || previous_head.is_none()
            || saved_head.as_deref() != previous_head
        {
            drop(conn);
            return self.reindex_locked();
        }
        let transaction = conn.transaction()?;
        for touched in &change.paths {
            transaction.execute("DELETE FROM pages WHERE path = ?1", [&touched.path])?;
            transaction.execute("DELETE FROM skills_meta WHERE path = ?1", [&touched.path])?;
            transaction.execute("DELETE FROM notes_meta WHERE path = ?1", [&touched.path])?;
            transaction.execute("DELETE FROM people_meta WHERE path = ?1", [&touched.path])?;
            if touched.action == PathAction::Deleted || validate_path(&touched.path).is_err() {
                transaction.execute("DELETE FROM page_meta WHERE path = ?1", [&touched.path])?;
                continue;
            }
            let full = self.repo.join(&touched.path);
            if fs::symlink_metadata(&full)
                .map(|m| m.is_file() && !m.file_type().is_symlink())
                .unwrap_or(false)
            {
                let content = fs::read_to_string(&full)?;
                let title = title_for(&touched.path, &content);
                transaction.execute(
                    "INSERT INTO pages(path,title,body) VALUES(?1,?2,?3)",
                    params![touched.path, title, content],
                )?;
                upsert_typed_meta(&transaction, &touched.path, &content, change.changed_at)?;
                transaction.execute(
                    "INSERT OR REPLACE INTO page_meta(path,changed_at,author_name,author_id) VALUES(?1,?2,?3,?4)",
                    params![
                        touched.path,
                        change.changed_at,
                        change.author_name,
                        change.author_id
                    ],
                )?;
            } else {
                transaction.execute("DELETE FROM page_meta WHERE path = ?1", [&touched.path])?;
            }
        }
        transaction.execute(
            "INSERT OR REPLACE INTO metadata(key,value) VALUES('head',?1)",
            [change.id.as_str()],
        )?;
        transaction.commit()?;
        Ok(())
    }
    /// Writes `files` and commits them as a single git commit. Must be called with `self.lock()`
    /// held and `sync_external_locked()` already run.
    ///
    /// On any write, staging, or commit failure, restores overwritten files, removes newly created
    /// files and any newly created empty parent directories, and unstages all touched paths so
    /// subsequent `sync_external_locked()` calls never commit partial writes.
    fn write_and_commit_batch_locked(
        &self,
        files: &[(String, &str)],
        author: &Author,
        message: &str,
    ) -> Result<Change, MemoryError> {
        // Preflight every destination before mutating disk.
        let mut backups: Vec<Option<Vec<u8>>> = Vec::with_capacity(files.len());
        let mut seen_paths: HashSet<&str> = HashSet::with_capacity(files.len());
        for (path, _) in files {
            let full = self.repo.join(path);
            ensure_page_parent_no_symlink(&self.repo, path, &full)?;
            if !seen_paths.insert(path.as_str()) {
                // Duplicate path in the same batch; keep the earlier pre-batch backup.
                backups.push(None);
                continue;
            }
            match fs::symlink_metadata(&full) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => backups.push(None),
                Err(e) => return Err(e.into()),
                Ok(meta) if meta.file_type().is_symlink() || meta.is_dir() => {
                    return Err(MemoryError::InvalidPath(path.clone()));
                }
                Ok(_) => backups.push(Some(fs::read(&full)?)),
            }
        }

        let previous_head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned());

        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let mut created_dir_set: HashSet<PathBuf> = HashSet::new();
        let mut written: Vec<(&str, Option<Vec<u8>>)> = Vec::with_capacity(files.len());
        let mut paths: Vec<String> = Vec::with_capacity(files.len());

        let pre_commit_result = (|| -> Result<CommitOutcome, MemoryError> {
            for ((path, content), backup) in files.iter().zip(backups) {
                if let Some(rel_parent) = Path::new(path).parent() {
                    let mut cur = self.repo.clone();
                    for comp in rel_parent.components() {
                        cur.push(comp.as_os_str());
                        if !created_dir_set.contains(&cur)
                            && fs::symlink_metadata(&cur)
                                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                        {
                            created_dir_set.insert(cur.clone());
                            created_dirs.push(cur.clone());
                        }
                    }
                }
                atomic_write_page(&self.repo, path, content.as_bytes())?;
                written.push((path.as_str(), backup));
                paths.push(path.clone());
            }
            self.stage_paths(&paths)?;
            self.stage_and_commit_selected(author, message, &paths)
        })();

        match pre_commit_result {
            Err(err) => {
                // Only roll back if `HEAD` has not advanced past `previous_head`.
                let current_head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])
                    .ok()
                    .map(|s| s.trim().to_owned());
                if current_head == previous_head
                    && (!written.is_empty() || !created_dirs.is_empty())
                {
                    let rollback_errors = rollback_batch(
                        &self.repo,
                        &self.git_program,
                        previous_head.is_some(),
                        &written,
                        &created_dirs,
                    );
                    if !rollback_errors.is_empty() {
                        return Err(MemoryError::Git(format!(
                            "{err}; rollback also encountered errors: {}",
                            rollback_errors.join("; ")
                        )));
                    }
                }
                Err(err)
            }
            Ok(CommitOutcome::NoChange(change)) => Ok(change),
            // Once `git commit` has succeeded, never roll back committed files on post-commit
            // indexing errors (otherwise a later `sync_external_locked` could commit deletions).
            Ok(CommitOutcome::Committed { previous_head }) => {
                self.finalize_commit_locked(previous_head.as_deref())
            }
        }
    }

    fn stage_paths(&self, paths: &[String]) -> Result<(), MemoryError> {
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
        })
    }

    fn commit_paths(
        &self,
        author: &Author,
        message: &str,
        paths: &[String],
    ) -> Result<Change, MemoryError> {
        self.stage_paths(paths)?;
        match self.stage_and_commit_selected(author, message, paths)? {
            CommitOutcome::NoChange(change) => Ok(change),
            CommitOutcome::Committed { previous_head } => {
                self.finalize_commit_locked(previous_head.as_deref())
            }
        }
    }
    fn commit_all(&self, author: &Author, message: &str) -> Result<Change, MemoryError> {
        if self.folders == ["skills"] {
            // A revert may already have staged the last deletion. Only stage paths
            // with worktree changes, and keep unrelated files out of the commit.
            let status = git_output(
                &self.repo,
                &self.git_program,
                &[
                    "status",
                    "--porcelain",
                    "-z",
                    "--no-renames",
                    "--untracked-files=all",
                    "--",
                    "skills/",
                ],
                None,
            )?;
            let mut touched = Vec::new();
            let mut unstaged = Vec::new();
            for entry in status.stdout.split(|&b| b == 0) {
                let Some(path) = entry
                    .get(3..)
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                else {
                    continue;
                };
                if !is_personal_skill_path(path) {
                    continue;
                }
                if entry[1] != b' ' {
                    unstaged.push(path.to_owned());
                }
                touched.push(path.to_owned());
            }
            if touched.is_empty() {
                return self.no_change(author, message, "");
            }
            if !unstaged.is_empty() {
                self.stage_paths(&unstaged)?;
            }
            return match self.stage_and_commit_selected(author, message, &touched)? {
                CommitOutcome::NoChange(change) => Ok(change),
                CommitOutcome::Committed { previous_head } => {
                    self.finalize_commit_locked(previous_head.as_deref())
                }
            };
        }
        let status = git_output(
            &self.repo,
            &self.git_program,
            &["status", "--porcelain"],
            None,
        )?;
        if status.stdout.is_empty() {
            return self.no_change(author, message, "");
        };
        let previous_head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned());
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
        let id = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        let change = self.get_change(id.trim())?;
        self.apply_change_to_index_locked(&change, previous_head.as_deref())?;
        Ok(change)
    }
    fn stage_and_commit_selected(
        &self,
        author: &Author,
        message: &str,
        paths: &[String],
    ) -> Result<CommitOutcome, MemoryError> {
        let status = git_output(
            &self.repo,
            &self.git_program,
            &["status", "--porcelain"],
            None,
        )?;
        if status.stdout.is_empty() {
            return Ok(CommitOutcome::NoChange(
                self.no_change(author, message, "")?,
            ));
        }
        let previous_head = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned());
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
        Ok(CommitOutcome::Committed { previous_head })
    }

    fn finalize_commit_locked(&self, previous_head: Option<&str>) -> Result<Change, MemoryError> {
        let id = git_text(&self.repo, &self.git_program, &["rev-parse", "HEAD"])?;
        let change = self.get_change(id.trim())?;
        // The commit has already landed in Git; try a single full rebuild if incremental indexing
        // fails, and still return `Ok(change)` if the rebuildable SQLite index remains unusable so
        // callers never suppress change events or retry an already-committed capture.
        if self
            .apply_change_to_index_locked(&change, previous_head)
            .is_err()
        {
            let _ = self.reindex_locked();
        }
        Ok(change)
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
                "--format=%H%x00%an%x00%ae%x00%at%x00%s%x00%B",
                "--name-status",
                "-z",
                id,
            ],
            None,
        )?;
        parse_log(&out.stdout, 1)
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
            // Page paths are literal names, never patterns (a name may hold `[` and `]`).
            "--literal-pathspecs",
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
    if parts.len() < 2 || !TOP_FOLDERS.contains(&parts[0]) {
        return Err(fail());
    }
    // A team's page is always inside its team's folder: `teams/<team id>/<page>.md`.
    if parts[0] == "teams" && parts.len() < 3 {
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
/// The revision of the page file, or [`REVISION_ABSENT`] when there is none.
fn page_revision(full: &Path, path: &str) -> Result<String, MemoryError> {
    match fs::symlink_metadata(full) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(REVISION_ABSENT.into()),
        Err(error) => Err(error.into()),
        Ok(meta) if meta.file_type().is_symlink() || meta.is_dir() => {
            Err(MemoryError::InvalidPath(path.into()))
        }
        Ok(_) => Ok(revision_for(&fs::read(full)?)),
    }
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
enum CommitOutcome {
    NoChange(Change),
    Committed { previous_head: Option<String> },
}

fn rollback_batch(
    repo: &Path,
    git_program: &Path,
    has_head: bool,
    written: &[(&str, Option<Vec<u8>>)],
    created_dirs: &[PathBuf],
) -> Vec<String> {
    let mut errors = Vec::new();
    if !written.is_empty() {
        let mut unique: Vec<&str> = Vec::with_capacity(written.len());
        let mut seen: HashSet<&str> = HashSet::with_capacity(written.len());
        for (path, _) in written {
            if seen.insert(*path) {
                unique.push(*path);
            }
        }
        if has_head {
            let mut reset_args = vec!["reset", "-q", "HEAD", "--"];
            reset_args.extend(unique.iter().copied());
            if let Err(reset_err) = git_run(repo, git_program, &reset_args, None) {
                errors.push(format!("unstage failed ({reset_err})"));
            }
        } else {
            let mut rm_args = vec!["rm", "--cached", "-f", "--ignore-unmatch", "--"];
            rm_args.extend(unique.iter().copied());
            if let Err(rm_err) = git_run(repo, git_program, &rm_args, None) {
                errors.push(format!("unstage failed ({rm_err})"));
            }
        }
        for (path, backup) in written.iter().rev() {
            match backup {
                Some(prev) => {
                    if let Err(e) = atomic_write_page(repo, path, prev) {
                        errors.push(format!("restore `{path}` failed: {e}"));
                    }
                }
                None => {
                    if let Err(e) = fs::remove_file(repo.join(path))
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        errors.push(format!("remove `{path}` failed: {e}"));
                    }
                }
            }
        }
    }
    for dir in created_dirs.iter().rev() {
        if let Err(e) = fs::remove_dir(dir)
            && !matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
            )
        {
            errors.push(format!("remove dir `{}` failed: {e}", dir.display()));
        }
    }
    errors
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
        return Err(MemoryError::Unavailable("memory root is a symlink".into()));
    }
    Ok(())
}
fn ensure_pending_root(pending: &Path) -> Result<(), MemoryError> {
    if fs::symlink_metadata(pending)?.file_type().is_symlink() {
        return Err(MemoryError::Unavailable(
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
    if is_skill_path(path) {
        return parse_skill_document(path, content).meta.name;
    }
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
const SKILLS_META_DDL: &str = "CREATE TABLE IF NOT EXISTS skills_meta(\
             path TEXT PRIMARY KEY, \
             slug TEXT NOT NULL, \
             name TEXT NOT NULL, \
             description TEXT NOT NULL, \
             when_to_use TEXT NOT NULL, \
             triggers_json TEXT NOT NULL, \
             applies_to_json TEXT NOT NULL, \
             required_connectors_json TEXT NOT NULL, \
             body_bytes INTEGER NOT NULL, \
             frontmatter_error TEXT, \
             slash TEXT NOT NULL, \
             user_invocable INTEGER NOT NULL DEFAULT 1, \
             argument_hint TEXT, \
             arguments_json TEXT NOT NULL DEFAULT '[]', \
             surfaces_json TEXT NOT NULL DEFAULT '[\"all\"]', \
             default_model TEXT, \
             default_effort TEXT\
         );";

fn init_index_conn(conn: &Connection) -> Result<(), MemoryError> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS pages USING fts5(path,title,body, tokenize='unicode61'); \
         CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL); \
         CREATE TABLE IF NOT EXISTS page_meta(path TEXT PRIMARY KEY, changed_at INTEGER NOT NULL, author_name TEXT NOT NULL, author_id TEXT NOT NULL); \
         CREATE TABLE IF NOT EXISTS notes_meta(\
             path TEXT PRIMARY KEY, \
             captured_at INTEGER NOT NULL, \
             source TEXT NOT NULL, \
             people_json TEXT NOT NULL, \
             tags_json TEXT NOT NULL, \
             audio_duration_s INTEGER, \
             disambiguation_pending INTEGER NOT NULL DEFAULT 0\
         ); \
         CREATE TABLE IF NOT EXISTS people_meta(\
             path TEXT PRIMARY KEY, \
             slug TEXT NOT NULL, \
             name TEXT NOT NULL, \
             aliases_json TEXT NOT NULL, \
             email TEXT, \
             phone TEXT, \
             role TEXT, \
             handles_json TEXT NOT NULL\
         );",
    )?;
    conn.execute_batch(SKILLS_META_DDL)?;
    Ok(())
}

fn upsert_typed_meta(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    content: &str,
    fallback_ts_ms: i64,
) -> Result<(), MemoryError> {
    if is_skill_path(path) {
        upsert_skill_meta(tx, path, content)?;
    } else if is_note_path(path) {
        upsert_note_meta(tx, path, content, fallback_ts_ms)?;
    } else if is_person_path(path) {
        upsert_person_meta(tx, path, content)?;
    }
    Ok(())
}

fn upsert_note_meta(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    content: &str,
    fallback_ts_ms: i64,
) -> Result<(), MemoryError> {
    let parsed = parse_note_document(path, content, fallback_ts_ms);
    let m = parsed.meta;
    let people_json = serde_json::to_string(&m.people)?;
    let tags_json = serde_json::to_string(&m.tags)?;
    tx.execute(
        "INSERT OR REPLACE INTO notes_meta(\
            path, captured_at, source, people_json, tags_json, audio_duration_s, \
            disambiguation_pending\
         ) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            m.path,
            m.captured_at,
            m.source,
            people_json,
            tags_json,
            m.audio_duration_s.map(i64::from),
            i64::from(m.disambiguation_pending),
        ],
    )?;
    Ok(())
}

fn upsert_person_meta(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    content: &str,
) -> Result<(), MemoryError> {
    let parsed = parse_person_document(path, content);
    let m = parsed.meta;
    let aliases_json = serde_json::to_string(&m.aliases)?;
    let handles_json = serde_json::to_string(&m.handles)?;
    tx.execute(
        "INSERT OR REPLACE INTO people_meta(\
            path, slug, name, aliases_json, email, phone, role, handles_json\
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            m.path,
            m.slug,
            m.name,
            aliases_json,
            m.email,
            m.phone,
            m.role,
            handles_json,
        ],
    )?;
    Ok(())
}

/// Result of [`MemoryRepo::write_capture`].
#[derive(Debug, Clone)]
pub struct CaptureWriteResult {
    pub note_path: String,
    pub revision: String,
    pub created_people: Vec<String>,
    pub change: Change,
}

fn allocate_unique_path(
    repo: &Path,
    base_stem: &str,
    planned: &HashSet<String>,
) -> Result<String, MemoryError> {
    for suffix in 1u32..=10_000 {
        let candidate = if suffix == 1 {
            format!("{base_stem}.md")
        } else {
            format!("{base_stem}-{suffix}.md")
        };
        let validated = validate_path(&candidate)?;
        if planned.contains(&validated) {
            continue;
        }
        let full = repo.join(&validated);
        match fs::symlink_metadata(&full) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(validated),
            Err(e) => return Err(e.into()),
            Ok(_) => continue,
        }
    }
    Err(MemoryError::Conflict)
}

fn upsert_skill_meta(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    content: &str,
) -> Result<(), MemoryError> {
    let parsed = parse_skill_document(path, content);
    let m = parsed.meta;
    let triggers_json = serde_json::to_string(&m.triggers)?;
    let applies_to_json = m.applies_to.to_json_string();
    let required_connectors_json = serde_json::to_string(&m.required_connectors)?;
    tx.execute(
        "INSERT OR REPLACE INTO skills_meta(\
            path, slug, name, description, when_to_use, triggers_json, \
            applies_to_json, required_connectors_json, body_bytes, frontmatter_error, \
            slash, user_invocable, argument_hint, arguments_json, surfaces_json, default_model, default_effort\
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![
            m.path,
            m.slug,
            m.name,
            m.description,
            m.when_to_use,
            triggers_json,
            applies_to_json,
            required_connectors_json,
            m.body_bytes,
            m.frontmatter_error,
            m.slash,
            m.user_invocable,
            m.argument_hint,
            serde_json::to_string(&m.arguments)?,
            serde_json::to_string(&m.surfaces)?,
            m.default_model,
            m.default_effort,
        ],
    )?;
    Ok(())
}

fn tokenize_fts_query(query: &str, joiner: &str) -> String {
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
    words
        .into_iter()
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(joiner)
}

/// 192 bits from the process's randomly keyed hasher: a page cannot know the markers in advance.
fn random_nonce() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut out = String::with_capacity(48);
    for _ in 0..3 {
        let _ = write!(out, "{:016x}", RandomState::new().build_hasher().finish());
    }
    out
}

/// One search pass with the given markers. `None` means a page's text contains a marker, so the
/// pass cannot tell the page's text from a match. Empty markers return plain text (never `None`).
#[allow(clippy::too_many_arguments)]
fn run_search(
    conn: &Connection,
    tokens: &str,
    limit: usize,
    skip: &str,
    exclude_skills: bool,
    exclude_notes: bool,
    open: &str,
    close: &str,
) -> Result<Option<Vec<SearchHit>>, MemoryError> {
    let mut stmt = conn.prepare(
        "SELECT path, title, snippet(pages, 2, ?3, ?4, '…', 12), bm25(pages), \
         instr(body, ?3) + instr(body, ?4) \
         FROM pages \
         WHERE pages MATCH ?1 \
           AND (?5 = '' OR substr(path, 1, length(?5)) <> ?5) \
           AND (?6 = 0 OR path NOT IN (SELECT path FROM skills_meta)) \
           AND (?7 = 0 OR substr(path, 1, 6) <> 'notes/') \
         ORDER BY bm25(pages), path LIMIT ?2",
    )?;
    let rows = stmt.query_map(
        params![
            tokens,
            limit as i64,
            open,
            close,
            skip,
            exclude_skills as i64,
            exclude_notes as i64
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        },
    )?;
    let mut hits = Vec::new();
    for row in rows {
        let (path, title, raw_snippet, score, marker_hit) = row?;
        let snippet = if open.is_empty() {
            vec![SnippetPart {
                text: raw_snippet,
                matched: false,
            }]
        } else if marker_hit > 0 {
            return Ok(None);
        } else {
            parse_snippet_parts(&raw_snippet, open, close)
        };
        hits.push(SearchHit {
            path,
            title,
            snippet: cap_snippet(snippet),
            score,
        });
    }
    Ok(Some(hits))
}

/// Bounds a snippet: each piece and the whole are cut on character boundaries.
fn cap_snippet(parts: Vec<SnippetPart>) -> Vec<SnippetPart> {
    let mut left = MAX_SNIPPET_CHARS;
    let mut out = Vec::new();
    for mut part in parts {
        let take = part
            .text
            .chars()
            .count()
            .min(MAX_SNIPPET_PIECE_CHARS)
            .min(left);
        if take == 0 {
            break;
        }
        if let Some((cut, _)) = part.text.char_indices().nth(take) {
            part.text.truncate(cut);
        }
        left -= take;
        out.push(part);
    }
    out
}

fn parse_snippet_parts(raw: &str, open: &str, close: &str) -> Vec<SnippetPart> {
    let mut parts = Vec::new();
    let mut rest = raw;
    while !rest.is_empty() {
        if let Some(start) = rest.find(open) {
            if start > 0 {
                parts.push(SnippetPart {
                    text: rest[..start].to_owned(),
                    matched: false,
                });
            }
            let after_open = &rest[start + open.len()..];
            if let Some(end) = after_open.find(close) {
                if end > 0 {
                    parts.push(SnippetPart {
                        text: after_open[..end].to_owned(),
                        matched: true,
                    });
                }
                rest = &after_open[end + close.len()..];
            } else {
                if !after_open.is_empty() {
                    parts.push(SnippetPart {
                        text: after_open.to_owned(),
                        matched: false,
                    });
                }
                break;
            }
        } else {
            parts.push(SnippetPart {
                text: rest.to_owned(),
                matched: false,
            });
            break;
        }
    }
    parts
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
                changed_at: None,
                changed_by: None,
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
fn is_commit_hash(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_log(data: &[u8], limit: usize) -> Vec<Change> {
    let text = String::from_utf8_lossy(data);
    let mut changes = Vec::new();
    let fields: Vec<&str> = text.split('\0').collect();
    let mut i = 0;
    while i + 5 < fields.len() && changes.len() < limit {
        let id = fields[i].trim();
        if !is_commit_hash(id) {
            i += 1;
            continue;
        }
        let name = fields[i + 1].to_string();
        let email = fields[i + 2];
        let ts = fields[i + 3].parse::<i64>().unwrap_or(0) * 1000;
        let message = fields[i + 4].trim().to_string();
        let body = fields[i + 5];
        i += 6;
        let mut paths = Vec::new();
        while i < fields.len() {
            let status = fields[i].trim();
            if status.is_empty() || is_commit_hash(status) {
                break;
            }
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
                author_id: author_id_from_body(body).unwrap_or(aid),
                message,
                changed_at: ts,
                paths,
                changed: true,
            });
        }
    }
    changes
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

fn author_id_from_body(body: &str) -> Option<String> {
    body.lines().rev().find_map(|line| {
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
