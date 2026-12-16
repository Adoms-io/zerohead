//! The agent tool endpoint (design section 6): MCP over HTTP, as JSON-RPC 2.0 by POST.
//!
//! Hand-written rather than built on `rmcp`: the endpoint keeps no session, answers every
//! request with one JSON body and needs each request's bearer token inside the tool handlers,
//! which is a few lines here.
//!
//! A request carries the bearer token minted for one run. It only works while that run is
//! active, and everything a tool does is done as that run's agent.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use zerohead_core::{
    Actor, Agent, AgentFlagKind, AgentId, AgentStatus, AgentTrust, AttachmentId, AttachmentKind,
    Budget, BudgetId, BudgetScope, BudgetsSetParams, CommentId, ComposioAccountStatus, Connector,
    ConnectorGrantScope, ConnectorId, ConnectorKind, Event, FallbackMode, FallbackTarget,
    MAX_ATTACHMENTS_PER_RUN, MAX_MEDIA_BYTES_PER_RUN, ProjectId, Routine, RoutineId, RoutineNotify,
    RoutineSchedule, RoutinesCreateParams, RoutinesUpdateParams, RpcError, RunEvent, RunId,
    RunLogEntry, RunStatus, Task, TaskId, TaskKind, TaskPriority, TaskStatus, TeamId, TeamPlace,
    Trigger, TriggerId, TriggerResume, TriggerRule, TriggersCreateParams, TriggersDeleteParams,
    TriggersTypesParams, TriggersUpdateParams, WorkspaceMode, enum_str, now_ms, parse_enum,
};
use zerohead_engine::memory::{
    MemoryScope, TeamMemory, agent_memory_dir, author_for_agent, to_core_change, to_core_page,
    to_core_page_info, to_core_proposal, to_core_search_hit,
};
use zerohead_engine::{EngineError, RunContext, tree};
use zerohead_memory::MemoryRepo;
use zerohead_store::{
    AgentNoticeParams, CompanyDb, NewCompanyAttachment, NewTask, ReportUpOutcome, TaskFilter,
    TaskPatch,
};

use crate::AppState;

/// The protocol revisions this endpoint speaks, newest first.
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

pub(crate) async fn handle(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let context = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|token| state.engine.run_for_token(token));
    let Some(context) = context else {
        let message = "this endpoint needs the bearer token of a run that is still active";
        let mut response = crate::http::error(RpcError::unauthenticated(message));
        response.headers_mut().insert(
            WWW_AUTHENTICATE,
            axum::http::HeaderValue::from_static("Bearer"),
        );
        return response;
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            failure(Value::Null, PARSE_ERROR, "not JSON"),
        )
            .into_response();
    };
    let Some(method) = message["method"].as_str().map(str::to_owned) else {
        let id = message["id"].clone();
        return (
            StatusCode::BAD_REQUEST,
            failure(id, INVALID_REQUEST, "no method"),
        )
            .into_response();
    };
    // A message without an ID is a notification: nothing to answer.
    let Some(id) = message.get("id").filter(|id| !id.is_null()).cloned() else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = message["params"].clone();

    match method.as_str() {
        "initialize" => success(id, initialize(&params)).into_response(),
        "ping" => success(id, json!({})).into_response(),
        "tools/list" => {
            let store = state.store.clone();
            let company_id = context.company_id.clone();
            let agent_id = context.agent_id.clone();
            let gated = tokio::task::spawn_blocking(move || {
                store
                    .company(&company_id)
                    .ok()
                    .and_then(|db| db.effective_full_subagent_control(&agent_id).ok())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            // zerohead's own tools first, then what the agent was granted on connectors.
            let mut tools = tool_list(gated);
            tools.extend(crate::connectors::agent_tools(&state, &context).await);
            success(id, json!({"tools": tools})).into_response()
        }
        "tools/call" => {
            let Some(name) = params["name"].as_str().map(str::to_owned) else {
                return failure(id, INVALID_PARAMS, "no tool name").into_response();
            };
            // The reserved space `x_` is the connectors'. Whatever happens to such a call, the
            // agent gets a tool result, never a protocol error that tells it what exists.
            if zerohead_connectors::is_connector_tool(&name) {
                let arguments = params["arguments"].clone();
                let outcome = crate::connectors::agent_call(state, context, name, arguments).await;
                return success(id, tool_result(outcome)).into_response();
            }
            if name == "approval_run" {
                // Like a connector call it reaches an outside server, so it is not run on a
                // blocking thread, and it too always answers with a tool result.
                let Some(approval_id) = params["arguments"]["approval_id"].as_str() else {
                    let outcome = Err("bad arguments: approval_id is required".to_owned());
                    return success(id, tool_result(outcome)).into_response();
                };
                let approval_id = zerohead_core::ApprovalId::from(approval_id);
                let outcome =
                    crate::connectors::agent_run_approval(state, context, approval_id).await;
                return success(id, tool_result(outcome)).into_response();
            }
            if matches!(
                name.as_str(),
                "trigger_types" | "trigger_create" | "trigger_update" | "trigger_delete"
            ) {
                let arguments = params["arguments"].clone();
                let result = call_async_trigger_tool(state, context, name, arguments).await;
                return success(id, result).into_response();
            }
            if !TOOL_NAMES.contains(&name.as_str()) {
                let message = format!("unknown tool `{name}`");
                return failure(id, INVALID_PARAMS, &message).into_response();
            }
            let arguments = params["arguments"].clone();
            let called =
                tokio::task::spawn_blocking(move || call_tool(&state, &context, &name, arguments));
            match called.await {
                Ok(result) => success(id, result).into_response(),
                Err(error) => {
                    tracing::error!(%error, "a tool call panicked");
                    success(id, tool_result(Err("internal error".into()))).into_response()
                }
            }
        }
        _ => failure(id, METHOD_NOT_FOUND, &format!("unknown method `{method}`")).into_response(),
    }
}

fn success(id: Value, result: Value) -> Json<Value> {
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn failure(id: Value, code: i64, message: &str) -> Json<Value> {
    Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
}

fn initialize(params: &Value) -> Value {
    // Answer with the client's revision when we speak it, otherwise with our newest.
    let version = params["protocolVersion"]
        .as_str()
        .and_then(|asked| PROTOCOL_VERSIONS.iter().find(|known| **known == asked))
        .unwrap_or(&PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "zerohead", "version": zerohead_core::version()},
    })
}

struct Tool {
    name: &'static str,
    description: &'static str,
    /// JSON Schema properties of the arguments, as JSON text.
    properties: &'static str,
    required: &'static [&'static str],
}

const TOOLS: [Tool; 47] = [
    Tool {
        name: "task_get",
        description: "Read a task with its comments and blockers. Only tasks assigned to you \
                      or to agents or teams below you.",
        properties: r#"{"task_id": {"type": "string"}}"#,
        required: &["task_id"],
    },
    Tool {
        name: "task_list_mine",
        description: "List the tasks assigned to you. Without a status, the ones that are not \
                      done or cancelled.",
        properties: r#"{"status": {"type": "string", "enum": ["backlog", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"]}}"#,
        required: &[],
    },
    Tool {
        name: "task_list_below",
        description: "List tasks assigned to subordinate agents or teams strictly below you. \
                      Without a status, returns open tasks (not done or cancelled).",
        properties: r#"{"status": {"type": "string", "enum": ["backlog", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"]}, "assignee_agent_id": {"type": "string"}, "assignee_team_id": {"type": "string"}, "project_id": {"type": "string"}, "parent_task_id": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 200}}"#,
        required: &[],
    },
    Tool {
        name: "task_comment",
        description: "Comment on a task: report progress, ask a question, or hand over results.",
        properties: r#"{"task_id": {"type": "string"}, "body": {"type": "string"}}"#,
        required: &["task_id", "body"],
    },
    Tool {
        name: "task_set_status",
        description: "Change a task's status. A task with open blockers cannot be set to done. \
                      Pass include_subtasks: true with status \"done\" to atomically mark open \
                      in-scope descendant subtasks done as well. Open child tasks already keep a \
                      parent task open while delegated work runs — do not mark a parent task \
                      blocked just because child tasks are open.",
        properties: r#"{"task_id": {"type": "string", "description": "ID of the task to update."}, "status": {"type": "string", "enum": ["backlog", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"], "description": "New status. Do not set a parent task to blocked while waiting on open child tasks; open child tasks already keep it open."}, "include_subtasks": {"type": "boolean", "description": "When true with status \"done\", atomically marks all open non-chat descendant subtasks in your scope done as well."}}"#,
        required: &["task_id", "status"],
    },
    Tool {
        name: "task_create",
        description: "Create a task for yourself (the default), a direct report, or a team below \
                      you. Optionally set project_id (null for no project; left out uses the \
                      assignee's default project), parent_task_id, blocked_by, priority, \
                      workspace_mode, model_override (a model for the task instead of the agent's \
                      default) or effort_override (an effort level for the task). A subordinate \
                      may only use the projects attached to it.",
        properties: r#"{"title": {"type": "string"}, "description": {"type": "string"}, "assignee_agent_id": {"type": "string"}, "assignee_team_id": {"type": "string"}, "project_id": {"type": ["string", "null"]}, "parent_task_id": {"type": "string"}, "priority": {"type": "string", "enum": ["low", "medium", "high", "urgent"]}, "blocked_by": {"type": "array", "items": {"type": "string"}}, "workspace_mode": {"type": "string", "enum": ["in_place", "worktree"]}, "model_override": {"type": "string", "description": "Model for this task instead of the agent's default, e.g. anthropic/claude-sonnet-4-5 for OpenRouter."}, "effort_override": {"type": "string", "description": "Effort level for this task: off, minimal, low, medium, high, xhigh, max or ultra."}}"#,
        required: &["title"],
    },
    Tool {
        name: "task_update",
        description: "Update a task strictly within your scope (yours, a subordinate's, or a team \
                      below you). Supports title, description, priority, status, assignee_agent_id, \
                      assignee_team_id, project_id, parent_task_id, blocked_by, workspace_mode, \
                      model_override and effort_override, and include_subtasks (with status \
                      \"done\" to atomically mark open in-scope subtasks done). Reassignments, \
                      parents, and blockers must remain within your scope and acyclic.",
        properties: r#"{"task_id": {"type": "string"}, "title": {"type": "string"}, "description": {"type": "string"}, "priority": {"type": "string", "enum": ["low", "medium", "high", "urgent"]}, "status": {"type": "string", "enum": ["backlog", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"]}, "assignee_agent_id": {"type": ["string", "null"]}, "assignee_team_id": {"type": ["string", "null"]}, "project_id": {"type": ["string", "null"]}, "parent_task_id": {"type": ["string", "null"]}, "blocked_by": {"type": "array", "items": {"type": "string"}}, "workspace_mode": {"type": ["string", "null"], "enum": ["in_place", "worktree", null]}, "model_override": {"type": ["string", "null"], "description": "Set a model for this task; pass null to follow the agent's default again."}, "effort_override": {"type": ["string", "null"], "description": "Set an effort level (off, minimal, low, medium, high, xhigh, max, ultra) for this task; pass null to follow the agent again."}, "include_subtasks": {"type": "boolean", "description": "When true with status \"done\", atomically marks all open non-chat descendant subtasks in your scope done as well."}}"#,
        required: &["task_id"],
    },
    Tool {
        name: "agent_list",
        description: "List subordinate agents strictly below you in the org tree (operational \
                      metadata only; never credentials or secrets).",
        properties: r#"{"team_id": {"type": "string"}, "status": {"type": "string", "enum": ["active", "paused"]}}"#,
        required: &[],
    },
    Tool {
        name: "team_list",
        description: "List teams strictly below you in the org tree, with their subordinate members.",
        properties: r#"{}"#,
        required: &[],
    },
    Tool {
        name: "project_list",
        description: "List projects in the company (read-only metadata; never credentials or secrets).",
        properties: r#"{}"#,
        required: &[],
    },
    Tool {
        name: "run_list_recent",
        description: "List recent runs strictly for yourself and subordinate agents below you \
                      (concise metadata only; never credentials, env, or raw secrets).",
        properties: r#"{"agent_id": {"type": "string"}, "task_id": {"type": "string"}, "status": {"type": "string", "enum": ["queued", "running", "succeeded", "failed", "cancelled", "timed_out"]}, "limit": {"type": "integer", "minimum": 1, "maximum": 100}}"#,
        required: &[],
    },
    Tool {
        name: "memory_search",
        description: "Search memory pages by full-text query: company memory, or your own \
                      memory when you work on your own.",
        properties: r#"{"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 100}}"#,
        required: &["query"],
    },
    Tool {
        name: "memory_list",
        description: "List memory pages, optionally restricted to one folder.",
        properties: r#"{"folder": {"type": "string", "enum": ["decisions", "skills", "knowledge", "handoffs", "teams"]}}"#,
        required: &[],
    },
    Tool {
        name: "memory_read",
        description: "Read a memory page by its path.",
        properties: r#"{"path": {"type": "string"}}"#,
        required: &["path"],
    },
    Tool {
        name: "memory_write",
        description: "Create or update a memory page under decisions/, skills/ or knowledge/, \
                      or in teams/<team id>/ for a team you are in or above. Agents cannot write \
                      under handoffs/.",
        properties: r#"{"path": {"type": "string"}, "content": {"type": "string"}, "message": {"type": "string"}}"#,
        required: &["path", "content", "message"],
    },
    Tool {
        name: "approval_request",
        description: "Ask the owner to approve something, then stop and wait. When you are \
                      working on a task, that task is blocked until they decide. Pass your own \
                      task as task_id, or leave it out.",
        properties: r#"{"title": {"type": "string"}, "details": {"type": "string"}, "kind": {"type": "string"}, "task_id": {"type": "string"}}"#,
        required: &["title", "details"],
    },
    Tool {
        name: "approval_run",
        description: "Run a connector call that the owner approved, once. Pass the approval's id \
                      from your instructions. It uses the arguments stored when you asked; \
                      you cannot change them.",
        properties: r#"{"approval_id": {"type": "string"}}"#,
        required: &["approval_id"],
    },
    Tool {
        name: "set_my_instructions",
        description: "Write your own instructions (and optionally update your title). Allowed \
                      during your introduction task, and in any run when the owner lets you \
                      change your own instructions.",
        properties: r#"{"instructions": {"type": "string"}, "title": {"type": "string"}}"#,
        required: &["instructions"],
    },
    Tool {
        name: "hire_agent",
        description: "Ask the owner to hire a new agent that reports to you (or goes in a team \
                      below you). Nothing is made until the owner approves (unless the company \
                      lets agents hire without approval); then it starts paused, and its \
                      introduction waits for the owner to resume it. Give its name, its role \
                      (title), the tool that runs it, its first instructions, and why you need \
                      it; optionally give adapter_config (model and any tool setting including \
                      env secrets), heartbeat_interval_s, trust (never higher than yours), \
                      can_edit_own_instructions, use_all_connectors, or team_id. You do not need \
                      to stop: you are run again when the owner decides.",
        properties: r#"{"name": {"type": "string"}, "title": {"type": "string"}, "adapter": {"type": "string", "enum": ["claude_code", "codex", "opencode", "cursor", "pi", "antigravity"]}, "model": {"type": "string"}, "adapter_config": {"type": "object"}, "heartbeat_interval_s": {"type": "integer"}, "trust": {"type": "string", "enum": ["trusted", "low"]}, "can_edit_own_instructions": {"type": "boolean"}, "use_all_connectors": {"type": "boolean"}, "team_id": {"type": "string"}, "project_ids": {"type": "array", "items": {"type": "string"}}, "default_project_id": {"type": "string"}, "instructions": {"type": "string"}, "reason": {"type": "string"}}"#,
        required: &["name", "title", "adapter", "instructions", "reason"],
    },
    Tool {
        name: "agent_update",
        description: "Change the settings, name, role, instructions or tool of an agent below you \
                      (at any depth, never yourself, never status, and never to higher memory trust \
                      than yours). You can only attach projects that are attached to you. Wakes \
                      nobody.",
        properties: r#"{"agent_id": {"type": "string"}, "name": {"type": "string"}, "title": {"type": "string"}, "instructions": {"type": "string"}, "adapter": {"type": "string", "enum": ["claude_code", "codex", "opencode", "cursor", "pi", "antigravity"]}, "adapter_config": {"type": "object"}, "heartbeat_interval_s": {"type": ["integer", "null"]}, "trust": {"type": "string", "enum": ["trusted", "low"]}, "can_edit_own_instructions": {"type": ["boolean", "null"]}, "use_all_connectors": {"type": ["boolean", "null"]}, "project_ids": {"type": "array", "items": {"type": "string"}}, "default_project_id": {"type": ["string", "null"]}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "move_to_team",
        description: "Move an agent below you (at any depth) into a team below you, or leave \
                      team_id out to take it out of its team (it keeps the manager it had). \
                      Never yourself. It wakes nobody.",
        properties: r#"{"agent_id": {"type": "string"}, "team_id": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "task_assign",
        description: "Give a task that was given to a team under you to one of its people (or \
                      to someone in a team inside it). Only a task you were asked about, and \
                      never to yourself. Optionally set model_override or effort_override for the \
                      task as it changes hands. The agent you pick is woken once.",
        properties: r#"{"task_id": {"type": "string"}, "agent_id": {"type": "string"}, "model_override": {"type": "string"}, "effort_override": {"type": "string"}}"#,
        required: &["task_id", "agent_id"],
    },
    Tool {
        name: "team_create",
        description: "Make a team under you (the default), under an agent below you \
                      (parent_agent_id), or inside a team below you (parent_team_id). Never at \
                      the top. It wakes nobody.",
        properties: r#"{"name": {"type": "string"}, "parent_agent_id": {"type": "string"}, "parent_team_id": {"type": "string"}}"#,
        required: &["name"],
    },
    Tool {
        name: "team_update",
        description: "Rename a team below you, or move it under you, under an agent below you \
                      (parent_agent_id) or inside another team below you (parent_team_id). Its \
                      people then report to the agent above its new place. It wakes nobody.",
        properties: r#"{"team_id": {"type": "string"}, "name": {"type": "string"}, "parent_agent_id": {"type": "string"}, "parent_team_id": {"type": "string"}}"#,
        required: &["team_id"],
    },
    Tool {
        name: "team_delete",
        description: "Delete a team below you. Its people leave it and keep their manager, and \
                      the teams inside it move to its place. Its budget goes with it. It wakes \
                      nobody.",
        properties: r#"{"team_id": {"type": "string"}}"#,
        required: &["team_id"],
    },
    Tool {
        name: "agent_pause",
        description: "Pause a live agent below you (at any depth, never yourself), optionally \
                      with your reason. It starts no new runs until resumed. Pause only when the \
                      work calls for it. It wakes nobody.",
        properties: r#"{"agent_id": {"type": "string"}, "reason": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "agent_resume",
        description: "Resume a paused live agent below you (at any depth, never yourself), \
                      optionally with your reason. Pending work can run again.",
        properties: r#"{"agent_id": {"type": "string"}, "reason": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "agent_archive",
        description: "Archive an agent below you, with your reason. It stops, its open tasks \
                      are unassigned, the agents below it move up to its manager and its \
                      routines pause. It can be restored. Never yourself; refused while it is \
                      working.",
        properties: r#"{"agent_id": {"type": "string"}, "reason": {"type": "string"}}"#,
        required: &["agent_id", "reason"],
    },
    Tool {
        name: "agent_restore",
        description: "Restore an archived agent that reported to you or to an agent below you. \
                      It comes back paused and runs only when the owner resumes it.",
        properties: r#"{"agent_id": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "delete_agent",
        description: "Delete an agent below you for good (archived or not), with your reason. \
                      Unless the company lets managers delete without approval, nothing changes \
                      until the owner approves and you are run again when the owner decides. \
                      Delete only an agent that will never be needed again.",
        properties: r#"{"agent_id": {"type": "string"}, "reason": {"type": "string"}}"#,
        required: &["agent_id", "reason"],
    },
    Tool {
        name: "flag_for_owner",
        description: "Put a concise item in the owner's Inbox ONLY when owner input, an owner-only \
                      action, or a decision genuinely changes what happens next. Never use for \
                      status dumps, routine briefs, progress updates, work done as asked, or \
                      routine FYIs. Pick the exact kind: `action_needed` (with `wait: true` when \
                      blocked) whenever an owner-only action or external unblock is required \
                      (e.g., starting a local service, signing in, granting access) rather than \
                      marking `blocked` silently or forcing a fake `?` — call `flag_for_owner` \
                      directly for owner-only blockers instead of hiding them behind `report_up`; \
                      `decision` (2 to 4 concrete options); `review` (deliverable to check); \
                      `note` (rare critical FYI, never pushes); or `question` ONLY when an \
                      explicit question requiring an answer is inside. Keep title <= ~60 chars \
                      and body to 1 short sentence or empty; never repeat the title, start with \
                      Summary:/Status:/TL;DR:, or include internal UUIDs. At most 5 unread items \
                      per agent; a new flag on the same task replaces the older unread one.",
        properties: r#"{"kind": {"type": "string", "enum": ["question", "action_needed", "decision", "review", "note"], "description": "Exact item type: `action_needed` for an owner-only action or external unblock (e.g., starting a local service, signing in, granting access), `decision` for choices with 2–4 options, `review` for deliverables to check, `note` for rare critical FYIs (never pushes), or `question` ONLY when an explicit question requiring an answer is asked."}, "title": {"type": "string", "description": "Concise one-line headline (<= ~60 chars, max 120). No agent/status prefixes and no internal UUIDs."}, "body": {"type": "string", "description": "Optional 1 short sentence of context, or leave empty when the title says everything. Never repeat the title, start with Summary:/Status:/TL;DR:, or paste internal UUIDs."}, "task_id": {"type": "string", "description": "Optional task ID (defaults to the current run's task)."}, "options": {"type": "array", "items": {"type": "string"}, "description": "Required for `decision` only: 2 to 4 concise, mutually exclusive choice labels."}, "wait": {"type": "boolean", "description": "Optional (only for `question`, `action_needed`, or `decision`): set true to block the task until the owner answers."}}"#,
        required: &["kind", "title"],
    },
    Tool {
        name: "report_up",
        description: "Escalate a concise action_needed blocker, decision (2 to 4 options), review, \
                      explicit question, or rare critical note to your manager. Prefer this over \
                      flag_for_owner whenever your manager can decide or unblock; for owner-only \
                      blockers (e.g., starting a local service, signing in, granting access), \
                      call flag_for_owner directly with `kind: \"action_needed\"` (`wait: true`) \
                      instead of hiding them behind report_up. Never use for status dumps, \
                      routine recaps, or normal progress (put those in task comments); never use \
                      `question` unless an explicit question requiring an answer is inside. If \
                      you report to another agent, zerohead creates one task for that manager \
                      and wakes it once (not the owner's Inbox); if wait: true, your task waits \
                      blocked until the manager comments. If you report directly to the owner or \
                      work on your own, it goes to the owner's Inbox. Never skips a layer; use \
                      task_create for people below you.",
        properties: r#"{"kind": {"type": "string", "enum": ["question", "action_needed", "decision", "review", "note"], "description": "Exact item type: `action_needed` when an external action or unblock is required, `decision` for choices with 2–4 options, `review` for deliverables to check, `note` for rare critical FYIs, or `question` ONLY when an explicit question requiring an answer is asked."}, "title": {"type": "string", "description": "Concise one-line headline (<= ~60 chars, max 120). No agent/status prefixes and no internal UUIDs."}, "body": {"type": "string", "description": "Optional 1 short sentence of context, or leave empty when the title says everything. Never repeat the title, start with Summary:/Status:/TL;DR:, or paste internal UUIDs."}, "task_id": {"type": "string", "description": "Optional task ID (defaults to the current run's task)."}, "options": {"type": "array", "items": {"type": "string"}, "description": "Required for `decision` only: 2 to 4 concise, mutually exclusive choice labels."}, "wait": {"type": "boolean", "description": "Optional (only for `question`, `action_needed`, or `decision`): set true to block your task until the manager (or owner) answers."}}"#,
        required: &["kind", "title"],
    },
    Tool {
        name: "attach_media",
        description: "Attach an image (PNG, JPEG, WebP, GIF <= 10 MiB), video (MP4, WebM, MOV <= 50 MiB), \
                      or http(s) link directly to a task or assistant chat turn so the owner sees it inline. \
                      SVG is disallowed; rasterize SVG to PNG/WebP before attaching. Max 10 attachments and \
                      100 MiB total media per run.",
        properties: r#"{"kind": {"type": "string", "enum": ["image", "video", "link"]}, "path": {"type": "string", "description": "Local file path for image or video."}, "url": {"type": "string", "description": "http:// or https:// URL for link."}, "title": {"type": "string", "description": "Short display title (max 200 chars)."}, "caption": {"type": "string", "description": "Optional caption (max 1000 chars)."}, "task_id": {"type": "string", "description": "Optional; defaults to the current run's task."}, "comment_id": {"type": "string", "description": "Optional comment on task_id to bind the attachment to."}}"#,
        required: &["kind"],
    },
    Tool {
        name: "routine_list",
        description: "List routines owned by you or live subordinate agents below you in the org tree. \
                      Optionally filter by agent_id.",
        properties: r#"{"agent_id": {"type": "string", "description": "Optional agent ID (yourself or a live subordinate below you)."}}"#,
        required: &[],
    },
    Tool {
        name: "routine_create",
        description: "Create a scheduled routine for yourself (the default) or a live subordinate agent \
                      below you. Schedule is one of daily ({kind: 'daily', at: 'HH:MM'}), weekdays \
                      ({kind: 'weekdays', days: ['mon',...], at: 'HH:MM'}), or every_hours \
                      ({kind: 'every_hours', hours: 1..24}) in an IANA time_zone (e.g. 'UTC' or \
                      'America/New_York').",
        properties: r#"{"title": {"type": "string", "description": "Short title (max 200 chars)."}, "instructions": {"type": "string", "description": "Task instructions run on each due time (max 10000 chars)."}, "agent_id": {"type": "string", "description": "Optional target agent (defaults to yourself; must be yourself or a live subordinate below you)."}, "schedule": {"type": "object", "description": "One of {\"kind\":\"daily\",\"at\":\"HH:MM\"}, {\"kind\":\"weekdays\",\"days\":[\"mon\",...],\"at\":\"HH:MM\"}, or {\"kind\":\"every_hours\",\"hours\":1..24}."}, "time_zone": {"type": "string", "description": "IANA time zone name such as UTC or America/New_York."}, "paused": {"type": "boolean", "description": "Optional; create paused so it does not run until resumed."}, "notify": {"type": "string", "enum": ["each_time", "only_when_needed", "never"], "description": "Owner notification mode (default: each_time)."}}"#,
        required: &["title", "schedule", "time_zone"],
    },
    Tool {
        name: "routine_update",
        description: "Update a routine owned by you or a live subordinate below you. If changing agent_id, \
                      the new agent must also be you or a live subordinate below you.",
        properties: r#"{"routine_id": {"type": "string"}, "title": {"type": "string"}, "instructions": {"type": "string"}, "agent_id": {"type": "string"}, "schedule": {"type": "object"}, "time_zone": {"type": "string"}, "notify": {"type": "string", "enum": ["each_time", "only_when_needed", "never"]}}"#,
        required: &["routine_id"],
    },
    Tool {
        name: "routine_pause",
        description: "Pause a routine owned by you or a live subordinate below you.",
        properties: r#"{"routine_id": {"type": "string"}}"#,
        required: &["routine_id"],
    },
    Tool {
        name: "routine_resume",
        description: "Resume a paused routine owned by you or a live subordinate below you.",
        properties: r#"{"routine_id": {"type": "string"}}"#,
        required: &["routine_id"],
    },
    Tool {
        name: "routine_delete",
        description: "Delete a routine owned by you or a live subordinate below you. Existing tasks \
                      created by the routine remain.",
        properties: r#"{"routine_id": {"type": "string"}}"#,
        required: &["routine_id"],
    },
    Tool {
        name: "routine_run_now",
        description: "Run an in-scope routine immediately under all normal limits (one open task, \
                      1-hour minimum gap, 24/day cap, agent holds and tool checks). Does not move \
                      its next scheduled due time.",
        properties: r#"{"routine_id": {"type": "string"}}"#,
        required: &["routine_id"],
    },
    Tool {
        name: "connector_list",
        description: "List enabled connectors you are allowed to access with safe metadata only \
                      (never secrets, credentials, or signing keys), including whether each \
                      Composio connector supports triggers and whether triggers are enabled on \
                      this install.",
        properties: r#"{}"#,
        required: &[],
    },
    Tool {
        name: "trigger_types",
        description: "List available Composio trigger types (slug, name, description, and config \
                      JSON Schema) for an accessible, enabled, non-CLI Composio connector.",
        properties: r#"{"connector_id": {"type": "string"}}"#,
        required: &["connector_id"],
    },
    Tool {
        name: "trigger_list",
        description: "List Composio triggers on connectors you can access whose target is yourself, \
                      a live subordinate below you, or record-only. Optionally filter by connector_id.",
        properties: r#"{"connector_id": {"type": "string"}}"#,
        required: &[],
    },
    Tool {
        name: "trigger_create",
        description: "Create a Composio trigger on an accessible, enabled, non-CLI Composio connector. \
                      Defaults to rule 'record' (no agent_id); when rule is 'create_task', defaults \
                      agent_id to yourself or targets a live subordinate below you. Defaults to \
                      6/hr and 30/day (hard ceiling 60/day).",
        properties: r#"{"connector_id": {"type": "string"}, "slug": {"type": "string", "description": "Composio trigger type slug from trigger_types."}, "config": {"type": "object", "description": "Trigger settings object matching the type's config schema."}, "rule": {"type": "string", "enum": ["record", "create_task"]}, "agent_id": {"type": "string", "description": "Target agent for create_task (defaults to yourself; must be yourself or a live subordinate). Omit for record."}, "template": {"type": "string", "description": "Optional task title template using {field} placeholders (max 200 chars)."}, "per_hour": {"type": "integer", "minimum": 0, "maximum": 60}, "per_day": {"type": "integer", "minimum": 0, "maximum": 60}, "resume": {"type": "string", "enum": ["owner", "auto"]}}"#,
        required: &["connector_id", "slug"],
    },
    Tool {
        name: "trigger_update",
        description: "Update an in-scope Composio trigger (pause/resume, rule, target agent, template, \
                      hourly/daily caps, or resume mode). Agents cannot release trigger cap holds.",
        properties: r#"{"trigger_id": {"type": "string"}, "paused": {"type": "boolean"}, "rule": {"type": "string", "enum": ["record", "create_task"]}, "agent_id": {"type": ["string", "null"]}, "template": {"type": ["string", "null"]}, "per_hour": {"type": "integer", "minimum": 0, "maximum": 60}, "per_day": {"type": "integer", "minimum": 0, "maximum": 60}, "resume": {"type": "string", "enum": ["owner", "auto"]}}"#,
        required: &["trigger_id"],
    },
    Tool {
        name: "trigger_delete",
        description: "Delete an in-scope Composio trigger at Composio and locally.",
        properties: r#"{"trigger_id": {"type": "string"}}"#,
        required: &["trigger_id"],
    },
    Tool {
        name: "trigger_events",
        description: "List recent Composio trigger events for accessible, in-scope triggers \
                      (read-only, for debugging and inspection).",
        properties: r#"{"trigger_id": {"type": "string", "description": "Optional trigger ID (must be accessible and in your scope)."}, "limit": {"type": "integer", "minimum": 1, "maximum": 200}}"#,
        required: &[],
    },
];

/// Tools only offered while the run's agent has full sub-agent control (`plan/49`, API level 51):
/// they read and change the agents, budgets, runs and skills below it.
const FULL_SUBAGENT_TOOLS: [Tool; 11] = [
    Tool {
        name: "agent_get",
        description: "Read one agent strictly below you in the org tree (never yourself, never \
                      your manager or a peer), with its settings, adapter_config (never secrets) \
                      and its connector grants.",
        properties: r#"{"agent_id": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "agent_connector_grants",
        description: "List the connector grants held by one agent strictly below you in the org \
                      tree (never yourself), with whether it may use every connector without an \
                      explicit grant.",
        properties: r#"{"agent_id": {"type": "string"}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "agent_connector_grant",
        description: "Give one agent strictly below you in the org tree access to any enabled \
                      company connector. With `tools`, only those enabled tool names; without, the \
                      whole connector. Replaces any older grant. Disabled connectors and disabled \
                      tools cannot be granted. Never yourself.",
        properties: r#"{"agent_id": {"type": "string"}, "connector_id": {"type": "string"}, "tools": {"type": "array", "items": {"type": "string"}, "description": "Enabled tool names on the connector to grant (1 to 64 letters, digits, `_` or `-`). Leave out to grant the whole connector."}}"#,
        required: &["agent_id", "connector_id"],
    },
    Tool {
        name: "agent_connector_revoke",
        description: "Take one agent strictly below you in the org tree's grant on a connector \
                      away. Never yourself.",
        properties: r#"{"agent_id": {"type": "string"}, "connector_id": {"type": "string"}}"#,
        required: &["agent_id", "connector_id"],
    },
    Tool {
        name: "budget_list",
        description: "List the monthly budgets on agents and teams strictly below you in the org \
                      tree (never the company's own budget).",
        properties: r#"{}"#,
        required: &[],
    },
    Tool {
        name: "budget_set",
        description: "Set the monthly spend budget of one agent or team strictly below you in the \
                      org tree (never the company's own). Replaces the budget it had. `limit_e7` \
                      is units of $0.0000001; `warn_percent` (1-100, default 80), `hard_stop` \
                      (default true) and `reservation_e7` (default 5000000) are optional. The \
                      agent is woken only by an existing pending hold being relieved, never \
                      directly.",
        properties: r#"{"agent_id": {"type": "string", "description": "Agent strictly below you (never yourself, never higher)."}, "team_id": {"type": "string", "description": "Team strictly below you (never a team above or at the top)."}, "limit_e7": {"type": "integer", "minimum": 0}, "warn_percent": {"type": "integer", "minimum": 1, "maximum": 100}, "hard_stop": {"type": "boolean"}, "reservation_e7": {"type": "integer", "minimum": 0}}"#,
        required: &["limit_e7"],
    },
    Tool {
        name: "budget_delete",
        description: "Delete the monthly budget of one agent or team strictly below you in the \
                      org tree. The company's own budget cannot be deleted here.",
        properties: r#"{"budget_id": {"type": "string"}}"#,
        required: &["budget_id"],
    },
    Tool {
        name: "agent_run_now",
        description: "Start a run of one agent strictly below you in the org tree (never \
                      yourself) now, under all normal limits (holds, budget, usage windows, \
                      connected tool, OpenRouter key). Without `task_id` the agent looks at its \
                      own task list. The agent is woken once.",
        properties: r#"{"agent_id": {"type": "string"}, "task_id": {"type": "string", "description": "Optional in-scope task to work on; leave out to let the agent pick."}}"#,
        required: &["agent_id"],
    },
    Tool {
        name: "run_get",
        description: "Read one run of yourself or an agent strictly below you in the org tree, \
                      with its log entries (text, tool calls and stderr redacted for secrets and \
                      cut short). `after_seq` returns only entries after that sequence number.",
        properties: r#"{"run_id": {"type": "string"}, "after_seq": {"type": "integer", "minimum": 0, "description": "Only log entries with a sequence number after this."}}"#,
        required: &["run_id"],
    },
    Tool {
        name: "run_cancel",
        description: "Cancel a running run of an agent strictly below you in the org tree (never \
                      yourself). It is marked cancelled, not failed.",
        properties: r#"{"run_id": {"type": "string"}}"#,
        required: &["run_id"],
    },
    Tool {
        name: "skill_list",
        description: "List the skills you and the teams you lead or contain have, plus linked \
                      external skills (read-only, no host paths), with their scope, what they \
                      apply to, and usage counts.",
        properties: r#"{}"#,
        required: &[],
    },
];

/// The names of every zerohead tool, the gated ones after the fixed ones.
const TOOL_NAMES: [&str; 58] = [
    "task_get",
    "task_list_mine",
    "task_list_below",
    "task_comment",
    "task_set_status",
    "task_create",
    "task_update",
    "agent_list",
    "team_list",
    "project_list",
    "run_list_recent",
    "memory_search",
    "memory_list",
    "memory_read",
    "memory_write",
    "approval_request",
    "approval_run",
    "set_my_instructions",
    "hire_agent",
    "agent_update",
    "move_to_team",
    "task_assign",
    "team_create",
    "team_update",
    "team_delete",
    "agent_pause",
    "agent_resume",
    "agent_archive",
    "agent_restore",
    "delete_agent",
    "flag_for_owner",
    "report_up",
    "attach_media",
    "routine_list",
    "routine_create",
    "routine_update",
    "routine_pause",
    "routine_resume",
    "routine_delete",
    "routine_run_now",
    "connector_list",
    "trigger_types",
    "trigger_list",
    "trigger_create",
    "trigger_update",
    "trigger_delete",
    "trigger_events",
    "agent_get",
    "agent_connector_grants",
    "agent_connector_grant",
    "agent_connector_revoke",
    "budget_list",
    "budget_set",
    "budget_delete",
    "agent_run_now",
    "run_get",
    "run_cancel",
    "skill_list",
];

fn tool_list(gated: bool) -> Vec<Value> {
    let tools: &[Tool] = if gated { &FULL_SUBAGENT_TOOLS } else { &[] };
    TOOLS
        .iter()
        .chain(tools)
        .map(|tool| {
            let mut properties: Value = serde_json::from_str(tool.properties).unwrap_or_default();
            if gated && let Some(map) = properties.as_object_mut() {
                if tool.name == "agent_update" {
                    map.insert(
                        "reports_to".into(),
                        json!({"type": "string", "description": "New manager (you or a live agent strictly below you; must stay acyclic)."}),
                    );
                    map.insert(
                        "team_id".into(),
                        json!({"type": ["string", "null"], "description": "Team below you to join, or null to leave its team."}),
                    );
                    map.insert(
                        "fallback_mode".into(),
                        json!({"type": ["string", "null"], "enum": ["inherit", "custom", "off", null]}),
                    );
                    map.insert(
                        "fallback_chain".into(),
                        json!({"type": "array", "items": {"type": "object"}}),
                    );
                    map.insert(
                        "workspace_mode".into(),
                        json!({"type": ["string", "null"], "enum": ["in_place", "worktree", null]}),
                    );
                } else if tool.name == "hire_agent" {
                    map.insert(
                        "fallback_mode".into(),
                        json!({"type": "string", "enum": ["inherit", "custom", "off"]}),
                    );
                    map.insert(
                        "fallback_chain".into(),
                        json!({"type": "array", "items": {"type": "object"}}),
                    );
                    map.insert(
                        "workspace_mode".into(),
                        json!({"type": "string", "enum": ["in_place", "worktree"]}),
                    );
                    map.insert(
                        "paused".into(),
                        json!({"type": "boolean", "description": "Start paused even when hiring without approval."}),
                    );
                }
            }
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": {"type": "object", "properties": properties, "required": tool.required},
            })
        })
        .collect()
}

/// A tool's answer: text for the agent, or why the call was refused.
type ToolOutcome = Result<String, String>;

fn tool_result(outcome: ToolOutcome) -> Value {
    let (text, is_error) = match outcome {
        Ok(text) => (text, false),
        Err(text) => (text, true),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

/// Runs one tool as the run's agent and records the call in the activity log.
fn call_tool(state: &AppState, context: &RunContext, name: &str, arguments: Value) -> Value {
    let db = match state.store.company(&context.company_id) {
        Ok(db) => db,
        Err(error) => return tool_result(Err(error.to_string())),
    };
    let caller = Caller {
        state,
        context,
        db: &db,
    };
    // Fail-closed gate for all 11 full sub-agent control tools: always re-check live state
    // (company default, per-agent override, trust, independent, archived) at call time.
    if FULL_SUBAGENT_TOOLS.iter().any(|tool| tool.name == name)
        && !db
            .effective_full_subagent_control(&context.agent_id)
            .unwrap_or(false)
    {
        return tool_result(Err(
            "Full sub-agent control is turned off for you.".to_owned()
        ));
    }
    let task_id = arguments["task_id"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            if name == "attach_media" {
                context.task_id.as_ref().map(|id| id.as_str().to_owned())
            } else {
                None
            }
        });
    let memory_path = if name == "attach_media" {
        None
    } else {
        arguments["path"].as_str().map(str::to_owned)
    };
    let routine_id = arguments["routine_id"].as_str().map(str::to_owned);
    let trigger_id = arguments["trigger_id"].as_str().map(str::to_owned);
    let connector_id = arguments["connector_id"].as_str().map(str::to_owned);
    let budget_id = arguments["budget_id"].as_str().map(str::to_owned);
    let run_id = arguments["run_id"].as_str().map(str::to_owned);
    let outcome = match name {
        "task_get" => parse(arguments).and_then(|args| caller.task_get(args)),
        "task_list_mine" => parse(arguments).and_then(|args| caller.task_list_mine(args)),
        "task_list_below" => parse(arguments).and_then(|args| caller.task_list_below(args)),
        "task_comment" => parse(arguments).and_then(|args| caller.task_comment(args)),
        "task_set_status" => parse(arguments).and_then(|args| caller.task_set_status(args)),
        "task_create" => parse(arguments).and_then(|args| caller.task_create(args)),
        "task_update" => parse(arguments).and_then(|args| caller.task_update(args)),
        "agent_list" => parse(arguments).and_then(|args| caller.agent_list(args)),
        "team_list" => parse(arguments).and_then(|args| caller.team_list(args)),
        "project_list" => parse(arguments).and_then(|args| caller.project_list(args)),
        "run_list_recent" => parse(arguments).and_then(|args| caller.run_list_recent(args)),
        "memory_search" => parse(arguments).and_then(|args| caller.memory_search(args)),
        "memory_list" => parse(arguments).and_then(|args| caller.memory_list(args)),
        "memory_read" => parse(arguments).and_then(|args| caller.memory_read(args)),
        "memory_write" => parse(arguments).and_then(|args| caller.memory_write(args)),
        "approval_request" => parse(arguments).and_then(|args| caller.approval_request(args)),
        "set_my_instructions" => parse(arguments).and_then(|args| caller.set_my_instructions(args)),
        "hire_agent" => parse(arguments).and_then(|args| caller.hire_agent(args)),
        "agent_update" => parse(arguments).and_then(|args| caller.agent_update(args)),
        "move_to_team" => parse(arguments).and_then(|args| caller.move_to_team(args)),
        "task_assign" => parse(arguments).and_then(|args| caller.task_assign(args)),
        "team_create" => parse(arguments).and_then(|args| caller.team_create(args)),
        "team_update" => parse(arguments).and_then(|args| caller.team_update(args)),
        "team_delete" => parse(arguments).and_then(|args| caller.team_delete(args)),
        "agent_pause" => parse(arguments).and_then(|args| caller.agent_pause(args)),
        "agent_resume" => parse(arguments).and_then(|args| caller.agent_resume(args)),
        "agent_archive" => parse(arguments).and_then(|args| caller.agent_archive(args)),
        "agent_restore" => parse(arguments).and_then(|args| caller.agent_restore(args)),
        "delete_agent" => parse(arguments).and_then(|args| caller.delete_agent(args)),
        "flag_for_owner" => parse(arguments).and_then(|args| caller.flag_for_owner(args)),
        "report_up" => parse(arguments).and_then(|args| caller.report_up(args)),
        "attach_media" => parse(arguments).and_then(|args| caller.attach_media(args)),
        "routine_list" => parse(arguments).and_then(|args| caller.routine_list(args)),
        "routine_create" => parse(arguments).and_then(|args| caller.routine_create(args)),
        "routine_update" => parse(arguments).and_then(|args| caller.routine_update(args)),
        "routine_pause" => parse(arguments).and_then(|args| caller.routine_pause(args)),
        "routine_resume" => parse(arguments).and_then(|args| caller.routine_resume(args)),
        "routine_delete" => parse(arguments).and_then(|args| caller.routine_delete(args)),
        "routine_run_now" => parse(arguments).and_then(|args| caller.routine_run_now(args)),
        "connector_list" => parse(arguments).and_then(|args| caller.connector_list(args)),
        "trigger_list" => parse(arguments).and_then(|args| caller.trigger_list(args)),
        "trigger_events" => parse(arguments).and_then(|args| caller.trigger_events(args)),
        "agent_get" => parse(arguments).and_then(|args| caller.agent_get(args)),
        "agent_connector_grants" => {
            parse(arguments).and_then(|args| caller.agent_connector_grants(args))
        }
        "agent_connector_grant" => {
            parse(arguments).and_then(|args| caller.agent_connector_grant(args))
        }
        "agent_connector_revoke" => {
            parse(arguments).and_then(|args| caller.agent_connector_revoke(args))
        }
        "budget_list" => parse(arguments).and_then(|args| caller.budget_list(args)),
        "budget_set" => parse(arguments).and_then(|args| caller.budget_set(args)),
        "budget_delete" => parse(arguments).and_then(|args| caller.budget_delete(args)),
        "agent_run_now" => parse(arguments).and_then(|args| caller.agent_run_now(args)),
        "run_get" => parse(arguments).and_then(|args| caller.run_get(args)),
        "run_cancel" => parse(arguments).and_then(|args| caller.run_cancel(args)),
        "skill_list" => parse(arguments).and_then(|args| caller.skill_list(args)),
        _ => Err(format!("unknown tool `{name}`")),
    };

    // Model output is an untrusted claim, so every call is on the record, refused ones too.
    let (entity_type, entity_id) = match (
        &task_id,
        &memory_path,
        &routine_id,
        &trigger_id,
        &connector_id,
        &budget_id,
        &run_id,
    ) {
        (Some(task_id), _, _, _, _, _, _) => ("task", task_id.as_str()),
        (None, Some(path), _, _, _, _, _) => ("memory", path.as_str()),
        (None, None, Some(routine_id), _, _, _, _) => ("routine", routine_id.as_str()),
        (None, None, None, Some(trigger_id), _, _, _) => ("trigger", trigger_id.as_str()),
        (None, None, None, None, Some(connector_id), _, _) => ("connector", connector_id.as_str()),
        (None, None, None, None, None, Some(budget_id), _) => ("budget", budget_id.as_str()),
        (None, None, None, None, None, None, Some(run_id)) => ("run", run_id.as_str()),
        (None, None, None, None, None, None, None) => ("agent", context.agent_id.as_str()),
    };
    let details = json!({
        "run_id": context.run_id,
        "ok": outcome.is_ok(),
        "error": outcome.as_ref().err(),
    });
    let actor = Actor::Agent(context.agent_id.clone());
    let committed_with_mutation = outcome.is_ok()
        && matches!(
            name,
            "task_comment"
                | "task_set_status"
                | "task_create"
                | "task_update"
                | "approval_request"
                | "set_my_instructions"
                | "hire_agent"
                | "agent_update"
                | "move_to_team"
                | "task_assign"
                | "team_create"
                | "team_update"
                | "team_delete"
                | "agent_pause"
                | "agent_resume"
                | "agent_archive"
                | "agent_restore"
                | "delete_agent"
                | "flag_for_owner"
                | "report_up"
                | "routine_create"
                | "routine_update"
                | "routine_pause"
                | "routine_resume"
                | "routine_delete"
                | "routine_run_now"
                | "agent_connector_grant"
                | "agent_connector_revoke"
        );
    if !committed_with_mutation
        && let Err(error) = db.add_activity(
            &actor,
            &format!("tool.{name}"),
            entity_type,
            entity_id,
            details,
        )
    {
        tracing::error!(%error, "could not record a tool call");
        return tool_result(Err("internal error".into()));
    }
    tool_result(outcome)
}

fn parse<A: for<'de> Deserialize<'de>>(arguments: Value) -> Result<A, String> {
    let arguments = if arguments.is_null() {
        json!({})
    } else {
        arguments
    };
    serde_json::from_value(arguments).map_err(|error| format!("bad arguments: {error}"))
}

#[derive(Deserialize)]
struct TaskGet {
    task_id: TaskId,
}

#[derive(Deserialize)]
struct TaskListMine {
    status: Option<String>,
}

#[derive(Deserialize)]
struct TaskComment {
    task_id: TaskId,
    body: String,
}

#[derive(Deserialize)]
struct TaskSetStatus {
    task_id: TaskId,
    status: String,
    #[serde(default)]
    include_subtasks: bool,
}

#[derive(Deserialize)]
struct TaskCreate {
    title: String,
    description: Option<String>,
    assignee_agent_id: Option<AgentId>,
    assignee_team_id: Option<TeamId>,
    /// The task's project (`patch`): `null` means no project; absent means the assignee's
    /// default project (API level 50).
    #[serde(default, deserialize_with = "patch")]
    project_id: Option<Option<ProjectId>>,
    parent_task_id: Option<TaskId>,
    priority: Option<String>,
    blocked_by: Option<Vec<TaskId>>,
    workspace_mode: Option<String>,
    #[serde(default)]
    model_override: Option<String>,
    #[serde(default)]
    effort_override: Option<String>,
}

#[derive(Deserialize)]
struct TaskListBelowArgs {
    status: Option<String>,
    assignee_agent_id: Option<AgentId>,
    assignee_team_id: Option<TeamId>,
    project_id: Option<ProjectId>,
    parent_task_id: Option<TaskId>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct TaskUpdateArgs {
    task_id: TaskId,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, deserialize_with = "patch")]
    assignee_agent_id: Option<Option<AgentId>>,
    #[serde(default, deserialize_with = "patch")]
    assignee_team_id: Option<Option<TeamId>>,
    #[serde(default, deserialize_with = "patch")]
    project_id: Option<Option<ProjectId>>,
    #[serde(default, deserialize_with = "patch")]
    parent_task_id: Option<Option<TaskId>>,
    #[serde(default)]
    blocked_by: Option<Vec<TaskId>>,
    #[serde(default, deserialize_with = "patch")]
    workspace_mode: Option<Option<String>>,
    #[serde(default, deserialize_with = "patch")]
    model_override: Option<Option<String>>,
    #[serde(default, deserialize_with = "patch")]
    effort_override: Option<Option<String>>,
    #[serde(default)]
    include_subtasks: bool,
}

#[derive(Deserialize)]
struct AgentListArgs {
    team_id: Option<TeamId>,
    status: Option<String>,
}

#[derive(Deserialize)]
struct EmptyArgs {}

#[derive(Deserialize)]
struct RunListRecentArgs {
    agent_id: Option<AgentId>,
    task_id: Option<TaskId>,
    status: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct MemorySearch {
    query: String,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct MemoryList {
    folder: Option<String>,
}

#[derive(Deserialize)]
struct MemoryRead {
    path: String,
}

#[derive(Deserialize)]
struct MemoryWrite {
    path: String,
    content: String,
    message: String,
}

#[derive(Deserialize)]
struct ApprovalRequestArgs {
    title: String,
    details: String,
    kind: Option<String>,
    task_id: Option<TaskId>,
}

fn patch<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct HireAgentArgs {
    name: String,
    title: String,
    adapter: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    adapter_config: Option<Value>,
    #[serde(default)]
    heartbeat_interval_s: Option<i64>,
    #[serde(default)]
    trust: Option<String>,
    #[serde(default)]
    can_edit_own_instructions: Option<bool>,
    #[serde(default)]
    use_all_connectors: Option<bool>,
    #[serde(default)]
    team_id: Option<TeamId>,
    /// The projects to attach to the new agent (API level 50), the default first.
    #[serde(default)]
    project_ids: Vec<ProjectId>,
    /// The project the new agent's work tasks without an explicit project belong to.
    #[serde(default)]
    default_project_id: Option<ProjectId>,
    /// The fallback chain and mode (`plan/49`, API level 51).
    #[serde(default)]
    fallback_mode: Option<String>,
    #[serde(default)]
    fallback_chain: Vec<FallbackTarget>,
    /// The run workspace mode (`plan/49`, API level 51).
    #[serde(default)]
    workspace_mode: Option<String>,
    /// `true` starts the hire paused even under hire-without-approval (`plan/49`).
    #[serde(default)]
    paused: Option<bool>,
    instructions: String,
    reason: String,
}

#[derive(Deserialize)]
struct AgentUpdateArgs {
    agent_id: AgentId,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    adapter: Option<String>,
    #[serde(default)]
    adapter_config: Option<Value>,
    #[serde(default, deserialize_with = "patch")]
    heartbeat_interval_s: Option<Option<i64>>,
    #[serde(default)]
    trust: Option<String>,
    #[serde(default, deserialize_with = "patch")]
    can_edit_own_instructions: Option<Option<bool>>,
    #[serde(default, deserialize_with = "patch")]
    use_all_connectors: Option<Option<bool>>,
    /// Replaces the whole set of attached projects (API level 50); an empty list detaches all.
    #[serde(default, deserialize_with = "patch")]
    project_ids: Option<Option<Vec<ProjectId>>>,
    /// The project a work task without an explicit project belongs to; `null` clears it.
    #[serde(default, deserialize_with = "patch")]
    default_project_id: Option<Option<ProjectId>>,
    /// Reparents the agent (`plan/49`, API level 51): the new manager must be the caller or a
    /// live agent below it, never `None`.
    #[serde(default, deserialize_with = "patch")]
    reports_to: Option<Option<AgentId>>,
    /// Moves the agent into a team below the caller; `null` takes it out of its team.
    #[serde(default, deserialize_with = "patch")]
    team_id: Option<Option<TeamId>>,
    /// The fallback mode (`plan/49`, API level 51); `null` clears it.
    #[serde(default, deserialize_with = "patch")]
    fallback_mode: Option<Option<FallbackMode>>,
    /// The fallback chain (`plan/49`, API level 51).
    #[serde(default)]
    fallback_chain: Option<Vec<FallbackTarget>>,
    /// The run workspace mode (`plan/49`, API level 51); `null` clears it.
    #[serde(default, deserialize_with = "patch")]
    workspace_mode: Option<Option<WorkspaceMode>>,
}

#[derive(Deserialize)]
struct TaskAssignArgs {
    task_id: TaskId,
    agent_id: AgentId,
    #[serde(default)]
    model_override: Option<String>,
    #[serde(default)]
    effort_override: Option<String>,
}

#[derive(Deserialize)]
struct MoveToTeamArgs {
    agent_id: AgentId,
    team_id: Option<TeamId>,
}

#[derive(Deserialize)]
struct TeamCreateArgs {
    name: String,
    parent_agent_id: Option<AgentId>,
    parent_team_id: Option<TeamId>,
}

#[derive(Deserialize)]
struct TeamUpdateArgs {
    team_id: TeamId,
    name: Option<String>,
    parent_agent_id: Option<AgentId>,
    parent_team_id: Option<TeamId>,
}

#[derive(Deserialize)]
struct TeamArgs {
    team_id: TeamId,
}

#[derive(Deserialize)]
struct AgentReasonArgs {
    agent_id: AgentId,
    reason: String,
}

#[derive(Deserialize)]
struct AgentOptionalReasonArgs {
    agent_id: AgentId,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
struct AgentArgs {
    agent_id: AgentId,
}

#[derive(Deserialize)]
struct FlagOrReportArgs {
    kind: AgentFlagKind,
    title: String,
    #[serde(default)]
    body: String,
    task_id: Option<TaskId>,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    wait: bool,
}

/// The place a tool names, when it names one. Both is the store's refusal.
fn place_of(agent: Option<AgentId>, team: Option<TeamId>) -> Option<TeamPlace> {
    (agent.is_some() || team.is_some()).then_some(TeamPlace {
        agent_id: agent,
        team_id: team,
    })
}

#[derive(Deserialize)]
struct SetMyInstructionsArgs {
    instructions: String,
    title: Option<String>,
}

#[derive(Deserialize)]
struct AttachMediaArgs {
    kind: AttachmentKind,
    path: Option<String>,
    url: Option<String>,
    title: Option<String>,
    caption: Option<String>,
    task_id: Option<TaskId>,
    comment_id: Option<CommentId>,
}

#[derive(Deserialize)]
struct RoutineListArgs {
    agent_id: Option<AgentId>,
}

#[derive(Deserialize)]
struct RoutineCreateArgs {
    title: String,
    #[serde(default)]
    instructions: String,
    agent_id: Option<AgentId>,
    schedule: RoutineSchedule,
    time_zone: String,
    paused: Option<bool>,
    notify: Option<RoutineNotify>,
}

#[derive(Deserialize)]
struct RoutineUpdateArgs {
    routine_id: RoutineId,
    title: Option<String>,
    instructions: Option<String>,
    agent_id: Option<AgentId>,
    schedule: Option<RoutineSchedule>,
    time_zone: Option<String>,
    notify: Option<RoutineNotify>,
}

#[derive(Deserialize)]
struct RoutineIdArgs {
    routine_id: RoutineId,
}

#[derive(Deserialize)]
struct TriggerTypesArgs {
    connector_id: ConnectorId,
}

#[derive(Deserialize)]
struct TriggerListArgs {
    connector_id: Option<ConnectorId>,
}

#[derive(Deserialize)]
struct TriggerCreateArgs {
    connector_id: ConnectorId,
    slug: String,
    #[serde(default)]
    config: Value,
    #[serde(default)]
    rule: TriggerRule,
    #[serde(default)]
    agent_id: Option<AgentId>,
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    per_hour: Option<u32>,
    #[serde(default)]
    per_day: Option<u32>,
    #[serde(default)]
    resume: Option<TriggerResume>,
}

#[derive(Deserialize)]
struct TriggerUpdateArgs {
    trigger_id: TriggerId,
    #[serde(default)]
    paused: Option<bool>,
    #[serde(default)]
    rule: Option<TriggerRule>,
    #[serde(default, deserialize_with = "patch")]
    agent_id: Option<Option<AgentId>>,
    #[serde(default, deserialize_with = "patch")]
    template: Option<Option<String>>,
    #[serde(default)]
    per_hour: Option<u32>,
    #[serde(default)]
    per_day: Option<u32>,
    #[serde(default)]
    resume: Option<TriggerResume>,
}

#[derive(Deserialize)]
struct TriggerIdArgs {
    trigger_id: TriggerId,
}

#[derive(Deserialize)]
struct TriggerEventsArgs {
    trigger_id: Option<TriggerId>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct AgentGetArgs {
    agent_id: AgentId,
}

#[derive(Deserialize)]
struct AgentConnectorGrantsArgs {
    agent_id: AgentId,
}

#[derive(Deserialize)]
struct AgentConnectorGrantArgs {
    agent_id: AgentId,
    connector_id: ConnectorId,
    #[serde(default)]
    tools: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct AgentConnectorRevokeArgs {
    agent_id: AgentId,
    connector_id: ConnectorId,
}

#[derive(Deserialize)]
struct BudgetSetArgs {
    #[serde(default)]
    agent_id: Option<AgentId>,
    #[serde(default)]
    team_id: Option<TeamId>,
    limit_e7: i64,
    #[serde(default)]
    warn_percent: Option<i64>,
    #[serde(default)]
    hard_stop: Option<bool>,
    #[serde(default)]
    reservation_e7: Option<i64>,
}

#[derive(Deserialize)]
struct BudgetDeleteArgs {
    budget_id: BudgetId,
}

#[derive(Deserialize)]
struct AgentRunNowArgs {
    agent_id: AgentId,
    #[serde(default)]
    task_id: Option<TaskId>,
}

#[derive(Deserialize)]
struct RunGetArgs {
    run_id: zerohead_core::RunId,
    #[serde(default)]
    after_seq: Option<u64>,
}

#[derive(Deserialize)]
struct RunCancelArgs {
    run_id: zerohead_core::RunId,
}

const MAX_INSTRUCTIONS_CHARS: usize = 8000;

fn has_disallowed_control_chars(text: &str) -> bool {
    text.chars()
        .any(|ch| (ch.is_control() && ch != '\n' && ch != '\t') || is_format_char(ch))
}

/// Invisible characters that reorder or hide text (bidirectional overrides and isolates, zero
/// width characters), which `char::is_control` does not cover.
fn is_format_char(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// The agent behind a tool call.
struct Caller<'a> {
    state: &'a AppState,
    context: &'a RunContext,
    db: &'a CompanyDb,
}

impl Caller<'_> {
    fn actor(&self) -> Actor {
        Actor::Agent(self.context.agent_id.clone())
    }

    fn attach_media(&self, args: AttachMediaArgs) -> ToolOutcome {
        let task_id = args
            .task_id
            .or_else(|| self.context.task_id.clone())
            .ok_or_else(|| "task_id is required when no task woke this run".to_owned())?;
        self.task_in_scope(&task_id)?;

        if let Some(ref comment_id) = args.comment_id {
            let belongs = self
                .db
                .comment_belongs_to_task(comment_id, &task_id)
                .map_err(|e| e.to_string())?;
            if !belongs {
                return Err("comment_id does not belong to task_id".to_owned());
            }
        }

        let usage = self
            .db
            .run_attachment_usage(&self.context.run_id)
            .map_err(|e| e.to_string())?;
        if usage.count >= MAX_ATTACHMENTS_PER_RUN {
            return Err(format!(
                "per-run attachment limit reached (max {MAX_ATTACHMENTS_PER_RUN} attachments per run)"
            ));
        }

        let caption = crate::attachments::sanitize_caption(args.caption.as_deref());
        let attachments_dir = self
            .state
            .store
            .company_attachments_dir(&self.context.company_id);

        let (new_row, stored_file_name) = match args.kind {
            AttachmentKind::Link => {
                if args.path.is_some() {
                    return Err("link attachments do not accept `path`".to_owned());
                }
                let raw_url = args
                    .url
                    .as_deref()
                    .ok_or_else(|| "url is required for link attachments".to_owned())?;
                let validated_url = crate::attachments::validate_link_url(raw_url)?;
                let default_title = crate::attachments::default_link_title(&validated_url);
                let title =
                    crate::attachments::sanitize_title(args.title.as_deref(), &default_title);
                (
                    NewCompanyAttachment {
                        id: AttachmentId::new(),
                        task_id: task_id.clone(),
                        run_id: Some(self.context.run_id.clone()),
                        comment_id: args.comment_id,
                        agent_id: Some(self.context.agent_id.clone()),
                        kind: AttachmentKind::Link,
                        title,
                        caption,
                        mime_type: None,
                        file_name: None,
                        bytes: None,
                        sha256: None,
                        url: Some(validated_url),
                    },
                    None,
                )
            }
            AttachmentKind::Image | AttachmentKind::Video => {
                if args.url.is_some() {
                    return Err("image and video attachments do not accept `url`".to_owned());
                }
                let raw_path = args
                    .path
                    .as_deref()
                    .ok_or_else(|| "path is required for image and video attachments".to_owned())?;
                let remaining_bytes = MAX_MEDIA_BYTES_PER_RUN.saturating_sub(usage.media_bytes);
                if remaining_bytes == 0 {
                    return Err("per-run 100 MiB media byte limit reached for this run".to_owned());
                }

                let company_dir = self.state.store.company_dir(&self.context.company_id);
                let mut allowed_in_data_dir = vec![
                    company_dir
                        .join("agents")
                        .join(self.context.agent_id.as_str()),
                    company_dir.join("worktrees").join(task_id.as_str()),
                ];
                if let Ok(projects) = self.db.list_projects() {
                    for project in projects {
                        let trimmed = project.path.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let path = std::path::PathBuf::from(trimmed);
                        if !path.is_absolute() {
                            continue;
                        }
                        allowed_in_data_dir.push(path);
                    }
                }
                let policy = crate::attachments::PathPolicy::Company {
                    data_dir: self.state.store.root(),
                    allowed_in_data_dir,
                    run_cwd: self.context.cwd.as_deref(),
                };
                let stored_file = crate::attachments::ingest_media_file(
                    args.kind,
                    raw_path,
                    &policy,
                    &attachments_dir,
                    remaining_bytes,
                )?;
                let title = crate::attachments::sanitize_title(
                    args.title.as_deref(),
                    &stored_file.default_title,
                );
                let file_name = stored_file.file_name.clone();
                (
                    NewCompanyAttachment {
                        id: stored_file.id,
                        task_id: task_id.clone(),
                        run_id: Some(self.context.run_id.clone()),
                        comment_id: args.comment_id,
                        agent_id: Some(self.context.agent_id.clone()),
                        kind: args.kind,
                        title,
                        caption,
                        mime_type: Some(stored_file.mime_type),
                        file_name: Some(stored_file.file_name),
                        bytes: Some(stored_file.bytes),
                        sha256: Some(stored_file.sha256),
                        url: None,
                    },
                    Some(file_name),
                )
            }
        };

        let inserted = match self.db.insert_attachment_within_limits(
            new_row,
            MAX_ATTACHMENTS_PER_RUN,
            MAX_MEDIA_BYTES_PER_RUN,
        ) {
            Ok(row) => row,
            Err(err) => {
                if let Some(file_name) = stored_file_name {
                    let _ = std::fs::remove_file(attachments_dir.join(file_name));
                }
                return Err(err.to_string());
            }
        };

        let attachment = crate::attachments::hydrate_attachment(inserted, &attachments_dir, false);
        let result_json = json!({
            "attachment_id": attachment.id,
            "kind": attachment.kind,
            "title": attachment.title,
            "mime_type": attachment.mime_type,
            "bytes": attachment.bytes,
            "url": attachment.url,
        });
        self.state.engine.publish(
            &self.context.company_id,
            Event::AttachmentCreated {
                attachment: Box::new(attachment),
            },
        );
        Ok(result_json.to_string())
    }

    /// Asks the owner to decide, and tells this run to stop. The activity row is written
    /// with the approval, in the same transaction.
    fn approval_request(&self, args: ApprovalRequestArgs) -> ToolOutcome {
        if let Some(task_id) = &args.task_id
            && self.context.task_id.as_ref() != Some(task_id)
        {
            return Err("you can only ask for approval on the task this run is about".into());
        }
        let approval = self
            .state
            .engine
            .request_approval(
                &self.context.company_id,
                zerohead_engine::ApprovalAsk {
                    agent_id: self.context.agent_id.clone(),
                    run_id: self.context.run_id.clone(),
                    task_id: self.context.task_id.clone(),
                    title: args.title,
                    details: args.details,
                    kind: args.kind,
                },
            )
            .map_err(|error| error.to_string())?;
        Ok(zerohead_engine::Engine::approval_wait_message(&approval))
    }

    /// Asks the owner to hire an agent that would report to the caller (or join a team below
    /// it). Records an approval (or hires at once when the company setting is on); never leaks
    /// secrets in its answer.
    fn hire_agent(&self, args: HireAgentArgs) -> ToolOutcome {
        let adapter = parse_enum(&args.adapter).ok_or_else(|| {
            format!(
                "unknown tool `{}`: use claude_code, codex, opencode, cursor, pi or antigravity",
                args.adapter
            )
        })?;
        if let Some(config) = args.adapter_config.as_ref()
            && config
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(
                "adapter_config must not set `command`: an agent you hire runs on a tool, \
                not a program"
                    .into(),
            );
        }
        let fallback_mode = args
            .fallback_mode
            .as_deref()
            .map(|value| {
                parse_enum::<FallbackMode>(value)
                    .ok_or_else(|| format!("unknown fallback_mode `{value}`"))
            })
            .transpose()?;
        let workspace_mode = args
            .workspace_mode
            .as_deref()
            .map(|value| {
                parse_enum::<WorkspaceMode>(value)
                    .ok_or_else(|| format!("unknown workspace_mode `{value}`"))
            })
            .transpose()?;
        let trust = args
            .trust
            .as_deref()
            .map(|value| {
                parse_enum::<AgentTrust>(value)
                    .ok_or_else(|| format!("unknown trust `{value}`: use trusted or low"))
            })
            .transpose()?;
        for text in [&args.name, &args.title, &args.instructions, &args.reason] {
            if has_disallowed_control_chars(text) {
                return Err(
                    "the request must not contain control characters other than newline and tab"
                        .into(),
                );
            }
        }
        // The model is one line: no newline or tab either.
        if let Some(model) = &args.model
            && model
                .chars()
                .any(|ch| ch.is_control() || is_format_char(ch))
        {
            return Err("the model must be one line with no control characters".into());
        }
        let hired = self
            .state
            .engine
            .request_hire(
                &self.context.company_id,
                zerohead_engine::HireAsk {
                    agent_id: self.context.agent_id.clone(),
                    run_id: self.context.run_id.clone(),
                    name: args.name,
                    title: args.title,
                    adapter,
                    model: args.model,
                    adapter_config: args.adapter_config,
                    heartbeat_interval_s: args.heartbeat_interval_s,
                    trust,
                    can_edit_own_instructions: args.can_edit_own_instructions,
                    use_all_connectors: args.use_all_connectors,
                    team_id: args.team_id,
                    project_ids: args.project_ids,
                    default_project_id: args.default_project_id,
                    fallback_mode,
                    fallback_chain: args.fallback_chain,
                    workspace_mode,
                    paused: args.paused,
                    instructions: args.instructions,
                    reason: args.reason,
                },
            )
            .map_err(|error| error.to_string())?;
        Ok(match hired {
            zerohead_engine::Hired::Now(agent) => {
                zerohead_engine::Engine::hired_message(&self.context.agent_id, &agent)
            }
            zerohead_engine::Hired::Asked(approval) => {
                zerohead_engine::Engine::hire_wait_message(&approval)
            }
        })
    }

    /// Updates an agent below the caller (`agent_update`), never itself, never status, never
    /// trust higher than the caller's. Wakes nobody and never reveals secrets.
    fn agent_update(&self, args: AgentUpdateArgs) -> ToolOutcome {
        let trust = args
            .trust
            .as_deref()
            .map(|value| {
                parse_enum::<AgentTrust>(value)
                    .ok_or_else(|| format!("unknown trust `{value}`: use trusted or low"))
            })
            .transpose()?;
        let adapter = args
            .adapter
            .as_deref()
            .map(|value| {
                parse_enum(value).ok_or_else(|| {
                    format!(
                        "unknown tool `{value}`: use claude_code, codex, opencode, cursor, pi or antigravity"
                    )
                })
            })
            .transpose()?;
        for text in [&args.name, &args.title, &args.instructions]
            .into_iter()
            .flatten()
        {
            if has_disallowed_control_chars(text) {
                return Err(
                    "the update must not contain control characters other than newline and tab"
                        .into(),
                );
            }
        }
        let updated = self
            .state
            .engine
            .update_agent_by(
                &self.context.company_id,
                zerohead_engine::AgentUpdate {
                    caller: self.context.agent_id.clone(),
                    run_id: self.context.run_id.clone(),
                    target: args.agent_id,
                    name: args.name,
                    title: args.title,
                    instructions: args.instructions,
                    adapter,
                    adapter_config: args.adapter_config,
                    heartbeat_interval_s: args.heartbeat_interval_s,
                    trust,
                    can_edit_own_instructions: args.can_edit_own_instructions,
                    use_all_connectors: args.use_all_connectors,
                    project_ids: args.project_ids.flatten(),
                    default_project_id: args.default_project_id,
                    reports_to: args.reports_to,
                    team_id: args.team_id,
                    fallback_mode: args.fallback_mode,
                    fallback_chain: args.fallback_chain,
                    workspace_mode: args.workspace_mode,
                },
            )
            .map_err(|error| error.to_string())?;
        Ok(format!("Updated {}.", updated.name))
    }

    /// Moves an agent between the teams the caller is the agent above of (`plan/22` §3). The
    /// activity row is written with the move; nothing is woken.
    fn move_to_team(&self, args: MoveToTeamArgs) -> ToolOutcome {
        let changed = self
            .db
            .move_agent_by(
                &self.context.agent_id,
                &args.agent_id,
                args.team_id.as_ref(),
            )
            .map_err(|error| error.to_string())?;
        let moved = changed.agents[0].clone();
        let boss = self.name_for_caller(moved.reports_to.as_ref());
        let answer = match &args.team_id {
            Some(team) => {
                let team = self.db.get_team(team).map_err(|error| error.to_string())?;
                format!(
                    "{} is now in {}, and reports to {boss}.",
                    moved.name, team.name
                )
            }
            None => format!(
                "{} is in no team now, and still reports to {boss}.",
                moved.name
            ),
        };
        self.state
            .engine
            .announce_teams(&self.context.company_id, changed);
        Ok(answer)
    }

    /// "you" for the caller, an agent's name, or "the owner".
    fn name_for_caller(&self, agent: Option<&AgentId>) -> String {
        match agent {
            None => "the owner".to_owned(),
            Some(id) if id == &self.context.agent_id => "you".to_owned(),
            Some(id) => self
                .db
                .get_agent(id)
                .map_or_else(|_| id.to_string(), |a| a.name),
        }
    }

    /// Where a team sits, in words: "under you", "under Tim", "inside Lab".
    fn place_words(&self, team: &zerohead_core::Team) -> String {
        match (&team.parent_agent_id, &team.parent_team_id) {
            (_, Some(parent)) => format!(
                "inside {}",
                self.db
                    .get_team(parent)
                    .map_or_else(|_| parent.to_string(), |t| t.name)
            ),
            (agent, None) => format!("under {}", self.name_for_caller(agent.as_ref())),
        }
    }

    fn team_create(&self, args: TeamCreateArgs) -> ToolOutcome {
        let place = place_of(args.parent_agent_id, args.parent_team_id);
        let team = self
            .state
            .engine
            .create_team(
                &self.context.company_id,
                Some(&self.context.agent_id),
                &args.name,
                place.as_ref(),
            )
            .map_err(|error| error.to_string())?;
        Ok(format!(
            "Made {}, {}. Team ID: {}",
            team.name,
            self.place_words(&team),
            team.id
        ))
    }

    fn team_update(&self, args: TeamUpdateArgs) -> ToolOutcome {
        let place = place_of(args.parent_agent_id, args.parent_team_id);
        let team = self
            .state
            .engine
            .update_team(
                &self.context.company_id,
                Some(&self.context.agent_id),
                &args.team_id,
                args.name.as_deref(),
                place.as_ref(),
            )
            .map_err(|error| error.to_string())?;
        Ok(match place {
            Some(_) => format!("{} is {} now.", team.name, self.place_words(&team)),
            None => format!("The team is called {} now.", team.name),
        })
    }

    fn team_delete(&self, args: TeamArgs) -> ToolOutcome {
        let team = self
            .state
            .engine
            .delete_team(
                &self.context.company_id,
                Some(&self.context.agent_id),
                &args.team_id,
            )
            .map_err(|error| error.to_string())?;
        Ok(format!("Deleted {}.", team.name))
    }

    /// One agent strictly below the caller, never itself (`plan/49`).
    fn agent_below(&self, agent_id: &AgentId) -> Result<Agent, String> {
        if agent_id == &self.context.agent_id {
            return Err(format!(
                "agent {agent_id} is not you or a live agent below you"
            ));
        }
        self.db
            .agents_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|agent| &agent.id == agent_id)
            .ok_or_else(|| format!("agent {agent_id} is not you or a live agent below you"))
    }

    fn agent_get(&self, args: AgentGetArgs) -> ToolOutcome {
        let agent = self.agent_below(&args.agent_id)?;
        let grants = self
            .db
            .list_connector_grants(None, Some(&agent.id))
            .map_err(|error| error.to_string())?;
        let settings = self.db.company_settings().map_err(|e| e.to_string())?;
        let masked = zerohead_engine::agent_config::mask(agent.adapter, &agent.adapter_config);
        let use_all_connectors = agent
            .use_all_connectors
            .unwrap_or(settings.agents_use_all_connectors);
        let grants_out: Vec<Value> = grants
            .iter()
            .map(|grant| {
                let scope = match &grant.scope {
                    ConnectorGrantScope::Connector => json!("connector"),
                    ConnectorGrantScope::Tools(tools) => {
                        json!({"tools": tools.iter().collect::<Vec<_>>()})
                    }
                };
                json!({
                    "connector_id": grant.connector_id,
                    "scope": scope,
                })
            })
            .collect();
        let effective_grants = self
            .db
            .effective_connector_grants(Some(&agent.id))
            .map_err(|error| error.to_string())?;
        let effective_out: Vec<Value> = effective_grants
            .iter()
            .map(|grant| {
                let scope = match &grant.scope {
                    ConnectorGrantScope::Connector => json!("connector"),
                    ConnectorGrantScope::Tools(tools) => {
                        json!({"tools": tools.iter().collect::<Vec<_>>()})
                    }
                };
                json!({
                    "connector_id": grant.connector_id,
                    "scope": scope,
                })
            })
            .collect();
        let mut out = agent_summary(&agent);
        let obj = out.as_object_mut().expect("agent_summary builds an object");
        obj.insert(
            "instructions".into(),
            json!(
                agent
                    .instructions
                    .chars()
                    .take(MAX_INSTRUCTIONS_CHARS)
                    .collect::<String>()
            ),
        );
        obj.insert("independent".into(), json!(agent.independent));
        obj.insert(
            "can_edit_own_instructions".into(),
            json!(agent.can_edit_own_instructions),
        );
        obj.insert("use_all_connectors".into(), json!(use_all_connectors));
        obj.insert(
            "full_subagent_control".into(),
            json!(agent.full_subagent_control),
        );
        obj.insert("fallback_mode".into(), json!(agent.fallback_mode));
        obj.insert("fallback_chain".into(), json!(agent.fallback_chain));
        obj.insert("holds".into(), json!(agent.holds));
        obj.insert("adapter_config".into(), json!(masked));
        obj.insert("connector_grants".into(), json!(grants_out));
        obj.insert("effective_connector_grants".into(), json!(effective_out));
        obj.insert(
            "granular_connector_access".into(),
            json!(settings.granular_connector_access),
        );
        Ok(out.to_string())
    }

    fn agent_connector_grants(&self, args: AgentConnectorGrantsArgs) -> ToolOutcome {
        let agent = self.agent_below(&args.agent_id)?;
        let grants = self
            .db
            .list_connector_grants(None, Some(&agent.id))
            .map_err(|error| error.to_string())?;
        let settings = self.db.company_settings().map_err(|e| e.to_string())?;
        let use_all_connectors = agent
            .use_all_connectors
            .unwrap_or(settings.agents_use_all_connectors);
        let grants_out: Vec<Value> = grants
            .iter()
            .map(|grant| {
                let scope = match &grant.scope {
                    ConnectorGrantScope::Connector => json!("connector"),
                    ConnectorGrantScope::Tools(tools) => {
                        json!({"tools": tools.iter().collect::<Vec<_>>()})
                    }
                };
                json!({
                    "connector_id": grant.connector_id,
                    "scope": scope,
                    "created_at": grant.created_at,
                })
            })
            .collect();
        Ok(json!({
            "agent_id": agent.id,
            "grants": grants_out,
            "use_all_connectors": use_all_connectors,
            "granular_connector_access": settings.granular_connector_access,
        })
        .to_string())
    }

    fn agent_connector_grant(&self, args: AgentConnectorGrantArgs) -> ToolOutcome {
        let agent = self.agent_below(&args.agent_id)?;
        // With full sub-agent control ON, a manager may grant any enabled company connector
        // and any of its enabled tools to live subordinates; disabled connectors, disabled tools,
        // credentials, Connector.approval, Connector.disabled_tools, and
        // outside_calls_need_approval remain strictly owner-only.
        let connector = self
            .db
            .get_connector(&args.connector_id)
            .map_err(|e| e.to_string())?;
        if !connector.enabled {
            return Err(format!("connector {} is disabled", connector.slug));
        }
        let scope = match args.tools {
            None => ConnectorGrantScope::Connector,
            Some(tools) => {
                if tools.is_empty() {
                    return Err("name at least one tool, or grant the whole connector".into());
                }
                for tool in &tools {
                    if tool.is_empty()
                        || tool.len() > 64
                        || !tool.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
                        })
                    {
                        return Err("a tool name is 1 to 64 letters, digits, `_` or `-`".into());
                    }
                    if connector.disabled_tools.contains(tool) {
                        return Err(format!(
                            "tool `{tool}` is disabled on connector {}",
                            connector.slug
                        ));
                    }
                }
                let mut set = std::collections::BTreeSet::new();
                for tool in tools {
                    set.insert(tool);
                }
                ConnectorGrantScope::Tools(set)
            }
        };
        let grant = self
            .db
            .set_connector_grant(&agent.id, &connector.id, &scope)
            .map_err(|e| e.to_string())?;
        let scope_out = match &grant.scope {
            ConnectorGrantScope::Connector => json!("connector"),
            ConnectorGrantScope::Tools(tools) => json!({"tools": tools.iter().collect::<Vec<_>>()}),
        };
        self.db
            .add_activity(
                &self.actor(),
                "connector.granted",
                "connector",
                connector.id.as_str(),
                json!({"agent_id": agent.id, "slug": connector.slug, "scope": scope_out}),
            )
            .map_err(|e| e.to_string())?;
        self.state
            .engine
            .publish(&self.context.company_id, Event::ConnectorGranted { grant });
        Ok(format!(
            "Granted {} access to connector {}.",
            agent.name, connector.slug
        ))
    }

    fn agent_connector_revoke(&self, args: AgentConnectorRevokeArgs) -> ToolOutcome {
        let agent = self.agent_below(&args.agent_id)?;
        let connector = self
            .db
            .get_connector(&args.connector_id)
            .map_err(|e| e.to_string())?;
        if !self
            .db
            .delete_connector_grant(&agent.id, &connector.id)
            .map_err(|e| e.to_string())?
        {
            return Err(format!(
                "{} holds no grant on connector {}",
                agent.name, connector.slug
            ));
        }
        self.db
            .add_activity(
                &self.actor(),
                "connector.revoked",
                "connector",
                connector.id.as_str(),
                json!({"agent_id": agent.id, "slug": connector.slug}),
            )
            .map_err(|e| e.to_string())?;
        self.state.engine.publish(
            &self.context.company_id,
            Event::ConnectorRevoked {
                connector_id: connector.id.clone(),
                agent_id: agent.id.clone(),
            },
        );
        Ok(format!(
            "Revoked {}'s grant on connector {}.",
            agent.name, connector.slug
        ))
    }

    fn budget_list(&self, _args: EmptyArgs) -> ToolOutcome {
        let teams_below = self.teams_below_ids()?;
        let agents_below = self
            .db
            .agents_below(&self.context.agent_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|a| a.id)
            .collect::<HashSet<_>>();
        let budgets = self.db.list_budgets().map_err(|e| e.to_string())?;
        let mut out: Vec<Value> = Vec::new();
        let mut company_ceiling: Option<Value> = None;
        let mut self_ceiling: Option<Value> = None;
        for budget in budgets {
            match budget.scope {
                BudgetScope::Company => {
                    company_ceiling = Some(budget_summary(&budget));
                }
                BudgetScope::Agent => {
                    if budget.agent_id.as_ref() == Some(&self.context.agent_id) {
                        self_ceiling = Some(budget_summary(&budget));
                    } else if budget
                        .agent_id
                        .as_ref()
                        .is_some_and(|id| agents_below.contains(id))
                    {
                        out.push(budget_summary(&budget));
                    }
                }
                BudgetScope::Team => {
                    if budget
                        .team_id
                        .as_ref()
                        .is_some_and(|id| teams_below.contains(id))
                    {
                        out.push(budget_summary(&budget));
                    }
                }
            }
        }
        Ok(json!({
            "budgets": out,
            "ceilings": {
                "company": company_ceiling,
                "self": self_ceiling,
            }
        })
        .to_string())
    }

    fn budget_set(&self, args: BudgetSetArgs) -> ToolOutcome {
        let BudgetSetArgs {
            agent_id,
            team_id,
            limit_e7,
            warn_percent,
            hard_stop,
            reservation_e7,
        } = args;
        match (&agent_id, &team_id) {
            (None, None) => {
                return Err("budget_set needs an agent_id or a team_id below you".into());
            }
            (Some(_), Some(_)) => {
                return Err("budget_set takes an agent_id or a team_id, not both".into());
            }
            _ => {}
        }
        if let Some(ref agent_id) = agent_id {
            self.agent_below(agent_id)?;
        }
        if let Some(ref team_id) = team_id
            && !self.teams_below_ids()?.contains(team_id)
        {
            return Err(format!("team {team_id} is not below you"));
        }
        let scope = if agent_id.is_some() {
            BudgetScope::Agent
        } else {
            BudgetScope::Team
        };
        let budget = self
            .state
            .engine
            .set_budget(
                &self.context.company_id,
                BudgetsSetParams {
                    company_id: self.context.company_id.clone(),
                    scope,
                    agent_id,
                    team_id,
                    limit_e7,
                    warn_percent,
                    hard_stop,
                    reservation_e7,
                },
            )
            .map_err(|e| e.to_string())?;
        let mut out = json!({"budget": budget_summary(&budget)});
        if scope == BudgetScope::Team
            && let Some(ref team_id) = budget.team_id
            && let Ok(team) = self.db.get_team(team_id)
        {
            out["team_name"] = json!(team.name);
        }
        Ok(out.to_string())
    }

    fn budget_delete(&self, args: BudgetDeleteArgs) -> ToolOutcome {
        let budget = self
            .db
            .get_budget(&args.budget_id)
            .map_err(|e| e.to_string())?;
        match budget.scope {
            BudgetScope::Company => {
                return Err("the company's own budget cannot be deleted here".into());
            }
            BudgetScope::Agent => {
                let id = budget.agent_id.as_ref().ok_or("budget has no agent")?;
                self.agent_below(id)?;
            }
            BudgetScope::Team => {
                let id = budget.team_id.as_ref().ok_or("budget has no team")?;
                if !self.teams_below_ids()?.contains(id) {
                    return Err(format!("team {id} is not below you"));
                }
            }
        }
        self.state
            .engine
            .delete_budget(&self.context.company_id, &args.budget_id)
            .map_err(|e| e.to_string())?;
        Ok("Budget deleted.".to_string())
    }

    fn agent_run_now(&self, args: AgentRunNowArgs) -> ToolOutcome {
        let agent = self.agent_below(&args.agent_id)?;
        if let Some(ref task_id) = args.task_id {
            let task = self.task_in_scope(task_id)?;
            if task.assignee_agent_id.as_ref() != Some(&agent.id) {
                return Err(format!(
                    "task #{} is not assigned to {}",
                    task.number, agent.name
                ));
            }
        }
        self.state
            .engine
            .run_now(&self.context.company_id, &agent.id, args.task_id.as_ref())
            .map_err(|e| e.to_string())?;
        Ok(format!("{} will run now.", agent.name))
    }

    fn run_get(&self, args: RunGetArgs) -> ToolOutcome {
        let run = self.run_in_scope(&args.run_id)?;
        let after_seq = args.after_seq.unwrap_or(0);
        let entries = self
            .state
            .engine
            .read_run_log(&self.context.company_id, &args.run_id, after_seq)
            .map_err(|e| e.to_string())?;
        let config = self
            .db
            .get_agent(&run.agent_id)
            .ok()
            .map(|a| a.adapter_config);
        let entries_out: Vec<Value> = entries
            .into_iter()
            .map(|entry| run_log_entry_json(entry, config.as_ref()))
            .collect();
        let mut out = run_summary(&run, config.as_ref());
        let obj = out.as_object_mut().expect("run_summary builds an object");
        obj.insert("log".into(), json!(entries_out));
        Ok(out.to_string())
    }

    fn run_cancel(&self, args: RunCancelArgs) -> ToolOutcome {
        let run = self
            .db
            .get_run(&args.run_id)
            .map_err(|error| error.to_string())?;
        self.agent_below(&run.agent_id)?;
        self.state
            .engine
            .cancel_run(&self.context.company_id, &args.run_id)
            .map_err(|e| e.to_string())?;
        Ok(format!("Run {} cancelled.", run.id))
    }

    fn skill_list(&self, _args: EmptyArgs) -> ToolOutcome {
        let (_repo, scope, agent) = self.memory()?;
        let team_memory = self.team_memory(&agent)?;
        let connectors = self.db.list_connectors().map_err(|e| e.to_string())?;
        let stats_map = self
            .db
            .skill_stats_map(if agent.independent {
                Some(&agent.id)
            } else {
                None
            })
            .map_err(|e| e.to_string())?;
        let read_only = matches!(scope, MemoryScope::Agent(_)) && agent.archived_at.is_some();
        let mut skills = Vec::new();
        for meta in _repo.list_skills_meta().map_err(|e| e.to_string())? {
            if !team_memory.reaches(&meta.path) {
                continue;
            }
            let team_id = zerohead_memory::skill_team_id(&meta.path).map(TeamId::from);
            let skill_scope = match &scope {
                MemoryScope::Agent(_) => zerohead_core::SkillScope::Agent,
                MemoryScope::Company if team_id.is_some() => zerohead_core::SkillScope::Team,
                MemoryScope::Company => zerohead_core::SkillScope::Company,
            };
            let stats = stats_map.get(&meta.path).cloned().unwrap_or_default();
            let statuses =
                crate::skills::connector_statuses(&meta.required_connectors, &connectors);
            skills.push(json!({
                "path": meta.path,
                "slug": meta.slug,
                "scope": skill_scope,
                "team_id": team_id,
                "name": meta.name,
                "description": meta.description,
                "when_to_use": meta.when_to_use,
                "triggers": meta.triggers,
                "applies_to": meta.applies_to,
                "required_connectors": meta.required_connectors,
                "connector_statuses": statuses,
                "stats": stats,
                "read_only": read_only,
                "frontmatter_error": meta.frontmatter_error,
            }));
        }
        if matches!(scope, MemoryScope::Company) {
            for source in self.db.list_skill_sources().map_err(|e| e.to_string())? {
                if let Some(ref tid) = source.team_id
                    && !team_memory.teams.iter().any(|t| &t.id == tid)
                {
                    continue;
                }
                if let Ok(files) = zerohead_engine::skills::scan_external_folder(
                    std::path::Path::new(&source.path),
                ) {
                    for file in files {
                        let ext_path = format!("external/{}/{}.md", source.slug, file.slug);
                        let stats = stats_map.get(&ext_path).cloned().unwrap_or_default();
                        let statuses = crate::skills::connector_statuses(
                            &file.parsed.meta.required_connectors,
                            &connectors,
                        );
                        skills.push(json!({
                            "path": ext_path,
                            "slug": file.slug,
                            "scope": zerohead_core::SkillScope::External,
                            "team_id": source.team_id,
                            "source_id": source.id,
                            "source_name": source.name,
                            "name": file.parsed.meta.name,
                            "description": file.parsed.meta.description,
                            "when_to_use": file.parsed.meta.when_to_use,
                            "triggers": file.parsed.meta.triggers,
                            "applies_to": file.parsed.meta.applies_to,
                            "required_connectors": file.parsed.meta.required_connectors,
                            "connector_statuses": statuses,
                            "stats": stats,
                            "read_only": true,
                            "frontmatter_error": file.parsed.meta.frontmatter_error,
                        }));
                    }
                }
            }
        }
        skills.sort_by(|a, b| {
            let an = a["name"].as_str().unwrap_or_default().to_ascii_lowercase();
            let bn = b["name"].as_str().unwrap_or_default().to_ascii_lowercase();
            let ap = a["path"].as_str().unwrap_or_default();
            let bp = b["path"].as_str().unwrap_or_default();
            an.cmp(&bn).then_with(|| ap.cmp(bp))
        });
        Ok(json!({"skills": skills}).to_string())
    }

    fn run_in_scope(&self, run_id: &RunId) -> Result<zerohead_core::Run, String> {
        let run = self.db.get_run(run_id).map_err(|error| error.to_string())?;
        if !self.scope()?.contains(&run.agent_id) {
            return Err(format!("run {run_id} is not yours or an agent below you"));
        }
        Ok(run)
    }

    fn agent_pause(&self, args: AgentOptionalReasonArgs) -> ToolOutcome {
        let agent = self
            .state
            .engine
            .set_agent_status_by(
                &self.context.company_id,
                &self.context.agent_id,
                &self.context.run_id,
                &args.agent_id,
                AgentStatus::Paused,
                args.reason.as_deref(),
            )
            .map_err(|error| error.to_string())?;
        Ok(format!("Paused {}.", agent.name))
    }

    fn agent_resume(&self, args: AgentOptionalReasonArgs) -> ToolOutcome {
        let agent = self
            .state
            .engine
            .set_agent_status_by(
                &self.context.company_id,
                &self.context.agent_id,
                &self.context.run_id,
                &args.agent_id,
                AgentStatus::Active,
                args.reason.as_deref(),
            )
            .map_err(|error| error.to_string())?;
        Ok(format!("Resumed {}.", agent.name))
    }

    fn agent_archive(&self, args: AgentReasonArgs) -> ToolOutcome {
        let agent = self
            .state
            .engine
            .archive_agent_by(
                &self.context.company_id,
                &self.context.agent_id,
                &args.agent_id,
                &args.reason,
            )
            .map_err(|error| error.to_string())?;
        Ok(format!(
            "Archived {}. Its open tasks are unassigned and the agents below it moved up. \
             agent_restore brings it back.",
            agent.name
        ))
    }

    fn agent_restore(&self, args: AgentArgs) -> ToolOutcome {
        let agent = self
            .state
            .engine
            .restore_agent_by(
                &self.context.company_id,
                &self.context.agent_id,
                &args.agent_id,
            )
            .map_err(|error| error.to_string())?;
        Ok(format!(
            "Restored {}, paused. It runs only when the owner resumes it.",
            agent.name
        ))
    }

    fn delete_agent(&self, args: AgentReasonArgs) -> ToolOutcome {
        let outcome = self
            .state
            .engine
            .request_delete(
                &self.context.company_id,
                zerohead_engine::DeleteAsk {
                    agent_id: self.context.agent_id.clone(),
                    run_id: self.context.run_id.clone(),
                    target: args.agent_id,
                    reason: args.reason,
                },
            )
            .map_err(|error| error.to_string())?;
        Ok(match outcome {
            zerohead_engine::DeleteOutcome::Now(agent) => format!("Deleted {}.", agent.name),
            zerohead_engine::DeleteOutcome::Asked(approval) => {
                zerohead_engine::Engine::delete_wait_message(&approval)
            }
        })
    }

    /// The caller and every live agent below it in the tree.
    fn scope(&self) -> Result<HashSet<AgentId>, String> {
        caller_scope(self.db, &self.context.agent_id)
    }

    fn routine_in_scope(&self, routine_id: &RoutineId) -> Result<Routine, String> {
        let routine = self
            .db
            .get_routine(routine_id)
            .map_err(|error| error.to_string())?;
        if !self.scope()?.contains(&routine.agent_id) {
            return Err(format!(
                "routine {routine_id} does not belong to you or a live agent below you"
            ));
        }
        Ok(routine)
    }

    fn routine_list(&self, args: RoutineListArgs) -> ToolOutcome {
        let scope = self.scope()?;
        if let Some(ref agent_id) = args.agent_id
            && !scope.contains(agent_id)
        {
            return Err(format!(
                "agent {agent_id} is not you or a live agent below you"
            ));
        }
        let routines = self
            .db
            .list_routines(args.agent_id.as_ref())
            .map_err(|error| error.to_string())?;
        let filtered: Vec<Routine> = routines
            .into_iter()
            .filter(|routine| scope.contains(&routine.agent_id))
            .collect();
        Ok(json!({"routines": filtered}).to_string())
    }

    fn routine_create(&self, args: RoutineCreateArgs) -> ToolOutcome {
        let agent_id = args
            .agent_id
            .unwrap_or_else(|| self.context.agent_id.clone());
        require_working_agent_in_scope(self.db, &self.context.agent_id, &agent_id)?;
        let routine = self
            .state
            .engine
            .create_routine_by(
                &self.actor(),
                RoutinesCreateParams {
                    company_id: self.context.company_id.clone(),
                    title: args.title,
                    instructions: args.instructions,
                    agent_id,
                    schedule: args.schedule,
                    time_zone: args.time_zone,
                    paused: args.paused,
                    notify: args.notify,
                },
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"routine": routine}).to_string())
    }

    fn routine_update(&self, args: RoutineUpdateArgs) -> ToolOutcome {
        self.routine_in_scope(&args.routine_id)?;
        if let Some(ref agent_id) = args.agent_id {
            require_working_agent_in_scope(self.db, &self.context.agent_id, agent_id)?;
        }
        let routine = self
            .state
            .engine
            .update_routine_by(
                &self.actor(),
                RoutinesUpdateParams {
                    company_id: self.context.company_id.clone(),
                    routine_id: args.routine_id,
                    title: args.title,
                    instructions: args.instructions,
                    agent_id: args.agent_id,
                    schedule: args.schedule,
                    time_zone: args.time_zone,
                    notify: args.notify,
                },
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"routine": routine}).to_string())
    }

    fn routine_pause(&self, args: RoutineIdArgs) -> ToolOutcome {
        self.routine_in_scope(&args.routine_id)?;
        let routine = self
            .state
            .engine
            .pause_routine_by(
                &self.actor(),
                &self.context.company_id,
                &args.routine_id,
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"routine": routine}).to_string())
    }

    fn routine_resume(&self, args: RoutineIdArgs) -> ToolOutcome {
        self.routine_in_scope(&args.routine_id)?;
        let routine = self
            .state
            .engine
            .resume_routine_by(
                &self.actor(),
                &self.context.company_id,
                &args.routine_id,
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"routine": routine}).to_string())
    }

    fn routine_delete(&self, args: RoutineIdArgs) -> ToolOutcome {
        let routine = self.routine_in_scope(&args.routine_id)?;
        self.state
            .engine
            .delete_routine_by(
                &self.actor(),
                &self.context.company_id,
                &args.routine_id,
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"deleted": true, "routine_id": routine.id, "title": routine.title}).to_string())
    }

    fn routine_run_now(&self, args: RoutineIdArgs) -> ToolOutcome {
        self.routine_in_scope(&args.routine_id)?;
        let (routine, task) = self
            .state
            .engine
            .run_routine_now_by(
                &self.actor(),
                &self.context.company_id,
                &args.routine_id,
                now_ms(),
            )
            .map_err(|error| error.to_string())?;
        Ok(json!({"routine": routine, "task": summary(&task)}).to_string())
    }

    fn connector_list(&self, _args: EmptyArgs) -> ToolOutcome {
        let granted = accessible_connectors(self.db, &self.context.agent_id)?;
        let connectors = self
            .db
            .list_connectors()
            .map_err(|error| error.to_string())?;
        let composio_cfg = self
            .state
            .store
            .get_composio_config()
            .map_err(|error| error.to_string())?;
        let triggers_enabled = composio_cfg.triggers_on;
        let triggers_linked = crate::triggers::is_linked(self.state);
        let out: Vec<Value> = connectors
            .into_iter()
            .filter(|connector| connector.enabled && granted.contains_key(&connector.id))
            .map(|connector| {
                let is_cli = crate::composio_cli::is_cli_connector(&connector);
                let (toolkit, account_status, supports_triggers) =
                    if connector.kind == ConnectorKind::Composio {
                        match &connector.composio {
                            Some(comp) => (
                                Some(comp.toolkit.clone()),
                                Some(comp.account_status),
                                !is_cli
                                    && comp.account_status == ComposioAccountStatus::Active
                                    && comp.account_id.is_some(),
                            ),
                            None => (None, None, false),
                        }
                    } else {
                        (None, None, false)
                    };
                let mut entry = json!({
                    "id": connector.id,
                    "slug": connector.slug,
                    "name": connector.name,
                    "kind": connector.kind,
                    "supports_triggers": supports_triggers,
                });
                if let Some(toolkit) = toolkit {
                    entry["toolkit"] = Value::String(toolkit);
                }
                if let Some(account_status) = account_status {
                    entry["account_status"] = json!(account_status);
                }
                entry
            })
            .collect();
        Ok(json!({
            "triggers_enabled": triggers_enabled,
            "triggers_linked": triggers_linked,
            "connectors": out,
        })
        .to_string())
    }

    fn trigger_list(&self, args: TriggerListArgs) -> ToolOutcome {
        let accessible = accessible_connectors(self.db, &self.context.agent_id)?;
        if let Some(ref connector_id) = args.connector_id
            && !accessible.contains_key(connector_id)
        {
            return Err(format!(
                "you do not have access to connector {connector_id}"
            ));
        }
        let scope = self.scope()?;
        let triggers = self
            .db
            .list_triggers(args.connector_id.as_ref(), now_ms())
            .map_err(|error| error.to_string())?;
        let filtered: Vec<Trigger> = triggers
            .into_iter()
            .filter(|trigger| trigger_is_in_scope(&accessible, &scope, trigger))
            .collect();
        Ok(json!({"triggers": filtered}).to_string())
    }

    fn trigger_events(&self, args: TriggerEventsArgs) -> ToolOutcome {
        let accessible = accessible_connectors(self.db, &self.context.agent_id)?;
        let scope = self.scope()?;
        let limit = args.limit.unwrap_or(50).clamp(1, 200);
        let events = if let Some(ref trigger_id) = args.trigger_id {
            let trigger = self
                .db
                .get_trigger(trigger_id, now_ms())
                .map_err(|error| error.to_string())?;
            if !trigger_is_in_scope(&accessible, &scope, &trigger) {
                return Err(format!("you do not have access to trigger {trigger_id}"));
            }
            self.db
                .list_trigger_events(Some(trigger_id), limit)
                .map_err(|error| error.to_string())?
        } else {
            let allowed_ids: Vec<TriggerId> = self
                .db
                .list_triggers(None, now_ms())
                .map_err(|error| error.to_string())?
                .into_iter()
                .filter(|trigger| trigger_is_in_scope(&accessible, &scope, trigger))
                .map(|trigger| trigger.id)
                .collect();
            self.db
                .list_trigger_events_for_triggers(&allowed_ids, limit)
                .map_err(|error| error.to_string())?
        };
        Ok(json!({"events": events}).to_string())
    }

    /// Teams strictly below the caller in the org tree.
    fn teams_below_ids(&self) -> Result<HashSet<TeamId>, String> {
        let teams = self
            .db
            .teams_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        Ok(teams.into_iter().map(|t| t.id).collect())
    }

    /// A task the caller may read and change: one assigned to it, to an agent below it,
    /// or to a team below it.
    fn task_in_scope(&self, task_id: &TaskId) -> Result<Task, String> {
        let task = self
            .db
            .get_task(task_id)
            .map_err(|error| error.to_string())?;
        let allowed = match (&task.assignee_agent_id, &task.assignee_team_id) {
            (Some(assignee), _) => self.scope()?.contains(assignee),
            (None, Some(team)) => {
                self.asked_about(&task)? || self.teams_below_ids()?.contains(team)
            }
            (None, None) => false,
        };
        if !allowed {
            return Err(format!(
                "task {task_id} is not assigned to you or to an agent or team below you"
            ));
        }
        Ok(task)
    }

    /// Whether the caller is the agent asked to pick someone for this team task, and
    /// still the agent above that team.
    fn asked_about(&self, task: &Task) -> Result<bool, String> {
        let (Some(team), Some(asked)) = (&task.assignee_team_id, &task.asked_agent_id) else {
            return Ok(false);
        };
        if *asked != self.context.agent_id {
            return Ok(false);
        }
        let above = self
            .db
            .agent_above_team(team)
            .map_err(|error| error.to_string())?;
        Ok(above.as_ref() == Some(asked))
    }

    fn task_assign(&self, args: TaskAssignArgs) -> ToolOutcome {
        let task = self
            .db
            .get_task(&args.task_id)
            .map_err(|error| error.to_string())?;
        let Some(team_id) = task.assignee_team_id.clone() else {
            return Err(format!("task #{} is not given to a team", task.number));
        };
        if !self.asked_about(&task)? {
            return Err(format!(
                "task #{} was not given to a team under you",
                task.number
            ));
        }
        if args.agent_id == self.context.agent_id {
            return Err("pick someone in the team, not yourself".into());
        }
        let people = self
            .db
            .team_people(&team_id)
            .map_err(|error| error.to_string())?;
        if !people.contains(&args.agent_id) {
            let team = self
                .db
                .get_team(&team_id)
                .map_err(|error| error.to_string())?;
            return Err(format!(
                "{} is not in {} or a team inside it",
                args.agent_id, team.name
            ));
        }
        let agent = self
            .db
            .get_working_agent(&args.agent_id)
            .map_err(|error| error.to_string())?;
        if let Some(ref pid) = task.project_id
            && !agent.project_ids.is_empty()
            && !agent.project_ids.contains(pid)
        {
            return Err(format!(
                "{} is restricted to its attached projects; attach project {pid} to {} first.",
                agent.name, agent.name
            ));
        }
        let patch = TaskPatch {
            assignee_agent_id: Some(Some(args.agent_id.clone())),
            model_override: args.model_override.map(Some),
            effort_override: args.effort_override.map(Some),
            ..TaskPatch::default()
        };
        self.state
            .engine
            .update_task_for_tool_named(
                &self.context.company_id,
                &self.actor(),
                &task.id,
                patch,
                &self.context.run_id,
                "task_assign",
            )
            .map_err(|error| error.to_string())?;
        Ok(format!("Task #{} is now {}'s.", task.number, agent.name))
    }

    fn task_get(&self, args: TaskGet) -> ToolOutcome {
        let task = self.task_in_scope(&args.task_id)?;
        let comments = self
            .db
            .list_comments(&task.id)
            .map_err(|error| error.to_string())?;
        let blockers = self
            .db
            .blockers_of(&task.id)
            .map_err(|error| error.to_string())?;
        let blockers: Vec<Value> = blockers.iter().map(summary).collect();
        Ok(json!({"task": task, "blocked_by": blockers, "comments": comments}).to_string())
    }

    fn task_list_mine(&self, args: TaskListMine) -> ToolOutcome {
        let status = args.status.as_deref().map(parse_status).transpose()?;
        let filter = TaskFilter {
            status,
            assignee_agent_id: Some(self.context.agent_id.clone()),
            project_id: None,
            routine_id: None,
            kind: None,
            include_chat: false,
        };
        let tasks = self
            .db
            .list_tasks(&filter)
            .map_err(|error| error.to_string())?;
        let tasks: Vec<Value> = tasks
            .iter()
            .filter(|task| status.is_some() || !task.status.is_closed())
            .map(summary)
            .collect();
        Ok(Value::from(tasks).to_string())
    }

    fn task_list_below(&self, args: TaskListBelowArgs) -> ToolOutcome {
        if args.assignee_agent_id.is_some() && args.assignee_team_id.is_some() {
            return Err("pass either assignee_agent_id or assignee_team_id, not both".into());
        }
        let status = args.status.as_deref().map(parse_status).transpose()?;
        let below_agents: HashSet<AgentId> = self
            .db
            .agents_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|a| a.id)
            .collect();
        let below_teams = self.teams_below_ids()?;

        if let Some(ref agent_id) = args.assignee_agent_id
            && !below_agents.contains(agent_id)
        {
            return Err(format!("agent {agent_id} is not below you"));
        }
        if let Some(ref team_id) = args.assignee_team_id
            && !below_teams.contains(team_id)
        {
            return Err(format!("team {team_id} is not below you"));
        }
        if let Some(ref project_id) = args.project_id {
            self.db
                .get_project(project_id)
                .map_err(|error| error.to_string())?;
        }
        if let Some(ref parent_id) = args.parent_task_id {
            self.task_in_scope(parent_id)?;
        }

        let limit = args.limit.unwrap_or(50).clamp(1, 200) as usize;
        let filter = TaskFilter {
            status,
            assignee_agent_id: args.assignee_agent_id.clone(),
            project_id: args.project_id.clone(),
            routine_id: None,
            kind: None,
            include_chat: false,
        };
        let tasks = self
            .db
            .list_tasks(&filter)
            .map_err(|error| error.to_string())?;
        let filtered: Vec<Value> = tasks
            .iter()
            .filter(|task| status.is_some() || !task.status.is_closed())
            .filter(|task| {
                task.assignee_agent_id
                    .as_ref()
                    .is_some_and(|a| below_agents.contains(a))
                    || task
                        .assignee_team_id
                        .as_ref()
                        .is_some_and(|t| below_teams.contains(t))
            })
            .filter(|task| {
                args.assignee_team_id
                    .as_ref()
                    .is_none_or(|tid| task.assignee_team_id.as_ref() == Some(tid))
            })
            .filter(|task| {
                args.parent_task_id
                    .as_ref()
                    .is_none_or(|pid| task.parent_task_id.as_ref() == Some(pid))
            })
            .take(limit)
            .map(summary)
            .collect();
        Ok(json!({"tasks": filtered}).to_string())
    }

    fn agent_list(&self, args: AgentListArgs) -> ToolOutcome {
        let status_filter = args
            .status
            .as_deref()
            .map(|value| {
                parse_enum::<AgentStatus>(value)
                    .ok_or_else(|| format!("unknown status `{value}`: use active or paused"))
            })
            .transpose()?;
        if let Some(ref team_id) = args.team_id
            && !self.teams_below_ids()?.contains(team_id)
        {
            return Err(format!("team {team_id} is not below you"));
        }
        let below = self
            .db
            .agents_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        let agents: Vec<Value> = below
            .iter()
            .filter(|agent| {
                args.team_id
                    .as_ref()
                    .is_none_or(|tid| agent.team_id.as_ref() == Some(tid))
            })
            .filter(|agent| status_filter.is_none_or(|st| agent.status == st))
            .map(agent_summary)
            .collect();
        Ok(json!({"agents": agents}).to_string())
    }

    fn team_list(&self, _args: EmptyArgs) -> ToolOutcome {
        let teams = self
            .db
            .teams_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        let below = self
            .db
            .agents_below(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        let mut members_by_team: HashMap<TeamId, Vec<AgentId>> = HashMap::new();
        for agent in below {
            if let Some(tid) = agent.team_id {
                members_by_team.entry(tid).or_default().push(agent.id);
            }
        }
        let out: Vec<Value> = teams
            .into_iter()
            .map(|team| {
                let member_agent_ids = members_by_team.remove(&team.id).unwrap_or_default();
                json!({
                    "id": team.id,
                    "name": team.name,
                    "parent_agent_id": team.parent_agent_id,
                    "parent_team_id": team.parent_team_id,
                    "member_agent_ids": member_agent_ids,
                })
            })
            .collect();
        Ok(json!({"teams": out}).to_string())
    }

    fn project_list(&self, _args: EmptyArgs) -> ToolOutcome {
        let projects = self.db.list_projects().map_err(|error| error.to_string())?;
        // The caller's own attachments (API level 50), for the "attached" and "is_default"
        // flags. An agent with attached projects sees only those projects; one with none sees
        // every company project.
        let caller = self
            .db
            .get_working_agent(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        let scoped = !caller.project_ids.is_empty();
        let out: Vec<Value> = projects
            .into_iter()
            .filter(|project| !scoped || caller.project_ids.contains(&project.id))
            .map(|project| {
                let attached = caller.project_ids.contains(&project.id);
                let is_default = caller.default_project_id.as_ref() == Some(&project.id);
                json!({
                    "id": project.id,
                    "name": project.name,
                    "environment": project.environment,
                    "workspace_mode": project.workspace_mode,
                    "base_branch": project.base_branch,
                    "sandbox_mode": project.sandbox_mode,
                    "attached": attached,
                    "is_default": is_default,
                })
            })
            .collect();
        Ok(json!({"projects": out}).to_string())
    }

    fn run_list_recent(&self, args: RunListRecentArgs) -> ToolOutcome {
        let scope = self.scope()?;
        if let Some(ref agent_id) = args.agent_id
            && !scope.contains(agent_id)
        {
            return Err(format!("agent {agent_id} is not you or below you"));
        }
        if let Some(ref task_id) = args.task_id {
            self.task_in_scope(task_id)?;
        }
        let status = args
            .status
            .as_deref()
            .map(|value| {
                parse_enum::<RunStatus>(value)
                    .ok_or_else(|| format!("unknown run status `{value}`"))
            })
            .transpose()?;
        let limit = args.limit.unwrap_or(20).clamp(1, 100);
        let agent_ids: Vec<AgentId> = match &args.agent_id {
            Some(id) => vec![id.clone()],
            None => {
                let mut ids: Vec<AgentId> = scope.iter().cloned().collect();
                ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                ids
            }
        };
        let runs = self
            .db
            .list_runs_for_agents(&agent_ids, args.task_id.as_ref(), status, limit)
            .map_err(|error| error.to_string())?;
        let configs: HashMap<AgentId, Value> = self
            .db
            .list_agents()
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|a| scope.contains(&a.id))
            .map(|a| (a.id, a.adapter_config))
            .collect();
        let out: Vec<Value> = runs
            .into_iter()
            .map(|run| {
                let redacted_error = run.error.as_deref().map(|raw| {
                    let per_agent = configs
                        .get(&run.agent_id)
                        .map(|cfg| zerohead_engine::agent_config::redact(raw, cfg))
                        .unwrap_or_else(|| raw.to_owned());
                    let scrubbed = zerohead_runner::models::scrub_secrets(&per_agent);
                    clip_error(&scrubbed, 500)
                });
                json!({
                    "id": run.id,
                    "agent_id": run.agent_id,
                    "task_id": run.task_id,
                    "status": run.status,
                    "started_at": run.started_at,
                    "finished_at": run.finished_at,
                    "exit_code": run.exit_code,
                    "error": redacted_error,
                    "input_tokens": run.input_tokens,
                    "output_tokens": run.output_tokens,
                    "cost_e7": run.cost_e7,
                    "effective_adapter": run.effective_adapter,
                    "effective_model": run.effective_model,
                    "effective_effort": run.effective_effort,
                    "model_source": run.model_source,
                    "worktree_branch": run.worktree_branch,
                    "created_at": run.created_at,
                })
            })
            .collect();
        Ok(json!({"runs": out}).to_string())
    }

    fn task_comment(&self, args: TaskComment) -> ToolOutcome {
        self.task_in_scope(&args.task_id)?;
        let engine = &self.state.engine;
        engine
            .add_comment_for_tool(
                &self.context.company_id,
                &self.actor(),
                &args.task_id,
                &args.body,
                &self.context.run_id,
            )
            .map_err(|error| error.to_string())?;
        Ok("Comment added.".into())
    }

    fn task_set_status(&self, args: TaskSetStatus) -> ToolOutcome {
        let status = parse_status(&args.status)?;
        if args.include_subtasks && status != TaskStatus::Done {
            return Err("include_subtasks can only be used when marking a task done".into());
        }
        let task = self.task_in_scope(&args.task_id)?;
        if task.kind == TaskKind::Chat {
            return Err(
                "This is a chat thread. Reply in your message instead of changing its status."
                    .into(),
            );
        }
        // The agent asked about a team's task reads it and comments, and picks who does it; its
        // status stays the owner's and the agent's who gets it.
        if task.assignee_agent_id.is_none() {
            return Err(format!(
                "task #{} is its team's: give it to someone with task_assign",
                task.number
            ));
        }
        if status == TaskStatus::Done && !args.include_subtasks {
            let blockers = self
                .db
                .blockers_of(&task.id)
                .map_err(|error| error.to_string())?;
            let open: Vec<String> = blockers
                .iter()
                .filter(|blocker| !blocker.status.is_closed())
                .map(|blocker| format!("#{} {}", blocker.number, blocker.title))
                .collect();
            if !open.is_empty() {
                return Err(format!(
                    "task #{} cannot be done while it has open blockers: {}",
                    task.number,
                    open.join(", ")
                ));
            }
        }
        let patch = TaskPatch {
            status: Some(status),
            include_subtasks: args.include_subtasks,
            ..TaskPatch::default()
        };
        let engine = &self.state.engine;
        let outcome = engine
            .update_task_for_tool_outcome(
                &self.context.company_id,
                &self.actor(),
                &task.id,
                patch,
                &self.context.run_id,
                "task_set_status",
            )
            .map_err(|error| error.to_string())?;
        if outcome.cascaded.is_empty() {
            Ok(format!(
                "Task #{} is now {}.",
                task.number,
                enum_str(&status)
            ))
        } else {
            let n = outcome.cascaded.len();
            let noun = if n == 1 { "subtask" } else { "subtasks" };
            Ok(format!(
                "Task #{} and {n} {noun} are now {}.",
                task.number,
                enum_str(&status)
            ))
        }
    }

    fn task_create(&self, args: TaskCreate) -> ToolOutcome {
        let me = &self.context.agent_id;
        if args.assignee_agent_id.is_some() && args.assignee_team_id.is_some() {
            return Err("A task goes to an agent or to a team, not both.".into());
        }
        let has_overrides = args.model_override.is_some() || args.effort_override.is_some();
        let (assignee_agent_id, assignee_team_id) =
            match (args.assignee_agent_id, args.assignee_team_id) {
                (None, Some(team_id)) => {
                    if !self.teams_below_ids()?.contains(&team_id) {
                        return Err(format!("team {team_id} is not below you"));
                    }
                    (None, Some(team_id))
                }
                (agent_opt, None) => {
                    let assignee = agent_opt.unwrap_or_else(|| me.clone());
                    if assignee != *me {
                        let reports_to_me = self
                            .db
                            .get_agent(&assignee)
                            .map(|agent| agent.reports_to.as_ref() == Some(me))
                            .map_err(|error| error.to_string())?;
                        if !reports_to_me {
                            return Err(
                                "you can only assign tasks to yourself or to your direct reports"
                                    .into(),
                            );
                        }
                    }
                    (Some(assignee), None)
                }
                (Some(_), Some(_)) => unreachable!("checked above"),
            };
        if has_overrides && assignee_agent_id.as_ref() == Some(me) {
            return Err(
                "You cannot override your own task's model or effort; assign the task to someone \
                 or a team below you."
                    .into(),
            );
        }
        if let Some(Some(ref project_id)) = args.project_id {
            self.db
                .get_project(project_id)
                .map_err(|error| error.to_string())?;
        }
        // Both caller and target assignee project restrictions apply (API level 50): an agent
        // with attached projects may only work on or create tasks in those projects (or with no
        // project); an unrestricted agent (empty `project_ids`) may use any project, except it
        // still cannot assign an out-of-scope project to a restricted subordinate.
        let caller = self
            .db
            .get_working_agent(me)
            .map_err(|error| error.to_string())?;
        if !caller.project_ids.is_empty()
            && let Some(Some(ref project_id)) = args.project_id
            && !caller.project_ids.contains(project_id)
        {
            return Err(format!(
                "{} is restricted to its attached projects; attach project {project_id} to {} first.",
                caller.name, caller.name
            ));
        }
        if let Some(ref target_id) = assignee_agent_id {
            let target = if target_id == me {
                caller.clone()
            } else {
                self.db
                    .get_working_agent(target_id)
                    .map_err(|error| error.to_string())?
            };
            let effective_project_id = match &args.project_id {
                Some(explicit) => explicit.as_ref(),
                None => target.default_project_id.as_ref(),
            };
            if !target.project_ids.is_empty()
                && let Some(project_id) = effective_project_id
                && !target.project_ids.contains(project_id)
            {
                return Err(format!(
                    "{} is restricted to its attached projects; attach project {project_id} to {} first.",
                    target.name, target.name
                ));
            }
        }
        if let Some(parent) = &args.parent_task_id {
            self.task_in_scope(parent)?;
        }
        let blocked_by = dedup_task_ids(args.blocked_by.unwrap_or_default());
        for blocker in &blocked_by {
            self.task_in_scope(blocker)?;
        }
        let priority = match args.priority.as_deref() {
            Some(name) => parse_enum(name).ok_or(format!("unknown priority `{name}`"))?,
            None => TaskPriority::Medium,
        };
        let workspace_mode = args
            .workspace_mode
            .as_deref()
            .map(parse_workspace_mode)
            .transpose()?;
        let new = NewTask {
            title: args.title.trim().to_owned(),
            description: args.description.unwrap_or_default(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority,
            project_id: args.project_id.clone().flatten(),
            inherit_default_project: args.project_id.is_none(),
            assignee_agent_id,
            assignee_team_id,
            parent_task_id: args.parent_task_id,
            created_by: self.actor(),
            blocked_by,
            workspace_mode,
            model_override: args.model_override,
            effort_override: args.effort_override,
            model_override_set_by: None,
        };
        let engine = &self.state.engine;
        let task = engine
            .create_task_for_tool(&self.context.company_id, new, &self.context.run_id)
            .map_err(|error| error.to_string())?;
        Ok(summary(&task).to_string())
    }

    fn task_update(&self, args: TaskUpdateArgs) -> ToolOutcome {
        let task = self.task_in_scope(&args.task_id)?;
        if task.kind == TaskKind::Chat {
            return Err(
                "This is a chat thread. Reply in your message instead of updating it.".into(),
            );
        }
        if matches!(
            (&args.assignee_agent_id, &args.assignee_team_id),
            (Some(Some(_)), Some(Some(_)))
        ) {
            return Err("A task goes to an agent or to a team, not both.".into());
        }
        let scope = self.scope()?;
        let below_teams = self.teams_below_ids()?;

        if let Some(Some(ref agent_id)) = args.assignee_agent_id {
            if !scope.contains(agent_id) {
                return Err(format!("agent {agent_id} is not you or below you"));
            }
            self.db
                .get_working_agent(agent_id)
                .map_err(|error| error.to_string())?;
        }
        if let Some(Some(ref team_id)) = args.assignee_team_id
            && !below_teams.contains(team_id)
        {
            return Err(format!("team {team_id} is not below you"));
        }

        let mut next_agent = task.assignee_agent_id.clone();
        let mut next_team = task.assignee_team_id.clone();
        if let Some(ref agent_patch) = args.assignee_agent_id {
            if agent_patch.is_some() {
                next_team = None;
            }
            next_agent = agent_patch.clone();
        }
        if let Some(ref team_patch) = args.assignee_team_id {
            if team_patch.is_some() {
                next_agent = None;
            }
            next_team = team_patch.clone();
        }
        if next_agent.is_none() && next_team.is_none() {
            return Err(
                "a task updated by an agent must remain assigned to an agent or team in your scope"
                    .into(),
            );
        }
        if (args.model_override.is_some() || args.effort_override.is_some())
            && (task.assignee_agent_id.as_ref() == Some(&self.context.agent_id)
                || next_agent.as_ref() == Some(&self.context.agent_id))
        {
            return Err(
                "You cannot change model or effort overrides on your own task; ask your manager \
                 or the owner."
                    .into(),
            );
        }

        if let Some(Some(ref project_id)) = args.project_id {
            self.db
                .get_project(project_id)
                .map_err(|error| error.to_string())?;
        }
        // Both caller and target assignee project restrictions apply (API level 50). Setting
        // `project_id` checks both caller and `next_agent`; reassigning an existing task checks
        // `next_agent` against the task's effective project, while leaving untouched owner-
        // overridden project assignments editable for status/description updates.
        let caller = self
            .db
            .get_working_agent(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        if !caller.project_ids.is_empty()
            && let Some(Some(ref project_id)) = args.project_id
            && !caller.project_ids.contains(project_id)
        {
            return Err(format!(
                "{} is restricted to its attached projects; attach project {project_id} to {} first.",
                caller.name, caller.name
            ));
        }
        let project_or_assignee_changed =
            args.project_id.is_some() || next_agent != task.assignee_agent_id;
        if project_or_assignee_changed
            && let Some(ref target_id) = next_agent
            && let Some(project_id) = match &args.project_id {
                Some(explicit) => explicit.as_ref(),
                None => task.project_id.as_ref(),
            }
        {
            let target = if target_id == &self.context.agent_id {
                caller.clone()
            } else {
                self.db
                    .get_working_agent(target_id)
                    .map_err(|error| error.to_string())?
            };
            if !target.project_ids.is_empty() && !target.project_ids.contains(project_id) {
                return Err(format!(
                    "{} is restricted to its attached projects; attach project {project_id} to {} first.",
                    target.name, target.name
                ));
            }
        }
        if let Some(Some(ref parent_id)) = args.parent_task_id {
            self.task_in_scope(parent_id)?;
        }
        let blocked_by = match args.blocked_by {
            Some(list) => {
                let deduped = dedup_task_ids(list);
                for blocker in &deduped {
                    if blocker == &task.id {
                        return Err("a task cannot block itself".into());
                    }
                    self.task_in_scope(blocker)?;
                }
                Some(deduped)
            }
            None => None,
        };
        let status = args.status.as_deref().map(parse_status).transpose()?;
        if args.include_subtasks && status != Some(TaskStatus::Done) {
            return Err("include_subtasks can only be used when marking a task done".into());
        }
        if status == Some(TaskStatus::Done) && !args.include_subtasks {
            let effective_blockers = match &blocked_by {
                Some(ids) => ids
                    .iter()
                    .map(|id| self.db.get_task(id).map_err(|error| error.to_string()))
                    .collect::<Result<Vec<_>, _>>()?,
                None => self
                    .db
                    .blockers_of(&task.id)
                    .map_err(|error| error.to_string())?,
            };
            let open: Vec<String> = effective_blockers
                .iter()
                .filter(|blocker| !blocker.status.is_closed())
                .map(|blocker| format!("#{} {}", blocker.number, blocker.title))
                .collect();
            if !open.is_empty() {
                return Err(format!(
                    "task #{} cannot be done while it has open blockers: {}",
                    task.number,
                    open.join(", ")
                ));
            }
        }
        let priority = args
            .priority
            .as_deref()
            .map(|name| parse_enum(name).ok_or_else(|| format!("unknown priority `{name}`")))
            .transpose()?;
        let workspace_mode = match args.workspace_mode {
            Some(Some(ref name)) => Some(Some(parse_workspace_mode(name)?)),
            Some(None) => Some(None),
            None => None,
        };
        let patch = TaskPatch {
            title: args.title.map(|t| t.trim().to_owned()),
            description: args.description,
            status,
            priority,
            project_id: args.project_id,
            assignee_agent_id: args.assignee_agent_id,
            assignee_team_id: args.assignee_team_id,
            parent_task_id: args.parent_task_id,
            blocked_by,
            workspace_mode,
            model_override: args.model_override,
            effort_override: args.effort_override,
            include_subtasks: args.include_subtasks,
        };
        let updated = self
            .state
            .engine
            .update_task_for_tool_named(
                &self.context.company_id,
                &self.actor(),
                &task.id,
                patch,
                &self.context.run_id,
                "task_update",
            )
            .map_err(|error| error.to_string())?;
        Ok(summary(&updated).to_string())
    }

    /// The memory this agent's tools use: its own when it works on its own, else the company's
    /// (`plan/14`). Read from the agent as it is now, on every call, so switching takes effect at
    /// once. A tool never names another memory: no other agent's, and not the company's for an
    /// agent that works on its own. Also returns the agent as read, so a write's author, trust
    /// and memory come from one read.
    fn memory(&self) -> Result<(Arc<MemoryRepo>, MemoryScope, Agent), String> {
        // An archived or deleted agent never runs; were a tool called for one, it reaches no
        // memory.
        let agent = self
            .db
            .get_working_agent(&self.context.agent_id)
            .map_err(|error| error.to_string())?;
        let scope = MemoryScope::for_agent(&agent);
        let company_dir = self.state.store.company_dir(&self.context.company_id);
        let repo_path = match &scope {
            MemoryScope::Company => company_dir.join("memory"),
            MemoryScope::Agent(id) => agent_memory_dir(&company_dir, id).join("memory"),
        };
        let repo = self
            .state
            .engine
            .memory_in(&self.context.company_id, &scope)
            .map_err(|error| match error {
                EngineError::Memory(error) => {
                    crate::rpc::map_memory_error(error, Some(&repo_path)).message
                }
                other => {
                    tracing::error!(%other, repo = %repo_path.display(), "memory open failed");
                    "memory is unavailable right now".into()
                }
            })?;
        Ok((repo, scope, agent))
    }

    fn resolve_notice_task(&self, task_id: Option<TaskId>) -> Result<Option<TaskId>, String> {
        match task_id {
            Some(tid) => {
                self.task_in_scope(&tid)?;
                Ok(Some(tid))
            }
            None => Ok(self.context.task_id.clone()),
        }
    }

    fn flag_for_owner(&self, args: FlagOrReportArgs) -> ToolOutcome {
        let task_id = self.resolve_notice_task(args.task_id)?;
        let params = AgentNoticeParams {
            agent_id: self.context.agent_id.clone(),
            run_id: Some(self.context.run_id.clone()),
            kind: args.kind,
            title: args.title,
            body: args.body,
            task_id,
            options: args.options,
            wait: args.wait,
        };
        let outcome = self
            .db
            .flag_for_owner(params, now_ms())
            .map_err(|error| error.to_string())?;
        self.state.engine.publish(
            &self.context.company_id,
            Event::InboxUpdated {
                item: Box::new(outcome.item.clone()),
            },
        );
        if let Some(task) = outcome.blocked_task {
            self.state
                .engine
                .publish(&self.context.company_id, Event::TaskUpdated { task });
        }
        let action = if outcome.replaced {
            "Replaced your earlier item in the owner's Inbox."
        } else {
            "Added to the owner's Inbox."
        };
        if args.wait {
            Ok(format!(
                "{action} Your task is blocked until the owner answers."
            ))
        } else {
            Ok(action.into())
        }
    }

    fn report_up(&self, args: FlagOrReportArgs) -> ToolOutcome {
        let task_id = self.resolve_notice_task(args.task_id)?;
        let params = AgentNoticeParams {
            agent_id: self.context.agent_id.clone(),
            run_id: Some(self.context.run_id.clone()),
            kind: args.kind,
            title: args.title,
            body: args.body,
            task_id,
            options: args.options,
            wait: args.wait,
        };
        let outcome = self
            .db
            .report_up(params, now_ms())
            .map_err(|error| error.to_string())?;
        match outcome {
            ReportUpOutcome::ToOwner(owner) => {
                self.state.engine.publish(
                    &self.context.company_id,
                    Event::InboxUpdated {
                        item: Box::new(owner.item.clone()),
                    },
                );
                if let Some(task) = owner.blocked_task {
                    self.state
                        .engine
                        .publish(&self.context.company_id, Event::TaskUpdated { task });
                }
                let action = if owner.replaced {
                    "Replaced your earlier item in the owner's Inbox."
                } else {
                    "Added to the owner's Inbox."
                };
                if args.wait {
                    Ok(format!(
                        "{action} Your task is blocked until the owner answers."
                    ))
                } else {
                    Ok(action.into())
                }
            }
            ReportUpOutcome::ToManager {
                manager_name,
                manager_task,
                replaced,
                superseded_task,
                blocked_task,
                ..
            } => {
                let number = manager_task.number;
                if let Some(old) = superseded_task {
                    self.state
                        .engine
                        .publish(&self.context.company_id, Event::TaskUpdated { task: *old });
                }
                self.state.engine.publish(
                    &self.context.company_id,
                    Event::TaskCreated {
                        task: *manager_task,
                    },
                );
                if let Some(task) = blocked_task {
                    self.state
                        .engine
                        .publish(&self.context.company_id, Event::TaskUpdated { task: *task });
                }
                let verb = if replaced {
                    format!("Replaced your earlier report to {manager_name} with task #{number}.")
                } else {
                    format!("Reported to {manager_name} as task #{number}.")
                };
                if args.wait {
                    Ok(format!(
                        "{verb} Your task is blocked until {manager_name} answers."
                    ))
                } else {
                    Ok(verb)
                }
            }
        }
    }

    /// The team folders the caller reaches (`plan/22` §6); when they cannot be read, no team page.
    fn team_memory(&self, agent: &Agent) -> Result<TeamMemory, String> {
        TeamMemory::for_agent(self.db, agent).map_err(|error| {
            tracing::error!(%error, "could not read the teams of an agent's memory");
            "memory is unavailable right now".to_owned()
        })
    }

    /// Refuses a path in a team's folder the caller does not reach, in the same words whether or
    /// not the page is there.
    fn check_team_path(team_memory: &TeamMemory, path: &str) -> Result<(), String> {
        if team_memory.reaches(path) {
            Ok(())
        } else {
            Err("that page is in the memory of a team you are not in or above".into())
        }
    }

    fn memory_search(&self, args: MemorySearch) -> ToolOutcome {
        let limit = args.limit.unwrap_or(20).clamp(1, 100) as usize;
        let (repo, _, agent) = self.memory()?;
        let team_memory = self.team_memory(&agent)?;
        // Asked for more, so the pages left out do not take the places of those shown.
        let hits: Vec<_> = repo
            .search(&args.query, limit * 4)
            .map_err(|error| crate::rpc::map_memory_error(error, Some(repo.repo_path())).message)?
            .into_iter()
            .filter(|hit| team_memory.reaches(&hit.path))
            .take(limit)
            .map(to_core_search_hit)
            .collect();
        Ok(json!({"hits": hits}).to_string())
    }

    fn memory_list(&self, args: MemoryList) -> ToolOutcome {
        let (repo, _, agent) = self.memory()?;
        let team_memory = self.team_memory(&agent)?;
        let pages: Vec<_> = repo
            .list(args.folder.as_deref())
            .map_err(|error| crate::rpc::map_memory_error(error, Some(repo.repo_path())).message)?
            .into_iter()
            .filter(|page| team_memory.reaches(&page.path))
            .map(to_core_page_info)
            .collect();
        Ok(json!({"pages": pages}).to_string())
    }

    fn memory_read(&self, args: MemoryRead) -> ToolOutcome {
        let (repo, _, agent) = self.memory()?;
        let team_memory = self.team_memory(&agent)?;
        if args.path.starts_with("external/") {
            let found = zerohead_engine::skills::read_external_skill(
                self.db,
                &args.path,
                zerohead_engine::skills::ExternalSkillAccess::Agent {
                    team_memory: &team_memory,
                    independent: agent.independent,
                },
            )?
            .ok_or_else(|| format!("memory page not found: {}", args.path))?;
            let (_source, file) = found;
            let _ = self.db.record_skill_use(
                &args.path,
                &self.context.run_id,
                self.context.task_id.as_ref(),
                &self.context.agent_id,
            );
            let page = zerohead_core::MemoryPage {
                path: args.path,
                title: file.parsed.meta.name,
                revision: zerohead_memory::revision_for(file.raw.as_bytes()),
                content: file.raw,
                changed_at: file.modified_at,
                changed_by: None,
            };
            return Ok(json!({"page": page}).to_string());
        }
        Self::check_team_path(&team_memory, &args.path)?;
        let page = to_core_page(repo.read(&args.path).map_err(|error| {
            crate::rpc::map_memory_error(error, Some(repo.repo_path())).message
        })?);
        if zerohead_memory::is_skill_path(&page.path) {
            let _ = self.db.record_skill_use(
                &page.path,
                &self.context.run_id,
                self.context.task_id.as_ref(),
                &self.context.agent_id,
            );
        }
        Ok(json!({"page": page}).to_string())
    }

    fn memory_write(&self, args: MemoryWrite) -> ToolOutcome {
        if args.path.starts_with("external/") {
            let (_, _, agent) = self.memory()?;
            let team_memory = self.team_memory(&agent)?;
            let source_name = if agent.independent {
                None
            } else {
                zerohead_engine::skills::parse_external_skill_path(&args.path)
                    .and_then(|(slug, _)| self.db.get_skill_source_by_slug(slug).ok().flatten())
                    .filter(|s| {
                        s.team_id
                            .as_ref()
                            .is_none_or(|tid| team_memory.teams.iter().any(|t| &t.id == tid))
                    })
                    .map(|s| s.name)
            };
            return Err(match source_name {
                Some(name) => format!(
                    "This skill is linked read-only from `{name}`. Copy it to `skills/` to customize it."
                ),
                None => "Linked external skills are read-only. Copy the skill into `skills/` to customize it.".to_owned(),
            });
        }
        let path = zerohead_memory::validate_path(&args.path)
            .map_err(|error| crate::rpc::map_memory_error(error, None).message)?;
        if is_handoffs_path(&path) {
            return Err(
                "agents cannot write under handoffs/; it holds older task handoffs, kept as \
                 they were"
                    .into(),
            );
        }
        if is_decision_page_path(&path) {
            return Err(
                "agents cannot write decisions/approval-* pages; zerohead writes the owner's \
                 decisions itself"
                    .into(),
            );
        }
        let is_skill = zerohead_memory::is_skill_path(&path);
        if is_skill {
            zerohead_memory::validate_skill_document(&args.content)?;
        }
        let message = args.message.trim();
        if message.is_empty() {
            return Err("message must not be empty".into());
        }
        let (repo, scope, agent) = self.memory()?;
        Self::check_team_path(&self.team_memory(&agent)?, &path)?;
        let author = author_for_agent(&agent);

        let company_skill_gated =
            if is_skill && !agent.independent && zerohead_memory::skill_team_id(&path).is_none() {
                self.db
                    .company_settings()
                    .map_err(|e| format!("could not read company settings: {e}"))?
                    .company_skills_need_approval
            } else {
                false
            };
        let needs_proposal = agent.trust == AgentTrust::Low || company_skill_gated;

        if !needs_proposal {
            let commit_msg = if is_skill {
                let mut m = format!("{message}\n\nZerohead-Run-Id: {}", self.context.run_id);
                if let Some(tid) = &self.context.task_id {
                    m.push_str(&format!("\nZerohead-Task-Id: {tid}"));
                }
                m
            } else {
                message.to_owned()
            };
            let change = to_core_change(
                repo.write(&path, &args.content, &author, &commit_msg)
                    .map_err(|error| {
                        crate::rpc::map_memory_error(error, Some(repo.repo_path())).message
                    })?,
            );
            if change.changed {
                self.state
                    .engine
                    .publish(&self.context.company_id, scope.changed(change.clone()));
            }
            Ok(json!({"status": "committed", "change": change}).to_string())
        } else {
            let proposal = to_core_proposal(
                repo.propose(&path, &args.content, &author, message)
                    .map_err(|error| {
                        crate::rpc::map_memory_error(error, Some(repo.repo_path())).message
                    })?,
            );
            self.state.engine.publish(
                &self.context.company_id,
                scope.proposal_created(proposal.clone()),
            );
            if is_skill {
                let title = format!("Update {}", proposal.path);
                let body = if proposal.message.trim().is_empty() {
                    format!("```markdown\n{}\n```", proposal.content)
                } else {
                    format!(
                        "{}\n\n```markdown\n{}\n```",
                        proposal.message.trim(),
                        proposal.content
                    )
                };
                if let Ok(Some(item)) = self.db.open_skill_proposal_inbox_item(
                    &proposal.id,
                    &self.context.agent_id,
                    Some(&self.context.run_id),
                    self.context.task_id.as_ref(),
                    &title,
                    &body,
                ) {
                    self.state.engine.publish(
                        &self.context.company_id,
                        Event::InboxUpdated {
                            item: Box::new(item),
                        },
                    );
                }
            }
            Ok(json!({
                "status": "pending_approval",
                "message": "Proposed memory change saved and is waiting for the owner's approval.",
                "proposal_id": proposal.id,
                "path": proposal.path,
            })
            .to_string())
        }
    }

    /// Sets `instructions` (and optionally `title`) on the calling agent only: in any run when
    /// it may change its own instructions, otherwise only while this run is working on its
    /// introduction task.
    fn set_my_instructions(&self, args: SetMyInstructionsArgs) -> ToolOutcome {
        if has_disallowed_control_chars(&args.instructions) {
            return Err(
                "instructions must not contain control characters other than newline and tab"
                    .into(),
            );
        }
        let instructions = args.instructions.trim();
        if instructions.is_empty() {
            return Err("instructions must not be empty".into());
        }
        if args.instructions.chars().count() > MAX_INSTRUCTIONS_CHARS {
            return Err(format!(
                "instructions must be at most {MAX_INSTRUCTIONS_CHARS} characters"
            ));
        }
        let title = match args.title {
            Some(raw_title) => {
                if raw_title
                    .chars()
                    .any(|ch| ch.is_control() || is_format_char(ch))
                {
                    return Err("title must be one line with no control characters".into());
                }
                let trimmed = raw_title.trim();
                if trimmed.is_empty() {
                    return Err("title must not be empty".into());
                }
                if trimmed.chars().count() > crate::rpc::MAX_AGENT_TITLE_CHARS {
                    return Err(format!(
                        "title must be at most {} characters",
                        crate::rpc::MAX_AGENT_TITLE_CHARS
                    ));
                }
                Some(trimmed.to_owned())
            }
            None => None,
        };
        let updated = self
            .db
            .set_agent_instructions_from_tool(
                &self.context.agent_id,
                self.context.task_id.as_ref(),
                &self.context.run_id,
                instructions,
                title.as_deref(),
            )
            .map_err(|error| error.to_string())?;
        let Some(agent) = updated else {
            return Err(
                "set_my_instructions can only be used during your open introduction task, and \
                 not after the owner has written your instructions"
                    .into(),
            );
        };
        self.state
            .engine
            .publish(&self.context.company_id, Event::AgentUpdated { agent });
        Ok("Your instructions have been updated.".into())
    }
}

/// The caller and every live (non-archived, non-deleted) agent below it in the tree.
fn caller_scope(db: &CompanyDb, caller: &AgentId) -> Result<HashSet<AgentId>, String> {
    let agents = db.list_agents().map_err(|error| error.to_string())?;
    if !agents.iter().any(|agent| &agent.id == caller) {
        return Ok(HashSet::new());
    }
    Ok(tree::subtree(&agents, caller))
}

/// Ensures `target` is the caller or a live subordinate below it at any depth.
fn require_working_agent_in_scope(
    db: &CompanyDb,
    caller: &AgentId,
    target: &AgentId,
) -> Result<Agent, String> {
    let scope = caller_scope(db, caller)?;
    if !scope.contains(target) {
        return Err(format!(
            "agent {target} is not you or a live agent below you"
        ));
    }
    db.get_working_agent(target)
        .map_err(|error| error.to_string())
}

/// Enabled connectors the caller is granted access to via `effective_connector_grants`.
fn accessible_connectors(
    db: &CompanyDb,
    caller: &AgentId,
) -> Result<HashMap<ConnectorId, ConnectorGrantScope>, String> {
    let grants = db
        .effective_connector_grants(Some(caller))
        .map_err(|error| error.to_string())?;
    Ok(grants
        .into_iter()
        .map(|grant| (grant.connector_id, grant.scope))
        .collect())
}

/// Ensures `connector_id` is enabled and granted to `caller`.
fn require_accessible_connector(
    db: &CompanyDb,
    caller: &AgentId,
    connector_id: &ConnectorId,
) -> Result<Connector, String> {
    let accessible = accessible_connectors(db, caller)?;
    if !accessible.contains_key(connector_id) {
        return Err(format!(
            "you do not have access to connector {connector_id}"
        ));
    }
    let connector = db
        .get_connector(connector_id)
        .map_err(|error| error.to_string())?;
    if !connector.enabled {
        return Err(format!(
            "you do not have access to connector {connector_id}"
        ));
    }
    Ok(connector)
}

/// Whether `trigger` is on an accessible connector and targets either no agent (`record`) or an
/// agent in the caller's live subtree.
fn trigger_is_in_scope(
    accessible: &HashMap<ConnectorId, ConnectorGrantScope>,
    scope: &HashSet<AgentId>,
    trigger: &Trigger,
) -> bool {
    accessible.contains_key(&trigger.connector_id)
        && trigger
            .agent_id
            .as_ref()
            .is_none_or(|agent_id| scope.contains(agent_id))
}

/// Runs async Composio trigger tools (`trigger_types`, `trigger_create`, `trigger_update`,
/// `trigger_delete`) off blocking threads while keeping activity recording and run cancellation.
async fn call_async_trigger_tool(
    state: AppState,
    context: RunContext,
    name: String,
    arguments: Value,
) -> Value {
    let Some(cancel) = state.engine.run_cancel_token(&context.run_id) else {
        return tool_result(Err("this run has already ended".into()));
    };
    let _done = cancel.clone().drop_guard();

    let trigger_id = arguments["trigger_id"].as_str().map(str::to_owned);
    let connector_id = arguments["connector_id"].as_str().map(str::to_owned);
    let outcome = match name.as_str() {
        "trigger_types" => async_trigger_types(&state, &context, arguments, &cancel).await,
        "trigger_create" => async_trigger_create(&state, &context, arguments, &cancel).await,
        "trigger_update" => async_trigger_update(&state, &context, arguments, &cancel).await,
        "trigger_delete" => async_trigger_delete(&state, &context, arguments, &cancel).await,
        _ => Err(format!("unknown tool `{name}`")),
    };

    let committed_with_mutation = outcome.is_ok()
        && matches!(
            name.as_str(),
            "trigger_create" | "trigger_update" | "trigger_delete"
        );
    if !committed_with_mutation {
        let state_log = state.clone();
        let company_id = context.company_id.clone();
        let actor = Actor::Agent(context.agent_id.clone());
        let action = format!("tool.{name}");
        let (entity_type, entity_id) = match (trigger_id, connector_id) {
            (Some(tid), _) => ("trigger", tid),
            (None, Some(cid)) => ("connector", cid),
            (None, None) => ("agent", context.agent_id.as_str().to_owned()),
        };
        let details = json!({
            "run_id": context.run_id,
            "ok": outcome.is_ok(),
            "error": outcome.as_ref().err(),
        });
        let logged = tokio::task::spawn_blocking(move || {
            let db = state_log.store.company(&company_id)?;
            db.add_activity(&actor, &action, entity_type, &entity_id, details)
        })
        .await;
        match logged {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::error!(%error, "could not record a trigger tool call");
                return tool_result(Err("internal error".into()));
            }
            Err(error) => {
                tracing::error!(%error, "recording a trigger tool call panicked");
                return tool_result(Err("internal error".into()));
            }
        }
    }
    tool_result(outcome)
}

async fn async_trigger_types(
    state: &AppState,
    context: &RunContext,
    arguments: Value,
    cancel: &tokio_util::sync::CancellationToken,
) -> ToolOutcome {
    let args: TriggerTypesArgs = parse(arguments)?;
    let (store, company_id, caller, connector_id) = (
        state.store.clone(),
        context.company_id.clone(),
        context.agent_id.clone(),
        args.connector_id.clone(),
    );
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let db = store.company(&company_id).map_err(|e| e.to_string())?;
        require_accessible_connector(&db, &caller, &connector_id)?;
        Ok(())
    })
    .await
    .map_err(|_| "internal error".to_owned())??;

    let result = crate::triggers::list_types(
        state,
        TriggersTypesParams {
            company_id: context.company_id.clone(),
            connector_id: args.connector_id,
        },
        cancel,
    )
    .await
    .map_err(|failure| failure.0.message)?;
    Ok(json!({"types": result.types}).to_string())
}

async fn async_trigger_create(
    state: &AppState,
    context: &RunContext,
    arguments: Value,
    cancel: &tokio_util::sync::CancellationToken,
) -> ToolOutcome {
    let args: TriggerCreateArgs = parse(arguments)?;
    let (store, company_id, caller, connector_id, rule, requested_agent) = (
        state.store.clone(),
        context.company_id.clone(),
        context.agent_id.clone(),
        args.connector_id.clone(),
        args.rule,
        args.agent_id.clone(),
    );
    let resolved_agent = tokio::task::spawn_blocking(move || -> Result<Option<AgentId>, String> {
        let db = store.company(&company_id).map_err(|e| e.to_string())?;
        require_accessible_connector(&db, &caller, &connector_id)?;
        match rule {
            TriggerRule::Record => {
                if requested_agent.is_some() {
                    return Err("agent_id must not be set when rule is record".into());
                }
                Ok(None)
            }
            TriggerRule::CreateTask => {
                let target = requested_agent.unwrap_or_else(|| caller.clone());
                require_working_agent_in_scope(&db, &caller, &target)?;
                Ok(Some(target))
            }
        }
    })
    .await
    .map_err(|_| "internal error".to_owned())??;

    let actor = Actor::Agent(context.agent_id.clone());
    let result = crate::triggers::create(
        state,
        &actor,
        TriggersCreateParams {
            company_id: context.company_id.clone(),
            connector_id: args.connector_id,
            slug: args.slug,
            config: args.config,
            rule: args.rule,
            agent_id: resolved_agent,
            template: args.template,
            per_hour: args.per_hour,
            per_day: args.per_day,
            resume: args.resume,
        },
        cancel,
    )
    .await
    .map_err(|failure| failure.0.message)?;
    Ok(json!({"trigger": result.trigger}).to_string())
}

async fn async_trigger_update(
    state: &AppState,
    context: &RunContext,
    arguments: Value,
    cancel: &tokio_util::sync::CancellationToken,
) -> ToolOutcome {
    if arguments.get("release").is_some() {
        return Err("agents cannot release trigger cap holds; the owner must release them".into());
    }
    let args: TriggerUpdateArgs = parse(arguments)?;
    let (store, company_id, caller, trigger_id, rule_patch, agent_patch) = (
        state.store.clone(),
        context.company_id.clone(),
        context.agent_id.clone(),
        args.trigger_id.clone(),
        args.rule,
        args.agent_id.clone(),
    );
    let resolved_agent_patch =
        tokio::task::spawn_blocking(move || -> Result<Option<Option<AgentId>>, String> {
            let db = store.company(&company_id).map_err(|e| e.to_string())?;
            let accessible = accessible_connectors(&db, &caller)?;
            let scope = caller_scope(&db, &caller)?;
            let existing = db
                .get_trigger(&trigger_id, now_ms())
                .map_err(|e| e.to_string())?;
            if !trigger_is_in_scope(&accessible, &scope, &existing) {
                return Err(format!("you do not have access to trigger {trigger_id}"));
            }
            let next_rule = rule_patch.unwrap_or(existing.rule);
            match agent_patch {
                Some(Some(target)) => {
                    if next_rule == TriggerRule::Record {
                        return Err("agent_id must not be set when rule is record".into());
                    }
                    require_working_agent_in_scope(&db, &caller, &target)?;
                    Ok(Some(Some(target)))
                }
                Some(None) => Ok(Some(None)),
                None => {
                    if next_rule == TriggerRule::CreateTask && existing.agent_id.is_none() {
                        require_working_agent_in_scope(&db, &caller, &caller)?;
                        Ok(Some(Some(caller)))
                    } else if next_rule == TriggerRule::Record && existing.agent_id.is_some() {
                        Ok(Some(None))
                    } else {
                        Ok(None)
                    }
                }
            }
        })
        .await
        .map_err(|_| "internal error".to_owned())??;

    let actor = Actor::Agent(context.agent_id.clone());
    let result = crate::triggers::update(
        state,
        &actor,
        TriggersUpdateParams {
            company_id: context.company_id.clone(),
            trigger_id: args.trigger_id,
            paused: args.paused,
            rule: args.rule,
            agent_id: resolved_agent_patch,
            template: args.template,
            per_hour: args.per_hour,
            per_day: args.per_day,
            resume: args.resume,
            release: None,
        },
        cancel,
    )
    .await
    .map_err(|failure| failure.0.message)?;
    Ok(json!({"trigger": result.trigger}).to_string())
}

async fn async_trigger_delete(
    state: &AppState,
    context: &RunContext,
    arguments: Value,
    cancel: &tokio_util::sync::CancellationToken,
) -> ToolOutcome {
    let args: TriggerIdArgs = parse(arguments)?;
    let (store, company_id, caller, trigger_id) = (
        state.store.clone(),
        context.company_id.clone(),
        context.agent_id.clone(),
        args.trigger_id.clone(),
    );
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let db = store.company(&company_id).map_err(|e| e.to_string())?;
        let accessible = accessible_connectors(&db, &caller)?;
        let scope = caller_scope(&db, &caller)?;
        let existing = db
            .get_trigger(&trigger_id, now_ms())
            .map_err(|e| e.to_string())?;
        if !trigger_is_in_scope(&accessible, &scope, &existing) {
            return Err(format!("you do not have access to trigger {trigger_id}"));
        }
        Ok(())
    })
    .await
    .map_err(|_| "internal error".to_owned())??;

    let actor = Actor::Agent(context.agent_id.clone());
    crate::triggers::delete(
        state,
        &actor,
        TriggersDeleteParams {
            company_id: context.company_id.clone(),
            trigger_id: args.trigger_id.clone(),
        },
        cancel,
    )
    .await
    .map_err(|failure| failure.0.message)?;
    Ok(json!({"deleted": true, "trigger_id": args.trigger_id}).to_string())
}

/// Checks whether a validated memory path targets the retired `handoffs/` folder,
/// comparing the top-level folder name without regard to case.
fn is_handoffs_path(validated_path: &str) -> bool {
    validated_path
        .split('/')
        .next()
        .is_some_and(|folder| folder.eq_ignore_ascii_case("handoffs"))
}

/// Whether a validated memory path is a page only the server writes: anything named
/// `approval-...` directly under `decisions/`, in any letter case.
fn is_decision_page_path(validated_path: &str) -> bool {
    let mut parts = validated_path.split('/');
    let in_decisions = parts
        .next()
        .is_some_and(|folder| folder.eq_ignore_ascii_case("decisions"));
    in_decisions
        && parts
            .next()
            .is_some_and(|name| name.to_ascii_lowercase().starts_with("approval-"))
}

fn parse_status(name: &str) -> Result<TaskStatus, String> {
    parse_enum(name).ok_or(format!("unknown status `{name}`"))
}

fn parse_workspace_mode(name: &str) -> Result<WorkspaceMode, String> {
    parse_enum(name)
        .ok_or_else(|| format!("unknown workspace_mode `{name}`: use in_place or worktree"))
}

fn dedup_task_ids(ids: Vec<TaskId>) -> Vec<TaskId> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn clip_error(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Safe operational metadata for a subordinate agent — never credentials, env vars, headers, or
/// raw `adapter_config`.
fn agent_summary(agent: &Agent) -> Value {
    let masked = zerohead_engine::agent_config::mask(agent.adapter, &agent.adapter_config);
    let model = masked.get("model").and_then(Value::as_str);
    let effort = masked.get("effort").and_then(Value::as_str);
    json!({
        "id": agent.id,
        "name": agent.name,
        "title": agent.title,
        "status": agent.status,
        "trust": agent.trust,
        "reports_to": agent.reports_to,
        "team_id": agent.team_id,
        "adapter": agent.adapter,
        "model": model,
        "effort": effort,
        "heartbeat_interval_s": agent.heartbeat_interval_s,
        "budget_blocked": agent.budget_blocked,
        "hold_reason": agent.hold_reason,
        "workspace_mode": agent.workspace_mode,
        "project_ids": agent.project_ids,
        "default_project_id": agent.default_project_id,
    })
}

fn budget_summary(budget: &Budget) -> Value {
    json!({
        "id": budget.id,
        "scope": budget.scope,
        "agent_id": budget.agent_id,
        "team_id": budget.team_id,
        "limit_e7": budget.limit_e7,
        "warn_percent": budget.warn_percent,
        "hard_stop": budget.hard_stop,
        "reservation_e7": budget.reservation_e7,
        "created_at": budget.created_at,
        "updated_at": budget.updated_at,
    })
}

fn run_summary(run: &zerohead_core::Run, adapter_config: Option<&Value>) -> Value {
    let redacted_error = run.error.as_deref().map(|raw| {
        let per_agent = adapter_config
            .map(|cfg| zerohead_engine::agent_config::redact(raw, cfg))
            .unwrap_or_else(|| raw.to_owned());
        let scrubbed = zerohead_runner::models::scrub_secrets(&per_agent);
        clip_error(&scrubbed, 500)
    });
    json!({
        "id": run.id,
        "agent_id": run.agent_id,
        "task_id": run.task_id,
        "status": run.status,
        "started_at": run.started_at,
        "finished_at": run.finished_at,
        "exit_code": run.exit_code,
        "error": redacted_error,
        "input_tokens": run.input_tokens,
        "output_tokens": run.output_tokens,
        "cost_e7": run.cost_e7,
        "effective_adapter": run.effective_adapter,
        "effective_model": run.effective_model,
        "effective_effort": run.effective_effort,
        "model_source": run.model_source,
        "worktree_branch": run.worktree_branch,
        "created_at": run.created_at,
    })
}

fn run_log_entry_json(entry: RunLogEntry, adapter_config: Option<&Value>) -> Value {
    let event = match entry.event {
        RunEvent::Started { pid } => json!({"type": "started", "pid": pid}),
        RunEvent::Session { id } => json!({"type": "session", "id": id}),
        RunEvent::Text { text } => {
            let scrubbed = adapter_config
                .map(|cfg| zerohead_engine::agent_config::redact(&text, cfg))
                .unwrap_or(text);
            let scrubbed = zerohead_runner::models::scrub_secrets(&scrubbed);
            json!({"type": "text", "text": clip_error(&scrubbed, 2000)})
        }
        RunEvent::ToolCall { name, summary } => {
            let scrubbed = adapter_config
                .map(|cfg| zerohead_engine::agent_config::redact(&summary, cfg))
                .unwrap_or(summary);
            let scrubbed = zerohead_runner::models::scrub_secrets(&scrubbed);
            json!({"type": "tool_call", "name": name, "summary": clip_error(&scrubbed, 500)})
        }
        RunEvent::ToolResult { name, ok, summary } => {
            let scrubbed = adapter_config
                .map(|cfg| zerohead_engine::agent_config::redact(&summary, cfg))
                .unwrap_or(summary);
            let scrubbed = zerohead_runner::models::scrub_secrets(&scrubbed);
            json!({
                "type": "tool_result",
                "name": name,
                "ok": ok,
                "summary": clip_error(&scrubbed, 500),
            })
        }
        RunEvent::Usage {
            input_tokens,
            output_tokens,
            cost_e7,
        } => {
            json!({
                "type": "usage",
                "input_tokens": input_tokens,
                "output_tokens": output_tokens,
                "cost_e7": cost_e7,
            })
        }
        RunEvent::UsageWindow {
            label,
            used_pct,
            resets_at,
        } => {
            json!({
                "type": "usage_window",
                "label": label,
                "used_pct": used_pct,
                "resets_at": resets_at,
            })
        }
        RunEvent::Stderr { line } => {
            let scrubbed = adapter_config
                .map(|cfg| zerohead_engine::agent_config::redact(&line, cfg))
                .unwrap_or(line);
            let scrubbed = zerohead_runner::models::scrub_secrets(&scrubbed);
            json!({"type": "stderr", "line": clip_error(&scrubbed, 500)})
        }
        RunEvent::Finished {
            outcome,
            exit_code,
            result_text,
            error,
        } => {
            let scrubbed_error = error.as_deref().map(|raw| {
                let per_agent = adapter_config
                    .map(|cfg| zerohead_engine::agent_config::redact(raw, cfg))
                    .unwrap_or_else(|| raw.to_owned());
                let scrubbed = zerohead_runner::models::scrub_secrets(&per_agent);
                clip_error(&scrubbed, 500)
            });
            let result = result_text.as_deref().map(|raw| {
                let per_agent = adapter_config
                    .map(|cfg| zerohead_engine::agent_config::redact(raw, cfg))
                    .unwrap_or_else(|| raw.to_owned());
                let scrubbed = zerohead_runner::models::scrub_secrets(&per_agent);
                clip_error(&scrubbed, 2000)
            });
            json!({
                "type": "finished",
                "outcome": outcome,
                "exit_code": exit_code,
                "result_text": result,
                "error": scrubbed_error,
            })
        }
    };
    json!({
        "seq": entry.seq,
        "at": entry.at,
        "event": event,
    })
}

/// The few fields of a task an agent needs in a list.
fn summary(task: &Task) -> Value {
    json!({
        "id": task.id,
        "number": task.number,
        "title": task.title,
        "status": task.status,
        "priority": task.priority,
        "project_id": task.project_id,
        "assignee_agent_id": task.assignee_agent_id,
        "assignee_team_id": task.assignee_team_id,
        "parent_task_id": task.parent_task_id,
        "blocked_by": task.blocked_by,
        "workspace_mode": task.workspace_mode,
        "model_override": task.model_override,
        "effort_override": task.effort_override,
        "model_override_set_by": task.model_override_set_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_answers_with_a_revision_it_speaks() {
        let asked = initialize(&json!({"protocolVersion": "2025-03-26"}));
        assert_eq!(asked["protocolVersion"], "2025-03-26");
        let unknown = initialize(&json!({"protocolVersion": "2099-01-01"}));
        assert_eq!(unknown["protocolVersion"], PROTOCOL_VERSIONS[0]);
        assert_eq!(initialize(&json!({}))["serverInfo"]["name"], "zerohead");
    }

    #[test]
    fn none_of_zeroheads_own_tools_is_in_the_connectors_name_space() {
        for tool in &TOOLS {
            assert!(
                !zerohead_connectors::is_connector_tool(tool.name),
                "{} would collide with a connector's tool",
                tool.name
            );
        }
    }

    #[test]
    fn every_tool_has_a_valid_schema() {
        let tools = tool_list(false);
        let names: Vec<_> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), 47);
        let gated = tool_list(true);
        assert_eq!(gated.len(), 58);
        for tool in &gated[47..] {
            assert!(
                FULL_SUBAGENT_TOOLS
                    .iter()
                    .any(|t| t.name == tool["name"].as_str().unwrap()),
                "{tool}"
            );
        }
        for tool in &gated {
            let schema = &tool["inputSchema"];
            assert_eq!(schema["type"], "object");
            let properties = schema["properties"]
                .as_object()
                .expect("properties parse as JSON");
            for required in schema["required"].as_array().unwrap() {
                assert!(
                    properties.contains_key(required.as_str().unwrap()),
                    "{tool}"
                );
            }
        }
    }

    #[test]
    fn decision_pages_are_the_servers_whatever_the_letter_case() {
        assert!(is_decision_page_path("decisions/approval-abc.md"));
        assert!(is_decision_page_path("Decisions/Approval-abc.md"));
        assert!(is_decision_page_path("DECISIONS/APPROVAL-abc-2.md"));
        assert!(is_decision_page_path("decisions/approval-abc/notes.md"));
        assert!(!is_decision_page_path("decisions/approvals.md"));
        assert!(!is_decision_page_path("decisions/my-approval-1.md"));
        assert!(!is_decision_page_path("knowledge/approval-1.md"));
        assert!(!is_decision_page_path("decisions/sub/approval-1.md"));
    }

    #[test]
    fn handoffs_guard_checks_folder_case_insensitively() {
        assert!(is_handoffs_path("handoffs/task-1.md"));
        assert!(is_handoffs_path("Handoffs/task-1.md"));
        assert!(is_handoffs_path("HANDOFFS/sub/task-1.md"));
        assert!(!is_handoffs_path("decisions/handoffs.md"));
        assert!(!is_handoffs_path("knowledge/handoffs/note.md"));
    }

    #[test]
    fn inbox_and_status_tool_schemas_include_concise_decision_only_guidance() {
        let tools = tool_list(false);
        for tool_name in ["flag_for_owner", "report_up"] {
            let tool = tools
                .iter()
                .find(|t| t["name"] == tool_name)
                .expect(tool_name);
            let desc = tool["description"].as_str().unwrap();
            assert!(
                desc.contains("Never use for status dumps"),
                "{tool_name} description missing anti-noise guidance: {desc}"
            );
            let props = tool["inputSchema"]["properties"].as_object().unwrap();
            for field in ["kind", "title", "body", "task_id", "options", "wait"] {
                let field_desc = props[field]["description"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{tool_name}.{field} missing description"));
                assert!(!field_desc.trim().is_empty());
            }
            assert!(
                props["kind"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("ONLY when an explicit question"),
                "{tool_name}.kind missing strict question guidance"
            );
            let kind_enum: Vec<&str> = props["kind"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert!(
                kind_enum.contains(&"action_needed"),
                "{tool_name}.kind enum missing action_needed: {kind_enum:?}"
            );
            assert!(
                props["wait"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("action_needed"),
                "{tool_name}.wait missing action_needed guidance"
            );
        }
        let status_tool = tools
            .iter()
            .find(|t| t["name"] == "task_set_status")
            .expect("task_set_status");
        assert!(
            status_tool["description"]
                .as_str()
                .unwrap()
                .contains("do not mark a parent task blocked just because child tasks are open")
        );
    }
}
