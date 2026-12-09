//! Company memory integration: lazy per-company [`MemoryRepo`] opening, type conversions,
//! prompt summaries and automatic task handoffs. An agent that works on its own has a memory of
//! its own (`plan/14`); [`MemoryScope`] says which memory is meant, and every run-side use goes
//! through [`MemoryScope::for_agent`].

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use zerohead_core::{
    Actor, Agent, AgentId, AgentTrust, CompanyId, Event, MemoryAuthor, MemoryChange,
    MemoryChangedPath, MemoryPage, MemoryPageInfo, MemoryPathAction, MemoryProposal,
    MemoryProposalResolution, MemorySearchHit, MemorySnippetPart, Run, Task, Team, TeamId,
    enum_str, now_ms,
};
use zerohead_memory::{
    Author, Change, ChangedPath, MemoryError, MemoryRepo, Page, PageInfo, PathAction, Proposal,
    SearchHit, SnippetPart,
};
use zerohead_store::CompanyDb;

use crate::prompt::MemoryBrief;
use crate::{Engine, Result, lock};

/// Character cap for the `summary_for` block included in a run's prompt.
pub(crate) const PROMPT_SUMMARY_MAX_CHARS: usize = 4_000;
/// Character cap for a task's previous handoff included in a run's prompt.
pub(crate) const PROMPT_HANDOFF_MAX_CHARS: usize = 4_000;
/// How many of a team's pages a run's prompt names.
pub(crate) const PROMPT_TEAM_PAGES_MAX: usize = 30;
/// Character cap for the run's final result text stored in a handoff page.
pub(crate) const HANDOFF_RESULT_MAX_CHARS: usize = 8_000;

#[derive(Default)]
pub(crate) struct MemorySlotState {
    repo: Option<Arc<MemoryRepo>>,
    git_program: Option<PathBuf>,
}

/// Per-company lazy slot so concurrent opens for the same company serialize without blocking
/// other companies, and a failed open (e.g. missing `git`) can be retried later.
pub(crate) type MemorySlot = Arc<Mutex<MemorySlotState>>;

/// Whose memory: the company's, or the own memory of one agent that works on its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MemoryScope {
    Company,
    Agent(AgentId),
}

impl MemoryScope {
    /// The memory an agent's runs use: its own when it works on its own, else the company's.
    /// Read from the agent as it is now, so switching takes effect from the next call.
    pub fn for_agent(agent: &Agent) -> Self {
        if agent.independent {
            Self::Agent(agent.id.clone())
        } else {
            Self::Company
        }
    }

    /// The agent whose own memory this is; `None` for company memory.
    pub fn agent_id(&self) -> Option<&AgentId> {
        match self {
            Self::Company => None,
            Self::Agent(id) => Some(id),
        }
    }

    /// `memory.changed` for this memory. Every publish of a memory event is built here, so none
    /// can leave out whose memory it is.
    pub fn changed(&self, change: MemoryChange) -> Event {
        Event::MemoryChanged {
            change,
            agent_id: self.agent_id().cloned(),
        }
    }

    /// `memory.proposal_created` for this memory.
    pub fn proposal_created(&self, proposal: MemoryProposal) -> Event {
        Event::MemoryProposalCreated {
            proposal,
            agent_id: self.agent_id().cloned(),
        }
    }

    /// `memory.proposal_resolved` for this memory.
    pub fn proposal_resolved(
        &self,
        proposal_id: String,
        resolution: MemoryProposalResolution,
    ) -> Event {
        Event::MemoryProposalResolved {
            proposal_id,
            resolution,
            agent_id: self.agent_id().cloned(),
        }
    }
}

/// The team folders (`teams/<team id>/`) of company memory an agent reaches (`plan/22` §6), the
/// one rule every memory tool and the prompt go through: the team it is in and each team that
/// team sits inside, and every team whose agent above it is (directly or through nested teams).
/// An agent that works on its own, or one archived or deleted, reaches none. Every other path is
/// left to the usual rules.
#[derive(Debug, Clone, Default)]
pub struct TeamMemory {
    pub teams: Vec<Team>,
}

impl TeamMemory {
    /// Read as the agent and the teams are now. An error is the caller's to refuse on.
    pub fn for_agent(db: &CompanyDb, agent: &Agent) -> Result<Self> {
        if agent.independent || agent.archived_at.is_some() || agent.deleted_at.is_some() {
            return Ok(Self::default());
        }
        let mut ids: Vec<TeamId> = db.teams_of(agent)?;
        for team in db.teams_led_by(&agent.id)? {
            if !ids.contains(&team.id) {
                ids.push(team.id);
            }
        }
        let teams = db
            .list_teams()?
            .into_iter()
            .filter(|team| ids.contains(&team.id))
            .collect();
        Ok(Self { teams })
    }

    /// Whether the agent may read or write `path`: any path outside `teams/`, and inside it only
    /// the folders of the teams it reaches (a team that does not exist is reached by nobody).
    pub fn reaches(&self, path: &str) -> bool {
        match team_folder_of(path) {
            None => true,
            Some(id) => self.teams.iter().any(|team| team.id.as_str() == id),
        }
    }
}

/// The team id of a path in `teams/` (the first folder matched in any letter case, as the
/// handoffs guard does), `Some("")` for a path with no team folder; `None` outside `teams/`.
pub fn team_folder_of(path: &str) -> Option<&str> {
    let mut parts = path.split('/');
    let first = parts.next()?;
    if !first.eq_ignore_ascii_case("teams") {
        return None;
    }
    Some(parts.next().unwrap_or(""))
}

/// The folder an agent's own memory is opened on: its own folder, `agents/<id>` in the company's
/// folder. The repository is `memory` inside it, beside the agent's working files.
pub fn agent_memory_dir(company_dir: &Path, agent_id: &AgentId) -> PathBuf {
    company_dir.join("agents").join(agent_id.as_str())
}

impl Engine {
    /// Opens (lazily) and returns the company's [`MemoryRepo`]. Fails with `NotFound` if the
    /// company is not listed in the install database.
    pub fn memory(&self, company_id: &CompanyId) -> Result<Arc<MemoryRepo>> {
        self.memory_in(company_id, &MemoryScope::Company)
    }

    /// Opens (lazily, creating it when missing) and returns the memory of `scope`. An agent's
    /// own memory is opened only for an agent of this company (`NotFound` otherwise, with nothing
    /// cached or made), so an id never becomes a path unchecked.
    pub fn memory_in(
        &self,
        company_id: &CompanyId,
        scope: &MemoryScope,
    ) -> Result<Arc<MemoryRepo>> {
        self.inner.store.get_company(company_id)?;
        // An agent's memory is for an agent of this company only: checked before anything is
        // cached, and the folder is built from the stored id, never the caller's.
        let company_dir = self.inner.store.company_dir(company_id);
        let dir = match scope {
            MemoryScope::Company => company_dir,
            MemoryScope::Agent(agent_id) => {
                let agent = self.inner.store.company(company_id)?.get_agent(agent_id)?;
                // A deleted agent's memory went with its folder: never opened, never made again.
                if agent.deleted_at.is_some() {
                    return Err(
                        zerohead_store::StoreError::NotFound(format!("agent {agent_id}")).into(),
                    );
                }
                agent_memory_dir(&company_dir, &agent.id)
            }
        };
        let slot = {
            let mut map = lock(&self.inner.memory);
            map.entry((company_id.clone(), scope.agent_id().cloned()))
                .or_insert_with(|| Arc::new(Mutex::new(MemorySlotState::default())))
                .clone()
        };
        let mut guard = lock(&slot);
        if let Some(repo) = guard.repo.as_ref() {
            return Ok(repo.clone());
        }
        let repo = match guard.git_program.as_deref() {
            Some(git) => MemoryRepo::open_with_git(&dir, git)?,
            None => MemoryRepo::open(&dir)?,
        };
        let repo = Arc::new(repo);
        guard.repo = Some(repo.clone());
        Ok(repo)
    }

    /// Whether the agent has a memory of its own on disk, without creating one.
    /// Forgets an agent's open memory, so nothing is served from it once its folder is gone.
    pub(crate) fn forget_agent_memory(&self, company_id: &CompanyId, agent_id: &AgentId) {
        lock(&self.inner.memory).remove(&(company_id.clone(), Some(agent_id.clone())));
    }

    pub fn has_agent_memory(&self, company_id: &CompanyId, agent_id: &AgentId) -> bool {
        let company_dir = self.inner.store.company_dir(company_id);
        agent_memory_dir(&company_dir, agent_id)
            .join("memory")
            .join(".git")
            .is_dir()
    }

    /// Overrides the `git` executable path used for one company's memory repository, so tests can
    /// exercise missing-`git` behavior without mutating the process environment.
    #[doc(hidden)]
    pub fn set_memory_git_for_test(&self, company_id: &CompanyId, git_program: impl Into<PathBuf>) {
        let slot = {
            let mut map = lock(&self.inner.memory);
            map.entry((company_id.clone(), None))
                .or_insert_with(|| Arc::new(Mutex::new(MemorySlotState::default())))
                .clone()
        };
        let mut guard = lock(&slot);
        guard.git_program = Some(git_program.into());
        guard.repo = None;
    }

    /// Reads the relevant summary and (when present) the task's handoff for a run's prompt, from
    /// the memory the agent uses. Any memory failure is logged and treated as empty so it never
    /// prevents a run.
    pub(crate) fn memory_brief(
        &self,
        company_id: &CompanyId,
        agent: &Agent,
        task: Option<&Task>,
        team_memory: Option<&TeamMemory>,
    ) -> Option<MemoryBrief> {
        let scope = MemoryScope::for_agent(agent);
        let repo = match self.memory_in(company_id, &scope) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    ?scope,
                    %error,
                    "could not open memory while building prompt"
                );
                return None;
            }
        };
        let query = match task {
            Some(task) if !task.description.trim().is_empty() => {
                format!("{}\n{}", task.title, task.description)
            }
            Some(task) => task.title.clone(),
            None => String::new(),
        };
        // A team's pages only for those who reach it; none when the teams could not be read.
        let shown = |path: &str| match team_memory {
            Some(team_memory) => team_memory.reaches(path),
            None => team_folder_of(path).is_none(),
        };
        let summary = match repo.summary_for_paths(&query, PROMPT_SUMMARY_MAX_CHARS, &shown) {
            Ok(summary) => summary,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    ?scope,
                    %error,
                    "could not build memory summary for prompt"
                );
                String::new()
            }
        };
        let handoff = task.and_then(|task| {
            let path = handoff_path(task.number);
            match repo.read(&path) {
                Ok(page) if !page.content.trim().is_empty() => {
                    Some(truncate_chars(&page.content, PROMPT_HANDOFF_MAX_CHARS))
                }
                Ok(_) | Err(MemoryError::NotFound(_)) => None,
                Err(error) => {
                    tracing::warn!(
                        company = %company_id,
                        path = %path,
                        %error,
                        "could not read task handoff for prompt"
                    );
                    None
                }
            }
        });
        let team_pages = match (team_memory, &scope) {
            (Some(team_memory), MemoryScope::Company) if !team_memory.teams.is_empty() => {
                let listed = repo.list(Some("teams")).unwrap_or_else(|error| {
                    tracing::warn!(company = %company_id, %error, "could not list team memory");
                    Vec::new()
                });
                team_memory
                    .teams
                    .iter()
                    .map(|team| {
                        let folder = format!("teams/{}/", team.id);
                        let pages = listed
                            .iter()
                            .filter(|page| page.path.starts_with(&folder))
                            .take(PROMPT_TEAM_PAGES_MAX)
                            .map(|page| page.path.clone())
                            .collect();
                        (team.name.clone(), team.id.to_string(), pages)
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        if summary.trim().is_empty() && handoff.is_none() && team_pages.is_empty() {
            None
        } else {
            Some(MemoryBrief {
                summary,
                handoff,
                team_pages,
            })
        }
    }

    /// Writes `handoffs/task-<number>.md` when a task run finishes with a non-empty result.
    /// Never fails the run: any error is logged and ignored. Never wakes any agent.
    pub(crate) fn write_handoff(&self, company_id: &CompanyId, db: &CompanyDb, run: &Run) {
        let Some(task_id) = &run.task_id else {
            return;
        };
        let Some(result_text) = run
            .result_text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        let task = match db.get_task(task_id) {
            Ok(task) => task,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    run = %run.id,
                    task = %task_id,
                    %error,
                    "could not load task for automatic handoff"
                );
                return;
            }
        };
        let agent = match db.get_agent(&run.agent_id) {
            Ok(agent) => agent,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    run = %run.id,
                    agent = %run.agent_id,
                    %error,
                    "could not load agent for automatic handoff"
                );
                return;
            }
        };
        if agent.trust == AgentTrust::Low {
            return;
        }
        // The handoff goes to the memory the agent uses: its own when it works on its own.
        let scope = MemoryScope::for_agent(&agent);
        // The run's end is recorded before this, so the agent may have been archived since; its
        // own memory then stays as it was (`plan/12` with `plan/14`). A deleted agent's memory is
        // not found by `memory_in`.
        if scope.agent_id().is_some() && agent.archived_at.is_some() {
            return;
        }
        let repo = match self.memory_in(company_id, &scope) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    run = %run.id,
                    %error,
                    "could not open memory to write task handoff"
                );
                return;
            }
        };

        let path = handoff_path(task.number);
        let finished_at = format_utc_ms(run.finished_at.unwrap_or_else(now_ms));
        let outcome = enum_str(&run.status);
        let task_title = sanitize_single_line(&task.title, "untitled");
        let agent_name = sanitize_single_line(&agent.name, "agent");
        let agent_title = sanitize_single_line(&agent.title, "agent");
        let capped_result = truncate_chars(result_text, HANDOFF_RESULT_MAX_CHARS);
        let mut content = String::new();
        let _ = writeln!(content, "# Handoff: Task #{} — {}", task.number, task_title);
        let _ = writeln!(content);
        let _ = writeln!(content, "- Agent: {agent_name} ({agent_title})");
        let _ = writeln!(content, "- Outcome: {outcome}");
        let _ = writeln!(content, "- Finished: {finished_at}");
        let _ = writeln!(content);
        let _ = writeln!(content, "## Result");
        let _ = writeln!(content);
        let _ = writeln!(content, "{capped_result}");

        let message = format!("Handoff for task #{} ({agent_name})", task.number);
        match repo.write(&path, &content, &author_for_system(), &message) {
            Ok(change) => {
                if change.changed {
                    self.publish(company_id, scope.changed(to_core_change(change)));
                }
            }
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    run = %run.id,
                    path = %path,
                    %error,
                    "could not write automatic task handoff"
                );
            }
        }
    }
}

pub fn handoff_path(task_number: i64) -> String {
    format!("handoffs/task-{task_number}.md")
}

pub fn author_for_user() -> Author {
    Author {
        name: "user".into(),
        id: "user".into(),
    }
}

pub fn author_for_system() -> Author {
    Author {
        name: "system".into(),
        id: "system".into(),
    }
}

pub fn author_for_agent(agent: &Agent) -> Author {
    Author {
        name: sanitize_single_line(&agent.name, "agent"),
        id: Actor::Agent(agent.id.clone()).to_string(),
    }
}

pub fn to_core_author(author: Author) -> MemoryAuthor {
    MemoryAuthor {
        name: author.name,
        id: author.id,
    }
}

pub fn to_core_page(page: Page) -> MemoryPage {
    MemoryPage {
        path: page.path,
        title: page.title,
        content: page.content,
        revision: page.revision,
        changed_at: page.changed_at,
        changed_by: page.changed_by.map(to_core_author),
    }
}

pub fn to_core_page_info(info: PageInfo) -> MemoryPageInfo {
    MemoryPageInfo {
        path: info.path,
        title: info.title,
        changed_at: info.changed_at,
        changed_by: info.changed_by.map(to_core_author),
    }
}

pub fn to_core_path_action(action: PathAction) -> MemoryPathAction {
    match action {
        PathAction::Added => MemoryPathAction::Added,
        PathAction::Modified => MemoryPathAction::Modified,
        PathAction::Deleted => MemoryPathAction::Deleted,
    }
}

pub fn to_core_changed_path(changed: ChangedPath) -> MemoryChangedPath {
    MemoryChangedPath {
        path: changed.path,
        action: to_core_path_action(changed.action),
    }
}

pub fn to_core_change(change: Change) -> MemoryChange {
    MemoryChange {
        id: change.id,
        author_name: change.author_name,
        author_id: change.author_id,
        message: change.message,
        changed_at: change.changed_at,
        paths: change.paths.into_iter().map(to_core_changed_path).collect(),
        changed: change.changed,
    }
}

pub fn to_core_snippet_part(part: SnippetPart) -> MemorySnippetPart {
    MemorySnippetPart {
        text: part.text,
        matched: part.matched,
    }
}

pub fn to_core_search_hit(hit: SearchHit) -> MemorySearchHit {
    MemorySearchHit {
        path: hit.path,
        title: hit.title,
        snippet: hit.snippet.into_iter().map(to_core_snippet_part).collect(),
        score: hit.score,
    }
}

pub fn to_core_proposal(proposal: Proposal) -> MemoryProposal {
    MemoryProposal {
        id: proposal.id,
        path: proposal.path,
        content: proposal.content,
        author: to_core_author(proposal.author),
        message: proposal.message,
        created_at: proposal.created_at,
    }
}

fn sanitize_single_line(text: &str, fallback: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| {
            if ch.is_control() || ch == '\u{2028}' || ch == '\u{2029}' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn format_utc_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let hour = sec_of_day / 3600;
    let minute = (sec_of_day % 3600) / 60;
    let second = sec_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's algorithm converting days since 1970-01-01 to `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent's memory is opened only for an agent of the company: an unknown id is refused
    /// before anything is cached or made on disk.
    #[test]
    fn an_unknown_agent_gets_no_memory_slot_and_no_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(zerohead_store::Store::open(dir.path()).unwrap());
        let engine = Engine::new(store.clone(), crate::EngineConfig::default());
        let company = store.create_company("Acme").unwrap();
        let ghost = AgentId::new();
        let result = engine.memory_in(&company.id, &MemoryScope::Agent(ghost.clone()));
        assert!(
            matches!(
                result,
                Err(crate::EngineError::Store(
                    zerohead_store::StoreError::NotFound(_)
                ))
            ),
            "{:?}",
            result.err()
        );
        assert!(lock(&engine.inner.memory).is_empty(), "nothing cached");
        assert!(!agent_memory_dir(&store.company_dir(&company.id), &ghost).exists());
    }

    #[test]
    fn utc_formatting_matches_known_timestamps() {
        assert_eq!(format_utc_ms(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_ms(1_700_000_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_utc_ms(1_709_164_800_000), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn truncate_chars_respects_unicode_boundaries() {
        assert_eq!(truncate_chars("hello", 3), "hel");
        assert_eq!(truncate_chars("héllo 🌍!", 7), "héllo 🌍");
        assert_eq!(truncate_chars("short", 100), "short");
    }
}
