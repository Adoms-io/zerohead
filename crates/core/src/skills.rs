//! Company & team skills, external skill sources, usage tracking, and run feedback (`plan/33`,
//! API level 34).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    AgentId, CompanyId, InboxItemId, ProjectId, RunFeedbackId, RunId, SkillSourceId, SkillUseId,
    TaskId, TeamId,
};
use crate::model::MemoryChange;

/// Where a skill lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillScope {
    Company,
    Team,
    Agent,
    External,
}

/// Optional narrowing filter in a skill's frontmatter. When both lists are empty, the skill applies
/// to everyone who can reach its folder (`all`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillAppliesTo {
    #[serde(default)]
    pub teams: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
}

impl SkillAppliesTo {
    pub fn is_all(&self) -> bool {
        self.teams.is_empty() && self.agents.is_empty()
    }
}

/// Structured YAML frontmatter of a skill page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillFrontmatter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_to_use: Option<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub applies_to: SkillAppliesTo,
    #[serde(default)]
    pub required_connectors: Vec<String>,
}

/// Advisory readiness status of one connector listed in `required_connectors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillConnectorStatus {
    pub name: String,
    pub ready: bool,
    pub expired: bool,
}

/// Local usage and feedback metrics for a skill (no external telemetry).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillStats {
    pub uses: u32,
    pub runs_used: u32,
    pub runs_succeeded: u32,
    pub thumbs_up: u32,
    pub thumbs_down: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
}

/// Summary row returned by `skills.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillSummary {
    pub path: String,
    pub slug: String,
    pub scope: SkillScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<SkillSourceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    pub name: String,
    pub description: String,
    pub when_to_use: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub applies_to: SkillAppliesTo,
    #[serde(default)]
    pub required_connectors: Vec<String>,
    #[serde(default)]
    pub connector_statuses: Vec<SkillConnectorStatus>,
    pub stats: SkillStats,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontmatter_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
}

/// Record of an agent reading a skill during a run (`skill_uses`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillUse {
    pub id: SkillUseId,
    pub skill_path: String,
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    pub agent_id: AgentId,
    pub created_at: i64,
}

/// Owner rating on a finished run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunFeedbackRating {
    Up,
    Down,
}

/// Owner feedback on a finished run (`run_feedback`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RunFeedback {
    pub id: RunFeedbackId,
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_item_id: Option<InboxItemId>,
    pub rating: RunFeedbackRating,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Full detail for one skill (`skills.get` / `skills.save`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillDetail {
    pub summary: SkillSummary,
    pub frontmatter: SkillFrontmatter,
    pub body: String,
    pub raw: String,
    pub revision: String,
    pub recent_changes: Vec<MemoryChange>,
    pub recent_uses: Vec<SkillUse>,
    pub recent_feedback: Vec<RunFeedback>,
}

/// A read-only linked external skill folder (`skill_sources`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillSource {
    pub id: SkillSourceId,
    pub slug: String,
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
    pub skill_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One skill discovered when scanning a local folder before import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillScanEntry {
    pub slug: String,
    pub name: String,
    pub when_to_use: String,
    pub relative_path: String,
    pub exists: bool,
}

// RPC params and results

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsListParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_external: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsListResult {
    pub skills: Vec<SkillSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsGetParams {
    pub company_id: CompanyId,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsGetResult {
    pub skill: SkillDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsSaveParams {
    pub company_id: CompanyId,
    pub path: String,
    pub frontmatter: SkillFrontmatter,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsSaveResult {
    pub change: MemoryChange,
    pub revision: String,
    pub skill: SkillDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsFeedbackParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
    pub rating: RunFeedbackRating,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_item_id: Option<InboxItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsFeedbackResult {
    pub feedback: RunFeedback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsRunContextParams {
    pub company_id: CompanyId,
    pub run_id: RunId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsRunContextResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<RunFeedback>,
    pub used_skills: Vec<SkillUse>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsScanParams {
    pub company_id: CompanyId,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_team_id: Option<TeamId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillsScanResult {
    pub entries: Vec<SkillScanEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsImportParams {
    pub company_id: CompanyId,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_team_id: Option<TeamId>,
    pub slugs: Vec<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillsImportResult {
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<MemoryChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSourcesListParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSourcesListResult {
    pub sources: Vec<SkillSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillSourcesAddParams {
    pub company_id: CompanyId,
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSourcesAddResult {
    pub source: SkillSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSourcesRemoveParams {
    pub company_id: CompanyId,
    pub source_id: SkillSourceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct SkillSourcesSyncParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<SkillSourceId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSourcesSyncResult {
    pub sources: Vec<SkillSource>,
}
