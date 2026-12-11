//! Company templates and portable bundle export/import (`plan/36`, API level 36).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::governance::BudgetScope;
use crate::ids::CompanyId;
use crate::model::{AdapterKind, AgentTrust, Company};
use crate::routines::RoutineSchedule;

/// Current bundle manifest schema version (`company.toml` / `company.json`).
pub const BUNDLE_SCHEMA_VERSION: u32 = 1;
/// Maximum number of files allowed inside an imported bundle or archive.
pub const MAX_BUNDLE_FILES: usize = 500;
/// Maximum uncompressed size of an imported bundle (16 MiB).
pub const MAX_BUNDLE_UNCOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum size of a single memory or instruction page in a bundle (256 KiB).
pub const MAX_BUNDLE_PAGE_BYTES: usize = 256 * 1024;
/// Maximum compressed archive size accepted via base64 RPC upload (fits inside 2 MiB WS frame).
pub const MAX_ARCHIVE_UPLOAD_BYTES: usize = 1_400_000;
/// Maximum compressed archive file size read from local disk (16 MiB).
pub const MAX_ARCHIVE_COMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// A built-in starter template embedded in the zerohead binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TemplateSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub team_count: u32,
    pub agent_count: u32,
    pub routine_count: u32,
    pub budget_count: u32,
    pub memory_page_count: u32,
    pub preview: BundlePreview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TemplatesListResult {
    pub templates: Vec<TemplateSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundleProjectPreview {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BundleTeamPreview {
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_agent_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_team_slug: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BundleAgentPreview {
    pub slug: String,
    pub name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports_to_slug: Option<String>,
    #[serde(default)]
    pub independent: bool,
    pub trust: AgentTrust,
    pub recommended_adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundleRoutinePreview {
    pub slug: String,
    pub title: String,
    pub agent_slug: String,
    pub schedule: RoutineSchedule,
    pub time_zone: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct BundleBudgetPreview {
    pub scope: BudgetScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_slug: Option<String>,
    pub limit_e7: i64,
    pub hard_stop: bool,
}

/// Summary of the structure inside a Company Bundle or starter template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundlePreview {
    pub company_name: String,
    pub description: String,
    pub schema_version: u32,
    #[serde(default)]
    pub projects: Vec<BundleProjectPreview>,
    #[serde(default)]
    pub teams: Vec<BundleTeamPreview>,
    #[serde(default)]
    pub agents: Vec<BundleAgentPreview>,
    #[serde(default)]
    pub routines: Vec<BundleRoutinePreview>,
    #[serde(default)]
    pub budgets: Vec<BundleBudgetPreview>,
    pub memory_page_count: u32,
    pub task_template_count: u32,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Options controlling a company bundle export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ExportOptions {
    #[serde(default)]
    pub include_handoffs: bool,
    #[serde(default)]
    pub include_task_templates: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub dry_run: bool,
    /// Local-only filesystem destination (directory or `.zerohead.tar.gz` archive path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_path: Option<String>,
}

/// A deterministic secret-scan warning found in exported Markdown/TOML text. Never holds the secret
/// text itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SecretWarning {
    pub path: String,
    pub line: u32,
    pub kind: String,
}

/// Counts of sensitive or runtime items intentionally omitted during export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportStrippedCounts {
    pub secrets_stripped: u32,
    pub connectors_stripped: u32,
    pub archived_agents_stripped: u32,
    pub runtime_rows_stripped: u32,
    pub handoffs_stripped: u32,
    pub proposals_stripped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompaniesExportParams {
    pub company_id: CompanyId,
    #[serde(default)]
    pub include_handoffs: bool,
    #[serde(default)]
    pub include_task_templates: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub dry_run: bool,
    /// Local-only filesystem destination (directory or `.zerohead.tar.gz`). Refused remotely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_path: Option<String>,
}

impl CompaniesExportParams {
    pub fn options(&self) -> ExportOptions {
        ExportOptions {
            include_handoffs: self.include_handoffs,
            include_task_templates: self.include_task_templates,
            strict: self.strict,
            dry_run: self.dry_run,
            out_path: self.out_path.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompaniesExportResult {
    pub filename: String,
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_path: Option<String>,
    /// Base64-encoded `.zerohead.tar.gz` archive when `dry_run` is false and `out_path` is unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_base64: Option<String>,
    pub archive_bytes: i64,
    pub preview: BundlePreview,
    #[serde(default)]
    pub warnings: Vec<SecretWarning>,
    pub stripped_counts: ExportStrippedCounts,
}

/// Where an imported company bundle comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum BundleSource {
    /// A built-in starter template by ID (e.g. `"solo-saas-founder"`).
    Template { template_id: String },
    /// A `.zerohead.tar.gz` archive uploaded as base64.
    ArchiveBase64 { data: String },
    /// A local directory or `.zerohead.tar.gz` file path. Refused on remote sessions.
    Path { path: String },
}

/// Maps all agents with recommended adapter `from` to `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AdapterPair {
    pub from: AdapterKind,
    pub to: AdapterKind,
}

/// Per-agent harness/model override supplied by the owner during import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentImportOverride {
    pub agent_slug: String,
    pub adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Owner overrides controlling how recommended harnesses/models map onto this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ImportMapping {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_adapter: Option<AdapterKind>,
    #[serde(default)]
    pub adapter_map: Vec<AdapterPair>,
    #[serde(default)]
    pub agent_overrides: Vec<AgentImportOverride>,
}

/// Resolved harness and model mapping for one agent in an import preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct AgentHarnessMapping {
    pub agent_slug: String,
    pub agent_name: String,
    pub recommended_adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_model: Option<String>,
    pub target_adapter: AdapterKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_model: Option<String>,
    pub connected: bool,
    pub remapped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompaniesImportPreviewParams {
    pub source: BundleSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<ImportMapping>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CompaniesImportPreviewResult {
    pub preview: BundlePreview,
    pub agents: Vec<AgentHarnessMapping>,
    pub connected_harnesses: Vec<AdapterKind>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CompaniesImportParams {
    pub source: BundleSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<ImportMapping>,
    #[serde(default)]
    pub introduce_on_resume: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportResult {
    pub company: Company,
    pub teams_created: u32,
    pub agents_created: u32,
    pub projects_created: u32,
    pub routines_created: u32,
    pub budgets_created: u32,
    pub memory_pages_imported: u32,
    pub tasks_created: u32,
    #[serde(default)]
    pub warnings: Vec<String>,
}
