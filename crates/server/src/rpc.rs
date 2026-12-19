//! The methods of the client protocol. Everything here is synchronous and runs on a blocking
//! thread; the three session methods that change a connection live in `ws`.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zerohead_core::rpc::*;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentId, AgentTrust, AssistantsCreateThreadParams,
    AssistantsCreateThreadResult, AssistantsListThreadsParams, AssistantsListThreadsResult,
    AssistantsPromoteToTaskParams, AssistantsSendMessageParams, AssistantsSendMessageResult,
    AssistantsUpdateThreadParams, AssistantsUpdateThreadResult, CompanyId, DeviceId, Event,
    InboxAnswerParams, InboxAnswerResult, InboxListParams, InboxListResult, InboxMarkAllReadParams,
    InboxMarkAllReadResult, InboxMarkReadParams, InboxMarkReadResult, MemoryProposalResolution,
    RoutineParams, RoutineResult, RoutineRunNowResult, RoutinesCreateParams, RoutinesListParams,
    RoutinesListResult, RoutinesUpdateParams, RpcError, SlashExecuteParams, SlashInvocation,
    SlashOutcome, SlashSurface, TaskId, TaskKind, TaskPriority, TaskStatus, TeamId, TeamParams,
    TeamResult, TeamsCreateParams, TeamsListParams, TeamsListResult, TeamsUpdateParams, now_ms,
};
use zerohead_engine::memory::{
    MemoryScope, author_for_user, to_core_change, to_core_page, to_core_page_info,
    to_core_proposal, to_core_search_hit,
};
use zerohead_engine::{EngineError, agent_config, tree};
use zerohead_memory::MemoryError;
use zerohead_store::{
    CompanyDb, NewAgent, NewTask, RunFilter, StoreError, TaskFilter, TaskPatch,
    normalize_agent_projects,
};

use crate::AppState;

/// Why a request failed, as it goes back to the client.
pub(crate) struct Failure(pub RpcError);

impl From<RpcError> for Failure {
    fn from(error: RpcError) -> Self {
        Self(error)
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Self(match error {
            StoreError::NotFound(_) => RpcError::not_found(error.to_string()),
            StoreError::Conflict(message) => RpcError::conflict(message),
            StoreError::Invalid(message) => RpcError::invalid(message),
            other => {
                // Details stay in the server's log.
                tracing::error!(error = %other, "request failed");
                RpcError::internal("internal error")
            }
        })
    }
}

/// Maps a memory error to what a caller (over `/ws` or `/mcp`) is told. Internal failures
/// (git, I/O, database, JSON) are passed in full to `log` and replaced with a generic message.
pub(crate) fn map_memory_error_with(
    error: MemoryError,
    log: impl FnOnce(&MemoryError),
) -> RpcError {
    match error {
        MemoryError::GitUnavailable => RpcError::internal(
            "git is required for memory; install git and make sure it is on PATH",
        ),
        MemoryError::InvalidPath(path) => {
            RpcError::invalid(format!("invalid memory page path: {path}"))
        }
        MemoryError::PageTooLarge | MemoryError::InvalidInput(_) | MemoryError::CannotUndo => {
            RpcError::invalid(error.to_string())
        }
        MemoryError::NotFound(_)
        | MemoryError::ChangeNotFound(_)
        | MemoryError::ProposalNotFound(_) => RpcError::not_found(error.to_string()),
        MemoryError::Conflict | MemoryError::RevisionConflict => {
            RpcError::conflict(error.to_string())
        }
        other => {
            log(&other);
            RpcError::internal("memory is unavailable right now")
        }
    }
}

/// Maps a memory error to the caller-facing [`RpcError`] and logs internal details on the server.
pub(crate) fn map_memory_error(error: MemoryError, repo_path: Option<&Path>) -> RpcError {
    map_memory_error_with(error, |detail| match repo_path {
        Some(path) => {
            tracing::error!(error = %detail, repo = %path.display(), "memory request failed")
        }
        None => tracing::error!(error = %detail, "memory request failed"),
    })
}

impl From<MemoryError> for Failure {
    fn from(error: MemoryError) -> Self {
        Self(map_memory_error(error, None))
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Invalid(message) => Self(RpcError::invalid(message)),
            EngineError::Conflict(message) => Self(RpcError::conflict(message)),
            EngineError::BudgetExceeded(message) => Self(RpcError::budget_exceeded(message)),
            EngineError::SpendFault(message) => Self(RpcError::budget_fault(message)),
            EngineError::Store(error) => error.into(),
            EngineError::Memory(error) => error.into(),
            other => {
                tracing::error!(error = %other, "request failed");
                Self(RpcError::internal("internal error"))
            }
        }
    }
}

pub(crate) type Outcome<T> = Result<T, Failure>;

/// Reads a method's params.
pub(crate) fn params<P: DeserializeOwned>(raw: Value) -> Outcome<P> {
    serde_json::from_value(raw)
        .map_err(|error| RpcError::invalid(format!("bad params: {error}")).into())
}

/// Turns a method's result into JSON.
pub(crate) fn result(value: impl Serialize) -> Outcome<Value> {
    serde_json::to_value(value).map_err(|error| RpcError::internal(error.to_string()).into())
}

fn call<P: DeserializeOwned, R: Serialize>(
    raw: Value,
    method: impl FnOnce(P) -> Outcome<R>,
) -> Outcome<Value> {
    result(method(params(raw)?)?)
}

pub(crate) fn dispatch(
    state: &AppState,
    device: &DeviceId,
    method: &str,
    raw: Value,
    remote: bool,
) -> Outcome<Value> {
    match method {
        "devices.list" => call(raw, |_: Empty| devices_list(state)),
        "devices.revoke" => call(raw, |p| devices_revoke(state, p)),
        "companies.list" => call(raw, |_: Empty| companies_list(state)),
        "companies.create" => call(raw, |p| companies_create(state, p)),
        "companies.get" => call(raw, |p| companies_get(state, p)),
        "companies.update" => call(raw, |p| companies_update(state, p)),
        "companies.settings" => call(raw, |p| companies_settings(state, p)),
        "companies.update_settings" => call(raw, |p| companies_update_settings(state, p)),
        "projects.list" => call(raw, |p| projects_list(state, p)),
        "projects.create" => call(raw, |p| projects_create(state, p)),
        "projects.update" => call(raw, |p| projects_update(state, p)),
        "projects.inspect_git" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, projects_inspect_git)
        }
        "agents.list" => call(raw, |p| agents_list(state, p)),
        "agents.get" => call(raw, |p| agents_get(state, p)),
        "agents.create" => call(raw, |p| agents_create(state, p)),
        "agents.update" => call(raw, |p| agents_update(state, p)),
        "agents.run_now" => call(raw, |p| agents_run_now(state, p)),
        "agents.archive" => call(raw, |p| agents_archive(state, p)),
        "agents.restore" => call(raw, |p| agents_restore(state, p)),
        "agents.delete" => call(raw, |p| agents_delete(state, p)),
        "tasks.list" => call(raw, |p| tasks_list(state, p)),
        "tasks.get" => call(raw, |p| tasks_get(state, p)),
        "tasks.create" => call(raw, |p| tasks_create(state, p, remote)),
        "tasks.update" => call(raw, |p| tasks_update(state, p)),
        "tasks.comment" => call(raw, |p| tasks_comment(state, p, remote)),
        "tasks.comments" => call(raw, |p| tasks_comments(state, p)),
        "runs.list" => call(raw, |p| runs_list(state, p)),
        "runs.get" => call(raw, |p| runs_get(state, p)),
        "runs.log" => call(raw, |p| runs_log(state, p)),
        "runs.cancel" => call(raw, |p| runs_cancel(state, p)),
        "runs.mark_seen" => call(raw, |p| runs_mark_seen(state, p)),
        "activity.list" => call(raw, |p| activity_list(state, p)),
        "memory.list" => call(raw, |p| memory_list(state, p)),
        "memory.read" => call(raw, |p| memory_read(state, p)),
        "memory.write" => call(raw, |p| memory_write(state, p)),
        "memory.delete" => call(raw, |p| memory_delete(state, p)),
        "memory.search" => call(raw, |p| memory_search(state, p)),
        "memory.changes" => call(raw, |p| memory_changes(state, p)),
        "memory.change_diff" => call(raw, |p| memory_change_diff(state, p)),
        "memory.undo" => call(raw, |p| memory_undo(state, p)),
        "memory.proposals" => call(raw, |p| memory_proposals(state, p)),
        "memory.approve" => call(raw, |p| memory_approve(state, p)),
        "memory.reject" => call(raw, |p| memory_reject(state, p)),
        "costs.summary" => call(raw, |p| crate::governance::costs_summary(state, p)),
        "costs.by_task" => call(raw, |p| crate::governance::costs_by_task(state, p)),
        "budgets.list" => call(raw, |p| crate::governance::budgets_list(state, p)),
        "budgets.set" => call(raw, |p| crate::governance::budgets_set(state, p)),
        "budgets.delete" => call(raw, |p| crate::governance::budgets_delete(state, p)),
        "budgets.incidents" => call(raw, |p| crate::governance::budgets_incidents(state, p)),
        "budgets.acknowledge_fault" => call(raw, |p| {
            crate::governance::budgets_acknowledge_fault(state, p)
        }),
        "usage.windows" => call(raw, |_: Empty| crate::governance::usage_windows(state)),
        "usage.clear" => call(raw, |p| crate::governance::usage_clear(state, p)),
        "approvals.list" => call(raw, |p| crate::governance::approvals_list(state, p)),
        "approvals.get" => call(raw, |p| crate::governance::approvals_get(state, p)),
        "approvals.decide" => call(raw, |p| crate::governance::approvals_decide(state, p)),
        "connectors.presets" => call(raw, |_: Empty| crate::connectors::presets()),
        "connectors.list" => call(raw, |p| crate::connectors::list(state, p)),
        "connectors.create" => {
            let mut raw = raw;
            let credential = crate::connectors::take_credential(&mut raw)?;
            call(raw, |p| crate::connectors::create(state, p, credential))
        }
        "connectors.update" => {
            let mut raw = raw;
            let credential = crate::connectors::take_credential(&mut raw)?;
            call(raw, |p| crate::connectors::update(state, p, credential))
        }
        "connectors.set_credential" => {
            let mut raw = raw;
            let credential = crate::connectors::take_credential(&mut raw)?
                .ok_or_else(|| RpcError::invalid("send the credential as text"))?;
            call(raw, |p| {
                crate::connectors::set_credential(state, p, credential)
            })
        }
        "connectors.delete" => call(raw, |p| crate::connectors::delete(state, p)),
        "connectors.set_tool_approval" => {
            call(raw, |p| crate::connectors::set_tool_approval(state, p))
        }
        "connectors.grant" => call(raw, |p| crate::connectors::grant(state, p)),
        "connectors.revoke" => call(raw, |p| crate::connectors::revoke(state, p)),
        "connectors.grants" => call(raw, |p| crate::connectors::grants(state, p)),
        "connectors.calls" => call(raw, |p| crate::connectors::calls(state, p)),
        "push.public_key" => call(raw, |_: Empty| crate::push::public_key(state)),
        "push.subscribe" => call(raw, |p| crate::push::subscribe(state, device, p)),
        "push.unsubscribe" => call(raw, |p| crate::push::unsubscribe(state, device, p)),
        "push.test" => call(raw, |_: Empty| crate::push::test(state, device)),
        "push.set_live" => call(raw, |p| crate::push::set_live(state, device, p)),
        "connect.status" => call(raw, |_: Empty| crate::connect::status(state)),
        "connect.refuse" => call(raw, |p| crate::connect::refuse(state, p)),
        "connect.allow" => call(raw, |p| crate::connect::allow(state, p)),
        "slash.catalog" => call(raw, |p| crate::slash::catalog(state, p)),
        "slash.execute" => call(raw, |p| crate::slash::execute_sync(state, p, remote)),
        "harness.commands" => call(raw, |p| {
            Ok(state.harnesses.commands(p, remote, &state.install_events)?)
        }),
        "harness.list" => call(raw, |_: Empty| harnesses_list(state)),
        "harness.disconnect" => call(raw, |p| harness_disconnect(state, p)),
        "harness.install" => call(raw, |p| harness_install(state, p)),
        "harness.waiting" => call(raw, |p| harness_waiting(state, p)),
        "routines.list" => call(raw, |p| routines_list(state, p)),
        "routines.create" => call(raw, |p| routines_create(state, p)),
        "routines.update" => call(raw, |p| routines_update(state, p)),
        "routines.pause" => call(raw, |p| routines_pause(state, p)),
        "routines.resume" => call(raw, |p| routines_resume(state, p)),
        "routines.delete" => call(raw, |p| routines_delete(state, p)),
        "routines.run_now" => call(raw, |p| routines_run_now(state, p)),
        "teams.list" => call(raw, |p| teams_list(state, p)),
        "teams.create" => call(raw, |p| teams_create(state, p)),
        "teams.update" => call(raw, |p| teams_update(state, p)),
        "teams.delete" => call(raw, |p| teams_delete(state, p)),
        "inbox.list" => call(raw, |p| inbox_list(state, p)),
        "inbox.mark_read" => call(raw, |p| inbox_mark_read(state, p)),
        "inbox.mark_all_read" => call(raw, |p| inbox_mark_all_read(state, p)),
        "inbox.answer" => call(raw, |p| inbox_answer(state, p)),
        "assistants.list_threads" => call(raw, |p| assistants_list_threads(state, p)),
        "assistants.create_thread" => call(raw, |p| assistants_create_thread(state, p, remote)),
        "assistants.send_message" => call(raw, |p| assistants_send_message(state, p, remote)),
        "assistants.update_thread" => call(raw, |p| assistants_update_thread(state, p)),
        "assistants.promote_to_task" => call(raw, |p| assistants_promote_to_task(state, p)),
        "fallback.cooldowns" => call(raw, |_: Empty| fallback_cooldowns(state)),
        "fallback.clear_cooldown" => {
            if remote {
                return Err(
                    RpcError::conflict("this can only be done on the computer itself").into(),
                );
            }
            call(raw, |p| fallback_clear_cooldown(state, p))
        }
        name if name.starts_with("personal_skills.") => {
            crate::personal_skills::dispatch(state, &name["personal_skills.".len()..], raw, remote)
        }
        "skills.list" => call(raw, |p| crate::skills::skills_list(state, p)),
        "skills.get" => call(raw, |p| crate::skills::skills_get(state, p)),
        "skills.save" => call(raw, |p| crate::skills::skills_save(state, p)),
        "skills.feedback" => call(raw, |p| crate::skills::skills_feedback(state, p)),
        "skills.run_context" => call(raw, |p| crate::skills::skills_run_context(state, p)),
        "skills.scan" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::skills::skills_scan(state, p))
        }
        "skills.import" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::skills::skills_import(state, p))
        }
        "skills.sources.list" => call(raw, |p| crate::skills::skills_sources_list(state, p)),
        "skills.sources.add" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::skills::skills_sources_add(state, p))
        }
        "skills.sources.remove" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::skills::skills_sources_remove(state, p))
        }
        "skills.sources.sync" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::skills::skills_sources_sync(state, p))
        }
        "templates.list" => call(raw, |_: Empty| crate::templates::templates_list()),
        "companies.export" => call(raw, |p| {
            crate::templates::companies_export(state, p, remote)
        }),
        "companies.import_preview" => call(raw, |p| {
            crate::templates::companies_import_preview(state, p, remote)
        }),
        "companies.import" => call(raw, |p| {
            crate::templates::companies_import(state, p, remote)
        }),
        "tasks.worktree_diff" => call(raw, |p| tasks_worktree_diff(state, p)),
        "tasks.worktree_file_diff" => call(raw, |p| tasks_worktree_file_diff(state, p)),
        "tasks.worktree_merge" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| tasks_worktree_merge(state, p))
        }
        "tasks.worktree_open_pr" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| tasks_worktree_open_pr(state, p))
        }
        "tasks.worktree_discard" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| tasks_worktree_discard(state, p))
        }
        "environments.check" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, environments_check)
        }
        "fs.list_dirs" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::fs::list_dirs(p).map_err(Into::into))
        }
        "fs.create_dir" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            call(raw, |p| crate::fs::create_dir(p).map_err(Into::into))
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

/// A name or title: trimmed, and not empty.
fn required(text: &str, what: &str) -> Outcome<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(RpcError::invalid(format!("{what} must not be empty")).into());
    }
    Ok(text.to_owned())
}

/// How many rows a list returns: 50 unless asked, never more than 500.
pub(crate) fn limit(requested: Option<u32>) -> u32 {
    requested.unwrap_or(50).clamp(1, 500)
}

/// Records what the user did in the company's activity log.
fn log(db: &CompanyDb, action: &str, entity_type: &str, entity_id: &str) -> Outcome<()> {
    db.add_activity(&Actor::User, action, entity_type, entity_id, json!({}))?;
    Ok(())
}

// Session

fn devices_list(state: &AppState) -> Outcome<DevicesListResult> {
    Ok(DevicesListResult {
        devices: state.store.list_devices()?,
    })
}

fn devices_revoke(state: &AppState, p: DevicesRevokeParams) -> Outcome<Empty> {
    // A Connect device is refused too, so it can't come straight back through the relay.
    if crate::connect::revoke(state, &p.device_id)? {
        return Ok(Empty {});
    }
    if !state.store.delete_device(&p.device_id)? {
        return Err(RpcError::not_found(format!("device {} not found", p.device_id)).into());
    }
    // Closes the device's open connections. An error only means there are none.
    let _ = state.revoked.send(p.device_id);
    Ok(Empty {})
}

// Companies

fn companies_list(state: &AppState) -> Outcome<CompaniesListResult> {
    Ok(CompaniesListResult {
        companies: state.store.list_companies()?,
    })
}

fn companies_create(state: &AppState, p: CompaniesCreateParams) -> Outcome<CompanyResult> {
    let company = state.store.create_company(&required(&p.name, "name")?)?;
    let db = state.store.company(&company.id)?;
    log(&db, "company.created", "company", company.id.as_str())?;
    let event = Event::CompanyCreated {
        company: company.clone(),
    };
    state.engine.publish(&company.id, event);
    Ok(CompanyResult { company })
}

fn companies_get(state: &AppState, p: CompaniesGetParams) -> Outcome<CompanyResult> {
    Ok(CompanyResult {
        company: state.store.get_company(&p.company_id)?,
    })
}

fn companies_update(state: &AppState, p: CompaniesUpdateParams) -> Outcome<CompanyResult> {
    let db = state.store.company(&p.company_id)?;
    let company = match &p.name {
        Some(name) => state
            .store
            .rename_company(&p.company_id, &required(name, "name")?)?,
        None => state.store.get_company(&p.company_id)?,
    };
    log(&db, "company.updated", "company", company.id.as_str())?;
    let event = Event::CompanyUpdated {
        company: company.clone(),
    };
    state.engine.publish(&company.id, event);
    Ok(CompanyResult { company })
}

fn companies_settings(
    state: &AppState,
    p: CompanySettingsParams,
) -> Outcome<CompanySettingsResult> {
    Ok(CompanySettingsResult {
        settings: state.store.company(&p.company_id)?.company_settings()?,
    })
}

/// The company's own settings are company data: a remote session changes them like any other.
fn companies_update_settings(
    state: &AppState,
    p: CompanySettingsUpdateParams,
) -> Outcome<CompanySettingsResult> {
    let db = state.store.company(&p.company_id)?;
    let validated_chain = match &p.default_fallback_chain {
        Some(chain) => Some(state.engine.validate_fallback_chain(None, chain)?),
        None => None,
    };
    let settings = db.update_company_settings_ext(
        p.agents_edit_own_instructions,
        p.agents_hire_without_approval,
        p.agents_use_all_connectors,
        p.outside_calls_need_approval,
        p.agents_delete_without_approval,
        validated_chain.as_deref(),
        p.company_skills_need_approval,
        p.default_workspace_mode,
        p.low_trust_requires_sandbox,
        p.granular_connector_access,
        p.agents_full_subagent_control,
    )?;
    state.engine.publish(
        &p.company_id,
        Event::CompanySettingsUpdated {
            settings: settings.clone(),
        },
    );
    Ok(CompanySettingsResult { settings })
}

// Projects

/// Agents run in a project's folder, so it must not depend on where the server was started.
fn project_path(path: &str) -> Outcome<&str> {
    if !Path::new(path).is_absolute() {
        return Err(RpcError::invalid("path must be an absolute folder path").into());
    }
    Ok(path)
}

fn projects_list(state: &AppState, p: ProjectsListParams) -> Outcome<ProjectsListResult> {
    Ok(ProjectsListResult {
        projects: state.store.company(&p.company_id)?.list_projects()?,
    })
}

fn projects_inspect_git(
    p: zerohead_core::ProjectsInspectGitParams,
) -> Outcome<zerohead_core::ProjectsInspectGitResult> {
    let path = project_path(&p.path)?;
    Ok(zerohead_engine::worktrees::inspect_git(Path::new(path)))
}

fn projects_create(state: &AppState, p: ProjectsCreateParams) -> Outcome<ProjectResult> {
    let db = state.store.company(&p.company_id)?;
    let name = required(&p.name, "name")?;
    let path = project_path(&p.path)?;
    let git = zerohead_engine::worktrees::inspect_git(Path::new(path));

    let workspace_mode = match p.workspace_mode {
        Some(zerohead_core::WorkspaceMode::Worktree) => {
            if !git.is_git_repo {
                return Err(RpcError::invalid(
                    "This folder is not a git repository, so it cannot use per-task worktrees.",
                )
                .into());
            }
            zerohead_core::WorkspaceMode::Worktree
        }
        Some(zerohead_core::WorkspaceMode::InPlace) => zerohead_core::WorkspaceMode::InPlace,
        None => {
            if git.is_git_repo
                && db.company_settings()?.default_workspace_mode
                    == zerohead_core::WorkspaceMode::Worktree
            {
                zerohead_core::WorkspaceMode::Worktree
            } else {
                zerohead_core::WorkspaceMode::InPlace
            }
        }
    };
    let base_branch = p
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(if git.is_git_repo {
            git.default_branch
        } else {
            None
        });
    if let Some(branch) = base_branch.as_deref() {
        zerohead_engine::worktrees::validate_branch_name(
            git.is_git_repo.then(|| Path::new(path)),
            branch,
        )
        .map_err(RpcError::invalid)?;
    }
    let sandbox_mode = p.sandbox_mode.unwrap_or(zerohead_core::SandboxMode::Local);
    if sandbox_mode != zerohead_core::SandboxMode::Local {
        zerohead_runner::env::driver_for(sandbox_mode, p.environment_config.as_ref())
            .map_err(|e| RpcError::invalid(e.to_string()))?;
    }

    let project = db.create_project_with_options(
        &name,
        path,
        workspace_mode,
        base_branch.as_deref(),
        sandbox_mode,
        p.environment_config.as_ref(),
    )?;
    log(&db, "project.created", "project", project.id.as_str())?;
    let event = Event::ProjectCreated {
        project: project.clone(),
    };
    state.engine.publish(&p.company_id, event);
    Ok(ProjectResult { project })
}

fn projects_update(state: &AppState, p: ProjectsUpdateParams) -> Outcome<ProjectResult> {
    let db = state.store.company(&p.company_id)?;
    let existing = db.get_project(&p.project_id)?;
    let name = p
        .name
        .as_deref()
        .map(|name| required(name, "name"))
        .transpose()?;
    let path = p.path.as_deref().map(project_path).transpose()?;
    let effective_path = path.unwrap_or(existing.path.as_str());
    let effective_mode = p.workspace_mode.unwrap_or(existing.workspace_mode);
    if effective_mode == zerohead_core::WorkspaceMode::Worktree {
        let git = zerohead_engine::worktrees::inspect_git(Path::new(effective_path));
        if !git.is_git_repo {
            return Err(RpcError::invalid(
                "This folder is not a git repository, so it cannot use per-task worktrees.",
            )
            .into());
        }
    }
    let effective_sandbox = p.sandbox_mode.unwrap_or(existing.sandbox_mode);
    let effective_config = match &p.environment_config {
        Some(cfg) => cfg.as_ref(),
        None => existing.environment_config.as_ref(),
    };
    if effective_sandbox != zerohead_core::SandboxMode::Local {
        zerohead_runner::env::driver_for(effective_sandbox, effective_config)
            .map_err(|e| RpcError::invalid(e.to_string()))?;
    }

    let base_branch_patch = p
        .base_branch
        .as_ref()
        .map(|opt| opt.as_deref().map(str::trim).filter(|s| !s.is_empty()));
    if let Some(Some(branch)) = base_branch_patch {
        let git = zerohead_engine::worktrees::inspect_git(Path::new(effective_path));
        zerohead_engine::worktrees::validate_branch_name(
            git.is_git_repo.then(|| Path::new(effective_path)),
            branch,
        )
        .map_err(RpcError::invalid)?;
    }
    let env_config_patch = p.environment_config.as_ref().map(|opt| opt.as_ref());
    let project = db.update_project_with_options(
        &p.project_id,
        name.as_deref(),
        path,
        p.workspace_mode,
        base_branch_patch,
        p.sandbox_mode,
        env_config_patch,
    )?;
    log(&db, "project.updated", "project", project.id.as_str())?;
    let event = Event::ProjectUpdated {
        project: project.clone(),
    };
    state.engine.publish(&p.company_id, event);
    Ok(ProjectResult { project })
}

// Agents

/// Maximum character length of an agent's title, enforced on both RPC and `set_my_instructions`.
pub(crate) const MAX_AGENT_TITLE_CHARS: usize = 200;

fn check_agent_title(text: &str) -> Outcome<String> {
    let title = required(text, "title")?;
    if title.chars().count() > MAX_AGENT_TITLE_CHARS {
        return Err(RpcError::invalid(format!(
            "title must be at most {MAX_AGENT_TITLE_CHARS} characters"
        ))
        .into());
    }
    Ok(title)
}

/// The introduction of an agent that works on its own (`plan/14` §3, `plan/31` §10 Q5):
/// an opening chat thread where it greets the owner and asks what to remember.
fn intro_task_description_on_its_own(title: &str) -> String {
    format!(
        "You have just started working directly for the owner as \"{title}\". You work on your \
         own: you have a memory of your own, which only you can read.\n\
         \n\
         1. Check your own memory using memory_list, memory_search and memory_read. It is empty \
         at first.\n\
         2. Call set_my_instructions with clear, concise starting instructions for your future \
         runs (and an updated title if helpful).\n\
         3. Greet the owner in your reply and ask what you should know: what they want from you, \
         how they like to work, and anything you should remember. When the owner replies, save \
         what they tell you with memory_write and update your instructions if needed."
    )
}

fn check_heartbeat(interval_s: Option<i64>) -> Outcome<()> {
    match interval_s {
        Some(seconds) if seconds <= 0 => {
            Err(RpcError::invalid("heartbeat_interval_s must be more than 0").into())
        }
        _ => Ok(()),
    }
}

/// Checks the settings against the adapter and returns what to store. `stored` is the agent's
/// saved config when its kind is staying the same; the secret values in it are what a marker
/// from the client keeps.
fn prepare_adapter_config(
    kind: AdapterKind,
    stored: Option<&Value>,
    sent: &Value,
) -> Outcome<Value> {
    agent_config::prepare(kind, stored, sent).map_err(|message| RpcError::invalid(message).into())
}

/// The org tree must stay a tree: the boss exists and is not the agent itself or someone below
/// it. An agent that works on its own has nobody reporting to it (`plan/14` §2).
fn check_boss(db: &CompanyDb, agent: Option<&AgentId>, boss: &AgentId) -> Outcome<()> {
    // An archived agent manages no one; a deleted one does not exist.
    let boss_agent = match db.get_working_agent(boss) {
        Ok(found) => found,
        Err(StoreError::NotFound(_)) => {
            return Err(
                RpcError::invalid(format!("reports_to: agent {boss} does not exist")).into(),
            );
        }
        Err(error) => return Err(error.into()),
    };
    if boss_agent.independent {
        return Err(RpcError::invalid(format!(
            "{} works on its own, so nobody can report to it.",
            boss_agent.name
        ))
        .into());
    }
    let agents = db.list_agents()?;
    if let Some(agent) = agent
        && tree::subtree(&agents, agent).contains(boss)
    {
        return Err(RpcError::invalid(
            "reports_to: an agent cannot report to itself or to someone below it",
        )
        .into());
    }
    Ok(())
}

/// An agent that works on its own has no manager and nobody reporting to it (`plan/14` §2).
/// Checks the agent as it will be once the change is made, so moving it to the top and turning
/// it on in one call is allowed. `turning_on` says which of the two sentences fits.
fn check_on_its_own(db: &CompanyDb, agent: &Agent, turning_on: bool) -> Outcome<()> {
    if !agent.independent {
        return Ok(());
    }
    if agent.reports_to.is_some() {
        let message = if turning_on {
            format!(
                "{} has a manager. Move it to report to you before it works on its own.",
                agent.name
            )
        } else {
            format!(
                "{} works on its own. Turn that off before giving it a manager.",
                agent.name
            )
        };
        return Err(RpcError::invalid(message).into());
    }
    let agents = db.list_agents()?;
    if let Some(report) = agents
        .iter()
        .find(|other| other.reports_to.as_ref() == Some(&agent.id))
    {
        return Err(RpcError::invalid(format!(
            "{} reports to {}. Nobody reports to an agent that works on its own: move {} first.",
            report.name, agent.name, report.name
        ))
        .into());
    }
    Ok(())
}

fn announce_agent(
    state: &AppState,
    company_id: &CompanyId,
    db: &CompanyDb,
    agent: &Agent,
    created: bool,
) -> Outcome<()> {
    let (action, event) = if created {
        (
            "agent.created",
            Event::AgentCreated {
                agent: agent.clone(),
            },
        )
    } else {
        (
            "agent.updated",
            Event::AgentUpdated {
                agent: agent.clone(),
            },
        )
    };
    log(db, action, "agent", agent.id.as_str())?;
    state.engine.publish(company_id, event);
    Ok(())
}

fn agents_list(state: &AppState, p: AgentsListParams) -> Outcome<AgentsListResult> {
    let db = state.store.company(&p.company_id)?;
    let agents = if p.deleted == Some(true) {
        db.list_deleted_agents()?
    } else if p.archived == Some(true) {
        db.list_archived_agents()?
    } else {
        db.list_agents()?
    };
    Ok(AgentsListResult {
        agents: agents.into_iter().map(agent_config::mask_agent).collect(),
    })
}

fn agents_get(state: &AppState, p: AgentsGetParams) -> Outcome<AgentResult> {
    let agent = state.store.company(&p.company_id)?.get_agent(&p.agent_id)?;
    Ok(AgentResult {
        agent: agent_config::mask_agent(agent),
    })
}

fn agents_create(state: &AppState, p: AgentsCreateParams) -> Outcome<AgentResult> {
    let db = state.store.company(&p.company_id)?;
    let adapter_config = prepare_adapter_config(
        p.adapter,
        None,
        &p.adapter_config.unwrap_or_else(|| json!({})),
    )?;
    check_heartbeat(p.heartbeat_interval_s)?;
    if let Some(boss) = &p.reports_to {
        check_boss(&db, None, boss)?;
    }
    let name = required(&p.name, "name")?;
    let title = check_agent_title(&p.title)?;
    let independent = p.independent == Some(true);
    if independent && p.reports_to.is_some() {
        return Err(RpcError::invalid(format!(
            "{name} has a manager. Move it to report to you before it works on its own."
        ))
        .into());
    }
    let (project_ids, default_project_id) = normalize_agent_projects(
        p.project_ids.clone(),
        p.default_project_id.map(Some),
        &[],
        None,
    )
    .map_err(Failure::from)?;
    let new = NewAgent {
        name,
        title: title.clone(),
        reports_to: p.reports_to,
        adapter: p.adapter,
        adapter_config,
        trust: p.trust.unwrap_or(AgentTrust::Trusted),
        heartbeat_interval_s: p.heartbeat_interval_s,
        instructions: p.instructions.unwrap_or_default(),
        independent,
        paused: p.paused == Some(true),
        project_ids,
        default_project_id,
        fallback_chain: Vec::new(),
        fallback_mode: None,
        workspace_mode: None,
        full_subagent_control: p.full_subagent_control,
    };
    let agent = if p.introduce == Some(true) {
        let (intro_title, description) = if independent {
            (
                format!("Meet {}", new.name),
                intro_task_description_on_its_own(&title),
            )
        } else {
            (
                zerohead_engine::hiring::INTRO_TASK_TITLE.to_owned(),
                zerohead_engine::hiring::intro_task_description(&title),
            )
        };
        let (agent, task) = db.create_agent_with_introduction(new, &intro_title, &description)?;
        state.engine.publish(
            &p.company_id,
            Event::AgentCreated {
                agent: agent.clone(),
            },
        );
        state
            .engine
            .publish(&p.company_id, Event::TaskCreated { task });
        agent
    } else {
        let agent = db.create_agent(new)?;
        announce_agent(state, &p.company_id, &db, &agent, true)?;
        agent
    };
    Ok(AgentResult {
        agent: agent_config::mask_agent(agent),
    })
}

fn agents_update(state: &AppState, p: AgentsUpdateParams) -> Outcome<AgentResult> {
    if let Some(status) = p.status
        && p.name.is_none()
        && p.title.is_none()
        && p.reports_to.is_none()
        && p.adapter.is_none()
        && p.adapter_config.is_none()
        && p.trust.is_none()
        && p.heartbeat_interval_s.is_none()
        && p.instructions.is_none()
        && p.independent.is_none()
        && p.can_edit_own_instructions.is_none()
        && p.use_all_connectors.is_none()
        && p.team_id.is_none()
        && p.fallback_chain.is_none()
        && p.fallback_mode.is_none()
        && p.workspace_mode.is_none()
        && p.project_ids.is_none()
        && p.default_project_id.is_none()
        && p.full_subagent_control.is_none()
    {
        let agent = state
            .engine
            .set_agent_status(&p.company_id, &p.agent_id, status)?;
        return Ok(AgentResult { agent });
    }
    let db = state.store.company(&p.company_id)?;
    // An archived agent is only restored (`agents.restore`); a deleted one is not found.
    let mut agent = db.get_working_agent(&p.agent_id)?;
    if let Some(name) = &p.name {
        agent.name = required(name, "name")?;
    }
    if let Some(title) = &p.title {
        agent.title = check_agent_title(title)?;
    }
    // Its team as it will be after this call (`plan/22`).
    let team_after = match &p.team_id {
        Some(team) => team.clone(),
        None => agent.team_id.clone(),
    };
    if let Some(reports_to) = p.reports_to {
        if let Some(team_id) = &team_after {
            return Err(in_team_refusal(&db, &agent, team_id)?.into());
        }
        if let Some(boss) = &reports_to {
            check_boss(&db, Some(&agent.id), boss)?;
        }
        agent.reports_to = reports_to;
    }
    if let Some(config) = agent_config::for_update(
        agent.adapter,
        &agent.adapter_config,
        p.adapter,
        p.adapter_config.as_ref(),
    )
    .map_err(RpcError::invalid)?
    {
        agent.adapter_config = config;
    }
    if let Some(adapter) = p.adapter {
        agent.adapter = adapter;
    }
    if let Some(status) = p.status {
        agent.status = status;
    }
    if let Some(trust) = p.trust {
        agent.trust = trust;
    }
    if let Some(heartbeat_interval_s) = p.heartbeat_interval_s {
        check_heartbeat(heartbeat_interval_s)?;
        agent.heartbeat_interval_s = heartbeat_interval_s;
    }
    if let Some(instructions) = p.instructions
        && instructions != agent.instructions
    {
        agent.instructions = instructions;
        agent.instructions_author = Some(Actor::User);
        agent.instructions_updated_at = Some(now_ms());
    }
    if let Some(own) = p.can_edit_own_instructions {
        agent.can_edit_own_instructions = own;
    }
    if let Some(use_all) = p.use_all_connectors {
        agent.use_all_connectors = use_all;
    }
    if let Some(chain) = &p.fallback_chain {
        agent.fallback_chain = state
            .engine
            .validate_fallback_chain(Some((agent.adapter, &agent.adapter_config)), chain)?;
    }
    if let Some(mode) = p.fallback_mode {
        agent.fallback_mode = mode;
    }
    if let Some(ws_mode) = p.workspace_mode {
        agent.workspace_mode = ws_mode;
    }
    if let Some(full_control) = p.full_subagent_control {
        agent.full_subagent_control = full_control;
    }
    if p.project_ids.is_some() || p.default_project_id.is_some() {
        let (project_ids, default_project_id) = normalize_agent_projects(
            p.project_ids.clone(),
            p.default_project_id,
            &agent.project_ids,
            agent.default_project_id.as_ref(),
        )
        .map_err(Failure::from)?;
        agent.project_ids = project_ids;
        agent.default_project_id = default_project_id;
    }
    let turning_on = p.independent == Some(true) && !agent.independent;
    if let Some(independent) = p.independent {
        agent.independent = independent;
    }
    if agent.independent && team_after.is_some() {
        return Err(RpcError::invalid(format!(
            "{} works on its own, so it is in no team.",
            agent.name
        ))
        .into());
    }
    if team_after.is_none() {
        check_on_its_own(&db, &agent, turning_on)?;
    }
    let (agent, others) = db.save_agent_and_team(&agent, p.team_id.as_ref().map(Option::as_ref))?;
    log(&db, "agent.updated", "agent", agent.id.as_str())?;
    let agent = state
        .engine
        .announce_agent_updated(&p.company_id, agent, others);
    Ok(AgentResult { agent })
}

/// "Bo is in Design, so it reports to Cora. Take it out of Design to choose its manager."
fn in_team_refusal(db: &CompanyDb, agent: &Agent, team_id: &TeamId) -> Outcome<RpcError> {
    let team = db.get_team(team_id)?;
    let boss = match &agent.team_id {
        Some(current) if current == team_id => match &agent.reports_to {
            Some(boss) => db.get_agent(boss)?.name,
            None => "you".to_owned(),
        },
        _ => "the agent above it".to_owned(),
    };
    Ok(RpcError::invalid(format!(
        "{} is in {}, so it reports to {boss}. Take it out of {} to choose its manager.",
        agent.name, team.name, team.name
    )))
}

// Teams (`plan/22`)

fn teams_list(state: &AppState, p: TeamsListParams) -> Outcome<TeamsListResult> {
    let teams = state.store.company(&p.company_id)?.list_teams()?;
    Ok(TeamsListResult { teams })
}

fn teams_create(state: &AppState, p: TeamsCreateParams) -> Outcome<TeamResult> {
    let team = state
        .engine
        .create_team(&p.company_id, None, &p.name, p.place.as_ref())?;
    Ok(TeamResult { team })
}

fn teams_update(state: &AppState, p: TeamsUpdateParams) -> Outcome<TeamResult> {
    let team = state.engine.update_team(
        &p.company_id,
        None,
        &p.team_id,
        p.name.as_deref(),
        p.place.as_ref(),
    )?;
    Ok(TeamResult { team })
}

fn teams_delete(state: &AppState, p: TeamParams) -> Outcome<Empty> {
    state.engine.delete_team(&p.company_id, None, &p.team_id)?;
    Ok(Empty {})
}

fn agents_run_now(state: &AppState, p: AgentsRunNowParams) -> Outcome<Empty> {
    state
        .engine
        .run_now(&p.company_id, &p.agent_id, p.task_id.as_ref())?;
    Ok(Empty {})
}

fn agents_archive(state: &AppState, p: AgentsGetParams) -> Outcome<AgentResult> {
    let agent = state.engine.archive_agent(&p.company_id, &p.agent_id)?;
    Ok(AgentResult {
        agent: agent_config::mask_agent(agent),
    })
}

fn agents_restore(state: &AppState, p: AgentsGetParams) -> Outcome<AgentResult> {
    let agent = state.engine.restore_agent(&p.company_id, &p.agent_id)?;
    Ok(AgentResult {
        agent: agent_config::mask_agent(agent),
    })
}

fn agents_delete(state: &AppState, p: AgentsGetParams) -> Outcome<Empty> {
    state.engine.delete_agent(&p.company_id, &p.agent_id)?;
    Ok(Empty {})
}

// Agent harnesses

fn harnesses_list(state: &AppState) -> Outcome<HarnessesResult> {
    Ok(HarnessesResult {
        harnesses: state.harnesses.list()?,
    })
}

// `harness.check` and `harness.connect` run a program for a moment, so they are answered on a
// task of their own (`ws.rs`), like `connectors.test`, and are not dispatched here.

fn harness_disconnect(state: &AppState, p: HarnessParams) -> Outcome<HarnessResult> {
    let (harness, notice) = state.harnesses.disconnect(p.harness)?;
    state.engine.publish(
        &CompanyId::from(""),
        Event::HarnessModelsUpdated { harness: p.harness },
    );
    Ok(HarnessResult { harness, notice })
}

fn harness_install(state: &AppState, p: HarnessInstallParams) -> Outcome<HarnessResult> {
    Ok(HarnessResult {
        harness: state
            .harnesses
            .start_install(p.harness, p.confirm.as_deref())?,
        notice: None,
    })
}

fn harness_waiting(state: &AppState, p: HarnessWaitingParams) -> Outcome<HarnessWaitingResult> {
    Ok(HarnessWaitingResult {
        agents: state.harnesses.waiting(&p.company_id)?,
    })
}

// Routines (`plan/20`): company data, so a remote session reads and changes them too.

fn routines_list(state: &AppState, p: RoutinesListParams) -> Outcome<RoutinesListResult> {
    Ok(RoutinesListResult {
        routines: state
            .engine
            .list_routines(&p.company_id, p.agent_id.as_ref())?,
    })
}

fn routines_create(state: &AppState, p: RoutinesCreateParams) -> Outcome<RoutineResult> {
    Ok(RoutineResult {
        routine: state.engine.create_routine(p, now_ms())?,
    })
}

fn routines_update(state: &AppState, p: RoutinesUpdateParams) -> Outcome<RoutineResult> {
    Ok(RoutineResult {
        routine: state.engine.update_routine(p, now_ms())?,
    })
}

fn routines_pause(state: &AppState, p: RoutineParams) -> Outcome<RoutineResult> {
    Ok(RoutineResult {
        routine: state
            .engine
            .pause_routine(&p.company_id, &p.routine_id, now_ms())?,
    })
}

fn routines_resume(state: &AppState, p: RoutineParams) -> Outcome<RoutineResult> {
    Ok(RoutineResult {
        routine: state
            .engine
            .resume_routine(&p.company_id, &p.routine_id, now_ms())?,
    })
}

fn routines_delete(state: &AppState, p: RoutineParams) -> Outcome<Empty> {
    state
        .engine
        .delete_routine(&p.company_id, &p.routine_id, now_ms())?;
    Ok(Empty {})
}

fn routines_run_now(state: &AppState, p: RoutineParams) -> Outcome<RoutineRunNowResult> {
    let (routine, task) = state
        .engine
        .run_routine_now(&p.company_id, &p.routine_id, now_ms())?;
    Ok(RoutineRunNowResult { routine, task })
}

// Tasks

fn tasks_list(state: &AppState, p: TasksListParams) -> Outcome<TasksListResult> {
    let filter = TaskFilter {
        status: p.status,
        assignee_agent_id: p.assignee_agent_id,
        project_id: p.project_id,
        routine_id: p.routine_id,
        kind: p.kind,
        include_chat: p.include_chat.unwrap_or(false),
    };
    Ok(TasksListResult {
        tasks: state.store.company(&p.company_id)?.list_tasks(&filter)?,
    })
}

// Personal Assistants (API level 33)

fn assistants_list_threads(
    state: &AppState,
    p: AssistantsListThreadsParams,
) -> Outcome<AssistantsListThreadsResult> {
    let db = state.store.company(&p.company_id)?;
    let threads = db.list_chat_threads(p.agent_id.as_ref(), p.include_archived == Some(true))?;
    Ok(AssistantsListThreadsResult { threads })
}

enum CommentSlash {
    Send(Option<SlashInvocation>),
    ControlNotice { notice: String },
}

fn reject_native_passthrough(inv: Option<SlashInvocation>) -> Outcome<Option<SlashInvocation>> {
    if let Some(ref i) = inv
        && i.kind == zerohead_core::SlashKind::HarnessCommand
        && i.execution_mode == zerohead_core::SlashExecutionMode::NativePassthrough
    {
        return Err(RpcError::invalid(
            "Native harness slash commands are only supported in Standalone Chat.",
        )
        .into());
    }
    Ok(inv)
}

fn resolve_comment_slash(
    state: &AppState,
    surface: SlashSurface,
    company_id: &CompanyId,
    task_id: Option<&TaskId>,
    agent_id: Option<&AgentId>,
    text: &str,
    remote: bool,
) -> Outcome<CommentSlash> {
    if !text.starts_with('/') {
        return Ok(CommentSlash::Send(None));
    }
    let res = crate::slash::execute_sync(
        state,
        SlashExecuteParams {
            surface,
            input: text.to_owned(),
            company_id: Some(company_id.clone()),
            agent_id: agent_id.cloned(),
            task_id: task_id.cloned(),
            chat_id: None,
            confirm_agent_update: None,
        },
        remote,
    )?;
    match res.outcome {
        SlashOutcome::DispatchReady { invocation, .. } => {
            Ok(CommentSlash::Send(reject_native_passthrough(invocation)?))
        }
        SlashOutcome::ControlNotice { notice, .. } => Ok(CommentSlash::ControlNotice { notice }),
        SlashOutcome::ConfirmRequired { summary, .. } => Err(RpcError::conflict(summary).into()),
    }
}

fn assistants_create_thread(
    state: &AppState,
    p: AssistantsCreateThreadParams,
    remote: bool,
) -> Outcome<AssistantsCreateThreadResult> {
    if p.message.trim().is_empty() {
        return Err(RpcError::invalid("message cannot be empty").into());
    }
    let invocation = if p.message.starts_with('/') {
        let res = crate::slash::execute_sync_for_creation(
            state,
            SlashExecuteParams {
                surface: SlashSurface::Assistants,
                input: p.message.clone(),
                company_id: Some(p.company_id.clone()),
                agent_id: Some(p.agent_id.clone()),
                task_id: None,
                chat_id: None,
                confirm_agent_update: None,
            },
            remote,
        )?;
        match res.outcome {
            SlashOutcome::DispatchReady { invocation, .. } => {
                reject_native_passthrough(invocation)?
            }
            SlashOutcome::ControlNotice { .. } | SlashOutcome::ConfirmRequired { .. } => {
                return Err(RpcError::invalid(
                    "Use slash.execute or an existing thread to run control commands.",
                )
                .into());
            }
        }
    } else {
        None
    };
    let title = p.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let db = state.store.company(&p.company_id)?;
    let (thread, comment) =
        db.create_chat_thread_with_invocation(&p.agent_id, &p.message, title, invocation.as_ref())?;
    state.engine.publish(
        &p.company_id,
        Event::TaskCreated {
            task: thread.clone(),
        },
    );
    state.engine.publish(
        &p.company_id,
        Event::CommentCreated {
            comment: comment.clone(),
        },
    );
    Ok(AssistantsCreateThreadResult { thread, comment })
}

fn assistants_send_message(
    state: &AppState,
    p: AssistantsSendMessageParams,
    remote: bool,
) -> Outcome<AssistantsSendMessageResult> {
    if p.body.trim().is_empty() {
        return Err(RpcError::invalid("body cannot be empty").into());
    }
    let invocation = match resolve_comment_slash(
        state,
        SlashSurface::Assistants,
        &p.company_id,
        Some(&p.thread_id),
        None,
        &p.body,
        remote,
    )? {
        CommentSlash::Send(inv) => inv,
        CommentSlash::ControlNotice { notice } => {
            let comment =
                state
                    .engine
                    .add_comment(&p.company_id, &Actor::System, &p.thread_id, &notice)?;
            return Ok(AssistantsSendMessageResult { comment });
        }
    };
    let db = state.store.company(&p.company_id)?;
    let (thread, comment) =
        db.send_chat_message_with_invocation(&p.thread_id, &p.body, invocation.as_ref())?;
    state
        .engine
        .publish(&p.company_id, Event::TaskUpdated { task: thread });
    state.engine.publish(
        &p.company_id,
        Event::CommentCreated {
            comment: comment.clone(),
        },
    );
    Ok(AssistantsSendMessageResult { comment })
}

fn assistants_update_thread(
    state: &AppState,
    p: AssistantsUpdateThreadParams,
) -> Outcome<AssistantsUpdateThreadResult> {
    let title = match p.title.as_deref() {
        Some(raw) => Some(required(raw, "title")?),
        None => None,
    };
    let db = state.store.company(&p.company_id)?;
    let (_before, thread) = db.update_chat_thread(&p.thread_id, title.as_deref(), p.archived)?;
    state.engine.publish(
        &p.company_id,
        Event::TaskUpdated {
            task: thread.clone(),
        },
    );
    Ok(AssistantsUpdateThreadResult { thread })
}

fn assistants_promote_to_task(
    state: &AppState,
    p: AssistantsPromoteToTaskParams,
) -> Outcome<TaskResult> {
    let title = required(&p.title, "title")?;
    let db = state.store.company(&p.company_id)?;
    if let Some(project_id) = &p.project_id {
        db.get_project(project_id)?;
    }
    if let Some(assignee) = &p.assignee_agent_id {
        db.get_working_agent(assignee)?;
    }
    let new = NewTask {
        title,
        description: p.description.unwrap_or_default(),
        status: TaskStatus::Todo,
        kind: TaskKind::Work,
        priority: p.priority.unwrap_or(TaskPriority::Medium),
        project_id: p.project_id.clone(),
        inherit_default_project: p.project_id.is_none(),
        assignee_agent_id: p.assignee_agent_id,
        assignee_team_id: p.assignee_team_id,
        parent_task_id: None,
        created_by: Actor::User,
        blocked_by: Vec::new(),
        workspace_mode: None,
        model_override: None,
        effort_override: None,
        model_override_set_by: None,
        invoked_skill_path: None,
        invocation: None,
    };
    let task = db.promote_chat_to_task(&p.thread_id, new)?;
    state
        .engine
        .publish(&p.company_id, Event::TaskCreated { task: task.clone() });
    Ok(TaskResult { task })
}

fn tasks_get(state: &AppState, p: TasksGetParams) -> Outcome<TaskResult> {
    Ok(TaskResult {
        task: state.store.company(&p.company_id)?.get_task(&p.task_id)?,
    })
}

fn tasks_create(state: &AppState, p: TasksCreateParams, remote: bool) -> Outcome<TaskResult> {
    if p.kind == Some(TaskKind::Chat) {
        return Err(
            RpcError::invalid("Use assistants.create_thread to start a chat thread.").into(),
        );
    }
    let title = p.title.trim().to_owned();
    let (invoked_skill_path, invocation) = if title.starts_with('/') {
        let res = crate::slash::execute_sync_for_creation(
            state,
            SlashExecuteParams {
                surface: SlashSurface::Tasks,
                input: title.clone(),
                company_id: Some(p.company_id.clone()),
                agent_id: p.assignee_agent_id.clone(),
                task_id: None,
                chat_id: None,
                confirm_agent_update: None,
            },
            remote,
        )?;
        match res.outcome {
            SlashOutcome::DispatchReady { invocation, .. } => {
                match reject_native_passthrough(invocation)? {
                    Some(inv) => (inv.skill_path.clone(), Some(inv)),
                    None => (None, None),
                }
            }
            SlashOutcome::ControlNotice { .. } | SlashOutcome::ConfirmRequired { .. } => {
                return Err(RpcError::invalid(
                    "Use slash.execute or a task comment to run control commands.",
                )
                .into());
            }
        }
    } else {
        (None, None)
    };
    let new = NewTask {
        title,
        description: p.description.unwrap_or_default(),
        status: p.status.unwrap_or(TaskStatus::Todo),
        kind: p.kind.unwrap_or(TaskKind::Work),
        priority: p.priority.unwrap_or(TaskPriority::Medium),
        project_id: p.project_id.clone().flatten(),
        inherit_default_project: p.project_id.is_none(),
        assignee_agent_id: p.assignee_agent_id,
        assignee_team_id: p.assignee_team_id,
        parent_task_id: p.parent_task_id,
        created_by: Actor::User,
        blocked_by: p.blocked_by.unwrap_or_default(),
        workspace_mode: p.workspace_mode,
        model_override: p.model_override.clone(),
        effort_override: p.effort_override.clone(),
        model_override_set_by: (p.model_override.is_some() || p.effort_override.is_some())
            .then_some(Actor::User),
        invoked_skill_path,
        invocation,
    };
    let staged =
        crate::attachments::StagedUploads::prepare(state, &p.company_id, p.staged_upload_ids)?;
    let task = state
        .engine
        .create_task_with_uploads(&p.company_id, new, &staged.uploads)?;
    staged.commit();
    Ok(TaskResult { task })
}

fn tasks_update(state: &AppState, p: TasksUpdateParams) -> Outcome<TaskResult> {
    let patch = TaskPatch {
        title: p.title.map(|title| title.trim().to_owned()),
        description: p.description,
        status: p.status,
        priority: p.priority,
        project_id: p.project_id,
        assignee_agent_id: p.assignee_agent_id,
        assignee_team_id: p.assignee_team_id,
        parent_task_id: p.parent_task_id,
        blocked_by: p.blocked_by,
        workspace_mode: p.workspace_mode,
        model_override: p.model_override,
        effort_override: p.effort_override,
        include_subtasks: p.include_subtasks,
    };
    let task = state
        .engine
        .update_task(&p.company_id, &Actor::User, &p.task_id, patch)?;
    Ok(TaskResult { task })
}

fn tasks_comment(state: &AppState, p: TasksCommentParams, remote: bool) -> Outcome<CommentResult> {
    let invocation = if p.body.starts_with('/') {
        let task = state.store.company(&p.company_id)?.get_task(&p.task_id)?;
        let surface = if task.kind == TaskKind::Chat {
            SlashSurface::Assistants
        } else {
            SlashSurface::Tasks
        };
        match resolve_comment_slash(
            state,
            surface,
            &p.company_id,
            Some(&p.task_id),
            None,
            &p.body,
            remote,
        )? {
            CommentSlash::Send(inv) => inv,
            CommentSlash::ControlNotice { notice } => {
                let comment =
                    state
                        .engine
                        .add_comment(&p.company_id, &Actor::System, &p.task_id, &notice)?;
                return Ok(CommentResult { comment });
            }
        }
    } else {
        None
    };
    let staged =
        crate::attachments::StagedUploads::prepare(state, &p.company_id, p.staged_upload_ids)?;
    let comment = state.engine.add_comment_with_uploads_and_invocation(
        &p.company_id,
        &Actor::User,
        &p.task_id,
        &p.body,
        &staged.uploads,
        invocation.as_ref(),
    )?;
    staged.commit();
    Ok(CommentResult { comment })
}

fn tasks_comments(state: &AppState, p: TasksCommentsParams) -> Outcome<TasksCommentsResult> {
    let db = state.store.company(&p.company_id)?;
    db.get_task(&p.task_id)?;
    Ok(TasksCommentsResult {
        comments: db.list_comments(&p.task_id)?,
    })
}

// Runs

fn runs_list(state: &AppState, p: RunsListParams) -> Outcome<RunsListResult> {
    let filter = RunFilter {
        agent_id: p.agent_id,
        task_id: p.task_id,
        unseen_failed: p.unseen_failed.unwrap_or(false),
        status: None,
    };
    Ok(RunsListResult {
        runs: state
            .store
            .company(&p.company_id)?
            .list_runs(&filter, limit(p.limit))?,
    })
}

fn runs_get(state: &AppState, p: RunsGetParams) -> Outcome<RunResult> {
    Ok(RunResult {
        run: state.store.company(&p.company_id)?.get_run(&p.run_id)?,
    })
}

fn runs_log(state: &AppState, p: RunsLogParams) -> Outcome<RunsLogResult> {
    let after_seq = p.after_seq.unwrap_or(0);
    Ok(RunsLogResult {
        entries: state
            .engine
            .read_run_log(&p.company_id, &p.run_id, after_seq)?,
    })
}

fn runs_cancel(state: &AppState, p: RunsCancelParams) -> Outcome<Empty> {
    state.engine.cancel_run(&p.company_id, &p.run_id)?;
    Ok(Empty {})
}

/// The owner opened a finished run. Only records that; it starts and wakes nothing.
fn runs_mark_seen(state: &AppState, p: RunsMarkSeenParams) -> Outcome<RunResult> {
    let (run, changed) = state
        .store
        .company(&p.company_id)?
        .mark_run_seen(&p.run_id)?;
    if changed {
        state
            .engine
            .publish(&p.company_id, Event::RunUpdated { run: run.clone() });
    }
    Ok(RunResult { run })
}

// Activity

fn activity_list(state: &AppState, p: ActivityListParams) -> Outcome<ActivityListResult> {
    Ok(ActivityListResult {
        activity: state
            .store
            .company(&p.company_id)?
            .list_activity(limit(p.limit))?,
    })
}

// Memory

/// Whose memory a `memory.*` call is about: the company's, or with `agent_id` that agent's own.
/// The agent must be of this company (`not_found`), and work on its own or already have a
/// memory of its own (`invalid`); a refused call makes none.
fn memory_scope(
    state: &AppState,
    company_id: &CompanyId,
    agent_id: Option<&AgentId>,
    access: Access,
) -> Outcome<MemoryScope> {
    let Some(agent_id) = agent_id else {
        return Ok(MemoryScope::Company);
    };
    let agent = state.store.company(company_id)?.get_agent(agent_id)?;
    // A deleted agent's memory went with its folder (`plan/12` §5). An archived one's is kept
    // for the owner to read, and nothing writes to it until it is restored.
    if agent.deleted_at.is_some() {
        return Err(StoreError::NotFound(format!("agent {agent_id}")).into());
    }
    if access == Access::Write && agent.archived_at.is_some() {
        return Err(
            StoreError::Conflict(format!("{} is archived. Restore it first.", agent.name)).into(),
        );
    }
    if !agent.independent && !state.engine.has_agent_memory(company_id, &agent.id) {
        return Err(RpcError::invalid(format!(
            "{} does not work on its own and has no memory of its own",
            agent.name
        ))
        .into());
    }
    Ok(MemoryScope::Agent(agent.id))
}

/// Whether a `memory.*` call only reads or also changes the memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

pub(crate) fn open_memory(
    state: &AppState,
    company_id: &CompanyId,
    agent_id: Option<&AgentId>,
    access: Access,
) -> Outcome<(std::sync::Arc<zerohead_memory::MemoryRepo>, MemoryScope)> {
    let scope = memory_scope(state, company_id, agent_id, access)?;
    let company_dir = state.store.company_dir(company_id);
    let repo_path = match &scope {
        MemoryScope::Company => company_dir.join("memory"),
        MemoryScope::Agent(id) => {
            zerohead_engine::memory::agent_memory_dir(&company_dir, id).join("memory")
        }
    };
    let repo = state
        .engine
        .memory_in(company_id, &scope)
        .map_err(|error| match error {
            EngineError::Memory(error) => Failure(map_memory_error(error, Some(&repo_path))),
            other => Failure::from(other),
        })?;
    Ok((repo, scope))
}

/// The activity details of an owner's memory change, naming the agent when it is in its own
/// memory.
pub(crate) fn memory_details(change_id: &str, scope: &MemoryScope) -> Value {
    match scope.agent_id() {
        Some(agent_id) => json!({"change_id": change_id, "agent_id": agent_id}),
        None => json!({"change_id": change_id}),
    }
}

pub(crate) fn memory_err(
    repo: &zerohead_memory::MemoryRepo,
) -> impl FnOnce(MemoryError) -> Failure + '_ {
    move |error| Failure(map_memory_error(error, Some(repo.repo_path())))
}

/// Records an owner action in the activity log. The memory change has already happened by now,
/// so a log failure is logged on the server and never turned into a failed answer.
pub(crate) fn log_memory_activity(
    db: &zerohead_store::CompanyDb,
    actor: &Actor,
    action: &str,
    entity_type: &str,
    entity_id: &str,
    details: serde_json::Value,
) {
    if let Err(error) = db.add_activity(actor, action, entity_type, entity_id, details) {
        tracing::error!(%error, action, "memory change succeeded but the activity log write failed");
    }
}

pub(crate) fn memory_message(requested: Option<&str>, fallback: String) -> String {
    match requested {
        Some(message) if !message.trim().is_empty() => message.trim().to_owned(),
        _ => fallback,
    }
}

fn memory_list(state: &AppState, p: MemoryListParams) -> Outcome<MemoryListResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let pages = repo
        .list(p.folder.as_deref())
        .map_err(memory_err(&repo))?
        .into_iter()
        .map(to_core_page_info)
        .collect();
    Ok(MemoryListResult { pages })
}

fn memory_read(state: &AppState, p: MemoryReadParams) -> Outcome<MemoryPageResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let page = to_core_page(repo.read(&p.path).map_err(memory_err(&repo))?);
    Ok(MemoryPageResult { page })
}

fn memory_write(state: &AppState, p: MemoryWriteParams) -> Outcome<MemoryWriteResult> {
    if zerohead_memory::is_skill_path(&p.path) {
        zerohead_memory::validate_skill_document(&p.content).map_err(RpcError::invalid)?;
    }
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let message = memory_message(p.message.as_deref(), format!("Update {}", p.path));
    let written = repo
        .write_checked(
            &p.path,
            &p.content,
            &author_for_user(),
            &message,
            p.base_revision.as_deref(),
        )
        .map_err(memory_err(&repo))?;
    let change = to_core_change(written.change);
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "memory.written",
            "memory",
            &p.path,
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    Ok(MemoryWriteResult {
        change,
        revision: written.revision,
    })
}

fn memory_delete(state: &AppState, p: MemoryDeleteParams) -> Outcome<MemoryChangeResult> {
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let message = memory_message(p.message.as_deref(), format!("Delete {}", p.path));
    let change = to_core_change(
        repo.delete_checked(
            &p.path,
            &author_for_user(),
            &message,
            p.base_revision.as_deref(),
        )
        .map_err(memory_err(&repo))?,
    );
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "memory.deleted",
            "memory",
            &p.path,
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    Ok(MemoryChangeResult { change })
}

fn memory_search(state: &AppState, p: MemorySearchParams) -> Outcome<MemorySearchResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let hits = repo
        .search(&p.query, limit(p.limit) as usize)
        .map_err(memory_err(&repo))?
        .into_iter()
        .map(to_core_search_hit)
        .collect();
    Ok(MemorySearchResult { hits })
}

fn memory_changes(state: &AppState, p: MemoryChangesParams) -> Outcome<MemoryChangesResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let page_size = limit(p.limit) as usize;
    let mut changes: Vec<_> = repo
        .changes_for_path(page_size + 1, p.before.as_deref(), p.path.as_deref())
        .map_err(memory_err(&repo))?
        .into_iter()
        .map(to_core_change)
        .collect();
    let next_before = if changes.len() > page_size {
        changes.truncate(page_size);
        changes.last().map(|change| change.id.clone())
    } else {
        None
    };
    Ok(MemoryChangesResult {
        changes,
        next_before,
    })
}

fn memory_change_diff(
    state: &AppState,
    p: MemoryChangeDiffParams,
) -> Outcome<MemoryChangeDiffResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let diff = repo.change_diff(&p.change_id).map_err(memory_err(&repo))?;
    Ok(MemoryChangeDiffResult {
        change_id: p.change_id,
        diff,
    })
}

fn memory_undo(state: &AppState, p: MemoryUndoParams) -> Outcome<MemoryChangeResult> {
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let change = to_core_change(
        repo.undo(&p.change_id, &author_for_user())
            .map_err(memory_err(&repo))?,
    );
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "memory.undone",
            "memory",
            &p.change_id,
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    Ok(MemoryChangeResult { change })
}

fn memory_proposals(state: &AppState, p: MemoryProposalsParams) -> Outcome<MemoryProposalsResult> {
    let (repo, _) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Read)?;
    let proposals = repo
        .proposals()
        .map_err(memory_err(&repo))?
        .into_iter()
        .map(to_core_proposal)
        .collect();
    Ok(MemoryProposalsResult { proposals })
}

fn memory_approve(state: &AppState, p: MemoryApproveParams) -> Outcome<MemoryChangeResult> {
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let change = to_core_change(
        repo.approve(&p.proposal_id, &author_for_user())
            .map_err(memory_err(&repo))?,
    );
    if change.changed {
        log_memory_activity(
            &db,
            &Actor::User,
            "memory.proposal_approved",
            "memory",
            &p.proposal_id,
            memory_details(&change.id, &scope),
        );
        state
            .engine
            .publish(&p.company_id, scope.changed(change.clone()));
    }
    if let Ok(Some(closed)) = db.close_skill_proposal_inbox_item(&p.proposal_id) {
        state.engine.publish(
            &p.company_id,
            Event::InboxUpdated {
                item: Box::new(closed),
            },
        );
    }
    state.engine.publish(
        &p.company_id,
        scope.proposal_resolved(p.proposal_id, MemoryProposalResolution::Approved),
    );
    Ok(MemoryChangeResult { change })
}

fn memory_reject(state: &AppState, p: MemoryRejectParams) -> Outcome<Empty> {
    let db = state.store.company(&p.company_id)?;
    let (repo, scope) = open_memory(state, &p.company_id, p.agent_id.as_ref(), Access::Write)?;
    let reason = p.reason.as_deref().unwrap_or("");
    repo.reject(&p.proposal_id, &author_for_user(), reason)
        .map_err(memory_err(&repo))?;
    if let Ok(Some(closed)) = db.close_skill_proposal_inbox_item(&p.proposal_id) {
        state.engine.publish(
            &p.company_id,
            Event::InboxUpdated {
                item: Box::new(closed),
            },
        );
    }
    log_memory_activity(
        &db,
        &Actor::User,
        "memory.proposal_rejected",
        "memory",
        &p.proposal_id,
        match scope.agent_id() {
            Some(agent_id) => json!({"reason": reason, "agent_id": agent_id}),
            None => json!({"reason": reason}),
        },
    );
    state.engine.publish(
        &p.company_id,
        scope.proposal_resolved(p.proposal_id, MemoryProposalResolution::Rejected),
    );
    Ok(Empty {})
}

fn inbox_list(state: &AppState, p: InboxListParams) -> Outcome<InboxListResult> {
    let db = state.store.company(&p.company_id)?;
    let _ = db.prune_old_inbox_items(now_ms());
    Ok(db.list_inbox_items(p.include_earlier.unwrap_or(true), now_ms())?)
}

fn inbox_mark_read(state: &AppState, p: InboxMarkReadParams) -> Outcome<InboxMarkReadResult> {
    let db = state.store.company(&p.company_id)?;
    let (items, runs) = db.mark_inbox_read(
        p.item_id.as_ref(),
        p.task_id.as_ref(),
        p.run_id.as_ref(),
        now_ms(),
    )?;
    for item in &items {
        state.engine.publish(
            &p.company_id,
            Event::InboxUpdated {
                item: Box::new(item.clone()),
            },
        );
    }
    for run in runs {
        state
            .engine
            .publish(&p.company_id, Event::RunUpdated { run });
    }
    Ok(InboxMarkReadResult { items })
}

fn inbox_mark_all_read(
    state: &AppState,
    p: InboxMarkAllReadParams,
) -> Outcome<InboxMarkAllReadResult> {
    let db = state.store.company(&p.company_id)?;
    let now = now_ms();
    let (marked, runs) = db.mark_all_inbox_read(now)?;
    if marked > 0 {
        state
            .engine
            .publish(&p.company_id, Event::InboxBulkRead { read_at: now });
    }
    for run in runs {
        state
            .engine
            .publish(&p.company_id, Event::RunUpdated { run });
    }
    Ok(InboxMarkAllReadResult { marked })
}

fn inbox_answer(state: &AppState, p: InboxAnswerParams) -> Outcome<InboxAnswerResult> {
    let db = state.store.company(&p.company_id)?;
    let answered =
        db.answer_inbox_item(&p.item_id, p.choice.as_deref(), p.body.as_deref(), now_ms())?;
    state.engine.publish(
        &p.company_id,
        Event::InboxUpdated {
            item: Box::new(answered.item.clone()),
        },
    );
    if let Some(comment) = &answered.comment {
        state.engine.publish(
            &p.company_id,
            Event::CommentCreated {
                comment: comment.clone(),
            },
        );
    }
    if let Some(task) = &answered.task {
        state
            .engine
            .publish(&p.company_id, Event::TaskUpdated { task: task.clone() });
    }
    Ok(answered)
}

// Fallback cooldowns (`plan/32`, API level 33)

fn fallback_cooldowns(state: &AppState) -> Outcome<zerohead_core::FallbackCooldownsResult> {
    let cooldowns = state.engine.list_adapter_cooldowns()?;
    Ok(zerohead_core::FallbackCooldownsResult { cooldowns })
}

fn fallback_clear_cooldown(
    state: &AppState,
    p: zerohead_core::FallbackClearCooldownParams,
) -> Outcome<zerohead_core::FallbackCooldownsResult> {
    let cooldowns = state
        .engine
        .clear_adapter_cooldown(p.adapter, p.model_key.as_deref())?;
    Ok(zerohead_core::FallbackCooldownsResult { cooldowns })
}

// Per-task Git worktrees & execution environments (`plan/34`, API level 39)

fn tasks_worktree_diff(
    state: &AppState,
    p: zerohead_core::TasksWorktreeDiffParams,
) -> Outcome<zerohead_core::TasksWorktreeDiffResult> {
    let diff = state.engine.worktree_diff(&p.company_id, &p.task_id)?;
    Ok(zerohead_core::TasksWorktreeDiffResult { diff })
}

fn tasks_worktree_file_diff(
    state: &AppState,
    p: zerohead_core::TasksWorktreeFileDiffParams,
) -> Outcome<zerohead_core::TasksWorktreeFileDiffResult> {
    Ok(state
        .engine
        .worktree_file_diff(&p.company_id, &p.task_id, &p.path)?)
}

fn tasks_worktree_merge(
    state: &AppState,
    p: zerohead_core::TasksWorktreeMergeParams,
) -> Outcome<zerohead_core::WorktreeMergeResult> {
    let strategy = p.strategy.unwrap_or_default();
    let cleanup = p.cleanup.unwrap_or(true);
    Ok(state.engine.worktree_merge(
        &p.company_id,
        &p.task_id,
        strategy,
        p.commit_message.as_deref(),
        cleanup,
    )?)
}

fn tasks_worktree_open_pr(
    state: &AppState,
    p: zerohead_core::TasksWorktreeOpenPrParams,
) -> Outcome<zerohead_core::TasksWorktreeOpenPrResult> {
    Ok(state.engine.worktree_open_pr(
        &p.company_id,
        &p.task_id,
        p.title.as_deref(),
        p.body.as_deref(),
        p.draft.unwrap_or(false),
    )?)
}

fn tasks_worktree_discard(
    state: &AppState,
    p: zerohead_core::TasksWorktreeDiscardParams,
) -> Outcome<zerohead_core::TasksWorktreeDiscardResult> {
    Ok(state
        .engine
        .worktree_discard(&p.company_id, &p.task_id, p.force)?)
}

fn environments_check(
    p: zerohead_core::EnvironmentsCheckParams,
) -> Outcome<zerohead_core::EnvironmentsCheckResult> {
    let driver = match zerohead_runner::env::driver_for(p.kind, p.config.as_ref()) {
        Ok(driver) => driver,
        Err(err) => {
            return Ok(zerohead_core::EnvironmentsCheckResult {
                ok: false,
                detail: err.to_string(),
            });
        }
    };
    let res = tokio::runtime::Handle::current().block_on(driver.check());
    match res {
        Ok(detail) => Ok(zerohead_core::EnvironmentsCheckResult { ok: true, detail }),
        Err(err) => Ok(zerohead_core::EnvironmentsCheckResult {
            ok: false,
            detail: err.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_limits_default_to_50_and_stop_at_500() {
        assert_eq!(limit(None), 50);
        assert_eq!(limit(Some(7)), 7);
        assert_eq!(limit(Some(0)), 1);
        assert_eq!(limit(Some(10_000)), 500);
    }

    #[test]
    fn memory_errors_map_to_expected_rpc_codes_and_git_message() {
        let missing_git = map_memory_error_with(MemoryError::GitUnavailable, |_| {
            panic!("GitUnavailable should not log as an unexpected internal error");
        });
        assert_eq!(missing_git.code, zerohead_core::ErrorCode::Internal);
        assert!(
            missing_git
                .message
                .to_lowercase()
                .contains("git is required"),
            "{}",
            missing_git.message
        );
        let invalid_path =
            map_memory_error_with(MemoryError::InvalidPath("../escape.md".into()), |_| {
                panic!("InvalidPath should not log as internal error");
            });
        assert_eq!(invalid_path.code, zerohead_core::ErrorCode::Invalid);
        assert!(invalid_path.message.contains("../escape.md"));

        assert_eq!(
            Failure::from(MemoryError::InvalidInput("bad".into()))
                .0
                .code,
            zerohead_core::ErrorCode::Invalid
        );
        assert_eq!(
            Failure::from(MemoryError::PageTooLarge).0.code,
            zerohead_core::ErrorCode::Invalid
        );
        assert_eq!(
            Failure::from(MemoryError::CannotUndo).0.code,
            zerohead_core::ErrorCode::Invalid
        );
        assert_eq!(
            Failure::from(MemoryError::NotFound("x".into())).0.code,
            zerohead_core::ErrorCode::NotFound
        );
        assert_eq!(
            Failure::from(MemoryError::ChangeNotFound("x".into()))
                .0
                .code,
            zerohead_core::ErrorCode::NotFound
        );
        assert_eq!(
            Failure::from(MemoryError::ProposalNotFound("x".into()))
                .0
                .code,
            zerohead_core::ErrorCode::NotFound
        );
        assert_eq!(
            Failure::from(MemoryError::Conflict).0.code,
            zerohead_core::ErrorCode::Conflict
        );
        assert_eq!(
            Failure::from(MemoryError::RevisionConflict).0.code,
            zerohead_core::ErrorCode::Conflict
        );

        // Internal failures (git, I/O, database, JSON) log full detail and redact the caller message.
        let mut logged = Vec::new();
        let git_err = map_memory_error_with(
            MemoryError::Git("stage paths: insufficient permission for /secret/path".into()),
            |detail| logged.push(detail.to_string()),
        );
        assert_eq!(git_err.code, zerohead_core::ErrorCode::Internal);
        assert_eq!(git_err.message, "memory is unavailable right now");
        assert!(!git_err.message.contains("/secret/path"));
        assert_eq!(logged.len(), 1);
        assert!(
            logged[0].contains("insufficient permission for /secret/path"),
            "full detail must reach server log: {:?}",
            logged
        );

        let mut io_logged = None;
        let io_err = map_memory_error_with(
            MemoryError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "permission denied on /var/lib/zerohead",
            )),
            |detail| io_logged = Some(detail.to_string()),
        );
        assert_eq!(io_err.code, zerohead_core::ErrorCode::Internal);
        assert_eq!(io_err.message, "memory is unavailable right now");
        assert!(io_logged.as_deref().unwrap().contains("/var/lib/zerohead"));
    }

    #[test]
    fn a_broken_memory_store_is_unavailable_and_logged_not_invalid_input() {
        let mut logged = None;
        let error = map_memory_error_with(
            MemoryError::Unavailable("memory root is a symlink".into()),
            |detail| logged = Some(detail.to_string()),
        );
        assert_eq!(error.code, zerohead_core::ErrorCode::Internal);
        assert_eq!(error.message, "memory is unavailable right now");
        assert!(logged.unwrap().contains("memory root is a symlink"));
    }

    #[tokio::test]
    async fn fallback_clear_cooldown_is_refused_for_remote_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::Server::start(crate::Config {
            home: dir.path().to_path_buf(),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            web_dir: None,
            allowed_hosts: Vec::new(),
            engine: zerohead_engine::EngineConfig::default(),
            push: None,
            connect_url: None,
            harness: crate::harness::HarnessOptions::default(),
            update: crate::update::UpdateOptions::default(),
            composio_cli: crate::ComposioCliOptions::default(),
        })
        .await
        .unwrap();
        let err = dispatch(
            &server.state,
            &DeviceId::from("remote-device"),
            "fallback.clear_cooldown",
            json!({"adapter": "claude_code"}),
            true,
        )
        .unwrap_err();
        assert_eq!(err.0.code, zerohead_core::ErrorCode::Conflict);
        assert!(
            err.0
                .message
                .contains("only be done on the computer itself"),
            "unexpected error: {}",
            err.0.message
        );
        server.shutdown().await;
    }

    async fn skill_test_server(dir: &Path) -> crate::Server {
        crate::Server::start(crate::Config {
            home: dir.to_path_buf(),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            web_dir: None,
            allowed_hosts: Vec::new(),
            engine: zerohead_engine::EngineConfig::default(),
            push: None,
            connect_url: None,
            harness: crate::harness::HarnessOptions {
                home: Some(dir.join("home")),
                ..Default::default()
            },
            update: crate::update::UpdateOptions::default(),
            composio_cli: crate::ComposioCliOptions::default(),
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn remote_commands_use_only_cached_names_and_hide_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let server = skill_test_server(dir.path()).await;
        let state = &server.state;
        let device = DeviceId::from("test-device");
        let remote = |method, params| dispatch(state, &device, method, params, true);
        let err = remote("harness.commands", json!({"refresh":true})).unwrap_err();
        assert_eq!(err.0.code, zerohead_core::ErrorCode::Conflict);
        assert!(!err.0.message.contains(dir.path().to_str().unwrap()));
        let harness = zerohead_core::AdapterKind::ClaudeCode;
        let mut events = state.install_events.subscribe();
        for _ in 0..2 {
            state.harnesses.observe_commands(
                harness,
                &["check".into(), "/tmp/secret".into()],
                &state.install_events,
            );
        }
        assert!(matches!(
            events.try_recv(),
            Ok(zerohead_core::InstallEvent::HarnessCommandsUpdated { .. })
        ));
        assert!(events.try_recv().is_err());
        let cached = remote("harness.commands", json!({"harness":"claude_code"}))
            .ok()
            .unwrap();
        assert!(cached.to_string().contains("check"));
        assert!(!cached.to_string().contains("secret"));

        let root = dir.path().join("home/.claude/commands");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("private-file.md");
        std::fs::write(&file, "command body").unwrap();
        assert!(
            dispatch(
                state,
                &device,
                "harness.commands",
                json!({"harness":"claude_code","refresh":true}),
                false
            )
            .is_ok()
        );
        std::fs::remove_file(file).unwrap();
        let chat = dispatch(
            state,
            &device,
            "companies.create",
            json!({"name":"Example"}),
            false,
        )
        .ok()
        .unwrap();
        let company = &chat["company"]["id"];
        let agent = dispatch(state,&device,"agents.create",json!({"company_id":company,"name":"Tester","title":"Tester","adapter":"claude_code","paused":true}),false).ok().unwrap();
        let err = remote("slash.execute",json!({"surface":"tasks","company_id":company,"agent_id":agent["agent"]["id"],"input":"/claude:private-file"})).unwrap_err();
        assert_eq!(err.0.code, zerohead_core::ErrorCode::Conflict);
        assert!(!err.0.message.contains(dir.path().to_str().unwrap()));
        assert!(!err.0.message.contains("private-file"));
        let mode_err = remote(
            "slash.execute",
            json!({
                "surface":"tasks","company_id":company,"agent_id":agent["agent"]["id"],
                "input":"/mode plan","confirm_agent_update":true
            }),
        )
        .unwrap_err();
        assert_eq!(mode_err.0.code, zerohead_core::ErrorCode::Conflict);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn missing_personal_source_hides_local_errors_from_remote_clients() {
        let dir = tempfile::tempdir().unwrap();
        let server = skill_test_server(dir.path()).await;
        let root = dir.path().join("private-folder");
        let device = DeviceId::from("test-device");
        std::fs::create_dir(&root).unwrap();
        assert!(
            dispatch(
                &server.state,
                &device,
                "personal_skills.sources.add",
                json!({"name":"Example", "path":root}),
                false
            )
            .is_ok()
        );
        std::fs::remove_dir(&root).unwrap();

        let get_error = |remote| {
            dispatch(
                &server.state,
                &device,
                "personal_skills.get",
                json!({"path":"personal-external/example/check.md"}),
                remote,
            )
            .unwrap_err()
            .0
        };
        let remote = get_error(true);
        assert_eq!(remote.code, zerohead_core::ErrorCode::Invalid);
        assert_eq!(remote.message, "Linked skill source is unavailable.");
        assert!(get_error(false).message.contains("private-folder"));
        server.shutdown().await;
    }

    #[tokio::test]
    async fn personal_skill_events_require_a_real_change() {
        use zerohead_core::InstallEvent;
        let dir = tempfile::tempdir().unwrap();
        let server = skill_test_server(dir.path()).await;
        let device = DeviceId::from("test-device");
        let mut events = server.state.install_events.subscribe();
        let call = |method, params| {
            dispatch(&server.state, &device, method, params, false)
                .unwrap_or_else(|err| panic!("{method}: {:?}", err.0))
        };
        let source = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("check.md"), "Check").unwrap();
        let import = json!({"source_path":source.path(), "slugs":["check"], "overwrite":true});
        let copied = call("personal_skills.import", import.clone());
        assert_eq!(copied["change"]["changed"], true);
        assert!(matches!(
            events.try_recv(),
            Ok(InstallEvent::PersonalSkillsChanged {})
        ));

        let repeated = call("personal_skills.import", import);
        assert_eq!(repeated["change"]["changed"], false);
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        let deleted = call("personal_skills.delete", json!({"path":"skills/check.md"}));
        assert!(matches!(
            events.try_recv(),
            Ok(InstallEvent::PersonalSkillsChanged {})
        ));
        call(
            "personal_skills.undo",
            json!({"commit":deleted["change"]["id"]}),
        );
        assert!(matches!(
            events.try_recv(),
            Ok(InstallEvent::PersonalSkillsChanged {})
        ));
        server.shutdown().await;
    }

    #[tokio::test]
    async fn host_filesystem_skill_rpcs_are_refused_for_remote_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let server = skill_test_server(dir.path()).await;
        let company = server.state.store.create_company("Acme").unwrap();
        let device = DeviceId::from("remote-device");

        for (method, params) in [
            ("personal_skills.scan", json!({})),
            ("personal_skills.import", json!({})),
            ("personal_skills.sources.add", json!({})),
            ("personal_skills.sources.remove", json!({})),
            ("personal_skills.sources.sync", json!({})),
            ("skills.scan", json!({"path": "/tmp"})),
            (
                "skills.import",
                json!({"company_id": company.id, "source_path": "/tmp"}),
            ),
            (
                "skills.sources.add",
                json!({"company_id": company.id, "name": "Ext", "path": "/tmp"}),
            ),
            (
                "skills.sources.remove",
                json!({"company_id": company.id, "source_id": "src_1"}),
            ),
            ("skills.sources.sync", json!({"company_id": company.id})),
        ] {
            let err = dispatch(&server.state, &device, method, params, true).unwrap_err();
            assert_eq!(
                err.0.code,
                zerohead_core::ErrorCode::Conflict,
                "{method} should fail with Conflict"
            );
            assert_eq!(
                err.0.message, "Do this on the computer itself.",
                "{method} message mismatch"
            );
        }

        // `skills.sources.list` stays read-only and allowed in remote sessions.
        let list_res = dispatch(
            &server.state,
            &device,
            "skills.sources.list",
            json!({"company_id": company.id}),
            true,
        );
        assert!(list_res.is_ok(), "skills.sources.list should work remotely");

        server.shutdown().await;
    }

    #[tokio::test]
    async fn host_filesystem_picker_rpcs_are_refused_for_remote_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::Server::start(crate::Config {
            home: dir.path().to_path_buf(),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            web_dir: None,
            allowed_hosts: Vec::new(),
            engine: zerohead_engine::EngineConfig::default(),
            push: None,
            connect_url: None,
            harness: crate::harness::HarnessOptions::default(),
            update: crate::update::UpdateOptions::default(),
            composio_cli: crate::ComposioCliOptions::default(),
        })
        .await
        .unwrap();
        let device = DeviceId::from("remote-device");

        for (method, params) in [
            ("fs.list_dirs", json!({})),
            ("fs.create_dir", json!({"parent": "/tmp", "name": "nope"})),
        ] {
            let err = dispatch(&server.state, &device, method, params, true).unwrap_err();
            assert_eq!(
                err.0.code,
                zerohead_core::ErrorCode::Conflict,
                "{method} should fail with Conflict"
            );
            assert_eq!(
                err.0.message, "Do this on the computer itself.",
                "{method} message mismatch"
            );
        }

        server.shutdown().await;
    }
}
