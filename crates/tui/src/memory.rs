//! Memory screen (Milestone 6): pages list, readable Markdown view, inline create/edit editor,
//! confirmed delete, search, change feed + diff + confirmed undo, and confirmed proposals review.
//! Pure state and validation; no IO or drawing.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zerohead_core::rpc::{
    MemoryApproveParams, MemoryChangeDiffParams, MemoryChangesParams, MemoryChangesResult,
    MemoryDeleteParams, MemoryReadParams, MemoryRejectParams, MemorySearchParams, MemoryUndoParams,
    MemoryWriteParams, MemoryWriteResult,
};
use zerohead_core::{
    Agent, CompanyId, ErrorCode, MemoryChange, MemoryPage, MemoryPageInfo, MemoryProposal,
    MemorySearchHit, SkillSummary, SkillsListParams,
};

pub const SKILLS_API_LEVEL: u32 = 35;

use crate::browse::Call;
use crate::keys::{WritesOnPress, clamp_index, cycle, edit_line, enter_next, held_confirm};

pub const WRITABLE_FOLDERS: [(&str, &str); 3] = [
    ("decisions", "decisions/ — Decisions"),
    ("skills", "skills/ — Skills"),
    ("knowledge", "knowledge/ — Knowledge"),
];

pub const STALE_PROPOSAL_MESSAGE: &str =
    "This page changed after the proposal was made. Reject it and let the agent propose again.";

/// The most text one page may hold in the editor (the server has its own limit).
const MAX_PAGE_CHARS: usize = 200_000;

const KNOWN_FOLDERS: [&str; 6] = [
    "decisions",
    "skills",
    "knowledge",
    "handoffs",
    "notes",
    "people",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryTab {
    #[default]
    Pages,
    Skills,
    Search,
    Changes,
    Proposals,
}

#[derive(Debug, Clone)]
pub struct FolderGroup<'a> {
    pub folder: String,
    pub label: String,
    pub pages: Vec<&'a MemoryPageInfo>,
}

fn memory_folder(path: &str) -> &str {
    match path.find('/') {
        Some(idx) if idx > 0 => &path[..idx],
        _ => "other",
    }
}

pub fn group_pages_by_folder(pages: &[MemoryPageInfo]) -> Vec<FolderGroup<'_>> {
    let mut buckets: HashMap<&str, Vec<&MemoryPageInfo>> = HashMap::new();
    for page in pages {
        buckets
            .entry(memory_folder(&page.path))
            .or_default()
            .push(page);
    }
    let mut entries: Vec<(&str, Vec<&MemoryPageInfo>)> = buckets.into_iter().collect();
    entries.sort_by(|(a, _), (b, _)| {
        let ra = KNOWN_FOLDERS.iter().position(|f| f == a).unwrap_or(100);
        let rb = KNOWN_FOLDERS.iter().position(|f| f == b).unwrap_or(100);
        ra.cmp(&rb).then_with(|| a.cmp(b))
    });
    entries
        .into_iter()
        .map(|(folder, mut list)| {
            list.sort_by(|a, b| a.path.cmp(&b.path));
            let label = if folder == "other" {
                "Other".to_owned()
            } else {
                format!("{folder}/")
            };
            FolderGroup {
                folder: folder.to_owned(),
                label,
                pages: list,
            }
        })
        .collect()
}

pub fn flat_pages(pages: &[MemoryPageInfo]) -> Vec<&MemoryPageInfo> {
    group_pages_by_folder(pages)
        .into_iter()
        .flat_map(|g| g.pages)
        .collect()
}

/// Normalizes a new page filename inside a folder, matching `normalizeNewMemoryPath` in `web/src/lib/memory.ts`.
pub fn normalize_new_memory_path(folder: &str, file_name: &str) -> Result<String, String> {
    let clean_folder = folder.trim().trim_matches('/');
    let mut clean_name = file_name.trim().trim_start_matches('/').to_owned();
    if clean_name.is_empty() {
        return Err("File name is required.".into());
    }
    if clean_name.contains('\\') || clean_name.contains("..") {
        return Err("File name cannot contain backslashes or parent paths (..).".into());
    }
    if !clean_name.ends_with(".md") {
        clean_name.push_str(".md");
    }
    for seg in clean_name.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.starts_with('.')
            || seg
                .chars()
                .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err("File name contains invalid path characters.".into());
        }
    }
    Ok(format!("{clean_folder}/{clean_name}"))
}

pub fn format_memory_author(author_id: &str, author_name: &str, agents: &[Agent]) -> String {
    if author_id == "user" {
        return "You".into();
    }
    if author_id == "system" {
        return "zerohead".into();
    }
    if let Some(id) = author_id.strip_prefix("agent:") {
        if let Some(agent) = agents.iter().find(|a| a.id.as_str() == id) {
            return agent.name.clone();
        }
        if !author_name.trim().is_empty() {
            return author_name.trim().to_owned();
        }
        let short: String = id.chars().take(8).collect();
        return format!("Agent {short}");
    }
    if !author_name.trim().is_empty() {
        author_name.trim().to_owned()
    } else {
        author_id.to_owned()
    }
}

pub fn is_handoff_path(path: &str) -> bool {
    path.starts_with("handoffs/")
}

// ---- Helpers ---------------------------------------------------------------

fn line_start(chars: &[char], at: usize) -> usize {
    chars[..at]
        .iter()
        .rposition(|c| *c == '\n')
        .map_or(0, |i| i + 1)
}

fn line_end(chars: &[char], at: usize) -> usize {
    chars[at..]
        .iter()
        .position(|c| *c == '\n')
        .map_or(chars.len(), |i| at + i)
}

/// Edits the page text at `cursor` (a character count). Returns true when the key was text work.
fn edit_content(text: &mut String, cursor: &mut usize, key: KeyEvent, max_chars: usize) -> bool {
    let mut chars: Vec<char> = text.chars().collect();
    let at = (*cursor).min(chars.len());
    let mut next = at;
    let mut changed = false;
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        if key.code != KeyCode::Char('u') {
            return false;
        }
        // Ctrl-U clears from the start of this line to the cursor.
        let start = line_start(&chars, at);
        chars.drain(start..at);
        next = start;
        changed = true;
    } else if key.modifiers.contains(KeyModifiers::ALT) {
        return false;
    } else {
        match key.code {
            KeyCode::Enter if chars.len() < max_chars => {
                chars.insert(at, '\n');
                next = at + 1;
                changed = true;
            }
            KeyCode::Char(ch) if !ch.is_control() && chars.len() < max_chars => {
                chars.insert(at, ch);
                next = at + 1;
                changed = true;
            }
            KeyCode::Enter | KeyCode::Char(_) => {}
            KeyCode::Backspace if at > 0 => {
                chars.remove(at - 1);
                next = at - 1;
                changed = true;
            }
            KeyCode::Delete if at < chars.len() => {
                chars.remove(at);
                changed = true;
            }
            KeyCode::Backspace | KeyCode::Delete => {}
            KeyCode::Left => next = at.saturating_sub(1),
            KeyCode::Right => next = (at + 1).min(chars.len()),
            KeyCode::Home => next = line_start(&chars, at),
            KeyCode::End => next = line_end(&chars, at),
            KeyCode::Up => {
                let start = line_start(&chars, at);
                if start > 0 {
                    let col = at - start;
                    let prev_end = start - 1;
                    let prev_start = line_start(&chars, prev_end);
                    next = prev_start + col.min(prev_end - prev_start);
                }
            }
            KeyCode::Down => {
                let end = line_end(&chars, at);
                if end < chars.len() {
                    let col = at - line_start(&chars, at);
                    let next_start = end + 1;
                    let next_end = line_end(&chars, next_start);
                    next = next_start + col.min(next_end - next_start);
                }
            }
            _ => return false,
        }
    }
    if changed {
        *text = chars.into_iter().collect();
    }
    *cursor = next;
    true
}

// ---- Inline page editor (create & edit) ------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorFocus {
    Folder,
    FileName,
    Content,
    Note,
    Save,
    LoadNew,
    KeepEditing,
    SaveAnyway,
    Cancel,
}

impl WritesOnPress for EditorFocus {
    fn writes(self) -> bool {
        matches!(self, Self::Save | Self::SaveAnyway | Self::LoadNew)
    }
}

/// The page changed (or was deleted) while it was being edited. The owner's text is never
/// touched until they choose: load the new version, keep editing, or save over it.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorConflict {
    /// The page was deleted; "Save anyway" then recreates it.
    pub deleted: bool,
    /// The newest version, once it has been read.
    pub latest: Option<MemoryPage>,
    pub fetching: bool,
    pub fetch_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MemoryEditor {
    pub company_id: CompanyId,
    pub creating: bool,
    pub folder_index: usize,
    /// The teams' folders New page offers after the company's (`teams/<id>`, its label).
    pub team_folders: Vec<(String, String)>,
    /// How each team's folder is said (`teams/<id>` to `teams/Design`), for "Will be saved as".
    pub team_words: Vec<(String, String)>,
    pub file_name: String,
    pub path: String,
    pub base_revision: String,
    pub content: String,
    /// Where typing lands, as a count of characters into `content`.
    pub cursor: usize,
    /// The text as it was loaded, to tell whether Esc would throw work away.
    pub original: String,
    pub note: String,
    pub preview: bool,
    pub focus: EditorFocus,
    pub error: Option<String>,
    pub conflict: Option<EditorConflict>,
    /// One Esc on unsaved work only warns; a second Esc discards.
    pub esc_armed: bool,
    /// "Load new version" asks first, as the app does: `Some(false)` is the question with Keep
    /// editing chosen, `Some(true)` with Load chosen. Nothing is replaced until Load is pressed.
    pub confirm_load: Option<bool>,
    pub submitting: bool,
    pub held: bool,
}

impl MemoryEditor {
    pub fn new_create(company_id: CompanyId) -> Self {
        Self::new_create_with_teams(company_id, &[])
    }

    /// New page, offering each team's folder after the company's (plan/22).
    pub fn new_create_with_teams(company_id: CompanyId, teams: &[zerohead_core::Team]) -> Self {
        let mut team_folders: Vec<(String, String)> = teams
            .iter()
            .map(|team| {
                let path = crate::teams::team_path(team, teams);
                (
                    format!("teams/{}", team.id),
                    format!("teams/{}/ — {path}'s memory", team.name),
                )
            })
            .collect();
        team_folders.sort_by(|a, b| a.1.cmp(&b.1));
        let team_words = teams
            .iter()
            .map(|team| (format!("teams/{}", team.id), format!("teams/{}", team.name)))
            .collect();
        Self {
            company_id,
            creating: true,
            folder_index: 0,
            team_folders,
            team_words,
            file_name: String::new(),
            path: String::new(),
            base_revision: "absent".into(),
            content: String::new(),
            cursor: 0,
            original: String::new(),
            note: String::new(),
            preview: false,
            focus: EditorFocus::FileName,
            error: None,
            conflict: None,
            esc_armed: false,
            confirm_load: None,
            submitting: false,
            held: false,
        }
    }

    pub fn new_edit(company_id: CompanyId, page: &MemoryPage) -> Self {
        Self {
            company_id,
            creating: false,
            folder_index: 0,
            team_folders: Vec::new(),
            team_words: Vec::new(),
            file_name: String::new(),
            path: page.path.clone(),
            base_revision: page.revision.clone(),
            content: page.content.clone(),
            cursor: page.content.chars().count(),
            original: page.content.clone(),
            note: String::new(),
            preview: false,
            focus: EditorFocus::Content,
            error: None,
            conflict: None,
            esc_armed: false,
            confirm_load: None,
            submitting: false,
            held: false,
        }
    }

    fn folder(&self) -> (String, String) {
        WRITABLE_FOLDERS
            .get(self.folder_index)
            .map(|(id, label)| ((*id).to_owned(), (*label).to_owned()))
            .or_else(|| {
                self.team_folders
                    .get(self.folder_index - WRITABLE_FOLDERS.len())
                    .cloned()
            })
            .unwrap_or_else(|| ("decisions".into(), "decisions/ — Decisions".into()))
    }

    pub fn folder_id(&self) -> String {
        self.folder().0
    }

    pub fn folder_label(&self) -> String {
        self.folder().1
    }

    /// A new page's path as the owner reads it: a team's folder by its team's name.
    pub fn path_words(&self, path: &str) -> String {
        for (id, words) in &self.team_words {
            if let Some(rest) = path.strip_prefix(id.as_str())
                && rest.starts_with('/')
            {
                return format!("{words}{rest}");
            }
        }
        path.to_owned()
    }

    fn folder_count(&self) -> usize {
        WRITABLE_FOLDERS.len() + self.team_folders.len()
    }

    /// Unsaved work: text changed, a note written, or a new page already named.
    pub fn is_dirty(&self) -> bool {
        self.content != self.original
            || !self.note.trim().is_empty()
            || (self.creating && !self.file_name.trim().is_empty())
    }

    fn focus_ring(&self) -> Vec<EditorFocus> {
        let mut ring = Vec::new();
        if self.creating {
            ring.extend([EditorFocus::Folder, EditorFocus::FileName]);
        }
        ring.extend([EditorFocus::Content, EditorFocus::Note]);
        match &self.conflict {
            None => ring.push(EditorFocus::Save),
            Some(conflict) => {
                if conflict.latest.is_some() {
                    ring.push(EditorFocus::LoadNew);
                }
                ring.push(EditorFocus::KeepEditing);
                if conflict.deleted || conflict.latest.is_some() {
                    ring.push(EditorFocus::SaveAnyway);
                }
            }
        }
        ring.push(EditorFocus::Cancel);
        ring
    }
}

// ---- Confirmation dialogs --------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletePageConfirm {
    pub path: String,
    pub base_revision: Option<String>,
    /// Starts false (Cancel) so Enter cannot delete accidentally.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoChangeConfirm {
    pub change_id: String,
    pub message: String,
    /// Starts false (Cancel) so Enter cannot undo accidentally.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalConfirmFocus {
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalDecisionConfirm {
    pub proposal_id: String,
    pub path: String,
    pub approve: bool,
    /// Starts on Cancel so an accidental Enter never decides.
    pub focus: ProposalConfirmFocus,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum MemoryOverlay {
    Editor(Box<MemoryEditor>),
    Delete(DeletePageConfirm),
    Undo(UndoChangeConfirm),
    ProposalDecision(ProposalDecisionConfirm),
}

// ---- Memory screen state ---------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Memory {
    pub tab: MemoryTab,
    pub page_index: usize,
    pub open_path: Option<String>,
    pub return_tab: MemoryTab,
    pub pages_cache: HashMap<String, MemoryPage>,
    pub page_loading: Option<String>,
    pub page_error: Option<String>,
    /// The open page was changed (or deleted) by someone else after it was read; `r` reloads it.
    pub page_stale: bool,
    // Search
    pub search_input: String,
    pub search_focused: bool,
    pub search_query: String,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_hits: Vec<MemorySearchHit>,
    pub search_index: usize,
    // Changes
    pub changes_path_filter: Option<String>,
    pub changes: Vec<MemoryChange>,
    pub changes_loaded: bool,
    pub changes_loading: bool,
    pub changes_error: Option<String>,
    pub changes_next_before: Option<String>,
    pub change_index: usize,
    pub open_change: Option<String>,
    pub diffs_cache: HashMap<String, String>,
    pub diff_loading: Option<String>,
    pub diff_error: Option<String>,
    // Proposals
    pub proposal_index: usize,
    pub open_proposal: Option<String>,
    pub proposal_raw: bool,
    // Skills (`plan/33`, API level 34)
    pub skills: Vec<SkillSummary>,
    pub skills_loaded: bool,
    pub skills_loading: bool,
    pub skills_error: Option<String>,
    pub skill_index: usize,
    // Overlay
    pub overlay: Option<MemoryOverlay>,
}

impl Memory {
    pub fn leave_subscreen(&mut self) {
        self.open_path = None;
        self.open_change = None;
        self.open_proposal = None;
        self.overlay = None;
        self.search_focused = false;
    }

    pub fn open_proposals_tab(&mut self, select_id: Option<&str>) {
        self.open_path = None;
        self.open_change = None;
        self.overlay = None;
        self.search_focused = false;
        self.tab = MemoryTab::Proposals;
        self.open_proposal = select_id.map(str::to_owned);
    }

    /// A `memory.changed` event: keep what is on screen honest without asking the server again.
    /// A loaded feed gets the change at the top; a page that is open is marked stale; every other
    /// cached page is dropped so the next open reads it fresh.
    pub fn note_changed(&mut self, change: &MemoryChange) {
        if self.changes_loaded
            && self
                .changes_path_filter
                .as_deref()
                .is_none_or(|filter| change.paths.iter().any(|p| p.path == filter))
            && !self.changes.iter().any(|c| c.id == change.id)
        {
            self.changes.insert(0, change.clone());
            if self.change_index > 0 || self.open_change.is_some() {
                self.change_index += 1;
            }
        }
        for touched in &change.paths {
            if self.open_path.as_deref() == Some(touched.path.as_str()) {
                self.page_stale = true;
            } else {
                self.pages_cache.remove(&touched.path);
            }
        }
        self.skills_loaded = false;
    }

    pub fn is_capturing_text(&self) -> bool {
        self.overlay.is_some() || (self.tab == MemoryTab::Search && self.search_focused)
    }

    pub fn is_viewing_detail(&self) -> bool {
        self.overlay.is_none()
            && (self.open_path.is_some()
                || self.open_change.is_some()
                || self.open_proposal.is_some())
    }
}

pub struct MemoryView<'a> {
    pub company_id: &'a CompanyId,
    pub pages: &'a [MemoryPageInfo],
    pub proposals: &'a [MemoryProposal],
    pub agents: &'a [Agent],
    /// The teams whose folders New page offers (plan/22): empty below `TEAM_MEMORY_API_LEVEL`.
    pub teams: &'a [zerohead_core::Team],
    /// Whether the server supports Company Skills (`SKILLS_API_LEVEL = 35`).
    pub skills_supported: bool,
}

#[derive(Debug, Clone)]
pub enum MemoryEffect {
    Handled,
    ClearNotice,
    Calls(Vec<Call>),
    /// `r`: reload the company snapshot, and these reads for what is open.
    Reload(Vec<Call>),
}

pub fn sorted_proposals(proposals: &[MemoryProposal]) -> Vec<&MemoryProposal> {
    let mut list: Vec<&MemoryProposal> = proposals.iter().collect();
    list.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

// ---- Key dispatch ----------------------------------------------------------

pub fn on_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> Option<MemoryEffect> {
    if let Some(id) = mem.open_proposal.as_deref()
        && !view.proposals.iter().any(|p| p.id == id)
    {
        mem.open_proposal = None;
    }

    if mem.overlay.is_some() {
        return Some(overlay_key(mem, key, view));
    }

    if mem.tab == MemoryTab::Search && mem.search_focused && mem.open_path.is_none() {
        return Some(search_input_key(mem, key, view));
    }

    if mem.open_path.is_some() {
        return page_view_key(mem, key, view);
    }
    if mem.open_change.is_some() {
        return change_detail_key(mem, key);
    }
    if mem.open_proposal.is_some() {
        return proposal_detail_key(mem, key, view);
    }

    // Sub-tab shortcuts when on a list view
    match key.code {
        KeyCode::Char('r') => {
            return Some(MemoryEffect::Reload(reload_active(mem, view.company_id)));
        }
        KeyCode::Char('p') => {
            mem.tab = MemoryTab::Pages;
            mem.search_focused = false;
            return Some(MemoryEffect::Handled);
        }
        KeyCode::Char('s') if view.skills_supported => {
            mem.tab = MemoryTab::Skills;
            mem.search_focused = false;
            let calls = ensure_skills_loaded(mem, view.company_id);
            return Some(if calls.is_empty() {
                MemoryEffect::Handled
            } else {
                MemoryEffect::Calls(calls)
            });
        }
        KeyCode::Char('/') => {
            mem.tab = MemoryTab::Search;
            mem.search_focused = true;
            return Some(MemoryEffect::Handled);
        }
        KeyCode::Char('h') => {
            mem.tab = MemoryTab::Changes;
            mem.search_focused = false;
            let calls = ensure_changes_loaded(mem, view.company_id);
            return Some(if calls.is_empty() {
                MemoryEffect::Handled
            } else {
                MemoryEffect::Calls(calls)
            });
        }
        KeyCode::Char('v') => {
            mem.tab = MemoryTab::Proposals;
            mem.search_focused = false;
            return Some(MemoryEffect::Handled);
        }
        _ => {}
    }

    match mem.tab {
        MemoryTab::Pages => pages_list_key(mem, key, view),
        MemoryTab::Skills => skills_list_key(mem, key, view),
        MemoryTab::Search => search_results_key(mem, key, view),
        MemoryTab::Changes => changes_list_key(mem, key, view),
        MemoryTab::Proposals => proposals_list_key(mem, key, view),
    }
}

pub fn ensure_skills_loaded(mem: &mut Memory, company_id: &CompanyId) -> Vec<Call> {
    if mem.skills_loaded || mem.skills_loading {
        return Vec::new();
    }
    mem.skills_loading = true;
    mem.skills_error = None;
    vec![Call::LoadSkills(SkillsListParams {
        company_id: company_id.clone(),
        agent_id: None,
        team_id: None,
        include_external: Some(true),
    })]
}

pub fn skills_loaded(mem: &mut Memory, result: Result<Vec<SkillSummary>, String>) {
    mem.skills_loading = false;
    match result {
        Ok(list) => {
            mem.skills = list;
            mem.skills_loaded = true;
            mem.skills_error = None;
            clamp_index(&mut mem.skill_index, mem.skills.len());
        }
        Err(err) => {
            mem.skills_error = Some(err);
        }
    }
}

fn skills_list_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> Option<MemoryEffect> {
    let len = mem.skills.len();
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            mem.skill_index = (mem.skill_index + 1).min(len.saturating_sub(1));
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            mem.skill_index = mem.skill_index.saturating_sub(1);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Enter => {
            let Some(skill) = mem.skills.get(mem.skill_index) else {
                return Some(MemoryEffect::Handled);
            };
            let path = skill.path.clone();
            let is_external = skill.read_only || path.starts_with("external/");
            mem.return_tab = MemoryTab::Skills;
            mem.open_path = Some(path.clone());
            mem.page_loading = Some(path.clone());
            mem.page_error = None;
            mem.page_stale = false;
            if is_external {
                Some(MemoryEffect::Calls(vec![Call::ReadSkill(
                    zerohead_core::SkillsGetParams {
                        company_id: view.company_id.clone(),
                        path,
                        agent_id: None,
                    },
                )]))
            } else {
                Some(MemoryEffect::Calls(vec![Call::ReadMemoryPage(
                    MemoryReadParams {
                        company_id: view.company_id.clone(),
                        path,
                        agent_id: None,
                    },
                )]))
            }
        }
        _ => None,
    }
}

pub fn ensure_changes_loaded(mem: &mut Memory, company_id: &CompanyId) -> Vec<Call> {
    if mem.changes_loaded || mem.changes_loading {
        return Vec::new();
    }
    mem.changes_loading = true;
    mem.changes_error = None;
    vec![Call::LoadMemoryChanges(MemoryChangesParams {
        company_id: company_id.clone(),
        limit: Some(50),
        before: None,
        path: mem.changes_path_filter.clone(),
        agent_id: None,
    })]
}

pub fn reload_active(mem: &mut Memory, company_id: &CompanyId) -> Vec<Call> {
    let mut calls = Vec::new();
    if let Some(path) = mem.open_path.clone() {
        mem.page_loading = Some(path.clone());
        mem.page_error = None;
        mem.page_stale = false;
        if path.starts_with("external/") {
            calls.push(Call::ReadSkill(zerohead_core::SkillsGetParams {
                company_id: company_id.clone(),
                path,
                agent_id: None,
            }));
        } else {
            calls.push(Call::ReadMemoryPage(MemoryReadParams {
                company_id: company_id.clone(),
                path,
                agent_id: None,
            }));
        }
    }
    if mem.tab == MemoryTab::Changes && !mem.changes_loading {
        mem.changes_loading = true;
        mem.changes_error = None;
        calls.push(Call::LoadMemoryChanges(MemoryChangesParams {
            company_id: company_id.clone(),
            limit: Some(50),
            before: None,
            path: mem.changes_path_filter.clone(),
            agent_id: None,
        }));
    }
    if mem.tab == MemoryTab::Skills && !mem.skills_loading {
        mem.skills_loading = true;
        mem.skills_error = None;
        calls.push(Call::LoadSkills(SkillsListParams {
            company_id: company_id.clone(),
            agent_id: None,
            team_id: None,
            include_external: Some(true),
        }));
    }
    calls
}

fn open_page(
    mem: &mut Memory,
    path: String,
    return_tab: MemoryTab,
    company_id: &CompanyId,
) -> MemoryEffect {
    mem.return_tab = return_tab;
    mem.open_path = Some(path.clone());
    mem.page_error = None;
    mem.page_stale = false;
    mem.page_loading = Some(path.clone());
    MemoryEffect::Calls(vec![Call::ReadMemoryPage(MemoryReadParams {
        company_id: company_id.clone(),
        path,
        agent_id: None,
    })])
}

fn pages_list_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> Option<MemoryEffect> {
    let flat = flat_pages(view.pages);
    clamp_index(&mut mem.page_index, flat.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if mem.page_index + 1 < flat.len() {
                mem.page_index += 1;
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            mem.page_index = mem.page_index.saturating_sub(1);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Enter => {
            if let Some(page) = flat.get(mem.page_index) {
                Some(open_page(
                    mem,
                    page.path.clone(),
                    MemoryTab::Pages,
                    view.company_id,
                ))
            } else {
                Some(MemoryEffect::Handled)
            }
        }
        KeyCode::Char('n') => {
            mem.overlay = Some(MemoryOverlay::Editor(Box::new(
                MemoryEditor::new_create_with_teams(view.company_id.clone(), view.teams),
            )));
            Some(MemoryEffect::Handled)
        }
        KeyCode::Esc => Some(MemoryEffect::ClearNotice),
        _ => None,
    }
}

fn page_view_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> Option<MemoryEffect> {
    let path = mem.open_path.clone()?;
    // Edit and Delete work on the page as it was read last. Until that read has come back, or
    // while the page is known to have changed, they wait, so a stale revision is never sent.
    let current = mem.page_loading.is_none() && !mem.page_stale && mem.page_error.is_none();
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            mem.open_path = None;
            mem.page_stale = false;
            mem.tab = mem.return_tab;
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('r') => Some(MemoryEffect::Reload(reload_active(mem, view.company_id))),
        KeyCode::Char('e') | KeyCode::Char('x') if !current || path.starts_with("external/") => {
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('e') => {
            if let Some(page) = mem.pages_cache.get(&path).cloned() {
                mem.overlay = Some(MemoryOverlay::Editor(Box::new(MemoryEditor::new_edit(
                    view.company_id.clone(),
                    &page,
                ))));
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('x') => {
            let base_revision = mem.pages_cache.get(&path).map(|p| p.revision.clone());
            mem.overlay = Some(MemoryOverlay::Delete(DeletePageConfirm {
                path,
                base_revision,
                focus_confirm: false,
                submitting: false,
                held: false,
                error: None,
            }));
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('h') => {
            mem.open_path = None;
            mem.tab = MemoryTab::Changes;
            mem.changes_path_filter = Some(path.clone());
            mem.changes.clear();
            mem.changes_loaded = false;
            mem.changes_loading = true;
            mem.changes_error = None;
            mem.change_index = 0;
            Some(MemoryEffect::Calls(vec![Call::LoadMemoryChanges(
                MemoryChangesParams {
                    company_id: view.company_id.clone(),
                    limit: Some(50),
                    before: None,
                    path: Some(path),
                    agent_id: None,
                },
            )]))
        }
        _ => None,
    }
}

fn search_input_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> MemoryEffect {
    match key.code {
        KeyCode::Esc => {
            mem.search_focused = false;
            MemoryEffect::Handled
        }
        KeyCode::Enter => {
            let query = mem.search_input.trim().to_owned();
            mem.search_focused = false;
            if query.is_empty() {
                mem.search_query.clear();
                mem.search_hits.clear();
                mem.search_error = None;
                return MemoryEffect::Handled;
            }
            mem.search_query = query.clone();
            mem.search_loading = true;
            mem.search_error = None;
            mem.search_index = 0;
            MemoryEffect::Calls(vec![Call::SearchMemory(MemorySearchParams {
                company_id: view.company_id.clone(),
                query,
                limit: Some(50),
                agent_id: None,
            })])
        }
        _ => {
            edit_line(&mut mem.search_input, key, 200);
            MemoryEffect::Handled
        }
    }
}

fn search_results_key(
    mem: &mut Memory,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> Option<MemoryEffect> {
    clamp_index(&mut mem.search_index, mem.search_hits.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if mem.search_index + 1 < mem.search_hits.len() {
                mem.search_index += 1;
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            mem.search_index = mem.search_index.saturating_sub(1);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Enter => {
            if let Some(hit) = mem.search_hits.get(mem.search_index) {
                Some(open_page(
                    mem,
                    hit.path.clone(),
                    MemoryTab::Search,
                    view.company_id,
                ))
            } else {
                mem.search_focused = true;
                Some(MemoryEffect::Handled)
            }
        }
        KeyCode::Char('x') if !mem.search_query.is_empty() || !mem.search_input.is_empty() => {
            mem.search_input.clear();
            mem.search_query.clear();
            mem.search_hits.clear();
            mem.search_error = None;
            mem.search_index = 0;
            Some(MemoryEffect::Handled)
        }
        KeyCode::Esc => Some(MemoryEffect::ClearNotice),
        _ => None,
    }
}

fn changes_list_key(
    mem: &mut Memory,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> Option<MemoryEffect> {
    clamp_index(&mut mem.change_index, mem.changes.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if mem.change_index + 1 < mem.changes.len() {
                mem.change_index += 1;
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            mem.change_index = mem.change_index.saturating_sub(1);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Enter => {
            let Some(change) = mem.changes.get(mem.change_index) else {
                return Some(MemoryEffect::Handled);
            };
            let id = change.id.clone();
            mem.open_change = Some(id.clone());
            mem.diff_error = None;
            if mem.diffs_cache.contains_key(&id) {
                Some(MemoryEffect::Handled)
            } else {
                mem.diff_loading = Some(id.clone());
                Some(MemoryEffect::Calls(vec![Call::LoadMemoryDiff(
                    MemoryChangeDiffParams {
                        company_id: view.company_id.clone(),
                        change_id: id,
                        agent_id: None,
                    },
                )]))
            }
        }
        KeyCode::Char('u') => {
            if let Some(change) = mem.changes.get(mem.change_index) {
                mem.overlay = Some(MemoryOverlay::Undo(UndoChangeConfirm {
                    change_id: change.id.clone(),
                    message: change.message.clone(),
                    focus_confirm: false,
                    submitting: false,
                    held: false,
                    error: None,
                }));
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('L') => {
            if let Some(before) = mem.changes_next_before.clone()
                && !mem.changes_loading
            {
                mem.changes_loading = true;
                return Some(MemoryEffect::Calls(vec![Call::LoadMemoryChanges(
                    MemoryChangesParams {
                        company_id: view.company_id.clone(),
                        limit: Some(50),
                        before: Some(before),
                        path: mem.changes_path_filter.clone(),
                        agent_id: None,
                    },
                )]));
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('x') if mem.changes_path_filter.is_some() => {
            mem.changes_path_filter = None;
            mem.changes.clear();
            mem.changes_loaded = false;
            mem.changes_loading = true;
            mem.changes_error = None;
            mem.change_index = 0;
            Some(MemoryEffect::Calls(vec![Call::LoadMemoryChanges(
                MemoryChangesParams {
                    company_id: view.company_id.clone(),
                    limit: Some(50),
                    before: None,
                    path: None,
                    agent_id: None,
                },
            )]))
        }
        KeyCode::Esc => Some(MemoryEffect::ClearNotice),
        _ => None,
    }
}

fn change_detail_key(mem: &mut Memory, key: KeyEvent) -> Option<MemoryEffect> {
    let change_id = mem.open_change.clone()?;
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            mem.open_change = None;
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('u') => {
            let msg = mem
                .changes
                .iter()
                .find(|c| c.id == change_id)
                .map(|c| c.message.clone())
                .unwrap_or_else(|| change_id.clone());
            mem.overlay = Some(MemoryOverlay::Undo(UndoChangeConfirm {
                change_id,
                message: msg,
                focus_confirm: false,
                submitting: false,
                held: false,
                error: None,
            }));
            Some(MemoryEffect::Handled)
        }
        _ => None,
    }
}

fn proposals_list_key(
    mem: &mut Memory,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> Option<MemoryEffect> {
    let list = sorted_proposals(view.proposals);
    clamp_index(&mut mem.proposal_index, list.len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            if mem.proposal_index + 1 < list.len() {
                mem.proposal_index += 1;
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            mem.proposal_index = mem.proposal_index.saturating_sub(1);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Enter => {
            if let Some(p) = list.get(mem.proposal_index) {
                mem.open_proposal = Some(p.id.clone());
                mem.proposal_raw = false;
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('a') => {
            if let Some(p) = list.get(mem.proposal_index) {
                open_proposal_confirm(mem, p, true);
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('d') => {
            if let Some(p) = list.get(mem.proposal_index) {
                open_proposal_confirm(mem, p, false);
            }
            Some(MemoryEffect::Handled)
        }
        KeyCode::Esc => Some(MemoryEffect::ClearNotice),
        _ => None,
    }
}

fn proposal_detail_key(
    mem: &mut Memory,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> Option<MemoryEffect> {
    let id = mem.open_proposal.as_deref()?;
    let prop = view.proposals.iter().find(|p| p.id == id)?;
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            mem.open_proposal = None;
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('g') => {
            mem.proposal_raw = !mem.proposal_raw;
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('a') => {
            open_proposal_confirm(mem, prop, true);
            Some(MemoryEffect::Handled)
        }
        KeyCode::Char('d') => {
            open_proposal_confirm(mem, prop, false);
            Some(MemoryEffect::Handled)
        }
        _ => None,
    }
}

fn open_proposal_confirm(mem: &mut Memory, proposal: &MemoryProposal, approve: bool) {
    mem.overlay = Some(MemoryOverlay::ProposalDecision(ProposalDecisionConfirm {
        proposal_id: proposal.id.clone(),
        path: proposal.path.clone(),
        approve,
        focus: ProposalConfirmFocus::Cancel,
        submitting: false,
        held: false,
        error: None,
    }));
}

// ---- Overlay key handlers --------------------------------------------------

fn overlay_key(mem: &mut Memory, key: KeyEvent, view: &MemoryView<'_>) -> MemoryEffect {
    let Some(overlay) = mem.overlay.take() else {
        return MemoryEffect::Handled;
    };
    match overlay {
        MemoryOverlay::Editor(ed) => editor_key(mem, *ed, key),
        MemoryOverlay::Delete(c) => delete_key(mem, c, key, view),
        MemoryOverlay::Undo(c) => undo_key(mem, c, key, view),
        MemoryOverlay::ProposalDecision(c) => proposal_decision_key(mem, c, key, view),
    }
}

fn is_press(code: KeyCode) -> bool {
    matches!(code, KeyCode::Enter | KeyCode::Char(' '))
}

/// Closes the editor, unless it holds unsaved work and has not been warned yet.
fn try_close_editor(mem: &mut Memory, mut ed: MemoryEditor) -> MemoryEffect {
    if ed.is_dirty() && !ed.esc_armed {
        ed.esc_armed = true;
        mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
    }
    MemoryEffect::Handled
}

fn editor_key(mem: &mut Memory, mut ed: MemoryEditor, key: KeyEvent) -> MemoryEffect {
    if ed.submitting || held_confirm(&mut ed.held, key.code) {
        mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
        return MemoryEffect::Handled;
    }
    if let Some(load) = ed.confirm_load {
        match key.code {
            KeyCode::Esc => ed.confirm_load = None,
            code if is_toggle(code) => ed.confirm_load = Some(!load),
            code if is_press(code) => {
                ed.confirm_load = None;
                if load && let Some(page) = ed.conflict.take().and_then(|c| c.latest) {
                    ed.content = page.content.clone();
                    ed.cursor = ed.content.chars().count();
                    ed.original = page.content;
                    ed.base_revision = page.revision;
                    ed.error = None;
                    ed.focus = EditorFocus::Content;
                    // The same held press must not type into the text that was just loaded.
                    ed.held = true;
                }
            }
            _ => {}
        }
        mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
        return MemoryEffect::Handled;
    }
    if key.code == KeyCode::Esc {
        return try_close_editor(mem, ed);
    }
    ed.esc_armed = false;
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p') {
        ed.preview = !ed.preview;
        mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
        return MemoryEffect::Handled;
    }

    let ring = ed.focus_ring();
    if !ring.contains(&ed.focus) {
        ed.focus = EditorFocus::Content;
    }
    let idx = ring.iter().position(|f| *f == ed.focus).unwrap_or(0);
    match key.code {
        KeyCode::Tab => {
            ed.focus = ring[(idx + 1) % ring.len()];
            mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
            return MemoryEffect::Handled;
        }
        KeyCode::BackTab => {
            ed.focus = ring[idx.checked_sub(1).unwrap_or(ring.len() - 1)];
            mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
            return MemoryEffect::Handled;
        }
        _ => {}
    }

    match ed.focus {
        EditorFocus::Folder => match key.code {
            KeyCode::Left | KeyCode::Char('h') => {
                ed.folder_index = cycle(ed.folder_index, ed.folder_count(), false);
                ed.error = None;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                ed.folder_index = cycle(ed.folder_index, ed.folder_count(), true);
                ed.error = None;
            }
            KeyCode::Enter => {
                ed.focus = EditorFocus::FileName;
            }
            _ => {}
        },
        EditorFocus::FileName => {
            if key.code == KeyCode::Enter {
                ed.focus = EditorFocus::Content;
            } else if edit_line(&mut ed.file_name, key, 200) {
                ed.error = None;
            }
        }
        EditorFocus::Content => {
            if !ed.preview && edit_content(&mut ed.content, &mut ed.cursor, key, MAX_PAGE_CHARS) {
                ed.error = None;
            }
        }
        EditorFocus::Note => {
            // Enter never moves onto Save, Load new version or Save anyway: Tab goes there.
            if key.code == KeyCode::Enter {
                ed.focus = enter_next(ed.focus, ring[(idx + 1) % ring.len()]);
            } else if edit_line(&mut ed.note, key, 300) {
                ed.error = None;
            }
        }
        EditorFocus::Save if is_press(key.code) => {
            let base = ed.base_revision.clone();
            return submit_write(mem, ed, base);
        }
        EditorFocus::SaveAnyway if is_press(key.code) => {
            let base = match &ed.conflict {
                Some(c) if c.deleted => "absent".to_owned(),
                Some(c) => match &c.latest {
                    Some(page) => page.revision.clone(),
                    None => ed.base_revision.clone(),
                },
                None => ed.base_revision.clone(),
            };
            return submit_write(mem, ed, base);
        }
        EditorFocus::LoadNew if is_press(key.code) => {
            // Asks first; the owner's text stays until Load new version is pressed in the question.
            ed.confirm_load = Some(false);
        }
        EditorFocus::KeepEditing if is_press(key.code) => {
            ed.conflict = None;
            ed.error = None;
            ed.focus = EditorFocus::Content;
        }
        EditorFocus::Cancel if is_press(key.code) => {
            return try_close_editor(mem, ed);
        }
        _ => {}
    }

    mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
    MemoryEffect::Handled
}

/// Sends `memory.write` once for this press. The editor stays open, locked, until the answer.
fn submit_write(mem: &mut Memory, mut ed: MemoryEditor, base_revision: String) -> MemoryEffect {
    let target_path = if ed.creating {
        match normalize_new_memory_path(&ed.folder_id(), &ed.file_name) {
            Ok(p) => p,
            Err(err) => {
                ed.error = Some(err);
                mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
                return MemoryEffect::Handled;
            }
        }
    } else {
        ed.path.clone()
    };
    ed.path = target_path.clone();
    ed.error = None;
    ed.submitting = true;
    ed.held = true;
    let note = ed.note.trim();
    let params = MemoryWriteParams {
        company_id: ed.company_id.clone(),
        path: target_path,
        content: ed.content.clone(),
        message: (!note.is_empty()).then(|| note.to_owned()),
        base_revision: Some(base_revision),
        agent_id: None,
    };
    mem.overlay = Some(MemoryOverlay::Editor(Box::new(ed)));
    MemoryEffect::Calls(vec![Call::WriteMemoryPage(params)])
}

/// The two-button confirmation keys shared by Delete, Undo and the proposal decision.
fn is_toggle(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('h')
            | KeyCode::Char('l')
    )
}

fn delete_key(
    mem: &mut Memory,
    mut confirm: DeletePageConfirm,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> MemoryEffect {
    if confirm.submitting || held_confirm(&mut confirm.held, key.code) {
        mem.overlay = Some(MemoryOverlay::Delete(confirm));
        return MemoryEffect::Handled;
    }
    match key.code {
        KeyCode::Esc => MemoryEffect::Handled,
        code if is_toggle(code) => {
            confirm.focus_confirm = !confirm.focus_confirm;
            mem.overlay = Some(MemoryOverlay::Delete(confirm));
            MemoryEffect::Handled
        }
        code if is_press(code) => {
            if !confirm.focus_confirm {
                return MemoryEffect::Handled;
            }
            confirm.submitting = true;
            confirm.held = true;
            confirm.error = None;
            let params = MemoryDeleteParams {
                company_id: view.company_id.clone(),
                path: confirm.path.clone(),
                message: None,
                base_revision: confirm.base_revision.clone(),
                agent_id: None,
            };
            mem.overlay = Some(MemoryOverlay::Delete(confirm));
            MemoryEffect::Calls(vec![Call::DeleteMemoryPage(params)])
        }
        _ => {
            mem.overlay = Some(MemoryOverlay::Delete(confirm));
            MemoryEffect::Handled
        }
    }
}

fn undo_key(
    mem: &mut Memory,
    mut confirm: UndoChangeConfirm,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> MemoryEffect {
    if confirm.submitting || held_confirm(&mut confirm.held, key.code) {
        mem.overlay = Some(MemoryOverlay::Undo(confirm));
        return MemoryEffect::Handled;
    }
    match key.code {
        KeyCode::Esc => MemoryEffect::Handled,
        code if is_toggle(code) => {
            confirm.focus_confirm = !confirm.focus_confirm;
            mem.overlay = Some(MemoryOverlay::Undo(confirm));
            MemoryEffect::Handled
        }
        code if is_press(code) => {
            if !confirm.focus_confirm {
                return MemoryEffect::Handled;
            }
            confirm.submitting = true;
            confirm.held = true;
            confirm.error = None;
            let params = MemoryUndoParams {
                company_id: view.company_id.clone(),
                change_id: confirm.change_id.clone(),
                agent_id: None,
            };
            mem.overlay = Some(MemoryOverlay::Undo(confirm));
            MemoryEffect::Calls(vec![Call::UndoMemoryChange(params)])
        }
        _ => {
            mem.overlay = Some(MemoryOverlay::Undo(confirm));
            MemoryEffect::Handled
        }
    }
}

fn proposal_decision_key(
    mem: &mut Memory,
    mut confirm: ProposalDecisionConfirm,
    key: KeyEvent,
    view: &MemoryView<'_>,
) -> MemoryEffect {
    if confirm.submitting || held_confirm(&mut confirm.held, key.code) {
        mem.overlay = Some(MemoryOverlay::ProposalDecision(confirm));
        return MemoryEffect::Handled;
    }
    match key.code {
        KeyCode::Esc => MemoryEffect::Handled,
        code if is_toggle(code) => {
            confirm.focus = match confirm.focus {
                ProposalConfirmFocus::Cancel => ProposalConfirmFocus::Confirm,
                ProposalConfirmFocus::Confirm => ProposalConfirmFocus::Cancel,
            };
            mem.overlay = Some(MemoryOverlay::ProposalDecision(confirm));
            MemoryEffect::Handled
        }
        code if is_press(code) => {
            if confirm.focus == ProposalConfirmFocus::Cancel {
                return MemoryEffect::Handled;
            }
            confirm.submitting = true;
            confirm.held = true;
            confirm.error = None;
            // The app's Reject sends only the company and the proposal; so does this.
            let call = if confirm.approve {
                Call::ApproveMemoryProposal(MemoryApproveParams {
                    company_id: view.company_id.clone(),
                    proposal_id: confirm.proposal_id.clone(),
                    agent_id: None,
                })
            } else {
                Call::RejectMemoryProposal(MemoryRejectParams {
                    company_id: view.company_id.clone(),
                    proposal_id: confirm.proposal_id.clone(),
                    reason: None,
                    agent_id: None,
                })
            };
            mem.overlay = Some(MemoryOverlay::ProposalDecision(confirm));
            MemoryEffect::Calls(vec![call])
        }
        _ => {
            mem.overlay = Some(MemoryOverlay::ProposalDecision(confirm));
            MemoryEffect::Handled
        }
    }
}

// ---- Result handlers -------------------------------------------------------

pub fn page_read_finished(
    mem: &mut Memory,
    path: &str,
    result: Result<MemoryPage, (Option<ErrorCode>, String)>,
) {
    if mem.page_loading.as_deref() == Some(path) {
        mem.page_loading = None;
    }
    // An editor waiting to learn what changed under it.
    if let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_mut()
        && ed.path == path
        && let Some(conflict) = ed.conflict.as_mut()
        && conflict.fetching
    {
        conflict.fetching = false;
        match &result {
            Ok(page) => conflict.latest = Some(page.clone()),
            Err((Some(ErrorCode::NotFound), _)) => conflict.deleted = true,
            Err((_, msg)) => {
                conflict.fetch_error = Some(if msg.trim().is_empty() {
                    "Could not load the latest version of this page.".into()
                } else {
                    msg.clone()
                });
            }
        }
    }
    match result {
        Ok(page) => {
            if mem.open_path.as_deref() == Some(path) {
                mem.page_error = None;
            }
            mem.pages_cache.insert(page.path.clone(), page);
        }
        Err((code, msg)) => {
            if code == Some(ErrorCode::NotFound) {
                mem.pages_cache.remove(path);
            }
            if mem.open_path.as_deref() == Some(path) {
                mem.page_error = Some(if msg.trim().is_empty() {
                    "Could not load memory page.".into()
                } else {
                    msg
                });
            }
        }
    }
}

/// What a finished `memory.write` asks the app to do: a notice (success), and reads to send.
/// A conflict on an edit sends one read of the page, to see what is there now.
pub struct WriteOutcome {
    pub notice: Option<String>,
    pub calls: Vec<Call>,
}

pub fn page_written_finished(
    mem: &mut Memory,
    path: &str,
    creating: bool,
    result: Result<MemoryWriteResult, (Option<ErrorCode>, String)>,
) -> WriteOutcome {
    // The editor knows whether this is a new page; the call's base revision does not: Save
    // anyway on a page deleted under the editor also sends "absent".
    let creating = match &mem.overlay {
        Some(MemoryOverlay::Editor(ed)) => ed.creating,
        _ => creating,
    };
    match result {
        Ok(written) => {
            let mut calls = Vec::new();
            if let Some(MemoryOverlay::Editor(ed)) = mem.overlay.take() {
                let title = ed
                    .content
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("# ").map(str::trim))
                    .filter(|t| !t.is_empty())
                    .unwrap_or(path)
                    .to_owned();
                calls.push(Call::ReadMemoryPage(MemoryReadParams {
                    company_id: ed.company_id.clone(),
                    path: path.to_owned(),
                    agent_id: None,
                }));
                mem.pages_cache.insert(
                    path.to_owned(),
                    MemoryPage {
                        path: path.to_owned(),
                        title,
                        content: ed.content,
                        revision: written.revision.clone(),
                        changed_at: Some(written.change.changed_at),
                        changed_by: Some(zerohead_core::MemoryAuthor {
                            name: written.change.author_name.clone(),
                            id: written.change.author_id.clone(),
                        }),
                    },
                );
            }
            mem.open_path = Some(path.to_owned());
            mem.return_tab = MemoryTab::Pages;
            mem.tab = MemoryTab::Pages;
            mem.page_error = None;
            mem.page_stale = false;
            mem.page_loading = (!calls.is_empty()).then(|| path.to_owned());
            mem.changes_loaded = false;
            let notice = if creating {
                format!("Created {path}.")
            } else if written.change.changed {
                "Page saved.".into()
            } else {
                "No changes to save — content is unchanged.".into()
            };
            WriteOutcome {
                notice: Some(notice),
                calls,
            }
        }
        Err((code, msg)) => {
            let mut calls = Vec::new();
            if let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_mut() {
                ed.submitting = false;
                if code == Some(ErrorCode::Conflict) && creating {
                    ed.error = Some(format!(
                        "A page already exists at {path}. Choose a different file name, or open the existing page to edit it."
                    ));
                } else if code == Some(ErrorCode::Conflict) {
                    // The text stays exactly as typed. Ask what is there now.
                    ed.error = None;
                    ed.conflict = Some(EditorConflict {
                        deleted: false,
                        latest: None,
                        fetching: true,
                        fetch_error: None,
                    });
                    ed.focus = EditorFocus::Content;
                    calls.push(Call::ReadMemoryPage(MemoryReadParams {
                        company_id: ed.company_id.clone(),
                        path: path.to_owned(),
                        agent_id: None,
                    }));
                } else {
                    ed.error = Some(if msg.trim().is_empty() {
                        "Could not save page.".into()
                    } else {
                        msg
                    });
                }
            }
            WriteOutcome {
                notice: None,
                calls,
            }
        }
    }
}

pub fn page_deleted_finished(
    mem: &mut Memory,
    path: &str,
    result: Result<MemoryChange, (Option<ErrorCode>, String)>,
) -> Option<String> {
    match result {
        Ok(_) => {
            if matches!(mem.overlay, Some(MemoryOverlay::Delete(_))) {
                mem.overlay = None;
            }
            mem.pages_cache.remove(path);
            if mem.open_path.as_deref() == Some(path) {
                mem.open_path = None;
                mem.page_stale = false;
                mem.tab = MemoryTab::Pages;
            }
            mem.changes_loaded = false;
            Some(format!("Deleted {path}."))
        }
        Err((code, msg)) => {
            if code == Some(ErrorCode::Conflict) {
                mem.page_stale = true;
            }
            if let Some(MemoryOverlay::Delete(c)) = mem.overlay.as_mut() {
                c.submitting = false;
                c.error = Some(if code == Some(ErrorCode::Conflict) {
                    "This page changed since you opened it. Reload the page before deleting.".into()
                } else if msg.trim().is_empty() {
                    "Could not delete page.".into()
                } else {
                    msg
                });
            }
            None
        }
    }
}

pub fn search_finished(
    mem: &mut Memory,
    query: &str,
    result: Result<Vec<MemorySearchHit>, String>,
) {
    if mem.search_query != query {
        return;
    }
    mem.search_loading = false;
    match result {
        Ok(hits) => {
            mem.search_hits = hits;
            mem.search_error = None;
            mem.search_index = 0;
        }
        Err(msg) => {
            mem.search_error = Some(if msg.trim().is_empty() {
                "Could not search memory.".into()
            } else {
                msg
            });
        }
    }
}

pub fn changes_loaded(
    mem: &mut Memory,
    append: bool,
    path: Option<&str>,
    result: Result<MemoryChangesResult, String>,
) {
    if mem.changes_path_filter.as_deref() != path {
        return;
    }
    mem.changes_loading = false;
    match result {
        Ok(res) => {
            if append {
                for change in res.changes {
                    if !mem.changes.iter().any(|c| c.id == change.id) {
                        mem.changes.push(change);
                    }
                }
            } else {
                mem.changes = res.changes;
                clamp_index(&mut mem.change_index, mem.changes.len());
            }
            mem.changes_next_before = res.next_before;
            mem.changes_loaded = true;
            mem.changes_error = None;
        }
        Err(msg) => {
            mem.changes_error = Some(if msg.trim().is_empty() {
                "Could not load the memory change feed.".into()
            } else {
                msg
            });
        }
    }
}

pub fn diff_loaded(mem: &mut Memory, change_id: &str, result: Result<String, String>) {
    if mem.diff_loading.as_deref() == Some(change_id) {
        mem.diff_loading = None;
    }
    match result {
        Ok(diff) => {
            mem.diff_error = None;
            mem.diffs_cache.insert(change_id.to_owned(), diff);
        }
        Err(msg) => {
            if mem.open_change.as_deref() == Some(change_id) {
                mem.diff_error = Some(if msg.trim().is_empty() {
                    "Could not load this change's diff.".into()
                } else {
                    msg
                });
            }
        }
    }
}

pub fn undo_finished(
    mem: &mut Memory,
    company_id: &CompanyId,
    result: Result<MemoryChange, (Option<ErrorCode>, String)>,
) -> Option<(String, Vec<Call>)> {
    match result {
        Ok(_) => {
            if matches!(mem.overlay, Some(MemoryOverlay::Undo(_))) {
                mem.overlay = None;
            }
            mem.open_change = None;
            mem.changes_loaded = false;
            mem.changes_loading = true;
            mem.pages_cache.clear();
            let call = Call::LoadMemoryChanges(MemoryChangesParams {
                company_id: company_id.clone(),
                limit: Some(50),
                before: None,
                path: mem.changes_path_filter.clone(),
                agent_id: None,
            });
            Some((
                "Change undone. A new undo entry has been added to the feed.".into(),
                vec![call],
            ))
        }
        Err((code, msg)) => {
            if let Some(MemoryOverlay::Undo(c)) = mem.overlay.as_mut() {
                c.submitting = false;
                c.error = Some(if code == Some(ErrorCode::Conflict) {
                    "This change cannot be undone because later changes conflict with it. Everything was left as it was."
                        .into()
                } else if msg.trim().is_empty() {
                    "Could not undo this change.".into()
                } else {
                    msg
                });
            }
            None
        }
    }
}

pub fn proposal_approved(
    mem: &mut Memory,
    proposal_id: &str,
    result: Result<MemoryChange, (Option<ErrorCode>, String)>,
) -> Option<String> {
    match result {
        Ok(_) => {
            let path = match mem.overlay.take() {
                Some(MemoryOverlay::ProposalDecision(c)) => c.path,
                other => {
                    mem.overlay = other;
                    String::new()
                }
            };
            if mem.open_proposal.as_deref() == Some(proposal_id) {
                mem.open_proposal = None;
            }
            mem.changes_loaded = false;
            mem.pages_cache.remove(&path);
            Some(if path.is_empty() {
                "Approved proposal.".into()
            } else {
                format!("Approved proposal for {path}.")
            })
        }
        Err((code, msg)) => {
            if let Some(MemoryOverlay::ProposalDecision(c)) = mem.overlay.as_mut() {
                c.submitting = false;
                c.error = Some(if code == Some(ErrorCode::Conflict) {
                    STALE_PROPOSAL_MESSAGE.into()
                } else if msg.trim().is_empty() {
                    "Could not approve proposal.".into()
                } else {
                    msg
                });
            }
            None
        }
    }
}

pub fn proposal_rejected(
    mem: &mut Memory,
    proposal_id: &str,
    result: Result<(), String>,
) -> Option<String> {
    match result {
        Ok(()) => {
            let path = match mem.overlay.take() {
                Some(MemoryOverlay::ProposalDecision(c)) => c.path,
                other => {
                    mem.overlay = other;
                    String::new()
                }
            };
            if mem.open_proposal.as_deref() == Some(proposal_id) {
                mem.open_proposal = None;
            }
            Some(if path.is_empty() {
                "Rejected proposal.".into()
            } else {
                format!("Rejected proposal for {path}.")
            })
        }
        Err(msg) => {
            if let Some(MemoryOverlay::ProposalDecision(c)) = mem.overlay.as_mut() {
                c.submitting = false;
                c.error = Some(if msg.trim().is_empty() {
                    "Could not reject proposal.".into()
                } else {
                    msg
                });
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{MemoryAuthor, MemoryChangedPath, MemoryPathAction};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn page_info(path: &str, title: &str) -> MemoryPageInfo {
        MemoryPageInfo {
            path: path.into(),
            title: title.into(),
            changed_at: Some(100_000),
            changed_by: Some(MemoryAuthor {
                name: "You".into(),
                id: "user".into(),
            }),
        }
    }

    fn page(path: &str, content: &str, revision: &str) -> MemoryPage {
        MemoryPage {
            path: path.into(),
            title: "Stack".into(),
            content: content.into(),
            revision: revision.into(),
            changed_at: Some(1),
            changed_by: None,
        }
    }

    fn proposal(id: &str, path: &str, created_at: i64) -> MemoryProposal {
        MemoryProposal {
            id: id.into(),
            path: path.into(),
            content: "# Notes\nDetails".into(),
            author: MemoryAuthor {
                name: "Grace".into(),
                id: "agent:a2".into(),
            },
            message: "Add deployment notes".into(),
            created_at,
        }
    }

    fn change(id: &str, path: &str) -> MemoryChange {
        MemoryChange {
            id: id.into(),
            author_name: "You".into(),
            author_id: "user".into(),
            message: "Update stack".into(),
            changed_at: 10,
            paths: vec![MemoryChangedPath {
                path: path.into(),
                action: MemoryPathAction::Modified,
            }],
            changed: true,
        }
    }

    fn write_result(change_id: &str, path: &str) -> MemoryWriteResult {
        MemoryWriteResult {
            change: change(change_id, path),
            revision: "rev-new".into(),
        }
    }

    fn view<'a>(
        company: &'a CompanyId,
        pages: &'a [MemoryPageInfo],
        proposals: &'a [MemoryProposal],
    ) -> MemoryView<'a> {
        MemoryView {
            company_id: company,
            pages,
            proposals,
            agents: &[],
            teams: &[],
            skills_supported: true,
        }
    }

    fn press(mem: &mut Memory, v: &MemoryView<'_>, code: KeyCode) -> Option<MemoryEffect> {
        on_key(mem, key(code), v)
    }

    fn type_text(mem: &mut Memory, v: &MemoryView<'_>, text: &str) {
        for ch in text.chars() {
            press(mem, v, KeyCode::Char(ch));
        }
    }

    fn calls_of(effect: Option<MemoryEffect>) -> Vec<Call> {
        match effect {
            Some(MemoryEffect::Calls(calls)) => calls,
            other => panic!("expected calls, got {other:?}"),
        }
    }

    fn is_handled(effect: Option<MemoryEffect>) -> bool {
        matches!(effect, Some(MemoryEffect::Handled))
    }

    fn editing(path: &str, content: &str, revision: &str) -> Memory {
        let mut mem = Memory {
            open_path: Some(path.into()),
            ..Memory::default()
        };
        mem.pages_cache
            .insert(path.into(), page(path, content, revision));
        mem
    }

    #[test]
    fn groups_pages_in_canonical_folder_order_and_normalizes_paths() {
        let pages = vec![
            page_info("handoffs/task-1.md", "Task 1"),
            page_info("knowledge/arch.md", "Arch"),
            page_info("decisions/stack.md", "Stack"),
            page_info("skills/rust.md", "Rust"),
            page_info("notes.md", "Loose"),
        ];
        let groups = group_pages_by_folder(&pages);
        let order: Vec<&str> = groups.iter().map(|g| g.folder.as_str()).collect();
        assert_eq!(
            order,
            vec!["decisions", "skills", "knowledge", "handoffs", "other"]
        );

        assert_eq!(
            normalize_new_memory_path("decisions", "stack-choices").unwrap(),
            "decisions/stack-choices.md"
        );
        assert!(normalize_new_memory_path("decisions", "").is_err());
        assert!(normalize_new_memory_path("decisions", "../escape.md").is_err());
        assert!(normalize_new_memory_path("decisions", ".hidden.md").is_err());
        assert!(normalize_new_memory_path("decisions", "a\\b.md").is_err());
        assert!(normalize_new_memory_path("decisions", "what?.md").is_err());
    }

    #[test]
    fn the_owner_makes_a_page_in_a_teams_folder() {
        let company = CompanyId::from("c1");
        let teams = [zerohead_core::Team {
            id: zerohead_core::TeamId::from("t1"),
            name: "Design".into(),
            parent_agent_id: None,
            parent_team_id: None,
            created_at: 1,
            updated_at: 1,
        }];
        let v = MemoryView {
            teams: &teams,
            ..view(&company, &[], &[])
        };
        let mut mem = Memory::default();
        press(&mut mem, &v, KeyCode::Char('n'));
        press(&mut mem, &v, KeyCode::BackTab); // Folder
        // decisions, skills, knowledge, then Design's folder.
        for _ in 0..3 {
            press(&mut mem, &v, KeyCode::Right);
        }
        let Some(MemoryOverlay::Editor(ed)) = &mem.overlay else {
            panic!("no editor");
        };
        assert_eq!(ed.folder_id(), "teams/t1");
        assert_eq!(ed.folder_label(), "teams/Design/ — Design's memory");
        assert_eq!(ed.path_words("teams/t1/brand.md"), "teams/Design/brand.md");
        press(&mut mem, &v, KeyCode::Enter); // FileName
        type_text(&mut mem, &v, "brand");
        press(&mut mem, &v, KeyCode::Enter); // Content
        type_text(&mut mem, &v, "# Brand");
        press(&mut mem, &v, KeyCode::Tab); // Note
        press(&mut mem, &v, KeyCode::Tab); // Save
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        let [Call::WriteMemoryPage(params)] = calls.as_slice() else {
            panic!("expected one write, got {calls:?}");
        };
        assert_eq!(params.path, "teams/t1/brand.md");
        // One more Right goes back to the first folder.
        let mut mem = Memory::default();
        press(&mut mem, &v, KeyCode::Char('n'));
        press(&mut mem, &v, KeyCode::BackTab);
        for _ in 0..4 {
            press(&mut mem, &v, KeyCode::Right);
        }
        let Some(MemoryOverlay::Editor(ed)) = &mem.overlay else {
            panic!("no editor");
        };
        assert_eq!(ed.folder_id(), "decisions");
    }

    #[test]
    fn create_sends_one_write_per_press_and_a_held_enter_sends_nothing_more() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = Memory::default();
        press(&mut mem, &v, KeyCode::Char('n'));
        assert!(matches!(mem.overlay, Some(MemoryOverlay::Editor(ref e)) if e.creating));
        // An empty file name is refused on the machine: nothing is sent.
        press(&mut mem, &v, KeyCode::Tab); // Content
        press(&mut mem, &v, KeyCode::Tab); // Note
        press(&mut mem, &v, KeyCode::Tab); // Save
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        assert!(matches!(
            mem.overlay,
            Some(MemoryOverlay::Editor(ref e)) if e.error.as_deref() == Some("File name is required.") && !e.submitting
        ));

        // Name it, write something, and press Save.
        press(&mut mem, &v, KeyCode::BackTab); // Note
        press(&mut mem, &v, KeyCode::BackTab); // Content
        press(&mut mem, &v, KeyCode::BackTab); // FileName
        type_text(&mut mem, &v, "arch-notes");
        press(&mut mem, &v, KeyCode::Enter); // to Content
        type_text(&mut mem, &v, "# Arch");
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter))); // a newline, never a send
        press(&mut mem, &v, KeyCode::Tab); // Note
        type_text(&mut mem, &v, "first notes");
        press(&mut mem, &v, KeyCode::Tab); // Save
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        let [Call::WriteMemoryPage(params)] = calls.as_slice() else {
            panic!("expected one write, got {calls:?}");
        };
        assert_eq!(params.path, "decisions/arch-notes.md");
        assert_eq!(params.base_revision.as_deref(), Some("absent"));
        assert_eq!(params.content, "# Arch\n");
        assert_eq!(params.message.as_deref(), Some("first notes"));

        // While the call is out, and while the key is held, nothing more is sent.
        for code in [KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter] {
            assert!(is_handled(press(&mut mem, &v, code)));
        }
        // It fails (the page exists). Held Enter still sends nothing.
        let outcome = page_written_finished(
            &mut mem,
            "decisions/arch-notes.md",
            true,
            Err((Some(ErrorCode::Conflict), "exists".into())),
        );
        assert!(outcome.calls.is_empty() && outcome.notice.is_none());
        assert!(matches!(
            mem.overlay,
            Some(MemoryOverlay::Editor(ref e)) if !e.submitting && e.error.as_deref().is_some_and(|m| m.starts_with("A page already exists"))
        ));
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        // Any other key ends the hold. Then one press sends once more.
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::BackTab);
        let retry = calls_of(press(&mut mem, &v, KeyCode::Enter));
        assert_eq!(retry.len(), 1);
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
    }

    #[test]
    fn a_created_page_opens_and_is_read_back() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = Memory::default();
        press(&mut mem, &v, KeyCode::Char('n'));
        type_text(&mut mem, &v, "arch");
        press(&mut mem, &v, KeyCode::Tab);
        type_text(&mut mem, &v, "# Architecture");
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        let outcome = page_written_finished(
            &mut mem,
            "decisions/arch.md",
            true,
            Ok(write_result("abc", "decisions/arch.md")),
        );
        assert_eq!(
            outcome.notice.as_deref(),
            Some("Created decisions/arch.md.")
        );
        assert!(matches!(
            outcome.calls.as_slice(),
            [Call::ReadMemoryPage(_)]
        ));
        assert!(mem.overlay.is_none());
        assert_eq!(mem.open_path.as_deref(), Some("decisions/arch.md"));
        assert_eq!(mem.pages_cache["decisions/arch.md"].title, "Architecture");
    }

    #[test]
    fn edit_sends_the_revision_it_read_and_waits_while_the_page_is_loading_or_stale() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "# Stack\nold", "rev1");
        mem.page_loading = Some("decisions/stack.md".into());
        // Until the read comes back, e does nothing.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Char('e'))));
        assert!(mem.overlay.is_none());
        assert!(is_handled(press(&mut mem, &v, KeyCode::Char('x'))));
        assert!(mem.overlay.is_none());
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "# Stack\nold", "rev1")),
        );
        // A change by someone else marks it stale; r reads it again.
        mem.note_changed(&change("c9", "decisions/stack.md"));
        assert!(mem.page_stale);
        assert!(is_handled(press(&mut mem, &v, KeyCode::Char('e'))));
        assert!(mem.overlay.is_none());
        let reload = press(&mut mem, &v, KeyCode::Char('r'));
        assert!(matches!(
            reload,
            Some(MemoryEffect::Reload(ref c)) if matches!(c.as_slice(), [Call::ReadMemoryPage(_)])
        ));
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "# Stack\nnewer", "rev2")),
        );
        assert!(!mem.page_stale);

        press(&mut mem, &v, KeyCode::Char('e'));
        type_text(&mut mem, &v, "!");
        press(&mut mem, &v, KeyCode::Tab); // Note
        press(&mut mem, &v, KeyCode::Tab); // Save
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        let [Call::WriteMemoryPage(params)] = calls.as_slice() else {
            panic!("expected one write");
        };
        assert_eq!(params.path, "decisions/stack.md");
        assert_eq!(params.base_revision.as_deref(), Some("rev2"));
        assert_eq!(params.content, "# Stack\nnewer!");
        assert_eq!(params.message, None);
    }

    #[test]
    fn a_conflict_keeps_the_text_and_offers_load_keep_or_save_anyway() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        type_text(&mut mem, &v, "+edit");
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        calls_of(press(&mut mem, &v, KeyCode::Enter));

        // The server says the page moved on. One read is sent; the text is untouched.
        let outcome = page_written_finished(
            &mut mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        assert!(matches!(
            outcome.calls.as_slice(),
            [Call::ReadMemoryPage(_)]
        ));
        let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
            panic!("editor stays open");
        };
        assert_eq!(ed.content, "mine+edit");
        assert!(ed.conflict.as_ref().is_some_and(|c| c.fetching));
        // Save is gone while we do not know what is there: Enter sends nothing.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Tab)));
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));

        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "theirs", "rev7")),
        );
        let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
            panic!("editor stays open");
        };
        assert!(
            ed.conflict
                .as_ref()
                .is_some_and(|c| c.latest.is_some() && !c.fetching)
        );

        // Walk to Save anyway: it sends once, on top of the newest revision.
        loop {
            let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
                panic!("editor stays open");
            };
            if ed.focus == EditorFocus::SaveAnyway {
                break;
            }
            press(&mut mem, &v, KeyCode::Tab);
        }
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        let [Call::WriteMemoryPage(params)] = calls.as_slice() else {
            panic!("expected one write");
        };
        assert_eq!(params.base_revision.as_deref(), Some("rev7"));
        assert_eq!(params.content, "mine+edit");
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));

        // Load the new version instead: the text is replaced, with no call.
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        type_text(&mut mem, &v, "+edit");
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        page_written_finished(
            &mut mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "theirs", "rev7")),
        );
        press(&mut mem, &v, KeyCode::Tab); // Note
        press(&mut mem, &v, KeyCode::Tab); // Load new version
        press(&mut mem, &v, KeyCode::Enter); // asks first
        press(&mut mem, &v, KeyCode::Tab); // Load new version, in the question
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
            panic!("editor stays open");
        };
        assert_eq!(
            (ed.content.as_str(), ed.base_revision.as_str()),
            ("theirs", "rev7")
        );
        assert!(ed.conflict.is_none());
    }

    #[test]
    fn a_page_deleted_under_the_editor_can_be_written_again_on_top_of_absent() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        page_written_finished(
            &mut mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Err((Some(ErrorCode::NotFound), "no such page".into())),
        );
        loop {
            let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
                panic!("editor stays open");
            };
            if ed.focus == EditorFocus::SaveAnyway {
                break;
            }
            press(&mut mem, &v, KeyCode::Tab);
        }
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        let [Call::WriteMemoryPage(params)] = calls.as_slice() else {
            panic!("expected one write");
        };
        assert_eq!(params.base_revision.as_deref(), Some("absent"));
    }

    fn conflicted_editor(mem: &mut Memory, v: &MemoryView<'_>) {
        press(mem, v, KeyCode::Char('e'));
        type_text(mem, v, "+edit");
        press(mem, v, KeyCode::Tab);
        press(mem, v, KeyCode::Tab);
        calls_of(press(mem, v, KeyCode::Enter));
        page_written_finished(
            mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        page_read_finished(
            mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "theirs", "rev7")),
        );
    }

    fn editor_content(mem: &Memory) -> String {
        let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
            panic!("editor is open");
        };
        ed.content.clone()
    }

    #[test]
    fn a_held_enter_in_the_note_field_never_saves_or_replaces_the_draft() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        type_text(&mut mem, &v, "+edit");
        press(&mut mem, &v, KeyCode::Tab); // Note
        for repeat in 0..30 {
            assert!(
                is_handled(press(&mut mem, &v, KeyCode::Enter)),
                "repeat {repeat} left the Note field and sent"
            );
        }
        // The same inside a conflict: the draft survives a held Enter.
        press(&mut mem, &v, KeyCode::Tab); // Save
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        page_written_finished(
            &mut mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(page("decisions/stack.md", "theirs", "rev7")),
        );
        press(&mut mem, &v, KeyCode::Tab); // Note
        for repeat in 0..30 {
            assert!(
                is_handled(press(&mut mem, &v, KeyCode::Enter)),
                "repeat {repeat} left the Note field and sent"
            );
        }
        assert_eq!(editor_content(&mem), "mine+edit");
    }

    #[test]
    fn load_new_version_asks_first_and_keeps_the_text_until_confirmed() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        conflicted_editor(&mut mem, &v);
        press(&mut mem, &v, KeyCode::Tab); // Note
        press(&mut mem, &v, KeyCode::Tab); // Load new version
        // One press only asks. The owner's text is still there.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        assert_eq!(editor_content(&mem), "mine+edit");
        // The question starts on Keep editing: Enter keeps the text.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        assert_eq!(editor_content(&mem), "mine+edit");
        // Ask again, move to the confirming button, and load once.
        press(&mut mem, &v, KeyCode::Enter);
        assert_eq!(editor_content(&mem), "mine+edit");
        press(&mut mem, &v, KeyCode::Tab);
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        let Some(MemoryOverlay::Editor(ed)) = mem.overlay.as_ref() else {
            panic!("editor stays open");
        };
        assert_eq!(
            (ed.content.as_str(), ed.base_revision.as_str()),
            ("theirs", "rev7")
        );
        assert!(ed.conflict.is_none());
    }

    #[test]
    fn save_anyway_on_a_deleted_page_says_saved_not_created() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "mine", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        page_written_finished(
            &mut mem,
            "decisions/stack.md",
            false,
            Err((Some(ErrorCode::Conflict), "stale".into())),
        );
        page_read_finished(
            &mut mem,
            "decisions/stack.md",
            Err((Some(ErrorCode::NotFound), "no such page".into())),
        );
        while !matches!(&mem.overlay, Some(MemoryOverlay::Editor(ed)) if ed.focus == EditorFocus::SaveAnyway)
        {
            press(&mut mem, &v, KeyCode::Tab);
        }
        calls_of(press(&mut mem, &v, KeyCode::Enter));
        // The call sent the base "absent", which the runner reads as a create; the editor knows
        // it is an edit.
        let outcome = page_written_finished(
            &mut mem,
            "decisions/stack.md",
            true,
            Ok(write_result("abc", "decisions/stack.md")),
        );
        assert_eq!(outcome.notice.as_deref(), Some("Page saved."));
    }

    #[test]
    fn esc_on_unsaved_work_warns_first_and_discards_on_the_second() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "text", "rev1");
        press(&mut mem, &v, KeyCode::Char('e'));
        // Nothing typed: Esc closes at once.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Esc)));
        assert!(mem.overlay.is_none());

        press(&mut mem, &v, KeyCode::Char('e'));
        type_text(&mut mem, &v, "more");
        press(&mut mem, &v, KeyCode::Esc);
        assert!(matches!(mem.overlay, Some(MemoryOverlay::Editor(ref e)) if e.esc_armed));
        // Typing again takes the warning back.
        type_text(&mut mem, &v, "!");
        assert!(matches!(mem.overlay, Some(MemoryOverlay::Editor(ref e)) if !e.esc_armed));
        press(&mut mem, &v, KeyCode::Esc);
        press(&mut mem, &v, KeyCode::Esc);
        assert!(mem.overlay.is_none());
    }

    #[test]
    fn the_editor_edits_at_the_cursor() {
        let mut text = String::from("one\ntwo\nthree");
        let mut cursor = text.chars().count();
        let k = |code| KeyEvent::new(code, KeyModifiers::NONE);
        edit_content(&mut text, &mut cursor, k(KeyCode::Up), 100);
        edit_content(&mut text, &mut cursor, k(KeyCode::Home), 100);
        edit_content(&mut text, &mut cursor, k(KeyCode::Char('>')), 100);
        assert_eq!(text, "one\n>two\nthree");
        edit_content(&mut text, &mut cursor, k(KeyCode::Backspace), 100);
        edit_content(&mut text, &mut cursor, k(KeyCode::Backspace), 100);
        assert_eq!(text, "onetwo\nthree");
        edit_content(&mut text, &mut cursor, k(KeyCode::Delete), 100);
        assert_eq!(text, "onewo\nthree");
        edit_content(&mut text, &mut cursor, k(KeyCode::End), 100);
        edit_content(&mut text, &mut cursor, k(KeyCode::Down), 100);
        edit_content(&mut text, &mut cursor, k(KeyCode::Enter), 100);
        assert_eq!(text, "onewo\nthree\n");
        // The limit holds.
        let mut small = String::from("ab");
        let mut at = 2;
        edit_content(&mut small, &mut at, k(KeyCode::Char('c')), 2);
        assert_eq!(small, "ab");
        // Control keys and escapes are not text.
        let ctrl = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(!edit_content(&mut small, &mut at, ctrl, 10));
        let mut line = String::from("keep\nthis line");
        let mut end = line.chars().count();
        edit_content(
            &mut line,
            &mut end,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            100,
        );
        assert_eq!(line, "keep\n");
    }

    #[test]
    fn delete_asks_first_starts_on_go_back_and_sends_once() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = editing("decisions/stack.md", "# Stack", "rev1");
        press(&mut mem, &v, KeyCode::Char('x'));
        assert!(matches!(
            mem.overlay,
            Some(MemoryOverlay::Delete(ref d)) if !d.focus_confirm && d.base_revision.as_deref() == Some("rev1")
        ));
        // Enter on Go back closes; nothing is sent.
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        assert!(mem.overlay.is_none());

        press(&mut mem, &v, KeyCode::Char('x'));
        press(&mut mem, &v, KeyCode::Tab);
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        assert!(
            matches!(calls.as_slice(), [Call::DeleteMemoryPage(p)] if p.base_revision.as_deref() == Some("rev1"))
        );
        for code in [KeyCode::Enter, KeyCode::Char(' ')] {
            assert!(is_handled(press(&mut mem, &v, code)));
        }
        page_deleted_finished(
            &mut mem,
            "decisions/stack.md",
            Err((Some(ErrorCode::Conflict), "changed".into())),
        );
        assert!(mem.page_stale);
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        press(&mut mem, &v, KeyCode::Tab);
        press(&mut mem, &v, KeyCode::Tab);
        let again = calls_of(press(&mut mem, &v, KeyCode::Enter));
        assert_eq!(again.len(), 1);

        let notice = page_deleted_finished(
            &mut mem,
            "decisions/stack.md",
            Ok(change("d1", "decisions/stack.md")),
        );
        assert_eq!(notice.as_deref(), Some("Deleted decisions/stack.md."));
        assert!(mem.overlay.is_none() && mem.open_path.is_none());
        assert_eq!(mem.tab, MemoryTab::Pages);
    }

    #[test]
    fn undo_asks_first_from_the_list_and_from_the_detail_and_sends_once() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        for from_detail in [false, true] {
            let mut mem = Memory {
                tab: MemoryTab::Changes,
                changes_loaded: true,
                changes: vec![change("abc12345", "decisions/stack.md")],
                open_change: from_detail.then(|| "abc12345".to_owned()),
                ..Memory::default()
            };
            press(&mut mem, &v, KeyCode::Char('u'));
            assert!(matches!(
                mem.overlay,
                Some(MemoryOverlay::Undo(ref u)) if !u.focus_confirm
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            assert!(mem.overlay.is_none(), "Enter on Go back only closes");

            press(&mut mem, &v, KeyCode::Char('u'));
            press(&mut mem, &v, KeyCode::Tab);
            let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
            assert!(
                matches!(calls.as_slice(), [Call::UndoMemoryChange(p)] if p.change_id == "abc12345")
            );
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            undo_finished(
                &mut mem,
                &company,
                Err((Some(ErrorCode::Conflict), "conflict".into())),
            );
            assert!(matches!(
                mem.overlay,
                Some(MemoryOverlay::Undo(ref u)) if !u.submitting && u.error.as_deref().is_some_and(|e| e.contains("later changes conflict"))
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        }
    }

    #[test]
    fn approve_and_reject_both_ask_first_and_send_once_without_a_reason() {
        let company = CompanyId::from("c1");
        let props = vec![proposal("pr1", "knowledge/deploy.md", 50)];
        let v = view(&company, &[], &props);
        for from_detail in [false, true] {
            let mut mem = Memory {
                tab: MemoryTab::Proposals,
                open_proposal: from_detail.then(|| "pr1".to_owned()),
                ..Memory::default()
            };
            // The first press only opens the question, on Go back.
            assert!(is_handled(press(&mut mem, &v, KeyCode::Char('a'))));
            assert!(matches!(
                mem.overlay,
                Some(MemoryOverlay::ProposalDecision(ref p)) if p.approve && p.focus == ProposalConfirmFocus::Cancel
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            assert!(mem.overlay.is_none());

            press(&mut mem, &v, KeyCode::Char('a'));
            press(&mut mem, &v, KeyCode::Tab);
            let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
            assert!(
                matches!(calls.as_slice(), [Call::ApproveMemoryProposal(p)] if p.proposal_id == "pr1")
            );
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            proposal_approved(
                &mut mem,
                "pr1",
                Err((Some(ErrorCode::Conflict), "stale".into())),
            );
            assert!(matches!(
                mem.overlay,
                Some(MemoryOverlay::ProposalDecision(ref p)) if p.error.as_deref() == Some(STALE_PROPOSAL_MESSAGE) && !p.submitting
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            press(&mut mem, &v, KeyCode::Esc);
            assert!(mem.overlay.is_none());

            assert!(is_handled(press(&mut mem, &v, KeyCode::Char('d'))));
            assert!(matches!(
                mem.overlay,
                Some(MemoryOverlay::ProposalDecision(ref p)) if !p.approve && p.focus == ProposalConfirmFocus::Cancel
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            assert!(mem.overlay.is_none());
            press(&mut mem, &v, KeyCode::Char('d'));
            press(&mut mem, &v, KeyCode::Tab);
            let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
            assert!(matches!(
                calls.as_slice(),
                [Call::RejectMemoryProposal(p)] if p.proposal_id == "pr1" && p.reason.is_none()
            ));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Char(' '))));
            proposal_rejected(&mut mem, "pr1", Err("down".into()));
            assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
            press(&mut mem, &v, KeyCode::Tab);
            press(&mut mem, &v, KeyCode::Tab);
            assert_eq!(calls_of(press(&mut mem, &v, KeyCode::Enter)).len(), 1);
            assert_eq!(
                proposal_rejected(&mut mem, "pr1", Ok(())).as_deref(),
                Some("Rejected proposal for knowledge/deploy.md.")
            );
            assert!(mem.overlay.is_none() && mem.open_proposal.is_none());
        }
    }

    #[test]
    fn search_sends_one_read_per_press_and_opens_a_hit() {
        let company = CompanyId::from("c1");
        let v = view(&company, &[], &[]);
        let mut mem = Memory::default();
        press(&mut mem, &v, KeyCode::Char('/'));
        assert_eq!(mem.tab, MemoryTab::Search);
        assert!(mem.search_focused && mem.is_capturing_text());
        // Letters that are shortcuts elsewhere are just text here.
        type_text(&mut mem, &v, "q4h deploy");
        let calls = calls_of(press(&mut mem, &v, KeyCode::Enter));
        assert!(matches!(calls.as_slice(), [Call::SearchMemory(p)] if p.query == "q4h deploy"));
        assert!(!mem.search_focused);
        // An empty query sends nothing.
        press(&mut mem, &v, KeyCode::Char('/'));
        press(&mut mem, &v, KeyCode::Char('u'));
        mem.search_input.clear();
        assert!(is_handled(press(&mut mem, &v, KeyCode::Enter)));
        assert!(mem.search_hits.is_empty());
    }

    #[test]
    fn the_feed_gains_new_changes_and_drops_cached_pages_on_an_event() {
        let mut mem = Memory {
            changes_loaded: true,
            changes: vec![change("old", "decisions/a.md")],
            change_index: 0,
            ..Memory::default()
        };
        mem.pages_cache
            .insert("decisions/b.md".into(), page("decisions/b.md", "b", "r"));
        mem.note_changed(&change("new", "decisions/b.md"));
        assert_eq!(mem.changes[0].id, "new");
        assert!(!mem.pages_cache.contains_key("decisions/b.md"));
        // The same change twice is one change.
        mem.note_changed(&change("new", "decisions/b.md"));
        assert_eq!(mem.changes.len(), 2);
        // A feed filtered to one page ignores changes to others.
        let mut filtered = Memory {
            changes_loaded: true,
            changes_path_filter: Some("decisions/a.md".into()),
            ..Memory::default()
        };
        filtered.note_changed(&change("x", "decisions/z.md"));
        assert!(filtered.changes.is_empty());
    }

    #[test]
    fn proposals_are_newest_first_and_a_vanished_proposal_closes_its_detail() {
        let company = CompanyId::from("c1");
        let props = vec![proposal("p-old", "a.md", 10), proposal("p-new", "b.md", 20)];
        let order: Vec<&str> = sorted_proposals(&props)
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(order, vec!["p-new", "p-old"]);
        let v = view(&company, &[], &[]);
        let mut mem = Memory {
            tab: MemoryTab::Proposals,
            open_proposal: Some("gone".into()),
            ..Memory::default()
        };
        press(&mut mem, &v, KeyCode::Char('j'));
        assert!(mem.open_proposal.is_none());
    }
}
