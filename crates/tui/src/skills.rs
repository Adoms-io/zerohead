//! Dedicated Skills screen (`Screen::Skills`): Personal, Company & Team, Linked, and Slash
//! commands reference, with full create/edit/delete/undo, Copy to Personal/Company, and local-only
//! folder scan/import/link guards.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zerohead_core::harness::HarnessInfo;
use zerohead_core::rpc::{MemoryChangeResult, MemoryDeleteParams, MemoryUndoParams};
use zerohead_core::{
    CompanyId, HarnessCommands, HarnessCommandsParams, HarnessCommandsResult,
    PersonalSkillsDeleteParams, PersonalSkillsGetParams, PersonalSkillsImportParams,
    PersonalSkillsListParams, PersonalSkillsSaveParams, PersonalSkillsScanParams,
    PersonalSkillsSourceParams, PersonalSkillsSourcesAddParams, PersonalSkillsUndoParams,
    SkillAppliesTo, SkillDetail, SkillFrontmatter, SkillScanEntry, SkillScope, SkillSource,
    SkillSourceId, SkillSourcesAddParams, SkillSourcesListParams, SkillSourcesListResult,
    SkillSourcesRemoveParams, SkillSourcesSyncParams, SkillSourcesSyncResult, SkillSummary,
    SkillsGetParams, SkillsGetResult, SkillsImportParams, SkillsImportResult, SkillsListParams,
    SkillsListResult, SkillsSaveParams, SkillsSaveResult, SkillsScanParams, SkillsScanResult,
    SlashCatalogParams, SlashCatalogResult, SlashEntry, SlashExecutionMode, SlashSurface, Team,
    TeamId,
};

use crate::client::RpcClient;
use crate::confirm::{Confirm, ConfirmKey};
use crate::keys::{clamp_index, edit_line};
use crate::memory::SKILLS_API_LEVEL;
use crate::slash::SLASH_COMMANDS_API_LEVEL;

/// First API level supporting Personal Skills (`personal_skills.*`) and zero-company Skills.
pub const PERSONAL_SKILLS_API_LEVEL: u32 = 54;

const MAX_SHORT_CHARS: usize = 160;
const MAX_BODY_CHARS: usize = 64_000;

const RESERVED_SLASH: &[&str] = &[
    "model", "m", "effort", "thinking", "harness", "adapter", "new", "clear", "reset", "compact",
    "compress", "mode", "company", "cost", "usage", "stop", "cancel", "skills", "help",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkillsTab {
    #[default]
    All,
    Personal,
    Company,
    Linked,
    Commands,
}

impl SkillsTab {
    pub fn label(self) -> &'static str {
        match self {
            SkillsTab::All => "All",
            SkillsTab::Personal => "Personal",
            SkillsTab::Company => "Company & Teams",
            SkillsTab::Linked => "Linked",
            SkillsTab::Commands => "Slash commands",
        }
    }
}

/// Which storage backend owns a skill or linked source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageTarget {
    Personal,
    Company,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorField {
    Scope,
    Name,
    Slug,
    Slash,
    UserInvocable,
    ArgumentHint,
    Surfaces,
    WhenToUse,
    Description,
    Triggers,
    RequiredConnectors,
    Body,
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEditor {
    pub creating: bool,
    pub target: StorageTarget,
    pub path: String,
    pub base_revision: Option<String>,
    pub team_id: Option<TeamId>,
    pub name: String,
    pub slug: String,
    pub slash: String,
    pub user_invocable: bool,
    pub argument_hint: String,
    pub surfaces: Vec<String>,
    pub when_to_use: String,
    pub description: String,
    pub triggers: String,
    pub required_connectors: String,
    pub applies_to: SkillAppliesTo,
    pub body: String,
    pub message: String,
    pub focus: EditorField,
    pub submitting: bool,
    pub error: Option<String>,
}

impl SkillEditor {
    pub fn new_blank(target: StorageTarget) -> Self {
        Self {
            creating: true,
            target,
            path: String::new(),
            base_revision: Some("absent".into()),
            team_id: None,
            name: String::new(),
            slug: String::new(),
            slash: String::new(),
            user_invocable: true,
            argument_hint: String::new(),
            surfaces: Vec::new(),
            when_to_use: String::new(),
            description: String::new(),
            triggers: String::new(),
            required_connectors: String::new(),
            applies_to: SkillAppliesTo::default(),
            body: "# New skill\n\n1. ".into(),
            message: String::new(),
            focus: EditorField::Name,
            submitting: false,
            error: None,
        }
    }

    pub fn from_detail(detail: &SkillDetail, target: StorageTarget) -> Self {
        Self {
            creating: false,
            target,
            path: detail.summary.path.clone(),
            base_revision: Some(detail.revision.clone()),
            team_id: detail.summary.team_id.clone(),
            name: detail
                .frontmatter
                .name
                .clone()
                .unwrap_or_else(|| detail.summary.name.clone()),
            slug: detail.summary.slug.clone(),
            slash: detail.frontmatter.slash.clone().unwrap_or_default(),
            user_invocable: detail.frontmatter.user_invocable,
            argument_hint: detail.frontmatter.argument_hint.clone().unwrap_or_default(),
            surfaces: detail.frontmatter.surfaces.clone(),
            when_to_use: detail.frontmatter.when_to_use.clone().unwrap_or_default(),
            description: detail.frontmatter.description.clone().unwrap_or_default(),
            triggers: detail.frontmatter.triggers.join(", "),
            required_connectors: detail.frontmatter.required_connectors.join(", "),
            applies_to: detail.frontmatter.applies_to.clone(),
            body: detail.body.clone(),
            message: String::new(),
            focus: EditorField::Name,
            submitting: false,
            error: None,
        }
    }

    fn fields(&self, can_choose_scope: bool) -> Vec<EditorField> {
        let mut out = Vec::new();
        if self.creating && can_choose_scope {
            out.push(EditorField::Scope);
        }
        out.push(EditorField::Name);
        if self.creating {
            out.push(EditorField::Slug);
        }
        out.extend([
            EditorField::Slash,
            EditorField::UserInvocable,
            EditorField::ArgumentHint,
            EditorField::Surfaces,
            EditorField::WhenToUse,
            EditorField::Description,
            EditorField::Triggers,
            EditorField::RequiredConnectors,
            EditorField::Body,
            EditorField::Message,
        ]);
        out
    }

    pub fn effective_slug(&self) -> String {
        slugify(if self.slug.trim().is_empty() {
            &self.name
        } else {
            &self.slug
        })
    }

    pub fn effective_path(&self) -> String {
        if !self.creating {
            return self.path.clone();
        }
        let slug = self.effective_slug();
        if self.target == StorageTarget::Company
            && let Some(team_id) = &self.team_id
        {
            return format!("teams/{team_id}/skills/{slug}.md");
        }
        format!("skills/{slug}.md")
    }

    pub fn frontmatter(&self) -> SkillFrontmatter {
        let mut surfaces = self.surfaces.clone();
        if self.target == StorageTarget::Personal {
            surfaces.retain(|s| s != "bridge");
        }
        let slash = self
            .slash
            .trim()
            .trim_start_matches('/')
            .to_ascii_lowercase();
        SkillFrontmatter {
            name: non_empty(&self.name),
            description: non_empty(&self.description),
            when_to_use: non_empty(&self.when_to_use),
            triggers: split_csv(&self.triggers),
            applies_to: self.applies_to.clone(),
            required_connectors: split_csv(&self.required_connectors),
            slash: (!slash.is_empty()).then_some(slash),
            user_invocable: self.user_invocable,
            argument_hint: non_empty(&self.argument_hint),
            arguments: Vec::new(),
            surfaces,
            default_model: None,
            default_effort: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderFormFocus {
    Scope,
    Path,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderForm {
    pub target: StorageTarget,
    pub path: String,
    pub name: String,
    pub overwrite: bool,
    pub focus: FolderFormFocus,
    pub scanned: Option<Vec<SkillScanEntry>>,
    pub selected_slugs: HashSet<String>,
    pub scan_index: usize,
    pub submitting: bool,
    pub error: Option<String>,
}

impl FolderForm {
    pub fn new(target: StorageTarget) -> Self {
        Self {
            target,
            path: String::new(),
            name: String::new(),
            overwrite: false,
            focus: FolderFormFocus::Path,
            scanned: None,
            selected_slugs: HashSet::new(),
            scan_index: 0,
            submitting: false,
            error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillsConfirmKind {
    DeletePersonal {
        path: String,
        base_revision: Option<String>,
    },
    DeleteCompany {
        company_id: CompanyId,
        path: String,
        base_revision: Option<String>,
    },
    UndoPersonal {
        commit: String,
    },
    UndoCompany {
        company_id: CompanyId,
        change_id: String,
    },
    RemovePersonalSource {
        id: SkillSourceId,
    },
    RemoveCompanySource {
        company_id: CompanyId,
        source_id: SkillSourceId,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SkillsView {
    #[default]
    List,
    Detail {
        target: StorageTarget,
        path: String,
        scroll: usize,
        history_index: usize,
    },
    Editor(Box<SkillEditor>),
    ImportLink(Box<FolderForm>),
}

/// View context passed into `SkillsState::on_key`.
pub struct SkillsViewCtx<'a> {
    pub api_level: u32,
    pub is_remote: bool,
    pub company_id: Option<&'a CompanyId>,
    pub teams: &'a [Team],
    pub harnesses: &'a [HarnessInfo],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillsCall {
    ListPersonal,
    ListCompany(CompanyId),
    ListPersonalSources,
    ListCompanySources(CompanyId),
    LoadHarnessCommands { refresh: bool },
    LoadControlCatalog,
    GetPersonal { path: String },
    GetCompany { company_id: CompanyId, path: String },
    SavePersonal(PersonalSkillsSaveParams),
    SaveCompany(SkillsSaveParams),
    DeletePersonal(PersonalSkillsDeleteParams),
    DeleteCompany(MemoryDeleteParams),
    UndoPersonal(PersonalSkillsUndoParams),
    UndoCompany(MemoryUndoParams),
    ScanPersonal(PersonalSkillsScanParams),
    ScanCompany(SkillsScanParams),
    ImportPersonal(PersonalSkillsImportParams),
    ImportCompany(SkillsImportParams),
    AddPersonalSource(PersonalSkillsSourcesAddParams),
    AddCompanySource(SkillSourcesAddParams),
    RemovePersonalSource(PersonalSkillsSourceParams),
    RemoveCompanySource(SkillSourcesRemoveParams),
    SyncPersonalSource(PersonalSkillsSourceParams),
    SyncCompanySources(SkillSourcesSyncParams),
}

#[derive(Debug, Clone)]
pub enum SkillsResult {
    PersonalListed(Result<Vec<SkillSummary>, String>),
    CompanyListed {
        company_id: CompanyId,
        result: Result<Vec<SkillSummary>, String>,
    },
    PersonalSourcesListed(Result<Vec<SkillSource>, String>),
    CompanySourcesListed {
        company_id: CompanyId,
        result: Result<Vec<SkillSource>, String>,
    },
    HarnessCommandsLoaded {
        refreshed: bool,
        result: Result<Vec<HarnessCommands>, String>,
    },
    ControlCatalogLoaded(Result<Vec<SlashEntry>, String>),
    DetailLoaded {
        target: StorageTarget,
        path: String,
        result: Box<Result<SkillDetail, String>>,
    },
    Saved {
        target: StorageTarget,
        result: Box<Result<SkillsSaveResult, String>>,
    },
    Deleted {
        target: StorageTarget,
        result: Result<MemoryChangeResult, String>,
    },
    Undone {
        target: StorageTarget,
        result: Result<MemoryChangeResult, String>,
    },
    Scanned(Result<Vec<SkillScanEntry>, String>),
    Imported {
        target: StorageTarget,
        result: Result<SkillsImportResult, String>,
    },
    SourceAdded {
        target: StorageTarget,
        result: Result<SkillSource, String>,
    },
    SourceRemoved {
        target: StorageTarget,
        result: Result<(), String>,
    },
    SourcesSynced {
        target: StorageTarget,
        result: Result<Vec<SkillSource>, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillsEffect {
    Handled,
    Calls(Vec<SkillsCall>),
}

pub async fn execute(client: &RpcClient, call: SkillsCall) -> SkillsResult {
    match call {
        SkillsCall::ListPersonal => SkillsResult::PersonalListed(
            client
                .call::<_, SkillsListResult>(
                    "personal_skills.list",
                    &PersonalSkillsListParams {
                        include_external: Some(true),
                    },
                )
                .await
                .map(|r| r.skills)
                .map_err(crate::format_tui_error),
        ),
        SkillsCall::ListCompany(company_id) => {
            let result = client
                .call::<_, SkillsListResult>(
                    "skills.list",
                    &SkillsListParams {
                        company_id: company_id.clone(),
                        agent_id: None,
                        team_id: None,
                        include_external: Some(true),
                    },
                )
                .await
                .map(|r| r.skills)
                .map_err(crate::format_tui_error);
            SkillsResult::CompanyListed { company_id, result }
        }
        SkillsCall::ListPersonalSources => SkillsResult::PersonalSourcesListed(
            client
                .call::<_, SkillSourcesListResult>(
                    "personal_skills.sources.list",
                    &zerohead_core::rpc::Empty {},
                )
                .await
                .map(|r| r.sources)
                .map_err(crate::format_tui_error),
        ),
        SkillsCall::ListCompanySources(company_id) => {
            let result = client
                .call::<_, SkillSourcesListResult>(
                    "skills.sources.list",
                    &SkillSourcesListParams {
                        company_id: company_id.clone(),
                    },
                )
                .await
                .map(|r| r.sources)
                .map_err(crate::format_tui_error);
            SkillsResult::CompanySourcesListed { company_id, result }
        }
        SkillsCall::LoadHarnessCommands { refresh } => {
            let result = client
                .call::<_, HarnessCommandsResult>(
                    "harness.commands",
                    &HarnessCommandsParams {
                        harness: None,
                        refresh: refresh.then_some(true),
                    },
                )
                .await
                .map(|r| r.catalogs)
                .map_err(crate::format_tui_error);
            SkillsResult::HarnessCommandsLoaded {
                refreshed: refresh,
                result,
            }
        }
        SkillsCall::LoadControlCatalog => SkillsResult::ControlCatalogLoaded(
            client
                .call::<_, SlashCatalogResult>(
                    "slash.catalog",
                    &SlashCatalogParams {
                        surface: SlashSurface::Chat,
                        company_id: None,
                        agent_id: None,
                        chat_id: None,
                        adapter: None,
                    },
                )
                .await
                .map(|r| {
                    r.entries
                        .into_iter()
                        .filter(|e| e.execution_mode == SlashExecutionMode::ControlPlane)
                        .collect()
                })
                .map_err(crate::format_tui_error),
        ),
        SkillsCall::GetPersonal { path } => {
            let result = client
                .call::<_, SkillsGetResult>(
                    "personal_skills.get",
                    &PersonalSkillsGetParams { path: path.clone() },
                )
                .await
                .map(|r| r.skill)
                .map_err(crate::format_tui_error);
            SkillsResult::DetailLoaded {
                target: StorageTarget::Personal,
                path,
                result: Box::new(result),
            }
        }
        SkillsCall::GetCompany { company_id, path } => {
            let result = client
                .call::<_, SkillsGetResult>(
                    "skills.get",
                    &SkillsGetParams {
                        company_id,
                        path: path.clone(),
                        agent_id: None,
                    },
                )
                .await
                .map(|r| r.skill)
                .map_err(crate::format_tui_error);
            SkillsResult::DetailLoaded {
                target: StorageTarget::Company,
                path,
                result: Box::new(result),
            }
        }
        SkillsCall::SavePersonal(params) => SkillsResult::Saved {
            target: StorageTarget::Personal,
            result: Box::new(
                client
                    .call::<_, SkillsSaveResult>("personal_skills.save", &params)
                    .await
                    .map_err(crate::format_tui_error),
            ),
        },
        SkillsCall::SaveCompany(params) => SkillsResult::Saved {
            target: StorageTarget::Company,
            result: Box::new(
                client
                    .call::<_, SkillsSaveResult>("skills.save", &params)
                    .await
                    .map_err(crate::format_tui_error),
            ),
        },
        SkillsCall::DeletePersonal(params) => SkillsResult::Deleted {
            target: StorageTarget::Personal,
            result: client
                .call::<_, MemoryChangeResult>("personal_skills.delete", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::DeleteCompany(params) => SkillsResult::Deleted {
            target: StorageTarget::Company,
            result: client
                .call::<_, MemoryChangeResult>("memory.delete", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::UndoPersonal(params) => SkillsResult::Undone {
            target: StorageTarget::Personal,
            result: client
                .call::<_, MemoryChangeResult>("personal_skills.undo", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::UndoCompany(params) => SkillsResult::Undone {
            target: StorageTarget::Company,
            result: client
                .call::<_, MemoryChangeResult>("memory.undo", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::ScanPersonal(params) => SkillsResult::Scanned(
            client
                .call::<_, SkillsScanResult>("personal_skills.scan", &params)
                .await
                .map(|r| r.entries)
                .map_err(crate::format_tui_error),
        ),
        SkillsCall::ScanCompany(params) => SkillsResult::Scanned(
            client
                .call::<_, SkillsScanResult>("skills.scan", &params)
                .await
                .map(|r| r.entries)
                .map_err(crate::format_tui_error),
        ),
        SkillsCall::ImportPersonal(params) => SkillsResult::Imported {
            target: StorageTarget::Personal,
            result: client
                .call::<_, SkillsImportResult>("personal_skills.import", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::ImportCompany(params) => SkillsResult::Imported {
            target: StorageTarget::Company,
            result: client
                .call::<_, SkillsImportResult>("skills.import", &params)
                .await
                .map_err(crate::format_tui_error),
        },
        SkillsCall::AddPersonalSource(params) => SkillsResult::SourceAdded {
            target: StorageTarget::Personal,
            result: client
                .call::<_, zerohead_core::SkillSourcesAddResult>(
                    "personal_skills.sources.add",
                    &params,
                )
                .await
                .map(|r| r.source)
                .map_err(crate::format_tui_error),
        },
        SkillsCall::AddCompanySource(params) => SkillsResult::SourceAdded {
            target: StorageTarget::Company,
            result: client
                .call::<_, zerohead_core::SkillSourcesAddResult>("skills.sources.add", &params)
                .await
                .map(|r| r.source)
                .map_err(crate::format_tui_error),
        },
        SkillsCall::RemovePersonalSource(params) => SkillsResult::SourceRemoved {
            target: StorageTarget::Personal,
            result: client
                .call::<_, zerohead_core::rpc::Empty>("personal_skills.sources.remove", &params)
                .await
                .map(|_| ())
                .map_err(crate::format_tui_error),
        },
        SkillsCall::RemoveCompanySource(params) => SkillsResult::SourceRemoved {
            target: StorageTarget::Company,
            result: client
                .call::<_, zerohead_core::rpc::Empty>("skills.sources.remove", &params)
                .await
                .map(|_| ())
                .map_err(crate::format_tui_error),
        },
        SkillsCall::SyncPersonalSource(params) => SkillsResult::SourcesSynced {
            target: StorageTarget::Personal,
            result: client
                .call::<_, SkillSourcesSyncResult>("personal_skills.sources.sync", &params)
                .await
                .map(|r| r.sources)
                .map_err(crate::format_tui_error),
        },
        SkillsCall::SyncCompanySources(params) => SkillsResult::SourcesSynced {
            target: StorageTarget::Company,
            result: client
                .call::<_, SkillSourcesSyncResult>("skills.sources.sync", &params)
                .await
                .map(|r| r.sources)
                .map_err(crate::format_tui_error),
        },
    }
}

#[derive(Debug, Clone, Default)]
pub struct SkillsState {
    pub tab: SkillsTab,
    pub personal_skills: Vec<SkillSummary>,
    pub company_skills: Vec<SkillSummary>,
    pub personal_sources: Vec<SkillSource>,
    pub company_sources: Vec<SkillSource>,
    pub harness_commands: Vec<HarnessCommands>,
    pub control_commands: Vec<SlashEntry>,
    pub loaded_personal: bool,
    pub loaded_company_id: Option<CompanyId>,
    pub loaded_commands: bool,
    pub loading: bool,
    pub selected: usize,
    pub source_selected: usize,
    pub search: String,
    pub search_editing: bool,
    pub detail: Option<SkillDetail>,
    pub detail_loading: bool,
    pub view: SkillsView,
    pub confirm: Option<Confirm<SkillsConfirmKind>>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl SkillsState {
    pub fn reset_company(&mut self) {
        self.company_skills.clear();
        self.company_sources.clear();
        self.loaded_company_id = None;
        if self.tab == SkillsTab::Company {
            self.tab = SkillsTab::All;
        }
        if matches!(
            self.view,
            SkillsView::Detail {
                target: StorageTarget::Company,
                ..
            }
        ) {
            self.view = SkillsView::List;
            self.detail = None;
        }
    }

    pub fn is_capturing_text(&self) -> bool {
        self.search_editing
            || self.confirm.is_some()
            || matches!(self.view, SkillsView::Editor(_) | SkillsView::ImportLink(_))
    }

    pub fn visible_tabs(&self, api_level: u32, has_company: bool) -> Vec<SkillsTab> {
        let unified = api_level >= PERSONAL_SKILLS_API_LEVEL;
        let mut tabs = vec![SkillsTab::All];
        if unified {
            tabs.push(SkillsTab::Personal);
        }
        if has_company && api_level >= SKILLS_API_LEVEL {
            tabs.push(SkillsTab::Company);
        }
        if unified || (has_company && api_level >= SKILLS_API_LEVEL) {
            tabs.push(SkillsTab::Linked);
        }
        if api_level >= SLASH_COMMANDS_API_LEVEL {
            tabs.push(SkillsTab::Commands);
        }
        tabs
    }

    /// Returns whether the dedicated Skills screen is supported at `api_level` and company state.
    pub fn is_supported(api_level: u32, has_company: bool) -> bool {
        api_level >= PERSONAL_SKILLS_API_LEVEL || (has_company && api_level >= SKILLS_API_LEVEL)
    }

    pub fn ensure_loaded(
        &mut self,
        api_level: u32,
        company_id: Option<&CompanyId>,
    ) -> Vec<SkillsCall> {
        let mut calls = Vec::new();
        if api_level >= PERSONAL_SKILLS_API_LEVEL && !self.loaded_personal {
            calls.push(SkillsCall::ListPersonal);
            calls.push(SkillsCall::ListPersonalSources);
        }
        if api_level >= SKILLS_API_LEVEL
            && let Some(cid) = company_id
            && self.loaded_company_id.as_ref() != Some(cid)
        {
            calls.push(SkillsCall::ListCompany(cid.clone()));
            calls.push(SkillsCall::ListCompanySources(cid.clone()));
        }
        if api_level >= SLASH_COMMANDS_API_LEVEL && !self.loaded_commands {
            calls.push(SkillsCall::LoadHarnessCommands { refresh: false });
            calls.push(SkillsCall::LoadControlCatalog);
        }
        if !calls.is_empty() {
            self.loading = true;
        }
        calls
    }

    pub fn reload_calls(
        &mut self,
        api_level: u32,
        company_id: Option<&CompanyId>,
    ) -> Vec<SkillsCall> {
        self.loaded_personal = false;
        self.loaded_company_id = None;
        self.loaded_commands = false;
        self.ensure_loaded(api_level, company_id)
    }

    /// Returns filtered skills for the current tab & search query, paired with whether their bare
    /// `/slash` alias is shadowed by a reserved command or higher-precedence skill.
    pub fn filtered_skills(&self, teams: &[Team]) -> Vec<(&SkillSummary, Option<String>)> {
        let mut combined: Vec<&SkillSummary> = Vec::new();
        combined.extend(self.company_skills.iter());
        combined.extend(self.personal_skills.iter());

        // Compute qualified names for shadowed aliases following server precedence:
        // Agent > Team > Company > Personal > External > PersonalExternal.
        let mut ordered = combined.clone();
        ordered.sort_by_key(|s| {
            let rank = match s.scope {
                SkillScope::Agent => 1,
                SkillScope::Team => 2,
                SkillScope::Company => 3,
                SkillScope::Personal => 4,
                SkillScope::External => 5,
                SkillScope::PersonalExternal => 6,
            };
            (rank, s.path.as_str())
        });
        let mut seen_bare: HashSet<String> = HashSet::new();
        let mut shadowed: HashSet<(SkillScope, &str)> = HashSet::new();
        for s in ordered {
            let alias = effective_alias(s);
            let is_reserved = RESERVED_SLASH.contains(&alias);
            if is_reserved || !seen_bare.insert(alias.to_owned()) {
                shadowed.insert((s.scope, s.path.as_str()));
            }
        }

        let needle = self.search.trim().to_ascii_lowercase();
        let mut out = Vec::new();
        for s in combined {
            match self.tab {
                SkillsTab::Personal => {
                    if !matches!(s.scope, SkillScope::Personal | SkillScope::PersonalExternal) {
                        continue;
                    }
                }
                SkillsTab::Company => {
                    if !matches!(
                        s.scope,
                        SkillScope::Company | SkillScope::Team | SkillScope::Agent
                    ) {
                        continue;
                    }
                }
                SkillsTab::Linked => {
                    if !s.read_only
                        && !matches!(s.scope, SkillScope::External | SkillScope::PersonalExternal)
                    {
                        continue;
                    }
                }
                SkillsTab::All => {}
                SkillsTab::Commands => continue,
            }
            if !needle.is_empty() {
                let alias = format!("/{}", effective_alias(s));
                let matches = alias.to_ascii_lowercase().contains(&needle)
                    || s.name.to_ascii_lowercase().contains(&needle)
                    || s.when_to_use.to_ascii_lowercase().contains(&needle)
                    || s.description.to_ascii_lowercase().contains(&needle)
                    || s.path.to_ascii_lowercase().contains(&needle)
                    || s.triggers
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&needle));
                if !matches {
                    continue;
                }
            }
            let qualified = shadowed
                .contains(&(s.scope, s.path.as_str()))
                .then(|| qualified_alias(s, teams));
            out.push((s, qualified));
        }
        out
    }

    /// All linked sources visible in the `Linked` tab, paired with their storage target.
    pub fn all_linked_sources(&self) -> Vec<(StorageTarget, &SkillSource)> {
        let mut out = Vec::new();
        for s in &self.personal_sources {
            out.push((StorageTarget::Personal, s));
        }
        for s in &self.company_sources {
            out.push((StorageTarget::Company, s));
        }
        out
    }

    pub fn apply(
        &mut self,
        result: SkillsResult,
        active_company_id: Option<&CompanyId>,
        api_level: u32,
    ) -> Vec<SkillsCall> {
        match result {
            SkillsResult::PersonalListed(res) => {
                self.loading = false;
                self.loaded_personal = true;
                match res {
                    Ok(skills) => self.personal_skills = skills,
                    Err(e) => self.error = Some(e),
                }
                Vec::new()
            }
            SkillsResult::CompanyListed { company_id, result } => {
                self.loading = false;
                if active_company_id != Some(&company_id) {
                    return Vec::new();
                }
                self.loaded_company_id = Some(company_id);
                match result {
                    Ok(skills) => self.company_skills = skills,
                    Err(e) => self.error = Some(e),
                }
                Vec::new()
            }
            SkillsResult::PersonalSourcesListed(res) => {
                if let Ok(sources) = res {
                    self.personal_sources = sources;
                }
                Vec::new()
            }
            SkillsResult::CompanySourcesListed { company_id, result } => {
                if active_company_id != Some(&company_id) {
                    return Vec::new();
                }
                if let Ok(sources) = result {
                    self.company_sources = sources;
                }
                Vec::new()
            }
            SkillsResult::HarnessCommandsLoaded { refreshed, result } => {
                self.loading = false;
                self.loaded_commands = true;
                match result {
                    Ok(catalogs) => {
                        self.harness_commands = catalogs;
                        if refreshed {
                            self.notice = Some("Refreshed harness commands (0 tokens).".into());
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
                Vec::new()
            }
            SkillsResult::ControlCatalogLoaded(res) => {
                self.loaded_commands = true;
                if let Ok(entries) = res {
                    self.control_commands = entries;
                }
                Vec::new()
            }
            SkillsResult::DetailLoaded {
                target,
                path,
                result,
            } => {
                self.detail_loading = false;
                match *result {
                    Ok(detail) => {
                        self.detail = Some(detail);
                        self.error = None;
                        if !matches!(self.view, SkillsView::Detail { .. }) {
                            self.view = SkillsView::Detail {
                                target,
                                path,
                                scroll: 0,
                                history_index: 0,
                            };
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
                Vec::new()
            }
            SkillsResult::Saved { target, result } => {
                match *result {
                    Ok(saved) => {
                        let path = saved.skill.summary.path.clone();
                        self.detail = Some(saved.skill);
                        self.view = SkillsView::Detail {
                            target,
                            path: path.clone(),
                            scroll: 0,
                            history_index: 0,
                        };
                        self.notice = Some(format!("Saved {path}."));
                        self.error = None;
                        return self.reload_calls(api_level, active_company_id);
                    }
                    Err(e) => {
                        if let SkillsView::Editor(ed) = &mut self.view {
                            ed.submitting = false;
                            ed.error = Some(e);
                        } else {
                            self.error = Some(e);
                        }
                    }
                }
                Vec::new()
            }
            SkillsResult::Deleted { result, .. } => {
                match result {
                    Ok(_) => {
                        self.confirm = None;
                        self.detail = None;
                        self.view = SkillsView::List;
                        self.notice = Some("Skill deleted.".into());
                        self.error = None;
                        return self.reload_calls(api_level, active_company_id);
                    }
                    Err(e) => {
                        if let Some(c) = self.confirm.as_mut() {
                            c.fail(&e);
                        } else {
                            self.error = Some(e);
                        }
                    }
                }
                Vec::new()
            }
            SkillsResult::Undone { target, result } => {
                match result {
                    Ok(_) => {
                        self.confirm = None;
                        self.notice = Some("Change undone.".into());
                        self.error = None;
                        let mut calls = self.reload_calls(api_level, active_company_id);
                        if let SkillsView::Detail { path, .. } = &self.view {
                            match target {
                                StorageTarget::Personal => {
                                    calls.push(SkillsCall::GetPersonal { path: path.clone() });
                                }
                                StorageTarget::Company => {
                                    if let Some(cid) = active_company_id {
                                        calls.push(SkillsCall::GetCompany {
                                            company_id: cid.clone(),
                                            path: path.clone(),
                                        });
                                    }
                                }
                            }
                        }
                        return calls;
                    }
                    Err(e) => {
                        if let Some(c) = self.confirm.as_mut() {
                            c.fail(&e);
                        } else {
                            self.error = Some(e);
                        }
                    }
                }
                Vec::new()
            }
            SkillsResult::Scanned(res) => {
                if let SkillsView::ImportLink(form) = &mut self.view {
                    form.submitting = false;
                    match res {
                        Ok(entries) => {
                            form.selected_slugs = entries.iter().map(|e| e.slug.clone()).collect();
                            form.scanned = Some(entries);
                            form.scan_index = 0;
                            form.error = None;
                        }
                        Err(e) => {
                            form.scanned = None;
                            form.error = Some(e);
                        }
                    }
                }
                Vec::new()
            }
            SkillsResult::Imported { result, .. } => match result {
                Ok(res) => {
                    self.view = SkillsView::List;
                    self.notice = Some(format!(
                        "Imported {} skill{} ({} skipped).",
                        res.imported.len(),
                        if res.imported.len() == 1 { "" } else { "s" },
                        res.skipped.len()
                    ));
                    self.error = None;
                    self.reload_calls(api_level, active_company_id)
                }
                Err(e) => {
                    if let SkillsView::ImportLink(form) = &mut self.view {
                        form.submitting = false;
                        form.error = Some(e);
                    } else {
                        self.error = Some(e);
                    }
                    Vec::new()
                }
            },
            SkillsResult::SourceAdded { result, .. } => match result {
                Ok(source) => {
                    self.view = SkillsView::List;
                    self.notice = Some(format!(
                        "Linked \"{}\" ({} skills).",
                        source.name, source.skill_count
                    ));
                    self.error = None;
                    self.reload_calls(api_level, active_company_id)
                }
                Err(e) => {
                    if let SkillsView::ImportLink(form) = &mut self.view {
                        form.submitting = false;
                        form.error = Some(e);
                    } else {
                        self.error = Some(e);
                    }
                    Vec::new()
                }
            },
            SkillsResult::SourceRemoved { result, .. } => match result {
                Ok(()) => {
                    self.confirm = None;
                    self.notice = Some("Removed linked folder.".into());
                    self.error = None;
                    self.reload_calls(api_level, active_company_id)
                }
                Err(e) => {
                    if let Some(c) = self.confirm.as_mut() {
                        c.fail(&e);
                    } else {
                        self.error = Some(e);
                    }
                    Vec::new()
                }
            },
            SkillsResult::SourcesSynced { result, .. } => match result {
                Ok(sources) => {
                    self.notice = Some(format!(
                        "Synced {} linked folder{}.",
                        sources.len(),
                        if sources.len() == 1 { "" } else { "s" }
                    ));
                    self.error = None;
                    self.reload_calls(api_level, active_company_id)
                }
                Err(e) => {
                    self.error = Some(e);
                    Vec::new()
                }
            },
        }
    }

    pub fn on_key(&mut self, key: KeyEvent, ctx: &SkillsViewCtx<'_>) -> Option<SkillsEffect> {
        if !Self::is_supported(ctx.api_level, ctx.company_id.is_some()) {
            return None;
        }
        if let Some(confirm) = self.confirm.as_mut() {
            return Some(match confirm.key(key) {
                ConfirmKey::Stay => SkillsEffect::Handled,
                ConfirmKey::Close => {
                    self.confirm = None;
                    SkillsEffect::Handled
                }
                ConfirmKey::Send => {
                    let call = match confirm.kind.clone() {
                        SkillsConfirmKind::DeletePersonal {
                            path,
                            base_revision,
                        } => SkillsCall::DeletePersonal(PersonalSkillsDeleteParams {
                            path,
                            base_revision,
                        }),
                        SkillsConfirmKind::DeleteCompany {
                            company_id,
                            path,
                            base_revision,
                        } => SkillsCall::DeleteCompany(MemoryDeleteParams {
                            company_id,
                            path,
                            message: Some("Delete skill".into()),
                            base_revision,
                            agent_id: None,
                        }),
                        SkillsConfirmKind::UndoPersonal { commit } => {
                            SkillsCall::UndoPersonal(PersonalSkillsUndoParams { commit })
                        }
                        SkillsConfirmKind::UndoCompany {
                            company_id,
                            change_id,
                        } => SkillsCall::UndoCompany(MemoryUndoParams {
                            company_id,
                            change_id,
                            agent_id: None,
                        }),
                        SkillsConfirmKind::RemovePersonalSource { id } => {
                            SkillsCall::RemovePersonalSource(PersonalSkillsSourceParams { id })
                        }
                        SkillsConfirmKind::RemoveCompanySource {
                            company_id,
                            source_id,
                        } => SkillsCall::RemoveCompanySource(SkillSourcesRemoveParams {
                            company_id,
                            source_id,
                        }),
                    };
                    SkillsEffect::Calls(vec![call])
                }
            });
        }

        match self.view.clone() {
            SkillsView::Editor(ed) => Some(self.on_editor_key(*ed, key, ctx)),
            SkillsView::ImportLink(form) => Some(self.on_folder_key(*form, key, ctx)),
            SkillsView::Detail {
                target,
                path,
                scroll,
                history_index,
            } => self.on_detail_key(target, path, scroll, history_index, key, ctx),
            SkillsView::List => self.on_list_key(key, ctx),
        }
    }

    fn on_list_key(&mut self, key: KeyEvent, ctx: &SkillsViewCtx<'_>) -> Option<SkillsEffect> {
        if self.search_editing {
            match key.code {
                KeyCode::Esc => {
                    self.search_editing = false;
                    self.search.clear();
                    self.selected = 0;
                    return Some(SkillsEffect::Handled);
                }
                KeyCode::Enter => {
                    self.search_editing = false;
                    return Some(SkillsEffect::Handled);
                }
                _ => {
                    edit_line(&mut self.search, key, 80);
                    self.selected = 0;
                    return Some(SkillsEffect::Handled);
                }
            }
        }

        let tabs = self.visible_tabs(ctx.api_level, ctx.company_id.is_some());
        if !tabs.contains(&self.tab) {
            self.tab = SkillsTab::All;
        }
        let filtered_len = self.filtered_skills(ctx.teams).len();
        clamp_index(&mut self.selected, filtered_len);

        match key.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                let idx = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.tab = tabs[(idx + 1) % tabs.len()];
                self.selected = 0;
                self.notice = None;
                Some(SkillsEffect::Handled)
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                let idx = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.tab = tabs[(idx + tabs.len() - 1) % tabs.len()];
                self.selected = 0;
                self.notice = None;
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('/') => {
                self.search_editing = true;
                Some(SkillsEffect::Handled)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.tab == SkillsTab::Linked {
                    let sources_len = self.all_linked_sources().len();
                    if filtered_len > 0 && self.selected + 1 < filtered_len {
                        self.selected += 1;
                    } else if sources_len > 0 && self.source_selected + 1 < sources_len {
                        self.source_selected += 1;
                    }
                } else if filtered_len > 0 && self.selected + 1 < filtered_len {
                    self.selected += 1;
                }
                Some(SkillsEffect::Handled)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.tab == SkillsTab::Linked && self.selected == 0 && self.source_selected > 0 {
                    self.source_selected = self.source_selected.saturating_sub(1);
                } else {
                    self.selected = self.selected.saturating_sub(1);
                }
                Some(SkillsEffect::Handled)
            }
            KeyCode::Enter if self.tab != SkillsTab::Commands => {
                let filtered = self.filtered_skills(ctx.teams);
                let (skill, _) = filtered.get(self.selected)?;
                let target = if matches!(
                    skill.scope,
                    SkillScope::Personal | SkillScope::PersonalExternal
                ) {
                    StorageTarget::Personal
                } else {
                    StorageTarget::Company
                };
                let path = skill.path.clone();
                self.detail = None;
                self.detail_loading = true;
                self.error = None;
                self.notice = None;
                self.view = SkillsView::Detail {
                    target,
                    path: path.clone(),
                    scroll: 0,
                    history_index: 0,
                };
                let call = match target {
                    StorageTarget::Personal => SkillsCall::GetPersonal { path },
                    StorageTarget::Company => {
                        let cid = ctx.company_id?.clone();
                        SkillsCall::GetCompany {
                            company_id: cid,
                            path,
                        }
                    }
                };
                Some(SkillsEffect::Calls(vec![call]))
            }
            KeyCode::Char('n') if self.tab != SkillsTab::Commands => {
                let default_target = if self.tab == SkillsTab::Personal
                    || ctx.company_id.is_none()
                    || ctx.api_level < SKILLS_API_LEVEL
                {
                    StorageTarget::Personal
                } else {
                    StorageTarget::Company
                };
                if default_target == StorageTarget::Personal
                    && ctx.api_level < PERSONAL_SKILLS_API_LEVEL
                {
                    return Some(SkillsEffect::Handled);
                }
                self.error = None;
                self.notice = None;
                self.view = SkillsView::Editor(Box::new(SkillEditor::new_blank(default_target)));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('i') if self.tab != SkillsTab::Commands => {
                // Local-only guard: never allow scan/import/link on remote Connect sessions.
                if ctx.is_remote {
                    self.notice =
                        Some("Folder scanning, import, and linking are local-only.".into());
                    return Some(SkillsEffect::Handled);
                }
                let default_target = if self.tab == SkillsTab::Personal
                    || ctx.company_id.is_none()
                    || ctx.api_level < SKILLS_API_LEVEL
                {
                    StorageTarget::Personal
                } else {
                    StorageTarget::Company
                };
                self.error = None;
                self.notice = None;
                self.view = SkillsView::ImportLink(Box::new(FolderForm::new(default_target)));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('y') if self.tab == SkillsTab::Linked => {
                if ctx.is_remote {
                    self.notice = Some("Syncing linked folders is local-only.".into());
                    return Some(SkillsEffect::Handled);
                }
                let mut calls = Vec::new();
                if ctx.api_level >= PERSONAL_SKILLS_API_LEVEL {
                    for s in &self.personal_sources {
                        calls.push(SkillsCall::SyncPersonalSource(PersonalSkillsSourceParams {
                            id: s.id.clone(),
                        }));
                    }
                }
                if let Some(cid) = ctx.company_id
                    && !self.company_sources.is_empty()
                {
                    calls.push(SkillsCall::SyncCompanySources(SkillSourcesSyncParams {
                        company_id: cid.clone(),
                        source_id: None,
                    }));
                }
                if calls.is_empty() {
                    self.notice = Some("No linked folders to sync.".into());
                    return Some(SkillsEffect::Handled);
                }
                Some(SkillsEffect::Calls(calls))
            }
            KeyCode::Char('x') if self.tab == SkillsTab::Linked => {
                if ctx.is_remote {
                    self.notice = Some("Removing linked folders is local-only.".into());
                    return Some(SkillsEffect::Handled);
                }
                let sources = self.all_linked_sources();
                if sources.is_empty() {
                    return Some(SkillsEffect::Handled);
                }
                let idx = self.source_selected.min(sources.len() - 1);
                let (target, src) = sources[idx];
                let kind = match target {
                    StorageTarget::Personal => {
                        SkillsConfirmKind::RemovePersonalSource { id: src.id.clone() }
                    }
                    StorageTarget::Company => {
                        let cid = ctx.company_id?.clone();
                        SkillsConfirmKind::RemoveCompanySource {
                            company_id: cid,
                            source_id: src.id.clone(),
                        }
                    }
                };
                self.confirm = Some(Confirm::new(
                    kind,
                    "Remove linked folder?",
                    format!("Unlink \"{}\" ({})?", src.name, src.path),
                    "Remove",
                    "Removing…",
                ));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('R') if self.tab == SkillsTab::Commands => {
                // Local-only guard: never refresh harness.commands over a remote Connect session.
                if ctx.is_remote {
                    self.notice =
                        Some("Refreshing harness commands is local-only on that computer.".into());
                    return Some(SkillsEffect::Handled);
                }
                if ctx.api_level < SLASH_COMMANDS_API_LEVEL {
                    return Some(SkillsEffect::Handled);
                }
                self.loading = true;
                self.error = None;
                Some(SkillsEffect::Calls(vec![SkillsCall::LoadHarnessCommands {
                    refresh: true,
                }]))
            }
            KeyCode::Char('r') => {
                let calls = self.reload_calls(ctx.api_level, ctx.company_id);
                if calls.is_empty() {
                    Some(SkillsEffect::Handled)
                } else {
                    Some(SkillsEffect::Calls(calls))
                }
            }
            _ => None,
        }
    }

    fn on_detail_key(
        &mut self,
        target: StorageTarget,
        path: String,
        scroll: usize,
        history_index: usize,
        key: KeyEvent,
        ctx: &SkillsViewCtx<'_>,
    ) -> Option<SkillsEffect> {
        let is_read_only = self.detail.as_ref().is_some_and(|d| {
            d.summary.read_only
                || matches!(
                    d.summary.scope,
                    SkillScope::External | SkillScope::PersonalExternal
                )
        });
        let history_len = self.detail.as_ref().map_or(0, |d| d.recent_changes.len());
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => {
                self.view = SkillsView::List;
                self.notice = None;
                Some(SkillsEffect::Handled)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.view = SkillsView::Detail {
                    target,
                    path,
                    scroll: scroll.saturating_add(1),
                    history_index,
                };
                Some(SkillsEffect::Handled)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.view = SkillsView::Detail {
                    target,
                    path,
                    scroll: scroll.saturating_sub(1),
                    history_index,
                };
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('[') if history_len > 0 => {
                self.view = SkillsView::Detail {
                    target,
                    path,
                    scroll,
                    history_index: history_index.saturating_sub(1),
                };
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char(']') if history_len > 0 => {
                self.view = SkillsView::Detail {
                    target,
                    path,
                    scroll,
                    history_index: (history_index + 1).min(history_len - 1),
                };
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('e') if !is_read_only => {
                let detail = self.detail.as_ref()?;
                self.error = None;
                self.notice = None;
                self.view = SkillsView::Editor(Box::new(SkillEditor::from_detail(detail, target)));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('d') if !is_read_only => {
                let detail = self.detail.as_ref()?;
                let kind = match target {
                    StorageTarget::Personal => SkillsConfirmKind::DeletePersonal {
                        path: detail.summary.path.clone(),
                        base_revision: Some(detail.revision.clone()),
                    },
                    StorageTarget::Company => {
                        let cid = ctx.company_id?.clone();
                        SkillsConfirmKind::DeleteCompany {
                            company_id: cid,
                            path: detail.summary.path.clone(),
                            base_revision: Some(detail.revision.clone()),
                        }
                    }
                };
                self.confirm = Some(Confirm::new(
                    kind,
                    "Delete skill?",
                    format!(
                        "Delete \"{}\" ({})?",
                        detail.summary.name, detail.summary.path
                    ),
                    "Delete",
                    "Deleting…",
                ));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('u') if !is_read_only && history_len > 0 => {
                let detail = self.detail.as_ref()?;
                let idx = history_index.min(detail.recent_changes.len() - 1);
                let change = &detail.recent_changes[idx];
                let kind = match target {
                    StorageTarget::Personal => SkillsConfirmKind::UndoPersonal {
                        commit: change.id.clone(),
                    },
                    StorageTarget::Company => {
                        let cid = ctx.company_id?.clone();
                        SkillsConfirmKind::UndoCompany {
                            company_id: cid,
                            change_id: change.id.clone(),
                        }
                    }
                };
                self.confirm = Some(Confirm::new(
                    kind,
                    "Undo this change?",
                    format!("Revert \"{}\"?", change.message),
                    "Undo",
                    "Undoing…",
                ));
                Some(SkillsEffect::Handled)
            }
            KeyCode::Char('p') if is_read_only && ctx.api_level >= PERSONAL_SKILLS_API_LEVEL => {
                let detail = self.detail.as_ref()?;
                let copy_path = format!("skills/{}.md", slugify(&detail.summary.slug));
                let mut fm = detail.frontmatter.clone();
                fm.surfaces.retain(|s| s != "bridge");
                Some(SkillsEffect::Calls(vec![SkillsCall::SavePersonal(
                    PersonalSkillsSaveParams {
                        path: copy_path,
                        frontmatter: fm,
                        body: detail.body.clone(),
                        message: Some(format!("Copy linked skill {}", detail.summary.slug)),
                        base_revision: Some("absent".into()),
                    },
                )]))
            }
            KeyCode::Char('c')
                if is_read_only
                    && ctx.company_id.is_some()
                    && ctx.api_level >= SKILLS_API_LEVEL =>
            {
                let detail = self.detail.as_ref()?;
                let cid = ctx.company_id?.clone();
                let copy_path = format!("skills/{}.md", slugify(&detail.summary.slug));
                Some(SkillsEffect::Calls(vec![SkillsCall::SaveCompany(
                    SkillsSaveParams {
                        company_id: cid,
                        path: copy_path,
                        frontmatter: detail.frontmatter.clone(),
                        body: detail.body.clone(),
                        message: Some(format!("Copy linked skill {}", detail.summary.slug)),
                        base_revision: Some("absent".into()),
                        agent_id: None,
                    },
                )]))
            }
            _ => None,
        }
    }

    fn on_editor_key(
        &mut self,
        mut ed: SkillEditor,
        key: KeyEvent,
        ctx: &SkillsViewCtx<'_>,
    ) -> SkillsEffect {
        if ed.submitting {
            self.view = SkillsView::Editor(Box::new(ed));
            return SkillsEffect::Handled;
        }
        let can_choose_scope =
            ctx.api_level >= PERSONAL_SKILLS_API_LEVEL && ctx.company_id.is_some();
        let fields = ed.fields(can_choose_scope);
        let pos = fields.iter().position(|f| *f == ed.focus).unwrap_or(0);

        if key.code == KeyCode::Esc {
            self.view = if ed.creating {
                SkillsView::List
            } else {
                SkillsView::Detail {
                    target: ed.target,
                    path: ed.path,
                    scroll: 0,
                    history_index: 0,
                }
            };
            return SkillsEffect::Handled;
        }

        // Ctrl+S saves from any field.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('s') {
            return self.submit_editor(ed, ctx);
        }

        match key.code {
            KeyCode::Tab => {
                ed.focus = fields[(pos + 1) % fields.len()];
                self.view = SkillsView::Editor(Box::new(ed));
                return SkillsEffect::Handled;
            }
            KeyCode::BackTab => {
                ed.focus = fields[(pos + fields.len() - 1) % fields.len()];
                self.view = SkillsView::Editor(Box::new(ed));
                return SkillsEffect::Handled;
            }
            KeyCode::Enter if ed.focus == EditorField::Body => {
                if ed.body.chars().count() < MAX_BODY_CHARS {
                    ed.body.push('\n');
                }
                self.view = SkillsView::Editor(Box::new(ed));
                return SkillsEffect::Handled;
            }
            KeyCode::Enter if ed.focus == EditorField::Message => {
                return self.submit_editor(ed, ctx);
            }
            KeyCode::Enter => {
                ed.focus = fields[(pos + 1) % fields.len()];
                self.view = SkillsView::Editor(Box::new(ed));
                return SkillsEffect::Handled;
            }
            _ => {}
        }

        match ed.focus {
            EditorField::Scope => {
                if matches!(
                    key.code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                ) {
                    if ed.target == StorageTarget::Personal {
                        ed.target = StorageTarget::Company;
                        ed.team_id = None;
                    } else if let Some(next_team) = next_team_option(ed.team_id.as_ref(), ctx.teams)
                    {
                        ed.team_id = next_team;
                    } else if ctx.api_level >= PERSONAL_SKILLS_API_LEVEL {
                        ed.target = StorageTarget::Personal;
                        ed.team_id = None;
                        ed.surfaces.retain(|s| s != "bridge");
                    }
                }
            }
            EditorField::UserInvocable => {
                if matches!(
                    key.code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                ) {
                    ed.user_invocable = !ed.user_invocable;
                }
            }
            EditorField::Surfaces => match key.code {
                KeyCode::Char('1') => toggle_surface(&mut ed.surfaces, "chat"),
                KeyCode::Char('2') => toggle_surface(&mut ed.surfaces, "assistants"),
                KeyCode::Char('3') => toggle_surface(&mut ed.surfaces, "tasks"),
                KeyCode::Char('4') if ed.target != StorageTarget::Personal => {
                    toggle_surface(&mut ed.surfaces, "bridge")
                }
                KeyCode::Char('0') | KeyCode::Char(' ') => ed.surfaces.clear(),
                _ => {}
            },
            EditorField::Name => {
                edit_line(&mut ed.name, key, 80);
            }
            EditorField::Slug => {
                edit_line(&mut ed.slug, key, 64);
            }
            EditorField::Slash => {
                edit_line(&mut ed.slash, key, 48);
            }
            EditorField::ArgumentHint => {
                edit_line(&mut ed.argument_hint, key, 80);
            }
            EditorField::WhenToUse => {
                edit_line(&mut ed.when_to_use, key, 200);
            }
            EditorField::Description => {
                edit_line(&mut ed.description, key, MAX_SHORT_CHARS);
            }
            EditorField::Triggers => {
                edit_line(&mut ed.triggers, key, 200);
            }
            EditorField::RequiredConnectors => {
                edit_line(&mut ed.required_connectors, key, 200);
            }
            EditorField::Body => {
                if key.code == KeyCode::Backspace {
                    ed.body.pop();
                } else if let KeyCode::Char(ch) = key.code
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !ch.is_control()
                    && ed.body.chars().count() < MAX_BODY_CHARS
                {
                    ed.body.push(ch);
                }
            }
            EditorField::Message => {
                edit_line(&mut ed.message, key, 120);
            }
        }
        ed.error = None;
        self.view = SkillsView::Editor(Box::new(ed));
        SkillsEffect::Handled
    }

    fn submit_editor(&mut self, mut ed: SkillEditor, ctx: &SkillsViewCtx<'_>) -> SkillsEffect {
        if ed.name.trim().is_empty() && ed.slug.trim().is_empty() {
            ed.error = Some("Name is required.".into());
            self.view = SkillsView::Editor(Box::new(ed));
            return SkillsEffect::Handled;
        }
        let path = ed.effective_path();
        let fm = ed.frontmatter();
        let message = non_empty(&ed.message).or_else(|| {
            Some(if ed.creating {
                format!("Create skill {}", ed.effective_slug())
            } else {
                format!("Update {path}")
            })
        });
        let call = match ed.target {
            StorageTarget::Personal => {
                if ctx.api_level < PERSONAL_SKILLS_API_LEVEL {
                    ed.error = Some("Update zerohead to save personal skills.".into());
                    self.view = SkillsView::Editor(Box::new(ed));
                    return SkillsEffect::Handled;
                }
                SkillsCall::SavePersonal(PersonalSkillsSaveParams {
                    path,
                    frontmatter: fm,
                    body: ed.body.clone(),
                    message,
                    base_revision: ed.base_revision.clone(),
                })
            }
            StorageTarget::Company => {
                let Some(cid) = ctx.company_id else {
                    ed.error = Some("Choose a company first.".into());
                    self.view = SkillsView::Editor(Box::new(ed));
                    return SkillsEffect::Handled;
                };
                SkillsCall::SaveCompany(SkillsSaveParams {
                    company_id: cid.clone(),
                    path,
                    frontmatter: fm,
                    body: ed.body.clone(),
                    message,
                    base_revision: ed.base_revision.clone(),
                    agent_id: None,
                })
            }
        };
        ed.submitting = true;
        ed.error = None;
        self.view = SkillsView::Editor(Box::new(ed));
        SkillsEffect::Calls(vec![call])
    }

    fn on_folder_key(
        &mut self,
        mut form: FolderForm,
        key: KeyEvent,
        ctx: &SkillsViewCtx<'_>,
    ) -> SkillsEffect {
        // Hard local-only guard even if view was already opened before a reconnect/switch.
        if ctx.is_remote {
            self.view = SkillsView::List;
            self.notice = Some("Folder scanning, import, and linking are local-only.".into());
            return SkillsEffect::Handled;
        }
        if form.submitting {
            self.view = SkillsView::ImportLink(Box::new(form));
            return SkillsEffect::Handled;
        }
        if key.code == KeyCode::Esc {
            self.view = SkillsView::List;
            return SkillsEffect::Handled;
        }

        let can_choose_scope =
            ctx.api_level >= PERSONAL_SKILLS_API_LEVEL && ctx.company_id.is_some();

        // Ctrl+F scans folder; Ctrl+L links read-only; Ctrl+I imports selected scanned skills.
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('f') => {
                    let trimmed = form.path.trim().to_owned();
                    if trimmed.is_empty() {
                        form.error = Some("Enter a local folder path first.".into());
                        self.view = SkillsView::ImportLink(Box::new(form));
                        return SkillsEffect::Handled;
                    }
                    let call = match form.target {
                        StorageTarget::Personal => {
                            SkillsCall::ScanPersonal(PersonalSkillsScanParams {
                                source_path: trimmed,
                            })
                        }
                        StorageTarget::Company => {
                            let Some(cid) = ctx.company_id else {
                                form.error = Some("Choose a company first.".into());
                                self.view = SkillsView::ImportLink(Box::new(form));
                                return SkillsEffect::Handled;
                            };
                            SkillsCall::ScanCompany(SkillsScanParams {
                                company_id: cid.clone(),
                                source_path: trimmed,
                                target_team_id: None,
                            })
                        }
                    };
                    form.submitting = true;
                    form.error = None;
                    self.view = SkillsView::ImportLink(Box::new(form));
                    return SkillsEffect::Calls(vec![call]);
                }
                KeyCode::Char('l') => {
                    let trimmed = form.path.trim().to_owned();
                    if trimmed.is_empty() {
                        form.error = Some("Enter a local folder path first.".into());
                        self.view = SkillsView::ImportLink(Box::new(form));
                        return SkillsEffect::Handled;
                    }
                    let label = if form.name.trim().is_empty() {
                        derive_source_label(&trimmed)
                    } else {
                        form.name.trim().to_owned()
                    };
                    let call = match form.target {
                        StorageTarget::Personal => {
                            SkillsCall::AddPersonalSource(PersonalSkillsSourcesAddParams {
                                name: label,
                                path: trimmed,
                                slug: None,
                            })
                        }
                        StorageTarget::Company => {
                            let Some(cid) = ctx.company_id else {
                                form.error = Some("Choose a company first.".into());
                                self.view = SkillsView::ImportLink(Box::new(form));
                                return SkillsEffect::Handled;
                            };
                            SkillsCall::AddCompanySource(SkillSourcesAddParams {
                                company_id: cid.clone(),
                                name: label,
                                path: trimmed,
                                project_id: None,
                                team_id: None,
                            })
                        }
                    };
                    form.submitting = true;
                    form.error = None;
                    self.view = SkillsView::ImportLink(Box::new(form));
                    return SkillsEffect::Calls(vec![call]);
                }
                KeyCode::Char('i') => {
                    let slugs: Vec<String> = form.selected_slugs.iter().cloned().collect();
                    if slugs.is_empty() {
                        form.error = Some("Scan the folder and select at least one skill.".into());
                        self.view = SkillsView::ImportLink(Box::new(form));
                        return SkillsEffect::Handled;
                    }
                    let trimmed = form.path.trim().to_owned();
                    let call = match form.target {
                        StorageTarget::Personal => {
                            SkillsCall::ImportPersonal(PersonalSkillsImportParams {
                                source_path: trimmed,
                                slugs,
                                overwrite: form.overwrite,
                            })
                        }
                        StorageTarget::Company => {
                            let Some(cid) = ctx.company_id else {
                                form.error = Some("Choose a company first.".into());
                                self.view = SkillsView::ImportLink(Box::new(form));
                                return SkillsEffect::Handled;
                            };
                            SkillsCall::ImportCompany(SkillsImportParams {
                                company_id: cid.clone(),
                                source_path: trimmed,
                                target_team_id: None,
                                slugs,
                                overwrite: form.overwrite,
                            })
                        }
                    };
                    form.submitting = true;
                    form.error = None;
                    self.view = SkillsView::ImportLink(Box::new(form));
                    return SkillsEffect::Calls(vec![call]);
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Tab => {
                form.focus = match form.focus {
                    FolderFormFocus::Scope => FolderFormFocus::Path,
                    FolderFormFocus::Path => FolderFormFocus::Name,
                    FolderFormFocus::Name => {
                        if can_choose_scope {
                            FolderFormFocus::Scope
                        } else {
                            FolderFormFocus::Path
                        }
                    }
                };
            }
            KeyCode::Down if form.scanned.as_ref().is_some_and(|s| !s.is_empty()) => {
                let len = form.scanned.as_ref().map_or(0, Vec::len);
                if form.scan_index + 1 < len {
                    form.scan_index += 1;
                }
            }
            KeyCode::Up if form.scanned.as_ref().is_some_and(|s| !s.is_empty()) => {
                form.scan_index = form.scan_index.saturating_sub(1);
            }
            KeyCode::Char(' ')
                if form.focus != FolderFormFocus::Path
                    && form.focus != FolderFormFocus::Name
                    && form.scanned.as_ref().is_some_and(|s| !s.is_empty()) =>
            {
                if let Some(entry) = form.scanned.as_ref().and_then(|s| s.get(form.scan_index))
                    && !form.selected_slugs.remove(&entry.slug)
                {
                    form.selected_slugs.insert(entry.slug.clone());
                }
            }
            _ => match form.focus {
                FolderFormFocus::Scope if can_choose_scope => {
                    if matches!(
                        key.code,
                        KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                    ) {
                        form.target = match form.target {
                            StorageTarget::Personal => StorageTarget::Company,
                            StorageTarget::Company => StorageTarget::Personal,
                        };
                        form.scanned = None;
                        form.selected_slugs.clear();
                    }
                }
                FolderFormFocus::Path => {
                    edit_line(&mut form.path, key, 260);
                    form.scanned = None;
                }
                FolderFormFocus::Name => {
                    edit_line(&mut form.name, key, 80);
                }
                _ => {}
            },
        }
        self.view = SkillsView::ImportLink(Box::new(form));
        SkillsEffect::Handled
    }
}

pub fn effective_alias(skill: &SkillSummary) -> &str {
    if skill.slash.is_empty() {
        &skill.slug
    } else {
        &skill.slash
    }
}

pub fn qualified_alias(skill: &SkillSummary, teams: &[Team]) -> String {
    let alias = effective_alias(skill);
    match skill.scope {
        SkillScope::Personal => format!("personal:{alias}"),
        SkillScope::Company => format!("company:{alias}"),
        SkillScope::Agent => format!("agent:{alias}"),
        SkillScope::Team => {
            let team_slug = skill
                .team_id
                .as_ref()
                .and_then(|id| teams.iter().find(|t| &t.id == id))
                .map(|t| slugify(&t.name))
                .unwrap_or_else(|| "team".into());
            format!("team:{team_slug}:{alias}")
        }
        SkillScope::External | SkillScope::PersonalExternal => {
            let src = skill
                .source_name
                .as_deref()
                .map(slugify)
                .unwrap_or_else(|| "ext".into());
            format!("ext:{src}:{alias}")
        }
    }
}

fn next_team_option(current: Option<&TeamId>, teams: &[Team]) -> Option<Option<TeamId>> {
    if teams.is_empty() {
        return None;
    }
    match current {
        None => Some(Some(teams[0].id.clone())),
        Some(id) => {
            let idx = teams.iter().position(|t| &t.id == id)?;
            if idx + 1 < teams.len() {
                Some(Some(teams[idx + 1].id.clone()))
            } else {
                None
            }
        }
    }
}

fn toggle_surface(surfaces: &mut Vec<String>, name: &str) {
    if let Some(pos) = surfaces.iter().position(|s| s == name) {
        surfaces.remove(pos);
    } else {
        surfaces.push(name.to_owned());
    }
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in input.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "skill".into()
    } else {
        trimmed
    }
}

fn derive_source_label(path: &str) -> String {
    let parts: Vec<&str> = path
        .trim()
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2..].join(" ")
    } else {
        parts.last().copied().unwrap_or("Linked skills").to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::SkillStats;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn sample_skill(scope: SkillScope, slug: &str, slash: &str) -> SkillSummary {
        SkillSummary {
            path: format!("skills/{slug}.md"),
            slug: slug.into(),
            scope,
            team_id: None,
            source_id: None,
            source_name: (matches!(scope, SkillScope::External | SkillScope::PersonalExternal))
                .then(|| "Repo".into()),
            name: slug.into(),
            description: format!("Desc {slug}"),
            when_to_use: format!("Use {slug}"),
            triggers: Vec::new(),
            applies_to: SkillAppliesTo::default(),
            required_connectors: Vec::new(),
            slash: slash.into(),
            user_invocable: true,
            argument_hint: None,
            arguments: Vec::new(),
            surfaces: Vec::new(),
            default_model: None,
            default_effort: None,
            connector_statuses: Vec::new(),
            stats: SkillStats::default(),
            read_only: matches!(scope, SkillScope::External | SkillScope::PersonalExternal),
            frontmatter_error: None,
            changed_at: None,
        }
    }

    #[test]
    fn capability_gating_degrades_gracefully_across_api_levels() {
        assert!(!SkillsState::is_supported(34, true));
        assert!(SkillsState::is_supported(35, true));
        assert!(!SkillsState::is_supported(53, false));
        assert!(SkillsState::is_supported(54, false));

        // API level 53: no personal_skills.* or slash.* calls.
        let mut s53 = SkillsState::default();
        let cid = CompanyId::from("c1");
        let calls53 = s53.ensure_loaded(53, Some(&cid));
        assert!(calls53.iter().all(|c| matches!(
            c,
            SkillsCall::ListCompany(_) | SkillsCall::ListCompanySources(_)
        )));
        assert_eq!(
            s53.visible_tabs(53, true),
            vec![SkillsTab::All, SkillsTab::Company, SkillsTab::Linked]
        );

        // API level 54 with zero companies: Personal + Linked, no Commands tab, no company calls.
        let mut s54 = SkillsState::default();
        let calls54 = s54.ensure_loaded(54, None);
        assert!(calls54.iter().all(|c| matches!(
            c,
            SkillsCall::ListPersonal | SkillsCall::ListPersonalSources
        )));
        assert_eq!(
            s54.visible_tabs(54, false),
            vec![SkillsTab::All, SkillsTab::Personal, SkillsTab::Linked]
        );

        // API level 55 with zero companies: adds Commands tab & harness.commands (refresh=false).
        let mut s55 = SkillsState::default();
        let calls55 = s55.ensure_loaded(55, None);
        assert!(calls55.contains(&SkillsCall::LoadHarnessCommands { refresh: false }));
        assert!(calls55.contains(&SkillsCall::LoadControlCatalog));
        assert!(s55.visible_tabs(55, false).contains(&SkillsTab::Commands));
    }

    #[test]
    fn remote_sessions_block_local_scan_import_link_and_harness_command_refresh() {
        let mut state = SkillsState::default();
        let remote_ctx = SkillsViewCtx {
            api_level: 56,
            is_remote: true,
            company_id: None,
            teams: &[],
            harnesses: &[],
        };

        // `i` is blocked when remote and never opens ImportLink.
        let eff = state.on_key(key(KeyCode::Char('i')), &remote_ctx);
        assert_eq!(eff, Some(SkillsEffect::Handled));
        assert_eq!(state.view, SkillsView::List);
        assert!(state.notice.as_deref().unwrap_or("").contains("local-only"));

        // `R` on Slash commands tab is blocked when remote (zero refresh RPC calls).
        state.tab = SkillsTab::Commands;
        state.notice = None;
        let eff = state.on_key(key(KeyCode::Char('R')), &remote_ctx);
        assert_eq!(eff, Some(SkillsEffect::Handled));
        assert!(state.notice.as_deref().unwrap_or("").contains("local-only"));

        // Local session allows `R` refresh and `i` import/link.
        let local_ctx = SkillsViewCtx {
            is_remote: false,
            ..remote_ctx
        };
        let eff = state.on_key(key(KeyCode::Char('R')), &local_ctx);
        assert_eq!(
            eff,
            Some(SkillsEffect::Calls(vec![SkillsCall::LoadHarnessCommands {
                refresh: true
            }]))
        );

        state.tab = SkillsTab::Personal;
        let eff = state.on_key(key(KeyCode::Char('i')), &local_ctx);
        assert_eq!(eff, Some(SkillsEffect::Handled));
        assert!(matches!(state.view, SkillsView::ImportLink(_)));
        // Typing path + Ctrl+F emits personal_skills.scan locally.
        if let SkillsView::ImportLink(form) = &mut state.view {
            form.path = "/tmp/my-skills".into();
        }
        let eff = state.on_key(ctrl('f'), &local_ctx);
        assert_eq!(
            eff,
            Some(SkillsEffect::Calls(vec![SkillsCall::ScanPersonal(
                PersonalSkillsScanParams {
                    source_path: "/tmp/my-skills".into()
                }
            )]))
        );
    }

    #[test]
    fn shadowed_aliases_show_qualified_name() {
        let mut state = SkillsState::default();
        state
            .company_skills
            .push(sample_skill(SkillScope::Company, "review", "review"));
        state
            .personal_skills
            .push(sample_skill(SkillScope::Personal, "review", "review"));
        state
            .personal_skills
            .push(sample_skill(SkillScope::Personal, "model", "model"));

        let filtered = state.filtered_skills(&[]);
        // Company "review" wins bare alias; Personal "review" is shadowed -> personal:review.
        let company_row = filtered
            .iter()
            .find(|(s, _)| s.scope == SkillScope::Company && s.slug == "review")
            .unwrap();
        assert_eq!(company_row.1, None);

        let personal_row = filtered
            .iter()
            .find(|(s, _)| s.scope == SkillScope::Personal && s.slug == "review")
            .unwrap();
        assert_eq!(personal_row.1.as_deref(), Some("personal:review"));

        // Reserved "model" alias is always shadowed -> personal:model.
        let reserved_row = filtered
            .iter()
            .find(|(s, _)| s.scope == SkillScope::Personal && s.slug == "model")
            .unwrap();
        assert_eq!(reserved_row.1.as_deref(), Some("personal:model"));
    }
}
