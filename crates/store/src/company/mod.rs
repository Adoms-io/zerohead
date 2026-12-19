//! One company's database (`company.sqlite`): projects, agents and the activity log here; tasks
//! and runs in the submodules.

mod approvals;
mod archive;
mod assistants;
mod attachments;
mod budgets;
mod connectors;
mod costs;
mod faults;
mod inbox;
mod routines;
mod runs;
mod skills;
mod tasks;
mod teams;
mod triggers;
mod worktrees;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use zerohead_core::{
    Activity, ActivityId, Actor, AdapterKind, Agent, AgentId, AgentStatus, AgentTrust,
    CompanySettings, Project, ProjectId, RunId, SandboxMode, Task, TaskId, TaskKind, TaskPriority,
    TaskStatus, TeamId, WakeReason, WorkspaceMode, enum_str, now_ms, parse_enum,
};

use crate::db::{self, bad_value, get_enum, get_id, get_json, get_opt_id};
use crate::{Result, StoreError};

pub use approvals::{ApprovalRequest, Decided, ExternalRequest, HireDecision};
pub use archive::{Archived, Deleted};
pub use attachments::{
    CompanyLibraryRow, NewCompanyAttachment, OwnerUpload, RunAttachmentUsage, StoredAttachment,
};
pub use connectors::{
    ComposioConnectorPatch, ConnectorPatch, NewComposioConnector, NewConnector, NewConnectorCall,
    StoredConnector,
};
pub use costs::{BudgetPosition, EntityCostTotals, NewCost, NewEstimate};
pub use inbox::{AgentNoticeParams, OwnerFlagOutcome, ReportReplyPropagation, ReportUpOutcome};
pub use routines::{NewRoutine, RoutineFire, RoutineFired, RoutinePatch};
pub use runs::{RecordedProcess, RecordedRuntime, RunFilter, RunFinish, RunTargetInfo};
pub use skills::{
    MAX_FEEDBACK_NOTE_CHARS, MAX_OPEN_SKILL_PROPOSALS_PER_AGENT, NewRunFeedback, NewSkillSource,
};
pub use tasks::{NewTask, TaskFilter, TaskPatch, TaskUpdateOutcome};
pub use teams::TeamsChanged;
pub use triggers::{
    IncomingTriggerEvent, NewTrigger, TRIGGER_EVENTS_KEPT_MS, TRIGGER_NOTES_PER_TASK, TriggerPatch,
    TriggerRecord, TriggerWords,
};
pub use worktrees::UpsertTaskWorktree;

pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../../migrations/company/0001_init.sql"),
    include_str!("../../migrations/company/0002_pending_wakeups_index.sql"),
    include_str!("../../migrations/company/0003_agent_limits_and_heartbeat.sql"),
    include_str!("../../migrations/company/0004_run_process.sql"),
    include_str!("../../migrations/company/0005_agent_trust.sql"),
    include_str!("../../migrations/company/0006_budgets_approvals.sql"),
    include_str!("../../migrations/company/0007_connectors.sql"),
    include_str!("../../migrations/company/0008_run_seen.sql"),
    include_str!("../../migrations/company/0009_agent_onboarding.sql"),
    include_str!("../../migrations/company/0010_agent_archive.sql"),
    include_str!("../../migrations/company/0011_agent_independent.sql"),
    include_str!("../../migrations/company/0012_composio.sql"),
    include_str!("../../migrations/company/0013_triggers.sql"),
    include_str!("../../migrations/company/0014_routines.sql"),
    include_str!("../../migrations/company/0015_hiring_own_instructions.sql"),
    include_str!("../../migrations/company/0016_teams.sql"),
    include_str!("../../migrations/company/0017_team_budgets.sql"),
    include_str!("../../migrations/company/0018_team_tasks.sql"),
    include_str!("../../migrations/company/0019_runs_task_index.sql"),
    include_str!("../../migrations/company/0020_delete_requests.sql"),
    include_str!("../../migrations/company/0021_hire_without_approval.sql"),
    include_str!("../../migrations/company/0022_use_all_connectors.sql"),
    include_str!("../../migrations/company/0023_composio_direct.sql"),
    include_str!("../../migrations/company/0024_delete_without_approval.sql"),
    include_str!("../../migrations/company/0025_inbox_and_routine_notify.sql"),
    include_str!("../../migrations/company/0026_personal_assistants.sql"),
    include_str!("../../migrations/company/0027_fallback_models.sql"),
    include_str!("../../migrations/company/0028_skills_and_feedback.sql"),
    include_str!("../../migrations/company/0029_task_worktrees.sql"),
    include_str!("../../migrations/company/0030_connector_tool_controls.sql"),
    include_str!("../../migrations/company/0031_attachments.sql"),
    include_str!("../../migrations/company/0032_task_model_override.sql"),
    include_str!("../../migrations/company/0033_agent_projects.sql"),
    include_str!("../../migrations/company/0034_full_subagent_control.sql"),
    include_str!("../../migrations/company/0035_media_library_index.sql"),
    include_str!("../../migrations/company/0036_skill_invocations.sql"),
];

pub struct CompanyDb {
    conn: Mutex<Connection>,
}

/// What `create_agent` needs.
#[derive(Debug, Clone)]
pub struct NewAgent {
    pub name: String,
    pub title: String,
    pub reports_to: Option<AgentId>,
    pub adapter: AdapterKind,
    pub adapter_config: serde_json::Value,
    pub trust: AgentTrust,
    pub heartbeat_interval_s: Option<i64>,
    pub instructions: String,
    pub independent: bool,
    /// Made paused (`plan/16`): nothing runs for it until the owner resumes it.
    pub paused: bool,
    /// The projects to attach to the new agent (API level 50). The default, when set, must be
    /// in this list; with exactly one project it becomes the default. Empty attaches none.
    pub project_ids: Vec<ProjectId>,
    /// The project a work task without an explicit project belongs to (API level 50). When set
    /// it must be in `project_ids`.
    pub default_project_id: Option<ProjectId>,
    /// Ordered fallback models for the new agent (`plan/32`, API level 51). Empty falls back to
    /// the company default.
    pub fallback_chain: Vec<zerohead_core::FallbackTarget>,
    /// Fallback mode for the new agent (`inherit`, `custom`, `off`; `plan/32`). `None` leaves it
    /// unset, which resolves to `inherit`.
    pub fallback_mode: Option<zerohead_core::FallbackMode>,
    /// Per-agent workspace mode override for the new agent (`plan/34`).
    pub workspace_mode: Option<WorkspaceMode>,
    /// `true` or `false` for this agent; `None` follows the company's setting
    /// (`agents_full_subagent_control`, `plan/49`).
    pub full_subagent_control: Option<bool>,
}

/// Works out the (project ids, default) an attachment change asks for, from the ids given (or
/// none, when only the default was patched), the default patch (`None` leaves it alone,
/// `Some(None)` clears it), and what the agent has now. Dedups `project_ids` keeping order.
///
/// Refusals: a default outside the given ids; a default set with an empty id list.
pub fn normalize_agent_projects(
    project_ids: Option<Vec<ProjectId>>,
    default_project_id: Option<Option<ProjectId>>,
    current_ids: &[ProjectId],
    current_default: Option<&ProjectId>,
) -> Result<(Vec<ProjectId>, Option<ProjectId>)> {
    let Some(ids) = project_ids else {
        // Only the default was patched: keep the attached set.
        return match default_project_id {
            Some(Some(default)) => {
                let mut kept = current_ids.to_vec();
                if !kept.contains(&default) {
                    kept.push(default.clone());
                }
                Ok((kept, Some(default)))
            }
            Some(None) => Ok((current_ids.to_vec(), None)),
            None => Ok((current_ids.to_vec(), current_default.cloned())),
        };
    };
    let mut deduped: Vec<ProjectId> = Vec::new();
    for id in ids {
        if !deduped.contains(&id) {
            deduped.push(id);
        }
    }
    if deduped.is_empty() {
        if matches!(default_project_id, Some(Some(_))) {
            return Err(StoreError::Invalid(
                "default_project_id cannot be set when project_ids is empty".into(),
            ));
        }
        return Ok((Vec::new(), None));
    }
    let default = match default_project_id {
        Some(Some(default)) => {
            if !deduped.contains(&default) {
                return Err(StoreError::Invalid(
                    "default_project_id must be in project_ids".into(),
                ));
            }
            Some(default)
        }
        Some(None) => None,
        None => {
            if deduped.len() == 1 {
                Some(deduped[0].clone())
            } else {
                current_default
                    .filter(|current| deduped.contains(current))
                    .cloned()
            }
        }
    };
    Ok((deduped, default))
}

/// Verifies every project exists, then replaces `agent_id`'s attachments with `ids`/`default`.
/// Callers must run this inside their own transaction.
pub(super) fn set_agent_projects_in(
    conn: &Connection,
    agent_id: &AgentId,
    ids: &[ProjectId],
    default: Option<&ProjectId>,
    now: i64,
) -> Result<()> {
    for id in ids {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::NotFound(format!("project {id}")));
        }
    }
    conn.execute(
        "DELETE FROM agent_projects WHERE agent_id = ?1",
        [agent_id.as_str()],
    )?;
    for id in ids {
        conn.execute(
            "INSERT INTO agent_projects (agent_id, project_id, is_default, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                agent_id.as_str(),
                id.as_str(),
                i64::from(default == Some(id)),
                now,
            ],
        )?;
    }
    Ok(())
}

/// The agent's attached projects (API level 50), the default first and then by `created_at`,
/// `project_id`, and its default project.
pub(super) fn read_agent_projects(
    conn: &Connection,
    agent_id: &AgentId,
) -> Result<(Vec<ProjectId>, Option<ProjectId>)> {
    let mut statement = conn.prepare(
        "SELECT project_id, is_default FROM agent_projects WHERE agent_id = ?1
         ORDER BY is_default DESC, created_at ASC, project_id ASC",
    )?;
    let rows = statement.query_map([agent_id.as_str()], |row| {
        Ok((
            ProjectId::from(row.get::<_, String>(0)?),
            row.get::<_, i64>(1)? != 0,
        ))
    })?;
    let mut ids: Vec<ProjectId> = Vec::new();
    let mut default: Option<ProjectId> = None;
    for row in rows {
        let (id, is_default) = row?;
        if is_default {
            default = Some(id.clone());
        }
        ids.push(id);
    }
    Ok((ids, default))
}

/// The status a new agent starts with.
fn new_status(paused: bool) -> AgentStatus {
    if paused {
        AgentStatus::Paused
    } else {
        AgentStatus::Active
    }
}

impl CompanyDb {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        let conn = db::open(&dir.join("company.sqlite"), MIGRATIONS)?;
        Ok(Self::from_conn(conn))
    }

    pub(crate) fn from_conn(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
        }
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Projects

    pub fn create_project(&self, name: &str, path: &str) -> Result<Project> {
        self.create_project_with_options(
            name,
            path,
            WorkspaceMode::InPlace,
            None,
            SandboxMode::Local,
            None,
        )
    }

    pub fn create_project_with_options(
        &self,
        name: &str,
        path: &str,
        workspace_mode: WorkspaceMode,
        base_branch: Option<&str>,
        sandbox_mode: SandboxMode,
        environment_config: Option<&serde_json::Value>,
    ) -> Result<Project> {
        let id = ProjectId::new();
        let config_json = environment_config.map(ToString::to_string);
        self.conn().execute(
            "INSERT INTO projects (id, name, path, environment, workspace_mode, base_branch,
                 environment_config, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id.as_str(),
                name,
                path,
                sandbox_mode.as_environment_str(),
                enum_str(&workspace_mode),
                base_branch,
                config_json,
                now_ms(),
            ],
        )?;
        self.get_project(&id)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM projects ORDER BY id")?;
        let projects = statement.query_map([], project_from_row)?;
        Ok(projects.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_project(&self, id: &ProjectId) -> Result<Project> {
        self.conn()
            .query_row(
                "SELECT * FROM projects WHERE id = ?1",
                [id.as_str()],
                project_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("project {id}")))
    }

    /// Changes the fields that are given and leaves the others alone.
    pub fn update_project(
        &self,
        id: &ProjectId,
        name: Option<&str>,
        path: Option<&str>,
    ) -> Result<Project> {
        self.update_project_with_options(id, name, path, None, None, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_project_with_options(
        &self,
        id: &ProjectId,
        name: Option<&str>,
        path: Option<&str>,
        workspace_mode: Option<WorkspaceMode>,
        base_branch: Option<Option<&str>>,
        sandbox_mode: Option<SandboxMode>,
        environment_config: Option<Option<&serde_json::Value>>,
    ) -> Result<Project> {
        let mut project = self.get_project(id)?;
        if let Some(name) = name {
            project.name = name.to_owned();
        }
        if let Some(path) = path {
            project.path = path.to_owned();
        }
        if let Some(mode) = workspace_mode {
            project.workspace_mode = mode;
        }
        if let Some(branch) = base_branch {
            project.base_branch = branch.map(ToOwned::to_owned);
        }
        if let Some(sandbox) = sandbox_mode {
            project.sandbox_mode = sandbox;
            project.environment = sandbox.as_environment_str().to_owned();
        }
        if let Some(config) = environment_config {
            project.environment_config = config.cloned();
        }
        let config_json = project.environment_config.as_ref().map(ToString::to_string);
        self.conn().execute(
            "UPDATE projects
             SET name = ?2, path = ?3, environment = ?4, workspace_mode = ?5,
                 base_branch = ?6, environment_config = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                id.as_str(),
                project.name,
                project.path,
                project.environment,
                enum_str(&project.workspace_mode),
                project.base_branch,
                config_json,
                now_ms(),
            ],
        )?;
        self.get_project(id)
    }

    // Agents

    pub fn create_agent(&self, new: NewAgent) -> Result<Agent> {
        let id = AgentId::new();
        let now = now_ms();
        let (author, updated_at) = if new.instructions.is_empty() {
            (None, None)
        } else {
            (Some(Actor::User.to_string()), Some(now))
        };
        {
            let mut conn = self.conn();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO agents (id, name, title, reports_to, adapter, adapter_config, trust,
                     heartbeat_interval_s, instructions, instructions_author, instructions_updated_at,
                     independent, created_at, updated_at, heartbeat_set_at, status,
                     fallback_chain, fallback_mode, workspace_mode, full_subagent_control)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?13, ?12, ?12, ?12, ?14,
                     ?15, ?16, ?17, ?18)",
                params![
                    id.as_str(),
                    new.name,
                    new.title,
                    new.reports_to.as_ref().map(AgentId::as_str),
                    enum_str(&new.adapter),
                    new.adapter_config.to_string(),
                    enum_str(&new.trust),
                    new.heartbeat_interval_s,
                    new.instructions,
                    author,
                    updated_at,
                    now,
                    new.independent,
                    enum_str(&new_status(new.paused)),
                    serde_json::to_string(&new.fallback_chain)
                        .unwrap_or_else(|_| "[]".to_owned()),
                    new.fallback_mode.map(|mode| enum_str(&mode)),
                    new.workspace_mode.as_ref().map(enum_str),
                    new.full_subagent_control,
                ],
            )?;
            set_agent_projects_in(
                &tx,
                &id,
                &new.project_ids,
                new.default_project_id.as_ref(),
                now,
            )?;
            tx.commit()?;
        }
        self.get_agent(&id)
    }

    /// Replaces the projects attached to an agent (API level 50), verifying each exists, in one
    /// transaction. The default, when set, must be in the list.
    pub fn set_agent_projects(
        &self,
        agent_id: &AgentId,
        ids: &[ProjectId],
        default: Option<&ProjectId>,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        set_agent_projects_in(&tx, agent_id, ids, default, now_ms())?;
        tx.commit()?;
        Ok(())
    }

    /// Creates the agent, its introduction task (assigned to it and marked on `agents.intro_task_id`),
    /// both activity rows, and one assignment wakeup in a single transaction. The task and the
    /// agent share one `created_at`: the app finds the introduction by it (`introductionUnderway`
    /// in `web/src/lib/team.ts`), so keep them equal.
    pub fn create_agent_with_introduction(
        &self,
        new: NewAgent,
        intro_title: &str,
        intro_description: &str,
    ) -> Result<(Agent, Task)> {
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let made =
            insert_agent_with_introduction(&tx, new, &Actor::User, intro_title, intro_description)?;
        tx.commit()?;
        Ok(made)
    }

    /// Sets `instructions` (and optionally `title`) on the calling agent only, and records the
    /// `tool.set_my_instructions` activity entry with the agent as actor in the same transaction.
    ///
    /// When the agent may change its own instructions (its `can_edit_own_instructions`, or the
    /// company's setting when that is unset), any run of it may. Otherwise only a run on its
    /// open introduction task may, and only while the owner has not written the instructions.
    ///
    /// Returns `Ok(None)` when this run may not change them.
    pub fn set_agent_instructions_from_tool(
        &self,
        agent_id: &AgentId,
        run_task_id: Option<&TaskId>,
        run_id: &RunId,
        instructions: &str,
        title: Option<&str>,
    ) -> Result<Option<Agent>> {
        let now = now_ms();
        let actor = Actor::Agent(agent_id.clone());
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let (intro_task_id, existing_instructions, author, own): (
            Option<String>,
            String,
            Option<String>,
            Option<i64>,
        ) = tx
            .query_row(
                "SELECT intro_task_id, instructions, instructions_author, can_edit_own_instructions
                 FROM agents WHERE id = ?1 AND archived_at IS NULL AND deleted_at IS NULL",
                [agent_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("agent {agent_id}")))?;
        let may_edit = match own {
            Some(value) => value != 0,
            None => company_settings(&tx)?.agents_edit_own_instructions,
        };
        if !may_edit {
            let Some(run_task_id) = run_task_id else {
                return Ok(None);
            };
            if intro_task_id.as_deref() != Some(run_task_id.as_str()) {
                return Ok(None);
            }
            // Once the owner has written the instructions they are the owner's: a later run on
            // the introduction task (a comment wakes it) must not overwrite them. A first draft
            // by the agent that hired it is not the owner's. A closed task is over.
            if author
                .as_deref()
                .is_some_and(|author| author == Actor::User.to_string())
            {
                return Ok(None);
            }
            let (open, kind): (bool, String) = tx.query_row(
                "SELECT status NOT IN ('done', 'cancelled'), kind FROM tasks WHERE id = ?1",
                [run_task_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if !open {
                return Ok(None);
            }
            // A "Meet <Name>" chat stays open indefinitely; allow initial self-authored
            // instructions only while the assistant has none yet.
            if kind == "chat" && !existing_instructions.trim().is_empty() && author.is_some() {
                return Ok(None);
            }
        }
        tx.execute(
            "UPDATE agents
             SET instructions = ?2,
                 title = COALESCE(?3, title),
                 instructions_author = ?4,
                 instructions_updated_at = ?5,
                 updated_at = ?5
             WHERE id = ?1",
            params![
                agent_id.as_str(),
                instructions,
                title,
                actor.to_string(),
                now
            ],
        )?;
        tasks::insert_activity(
            &tx,
            &actor,
            "tool.set_my_instructions",
            "agent",
            agent_id.as_str(),
            serde_json::json!({"run_id": run_id, "ok": true, "error": null}),
            now,
        )?;
        let agent = read_agent_with_projects(&tx, agent_id)?
            .ok_or_else(|| StoreError::NotFound(format!("agent {agent_id}")))?;
        tx.commit()?;
        Ok(Some(agent))
    }

    /// The company's own settings.
    pub fn company_settings(&self) -> Result<CompanySettings> {
        company_settings(&self.conn())
    }

    /// Whether `agent_id` has full sub-agent control (`plan/49`, API level 51): the agent's own
    /// `full_subagent_control` when set, else the company's `agents_full_subagent_control`.
    /// Always false for a missing, archived, deleted, independent, or low-trust agent.
    pub fn effective_full_subagent_control(&self, agent_id: &AgentId) -> Result<bool> {
        let conn = self.conn();
        let agent = teams::read_agent_opt(&conn, agent_id)?;
        Ok(match agent {
            None => false,
            Some(agent) if agent.archived_at.is_some() || agent.deleted_at.is_some() => false,
            Some(agent) if agent.independent => false,
            Some(agent) if agent.trust == AgentTrust::Low => false,
            Some(agent) => agent
                .full_subagent_control
                .unwrap_or(company_settings(&conn)?.agents_full_subagent_control),
        })
    }

    /// Changes the settings that are given, writes one activity row, and returns them all.
    #[allow(clippy::too_many_arguments)]
    pub fn update_company_settings(
        &self,
        agents_edit_own_instructions: Option<bool>,
        agents_hire_without_approval: Option<bool>,
        agents_use_all_connectors: Option<bool>,
        outside_calls_need_approval: Option<bool>,
        agents_delete_without_approval: Option<bool>,
        default_fallback_chain: Option<&[zerohead_core::FallbackTarget]>,
        company_skills_need_approval: Option<bool>,
    ) -> Result<CompanySettings> {
        self.update_company_settings_ext(
            agents_edit_own_instructions,
            agents_hire_without_approval,
            agents_use_all_connectors,
            outside_calls_need_approval,
            agents_delete_without_approval,
            default_fallback_chain,
            company_skills_need_approval,
            None,
            None,
            None,
            None,
        )
    }

    /// Extended settings updater including workspace/sandbox defaults (`plan/34`), granular
    /// connector access (`plan/41`) and full sub-agent control (`plan/49`).
    #[allow(clippy::too_many_arguments)]
    pub fn update_company_settings_ext(
        &self,
        agents_edit_own_instructions: Option<bool>,
        agents_hire_without_approval: Option<bool>,
        agents_use_all_connectors: Option<bool>,
        outside_calls_need_approval: Option<bool>,
        agents_delete_without_approval: Option<bool>,
        default_fallback_chain: Option<&[zerohead_core::FallbackTarget]>,
        company_skills_need_approval: Option<bool>,
        default_workspace_mode: Option<WorkspaceMode>,
        low_trust_requires_sandbox: Option<bool>,
        granular_connector_access: Option<bool>,
        agents_full_subagent_control: Option<bool>,
    ) -> Result<CompanySettings> {
        let now = now_ms();
        let fallback_json = default_fallback_chain
            .map(|chain| serde_json::to_string(chain).unwrap_or_else(|_| "[]".to_owned()));
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let default_mode_str = default_workspace_mode.map(|m| enum_str(&m));
        tx.execute(
            "UPDATE company_settings
             SET agents_edit_own_instructions = COALESCE(?1, agents_edit_own_instructions),
                 agents_hire_without_approval = COALESCE(?3, agents_hire_without_approval),
                 agents_use_all_connectors = COALESCE(?4, agents_use_all_connectors),
                 outside_calls_need_approval = COALESCE(?5, outside_calls_need_approval),
                 agents_delete_without_approval = COALESCE(?6, agents_delete_without_approval),
                 default_fallback_chain = COALESCE(?7, default_fallback_chain),
                 company_skills_need_approval = COALESCE(?8, company_skills_need_approval),
                 default_workspace_mode = COALESCE(?9, default_workspace_mode),
                 low_trust_requires_sandbox = COALESCE(?10, low_trust_requires_sandbox),
                 granular_connector_access = COALESCE(?11, granular_connector_access),
                 agents_full_subagent_control = COALESCE(?12, agents_full_subagent_control),
                 updated_at = ?2
             WHERE id = 1",
            params![
                agents_edit_own_instructions,
                now,
                agents_hire_without_approval,
                agents_use_all_connectors,
                outside_calls_need_approval,
                agents_delete_without_approval,
                fallback_json,
                company_skills_need_approval,
                default_mode_str,
                low_trust_requires_sandbox,
                granular_connector_access,
                agents_full_subagent_control,
            ],
        )?;
        let settings = company_settings(&tx)?;
        tasks::insert_activity(
            &tx,
            &Actor::User,
            "company.settings_updated",
            "company",
            "settings",
            serde_json::json!({
                "agents_edit_own_instructions": settings.agents_edit_own_instructions,
                "agents_hire_without_approval": settings.agents_hire_without_approval,
                "agents_use_all_connectors": settings.agents_use_all_connectors,
                "outside_calls_need_approval": settings.outside_calls_need_approval,
                "agents_delete_without_approval": settings.agents_delete_without_approval,
                "default_fallback_chain": settings.default_fallback_chain,
                "company_skills_need_approval": settings.company_skills_need_approval,
                "default_workspace_mode": settings.default_workspace_mode,
                "low_trust_requires_sandbox": settings.low_trust_requires_sandbox,
                "granular_connector_access": settings.granular_connector_access,
                "agents_full_subagent_control": settings.agents_full_subagent_control,
            }),
            now,
        )?;
        tx.commit()?;
        Ok(settings)
    }

    /// Active and paused agents. Archived and deleted ones are left out: nothing schedules,
    /// lists or picks them (`list_archived_agents` has the archive).
    pub fn list_agents(&self) -> Result<Vec<Agent>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM agents WHERE archived_at IS NULL AND deleted_at IS NULL ORDER BY id",
        )?;
        let mut agents = statement
            .query_map([], agent_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        hydrate_agents_projects(&conn, &mut agents)?;
        Ok(agents)
    }

    /// Any agent, archived or deleted ones too, so a past record can show its name.
    pub fn get_agent(&self, id: &AgentId) -> Result<Agent> {
        read_agent_with_projects(&self.conn(), id)?
            .ok_or_else(|| StoreError::NotFound(format!("agent {id}")))
    }

    /// Writes every editable field of the agent. Read it, change it, save it. Its team is not
    /// one of them, and the manager of an agent in a team is the computer's (`plan/22`).
    pub fn save_agent(&self, agent: &Agent) -> Result<Agent> {
        write_agent(&self.conn(), agent)?;
        self.get_agent(&agent.id)
    }

    /// Updates an agent below `caller` inside one transaction (`agent_update`), recording
    /// `agent.updated` with `caller` as actor. Refuses self, agents not below `caller`, and
    /// archived or deleted agents, saying what `caller` reaches. Wakes nobody.
    ///
    /// Optional `reports_to` and `team_id` tree changes (toggle-gated by the caller) are
    /// validated and persisted atomically on the same transaction before settling the tree
    /// (`plan/22`, API level 51), so cycles and out-of-scope moves never commit.
    pub fn update_agent_by<E: From<StoreError>>(
        &self,
        caller: &AgentId,
        target: &AgentId,
        run_id: &RunId,
        reports_to: Option<Option<&AgentId>>,
        team_id: Option<Option<&TeamId>>,
        apply: impl FnOnce(&Agent, &mut Agent) -> std::result::Result<(), E>,
    ) -> std::result::Result<(Agent, TeamsChanged), E> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        if target == caller {
            return Err(StoreError::Invalid("You cannot update yourself.".into()).into());
        }
        let reach = teams::reach(&tx, caller)?;
        if !reach.has_agent(target) {
            let existing = teams::read_agent_opt(&tx, target)?;
            if let Some(agent) = existing
                .as_ref()
                .filter(|a| a.archived_at.is_some() && reach.covers(a))
            {
                return Err(StoreError::Invalid(format!(
                    "{} is archived, so it cannot be updated. {}",
                    agent.name,
                    reach.agent_words()
                ))
                .into());
            }
            let name = existing
                .filter(|a| a.deleted_at.is_none())
                .map_or_else(|| target.to_string(), |a| a.name);
            return Err(StoreError::Invalid(format!(
                "{name} is not below you. {}",
                reach.agent_words()
            ))
            .into());
        }
        let mut agent = teams::read_agent(&tx, target)?;
        if let Some(Some(tid)) = team_id
            && !reach.has_team(tid)
        {
            return Err(StoreError::Invalid(format!(
                "{tid} is not a team below you. {}",
                reach.team_words()
            ))
            .into());
        }
        let team_after = match team_id {
            Some(next) => next.cloned(),
            None => agent.team_id.clone(),
        };
        if let Some(next_boss) = reports_to {
            let Some(new_boss) = next_boss else {
                return Err(StoreError::Invalid(
                    "You cannot move an agent out from under you.".into(),
                )
                .into());
            };
            if team_after.is_some() {
                return Err(StoreError::Invalid(format!(
                    "{} is in a team. Take it out of its team before choosing its manager.",
                    agent.name
                ))
                .into());
            }
            if new_boss == target {
                return Err(StoreError::Invalid("An agent cannot report to itself.".into()).into());
            }
            if new_boss != caller && !reach.has_agent(new_boss) {
                return Err(StoreError::Invalid(format!(
                    "{new_boss} is not you or a live agent below you. {}",
                    reach.agent_words()
                ))
                .into());
            }
            agent.reports_to = Some(new_boss.clone());
        }
        apply(&reach.caller, &mut agent)?;
        if let Some(team) = team_id {
            teams::set_team(&tx, &Actor::Agent(caller.clone()), target, team, now)?;
        }
        write_agent(&tx, &agent)?;
        tasks::insert_activity(
            &tx,
            &Actor::Agent(caller.clone()),
            "agent.updated",
            "agent",
            target.as_str(),
            serde_json::json!({"run_id": run_id}),
            now,
        )
        .map_err(StoreError::from)?;
        // The reporting tree is settled after the change, so a moved agent's team decides its
        // manager afterwards and any cycle (direct or through teams) never commits.
        let teams::Settled { mut agents, tasks } =
            teams::settle(&tx, now, std::slice::from_ref(target))?;
        let saved = if agents.is_empty() {
            teams::read_agent(&tx, target)?
        } else {
            agents.remove(0)
        };
        tx.commit().map_err(StoreError::from)?;
        Ok((
            saved,
            TeamsChanged {
                agents,
                tasks,
                ..TeamsChanged::default()
            },
        ))
    }

    /// Changes a live agent's status (`active` or `paused`) in one transaction with its
    /// activity entry. When `by` is `Some((caller, run_id))`, enforces that `target` is a live
    /// agent below `caller` (never `caller` itself) and is not already in `status`, and records
    /// `agent.paused` or `agent.resumed` with `agent:<caller>` and optional `reason`. When `by`
    /// is `None` (the owner), records `agent.updated` with `Actor::User`.
    pub fn set_agent_status_as(
        &self,
        by: Option<(&AgentId, &RunId)>,
        target: &AgentId,
        status: AgentStatus,
        reason: Option<&str>,
    ) -> Result<Agent> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let (actor, action, details) = if let Some((caller, run_id)) = by {
            let verb = if status == AgentStatus::Paused {
                "pause"
            } else {
                "resume"
            };
            if target == caller {
                return Err(StoreError::Invalid(format!("You cannot {verb} yourself.")));
            }
            let reach = teams::reach(&tx, caller)?;
            if !reach.has_agent(target) {
                let existing = teams::read_agent_opt(&tx, target)?;
                if let Some(agent) = existing
                    .as_ref()
                    .filter(|a| a.archived_at.is_some() && reach.covers(a))
                {
                    return Err(StoreError::Conflict(format!(
                        "{} is archived. Restore it first.",
                        agent.name
                    )));
                }
                let name = existing
                    .filter(|a| a.deleted_at.is_none())
                    .map_or_else(|| target.to_string(), |a| a.name);
                return Err(StoreError::Invalid(format!(
                    "{name} is not below you. {}",
                    reach.agent_words()
                )));
            }
            let agent = teams::read_agent(&tx, target)?;
            if agent.status == status {
                let state_word = if status == AgentStatus::Paused {
                    "paused"
                } else {
                    "active"
                };
                return Err(StoreError::Conflict(format!(
                    "{} is already {state_word}.",
                    agent.name
                )));
            }
            let action = if status == AgentStatus::Paused {
                "agent.paused"
            } else {
                "agent.resumed"
            };
            let mut details = serde_json::json!({
                "name": agent.name,
                "run_id": run_id,
            });
            if let Some(reason) = reason {
                details["reason"] = serde_json::json!(reason);
            }
            (Actor::Agent(caller.clone()), action, details)
        } else {
            let agent = teams::read_agent_opt(&tx, target)?
                .ok_or_else(|| StoreError::NotFound(format!("agent {target}")))?;
            if agent.deleted_at.is_some() {
                return Err(StoreError::NotFound(format!("agent {target}")));
            }
            if agent.archived_at.is_some() {
                return Err(StoreError::Conflict(format!(
                    "{} is archived. Restore it first.",
                    agent.name
                )));
            }
            (Actor::User, "agent.updated", serde_json::json!({}))
        };
        let mut agent = teams::read_agent(&tx, target)?;
        agent.status = status;
        write_agent(&tx, &agent)?;
        tasks::insert_activity(&tx, &actor, action, "agent", target.as_str(), details, now)?;
        let saved = teams::read_agent(&tx, target)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn set_agent_status(&self, id: &AgentId, status: AgentStatus) -> Result<Agent> {
        self.conn().execute(
            "UPDATE agents SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.as_str(), enum_str(&status), now_ms()],
        )?;
        self.get_agent(id)
    }

    pub fn set_agent_limited_until(&self, id: &AgentId, until: Option<i64>) -> Result<Agent> {
        self.conn().execute(
            "UPDATE agents SET limited_until = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.as_str(), until, now_ms()],
        )?;
        self.get_agent(id)
    }

    /// Records that the agent is over its hourly run limit. `limited_until` and the
    /// `agent.rate_limited` activity row commit together, or not at all.
    pub fn record_rate_limit(&self, id: &AgentId, until: i64, runs_per_hour: i64) -> Result<Agent> {
        let now = now_ms();
        let details = serde_json::json!({"runs_per_hour": runs_per_hour, "limited_until": until});
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let updated = tx.execute(
            "UPDATE agents SET limited_until = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.as_str(), until, now],
        )?;
        if updated != 1 {
            return Err(StoreError::NotFound(format!("agent {id}")));
        }
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, 'agent.rate_limited', 'agent', ?3, ?4, ?5)",
            params![
                ActivityId::new().as_str(),
                Actor::System.to_string(),
                id.as_str(),
                details.to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_agent(id)
    }

    pub fn heartbeat_set_at(&self, id: &AgentId) -> Result<i64> {
        Ok(self.conn().query_row(
            "SELECT heartbeat_set_at FROM agents WHERE id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )?)
    }

    // Activity

    pub fn add_activity(
        &self,
        actor: &Actor,
        action: &str,
        entity_type: &str,
        entity_id: &str,
        details: serde_json::Value,
    ) -> Result<Activity> {
        let activity = Activity {
            id: ActivityId::new(),
            actor: actor.clone(),
            action: action.to_owned(),
            entity_type: entity_type.to_owned(),
            entity_id: entity_id.to_owned(),
            details,
            created_at: now_ms(),
        };
        self.conn().execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                activity.id.as_str(),
                activity.actor.to_string(),
                activity.action,
                activity.entity_type,
                activity.entity_id,
                activity.details.to_string(),
                activity.created_at,
            ],
        )?;
        Ok(activity)
    }

    /// Total runtime/operational rows stripped on portable bundle export (`tasks`, `runs`,
    /// `approvals`, `inbox_items`).
    pub fn count_runtime_rows(&self) -> Result<u32> {
        let count: i64 = self.conn().query_row(
            "SELECT (SELECT COUNT(*) FROM tasks)
                  + (SELECT COUNT(*) FROM runs)
                  + (SELECT COUNT(*) FROM approvals)
                  + (SELECT COUNT(*) FROM inbox_items)",
            [],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// The newest `limit` entries, newest first.
    pub fn list_activity(&self, limit: u32) -> Result<Vec<Activity>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM activity ORDER BY id DESC LIMIT ?1")?;
        let activity = statement.query_map([limit], activity_from_row)?;
        Ok(activity.collect::<rusqlite::Result<_>>()?)
    }
}

/// Reads an actor column such as `created_by`.
fn get_actor(row: &Row<'_>, column: &str) -> rusqlite::Result<Actor> {
    let text: String = row.get(column)?;
    text.parse().map_err(|_| bad_value(column, &text))
}

/// Reads an optional actor column such as `instructions_author`.
fn get_opt_actor(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Actor>> {
    let text: Option<String> = row.get(column)?;
    text.map(|value| value.parse().map_err(|_| bad_value(column, &value)))
        .transpose()
}

fn project_from_row(row: &Row<'_>) -> rusqlite::Result<Project> {
    let environment: String = row.get("environment")?;
    let sandbox_mode = SandboxMode::from_environment_str(&environment);
    let config_raw: Option<String> = row.get("environment_config")?;
    let environment_config = config_raw
        .map(|s| serde_json::from_str(&s).map_err(|_| bad_value("environment_config", &s)))
        .transpose()?;
    Ok(Project {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        path: row.get("path")?,
        environment,
        workspace_mode: get_enum(row, "workspace_mode")?,
        base_branch: row.get("base_branch")?,
        sandbox_mode,
        environment_config,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

/// The body of [`CompanyDb::create_agent_with_introduction`], inside a transaction the caller
/// commits: the agent, its introduction task, both activity rows and the task's one assignment
/// wakeup. A paused agent's wakeup waits until the owner resumes it.
pub(super) fn insert_agent_with_introduction(
    conn: &Connection,
    new: NewAgent,
    instructions_author: &Actor,
    intro_title: &str,
    intro_description: &str,
) -> Result<(Agent, Task)> {
    let agent_id = AgentId::new();
    let task_id = TaskId::new();
    let now = now_ms();
    let (author, instr_updated_at) = if new.instructions.is_empty() {
        (None, None)
    } else {
        (Some(instructions_author.to_string()), Some(now))
    };
    conn.execute(
        "INSERT INTO agents (id, name, title, reports_to, adapter, adapter_config, trust,
             heartbeat_interval_s, instructions, instructions_author, instructions_updated_at,
             independent, created_at, updated_at, heartbeat_set_at, status,
             fallback_chain, fallback_mode, workspace_mode, full_subagent_control)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?13, ?12, ?12, ?12, ?14,
             ?15, ?16, ?17, ?18)",
        params![
            agent_id.as_str(),
            new.name,
            new.title,
            new.reports_to.as_ref().map(AgentId::as_str),
            enum_str(&new.adapter),
            new.adapter_config.to_string(),
            enum_str(&new.trust),
            new.heartbeat_interval_s,
            new.instructions,
            author,
            instr_updated_at,
            now,
            new.independent,
            enum_str(&new_status(new.paused)),
            serde_json::to_string(&new.fallback_chain).unwrap_or_else(|_| "[]".to_owned()),
            new.fallback_mode.map(|mode| enum_str(&mode)),
            new.workspace_mode.as_ref().map(enum_str),
            new.full_subagent_control,
        ],
    )?;
    set_agent_projects_in(
        conn,
        &agent_id,
        &new.project_ids,
        new.default_project_id.as_ref(),
        now,
    )?;
    tasks::insert_activity(
        conn,
        &Actor::User,
        "agent.created",
        "agent",
        agent_id.as_str(),
        serde_json::json!({}),
        now,
    )?;
    let (intro_status, intro_kind) = if new.independent {
        (TaskStatus::InProgress, TaskKind::Chat)
    } else {
        (TaskStatus::Todo, TaskKind::Work)
    };
    let project_id = tasks::inherited_task_project(conn, intro_kind, Some(&agent_id))?;
    conn.execute(
        "INSERT INTO tasks (id, number, title, description, status, kind, priority,
             project_id, assignee_agent_id, parent_task_id, created_by, created_at, updated_at,
             last_message_at)
         VALUES (?1, (SELECT COALESCE(MAX(number), 0) + 1 FROM tasks), ?2, ?3, ?4, ?5, ?6,
             ?10, ?7, NULL, ?8, ?9, ?9, ?9)",
        params![
            task_id.as_str(),
            intro_title,
            intro_description,
            enum_str(&intro_status),
            enum_str(&intro_kind),
            enum_str(&TaskPriority::Medium),
            agent_id.as_str(),
            Actor::User.to_string(),
            now,
            project_id.as_ref().map(ProjectId::as_str),
        ],
    )?;
    conn.execute(
        "UPDATE agents SET intro_task_id = ?2 WHERE id = ?1",
        params![agent_id.as_str(), task_id.as_str()],
    )?;
    tasks::insert_activity(
        conn,
        &Actor::User,
        "task.created",
        "task",
        task_id.as_str(),
        serde_json::json!({"title": intro_title, "assignee_agent_id": agent_id}),
        now,
    )?;
    tasks::insert_wakeup(conn, &agent_id, Some(&task_id), WakeReason::Assignment, now)?;
    let agent = read_agent_with_projects(conn, &agent_id)?
        .ok_or_else(|| StoreError::NotFound(format!("agent {agent_id}")))?;
    let task = tasks::get_task(conn, &task_id)?;
    Ok((agent, task))
}

/// The company's settings as stored. The one row is made by the migration.
pub(super) fn company_settings(conn: &Connection) -> Result<CompanySettings> {
    let (
        edit,
        hire,
        all_connectors,
        outside_approval,
        delete,
        fallback_json,
        skills_approval,
        ws_mode,
        low_trust_sandbox,
        granular_connector_access,
        full_subagent_control,
    ): (i64, i64, i64, i64, i64, String, i64, String, i64, i64, i64) = conn.query_row(
        "SELECT agents_edit_own_instructions, agents_hire_without_approval,
                agents_use_all_connectors, outside_calls_need_approval,
                agents_delete_without_approval, default_fallback_chain,
                company_skills_need_approval, default_workspace_mode,
                low_trust_requires_sandbox, granular_connector_access,
                agents_full_subagent_control
         FROM company_settings WHERE id = 1",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
            ))
        },
    )?;
    let default_fallback_chain = serde_json::from_str(&fallback_json)
        .map_err(|_| bad_value("default_fallback_chain", &fallback_json))?;
    let default_workspace_mode =
        parse_enum::<WorkspaceMode>(&ws_mode).unwrap_or(WorkspaceMode::Worktree);
    Ok(CompanySettings {
        agents_edit_own_instructions: edit != 0,
        agents_hire_without_approval: hire != 0,
        agents_use_all_connectors: all_connectors != 0,
        outside_calls_need_approval: outside_approval != 0,
        agents_delete_without_approval: delete != 0,
        default_fallback_chain,
        company_skills_need_approval: skills_approval != 0,
        default_workspace_mode,
        low_trust_requires_sandbox: low_trust_sandbox != 0,
        granular_connector_access: granular_connector_access != 0,
        agents_full_subagent_control: full_subagent_control != 0,
    })
}

/// [`CompanyDb::save_agent`] on a connection or inside a transaction.
pub(super) fn write_agent(conn: &Connection, agent: &Agent) -> Result<()> {
    let fallback_chain =
        serde_json::to_string(&agent.fallback_chain).unwrap_or_else(|_| "[]".to_owned());
    let fallback_mode = agent.fallback_mode.map(|mode| enum_str(&mode));
    let now = now_ms();
    conn.execute(
        "UPDATE agents SET name = ?2, title = ?3,
             reports_to = CASE WHEN team_id IS NULL THEN ?4 ELSE reports_to END, adapter = ?5,
             adapter_config = ?6, status = ?7, trust = ?8, heartbeat_interval_s = ?9,
             instructions = ?10, instructions_author = ?11, instructions_updated_at = ?12,
             updated_at = ?13, independent = ?14, can_edit_own_instructions = ?15,
             use_all_connectors = ?16, fallback_chain = ?17, fallback_mode = ?18, workspace_mode = ?19,
             full_subagent_control = ?20,
             heartbeat_set_at = CASE WHEN heartbeat_interval_s IS NOT ?9 THEN ?13 ELSE heartbeat_set_at END
         WHERE id = ?1",
        params![
            agent.id.as_str(),
            agent.name,
            agent.title,
            agent.reports_to.as_ref().map(AgentId::as_str),
            enum_str(&agent.adapter),
            agent.adapter_config.to_string(),
            enum_str(&agent.status),
            enum_str(&agent.trust),
            agent.heartbeat_interval_s,
            agent.instructions,
            agent.instructions_author.as_ref().map(ToString::to_string),
            agent.instructions_updated_at,
            now,
            agent.independent,
            agent.can_edit_own_instructions,
            agent.use_all_connectors,
            fallback_chain,
            fallback_mode,
            agent.workspace_mode.as_ref().map(enum_str),
            agent.full_subagent_control,
        ],
    )?;
    // The attachments travel with the agent, so write them whenever it was read hydrated; a
    // non-hydrated `Agent` carries empty lists and no default, which clears them.
    set_agent_projects_in(
        conn,
        &agent.id,
        &agent.project_ids,
        agent.default_project_id.as_ref(),
        now,
    )?;
    Ok(())
}

pub(super) fn get_working_agent_in(conn: &Connection, id: &AgentId) -> Result<Agent> {
    let agent = read_agent_with_projects(conn, id)?
        .ok_or_else(|| StoreError::NotFound(format!("agent {id}")))?;
    if agent.deleted_at.is_some() {
        return Err(StoreError::NotFound(format!("agent {id}")));
    }
    if agent.archived_at.is_some() {
        return Err(StoreError::Conflict(format!(
            "{} is archived. Restore it first.",
            agent.name
        )));
    }
    Ok(agent)
}

/// Fills in an agent's attached projects (API level 50) on a connection, one read per agent.
pub(super) fn hydrate_agent_projects(conn: &Connection, agent: &mut Agent) -> Result<()> {
    let (ids, default) = read_agent_projects(conn, &agent.id)?;
    agent.project_ids = ids;
    agent.default_project_id = default;
    Ok(())
}

/// Fills in every agent's attached projects (API level 50) in one read.
pub(super) fn hydrate_agents_projects(conn: &Connection, agents: &mut [Agent]) -> Result<()> {
    if agents.is_empty() {
        return Ok(());
    }
    let mut placeholders = Vec::with_capacity(agents.len());
    let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(agents.len());
    for (index, agent) in agents.iter().enumerate() {
        placeholders.push(format!("?{}", index + 1));
        values.push(rusqlite::types::Value::Text(agent.id.as_str().to_owned()));
    }
    let sql = format!(
        "SELECT agent_id, project_id, is_default FROM agent_projects
         WHERE agent_id IN ({}) ORDER BY is_default DESC, created_at ASC, project_id ASC",
        placeholders.join(", ")
    );
    let mut statement = conn.prepare(&sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(values.iter()))?;
    let mut by_agent: std::collections::HashMap<String, (Vec<ProjectId>, Option<ProjectId>)> =
        std::collections::HashMap::new();
    while let Some(row) = rows.next()? {
        let agent: String = row.get(0)?;
        let project = ProjectId::from(row.get::<_, String>(1)?);
        let is_default = row.get::<_, i64>(2)? != 0;
        let entry = by_agent.entry(agent).or_default();
        if is_default {
            entry.1 = Some(project.clone());
        }
        entry.0.push(project);
    }
    for agent in agents.iter_mut() {
        if let Some((ids, default)) = by_agent.remove(agent.id.as_str()) {
            agent.project_ids = ids;
            agent.default_project_id = default;
        }
    }
    Ok(())
}

/// Reads the agent with its attached projects (API level 50) filled in, or `None`. The `Agent`
/// row alone never carries them: they live in `agent_projects`, and a read that goes through the
/// `agents` table without this helper would hand out an agent with no attachments.
pub(super) fn read_agent_with_projects(conn: &Connection, id: &AgentId) -> Result<Option<Agent>> {
    let mut agent = conn
        .query_row(
            "SELECT * FROM agents WHERE id = ?1",
            [id.as_str()],
            agent_from_row,
        )
        .optional()?;
    if let Some(agent) = agent.as_mut() {
        hydrate_agent_projects(conn, agent)?;
    }
    Ok(agent)
}

fn agent_from_row(row: &Row<'_>) -> rusqlite::Result<Agent> {
    let holds_json: String = row.get("holds")?;
    let holds = serde_json::from_str(&holds_json).map_err(|_| bad_value("holds", &holds_json))?;
    let fallback_json: String = row.get("fallback_chain")?;
    let fallback_chain = serde_json::from_str(&fallback_json)
        .map_err(|_| bad_value("fallback_chain", &fallback_json))?;
    let fallback_mode_raw: Option<String> = row.get("fallback_mode")?;
    let fallback_mode = match fallback_mode_raw {
        Some(raw) => {
            Some(zerohead_core::parse_enum(&raw).ok_or_else(|| bad_value("fallback_mode", &raw))?)
        }
        None => None,
    };
    Ok(Agent {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        title: row.get("title")?,
        reports_to: get_opt_id(row, "reports_to")?,
        adapter: get_enum(row, "adapter")?,
        adapter_config: get_json(row, "adapter_config")?,
        status: get_enum(row, "status")?,
        trust: get_enum(row, "trust")?,
        heartbeat_interval_s: row.get("heartbeat_interval_s")?,
        limited_until: row.get("limited_until")?,
        budget_blocked: row.get::<_, i64>("budget_blocked")? != 0,
        usage_limited_until: row.get("usage_limited_until")?,
        hold_reason: row.get("hold_reason")?,
        holds,
        instructions: row.get("instructions")?,
        instructions_author: get_opt_actor(row, "instructions_author")?,
        instructions_updated_at: row.get("instructions_updated_at")?,
        independent: row.get::<_, i64>("independent")? != 0,
        can_edit_own_instructions: row
            .get::<_, Option<i64>>("can_edit_own_instructions")?
            .map(|value| value != 0),
        use_all_connectors: row
            .get::<_, Option<i64>>("use_all_connectors")?
            .map(|value| value != 0),
        full_subagent_control: row
            .get::<_, Option<i64>>("full_subagent_control")?
            .map(|value| value != 0),
        team_id: get_opt_id(row, "team_id")?,
        archived_at: row.get("archived_at")?,
        deleted_at: row.get("deleted_at")?,
        fallback_chain,
        fallback_mode,
        workspace_mode: row
            .get::<_, Option<String>>("workspace_mode")?
            .map(|s| parse_enum::<WorkspaceMode>(&s).ok_or_else(|| bad_value("workspace_mode", &s)))
            .transpose()?,
        project_ids: Vec::new(),
        default_project_id: None,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn activity_from_row(row: &Row<'_>) -> rusqlite::Result<Activity> {
    Ok(Activity {
        id: get_id(row, "id")?,
        actor: get_actor(row, "actor")?,
        action: row.get("action")?,
        entity_type: row.get("entity_type")?,
        entity_id: row.get("entity_id")?,
        details: get_json(row, "details")?,
        created_at: row.get("created_at")?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn company_db() -> (tempfile::TempDir, CompanyDb) {
        let dir = tempfile::tempdir().unwrap();
        let company_db = CompanyDb::open(dir.path()).unwrap();
        (dir, company_db)
    }

    pub(crate) fn new_agent(name: &str, reports_to: Option<&AgentId>) -> NewAgent {
        NewAgent {
            name: name.to_owned(),
            title: "Engineer".to_owned(),
            reports_to: reports_to.cloned(),
            project_ids: Vec::new(),
            default_project_id: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: json!({}),
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            independent: false,
            paused: false,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        }
    }

    #[test]
    fn upgrading_marks_finished_runs_seen_and_leaves_running_ones_unseen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company.sqlite");
        // A database as the build before `seen_at` left it.
        let conn = db::open(&path, &MIGRATIONS[..7]).unwrap();
        conn.execute_batch(
            "INSERT INTO agents (id, name, title, adapter, created_at, updated_at)
                 VALUES ('a', 'A', 'Engineer', 'claude_code', 1, 1);
             INSERT INTO runs (id, agent_id, status, finished_at, created_at, updated_at) VALUES
                 ('failed', 'a', 'failed', 500, 100, 600),
                 ('no_finish_time', 'a', 'cancelled', NULL, 100, 700),
                 ('running', 'a', 'running', NULL, 100, 800),
                 ('queued', 'a', 'queued', NULL, 100, 900);",
        )
        .unwrap();
        drop(conn);

        let db = CompanyDb::open(dir.path()).unwrap();
        let seen = |id: &str| {
            db.get_run(&zerohead_core::RunId::from(id.to_owned()))
                .unwrap()
                .seen_at
        };
        assert_eq!(seen("failed"), Some(500), "its finish time");
        assert_eq!(seen("no_finish_time"), Some(700), "else its last update");
        assert_eq!(seen("running"), None);
        assert_eq!(seen("queued"), None);
    }

    #[test]
    fn upgrading_to_team_budgets_keeps_every_budget_and_incident() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company.sqlite");
        let conn = db::open(&path, &MIGRATIONS[..16]).unwrap();
        conn.execute_batch(
            "INSERT INTO agents (id, name, title, adapter, created_at, updated_at)
                 VALUES ('a', 'A', 'Engineer', 'claude_code', 1, 1);
             INSERT INTO budgets (id, scope, agent_id, limit_e7, reservation_e7, created_at,
                     updated_at)
                 VALUES ('b1', 'company', NULL, 10, 1, 1, 1), ('b2', 'agent', 'a', 20, 1, 1, 1);
             INSERT INTO budget_incidents (id, budget_id, budget_scope, budget_agent_id, agent_id,
                     kind, month, spend_e7, limit_e7, reservation_e7, created_at)
                 VALUES ('i1', 'b2', 'agent', 'a', 'a', 'stop', '2026-12', 30, 20, 1, 2);",
        )
        .unwrap();
        drop(conn);

        let db = CompanyDb::open(dir.path()).unwrap();
        let budgets = db.list_budgets().unwrap();
        assert_eq!(budgets.len(), 2);
        assert_eq!(budgets[1].agent_id, Some(AgentId::from("a")));
        assert_eq!(budgets[1].team_id, None);
        let incidents = db.list_incidents().unwrap();
        assert_eq!(incidents.len(), 1);
        assert_eq!(incidents[0].spend_e7, 30);
        db.delete_budget(&budgets[1].id).unwrap();
        assert!(
            db.list_incidents().unwrap().is_empty(),
            "an incident still goes with its budget"
        );
    }

    #[test]
    fn upgrading_to_composio_direct_keeps_connectors_and_allows_multiple_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company.sqlite");
        let conn = db::open(&path, &MIGRATIONS[..22]).unwrap();
        conn.execute_batch(
            "INSERT INTO connectors (id, kind, slug, name, url, auth, headers, enabled, approval,
                     composio_toolkit, composio_version, composio_account_id, composio_account_status,
                     created_at, updated_at)
                 VALUES ('c1', 'composio', 'gmail', 'Gmail', '', '{\"type\":\"none\"}', '{}', 1,
                         '{\"type\":\"always\"}', 'gmail', 'v1', 'ca_own', 'active', 1, 1);",
        )
        .unwrap();
        drop(conn);

        let db = CompanyDb::open(dir.path()).unwrap();
        assert!(db.company_settings().unwrap().outside_calls_need_approval);
        let first = db
            .get_connector(&zerohead_core::ConnectorId::from("c1".to_owned()))
            .unwrap();
        let comp = first.composio.unwrap();
        assert!(!comp.imported);
        assert_eq!(comp.user_id, None);

        let second = db
            .create_composio_connector(crate::company::NewComposioConnector {
                id: zerohead_core::ConnectorId::new(),
                slug: "gmail2".into(),
                name: "Gmail (work)".into(),
                toolkit: "gmail".into(),
                version: "v1".into(),
                account_id: Some("ca_proj".into()),
                account_status: zerohead_core::ComposioAccountStatus::Active,
                auth_config_id: None,
                user_id: Some("owner-work".into()),
                imported: true,
                approval: zerohead_core::ConnectorApproval::Always,
            })
            .unwrap();
        assert!(second.composio.as_ref().unwrap().imported);
        assert_eq!(
            second.composio.as_ref().unwrap().user_id.as_deref(),
            Some("owner-work")
        );
    }

    #[test]
    fn upgrading_to_onboarding_migration_keeps_existing_agents_clean() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company.sqlite");
        let conn = db::open(&path, &MIGRATIONS[..8]).unwrap();
        conn.execute(
            "INSERT INTO agents (id, name, title, adapter, instructions, created_at, updated_at)
             VALUES ('a', 'Ada', 'Engineer', 'claude_code', 'Existing', 1, 1)",
            [],
        )
        .unwrap();
        drop(conn);

        let db = CompanyDb::open(dir.path()).unwrap();
        let agent = db.get_agent(&AgentId::from("a")).unwrap();
        assert_eq!(agent.instructions, "Existing");
        assert_eq!(agent.instructions_author, None);
        assert_eq!(agent.instructions_updated_at, None);
    }

    #[test]
    fn upgrading_to_connector_tool_controls_preserves_customized_access_and_defaults_untouched_off()
    {
        // (a) Untouched default stays granular_connector_access = false.
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("company.sqlite");
            let conn = db::open(&path, &MIGRATIONS[..29]).unwrap();
            drop(conn);

            let db = CompanyDb::open(dir.path()).unwrap();
            assert!(!db.company_settings().unwrap().granular_connector_access);
        }

        // (b) agents_use_all_connectors = 0 becomes granular_connector_access = true.
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("company.sqlite");
            let conn = db::open(&path, &MIGRATIONS[..29]).unwrap();
            conn.execute(
                "UPDATE company_settings SET agents_use_all_connectors = 0",
                [],
            )
            .unwrap();
            drop(conn);

            let db = CompanyDb::open(dir.path()).unwrap();
            assert!(db.company_settings().unwrap().granular_connector_access);
        }

        // (c) Existing connector_grants row becomes granular_connector_access = true.
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("company.sqlite");
            let conn = db::open(&path, &MIGRATIONS[..29]).unwrap();
            conn.execute_batch(
                "INSERT INTO agents (id, name, title, adapter, instructions, created_at, updated_at)
                     VALUES ('a1', 'Ada', 'Engineer', 'claude_code', '', 1, 1);
                 INSERT INTO connectors (id, kind, slug, name, url, auth, headers, enabled, approval,
                         created_at, updated_at)
                     VALUES ('c1', 'mcp', 'gh', 'GitHub', 'https://example.test/mcp',
                             '{\"type\":\"none\"}', '{}', 1, '{\"type\":\"always\"}', 1, 1);
                 INSERT INTO connector_grants (agent_id, connector_id, scope, created_at)
                     VALUES ('a1', 'c1', '{\"type\":\"connector\"}', 1);",
            )
            .unwrap();
            drop(conn);

            let db = CompanyDb::open(dir.path()).unwrap();
            assert!(db.company_settings().unwrap().granular_connector_access);
        }

        // (d) Existing agents.use_all_connectors IS NOT NULL becomes granular_connector_access = true.
        {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("company.sqlite");
            let conn = db::open(&path, &MIGRATIONS[..29]).unwrap();
            conn.execute(
                "INSERT INTO agents (id, name, title, adapter, instructions, use_all_connectors, created_at, updated_at)
                 VALUES ('a1', 'Ada', 'Engineer', 'claude_code', '', 0, 1, 1)",
                [],
            )
            .unwrap();
            drop(conn);

            let db = CompanyDb::open(dir.path()).unwrap();
            assert!(db.company_settings().unwrap().granular_connector_access);
        }
    }

    #[test]
    fn migration_0036_adds_skill_invocation_columns_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("company.sqlite");
        let conn = db::open(&path, &MIGRATIONS[..35]).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, number, title, description, status, kind, priority, created_by, created_at, updated_at)
             VALUES ('t-old', 1, 'Old task', '', 'todo', 'work', 'medium', 'user', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at)
             VALUES ('c-old', 't-old', 'user', 'hello', 2)",
            [],
        )
        .unwrap();
        drop(conn);

        let db = CompanyDb::open(dir.path()).unwrap();
        let old = db.get_task(&TaskId::from("t-old")).unwrap();
        assert!(old.invoked_skill_path.is_none());
        assert!(old.invocation.is_none());
        let old_comments = db.list_comments(&old.id).unwrap();
        assert_eq!(old_comments.len(), 1);
        assert!(old_comments[0].invocation.is_none());

        let inv = zerohead_core::SlashInvocation {
            kind: zerohead_core::SlashKind::Skill,
            execution_mode: zerohead_core::SlashExecutionMode::SkillExpansion,
            command: "/review".into(),
            label: "Review".into(),
            surface: Some(zerohead_core::SlashSurface::Tasks),
            args: Some("main.rs".into()),
            skill_path: Some("skills/review.md".into()),
            skill_scope: Some(zerohead_core::SkillScope::Company),
            scope_agent_id: None,
            harness: None,
        };
        let created = db
            .create_task(NewTask {
                title: "/review main.rs".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: Some("skills/review.md".into()),
                invocation: Some(inv.clone()),
            })
            .unwrap();
        assert_eq!(
            created.invoked_skill_path.as_deref(),
            Some("skills/review.md")
        );
        assert_eq!(created.invocation.as_ref(), Some(&inv));

        let (comment, _, _) = db
            .add_comment_with_uploads_and_invocation(
                &created.id,
                &Actor::User,
                "/review main.rs",
                &[],
                Some(&inv),
            )
            .unwrap();
        assert_eq!(comment.invocation.as_ref(), Some(&inv));
        let listed = db.list_comments(&created.id).unwrap();
        assert_eq!(listed[0].invocation.as_ref(), Some(&inv));
    }

    #[test]
    fn the_agent_cannot_write_its_instructions_after_the_owner_has_or_once_the_task_is_closed() {
        let (_dir, db) = company_db();
        let (agent, task) = db
            .create_agent_with_introduction(new_agent("Ada", None), "Intro", "Read memory.")
            .unwrap();
        let run = RunId::from("run".to_owned());
        let write = |text: &str| {
            db.set_agent_instructions_from_tool(&agent.id, Some(&task.id), &run, text, None)
                .unwrap()
        };
        assert!(
            write("First draft").is_some(),
            "its own draft, twice, is fine"
        );
        assert!(write("Second draft").is_some());

        db.conn()
            .execute(
                "UPDATE agents SET instructions = 'Owner text', instructions_author = ?2 WHERE id = ?1",
                params![agent.id.as_str(), Actor::User.to_string()],
            )
            .unwrap();
        assert!(write("Overwrite").is_none(), "the owner's text is kept");
        assert_eq!(db.get_agent(&agent.id).unwrap().instructions, "Owner text");

        db.conn()
            .execute(
                "UPDATE agents SET instructions_author = NULL WHERE id = ?1",
                [agent.id.as_str()],
            )
            .unwrap();
        db.conn()
            .execute(
                "UPDATE tasks SET status = 'done' WHERE id = ?1",
                [task.id.as_str()],
            )
            .unwrap();
        assert!(
            write("After the end").is_none(),
            "a closed introduction is over"
        );
    }

    #[test]
    fn chat_intro_allows_initial_instructions_once_not_indefinitely() {
        let (_dir, db) = company_db();
        let mut assistant = new_agent("Bo", None);
        assistant.independent = true;
        let (agent, intro_chat) = db
            .create_agent_with_introduction(assistant, "Meet Bo", "Introduce yourself.")
            .unwrap();
        assert_eq!(intro_chat.kind, TaskKind::Chat);
        assert_eq!(intro_chat.status, TaskStatus::InProgress);

        let run = RunId::from("run".to_owned());
        let first = db
            .set_agent_instructions_from_tool(
                &agent.id,
                Some(&intro_chat.id),
                &run,
                "Help with planning.",
                None,
            )
            .unwrap();
        assert!(first.is_some(), "initial intro instructions succeed");

        let second = db
            .set_agent_instructions_from_tool(
                &agent.id,
                Some(&intro_chat.id),
                &run,
                "Overwrite later in same open chat.",
                None,
            )
            .unwrap();
        assert!(
            second.is_none(),
            "subsequent calls in open Meet chat are refused without can_edit_own_instructions"
        );
        assert_eq!(
            db.get_agent(&agent.id).unwrap().instructions,
            "Help with planning."
        );
    }

    /// "Wait before its first run" (`plan/16`): the agent is paused from its first row, in the
    /// same transaction as its introduction task and that task's one wakeup, which waits.
    #[test]
    fn a_paused_agent_is_made_paused_together_with_its_introduction_and_its_wakeup() {
        let (_dir, db) = company_db();
        let mut new = new_agent("Ada", None);
        new.paused = true;
        let (agent, task) = db
            .create_agent_with_introduction(new, "Intro", "Read memory.")
            .unwrap();
        assert_eq!(agent.status, AgentStatus::Paused);
        assert_eq!(task.assignee_agent_id, Some(agent.id.clone()));
        let pending = db.pending_wakeups().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].agent_id, agent.id);
        assert_eq!(pending[0].task_id, Some(task.id));

        // Without an introduction too, and the default stays active.
        let mut plain = new_agent("Bo", None);
        plain.paused = true;
        assert_eq!(db.create_agent(plain).unwrap().status, AgentStatus::Paused);
        let active = db.create_agent(new_agent("Cy", None)).unwrap();
        assert_eq!(active.status, AgentStatus::Active);
        assert_eq!(db.pending_wakeups().unwrap().len(), 1);
    }

    #[test]
    fn work_introduction_inherits_the_default_project_while_chat_does_not() {
        let (_dir, db) = company_db();
        let project = db
            .create_project_with_options(
                "Sandbox",
                "/work",
                WorkspaceMode::InPlace,
                None,
                SandboxMode::Docker,
                None,
            )
            .unwrap();

        for (independent, kind, expected) in [
            (false, TaskKind::Work, Some(project.id.clone())),
            (true, TaskKind::Chat, None),
        ] {
            let mut new = new_agent(if independent { "Solo" } else { "Worker" }, None);
            new.independent = independent;
            new.project_ids = vec![project.id.clone()];
            new.default_project_id = Some(project.id.clone());

            let (agent, task) = db.create_agent_with_introduction(new, "Intro", "").unwrap();
            assert_eq!(agent.default_project_id, Some(project.id.clone()));
            assert_eq!(task.kind, kind);
            assert_eq!(task.project_id, expected);
        }
    }

    #[test]
    fn projects_can_be_created_listed_and_updated() {
        let (_dir, db) = company_db();
        let project = db.create_project("Site", "/work/site").unwrap();
        assert_eq!(project.environment, "local");
        let renamed = db
            .update_project(&project.id, Some("Website"), None)
            .unwrap();
        assert_eq!(
            (renamed.name.as_str(), renamed.path.as_str()),
            ("Website", "/work/site")
        );
        assert_eq!(db.list_projects().unwrap(), vec![renamed]);
        assert!(matches!(
            db.get_project(&ProjectId::from("nope")),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn pending_wakeups_have_a_partial_scheduler_index() {
        let (_dir, db) = company_db();
        let sql: String = db
            .conn()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'wakeups_pending'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains("WHERE status = 'pending'"), "{sql}");
    }

    #[test]
    fn the_rate_limit_and_its_activity_commit_or_roll_back_together() {
        let (_dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let until = now_ms() + 3_600_000;
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_rate_limit BEFORE INSERT ON activity
                 WHEN NEW.action = 'agent.rate_limited'
                 BEGIN SELECT RAISE(FAIL, 'injected rate limit failure'); END;",
            )
            .unwrap();

        assert!(db.record_rate_limit(&agent.id, until, 0).is_err());
        assert_eq!(db.get_agent(&agent.id).unwrap().limited_until, None);
        assert!(
            db.list_activity(10).unwrap().is_empty(),
            "a failed activity insert must not leave the limit behind"
        );

        db.conn()
            .execute_batch("DROP TRIGGER fail_rate_limit;")
            .unwrap();
        let limited = db.record_rate_limit(&agent.id, until, 0).unwrap();
        assert_eq!(limited.limited_until, Some(until));
        let activity = db.list_activity(10).unwrap();
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].action, "agent.rate_limited");
        assert_eq!(activity[0].actor, Actor::System);
        assert_eq!(
            activity[0].details,
            json!({"runs_per_hour": 0, "limited_until": until})
        );
    }

    #[test]
    fn an_agent_rate_limit_is_visible_after_reopening_the_company_database() {
        let (dir, db) = company_db();
        let agent = db.create_agent(new_agent("A", None)).unwrap();
        let until = now_ms() + 3_600_000;
        db.set_agent_limited_until(&agent.id, Some(until)).unwrap();
        drop(db);
        let reopened = CompanyDb::open(dir.path()).unwrap();
        assert_eq!(
            reopened.get_agent(&agent.id).unwrap().limited_until,
            Some(until)
        );
    }

    #[test]
    fn agents_can_be_created_and_saved() {
        let (_dir, db) = company_db();
        let boss = db.create_agent(new_agent("Boss", None)).unwrap();
        let mut worker = db
            .create_agent(new_agent("Worker", Some(&boss.id)))
            .unwrap();
        assert_eq!(worker.status, AgentStatus::Active);
        assert_eq!(worker.trust, AgentTrust::Trusted);
        assert_eq!(worker.reports_to.as_ref(), Some(&boss.id));

        worker.title = "Designer".into();
        worker.adapter_config = json!({"command": "x"});
        worker.trust = AgentTrust::Low;
        worker.heartbeat_interval_s = Some(600);
        worker.reports_to = None;
        let saved = db.save_agent(&worker).unwrap();
        assert_eq!(saved.title, "Designer");
        assert_eq!(saved.adapter_config, json!({"command": "x"}));
        assert_eq!(saved.trust, AgentTrust::Low);
        assert_eq!(saved.heartbeat_interval_s, Some(600));
        assert_eq!(saved.reports_to, None);

        let paused = db.set_agent_status(&boss.id, AgentStatus::Paused).unwrap();
        assert_eq!(paused.status, AgentStatus::Paused);
        assert_eq!(db.list_agents().unwrap().len(), 2);
    }

    #[test]
    fn agent_project_attachments_round_trip_through_the_database() {
        let (_dir, db) = company_db();
        let alpha = db.create_project("Alpha", "/tmp/alpha").unwrap();
        let beta = db.create_project("Beta", "/tmp/beta").unwrap();
        let boss = db.create_agent(new_agent("Boss", None)).unwrap();
        let mut new = new_agent("Worker", Some(&boss.id));
        new.project_ids = vec![alpha.id.clone(), beta.id.clone()];
        new.default_project_id = Some(alpha.id.clone());
        let worker = db.create_agent(new).unwrap();
        assert_eq!(worker.project_ids, vec![alpha.id.clone(), beta.id.clone()]);
        assert_eq!(worker.default_project_id, Some(alpha.id.clone()));

        db.set_agent_projects(&worker.id, &[], None).unwrap();
        let cleared = db.get_agent(&worker.id).unwrap();
        assert!(cleared.project_ids.is_empty());
        assert_eq!(cleared.default_project_id, None);

        db.set_agent_projects(&worker.id, std::slice::from_ref(&alpha.id), None)
            .unwrap();
        let single = db.get_agent(&worker.id).unwrap();
        assert_eq!(single.project_ids, vec![alpha.id.clone()]);
        assert_eq!(single.default_project_id, None);

        assert!(matches!(
            db.set_agent_projects(&worker.id, &[ProjectId::from("nope")], None),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn effective_full_subagent_control_truth_table() {
        let (_dir, db) = company_db();
        let mut trusted = db.create_agent(new_agent("Boss", None)).unwrap();
        let mut low_new = new_agent("Low", None);
        low_new.trust = AgentTrust::Low;
        low_new.full_subagent_control = Some(true);
        let low = db.create_agent(low_new).unwrap();
        let mut solo_new = new_agent("Solo", None);
        solo_new.independent = true;
        solo_new.full_subagent_control = Some(true);
        let solo = db.create_agent(solo_new).unwrap();
        let archived_base = db.create_agent(new_agent("Old", None)).unwrap();
        db.archive_agent(&archived_base.id).unwrap();

        // Missing agent is false.
        assert!(
            !db.effective_full_subagent_control(&AgentId::from("missing"))
                .unwrap()
        );

        // Company OFF by default: None -> false, Some(false) -> false, Some(true) -> true.
        assert!(!db.effective_full_subagent_control(&trusted.id).unwrap());
        trusted.full_subagent_control = Some(false);
        db.save_agent(&trusted).unwrap();
        assert!(!db.effective_full_subagent_control(&trusted.id).unwrap());
        trusted.full_subagent_control = Some(true);
        db.save_agent(&trusted).unwrap();
        assert!(db.effective_full_subagent_control(&trusted.id).unwrap());

        // Company ON: None -> true, Some(false) -> false, Some(true) -> true.
        db.update_company_settings_ext(
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(true),
        )
        .unwrap();
        trusted.full_subagent_control = None;
        db.save_agent(&trusted).unwrap();
        assert!(db.effective_full_subagent_control(&trusted.id).unwrap());
        trusted.full_subagent_control = Some(false);
        db.save_agent(&trusted).unwrap();
        assert!(!db.effective_full_subagent_control(&trusted.id).unwrap());

        // Low-trust, independent, and archived agents are ALWAYS false even with company ON
        // and explicit per-agent override ON.
        assert!(!db.effective_full_subagent_control(&low.id).unwrap());
        assert!(!db.effective_full_subagent_control(&solo.id).unwrap());
        assert!(
            !db.effective_full_subagent_control(&archived_base.id)
                .unwrap()
        );
    }

    #[test]
    fn routine_task_inherits_default_project_and_chat_task_never_inherits() {
        let (_dir, db) = company_db();
        let alpha = db.create_project("Alpha", "/tmp/alpha").unwrap();
        let mut new = new_agent("Worker", None);
        new.project_ids = vec![alpha.id.clone()];
        new.default_project_id = Some(alpha.id.clone());
        let worker = db.create_agent(new).unwrap();

        let routine = db
            .create_routine(
                NewRoutine {
                    title: "Daily check".into(),
                    instructions: "Check repo.".into(),
                    agent_id: worker.id.clone(),
                    schedule: zerohead_core::RoutineSchedule::EveryHours { hours: 4 },
                    time_zone: "UTC".into(),
                    paused: false,
                    notify: zerohead_core::RoutineNotify::default(),
                    anchor_at: 1_000,
                },
                1_000,
                &|_, _, _| Some(2_000),
            )
            .unwrap();
        let fired = db
            .fire_routine(
                &routine.id,
                &RoutineFire {
                    due_at: Some(2_000),
                    next_due_at: Some(16_400_000),
                    slot_at: 2_000,
                    agent_id: worker.id.clone(),
                    routine_title: routine.title.clone(),
                    time_zone: "UTC".into(),
                    block: None,
                    title: "Daily check".into(),
                    now: 2_000,
                },
            )
            .unwrap();
        let task = match fired {
            RoutineFired::Created { task, .. } => task,
            other => panic!("expected routine to create a task, got {other:?}"),
        };
        assert_eq!(task.project_id, Some(alpha.id.clone()));

        // Independent assistant chat thread never inherits default_project_id even when attached.
        let mut assistant_new = new_agent("Aide", None);
        assistant_new.independent = true;
        assistant_new.project_ids = vec![alpha.id.clone()];
        assistant_new.default_project_id = Some(alpha.id.clone());
        let assistant = db.create_agent(assistant_new).unwrap();
        let (thread, _) = db
            .create_chat_thread(&assistant.id, "Morning chat", None)
            .unwrap();
        assert_eq!(thread.kind, TaskKind::Chat);
        assert_eq!(thread.project_id, None);
    }

    #[test]
    fn activity_lists_newest_first() {
        let (_dir, db) = company_db();
        for action in ["first", "second", "third"] {
            db.add_activity(&Actor::User, action, "task", "t1", json!({"n": 1}))
                .unwrap();
        }
        let actions: Vec<_> = db
            .list_activity(2)
            .unwrap()
            .into_iter()
            .map(|entry| entry.action)
            .collect();
        assert_eq!(actions, ["third", "second"]);
    }
}
