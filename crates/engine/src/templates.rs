//! Company templates and portable bundle export/import (`plan/36`, API level 37).
//!
//! One Company Bundle format serves three jobs:
//! 1. Exporting any existing company into a secret-free, deterministic directory or `.zerohead.tar.gz`.
//! 2. Importing a bundle atomically into a new company with all agents and routines paused.
//! 3. Embedding curated starter templates directly in the binary via `include_str!`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path};

use base64::Engine as _;
use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use serde::{Deserialize, Serialize};
use tar::{Archive, Builder, EntryType, Header};
use zerohead_core::{
    AdapterKind, Agent, AgentId, AgentTrust, BUNDLE_SCHEMA_VERSION, BudgetScope,
    BundleAgentPreview, BundleBudgetPreview, BundlePreview, BundleProjectPreview,
    BundleRoutinePreview, BundleSource, BundleTeamPreview, CompaniesExportResult,
    CompaniesImportParams, CompaniesImportPreviewResult, Company, CompanyId,
    DEFAULT_RESERVATION_E7, ExportOptions, ExportStrippedCounts, FallbackMode, FallbackTarget,
    ImportMapping, ImportResult, MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UPLOAD_BYTES,
    MAX_BUNDLE_FILES, MAX_BUNDLE_PAGE_BYTES, MAX_BUNDLE_UNCOMPRESSED_BYTES, MAX_FALLBACK_CHAIN,
    RoutineNotify, RoutineSchedule, SecretWarning, TaskKind, TaskPriority, TaskStatus, TeamId,
    TeamPlace, TemplateSummary, enum_str, now_ms,
};
use zerohead_memory::{Author, MemoryRepo, validate_path as validate_memory_path};
use zerohead_runner::harness;
use zerohead_store::{CompanyDb, NewAgent, NewRoutine, NewTask, Store};

use crate::agent_config;
use crate::hiring::{MAX_INSTRUCTIONS_CHARS, MAX_NAME_CHARS, MAX_TITLE_CHARS};
use crate::{Engine, EngineError, Result};

/// Built-in curated starter templates embedded from `templates/`.
struct EmbeddedTemplate {
    id: &'static str,
    files: &'static [(&'static str, &'static str)],
}

const EMBEDDED_TEMPLATES: &[EmbeddedTemplate] = &[
    EmbeddedTemplate {
        id: "solo-saas-founder",
        files: &[
            (
                "company.toml",
                include_str!("../../../templates/solo-saas-founder/company.toml"),
            ),
            (
                "agents/ada/instructions.md",
                include_str!("../../../templates/solo-saas-founder/agents/ada/instructions.md"),
            ),
            (
                "agents/bo/instructions.md",
                include_str!("../../../templates/solo-saas-founder/agents/bo/instructions.md"),
            ),
            (
                "agents/cy/instructions.md",
                include_str!("../../../templates/solo-saas-founder/agents/cy/instructions.md"),
            ),
            (
                "memory/knowledge/start-here.md",
                include_str!("../../../templates/solo-saas-founder/memory/knowledge/start-here.md"),
            ),
            (
                "memory/knowledge/product.md",
                include_str!("../../../templates/solo-saas-founder/memory/knowledge/product.md"),
            ),
            (
                "memory/decisions/principles.md",
                include_str!("../../../templates/solo-saas-founder/memory/decisions/principles.md"),
            ),
            (
                "memory/skills/shipping-checklist.md",
                include_str!(
                    "../../../templates/solo-saas-founder/memory/skills/shipping-checklist.md"
                ),
            ),
        ],
    },
    EmbeddedTemplate {
        id: "software-eng-team",
        files: &[
            (
                "company.toml",
                include_str!("../../../templates/software-eng-team/company.toml"),
            ),
            (
                "agents/ada/instructions.md",
                include_str!("../../../templates/software-eng-team/agents/ada/instructions.md"),
            ),
            (
                "agents/bo/instructions.md",
                include_str!("../../../templates/software-eng-team/agents/bo/instructions.md"),
            ),
            (
                "agents/cy/instructions.md",
                include_str!("../../../templates/software-eng-team/agents/cy/instructions.md"),
            ),
            (
                "agents/dee/instructions.md",
                include_str!("../../../templates/software-eng-team/agents/dee/instructions.md"),
            ),
            (
                "memory/knowledge/start-here.md",
                include_str!("../../../templates/software-eng-team/memory/knowledge/start-here.md"),
            ),
            (
                "memory/decisions/architecture.md",
                include_str!(
                    "../../../templates/software-eng-team/memory/decisions/architecture.md"
                ),
            ),
            (
                "memory/skills/code-review.md",
                include_str!("../../../templates/software-eng-team/memory/skills/code-review.md"),
            ),
            (
                "memory/teams/engineering/conventions.md",
                include_str!(
                    "../../../templates/software-eng-team/memory/teams/engineering/conventions.md"
                ),
            ),
        ],
    },
    EmbeddedTemplate {
        id: "growth-outreach-studio",
        files: &[
            (
                "company.toml",
                include_str!("../../../templates/growth-outreach-studio/company.toml"),
            ),
            (
                "agents/ada/instructions.md",
                include_str!(
                    "../../../templates/growth-outreach-studio/agents/ada/instructions.md"
                ),
            ),
            (
                "agents/bo/instructions.md",
                include_str!("../../../templates/growth-outreach-studio/agents/bo/instructions.md"),
            ),
            (
                "agents/cy/instructions.md",
                include_str!("../../../templates/growth-outreach-studio/agents/cy/instructions.md"),
            ),
            (
                "memory/knowledge/start-here.md",
                include_str!(
                    "../../../templates/growth-outreach-studio/memory/knowledge/start-here.md"
                ),
            ),
            (
                "memory/knowledge/icp-and-positioning.md",
                include_str!(
                    "../../../templates/growth-outreach-studio/memory/knowledge/icp-and-positioning.md"
                ),
            ),
            (
                "memory/skills/editorial-voice.md",
                include_str!(
                    "../../../templates/growth-outreach-studio/memory/skills/editorial-voice.md"
                ),
            ),
            (
                "memory/teams/growth/channels.md",
                include_str!(
                    "../../../templates/growth-outreach-studio/memory/teams/growth/channels.md"
                ),
            ),
        ],
    },
];

// ---- Manifest & Bundle Data Structures -----------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BundleManifest {
    schema_version: u32,
    company: ManifestCompany,
    #[serde(default)]
    settings: ManifestSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    projects: Vec<ManifestProject>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    teams: Vec<ManifestTeam>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agents: Vec<ManifestAgent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    routines: Vec<ManifestRoutine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    budgets: Vec<ManifestBudget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestCompany {
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestSettings {
    #[serde(default)]
    agents_edit_own_instructions: bool,
    #[serde(default)]
    agents_hire_without_approval: bool,
    #[serde(default)]
    agents_use_all_connectors: bool,
    #[serde(default = "default_true")]
    outside_calls_need_approval: bool,
    #[serde(default)]
    agents_delete_without_approval: bool,
    #[serde(default)]
    company_skills_need_approval: bool,
    #[serde(default)]
    granular_connector_access: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    default_fallback_chain: Vec<FallbackTarget>,
}

impl Default for ManifestSettings {
    fn default() -> Self {
        Self {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: false,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            company_skills_need_approval: false,
            granular_connector_access: false,
            default_fallback_chain: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestProject {
    slug: String,
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestTeam {
    slug: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_team: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestAgent {
    slug: String,
    name: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reports_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team: Option<String>,
    #[serde(default)]
    independent: bool,
    #[serde(default)]
    trust: AgentTrust,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    heartbeat_interval_s: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    can_edit_own_instructions: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    use_all_connectors: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback_mode: Option<FallbackMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fallback_chain: Vec<FallbackTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instructions_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instructions: Option<String>,
    #[serde(default)]
    runtime: ManifestRuntime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestRuntime {
    #[serde(default = "default_adapter")]
    recommended_adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recommended_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bypass_approvals_and_sandbox: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_approve: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allowed_tools: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disallowed_tools: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tools: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exclude_tools: Option<String>,
}

impl Default for ManifestRuntime {
    fn default() -> Self {
        Self {
            recommended_adapter: AdapterKind::ClaudeCode,
            recommended_model: None,
            effort: None,
            thinking: None,
            permission_mode: None,
            sandbox: None,
            bypass_approvals_and_sandbox: None,
            agent: None,
            auto_approve: None,
            provider: None,
            allowed_tools: None,
            disallowed_tools: None,
            tools: None,
            exclude_tools: None,
        }
    }
}

fn default_adapter() -> AdapterKind {
    AdapterKind::ClaudeCode
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestRoutine {
    slug: String,
    title: String,
    agent: String,
    schedule: RoutineSchedule,
    time_zone: String,
    #[serde(default)]
    notify: RoutineNotify,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    instructions: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestBudget {
    scope: BudgetScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit_dollars: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit_e7: Option<i64>,
    #[serde(default = "default_warn_percent")]
    warn_percent: i64,
    #[serde(default = "default_true")]
    hard_stop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reservation_dollars: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reservation_e7: Option<i64>,
}

fn default_warn_percent() -> i64 {
    80
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TasksManifest {
    #[serde(default)]
    tasks: Vec<ManifestTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestTask {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_task_status")]
    status: TaskStatus,
    #[serde(default = "default_task_priority")]
    priority: TaskPriority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assignee_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assignee_team: Option<String>,
}

fn default_task_status() -> TaskStatus {
    TaskStatus::Backlog
}

fn default_task_priority() -> TaskPriority {
    TaskPriority::Medium
}

/// Validated, in-memory representation of a Company Bundle ready for preview or atomic import.
#[derive(Debug, Clone)]
struct ParsedBundle {
    manifest: BundleManifest,
    instructions: HashMap<String, String>,
    company_memory: Vec<(String, String)>,
    agent_memories: HashMap<String, Vec<(String, String)>>,
    tasks: Vec<ManifestTask>,
    warnings: Vec<String>,
    source_label: String,
}

// ---- Public API ----------------------------------------------------------------

/// Lists all built-in starter templates embedded in the binary.
pub fn list_templates() -> Result<Vec<TemplateSummary>> {
    let mut out = Vec::with_capacity(EMBEDDED_TEMPLATES.len());
    for tpl in EMBEDDED_TEMPLATES {
        let mut files = BTreeMap::new();
        for (path, content) in tpl.files {
            files.insert((*path).to_owned(), normalize_lf(content).into_bytes());
        }
        let parsed = parse_bundle_files(files, format!("template: {}", tpl.id))?;
        let preview = build_preview(&parsed);
        out.push(TemplateSummary {
            id: tpl.id.to_owned(),
            name: preview.company_name.clone(),
            description: preview.description.clone(),
            team_count: preview.teams.len() as u32,
            agent_count: preview.agents.len() as u32,
            routine_count: preview.routines.len() as u32,
            budget_count: preview.budgets.len() as u32,
            memory_page_count: preview.memory_page_count,
            preview,
        });
    }
    Ok(out)
}

/// Exports a company into a portable bundle (dry-run, `.zerohead.tar.gz`, or directory).
///
/// Never starts or wakes any agent. Can run against `Store::open_read_only`.
pub fn export_company(
    store: &Store,
    company_id: &CompanyId,
    options: &ExportOptions,
) -> Result<CompaniesExportResult> {
    let company = store.get_company(company_id)?;
    let db = store.company_read_only(company_id)?;
    let company_dir = store.company_dir(company_id);

    let (files, preview, stripped_counts, warnings) =
        build_export_bundle(&company, &db, &company_dir, options)?;

    if !options.dry_run && options.strict && !warnings.is_empty() {
        let places: Vec<String> = warnings
            .iter()
            .map(|w| format!("{}:{} ({})", w.path, w.line, w.kind))
            .collect();
        return Err(EngineError::Invalid(format!(
            "export blocked by --strict secret scan: {}",
            places.join(", ")
        )));
    }

    let company_slug = sanitize_slug_base(&company.name, "company");
    let filename = format!("{company_slug}.zerohead.tar.gz");

    let archive_bytes_vec = write_tar_gz_bytes(&files)?;
    let archive_len = i64::try_from(archive_bytes_vec.len()).unwrap_or(i64::MAX);

    if options.dry_run {
        return Ok(CompaniesExportResult {
            filename,
            dry_run: true,
            written_path: None,
            archive_base64: None,
            archive_bytes: archive_len,
            preview,
            warnings,
            stripped_counts,
        });
    }

    if let Some(out_path) = options.out_path.as_deref() {
        let trimmed = out_path.trim();
        let dest = Path::new(trimmed);
        if trimmed.is_empty() {
            return Err(EngineError::Invalid("out_path must not be empty".into()));
        }
        let is_archive = trimmed.ends_with(".tar.gz") || trimmed.ends_with(".tgz");
        if is_archive {
            if let Some(parent) = dest.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            fs::write(dest, &archive_bytes_vec)?;
        } else {
            write_bundle_dir(dest, &files)?;
        }
        return Ok(CompaniesExportResult {
            filename,
            dry_run: false,
            written_path: Some(dest.display().to_string()),
            archive_base64: None,
            archive_bytes: archive_len,
            preview,
            warnings,
            stripped_counts,
        });
    }

    let archive_base64 = base64::engine::general_purpose::STANDARD.encode(&archive_bytes_vec);
    Ok(CompaniesExportResult {
        filename,
        dry_run: false,
        written_path: None,
        archive_base64: Some(archive_base64),
        archive_bytes: archive_len,
        preview,
        warnings,
        stripped_counts,
    })
}

/// Validates a bundle source and computes the per-agent harness/model mapping preview.
/// Writes nothing to disk or databases.
pub fn preview_import(
    store: &Store,
    source: &BundleSource,
    mapping: Option<&ImportMapping>,
) -> Result<CompaniesImportPreviewResult> {
    let parsed = load_bundle_source(source)?;
    let connected = connected_harnesses_in_order(store)?;
    let (resolved_agents, mapping_warnings) =
        resolve_agent_mappings(&parsed.manifest.agents, &connected, mapping)?;

    let mut preview = build_preview(&parsed);
    let mut warnings = preview.warnings.clone();
    for w in mapping_warnings {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    preview.warnings = warnings.clone();

    Ok(CompaniesImportPreviewResult {
        preview,
        agents: resolved_agents.into_iter().map(|r| r.mapping).collect(),
        connected_harnesses: connected,
        warnings,
    })
}

/// Imports a bundle atomically into a new company using a staging directory.
/// Every imported agent and routine starts paused ($0 spend on import).
pub fn import_company(engine: &Engine, params: &CompaniesImportParams) -> Result<ImportResult> {
    let parsed = load_bundle_source(&params.source)?;
    let connected = connected_harnesses_in_order(engine.store())?;
    let (resolved_agents, mapping_warnings) =
        resolve_agent_mappings(&parsed.manifest.agents, &connected, params.mapping.as_ref())?;

    let company_name = match params.name.as_deref().map(str::trim) {
        Some(custom) if !custom.is_empty() => custom.to_owned(),
        Some(_) => {
            return Err(EngineError::Invalid(
                "company name must not be empty".into(),
            ));
        }
        None => parsed.manifest.company.name.clone(),
    };
    if company_name.chars().count() > MAX_NAME_CHARS {
        return Err(EngineError::Invalid(format!(
            "company name must be at most {MAX_NAME_CHARS} characters"
        )));
    }

    let now = now_ms();
    let mut counts = ImportCounts::default();

    let company = engine.store().create_company_atomic::<EngineError, _>(
        &company_name,
        |company, db, staging_dir| {
            apply_import_in_staging(
                company,
                db,
                staging_dir,
                &parsed,
                &resolved_agents,
                params.introduce_on_resume,
                now,
                &mut counts,
            )
        },
    )?;

    let mut warnings = parsed.warnings.clone();
    for w in mapping_warnings {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }

    engine.publish(
        &company.id,
        zerohead_core::Event::CompanyCreated {
            company: company.clone(),
        },
    );

    Ok(ImportResult {
        company,
        teams_created: counts.teams,
        agents_created: counts.agents,
        projects_created: counts.projects,
        routines_created: counts.routines,
        budgets_created: counts.budgets,
        memory_pages_imported: counts.memory_pages,
        tasks_created: counts.tasks,
        warnings,
    })
}

#[derive(Default)]
struct ImportCounts {
    teams: u32,
    agents: u32,
    projects: u32,
    routines: u32,
    budgets: u32,
    memory_pages: u32,
    tasks: u32,
}

/// Validates and writes all bundle contents inside the staging directory & SQLite database.
#[allow(clippy::too_many_arguments)]
fn apply_import_in_staging(
    _company: &Company,
    db: &CompanyDb,
    staging_dir: &Path,
    parsed: &ParsedBundle,
    resolved_agents: &[ResolvedAgent],
    introduce_on_resume: bool,
    now: i64,
    counts: &mut ImportCounts,
) -> Result<()> {
    // 1. Company settings
    let s = &parsed.manifest.settings;
    db.update_company_settings_ext(
        Some(s.agents_edit_own_instructions),
        Some(s.agents_hire_without_approval),
        Some(s.agents_use_all_connectors),
        Some(s.outside_calls_need_approval),
        Some(s.agents_delete_without_approval),
        Some(&s.default_fallback_chain),
        Some(s.company_skills_need_approval),
        None,
        None,
        Some(s.granular_connector_access),
        None,
    )?;

    // 2. Projects (local paths never imported — empty until attached by owner)
    let mut project_ids: HashMap<String, zerohead_core::ProjectId> = HashMap::new();
    for project in &parsed.manifest.projects {
        let created = db.create_project(&project.name, "")?;
        project_ids.insert(project.slug.clone(), created.id);
        counts.projects += 1;
    }

    // 3. Agents (created paused, without reports_to/team yet so cyclic/nested references resolve cleanly)
    let mut agent_ids: HashMap<String, AgentId> = HashMap::new();
    let mut created_agents: HashMap<String, Agent> = HashMap::new();
    for (spec, resolved) in parsed.manifest.agents.iter().zip(resolved_agents.iter()) {
        let instructions = parsed
            .instructions
            .get(&spec.slug)
            .cloned()
            .unwrap_or_default();
        let new = NewAgent {
            name: spec.name.clone(),
            title: spec.title.clone(),
            reports_to: None,
            adapter: resolved.mapping.target_adapter,
            adapter_config: resolved.adapter_config.clone(),
            trust: spec.trust,
            heartbeat_interval_s: spec.heartbeat_interval_s,
            instructions,
            independent: spec.independent,
            paused: true,
            project_ids: Vec::new(),
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        };
        let agent = if introduce_on_resume {
            let (intro_title, intro_desc) = if spec.independent {
                (
                    format!("Meet {}", spec.name),
                    intro_task_description_on_its_own(&spec.title),
                )
            } else {
                (
                    crate::hiring::INTRO_TASK_TITLE.to_owned(),
                    crate::hiring::intro_task_description(&spec.title),
                )
            };
            db.create_agent_with_introduction(new, &intro_title, &intro_desc)?
                .0
        } else {
            db.create_agent(new)?
        };
        agent_ids.insert(spec.slug.clone(), agent.id.clone());
        created_agents.insert(spec.slug.clone(), agent);
        counts.agents += 1;
    }

    // 4. Teams in topological order (parents before children)
    let mut team_ids: HashMap<String, TeamId> = HashMap::new();
    let ordered_teams = topological_teams(&parsed.manifest.teams)?;
    for team in ordered_teams {
        let place = TeamPlace {
            agent_id: team
                .parent_agent
                .as_ref()
                .and_then(|slug| agent_ids.get(slug).cloned()),
            team_id: team
                .parent_team
                .as_ref()
                .and_then(|slug| team_ids.get(slug).cloned()),
        };
        let created = db.create_team(&team.name, &place)?;
        team_ids.insert(team.slug.clone(), created.id);
        counts.teams += 1;
    }

    // 5. Wire team membership, reports_to, and per-agent overrides via save_agent_and_team
    for spec in &parsed.manifest.agents {
        let mut agent = created_agents
            .get(&spec.slug)
            .cloned()
            .ok_or_else(|| EngineError::Internal("missing created agent".into()))?;
        agent.can_edit_own_instructions = spec.can_edit_own_instructions;
        agent.use_all_connectors = spec.use_all_connectors;
        agent.fallback_chain = spec.fallback_chain.clone();
        agent.fallback_mode = spec.fallback_mode;
        if let Some(boss_slug) = &spec.reports_to {
            let boss_id = agent_ids
                .get(boss_slug)
                .ok_or_else(|| EngineError::Invalid(format!("unknown reports_to `{boss_slug}`")))?;
            agent.reports_to = Some(boss_id.clone());
        }
        let team_opt: Option<Option<&TeamId>> = match &spec.team {
            Some(team_slug) => {
                let tid = team_ids
                    .get(team_slug)
                    .ok_or_else(|| EngineError::Invalid(format!("unknown team `{team_slug}`")))?;
                Some(Some(tid))
            }
            None => None,
        };
        db.save_agent_and_team(&agent, team_opt)?;
    }

    // 6. Routines (always forced paused = true on import so $0 is spent until owner turns them on)
    let local_zone = resolve_local_zone();
    for routine in &parsed.manifest.routines {
        let agent_id = agent_ids
            .get(&routine.agent)
            .ok_or_else(|| {
                EngineError::Invalid(format!("unknown routine agent `{}`", routine.agent))
            })?
            .clone();
        let time_zone = if routine.time_zone.eq_ignore_ascii_case("local") {
            local_zone.clone()
        } else {
            routine.time_zone.clone()
        };
        db.create_routine(
            NewRoutine {
                title: routine.title.clone(),
                instructions: routine.instructions.clone(),
                agent_id,
                schedule: routine.schedule.clone(),
                time_zone,
                paused: true,
                notify: routine.notify,
                anchor_at: now - now.rem_euclid(60_000),
            },
            now,
            &|_, _, _| None,
        )?;
        counts.routines += 1;
    }

    // 7. Budgets
    for budget in &parsed.manifest.budgets {
        let limit_e7 = budget_limit_e7(budget)?;
        let reservation_e7 = budget_reservation_e7(budget)?;
        let agent_id =
            match (&budget.scope, &budget.agent) {
                (BudgetScope::Agent, Some(slug)) => Some(agent_ids.get(slug).ok_or_else(|| {
                    EngineError::Invalid(format!("unknown budget agent `{slug}`"))
                })?),
                _ => None,
            };
        let team_id =
            match (&budget.scope, &budget.team) {
                (BudgetScope::Team, Some(slug)) => Some(team_ids.get(slug).ok_or_else(|| {
                    EngineError::Invalid(format!("unknown budget team `{slug}`"))
                })?),
                _ => None,
            };
        db.upsert_budget(
            budget.scope,
            agent_id,
            team_id,
            limit_e7,
            budget.warn_percent,
            budget.hard_stop,
            reservation_e7,
        )?;
        counts.budgets += 1;
    }

    // 8. Optional task templates (only backlog/todo, never wakes or runs while agents are paused)
    for task in &parsed.tasks {
        let project_id = task
            .project
            .as_ref()
            .and_then(|slug| project_ids.get(slug).cloned());
        let assignee_agent_id = task
            .assignee_agent
            .as_ref()
            .and_then(|slug| agent_ids.get(slug).cloned());
        let assignee_team_id = task
            .assignee_team
            .as_ref()
            .and_then(|slug| team_ids.get(slug).cloned());
        db.create_task(NewTask {
            title: task.title.clone(),
            description: task.description.clone(),
            status: task.status,
            kind: TaskKind::Work,
            priority: task.priority,
            project_id: project_id.clone(),
            inherit_default_project: project_id.is_none(),
            assignee_agent_id,
            assignee_team_id,
            parent_task_id: None,
            created_by: zerohead_core::Actor::User,
            blocked_by: Vec::new(),
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            invoked_skill_path: None,
            invocation: None,
        })?;
        counts.tasks += 1;
    }

    // 9. Company & team memory (rewriting teams/<slug>/ -> teams/<new-team-id>/)
    let commit_msg = format!("Imported from {}", parsed.source_label);
    let author = Author {
        name: "Owner".to_owned(),
        id: "user".to_owned(),
    };
    let mut company_pages: Vec<(String, String)> = Vec::new();
    for (rel_path, content) in &parsed.company_memory {
        if let Some(rest) = rel_path.strip_prefix("teams/")
            && let Some((team_slug, tail)) = rest.split_once('/')
        {
            let Some(new_team_id) = team_ids.get(team_slug) else {
                continue;
            };
            let rewritten = format!("teams/{}/{}", new_team_id.as_str(), tail);
            validate_memory_path(&rewritten)?;
            company_pages.push((rewritten, content.clone()));
        } else {
            validate_memory_path(rel_path)?;
            company_pages.push((rel_path.clone(), content.clone()));
        }
    }
    if !company_pages.is_empty() {
        let repo = MemoryRepo::open(staging_dir)?;
        repo.write_many(&company_pages, &author, &commit_msg)?;
        counts.memory_pages += company_pages.len() as u32;
    }

    // 10. Independent agent private memory
    for (agent_slug, pages) in &parsed.agent_memories {
        if pages.is_empty() {
            continue;
        }
        let Some(agent_id) = agent_ids.get(agent_slug) else {
            continue;
        };
        let agent_dir = crate::memory::agent_memory_dir(staging_dir, agent_id);
        let repo = MemoryRepo::open(&agent_dir)?;
        repo.write_many(pages, &author, &commit_msg)?;
        counts.memory_pages += pages.len() as u32;
    }

    Ok(())
}

// ---- Export Builder & Secret Scanner -------------------------------------------

type BuiltExportBundle = (
    BTreeMap<String, Vec<u8>>,
    BundlePreview,
    ExportStrippedCounts,
    Vec<SecretWarning>,
);

fn build_export_bundle(
    company: &Company,
    db: &CompanyDb,
    company_dir: &Path,
    options: &ExportOptions,
) -> Result<BuiltExportBundle> {
    let settings = db.company_settings()?;
    let projects = db.list_projects()?;
    let teams = db.list_teams()?;
    let live_agents = db.list_agents()?;
    let archived_agents = db.list_archived_agents()?;
    let deleted_agents = db.list_deleted_agents()?;
    let routines = db.list_routines(None)?;
    let budgets = db.list_budgets()?;
    let connectors = db.list_connectors()?;
    let triggers = db.list_triggers(None, now_ms())?;
    let runtime_rows = db.count_runtime_rows()?;

    let mut stripped = ExportStrippedCounts {
        connectors_stripped: (connectors.len() + triggers.len()) as u32,
        archived_agents_stripped: (archived_agents.len() + deleted_agents.len()) as u32,
        runtime_rows_stripped: runtime_rows,
        ..ExportStrippedCounts::default()
    };

    let mut preview_warnings = Vec::new();

    // Deterministic slug allocation
    let mut sorted_projects = projects.clone();
    sorted_projects.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    let mut project_slugs = SlugAllocator::default();
    let mut project_id_to_slug = HashMap::new();
    let mut manifest_projects = Vec::new();
    for p in sorted_projects {
        let slug = project_slugs.alloc(&p.name, "project");
        project_id_to_slug.insert(p.id, slug.clone());
        manifest_projects.push(ManifestProject { slug, name: p.name });
    }
    manifest_projects.sort_by(|a, b| a.slug.cmp(&b.slug));

    let mut sorted_agents = live_agents.clone();
    sorted_agents.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    let mut agent_slugs = SlugAllocator::default();
    let mut agent_id_to_slug = HashMap::new();
    for a in &sorted_agents {
        let slug = agent_slugs.alloc(&a.name, "agent");
        agent_id_to_slug.insert(a.id.clone(), slug);
    }

    let mut sorted_teams = teams.clone();
    sorted_teams.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    let mut team_slugs = SlugAllocator::default();
    let mut team_id_to_slug = HashMap::new();
    for t in &sorted_teams {
        let slug = team_slugs.alloc(&t.name, "team");
        team_id_to_slug.insert(t.id.clone(), slug);
    }

    let mut manifest_teams = Vec::new();
    for t in &sorted_teams {
        let slug = team_id_to_slug[&t.id].clone();
        manifest_teams.push(ManifestTeam {
            slug,
            name: t.name.clone(),
            parent_agent: t
                .parent_agent_id
                .as_ref()
                .and_then(|id| agent_id_to_slug.get(id).cloned()),
            parent_team: t
                .parent_team_id
                .as_ref()
                .and_then(|id| team_id_to_slug.get(id).cloned()),
        });
    }
    manifest_teams.sort_by(|a, b| a.slug.cmp(&b.slug));

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut memory_page_count: u32 = 0;
    let mut manifest_agents = Vec::new();
    for a in &sorted_agents {
        let slug = agent_id_to_slug[&a.id].clone();
        let (runtime, secrets_count, machine_local_warning) =
            strip_adapter_config(a.adapter, &a.adapter_config, &a.name);
        stripped.secrets_stripped += secrets_count;
        if let Some(w) = machine_local_warning {
            preview_warnings.push(w);
        }

        let instructions_rel = format!("agents/{slug}/instructions.md");
        let normalized_instructions = normalize_lf(&a.instructions);
        files.insert(
            instructions_rel.clone(),
            normalized_instructions.into_bytes(),
        );

        let team_slug = a
            .team_id
            .as_ref()
            .and_then(|tid| team_id_to_slug.get(tid).cloned());
        let reports_to_slug = if team_slug.is_some() {
            None
        } else {
            a.reports_to
                .as_ref()
                .and_then(|rid| agent_id_to_slug.get(rid).cloned())
        };

        manifest_agents.push(ManifestAgent {
            slug: slug.clone(),
            name: a.name.clone(),
            title: a.title.clone(),
            reports_to: reports_to_slug,
            team: team_slug,
            independent: a.independent,
            trust: a.trust,
            heartbeat_interval_s: a.heartbeat_interval_s,
            can_edit_own_instructions: a.can_edit_own_instructions,
            use_all_connectors: a.use_all_connectors,
            fallback_mode: a.fallback_mode,
            fallback_chain: a.fallback_chain.clone(),
            instructions_file: Some(instructions_rel),
            instructions: None,
            runtime,
        });

        // Independent agent private memory
        if a.independent {
            let agent_dir = crate::memory::agent_memory_dir(company_dir, &a.id);
            let mem_export =
                read_memory_folder_for_export(&agent_dir, options.include_handoffs, &mut stripped)?;
            for (rel_path, content) in mem_export {
                files.insert(
                    format!("agents/{slug}/memory/{rel_path}"),
                    normalize_lf(&content).into_bytes(),
                );
                memory_page_count += 1;
            }
        }
    }
    manifest_agents.sort_by(|a, b| a.slug.cmp(&b.slug));

    // Routines
    let mut sorted_routines = routines.clone();
    sorted_routines.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    let mut routine_slugs = SlugAllocator::default();
    let mut manifest_routines = Vec::new();
    for r in sorted_routines {
        let Some(agent_slug) = agent_id_to_slug.get(&r.agent_id).cloned() else {
            continue;
        };
        let slug = routine_slugs.alloc(&r.title, "routine");
        manifest_routines.push(ManifestRoutine {
            slug,
            title: r.title,
            agent: agent_slug,
            schedule: r.schedule,
            time_zone: r.time_zone,
            notify: r.notify,
            paused: r.paused,
            instructions: normalize_lf(&r.instructions),
        });
    }
    manifest_routines.sort_by(|a, b| a.slug.cmp(&b.slug));

    // Budgets
    let mut manifest_budgets = Vec::new();
    for b in budgets {
        let team_slug = match (&b.scope, &b.team_id) {
            (BudgetScope::Team, Some(tid)) => match team_id_to_slug.get(tid) {
                Some(slug) => Some(slug.clone()),
                None => continue,
            },
            _ => None,
        };
        let agent_slug = match (&b.scope, &b.agent_id) {
            (BudgetScope::Agent, Some(aid)) => match agent_id_to_slug.get(aid) {
                Some(slug) => Some(slug.clone()),
                None => continue,
            },
            _ => None,
        };
        manifest_budgets.push(ManifestBudget {
            scope: b.scope,
            team: team_slug,
            agent: agent_slug,
            limit_dollars: Some(e7_to_dollars(b.limit_e7)),
            limit_e7: Some(b.limit_e7),
            warn_percent: b.warn_percent,
            hard_stop: b.hard_stop,
            reservation_dollars: Some(e7_to_dollars(b.reservation_e7)),
            reservation_e7: Some(b.reservation_e7),
        });
    }
    manifest_budgets.sort_by(|a, b| {
        enum_str(&a.scope)
            .cmp(&enum_str(&b.scope))
            .then(a.team.cmp(&b.team))
            .then(a.agent.cmp(&b.agent))
    });

    // Company & team memory
    let company_mem =
        read_memory_folder_for_export(company_dir, options.include_handoffs, &mut stripped)?;
    for (rel_path, content) in company_mem {
        if let Some(rest) = rel_path.strip_prefix("teams/") {
            if let Some((raw_team_id, tail)) = rest.split_once('/') {
                let tid = TeamId::from(raw_team_id);
                if let Some(team_slug) = team_id_to_slug.get(&tid) {
                    files.insert(
                        format!("memory/teams/{team_slug}/{tail}"),
                        normalize_lf(&content).into_bytes(),
                    );
                    memory_page_count += 1;
                } else {
                    preview_warnings.push(format!(
                        "Skipped memory page `{rel_path}` belonging to removed team `{raw_team_id}`."
                    ));
                }
            }
        } else {
            files.insert(
                format!("memory/{rel_path}"),
                normalize_lf(&content).into_bytes(),
            );
            memory_page_count += 1;
        }
    }

    // Optional task templates (backlog/todo only, never comments/runs/costs/closed)
    let mut task_template_count: u32 = 0;
    if options.include_task_templates {
        let tasks = db.list_tasks(&zerohead_store::TaskFilter::default())?;
        let mut exported_tasks = Vec::new();
        for t in tasks {
            if t.kind != TaskKind::Work
                || !matches!(t.status, TaskStatus::Backlog | TaskStatus::Todo)
            {
                continue;
            }
            let assignee_agent = t
                .assignee_agent_id
                .as_ref()
                .and_then(|aid| agent_id_to_slug.get(aid).cloned());
            let assignee_team = t
                .assignee_team_id
                .as_ref()
                .and_then(|tid| team_id_to_slug.get(tid).cloned());
            let project = t
                .project_id
                .as_ref()
                .and_then(|pid| project_id_to_slug.get(pid).cloned());
            exported_tasks.push(ManifestTask {
                title: t.title,
                description: normalize_lf(&t.description),
                status: t.status,
                priority: t.priority,
                project,
                assignee_agent,
                assignee_team,
            });
        }
        exported_tasks.sort_by(|a, b| a.title.cmp(&b.title));
        task_template_count = exported_tasks.len() as u32;
        if !exported_tasks.is_empty() {
            let tasks_toml = toml::to_string_pretty(&TasksManifest {
                tasks: exported_tasks,
            })
            .map_err(|e| EngineError::Internal(format!("serialize tasks.toml: {e}")))?;
            files.insert(
                "tasks.toml".to_owned(),
                normalize_lf(&tasks_toml).into_bytes(),
            );
        }
    }

    let manifest = BundleManifest {
        schema_version: BUNDLE_SCHEMA_VERSION,
        company: ManifestCompany {
            name: company.name.clone(),
            description: String::new(),
        },
        settings: ManifestSettings {
            agents_edit_own_instructions: settings.agents_edit_own_instructions,
            agents_hire_without_approval: settings.agents_hire_without_approval,
            agents_use_all_connectors: settings.agents_use_all_connectors,
            outside_calls_need_approval: settings.outside_calls_need_approval,
            agents_delete_without_approval: settings.agents_delete_without_approval,
            company_skills_need_approval: settings.company_skills_need_approval,
            granular_connector_access: settings.granular_connector_access,
            default_fallback_chain: settings.default_fallback_chain,
        },
        projects: manifest_projects,
        teams: manifest_teams,
        agents: manifest_agents,
        routines: manifest_routines,
        budgets: manifest_budgets,
    };

    let manifest_toml = toml::to_string_pretty(&manifest)
        .map_err(|e| EngineError::Internal(format!("serialize company.toml: {e}")))?;
    files.insert(
        "company.toml".to_owned(),
        normalize_lf(&manifest_toml).into_bytes(),
    );

    let secret_warnings = scan_for_secrets(&files);

    let preview = preview_from_manifest(
        &manifest,
        memory_page_count,
        task_template_count,
        preview_warnings,
    );

    Ok((files, preview, stripped, secret_warnings))
}

/// Strips secrets (`env`, `headers`) and machine-local settings (`command`, `session_dir`, `url`).
fn strip_adapter_config(
    adapter: AdapterKind,
    config: &serde_json::Value,
    agent_name: &str,
) -> (ManifestRuntime, u32, Option<String>) {
    let mut secrets_count: u32 = 0;
    let obj = config.as_object();
    if let Some(obj) = obj {
        for key in ["env", "headers"] {
            if let Some(map) = obj.get(key).and_then(|v| v.as_object()) {
                secrets_count += map.len() as u32;
            }
        }
        for key in ["command", "session_dir", "url"] {
            if obj.contains_key(key) {
                secrets_count += 1;
            }
        }
    }

    let warning = match adapter {
        AdapterKind::Http | AdapterKind::Process => Some(format!(
            "Agent \"{agent_name}\" uses {} (machine-local); it will remap to a connected harness on import.",
            enum_str(&adapter)
        )),
        _ => None,
    };

    let str_opt = |k: &str| {
        obj.and_then(|m| m.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let bool_opt = |k: &str| obj.and_then(|m| m.get(k)).and_then(|v| v.as_bool());

    let runtime = ManifestRuntime {
        recommended_adapter: adapter,
        recommended_model: str_opt("model"),
        effort: str_opt("effort"),
        thinking: str_opt("thinking"),
        permission_mode: str_opt("permission_mode"),
        sandbox: str_opt("sandbox"),
        bypass_approvals_and_sandbox: bool_opt("bypass_approvals_and_sandbox"),
        agent: str_opt("agent"),
        auto_approve: bool_opt("auto_approve"),
        provider: str_opt("provider"),
        allowed_tools: str_opt("allowed_tools"),
        disallowed_tools: str_opt("disallowed_tools"),
        tools: str_opt("tools"),
        exclude_tools: str_opt("exclude_tools"),
    };

    (runtime, secrets_count, warning)
}

/// Reads committed-layout memory pages from `<base_dir>/memory/` without mutating disk or reading `.git/`.
fn read_memory_folder_for_export(
    base_dir: &Path,
    include_handoffs: bool,
    stripped: &mut ExportStrippedCounts,
) -> Result<Vec<(String, String)>> {
    let pending_dir = base_dir.join("memory-pending");
    if pending_dir.is_dir()
        && let Ok(entries) = fs::read_dir(&pending_dir)
    {
        for entry in entries.flatten() {
            if entry.path().extension().and_then(|s| s.to_str()) == Some("json") {
                stripped.proposals_stripped += 1;
            }
        }
    }

    let mem_root = base_dir.join("memory");
    let Ok(root_meta) = fs::symlink_metadata(&mem_root) else {
        return Ok(Vec::new());
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Ok(Vec::new());
    }

    // Explicit allowlist so private `notes/` captures and `people/` contacts are never
    // silently included in exported company templates.
    const EXPORTABLE_MEMORY_FOLDERS: &[&str] =
        &["decisions", "skills", "knowledge", "handoffs", "teams"];

    let mut out = Vec::new();
    for &folder in EXPORTABLE_MEMORY_FOLDERS {
        let dir = mem_root.join(folder);
        let Ok(dir_meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
            continue;
        }
        let mut stack = vec![dir];
        while let Some(current) = stack.pop() {
            let entries = fs::read_dir(&current)?;
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                let meta = fs::symlink_metadata(&path)?;
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md")
                {
                    let rel = path
                        .strip_prefix(&mem_root)
                        .map_err(|e| EngineError::Internal(e.to_string()))?;
                    let rel_str = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    if validate_memory_path(&rel_str).is_err() {
                        continue;
                    }
                    if folder == "handoffs" && !include_handoffs {
                        stripped.handoffs_stripped += 1;
                        continue;
                    }
                    let text = fs::read_to_string(&path)?;
                    out.push((rel_str, text));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Scans all exported `.md` and `.toml` text for high-confidence secret patterns.
/// Never echoes or records the secret value itself.
pub fn scan_for_secrets(files: &BTreeMap<String, Vec<u8>>) -> Vec<SecretWarning> {
    let mut warnings = Vec::new();
    for (path, bytes) in files {
        if !path.ends_with(".md") && !path.ends_with(".toml") && !path.ends_with(".json") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if let Some(kind) = detect_secret_in_line(line) {
                warnings.push(SecretWarning {
                    path: path.clone(),
                    line: (idx + 1) as u32,
                    kind: kind.to_owned(),
                });
            }
        }
    }
    warnings
}

fn detect_secret_in_line(line: &str) -> Option<&'static str> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        return Some("PEM private key block");
    }
    let bytes = line.as_bytes();
    for (i, _) in line.char_indices() {
        let boundary = i == 0 || !is_token_char(bytes[i - 1]);
        if !boundary {
            continue;
        }
        let rest = &line[i..];
        if has_prefix_token(rest, "sk-ant-", 10, is_key_char) {
            return Some("Anthropic API key (sk-ant-)");
        }
        if has_prefix_token(rest, "sk-", 16, is_key_char) {
            return Some("Secret key (sk-)");
        }
        if has_prefix_token(rest, "ghp_", 16, is_alnum_underscore)
            || has_prefix_token(rest, "gho_", 16, is_alnum_underscore)
            || has_prefix_token(rest, "ghu_", 16, is_alnum_underscore)
            || has_prefix_token(rest, "ghs_", 16, is_alnum_underscore)
        {
            return Some("GitHub token");
        }
        if has_prefix_token(rest, "xoxb-", 10, is_key_char)
            || has_prefix_token(rest, "xapp-", 10, is_key_char)
        {
            return Some("Slack token");
        }
        if has_prefix_token(rest, "AIza", 20, is_key_char) {
            return Some("Google API key (AIza)");
        }
        if has_prefix_token(rest, "AKIA", 16, |b| {
            b.is_ascii_uppercase() || b.is_ascii_digit()
        }) {
            return Some("AWS access key (AKIA)");
        }
        if has_prefix_token(rest, "zhc_", 12, is_key_char)
            || has_prefix_token(rest, "zhd_", 12, is_key_char)
        {
            return Some("zerohead credential");
        }
        if has_prefix_token(rest, "re_", 20, is_alnum_underscore) {
            return Some("Resend API key (re_)");
        }
    }
    None
}

fn has_prefix_token(rest: &str, prefix: &str, min_tail: usize, pred: impl Fn(u8) -> bool) -> bool {
    let Some(after) = rest.strip_prefix(prefix) else {
        return false;
    };
    after.bytes().take_while(|b| pred(*b)).count() >= min_tail
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_alnum_underscore(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

// ---- Deterministic Tar.gz & Directory Writers ----------------------------------

fn write_tar_gz_bytes(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    let mut builder = Builder::new(gz);
    for (path, bytes) in files {
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_size(bytes.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, path, bytes.as_slice())
            .map_err(|e| EngineError::Internal(format!("tar write `{path}`: {e}")))?;
    }
    let gz = builder
        .into_inner()
        .map_err(|e| EngineError::Internal(format!("tar finalize: {e}")))?;
    gz.finish()
        .map_err(|e| EngineError::Internal(format!("gzip finalize: {e}")))
}

fn write_bundle_dir(dir: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    if dir.exists() {
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(EngineError::Invalid(format!(
                "`{}` is not a directory",
                dir.display()
            )));
        }
        let has_other = fs::read_dir(dir)?.next().is_some();
        if has_other && !dir.join("company.toml").is_file() {
            return Err(EngineError::Invalid(format!(
                "`{}` is not empty and does not contain a company.toml bundle",
                dir.display()
            )));
        }
    }
    fs::create_dir_all(dir)?;
    for (rel_path, bytes) in files {
        let dest = dir.join(rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(dest, bytes)?;
    }
    Ok(())
}

// ---- Hardened Bundle Reader & Validator ----------------------------------------

fn load_bundle_source(source: &BundleSource) -> Result<ParsedBundle> {
    match source {
        BundleSource::Template { template_id } => {
            let tpl = EMBEDDED_TEMPLATES
                .iter()
                .find(|t| t.id == template_id.trim())
                .ok_or_else(|| {
                    EngineError::Invalid(format!("unknown starter template `{template_id}`"))
                })?;
            let mut files = BTreeMap::new();
            for (path, content) in tpl.files {
                files.insert((*path).to_owned(), normalize_lf(content).into_bytes());
            }
            parse_bundle_files(files, format!("template: {}", tpl.id))
        }
        BundleSource::ArchiveBase64 { data } => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .map_err(|e| EngineError::Invalid(format!("invalid archive base64: {e}")))?;
            if bytes.len() > MAX_ARCHIVE_UPLOAD_BYTES {
                return Err(EngineError::Invalid(format!(
                    "uploaded archive exceeds {} byte limit",
                    MAX_ARCHIVE_UPLOAD_BYTES
                )));
            }
            let files = read_tar_gz_bytes(&bytes)?;
            parse_bundle_files(files, "uploaded bundle".to_owned())
        }
        BundleSource::Path { path } => {
            let p = Path::new(path.trim());
            if path.trim().is_empty() {
                return Err(EngineError::Invalid("bundle path must not be empty".into()));
            }
            if !p.exists() {
                return Err(EngineError::Invalid(format!(
                    "bundle path `{}` does not exist",
                    p.display()
                )));
            }
            let meta = fs::symlink_metadata(p)?;
            if meta.file_type().is_symlink() {
                return Err(EngineError::Invalid(
                    "bundle path must not be a symlink".into(),
                ));
            }
            if meta.is_dir() {
                let files = read_bundle_dir(p)?;
                parse_bundle_files(files, format!("bundle `{}`", p.display()))
            } else {
                if meta.len() as usize > MAX_ARCHIVE_COMPRESSED_BYTES {
                    return Err(EngineError::Invalid(format!(
                        "archive exceeds {} MiB compressed limit",
                        MAX_ARCHIVE_COMPRESSED_BYTES / (1024 * 1024)
                    )));
                }
                let bytes = fs::read(p)?;
                let files = read_tar_gz_bytes(&bytes)?;
                parse_bundle_files(files, format!("archive `{}`", p.display()))
            }
        }
    }
}

const MAX_TAR_ENTRIES: usize = 2_000;
const MAX_TAR_STREAM_BYTES: usize =
    MAX_BUNDLE_UNCOMPRESSED_BYTES + (MAX_TAR_ENTRIES * 1024) + 65_536;

/// Hardened `.zerohead.tar.gz` reader enforcing type, path traversal, file count, and size caps.
fn read_tar_gz_bytes(compressed: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    if compressed.len() > MAX_ARCHIVE_COMPRESSED_BYTES {
        return Err(EngineError::Invalid(
            "compressed archive exceeds 16 MiB limit".into(),
        ));
    }
    let decoder = GzDecoder::new(compressed).take((MAX_TAR_STREAM_BYTES + 1) as u64);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| EngineError::Invalid(format!("invalid tar.gz archive: {e}")))?;

    let mut raw_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut total_entries: usize = 0;
    let mut total_bytes: usize = 0;

    for entry in entries {
        total_entries += 1;
        if total_entries > MAX_TAR_ENTRIES {
            return Err(EngineError::Invalid(format!(
                "archive exceeds the {MAX_TAR_ENTRIES} entry limit"
            )));
        }
        let mut entry =
            entry.map_err(|e| EngineError::Invalid(format!("corrupt tar entry: {e}")))?;
        let entry_type = entry.header().entry_type();
        if entry_type == EntryType::Directory {
            let rel = entry
                .path()
                .map_err(|e| EngineError::Invalid(format!("invalid tar path: {e}")))?;
            sanitize_archive_rel_path(&rel)?;
            continue;
        }
        if entry_type != EntryType::Regular {
            return Err(EngineError::Invalid(
                "archive contains unsupported entry type (symlinks and special files are forbidden)"
                    .into(),
            ));
        }

        let rel = entry
            .path()
            .map_err(|e| EngineError::Invalid(format!("invalid tar path: {e}")))?;
        let clean = sanitize_archive_rel_path(&rel)?;
        if clean.is_empty() {
            return Err(EngineError::Invalid(
                "archive file entry must have a non-empty path".into(),
            ));
        }
        if !seen_paths.insert(clean.clone()) {
            return Err(EngineError::Invalid(format!(
                "archive contains duplicate entry `{clean}`"
            )));
        }

        if raw_files.len() >= MAX_BUNDLE_FILES {
            return Err(EngineError::Invalid(format!(
                "archive exceeds the {MAX_BUNDLE_FILES} file limit"
            )));
        }

        let size = entry.header().size().unwrap_or(0) as usize;
        if size > MAX_BUNDLE_PAGE_BYTES {
            return Err(EngineError::Invalid(format!(
                "archive entry `{clean}` exceeds the 256 KiB per-file limit"
            )));
        }

        let mut buf = Vec::with_capacity(size.min(MAX_BUNDLE_PAGE_BYTES));
        entry
            .by_ref()
            .take((MAX_BUNDLE_PAGE_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| EngineError::Invalid(format!("failed reading `{clean}`: {e}")))?;
        if buf.len() > MAX_BUNDLE_PAGE_BYTES {
            return Err(EngineError::Invalid(format!(
                "archive entry `{clean}` exceeds the 256 KiB per-file limit"
            )));
        }
        total_bytes = total_bytes.saturating_add(buf.len());
        if total_bytes > MAX_BUNDLE_UNCOMPRESSED_BYTES {
            return Err(EngineError::Invalid(
                "archive exceeds the 16 MiB uncompressed size limit".into(),
            ));
        }

        raw_files.push((clean, buf));
    }

    Ok(strip_optional_wrapper_dir(raw_files))
}

fn read_bundle_dir(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut total_bytes: usize = 0;
    let mut stack = vec![dir.to_path_buf()];

    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                return Err(EngineError::Invalid(format!(
                    "bundle directory must not contain symlinks (`{}`)",
                    path.display()
                )));
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if files.len() >= MAX_BUNDLE_FILES {
                    return Err(EngineError::Invalid(format!(
                        "bundle exceeds the {MAX_BUNDLE_FILES} file limit"
                    )));
                }
                if meta.len() as usize > MAX_BUNDLE_PAGE_BYTES {
                    return Err(EngineError::Invalid(format!(
                        "file `{}` exceeds the 256 KiB per-file limit",
                        path.display()
                    )));
                }
                let bytes = fs::read(&path)?;
                total_bytes = total_bytes.saturating_add(bytes.len());
                if total_bytes > MAX_BUNDLE_UNCOMPRESSED_BYTES {
                    return Err(EngineError::Invalid(
                        "bundle exceeds the 16 MiB uncompressed size limit".into(),
                    ));
                }
                let rel = path
                    .strip_prefix(dir)
                    .map_err(|e| EngineError::Internal(e.to_string()))?;
                let clean = sanitize_archive_rel_path(rel)?;
                files.insert(clean, bytes);
            }
        }
    }
    Ok(files)
}

fn sanitize_archive_rel_path(path: &Path) -> Result<String> {
    let raw = path.to_string_lossy();
    if raw.contains('\\') || raw.contains('\0') || raw.contains(':') {
        return Err(EngineError::Invalid(format!("invalid bundle path `{raw}`")));
    }
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| EngineError::Invalid("non-UTF-8 path in bundle".into()))?;
                if s.is_empty() || s.contains('\0') || s.contains(':') || s == ".." {
                    return Err(EngineError::Invalid(format!("invalid bundle path `{raw}`")));
                }
                parts.push(s.to_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(EngineError::Invalid(format!(
                    "path traversal or absolute path is forbidden (`{raw}`)"
                )));
            }
        }
    }
    if parts.is_empty() {
        return Ok(String::new());
    }
    Ok(parts.join("/"))
}

/// If `company.toml` / `company.json` sits inside a single top-level directory (`foo/company.toml`),
/// unwrap that single common prefix cleanly.
fn strip_optional_wrapper_dir(raw_files: Vec<(String, Vec<u8>)>) -> BTreeMap<String, Vec<u8>> {
    let has_root_manifest = raw_files
        .iter()
        .any(|(p, _)| p == "company.toml" || p == "company.json");
    if !has_root_manifest && !raw_files.is_empty() {
        let first_prefix = raw_files[0].0.split('/').next().unwrap_or("").to_owned();
        if !first_prefix.is_empty()
            && raw_files
                .iter()
                .all(|(p, _)| p.starts_with(&format!("{first_prefix}/")))
        {
            let prefix_len = first_prefix.len() + 1;
            let mut out = BTreeMap::new();
            for (p, b) in raw_files {
                out.insert(p[prefix_len..].to_owned(), b);
            }
            return out;
        }
    }
    raw_files.into_iter().collect()
}

fn parse_bundle_files(
    files: BTreeMap<String, Vec<u8>>,
    source_label: String,
) -> Result<ParsedBundle> {
    let manifest: BundleManifest = if let Some(toml_bytes) = files.get("company.toml") {
        let text = std::str::from_utf8(toml_bytes)
            .map_err(|_| EngineError::Invalid("company.toml must be valid UTF-8".into()))?;
        toml::from_str(text)
            .map_err(|e| EngineError::Invalid(format!("invalid company.toml: {e}")))?
    } else if let Some(json_bytes) = files.get("company.json") {
        let text = std::str::from_utf8(json_bytes)
            .map_err(|_| EngineError::Invalid("company.json must be valid UTF-8".into()))?;
        serde_json::from_str(text)
            .map_err(|e| EngineError::Invalid(format!("invalid company.json: {e}")))?
    } else {
        return Err(EngineError::Invalid(
            "bundle is missing company.toml (or company.json)".into(),
        ));
    };

    if manifest.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(EngineError::Invalid(format!(
            "unsupported bundle schema_version {}; expected {}",
            manifest.schema_version, BUNDLE_SCHEMA_VERSION
        )));
    }

    let company_name = manifest.company.name.trim();
    if company_name.is_empty() || company_name.chars().count() > MAX_NAME_CHARS {
        return Err(EngineError::Invalid(format!(
            "company.name must be 1 to {MAX_NAME_CHARS} characters"
        )));
    }

    // Validate default fallback chain if present
    if !manifest.settings.default_fallback_chain.is_empty() {
        validate_bundle_fallback_chain(&manifest.settings.default_fallback_chain)?;
    }

    // Projects
    let mut project_slugs = HashSet::new();
    for p in &manifest.projects {
        check_slug(&p.slug, "project slug")?;
        if !project_slugs.insert(p.slug.clone()) {
            return Err(EngineError::Invalid(format!(
                "duplicate project slug `{}`",
                p.slug
            )));
        }
        if p.name.trim().is_empty() {
            return Err(EngineError::Invalid(format!(
                "project `{}` name must not be empty",
                p.slug
            )));
        }
    }

    // Agents
    let mut agent_slugs = HashSet::new();
    let mut agents_by_slug = HashMap::new();
    let mut instructions = HashMap::new();
    for a in &manifest.agents {
        check_slug(&a.slug, "agent slug")?;
        if !agent_slugs.insert(a.slug.clone()) {
            return Err(EngineError::Invalid(format!(
                "duplicate agent slug `{}`",
                a.slug
            )));
        }
        if a.name.trim().is_empty() || a.name.chars().count() > MAX_NAME_CHARS {
            return Err(EngineError::Invalid(format!(
                "agent `{}` name must be 1 to {MAX_NAME_CHARS} characters",
                a.slug
            )));
        }
        if a.title.trim().is_empty() || a.title.chars().count() > MAX_TITLE_CHARS {
            return Err(EngineError::Invalid(format!(
                "agent `{}` title must be 1 to {MAX_TITLE_CHARS} characters",
                a.slug
            )));
        }
        if let Some(hb) = a.heartbeat_interval_s
            && hb <= 0
        {
            return Err(EngineError::Invalid(format!(
                "agent `{}` heartbeat_interval_s must be greater than 0",
                a.slug
            )));
        }
        if !a.fallback_chain.is_empty() {
            validate_bundle_fallback_chain(&a.fallback_chain)?;
        }

        let instr_text = match (&a.instructions_file, &a.instructions) {
            (Some(file_path), _) => {
                let bytes = files.get(file_path).ok_or_else(|| {
                    EngineError::Invalid(format!(
                        "agent `{}` references missing instructions_file `{file_path}`",
                        a.slug
                    ))
                })?;
                let text = std::str::from_utf8(bytes).map_err(|_| {
                    EngineError::Invalid(format!("`{file_path}` must be valid UTF-8"))
                })?;
                normalize_lf(text)
            }
            (None, Some(inline)) => normalize_lf(inline),
            (None, None) => String::new(),
        };
        if instr_text.chars().count() > MAX_INSTRUCTIONS_CHARS {
            return Err(EngineError::Invalid(format!(
                "agent `{}` instructions exceed {MAX_INSTRUCTIONS_CHARS} characters",
                a.slug
            )));
        }
        instructions.insert(a.slug.clone(), instr_text);
        agents_by_slug.insert(a.slug.clone(), a);
    }

    // Teams & acyclicity
    let mut team_slugs = HashSet::new();
    for t in &manifest.teams {
        check_slug(&t.slug, "team slug")?;
        if !team_slugs.insert(t.slug.clone()) {
            return Err(EngineError::Invalid(format!(
                "duplicate team slug `{}`",
                t.slug
            )));
        }
        if t.name.trim().is_empty() || t.name.chars().count() > zerohead_core::TEAM_NAME_CHARS {
            return Err(EngineError::Invalid(format!(
                "team `{}` name must be 1 to {} characters",
                t.slug,
                zerohead_core::TEAM_NAME_CHARS
            )));
        }
        if t.parent_agent.is_some() && t.parent_team.is_some() {
            return Err(EngineError::Invalid(format!(
                "team `{}` cannot set both parent_agent and parent_team",
                t.slug
            )));
        }
        if let Some(pa) = &t.parent_agent {
            let Some(parent) = agents_by_slug.get(pa) else {
                return Err(EngineError::Invalid(format!(
                    "team `{}` references unknown parent_agent `{pa}`",
                    t.slug
                )));
            };
            if parent.independent {
                return Err(EngineError::Invalid(format!(
                    "team `{}` cannot sit under independent agent `{pa}`",
                    t.slug
                )));
            }
        }
    }
    for t in &manifest.teams {
        if let Some(pt) = &t.parent_team
            && !team_slugs.contains(pt)
        {
            return Err(EngineError::Invalid(format!(
                "team `{}` references unknown parent_team `{pt}`",
                t.slug
            )));
        }
    }
    topological_teams(&manifest.teams)?;

    // Agent hierarchy & independent rules
    for a in &manifest.agents {
        if a.independent && (a.team.is_some() || a.reports_to.is_some()) {
            return Err(EngineError::Invalid(format!(
                "independent agent `{}` cannot have a team or reports_to",
                a.slug
            )));
        }
        if a.team.is_some() && a.reports_to.is_some() {
            return Err(EngineError::Invalid(format!(
                "agent `{}` cannot set both team and reports_to",
                a.slug
            )));
        }
        if let Some(team) = &a.team
            && !team_slugs.contains(team)
        {
            return Err(EngineError::Invalid(format!(
                "agent `{}` references unknown team `{team}`",
                a.slug
            )));
        }
        if let Some(boss_slug) = &a.reports_to {
            let Some(boss) = agents_by_slug.get(boss_slug) else {
                return Err(EngineError::Invalid(format!(
                    "agent `{}` references unknown reports_to `{boss_slug}`",
                    a.slug
                )));
            };
            if boss.independent {
                return Err(EngineError::Invalid(format!(
                    "agent `{}` cannot report to independent agent `{boss_slug}`",
                    a.slug
                )));
            }
        }
    }
    check_agent_tree_acyclic(&manifest.teams, &manifest.agents)?;

    // Routines
    let mut routine_slugs = HashSet::new();
    for r in &manifest.routines {
        check_slug(&r.slug, "routine slug")?;
        if !routine_slugs.insert(r.slug.clone()) {
            return Err(EngineError::Invalid(format!(
                "duplicate routine slug `{}`",
                r.slug
            )));
        }
        if !agent_slugs.contains(&r.agent) {
            return Err(EngineError::Invalid(format!(
                "routine `{}` references unknown agent `{}`",
                r.slug, r.agent
            )));
        }
        if r.title.trim().is_empty() || r.title.chars().count() > zerohead_core::ROUTINE_TITLE_CHARS
        {
            return Err(EngineError::Invalid(format!(
                "routine `{}` title must be 1 to {} characters",
                r.slug,
                zerohead_core::ROUTINE_TITLE_CHARS
            )));
        }
        if r.instructions.chars().count() > zerohead_core::ROUTINE_INSTRUCTIONS_CHARS {
            return Err(EngineError::Invalid(format!(
                "routine `{}` instructions exceed {} characters",
                r.slug,
                zerohead_core::ROUTINE_INSTRUCTIONS_CHARS
            )));
        }
        validate_routine_schedule(&r.schedule)?;
        if !r.time_zone.eq_ignore_ascii_case("local") {
            crate::routines::zone_of(&r.time_zone)?;
            if r.time_zone == "Factory" {
                return Err(EngineError::Invalid(
                    "routine time_zone cannot be `Factory`".into(),
                ));
            }
        }
    }

    // Budgets
    let mut seen_company_budget = false;
    let mut seen_team_budgets = HashSet::new();
    let mut seen_agent_budgets = HashSet::new();
    for b in &manifest.budgets {
        budget_limit_e7(b)?;
        budget_reservation_e7(b)?;
        if !(1..=100).contains(&b.warn_percent) {
            return Err(EngineError::Invalid(
                "budget warn_percent must be between 1 and 100".into(),
            ));
        }
        match b.scope {
            BudgetScope::Company => {
                if seen_company_budget {
                    return Err(EngineError::Invalid(
                        "bundle has more than one company budget".into(),
                    ));
                }
                seen_company_budget = true;
            }
            BudgetScope::Team => {
                let team = b.team.as_deref().ok_or_else(|| {
                    EngineError::Invalid("team budget requires `team` slug".into())
                })?;
                if !team_slugs.contains(team) {
                    return Err(EngineError::Invalid(format!(
                        "team budget references unknown team `{team}`"
                    )));
                }
                if !seen_team_budgets.insert(team.to_owned()) {
                    return Err(EngineError::Invalid(format!(
                        "duplicate team budget for `{team}`"
                    )));
                }
            }
            BudgetScope::Agent => {
                let agent = b.agent.as_deref().ok_or_else(|| {
                    EngineError::Invalid("agent budget requires `agent` slug".into())
                })?;
                if !agent_slugs.contains(agent) {
                    return Err(EngineError::Invalid(format!(
                        "agent budget references unknown agent `{agent}`"
                    )));
                }
                if !seen_agent_budgets.insert(agent.to_owned()) {
                    return Err(EngineError::Invalid(format!(
                        "duplicate agent budget for `{agent}`"
                    )));
                }
            }
        }
    }

    // Memory pages
    let mut warnings = Vec::new();
    let mut company_memory = Vec::new();
    let mut agent_memories: HashMap<String, Vec<(String, String)>> = HashMap::new();

    for (path, bytes) in &files {
        if let Some(rel) = path.strip_prefix("memory/") {
            if !rel.ends_with(".md") {
                continue;
            }
            let text = std::str::from_utf8(bytes)
                .map_err(|_| EngineError::Invalid(format!("`{path}` must be valid UTF-8")))?;
            if let Some(rest) = rel.strip_prefix("teams/") {
                if let Some((team_slug, tail)) = rest.split_once('/') {
                    if !team_slugs.contains(team_slug) {
                        warnings.push(format!(
                            "Skipped `{path}` because team `{team_slug}` is not in this bundle."
                        ));
                        continue;
                    }
                    let check_path = format!("teams/{team_slug}/{tail}");
                    validate_memory_path(&check_path)?;
                } else {
                    return Err(EngineError::Invalid(format!(
                        "invalid team memory path `{path}`"
                    )));
                }
            } else {
                validate_memory_path(rel)?;
            }
            company_memory.push((rel.to_owned(), normalize_lf(text)));
        } else if let Some(rest) = path.strip_prefix("agents/")
            && let Some((agent_slug, tail)) = rest.split_once('/')
            && let Some(rel) = tail.strip_prefix("memory/")
        {
            if !rel.ends_with(".md") {
                continue;
            }
            let Some(agent) = agents_by_slug.get(agent_slug) else {
                warnings.push(format!(
                    "Skipped `{path}` because agent `{agent_slug}` is not in this bundle."
                ));
                continue;
            };
            if !agent.independent {
                return Err(EngineError::Invalid(format!(
                    "`{path}` is only valid for an independent agent"
                )));
            }
            validate_memory_path(rel)?;
            let text = std::str::from_utf8(bytes)
                .map_err(|_| EngineError::Invalid(format!("`{path}` must be valid UTF-8")))?;
            agent_memories
                .entry(agent_slug.to_owned())
                .or_default()
                .push((rel.to_owned(), normalize_lf(text)));
        }
    }

    // Optional tasks.toml
    let mut tasks = Vec::new();
    if let Some(tasks_bytes) = files.get("tasks.toml") {
        let text = std::str::from_utf8(tasks_bytes)
            .map_err(|_| EngineError::Invalid("tasks.toml must be valid UTF-8".into()))?;
        let parsed_tasks: TasksManifest = toml::from_str(text)
            .map_err(|e| EngineError::Invalid(format!("invalid tasks.toml: {e}")))?;
        for t in parsed_tasks.tasks {
            if t.title.trim().is_empty() {
                return Err(EngineError::Invalid(
                    "task template title must not be empty".into(),
                ));
            }
            if !matches!(t.status, TaskStatus::Backlog | TaskStatus::Todo) {
                return Err(EngineError::Invalid(
                    "task templates may only use `backlog` or `todo` status".into(),
                ));
            }
            if t.assignee_agent.is_some() && t.assignee_team.is_some() {
                return Err(EngineError::Invalid(
                    "task template cannot assign both agent and team".into(),
                ));
            }
            if let Some(p) = &t.project
                && !project_slugs.contains(p)
            {
                return Err(EngineError::Invalid(format!(
                    "task template references unknown project `{p}`"
                )));
            }
            if let Some(a) = &t.assignee_agent
                && !agent_slugs.contains(a)
            {
                return Err(EngineError::Invalid(format!(
                    "task template references unknown agent `{a}`"
                )));
            }
            if let Some(tm) = &t.assignee_team
                && !team_slugs.contains(tm)
            {
                return Err(EngineError::Invalid(format!(
                    "task template references unknown team `{tm}`"
                )));
            }
            tasks.push(t);
        }
    }

    Ok(ParsedBundle {
        manifest,
        instructions,
        company_memory,
        agent_memories,
        tasks,
        warnings,
        source_label,
    })
}

fn validate_bundle_fallback_chain(chain: &[FallbackTarget]) -> Result<()> {
    if chain.len() > MAX_FALLBACK_CHAIN {
        return Err(EngineError::Invalid(format!(
            "at most {MAX_FALLBACK_CHAIN} fallback targets are allowed"
        )));
    }
    for target in chain {
        if !crate::fallback::is_harness_adapter(target.adapter) {
            return Err(EngineError::Invalid(format!(
                "{} cannot be used as a fallback target",
                enum_str(&target.adapter)
            )));
        }
        let cfg = crate::fallback::target_to_config(target);
        agent_config::check_strings(&cfg).map_err(EngineError::Invalid)?;
        agent_config::prepare(target.adapter, None, &cfg).map_err(EngineError::Invalid)?;
    }
    Ok(())
}

fn validate_routine_schedule(schedule: &RoutineSchedule) -> Result<()> {
    match schedule {
        RoutineSchedule::Daily { at } => {
            if zerohead_core::parse_clock(at).is_none() {
                return Err(EngineError::Invalid(format!(
                    "invalid routine clock `{at}` (expected HH:MM)"
                )));
            }
        }
        RoutineSchedule::Weekdays { days, at } => {
            if days.is_empty() {
                return Err(EngineError::Invalid(
                    "weekday routine must include at least one day".into(),
                ));
            }
            if zerohead_core::parse_clock(at).is_none() {
                return Err(EngineError::Invalid(format!(
                    "invalid routine clock `{at}` (expected HH:MM)"
                )));
            }
        }
        RoutineSchedule::EveryHours { hours } => {
            if !(1..=24).contains(hours) {
                return Err(EngineError::Invalid(
                    "routine every_hours must be 1 to 24".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Topologically orders teams (parents before children) and rejects cycles.
fn topological_teams(teams: &[ManifestTeam]) -> Result<Vec<ManifestTeam>> {
    let by_slug: HashMap<&str, &ManifestTeam> =
        teams.iter().map(|t| (t.slug.as_str(), t)).collect();
    let mut state: HashMap<&str, u8> = HashMap::new(); // 0=unvisited, 1=visiting, 2=done
    let mut out = Vec::with_capacity(teams.len());

    fn visit<'a>(
        slug: &'a str,
        by_slug: &HashMap<&'a str, &'a ManifestTeam>,
        state: &mut HashMap<&'a str, u8>,
        out: &mut Vec<ManifestTeam>,
    ) -> Result<()> {
        match state.get(slug).copied().unwrap_or(0) {
            2 => return Ok(()),
            1 => {
                return Err(EngineError::Invalid(format!(
                    "cycle detected in teams involving `{slug}`"
                )));
            }
            _ => {}
        }
        state.insert(slug, 1);
        let team = by_slug[slug];
        if let Some(parent) = team.parent_team.as_deref() {
            visit(parent, by_slug, state, out)?;
        }
        state.insert(slug, 2);
        out.push(team.clone());
        Ok(())
    }

    for team in teams {
        visit(&team.slug, &by_slug, &mut state, &mut out)?;
    }
    Ok(out)
}

/// Verifies the combined reporting tree (teams + `reports_to`) is acyclic.
fn check_agent_tree_acyclic(teams: &[ManifestTeam], agents: &[ManifestAgent]) -> Result<()> {
    let team_by_slug: HashMap<&str, &ManifestTeam> =
        teams.iter().map(|t| (t.slug.as_str(), t)).collect();

    fn team_above<'a>(
        team_by_slug: &HashMap<&'a str, &'a ManifestTeam>,
        mut slug: &'a str,
    ) -> Option<&'a str> {
        let mut seen = HashSet::new();
        while seen.insert(slug) {
            let t = team_by_slug.get(slug)?;
            if let Some(agent) = t.parent_agent.as_deref() {
                return Some(agent);
            }
            slug = t.parent_team.as_deref()?;
        }
        None
    }

    let mut boss_of: HashMap<&str, Option<&str>> = HashMap::new();
    for a in agents {
        let boss = if let Some(team) = a.team.as_deref() {
            team_above(&team_by_slug, team)
        } else {
            a.reports_to.as_deref()
        };
        boss_of.insert(a.slug.as_str(), boss);
    }

    for a in agents {
        let mut seen = HashSet::from([a.slug.as_str()]);
        let mut cur = boss_of.get(a.slug.as_str()).copied().flatten();
        while let Some(next) = cur {
            if !seen.insert(next) {
                return Err(EngineError::Invalid(format!(
                    "cycle detected in agent reporting tree involving `{}`",
                    a.slug
                )));
            }
            cur = boss_of.get(next).copied().flatten();
        }
    }
    Ok(())
}

// ---- Harness & Model Remapping -------------------------------------------------

struct ResolvedAgent {
    mapping: zerohead_core::AgentHarnessMapping,
    adapter_config: serde_json::Value,
}

fn connected_harnesses_in_order(store: &Store) -> Result<Vec<AdapterKind>> {
    let connected: HashSet<AdapterKind> = store
        .list_harness_connections()?
        .into_iter()
        .map(|c| c.harness)
        .collect();
    Ok(harness::HARNESSES
        .into_iter()
        .filter(|kind| connected.contains(kind))
        .collect())
}

fn resolve_agent_mappings(
    agents: &[ManifestAgent],
    connected: &[AdapterKind],
    overrides: Option<&ImportMapping>,
) -> Result<(Vec<ResolvedAgent>, Vec<String>)> {
    let mut out = Vec::with_capacity(agents.len());
    let mut warnings = Vec::new();
    let mut warned_disconnected: HashSet<AdapterKind> = HashSet::new();

    for agent in agents {
        let recommended_adapter = agent.runtime.recommended_adapter;
        let recommended_model = agent.runtime.recommended_model.clone();

        // Determine target (adapter, model)
        let explicit_agent = overrides.and_then(|o| {
            o.agent_overrides
                .iter()
                .find(|entry| entry.agent_slug == agent.slug)
        });
        let mapped_pair = overrides.and_then(|o| {
            o.adapter_map
                .iter()
                .find(|pair| pair.from == recommended_adapter)
                .map(|pair| pair.to)
        });

        let (target_adapter, target_model, owner_overrode) = if let Some(ov) = explicit_agent {
            let model = ov.model.clone().or_else(|| {
                if ov.adapter == recommended_adapter {
                    recommended_model.clone()
                } else {
                    None
                }
            });
            (ov.adapter, model, true)
        } else if let Some(to) = mapped_pair {
            let model = if to == recommended_adapter {
                recommended_model.clone()
            } else {
                None
            };
            (to, model, true)
        } else if let Some(def) = overrides.and_then(|o| o.default_adapter) {
            let model = if def == recommended_adapter {
                recommended_model.clone()
            } else {
                None
            };
            (def, model, true)
        } else if harness::is_harness(recommended_adapter)
            && connected.contains(&recommended_adapter)
        {
            (recommended_adapter, recommended_model.clone(), false)
        } else if let Some(&primary) = connected.first() {
            (primary, None, false)
        } else {
            let fallback = if harness::is_harness(recommended_adapter) {
                recommended_adapter
            } else {
                AdapterKind::ClaudeCode
            };
            let model = if fallback == recommended_adapter {
                recommended_model.clone()
            } else {
                None
            };
            (fallback, model, false)
        };

        let is_connected = connected.contains(&target_adapter);
        let remapped = target_adapter != recommended_adapter;
        let note = if !is_connected {
            let label = harness::spec(target_adapter)
                .map_or_else(|| enum_str(&target_adapter), |s| s.label.to_owned());
            if warned_disconnected.insert(target_adapter) {
                warnings.push(format!(
                    "{label} is not connected yet — connect it in Settings -> Agent tools before resuming these agents."
                ));
            }
            Some(format!("{label} is not connected yet"))
        } else if remapped && !owner_overrode {
            let from_label = harness::spec(recommended_adapter)
                .map_or_else(|| enum_str(&recommended_adapter), |s| s.label.to_owned());
            let to_label = harness::spec(target_adapter)
                .map_or_else(|| enum_str(&target_adapter), |s| s.label.to_owned());
            Some(format!(
                "{from_label} is not connected; mapped to {to_label}"
            ))
        } else {
            None
        };

        let raw_config = build_compatible_adapter_config(
            target_adapter,
            &agent.runtime,
            target_model.as_deref(),
            target_adapter == recommended_adapter,
        );
        agent_config::check_strings(&raw_config).map_err(|err| {
            EngineError::Invalid(format!(
                "agent `{}` adapter config invalid for {}: {err}",
                agent.slug,
                enum_str(&target_adapter)
            ))
        })?;
        let prepared_config =
            agent_config::prepare(target_adapter, None, &raw_config).map_err(|err| {
                EngineError::Invalid(format!(
                    "agent `{}` adapter config invalid for {}: {err}",
                    agent.slug,
                    enum_str(&target_adapter)
                ))
            })?;

        out.push(ResolvedAgent {
            mapping: zerohead_core::AgentHarnessMapping {
                agent_slug: agent.slug.clone(),
                agent_name: agent.name.clone(),
                recommended_adapter,
                recommended_model,
                target_adapter,
                target_model,
                connected: is_connected,
                remapped,
                note,
            },
            adapter_config: prepared_config,
        });
    }

    Ok((out, warnings))
}

/// Builds a non-secret `adapter_config` object keeping only settings supported by `target`.
fn build_compatible_adapter_config(
    target: AdapterKind,
    runtime: &ManifestRuntime,
    model: Option<&str>,
    same_adapter: bool,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
        map.insert("model".to_owned(), serde_json::Value::String(m.to_owned()));
    }
    if !same_adapter {
        return serde_json::Value::Object(map);
    }

    // Keep compatible non-secret settings for the same adapter (never command/session_dir/url/env/headers)
    match target {
        AdapterKind::ClaudeCode => {
            insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
            insert_opt_str(
                &mut map,
                "permission_mode",
                runtime.permission_mode.as_deref(),
            );
            insert_opt_str(&mut map, "allowed_tools", runtime.allowed_tools.as_deref());
            insert_opt_str(
                &mut map,
                "disallowed_tools",
                runtime.disallowed_tools.as_deref(),
            );
        }
        AdapterKind::Codex => {
            insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
            insert_opt_str(&mut map, "sandbox", runtime.sandbox.as_deref());
            if let Some(b) = runtime.bypass_approvals_and_sandbox {
                map.insert("bypass_approvals_and_sandbox".to_owned(), b.into());
            }
        }
        AdapterKind::Opencode => {
            if map.contains_key("model") {
                insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
            }
            insert_opt_str(&mut map, "agent", runtime.agent.as_deref());
            if let Some(b) = runtime.auto_approve {
                map.insert("auto_approve".to_owned(), b.into());
            }
        }
        AdapterKind::Pi => {
            if map.contains_key("model") {
                insert_opt_str(&mut map, "provider", runtime.provider.as_deref());
            }
            insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
            if !map.contains_key("effort") {
                insert_opt_str(&mut map, "thinking", runtime.thinking.as_deref());
            }
            insert_opt_str(&mut map, "tools", runtime.tools.as_deref());
            insert_opt_str(&mut map, "exclude_tools", runtime.exclude_tools.as_deref());
        }
        AdapterKind::Cursor => {
            insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
        }
        AdapterKind::Antigravity => {
            insert_opt_str(&mut map, "effort", runtime.effort.as_deref());
            insert_opt_str(
                &mut map,
                "permission_mode",
                runtime.permission_mode.as_deref(),
            );
            insert_opt_str(&mut map, "sandbox", runtime.sandbox.as_deref());
        }
        AdapterKind::Http | AdapterKind::Process => {}
    }

    serde_json::Value::Object(map)
}

fn insert_opt_str(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) {
        map.insert(key.to_owned(), serde_json::Value::String(v.to_owned()));
    }
}

// ---- Helpers -------------------------------------------------------------------

fn build_preview(parsed: &ParsedBundle) -> BundlePreview {
    let mem_count =
        parsed.company_memory.len() + parsed.agent_memories.values().map(Vec::len).sum::<usize>();
    preview_from_manifest(
        &parsed.manifest,
        mem_count as u32,
        parsed.tasks.len() as u32,
        parsed.warnings.clone(),
    )
}

fn preview_from_manifest(
    manifest: &BundleManifest,
    memory_page_count: u32,
    task_template_count: u32,
    warnings: Vec<String>,
) -> BundlePreview {
    BundlePreview {
        company_name: manifest.company.name.clone(),
        description: manifest.company.description.clone(),
        schema_version: manifest.schema_version,
        projects: manifest
            .projects
            .iter()
            .map(|p| BundleProjectPreview {
                slug: p.slug.clone(),
                name: p.name.clone(),
            })
            .collect(),
        teams: manifest
            .teams
            .iter()
            .map(|t| BundleTeamPreview {
                slug: t.slug.clone(),
                name: t.name.clone(),
                parent_agent_slug: t.parent_agent.clone(),
                parent_team_slug: t.parent_team.clone(),
            })
            .collect(),
        agents: manifest
            .agents
            .iter()
            .map(|a| BundleAgentPreview {
                slug: a.slug.clone(),
                name: a.name.clone(),
                title: a.title.clone(),
                team_slug: a.team.clone(),
                reports_to_slug: a.reports_to.clone(),
                independent: a.independent,
                trust: a.trust,
                recommended_adapter: a.runtime.recommended_adapter,
                recommended_model: a.runtime.recommended_model.clone(),
            })
            .collect(),
        routines: manifest
            .routines
            .iter()
            .map(|r| BundleRoutinePreview {
                slug: r.slug.clone(),
                title: r.title.clone(),
                agent_slug: r.agent.clone(),
                schedule: r.schedule.clone(),
                time_zone: r.time_zone.clone(),
            })
            .collect(),
        budgets: manifest
            .budgets
            .iter()
            .map(|b| BundleBudgetPreview {
                scope: b.scope,
                team_slug: b.team.clone(),
                agent_slug: b.agent.clone(),
                limit_e7: budget_limit_e7(b).unwrap_or(0),
                hard_stop: b.hard_stop,
            })
            .collect(),
        memory_page_count,
        task_template_count,
        warnings,
    }
}

fn e7_to_dollars(e7: i64) -> f64 {
    (e7 as f64) / 10_000_000.0
}

fn dollars_to_e7(dollars: f64) -> Result<i64> {
    if !dollars.is_finite() || dollars < 0.0 || dollars > 1_000_000_000.0 {
        return Err(EngineError::Invalid("invalid budget dollar amount".into()));
    }
    Ok((dollars * 10_000_000.0).round() as i64)
}

fn budget_limit_e7(b: &ManifestBudget) -> Result<i64> {
    let e7 = if let Some(v) = b.limit_e7 {
        v
    } else if let Some(d) = b.limit_dollars {
        dollars_to_e7(d)?
    } else {
        return Err(EngineError::Invalid(
            "budget must specify limit_dollars or limit_e7".into(),
        ));
    };
    if e7 <= 0 {
        return Err(EngineError::Invalid(
            "budget limit must be greater than zero".into(),
        ));
    }
    Ok(e7)
}

fn budget_reservation_e7(b: &ManifestBudget) -> Result<i64> {
    let e7 = if let Some(v) = b.reservation_e7 {
        v
    } else if let Some(d) = b.reservation_dollars {
        dollars_to_e7(d)?
    } else {
        DEFAULT_RESERVATION_E7
    };
    if e7 < 0 {
        return Err(EngineError::Invalid(
            "budget reservation must not be negative".into(),
        ));
    }
    Ok(e7)
}

fn resolve_local_zone() -> String {
    let sys = jiff::tz::TimeZone::system();
    if let Some(name) = sys.iana_name()
        && name != "Factory"
        && crate::routines::zone_of(name).is_ok()
    {
        return name.to_owned();
    }
    "UTC".to_owned()
}

fn intro_task_description_on_its_own(title: &str) -> String {
    format!(
        "You have just started working directly for the owner as \"{title}\". You work on your \
         own: you have a memory of your own, which only you can read.\n\
         \n\
         1. Check your own memory using memory_list, memory_search and memory_read.\n\
         2. Call set_my_instructions with clear, concise starting instructions for your future \
         runs (and an updated title if helpful).\n\
         3. Greet the owner in your reply and ask what you should know: what they want from you, \
         how they like to work, and anything you should remember."
    )
}

fn normalize_lf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn check_slug(slug: &str, label: &str) -> Result<()> {
    let valid = !slug.is_empty()
        && slug.len() <= 48
        && slug.as_bytes()[0]
            .is_ascii_lowercase()
            .then_some(())
            .is_some()
        || (!slug.is_empty() && slug.as_bytes()[0].is_ascii_digit());
    let chars_ok = !slug.is_empty()
        && slug.len() <= 48
        && (slug.as_bytes()[0].is_ascii_lowercase() || slug.as_bytes()[0].is_ascii_digit())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid || !chars_ok {
        return Err(EngineError::Invalid(format!(
            "{label} `{slug}` must be 1..=48 lowercase ASCII letters, digits, or `-`"
        )));
    }
    Ok(())
}

#[derive(Default)]
struct SlugAllocator {
    used: HashSet<String>,
}

impl SlugAllocator {
    fn alloc(&mut self, name: &str, fallback: &str) -> String {
        let base = sanitize_slug_base(name, fallback);
        if self.used.insert(base.clone()) {
            return base;
        }
        let mut idx = 2u32;
        loop {
            let suffix = format!("-{idx}");
            let max_base = 48usize.saturating_sub(suffix.len());
            let trimmed: String = base.chars().take(max_base).collect();
            let candidate = format!("{trimmed}{suffix}");
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
            idx += 1;
        }
    }
}

fn sanitize_slug_base(name: &str, fallback: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        let low = ch.to_ascii_lowercase();
        if low.is_ascii_lowercase() || low.is_ascii_digit() {
            slug.push(low);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        fallback.to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zerohead_core::{AgentStatus, HarnessConnection};

    fn test_engine(dir: &Path) -> Engine {
        let store = std::sync::Arc::new(Store::open(dir).unwrap());
        Engine::new(store, crate::EngineConfig::default())
    }

    #[test]
    fn embedded_starter_templates_validate_import_and_reexport_deterministically() {
        let templates = list_templates().unwrap();
        assert_eq!(templates.len(), 3);
        let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "solo-saas-founder",
                "software-eng-team",
                "growth-outreach-studio"
            ]
        );

        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        engine
            .store()
            .set_harness_connection(&HarnessConnection {
                harness: AdapterKind::ClaudeCode,
                path: "/usr/bin/claude".into(),
                version: "1.0".into(),
                connected_at: 1,
                settings_file: None,
            })
            .unwrap();

        for tpl in &templates {
            let result = import_company(
                &engine,
                &CompaniesImportParams {
                    source: BundleSource::Template {
                        template_id: tpl.id.clone(),
                    },
                    name: None,
                    mapping: None,
                    introduce_on_resume: false,
                },
            )
            .unwrap();

            assert_eq!(result.agents_created, tpl.agent_count);
            assert_eq!(result.teams_created, tpl.team_count);
            assert_eq!(result.routines_created, tpl.routine_count);
            assert_eq!(result.budgets_created, tpl.budget_count);
            assert_eq!(result.memory_pages_imported, tpl.memory_page_count);

            let db = engine.store().company(&result.company.id).unwrap();
            let agents = db.list_agents().unwrap();
            assert!(agents.iter().all(|a| a.status == AgentStatus::Paused));
            let routines = db.list_routines(None).unwrap();
            assert!(routines.iter().all(|r| r.paused));

            // Re-export twice and verify byte-identical archive output
            let export_a = export_company(
                engine.store(),
                &result.company.id,
                &ExportOptions::default(),
            )
            .unwrap();
            let export_b = export_company(
                engine.store(),
                &result.company.id,
                &ExportOptions::default(),
            )
            .unwrap();
            assert_eq!(export_a.archive_base64, export_b.archive_base64);
            assert!(
                export_a.warnings.is_empty(),
                "starter templates must have no secret warnings"
            );
        }
    }

    #[test]
    fn export_strips_secrets_connectors_runtime_archived_and_rewrites_team_and_independent_memory()
    {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        let store = engine.store();
        let company = store.create_company("Acme Studio").unwrap();
        let db = store.company(&company.id).unwrap();

        let project = db
            .create_project("Main Repo", "/home/alice/secret-client")
            .unwrap();
        let team = db
            .create_team("Engineering", &TeamPlace::default())
            .unwrap();

        let ada = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "CTO".into(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: json!({
                    "model": "sonnet",
                    "command": "/usr/local/bin/custom-claude",
                    "env": { "ANTHROPIC_API_KEY": "sk-ant-api03-supersecret123456" },
                }),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: Some(3600),
                instructions: "Lead Engineering.".into(),
                independent: false,
                paused: false,
                project_ids: vec![],
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();

        let mut solo = db
            .create_agent(NewAgent {
                name: "Solo".into(),
                title: "Researcher".into(),
                reports_to: None,
                adapter: AdapterKind::Pi,
                adapter_config: json!({
                    "provider": "openrouter",
                    "model": "anthropic/claude-sonnet-4-5",
                    "session_dir": "/tmp/pi-sessions",
                    "env": { "OPENROUTER_API_KEY": "sk-or-v1-secret123456" }
                }),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: "Research alone.".into(),
                independent: true,
                paused: false,
                project_ids: vec![],
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        solo.can_edit_own_instructions = Some(true);
        db.save_agent_and_team(&solo, None).unwrap();

        let archived = db
            .create_agent(NewAgent {
                name: "OldBot".into(),
                title: "Retired".into(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: json!({}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: "Old instructions".into(),
                independent: false,
                paused: true,
                project_ids: vec![],
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        db.archive_agent(&archived.id).unwrap();

        // Add runtime task, connector, memory pages (including handoff + team memory + solo memory)
        db.create_task(NewTask {
            title: "Secret runtime task".into(),
            description: "Do not export".into(),
            status: TaskStatus::Done,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: Some(project.id),
            assignee_agent_id: Some(ada.id.clone()),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: zerohead_core::Actor::User,
            blocked_by: Vec::new(),
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            inherit_default_project: true,
            invoked_skill_path: None,
            invocation: None,
        })
        .unwrap();

        let author = Author {
            name: "Owner".into(),
            id: "user".into(),
        };
        let company_repo = engine.memory(&company.id).unwrap();
        company_repo
            .write(
                &format!("teams/{}/conventions.md", team.id.as_str()),
                "# Conventions\nRun tests.",
                &author,
                "Team conventions",
            )
            .unwrap();
        company_repo
            .write("handoffs/run-1.md", "Stale handoff", &author, "Handoff")
            .unwrap();

        let solo_repo = engine
            .memory_in(
                &company.id,
                &crate::memory::MemoryScope::Agent(solo.id.clone()),
            )
            .unwrap();
        solo_repo
            .write("knowledge/notes.md", "# Solo Notes", &author, "Solo note")
            .unwrap();

        // Export to directory
        let out_dir = dir.path().join("exported-bundle");
        let res = export_company(
            store,
            &company.id,
            &ExportOptions {
                out_path: Some(out_dir.display().to_string()),
                ..ExportOptions::default()
            },
        )
        .unwrap();

        assert!(res.stripped_counts.secrets_stripped >= 4);
        assert_eq!(res.stripped_counts.archived_agents_stripped, 1);
        assert_eq!(res.stripped_counts.handoffs_stripped, 1);
        assert!(res.stripped_counts.runtime_rows_stripped >= 1);

        let toml_text = fs::read_to_string(out_dir.join("company.toml")).unwrap();
        assert!(!toml_text.contains("sk-ant-api03"));
        assert!(!toml_text.contains("sk-or-v1"));
        assert!(!toml_text.contains("/home/alice/secret-client"));
        assert!(!toml_text.contains("/usr/local/bin/custom-claude"));
        assert!(!toml_text.contains("/tmp/pi-sessions"));
        assert!(!toml_text.contains("OldBot"));
        assert!(!toml_text.contains("Secret runtime task"));
        assert!(!toml_text.contains(team.id.as_str()));
        assert!(!out_dir.join("memory/handoffs/run-1.md").exists());
        assert!(
            out_dir
                .join("memory/teams/engineering/conventions.md")
                .is_file()
        );
        assert!(
            out_dir
                .join("agents/solo/memory/knowledge/notes.md")
                .is_file()
        );
    }

    #[test]
    fn secret_scanner_warns_and_strict_mode_blocks_without_printing_secret() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        let company = engine.store().create_company("LeakCo").unwrap();
        let repo = engine.memory(&company.id).unwrap();
        let secret = "ghp_1234567890abcdef1234567890abcdef";
        repo.write(
            "knowledge/leaked.md",
            &format!("token = {secret}"),
            &Author {
                name: "Owner".into(),
                id: "user".into(),
            },
            "oops",
        )
        .unwrap();

        let warn_res = export_company(
            engine.store(),
            &company.id,
            &ExportOptions {
                dry_run: true,
                strict: true,
                ..ExportOptions::default()
            },
        )
        .unwrap();
        assert_eq!(warn_res.warnings.len(), 1);
        assert_eq!(warn_res.warnings[0].path, "memory/knowledge/leaked.md");
        assert_eq!(warn_res.warnings[0].line, 1);

        let err = export_company(
            engine.store(),
            &company.id,
            &ExportOptions {
                strict: true,
                ..ExportOptions::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("memory/knowledge/leaked.md:1"));
        assert!(!err.contains(secret));
    }

    fn craft_raw_tar_gz(entries: &[(&str, EntryType, Option<&str>, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut gz = GzBuilder::new().write(Vec::new(), Compression::fast());
        for (name, entry_type, link_name, payload) in entries {
            let mut header = Header::new_gnu();
            header.set_entry_type(*entry_type);
            header.set_mode(0o644);
            header.set_size(payload.len() as u64);
            if let Some(target) = link_name {
                header.set_link_name(target).unwrap();
            }
            let raw = header.as_mut_bytes();
            let name_bytes = name.as_bytes();
            assert!(name_bytes.len() <= 100);
            raw[..100].fill(0);
            raw[..name_bytes.len()].copy_from_slice(name_bytes);
            header.set_cksum();
            gz.write_all(header.as_bytes()).unwrap();
            gz.write_all(payload).unwrap();
            let rem = payload.len() % 512;
            if rem != 0 {
                gz.write_all(&vec![0u8; 512 - rem]).unwrap();
            }
        }
        gz.write_all(&[0u8; 1024]).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn importer_rejects_traversal_and_symlinks_and_oversized_archives() {
        let payload = b"schema_version = 1\n[company]\nname = \"Evil\"\n";

        // ../ traversal
        let traversal = craft_raw_tar_gz(&[("../evil.toml", EntryType::Regular, None, payload)]);
        let err = read_tar_gz_bytes(&traversal).unwrap_err().to_string();
        assert!(err.contains("forbidden") || err.contains("invalid"));

        // /abs path
        let abs = craft_raw_tar_gz(&[("/abs/evil.toml", EntryType::Regular, None, payload)]);
        let err = read_tar_gz_bytes(&abs).unwrap_err().to_string();
        assert!(err.contains("forbidden") || err.contains("invalid"));

        // C:/ drive prefix
        let drive = craft_raw_tar_gz(&[("C:/evil.toml", EntryType::Regular, None, payload)]);
        let err = read_tar_gz_bytes(&drive).unwrap_err().to_string();
        assert!(err.contains("invalid"));

        // Empty normalized path (.)
        let dot = craft_raw_tar_gz(&[("./", EntryType::Regular, None, payload)]);
        let err = read_tar_gz_bytes(&dot).unwrap_err().to_string();
        assert!(err.contains("non-empty path"));

        // Duplicate normalized paths
        let dup = craft_raw_tar_gz(&[
            ("company.toml", EntryType::Regular, None, payload),
            ("./company.toml", EntryType::Regular, None, payload),
        ]);
        let err = read_tar_gz_bytes(&dup).unwrap_err().to_string();
        assert!(err.contains("duplicate entry"));

        // Symlink
        let sym =
            craft_raw_tar_gz(&[("company.toml", EntryType::Symlink, Some("/etc/passwd"), &[])]);
        let err = read_tar_gz_bytes(&sym).unwrap_err().to_string();
        assert!(err.contains("unsupported entry type"));

        // Hardlink
        let hard = craft_raw_tar_gz(&[("company.toml", EntryType::Link, Some("/etc/passwd"), &[])]);
        let err = read_tar_gz_bytes(&hard).unwrap_err().to_string();
        assert!(err.contains("unsupported entry type"));

        // > 500 files
        let many_names: Vec<String> = (0..=MAX_BUNDLE_FILES)
            .map(|i| format!("memory/knowledge/f{i:04}.md"))
            .collect();
        let many_entries: Vec<(&str, EntryType, Option<&str>, &[u8])> = many_names
            .iter()
            .map(|n| (n.as_str(), EntryType::Regular, None, &b"hi"[..]))
            .collect();
        let too_many = craft_raw_tar_gz(&many_entries);
        let err = read_tar_gz_bytes(&too_many).unwrap_err().to_string();
        assert!(err.contains("file limit"));

        // > 256 KiB single file
        let big_file = vec![b'a'; MAX_BUNDLE_PAGE_BYTES + 1];
        let oversized_file = craft_raw_tar_gz(&[(
            "memory/knowledge/big.md",
            EntryType::Regular,
            None,
            &big_file,
        )]);
        let err = read_tar_gz_bytes(&oversized_file).unwrap_err().to_string();
        assert!(err.contains("256 KiB"));

        // > 16 MiB total uncompressed payload (gzip bomb: 65 * 256 KiB = 16.25 MiB)
        let chunk = vec![b'z'; MAX_BUNDLE_PAGE_BYTES];
        let bomb_names: Vec<String> = (0..65)
            .map(|i| format!("memory/knowledge/chunk{i:02}.md"))
            .collect();
        let bomb_entries: Vec<(&str, EntryType, Option<&str>, &[u8])> = bomb_names
            .iter()
            .map(|n| (n.as_str(), EntryType::Regular, None, chunk.as_slice()))
            .collect();
        let bomb = craft_raw_tar_gz(&bomb_entries);
        let err = read_tar_gz_bytes(&bomb).unwrap_err().to_string();
        assert!(err.contains("16 MiB"));
    }

    #[test]
    fn team_assigned_task_templates_preserve_team_id_with_zero_wakeups() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        let src = engine.store().create_company("SrcCo").unwrap();
        let src_db = engine.store().company(&src.id).unwrap();
        let lead = src_db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Lead".into(),
                reports_to: None,
                independent: false,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: serde_json::json!({}),
                instructions: "Lead".into(),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                paused: true,
                project_ids: vec![],
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let team = src_db
            .create_team(
                "Engineering",
                &TeamPlace {
                    agent_id: Some(lead.id.clone()),
                    team_id: None,
                },
            )
            .unwrap();
        src_db
            .create_task(NewTask {
                title: "Team task".into(),
                description: "Assigned to Engineering".into(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                assignee_agent_id: None,
                assignee_team_id: Some(team.id.clone()),
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: Vec::new(),
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();

        let exported = export_company(
            engine.store(),
            &src.id,
            &ExportOptions {
                include_task_templates: true,
                ..ExportOptions::default()
            },
        )
        .unwrap();
        let archive_b64 = exported.archive_base64.unwrap();

        let imported = import_company(
            &engine,
            &CompaniesImportParams {
                source: BundleSource::ArchiveBase64 { data: archive_b64 },
                name: Some("DstCo".into()),
                mapping: None,
                introduce_on_resume: false,
            },
        )
        .unwrap();
        let dst_db = engine.store().company(&imported.company.id).unwrap();
        let dst_teams = dst_db.list_teams().unwrap();
        assert_eq!(dst_teams.len(), 1);
        let dst_tasks = dst_db
            .list_tasks(&zerohead_store::TaskFilter::default())
            .unwrap();
        assert_eq!(dst_tasks.len(), 1);
        assert_eq!(
            dst_tasks[0].assignee_team_id.as_ref(),
            Some(&dst_teams[0].id)
        );
        assert_eq!(dst_tasks[0].assignee_agent_id, None);
        assert_eq!(dst_db.pending_wakeups().unwrap().len(), 0);
    }

    #[test]
    fn importer_rejects_control_chars_in_agent_config_strings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .set_harness_connection(&HarnessConnection {
                harness: AdapterKind::ClaudeCode,
                path: "/usr/bin/claude".into(),
                version: "1.0".into(),
                connected_at: 1,
                settings_file: None,
            })
            .unwrap();

        let bad_toml = r#"
schema_version = 1
[company]
name = "BadCfg"

[[agents]]
slug = "ada"
name = "Ada"
title = "Lead"
instructions = "Hi"

  [agents.runtime]
  recommended_adapter = "claude_code"
  recommended_model = "sonnet\nevil"
"#;
        let mut files = BTreeMap::new();
        files.insert("company.toml".to_owned(), bad_toml.as_bytes().to_vec());
        let gz = write_tar_gz_bytes(&files).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&gz);

        let err = preview_import(&store, &BundleSource::ArchiveBase64 { data: b64 }, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("adapter config invalid"));
    }

    #[test]
    fn harness_remapping_falls_back_to_connected_harness_and_warns_when_none_connected() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let preview_none = preview_import(
            &store,
            &BundleSource::Template {
                template_id: "solo-saas-founder".into(),
            },
            None,
        )
        .unwrap();
        assert!(preview_none.connected_harnesses.is_empty());
        assert!(!preview_none.warnings.is_empty());
        assert!(preview_none.agents.iter().all(|a| !a.connected));

        // Connect only Codex: Claude Code agents remap automatically to Codex and clear model
        store
            .set_harness_connection(&HarnessConnection {
                harness: AdapterKind::Codex,
                path: "/usr/bin/codex".into(),
                version: "1.0".into(),
                connected_at: 1,
                settings_file: None,
            })
            .unwrap();
        let preview_codex = preview_import(
            &store,
            &BundleSource::Template {
                template_id: "solo-saas-founder".into(),
            },
            None,
        )
        .unwrap();
        let ada = preview_codex
            .agents
            .iter()
            .find(|a| a.agent_slug == "ada")
            .unwrap();
        assert_eq!(ada.recommended_adapter, AdapterKind::ClaudeCode);
        assert_eq!(ada.target_adapter, AdapterKind::Codex);
        assert_eq!(ada.target_model, None);
        assert!(ada.remapped);
        assert!(ada.connected);
    }

    #[test]
    fn template_export_excludes_notes_and_people_folders() {
        let dir = tempfile::tempdir().unwrap();
        let mem = dir.path().join("memory");
        fs::create_dir_all(mem.join("decisions")).unwrap();
        fs::create_dir_all(mem.join("knowledge")).unwrap();
        fs::create_dir_all(mem.join("notes")).unwrap();
        fs::create_dir_all(mem.join("people")).unwrap();
        fs::write(mem.join("decisions/stack.md"), "# Stack\nRust\n").unwrap();
        fs::write(mem.join("knowledge/guide.md"), "# Guide\nInfo\n").unwrap();
        fs::write(
            mem.join("notes/2026-12-17-private.md"),
            "# Private\nSecret note\n",
        )
        .unwrap();
        fs::write(
            mem.join("people/sarah.md"),
            "---\nname: Sarah\nemail: sarah@example.com\n---\n",
        )
        .unwrap();

        let mut stripped = ExportStrippedCounts::default();
        let exported = read_memory_folder_for_export(dir.path(), true, &mut stripped).unwrap();
        let paths: Vec<&str> = exported.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths.contains(&"decisions/stack.md"));
        assert!(paths.contains(&"knowledge/guide.md"));
        assert!(!paths.iter().any(|p| p.starts_with("notes/")));
        assert!(!paths.iter().any(|p| p.starts_with("people/")));
    }
}
