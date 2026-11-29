//! Company memory integration: lazy per-company [`MemoryRepo`] opening, type conversions,
//! prompt summaries and automatic task handoffs.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use zerohead_core::{
    Actor, Agent, AgentTrust, CompanyId, Event, MemoryAuthor, MemoryChange, MemoryChangedPath,
    MemoryPage, MemoryPageInfo, MemoryPathAction, MemoryProposal, MemorySearchHit,
    MemorySnippetPart, Run, Task, enum_str, now_ms,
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

impl Engine {
    /// Opens (lazily) and returns the company's [`MemoryRepo`]. Fails with `NotFound` if the
    /// company is not listed in the install database.
    pub fn memory(&self, company_id: &CompanyId) -> Result<Arc<MemoryRepo>> {
        self.inner.store.get_company(company_id)?;
        let slot = {
            let mut map = lock(&self.inner.memory);
            map.entry(company_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(MemorySlotState::default())))
                .clone()
        };
        let mut guard = lock(&slot);
        if let Some(repo) = guard.repo.as_ref() {
            return Ok(repo.clone());
        }
        let company_dir = self.inner.store.company_dir(company_id);
        let repo = match guard.git_program.as_deref() {
            Some(git) => MemoryRepo::open_with_git(&company_dir, git)?,
            None => MemoryRepo::open(&company_dir)?,
        };
        let repo = Arc::new(repo);
        guard.repo = Some(repo.clone());
        Ok(repo)
    }

    /// Overrides the `git` executable path used for one company's memory repository, so tests can
    /// exercise missing-`git` behavior without mutating the process environment.
    #[doc(hidden)]
    pub fn set_memory_git_for_test(&self, company_id: &CompanyId, git_program: impl Into<PathBuf>) {
        let slot = {
            let mut map = lock(&self.inner.memory);
            map.entry(company_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(MemorySlotState::default())))
                .clone()
        };
        let mut guard = lock(&slot);
        guard.git_program = Some(git_program.into());
        guard.repo = None;
    }

    /// Reads the relevant summary and (when present) the task's handoff for a run's prompt.
    /// Any memory failure is logged and treated as empty so it never prevents a run.
    pub(crate) fn memory_brief(
        &self,
        company_id: &CompanyId,
        task: Option<&Task>,
    ) -> Option<MemoryBrief> {
        let repo = match self.memory(company_id) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    %error,
                    "could not open company memory while building prompt"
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
        let summary = match repo.summary_for(&query, PROMPT_SUMMARY_MAX_CHARS) {
            Ok(summary) => summary,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    %error,
                    "could not build company memory summary for prompt"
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
        if summary.trim().is_empty() && handoff.is_none() {
            None
        } else {
            Some(MemoryBrief { summary, handoff })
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
        let repo = match self.memory(company_id) {
            Ok(repo) => repo,
            Err(error) => {
                tracing::warn!(
                    company = %company_id,
                    run = %run.id,
                    %error,
                    "could not open company memory to write task handoff"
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
                    self.publish(
                        company_id,
                        Event::MemoryChanged {
                            change: to_core_change(change),
                        },
                    );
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
