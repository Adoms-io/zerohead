//! Company memory integration: lazy per-company [`MemoryRepo`] opening, type conversions,
//! and prompt summaries. An agent that works on its own has a memory of
//! its own (`plan/14`); [`MemoryScope`] says which memory is meant, and every run-side use goes
//! through [`MemoryScope::for_agent`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use zerohead_core::{
    Actor, Agent, AgentId, CompanyId, Event, MemoryAuthor, MemoryChange, MemoryChangedPath,
    MemoryPage, MemoryPageInfo, MemoryPathAction, MemoryProposal, MemoryProposalResolution,
    MemorySearchHit, MemorySnippetPart, Task, TaskComment, Team, TeamId,
};
use zerohead_memory::{
    Author, Change, ChangedPath, MemoryRepo, Page, PageInfo, PathAction, Proposal, SearchHit,
    SnippetPart,
};
use zerohead_store::CompanyDb;

use crate::prompt::MemoryBrief;
use crate::{Engine, Result, lock};

/// Character cap for the `summary_for` block included in a run's prompt.
pub(crate) const PROMPT_SUMMARY_MAX_CHARS: usize = 4_000;
/// How many of a team's pages a run's prompt names.
pub(crate) const PROMPT_TEAM_PAGES_MAX: usize = 30;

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

    /// Reads a bounded top-level company memory summary (never private agent memory or
    /// team-private folders) for read-only reference in standalone chat (`plan/42`).
    pub fn company_memory_summary(
        &self,
        company_id: &CompanyId,
        query: &str,
        max_chars: usize,
    ) -> Option<String> {
        let repo = match self.memory_in(company_id, &MemoryScope::Company) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    %error,
                    "could not open company memory for standalone chat"
                );
                return None;
            }
        };
        let shown = |path: &str| team_folder_of(path).is_none();
        match repo.summary_for_paths(query, max_chars, &shown) {
            Ok(summary) if !summary.trim().is_empty() => Some(summary),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    %error,
                    "could not summarize company memory for standalone chat"
                );
                None
            }
        }
    }

    /// Reads the relevant summary for a run's prompt, from the memory the agent uses. Any memory
    /// failure is logged and treated as empty so it never prevents a run.
    pub(crate) fn memory_brief(
        &self,
        company_id: &CompanyId,
        db: &CompanyDb,
        agent: &Agent,
        task: Option<&Task>,
        comments: &[TaskComment],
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
        let mut query = match task {
            Some(task) if !task.description.trim().is_empty() => {
                format!("{}\n{}", task.title, task.description)
            }
            Some(task) => task.title.clone(),
            None => String::new(),
        };
        let mut skill_query = query.clone();
        if !comments.is_empty() {
            let skip = comments.len().saturating_sub(5);
            for comment in &comments[skip..] {
                if !comment.body.trim().is_empty() {
                    if !skill_query.is_empty() {
                        skill_query.push('\n');
                    }
                    skill_query.push_str(comment.body.trim());
                }
            }
        }
        // A team's pages only for those who reach it; none when the teams could not be read.
        let shown = |path: &str| match team_memory {
            Some(team_memory) => team_memory.reaches(path),
            None => team_folder_of(path).is_none(),
        };
        if query.trim().is_empty() {
            query = String::new();
        }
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

        // Progressive disclosure of applicable skills (`plan/33` §3).
        let team_ids: HashSet<String> = team_memory
            .map(|tm| tm.teams.iter().map(|t| t.id.to_string()).collect())
            .unwrap_or_default();
        let mut candidates: Vec<crate::skills::PromptSkillCandidate> = repo
            .list_skills_meta()
            .unwrap_or_else(|error| {
                tracing::warn!(company = %company_id, ?scope, %error, "could not list skills_meta");
                Vec::new()
            })
            .into_iter()
            .filter(|meta| shown(&meta.path))
            .map(|meta| {
                let is_team_scoped = zerohead_memory::skill_team_id(&meta.path).is_some();
                crate::skills::PromptSkillCandidate {
                    path: meta.path.clone(),
                    meta,
                    is_team_scoped,
                }
            })
            .collect();

        if scope == MemoryScope::Company
            && let Ok(sources) = db.list_skill_sources()
        {
            for source in sources {
                if let Some(tid) = &source.team_id
                    && !team_ids.contains(tid.as_str())
                {
                    continue;
                }
                match crate::skills::scan_external_folder(Path::new(&source.path)) {
                    Ok(files) => {
                        for file in files {
                            let ext_path = format!("external/{}/{}.md", source.slug, file.slug);
                            let mut meta = file.parsed.meta;
                            meta.path = ext_path.clone();
                            candidates.push(crate::skills::PromptSkillCandidate {
                                path: ext_path,
                                meta,
                                is_team_scoped: source.team_id.is_some(),
                            });
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            company = %company_id,
                            source = %source.slug,
                            %error,
                            "could not scan external skill source while building prompt"
                        );
                    }
                }
            }
        }

        let fts_scores: HashMap<String, f64> = if skill_query.trim().is_empty() {
            HashMap::new()
        } else {
            repo.search_skills(&skill_query, 40)
                .unwrap_or_default()
                .into_iter()
                .collect()
        };
        let skills = crate::skills::select_prompt_skills(
            candidates,
            agent,
            &team_ids,
            &skill_query,
            &fts_scores,
        );

        if summary.trim().is_empty() && team_pages.is_empty() && skills.is_empty() {
            None
        } else {
            Some(MemoryBrief {
                summary,
                team_pages,
                skills,
            })
        }
    }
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
    fn truncate_chars_respects_unicode_boundaries() {
        assert_eq!(truncate_chars("hello", 3), "hel");
        assert_eq!(truncate_chars("héllo 🌍!", 7), "héllo 🌍");
        assert_eq!(truncate_chars("short", 100), "short");
    }
}
