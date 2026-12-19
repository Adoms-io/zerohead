//! Platform-agnostic chat bridge router (`plan/35` §3–§5):
//!
//! - Outbound mirroring of Inbox items and in-place resolution edits.
//! - Inbound `/pair`, strict single-owner allowlist, opaque single-use callbacks, native
//!   swipe-reply answering/commenting, slash commands, and rate-limited quick task creation.
//!
//! Every inbound action calls the exact same `Engine` and `CompanyDb` paths as `rpc.rs` and
//! `governance.rs` with `Actor::User`. Outbound mirroring never starts, wakes, or retries runs.

use serde_json::{Value, json};
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentHold, AgentId, AgentStatus, Approval, ApprovalDecision,
    ApprovalId, ApprovalStatus, ChatPlatform, CompanyId, DELETE_AGENT_KIND, Event, InboxItem,
    InboxItemId, InboxItemKind, RoutineNotify, RunStatus, SkillScope, SlashCatalogParams,
    SlashExecuteParams, SlashKind, SlashOutcome, SlashSurface, TaskId, TaskKind, TaskPriority,
    TaskStatus, Team, inbox_body_preview_with_limits, now_ms,
};
use zerohead_store::{
    CHAT_CALLBACK_RETENTION_MS, ConsumeCallbackOutcome, NewChatCallback, NewChatDelivery, NewTask,
    RunFilter, StoredChatBridge, TaskPatch, generate_callback_token,
};

use crate::AppState;
use crate::chat::telegram::InlineButton;

const BODY_CLIP_CHARS: usize = 280;
const TITLE_CLIP_CHARS: usize = 120;

/// Inbound text message normalized across Telegram, Slack, and WhatsApp.
#[derive(Debug, Clone)]
pub(crate) struct InboundText {
    pub external_event_id: String,
    pub chat_id: String,
    pub user_id: String,
    pub user_label: String,
    pub text: String,
    pub message_id: String,
    pub reply_to_message_id: Option<String>,
}

/// Inbound button callback normalized across Telegram, Slack, and WhatsApp.
#[derive(Debug, Clone)]
pub(crate) struct InboundCallback {
    pub external_event_id: String,
    pub chat_id: String,
    pub user_id: String,
    pub callback_token: String,
    pub message_id: Option<String>,
}

/// Outbound response produced by handling an inbound message.
#[derive(Debug, Clone)]
pub(crate) struct OutboundReply {
    pub text: String,
    pub buttons: Vec<InlineButton>,
    pub reply_to_message_id: Option<String>,
    /// If set, record the sent reply message in `chat_deliveries` linked to this task so
    /// a follow-up swipe-reply comments on it immediately.
    pub link_task: Option<(CompanyId, TaskId)>,
    /// If set, record the sent message in `chat_deliveries` (e.g. voice confirmation prompt)
    /// so later button edits preserve the original text snapshot.
    pub record_delivery_for: Option<(CompanyId, String)>,
}

/// Outbound response produced by handling an inbound button callback.
#[derive(Debug, Clone)]
pub(crate) struct CallbackOutcome {
    /// Short toast shown to the user (Telegram `answerCallbackQuery`).
    pub toast: String,
    /// If set, edit the original message in place (and strip its buttons).
    pub edit_text: Option<String>,
    /// Optional follow-up text message.
    pub follow_up: Option<String>,
    /// If set alongside `follow_up`, link the sent follow-up message to this task in
    /// `chat_deliveries` so swipe-replies comment on it.
    pub follow_up_link_task: Option<(CompanyId, TaskId)>,
}

fn clip(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_owned()
    } else {
        let head: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn company_prefix(state: &AppState, company_id: &CompanyId) -> String {
    let companies = state.store.list_companies().unwrap_or_default();
    if companies.len() <= 1 {
        return String::new();
    }
    companies
        .into_iter()
        .find(|c| &c.id == company_id)
        .map(|c| format!("[{}] ", c.name))
        .unwrap_or_default()
}

fn kind_label(kind: InboxItemKind) -> &'static str {
    match kind {
        InboxItemKind::Approval => "Approval",
        InboxItemKind::Question => "Question",
        InboxItemKind::ActionNeeded => "Action needed",
        InboxItemKind::Decision => "Decision",
        InboxItemKind::TeamTask => "Team task",
        InboxItemKind::Review => "Review",
        InboxItemKind::RoutineResult => "Routine",
        InboxItemKind::RoutinePaused => "Routine paused",
        InboxItemKind::FailedRun => "Failed run",
        InboxItemKind::ExpiredAccount => "Expired account",
        InboxItemKind::InReview => "In review",
        InboxItemKind::Note => "Note",
        InboxItemKind::SkillProposal => "Skill proposal",
        InboxItemKind::SpendAnomaly => "Spend spike",
    }
}

/// Whether `item` should be mirrored to `bridge` according to `plan/35` §3.1.
pub(crate) fn should_mirror_inbox_item(
    state: &AppState,
    bridge: &StoredChatBridge,
    company_id: &CompanyId,
    item: &InboxItem,
) -> bool {
    if !bridge.enabled || !bridge.config.enabled || item.done_at.is_some() {
        return false;
    }
    // Startup rule: never flood items created before the bridge was paired.
    if let Some(paired_at) = bridge.paired_at
        && item.created_at < paired_at
    {
        return false;
    }
    match item.kind {
        InboxItemKind::Note => false,
        InboxItemKind::InReview => bridge.config.in_review_notify,
        InboxItemKind::RoutineResult => {
            let Some(routine_id) = &item.routine_id else {
                return true;
            };
            state
                .store
                .company(company_id)
                .ok()
                .and_then(|db| db.get_routine(routine_id).ok())
                .map(|r| r.notify == RoutineNotify::EachTime)
                .unwrap_or(true)
        }
        InboxItemKind::Approval
        | InboxItemKind::Question
        | InboxItemKind::ActionNeeded
        | InboxItemKind::Decision
        | InboxItemKind::TeamTask
        | InboxItemKind::Review
        | InboxItemKind::RoutinePaused
        | InboxItemKind::FailedRun
        | InboxItemKind::ExpiredAccount
        | InboxItemKind::SkillProposal
        | InboxItemKind::SpendAnomaly => true,
    }
}

/// Formats an outbound message and creates any opaque callback tokens for `item`.
pub(crate) fn format_inbox_outbound(
    state: &AppState,
    bridge: &StoredChatBridge,
    company_id: &CompanyId,
    item: &InboxItem,
) -> (String, Vec<InlineButton>) {
    let prefix = company_prefix(state, company_id);
    let db = state.store.company(company_id).ok();
    let agent_name = item
        .agent_id
        .as_ref()
        .and_then(|id| db.as_ref().and_then(|d| d.get_agent(id).ok()))
        .map(|a| a.name);
    let header_who = match agent_name {
        Some(name) => format!(" ({name})"),
        None => String::new(),
    };
    let title = clip(&item.title, TITLE_CLIP_CHARS);
    let mut text = format!("{prefix}{}{header_who}: {title}", kind_label(item.kind));

    if !bridge.config.titles_only && !item.body.trim().is_empty() {
        let (preview, _) =
            inbox_body_preview_with_limits(&item.body, &item.title, true, BODY_CLIP_CHARS, 3, 3);
        if !preview.is_empty() {
            text.push_str("\n\n");
            text.push_str(&preview);
        }
    }

    let expires_at = now_ms().saturating_add(CHAT_CALLBACK_RETENTION_MS);
    let mut buttons = Vec::new();
    let make_cb = |action_kind: &str, target_id: &str, payload: Value| -> Option<String> {
        let token = generate_callback_token();
        state
            .store
            .create_chat_callback(NewChatCallback {
                token: token.clone(),
                platform: bridge.platform,
                company_id: company_id.clone(),
                action_kind: action_kind.to_owned(),
                target_id: target_id.to_owned(),
                payload_json: payload.to_string(),
                expires_at,
            })
            .ok()?;
        Some(token)
    };

    match item.kind {
        InboxItemKind::Approval => {
            let approval = item
                .approval_id
                .as_ref()
                .and_then(|id| db.as_ref().and_then(|d| d.get_approval(id).ok()));
            let is_delete_agent = approval
                .as_ref()
                .is_some_and(|a| a.kind.eq_ignore_ascii_case(DELETE_AGENT_KIND));

            if is_delete_agent {
                // High-risk guard: NEVER offer one-tap Approve for delete_agent!
                if bridge.config.confirm_delete_by_reply
                    && let Some(target_name) =
                        approval.as_ref().and_then(approval_target_agent_name)
                {
                    text.push_str(&format!(
                        "\n\nHigh-risk action: open zerohead to approve, or reply `DELETE {target_name}`."
                    ));
                } else {
                    text.push_str(
                        "\n\nHigh-risk action: open zerohead on your computer or web app to approve or reject.",
                    );
                }
            } else if bridge.config.confirm_approvals {
                let code = approval
                    .as_ref()
                    .map(|a| short_confirm_code(a.id.as_str()))
                    .unwrap_or_else(|| "OK".into());
                text.push_str(&format!(
                    "\n\nReply `APPROVE {code}` to approve, or `REJECT {code}` to reject."
                ));
            } else if let Some(ap_id) = &item.approval_id {
                if let Some(tok) = make_cb("approve", ap_id.as_str(), json!({})) {
                    buttons.push(InlineButton {
                        label: "Approve".into(),
                        callback_data: tok,
                    });
                }
                if let Some(tok) = make_cb("reject", ap_id.as_str(), json!({})) {
                    buttons.push(InlineButton {
                        label: "Reject".into(),
                        callback_data: tok,
                    });
                }
            }
        }
        InboxItemKind::Question | InboxItemKind::ActionNeeded => {
            text.push_str("\n\nReply to this message to answer.");
        }
        InboxItemKind::Decision => {
            for (idx, option) in item.options.iter().take(4).enumerate() {
                if let Some(tok) = make_cb(
                    "decision_option",
                    item.id.as_str(),
                    json!({ "choice": option }),
                ) {
                    let display = db
                        .as_ref()
                        .map(|d| d.clean_inbox_label(option))
                        .unwrap_or_else(|| option.clone());
                    buttons.push(InlineButton {
                        label: clip(&display, 32),
                        callback_data: tok,
                    });
                } else {
                    let _ = idx;
                }
            }
        }
        InboxItemKind::TeamTask => {
            if let Some(task_id) = &item.task_id
                && let Some(d) = db.as_ref()
                && let Ok(task) = d.get_task(task_id)
                && let Some(team_id) = &task.assignee_team_id
                && let Ok(agents) = d.list_agents()
            {
                let team_agents: Vec<_> = agents
                    .into_iter()
                    .filter(|a| {
                        a.team_id.as_ref() == Some(team_id) && a.status == AgentStatus::Active
                    })
                    .collect();
                if team_agents.len() <= 6 {
                    for agent in team_agents {
                        if let Some(tok) = make_cb(
                            "team_pick",
                            task_id.as_str(),
                            json!({ "agent_id": agent.id.as_str() }),
                        ) {
                            buttons.push(InlineButton {
                                label: clip(&agent.name, 24),
                                callback_data: tok,
                            });
                        }
                    }
                } else {
                    text.push_str("\n\nOpen zerohead to pick an agent for this team task.");
                }
            }
        }
        InboxItemKind::Review
        | InboxItemKind::RoutineResult
        | InboxItemKind::RoutinePaused
        | InboxItemKind::FailedRun
        | InboxItemKind::ExpiredAccount
        | InboxItemKind::InReview
        | InboxItemKind::SkillProposal
        | InboxItemKind::SpendAnomaly => {
            if let Some(tok) = make_cb("mark_read", item.id.as_str(), json!({})) {
                buttons.push(InlineButton {
                    label: "Mark read".into(),
                    callback_data: tok,
                });
            }
        }
        InboxItemKind::Note => {}
    }

    (text, buttons)
}

fn approval_target_agent_name(approval: &Approval) -> Option<String> {
    approval
        .delete
        .as_ref()
        .map(|d| d.name.trim())
        .filter(|name| !name.is_empty())
        .map(ToOwned::to_owned)
}

fn short_confirm_code(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .rev()
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Handles an inbound private-DM text message for `platform`.
///
/// Returns `Ok(None)` when the message is silently dropped (unpaired stranger, duplicate event).
pub(crate) fn handle_inbound_message(
    state: &AppState,
    platform: ChatPlatform,
    msg: InboundText,
) -> Result<Option<OutboundReply>, String> {
    let now = now_ms();
    // Deduplicate platform redeliveries.
    if !state
        .store
        .mark_chat_inbound_seen(platform, &msg.external_event_id, now)
        .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }

    let Some(bridge) = state
        .store
        .get_chat_bridge(platform)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let text = msg.text.trim();
    if text.is_empty() {
        return Ok(None);
    }

    // Pairing handshake: `/pair <CODE>` (case-insensitive, supports `/pair@botname <CODE>`).
    let mut pair_parts = text.splitn(2, char::is_whitespace);
    let first_tok = pair_parts.next().unwrap_or("");
    let pair_cmd = first_tok.split('@').next().unwrap_or(first_tok);
    if pair_cmd.eq_ignore_ascii_case("/pair") {
        let code = pair_parts.next().map(str::trim).unwrap_or("");
        if !code.is_empty()
            && state
                .store
                .redeem_chat_pair_code(
                    platform,
                    code,
                    &msg.chat_id,
                    &msg.user_id,
                    &msg.user_label,
                    now,
                )
                .map_err(|e| e.to_string())?
        {
            if let Ok(status) = state.store.chat_bridge_status() {
                state.chat.notify(status);
            }
            let host = computer_name();
            return Ok(Some(OutboundReply {
                text: format!("Paired with zerohead on {host}."),
                buttons: vec![],
                reply_to_message_id: Some(msg.message_id),
                link_task: None,
                record_delivery_for: None,
            }));
        }
        // Unmatched or invalid code: silent drop!
        tracing::warn!(
            platform = platform.as_str(),
            "dropped unmatched /pair attempt"
        );
        return Ok(None);
    }

    // Strict single-owner allowlist check BEFORE parsing commands or touching any company DB.
    if !is_paired_owner(&bridge, &msg.chat_id, &msg.user_id) {
        tracing::warn!(
            platform = platform.as_str(),
            "dropped message from unpaired chat peer"
        );
        return Ok(None);
    }

    if !bridge.enabled || !bridge.config.enabled {
        return Ok(None);
    }

    // 1. Native reply to a bridged message.
    if let Some(reply_id) = msg.reply_to_message_id.as_deref()
        && let Some(delivery) = state
            .store
            .find_chat_delivery_by_message(platform, &msg.chat_id, reply_id)
            .map_err(|e| e.to_string())?
    {
        return handle_reply_to_delivery(state, &bridge, &delivery, text, &msg.message_id)
            .map(Some);
    }

    // 2. Slash commands (built-in commands always match first; unmatched fall through to company skills).
    if text.starts_with('/') {
        return handle_slash_command(state, &bridge, text, &msg.message_id, now).map(Some);
    }

    // 3. Quick task creation.
    handle_quick_task(state, &bridge, text, &msg.message_id, now).map(Some)
}

/// Handles an inbound button callback for `platform`.
/// Returns `Ok(None)` if from an unauthorized peer or duplicate event.
pub(crate) fn handle_inbound_callback(
    state: &AppState,
    platform: ChatPlatform,
    cb: InboundCallback,
) -> Result<Option<CallbackOutcome>, String> {
    let now = now_ms();
    if !state
        .store
        .mark_chat_inbound_seen(platform, &cb.external_event_id, now)
        .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    let Some(bridge) = state
        .store
        .get_chat_bridge(platform)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    if !is_paired_owner(&bridge, &cb.chat_id, &cb.user_id) {
        tracing::warn!(
            platform = platform.as_str(),
            "dropped callback from unpaired chat peer"
        );
        return Ok(None);
    }
    if !bridge.enabled || !bridge.config.enabled {
        return Ok(None);
    }

    let consumed = state
        .store
        .consume_chat_callback(platform, &cb.callback_token, now)
        .map_err(|e| e.to_string())?;
    let stored = match consumed {
        ConsumeCallbackOutcome::Consumed(row) => row,
        ConsumeCallbackOutcome::AlreadyConsumed => {
            return Ok(Some(CallbackOutcome {
                toast: "Already handled.".into(),
                edit_text: None,
                follow_up: None,
                follow_up_link_task: None,
            }));
        }
        ConsumeCallbackOutcome::Expired | ConsumeCallbackOutcome::NotFound => {
            return Ok(Some(CallbackOutcome {
                toast: "This button has expired.".into(),
                edit_text: None,
                follow_up: None,
                follow_up_link_task: None,
            }));
        }
    };

    let payload: Value = serde_json::from_str(&stored.payload_json).unwrap_or(Value::Null);
    let delivery = cb
        .message_id
        .as_deref()
        .and_then(|mid| {
            state
                .store
                .find_chat_delivery_by_message(platform, &cb.chat_id, mid)
                .ok()
        })
        .flatten();
    let original_text = delivery
        .as_ref()
        .map(|d| d.text_snapshot.as_str())
        .unwrap_or("");

    let outcome = match stored.action_kind.as_str() {
        "approve" | "reject" => {
            let approval_id = ApprovalId::from(stored.target_id.clone());
            let decision = if stored.action_kind == "approve" {
                ApprovalDecision::Approved
            } else {
                ApprovalDecision::Rejected
            };
            // Defense-in-depth: never allow one-tap callback to approve delete_agent.
            if decision == ApprovalDecision::Approved
                && let Ok(ap) = state.engine.get_approval(&stored.company_id, &approval_id)
                && ap.kind.eq_ignore_ascii_case(DELETE_AGENT_KIND)
            {
                return Ok(Some(CallbackOutcome {
                    toast: "Open zerohead to approve agent deletion.".into(),
                    edit_text: None,
                    follow_up: None,
                    follow_up_link_task: None,
                }));
            }
            match state
                .engine
                .decide_approval(&stored.company_id, &approval_id, decision, None)
            {
                Ok(_) => {
                    let label = if decision == ApprovalDecision::Approved {
                        "Approved"
                    } else {
                        "Rejected"
                    };
                    if let Some(del) = &delivery {
                        let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                    }
                    CallbackOutcome {
                        toast: format!("{label}."),
                        edit_text: Some(append_footer(original_text, &format!("✓ {label}"))),
                        follow_up: None,
                        follow_up_link_task: None,
                    }
                }
                Err(e) => CallbackOutcome {
                    toast: clip(&e.to_string(), 160),
                    edit_text: None,
                    follow_up: None,
                    follow_up_link_task: None,
                },
            }
        }
        "decision_option" => {
            let item_id = InboxItemId::from(stored.target_id.clone());
            let choice = payload.get("choice").and_then(Value::as_str).unwrap_or("");
            match answer_inbox_and_publish(state, &stored.company_id, &item_id, Some(choice), None)
            {
                Ok(_) => {
                    if let Some(del) = &delivery {
                        let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                    }
                    CallbackOutcome {
                        toast: format!("Chose: {choice}"),
                        edit_text: Some(append_footer(
                            original_text,
                            &format!("✓ Answered: {choice}"),
                        )),
                        follow_up: None,
                        follow_up_link_task: None,
                    }
                }
                Err(e) => CallbackOutcome {
                    toast: clip(&e, 160),
                    edit_text: None,
                    follow_up: None,
                    follow_up_link_task: None,
                },
            }
        }
        "team_pick" => {
            let task_id = TaskId::from(stored.target_id.clone());
            let agent_id = payload
                .get("agent_id")
                .and_then(Value::as_str)
                .map(AgentId::from);
            let Some(agent_id) = agent_id else {
                return Ok(Some(CallbackOutcome {
                    toast: "Missing agent.".into(),
                    edit_text: None,
                    follow_up: None,
                    follow_up_link_task: None,
                }));
            };
            let patch = TaskPatch {
                title: None,
                description: None,
                status: None,
                priority: None,
                project_id: None,
                assignee_agent_id: Some(Some(agent_id.clone())),
                assignee_team_id: Some(None),
                parent_task_id: None,
                blocked_by: None,
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                include_subtasks: false,
            };
            match state
                .engine
                .update_task(&stored.company_id, &Actor::User, &task_id, patch)
            {
                Ok(task) => {
                    let agent_name = state
                        .store
                        .company(&stored.company_id)
                        .ok()
                        .and_then(|db| db.get_agent(&agent_id).ok())
                        .map(|a| a.name)
                        .unwrap_or_else(|| "agent".into());
                    if let Some(del) = &delivery {
                        let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                    }
                    CallbackOutcome {
                        toast: format!("Assigned #{} to {agent_name}.", task.number),
                        edit_text: Some(append_footer(
                            original_text,
                            &format!("✓ Assigned to {agent_name}"),
                        )),
                        follow_up: None,
                        follow_up_link_task: None,
                    }
                }
                Err(e) => CallbackOutcome {
                    toast: clip(&e.to_string(), 160),
                    edit_text: None,
                    follow_up: None,
                    follow_up_link_task: None,
                },
            }
        }
        "mark_read" => {
            let item_id = InboxItemId::from(stored.target_id.clone());
            if let Ok(db) = state.store.company(&stored.company_id)
                && let Ok((updated, _)) = db.mark_inbox_read(Some(&item_id), None, None, now)
            {
                for item in updated {
                    state.engine.publish(
                        &stored.company_id,
                        Event::InboxUpdated {
                            item: Box::new(item),
                        },
                    );
                }
            }
            if let Some(del) = &delivery {
                let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
            }
            CallbackOutcome {
                toast: "Marked read.".into(),
                edit_text: Some(append_footer(original_text, "✓ Read")),
                follow_up: None,
                follow_up_link_task: None,
            }
        }
        "voice_confirm" => {
            let transcript = payload
                .get("transcript")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if transcript.is_empty() {
                if let Some(del) = &delivery {
                    let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                }
                CallbackOutcome {
                    toast: "Empty transcript.".into(),
                    edit_text: Some(append_footer(original_text, "✓ Cancelled")),
                    follow_up: None,
                    follow_up_link_task: None,
                }
            } else {
                match handle_quick_task(state, &bridge, transcript, "", now) {
                    Ok(reply) if reply.link_task.is_some() => {
                        if let Some(del) = &delivery {
                            let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                        }
                        CallbackOutcome {
                            toast: "Created.".into(),
                            edit_text: Some(append_footer(original_text, "✓ Task created")),
                            follow_up: Some(reply.text),
                            follow_up_link_task: reply.link_task,
                        }
                    }
                    Ok(reply) => {
                        if let Some(del) = &delivery {
                            let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
                        }
                        CallbackOutcome {
                            toast: clip(&reply.text, 160),
                            edit_text: Some(append_footer(original_text, "✗ Not created")),
                            follow_up: Some(reply.text),
                            follow_up_link_task: None,
                        }
                    }
                    Err(e) => CallbackOutcome {
                        toast: clip(&e, 160),
                        edit_text: None,
                        follow_up: None,
                        follow_up_link_task: None,
                    },
                }
            }
        }
        "voice_cancel" => {
            if let Some(del) = &delivery {
                let _ = state.store.mark_chat_delivery_resolved(&del.id, now);
            }
            CallbackOutcome {
                toast: "Cancelled.".into(),
                edit_text: Some(append_footer(original_text, "✓ Cancelled")),
                follow_up: None,
                follow_up_link_task: None,
            }
        }
        _ => CallbackOutcome {
            toast: "Unknown action.".into(),
            edit_text: None,
            follow_up: None,
            follow_up_link_task: None,
        },
    };
    Ok(Some(outcome))
}

fn is_paired_owner(bridge: &StoredChatBridge, chat_id: &str, user_id: &str) -> bool {
    bridge.paired_chat_id.as_deref() == Some(chat_id)
        && bridge.paired_user_id.as_deref() == Some(user_id)
}

fn answer_inbox_and_publish(
    state: &AppState,
    company_id: &CompanyId,
    item_id: &InboxItemId,
    choice: Option<&str>,
    body: Option<&str>,
) -> Result<zerohead_core::InboxAnswerResult, String> {
    let db = state.store.company(company_id).map_err(|e| e.to_string())?;
    let answered = db
        .answer_inbox_item(item_id, choice, body, now_ms())
        .map_err(|e| e.to_string())?;
    state.engine.publish(
        company_id,
        Event::InboxUpdated {
            item: Box::new(answered.item.clone()),
        },
    );
    if let Some(comment) = &answered.comment {
        state.engine.publish(
            company_id,
            Event::CommentCreated {
                comment: comment.clone(),
            },
        );
    }
    if let Some(task) = &answered.task {
        state
            .engine
            .publish(company_id, Event::TaskUpdated { task: task.clone() });
    }
    Ok(answered)
}

pub(crate) fn handle_reply_to_delivery(
    state: &AppState,
    bridge: &StoredChatBridge,
    delivery: &zerohead_store::StoredChatDelivery,
    text: &str,
    reply_msg_id: &str,
) -> Result<OutboundReply, String> {
    // 1. Open question, action_needed, or decision inbox item.
    if let Some(item_id) = &delivery.inbox_item_id
        && matches!(
            delivery.kind.as_str(),
            "question" | "action_needed" | "decision"
        )
        && delivery.resolved_at.is_none()
    {
        match answer_inbox_and_publish(state, &delivery.company_id, item_id, None, Some(text)) {
            Ok(answered) => {
                // Leave `resolved_at` to `handle_inbox_event` so it edits the original message
                // in place with `✓ Answered` when processing the published `Event::InboxUpdated`.
                let confirmation = if let Some(task) = &answered.task {
                    let who = task
                        .assignee_agent_id
                        .as_ref()
                        .and_then(|id| {
                            state
                                .store
                                .company(&delivery.company_id)
                                .ok()
                                .and_then(|db| db.get_agent(id).ok())
                        })
                        .map(|a| a.name)
                        .unwrap_or_else(|| "the agent".into());
                    format!("Sent to {who} on #{}.", task.number)
                } else {
                    "Answer sent.".into()
                };
                return Ok(OutboundReply {
                    text: confirmation,
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            }
            Err(_) => {
                // Fall through to task comment if item was already answered.
            }
        }
    }

    // 2. Pending approval awaiting typed confirmation (`DELETE <name>` or `APPROVE <code>`).
    if let Some(approval_id) = &delivery.approval_id
        && let Ok(ap) = state.engine.get_approval(&delivery.company_id, approval_id)
        && ap.status == ApprovalStatus::Pending
    {
        let is_delete = ap.kind.eq_ignore_ascii_case(DELETE_AGENT_KIND);
        if is_delete {
            if !bridge.config.confirm_delete_by_reply {
                return Ok(OutboundReply {
                    text:
                        "Agent deletion must be approved in zerohead on your computer or web app."
                            .into(),
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            }
            let Some(target_name) = approval_target_agent_name(&ap) else {
                return Ok(OutboundReply {
                    text: "This agent deletion cannot be confirmed by reply — open zerohead on your computer or web app."
                        .into(),
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            };
            let expected = format!("DELETE {target_name}");
            if text.eq_ignore_ascii_case(&expected) {
                state
                    .engine
                    .decide_approval(
                        &delivery.company_id,
                        approval_id,
                        ApprovalDecision::Approved,
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                // Leave `resolved_at` to `handle_approval_decided` so it edits the original
                // message in place with `✓ Approved`.
                return Ok(OutboundReply {
                    text: format!("Approved deletion of {target_name}."),
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            }
            return Ok(OutboundReply {
                text: format!("To confirm deletion, reply exactly: DELETE {target_name}"),
                buttons: vec![],
                reply_to_message_id: Some(reply_msg_id.to_owned()),
                link_task: None,
                record_delivery_for: None,
            });
        } else if bridge.config.confirm_approvals {
            let code = short_confirm_code(ap.id.as_str());
            if text.eq_ignore_ascii_case(&format!("APPROVE {code}")) {
                state
                    .engine
                    .decide_approval(
                        &delivery.company_id,
                        approval_id,
                        ApprovalDecision::Approved,
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                return Ok(OutboundReply {
                    text: "Approved.".into(),
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            } else if text.eq_ignore_ascii_case(&format!("REJECT {code}")) {
                state
                    .engine
                    .decide_approval(
                        &delivery.company_id,
                        approval_id,
                        ApprovalDecision::Rejected,
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                return Ok(OutboundReply {
                    text: "Rejected.".into(),
                    buttons: vec![],
                    reply_to_message_id: Some(reply_msg_id.to_owned()),
                    link_task: None,
                    record_delivery_for: None,
                });
            }
        }
    }

    // 3. Linked task -> add owner comment.
    if let Some(task_id) = &delivery.task_id {
        state
            .engine
            .add_comment(&delivery.company_id, &Actor::User, task_id, text)
            .map_err(|e| e.to_string())?;
        let number = state
            .store
            .company(&delivery.company_id)
            .ok()
            .and_then(|db| db.get_task(task_id).ok())
            .map(|t| t.number)
            .unwrap_or(0);
        return Ok(OutboundReply {
            text: format!("Commented on #{number}."),
            buttons: vec![],
            reply_to_message_id: Some(reply_msg_id.to_owned()),
            link_task: None,
            record_delivery_for: None,
        });
    }

    // 4. Non-task item.
    Ok(OutboundReply {
        text: "This item has no task to reply to — open zerohead to handle it.".into(),
        buttons: vec![],
        reply_to_message_id: Some(reply_msg_id.to_owned()),
        link_task: None,
        record_delivery_for: None,
    })
}

fn active_company(
    state: &AppState,
    bridge: &StoredChatBridge,
) -> Result<zerohead_core::Company, String> {
    let companies = state.store.list_companies().map_err(|e| e.to_string())?;
    if companies.is_empty() {
        return Err("No company exists yet. Create one in zerohead first.".into());
    }
    if let Some(id) = &bridge.config.default_company_id
        && let Some(c) = companies.iter().find(|c| &c.id == id)
    {
        return Ok(c.clone());
    }
    Ok(companies[0].clone())
}

fn handle_slash_command(
    state: &AppState,
    bridge: &StoredChatBridge,
    text: &str,
    reply_msg_id: &str,
    now: i64,
) -> Result<OutboundReply, String> {
    let mut parts = text.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next().unwrap_or("");
    // Strip optional `@botname` suffix from Telegram commands like `/status@my_bot`.
    let cmd = raw_cmd
        .split('@')
        .next()
        .unwrap_or(raw_cmd)
        .to_ascii_lowercase();
    let arg = parts.next().map(str::trim).unwrap_or("");

    // Built-in bridge commands always take highest priority so reserved commands stay protected.
    let reply_text = match cmd.as_str() {
        "/help" => {
            let company = active_company(state, bridge)
                .map(|c| c.name)
                .unwrap_or_else(|_| "(none)".into());
            format!(
                "Commands:\n\
                 /status — active runs, Inbox counts, and holds\n\
                 /inbox — list open Needs you items\n\
                 /companies — list companies\n\
                 /use <name> — switch active company\n\
                 /pause <agent> — pause an agent\n\
                 /resume <agent> — resume an agent\n\
                 /skills — list slash-invocable company skills\n\
                 /<skill> [@Agent] [text] — create a task using a skill\n\
                 @Agent <text> or plain text — create a task\n\n\
                 Active company: {company}"
            )
        }
        "/skills" => build_skills_summary(state, bridge)?,
        "/status" => build_status_summary(state)?,
        "/inbox" => build_inbox_summary(state, bridge)?,
        "/companies" => {
            let companies = state.store.list_companies().map_err(|e| e.to_string())?;
            if companies.is_empty() {
                "No companies yet.".into()
            } else {
                let active = active_company(state, bridge).ok().map(|c| c.id);
                let lines: Vec<String> = companies
                    .iter()
                    .map(|c| {
                        let mark = if active.as_ref() == Some(&c.id) {
                            " (active)"
                        } else {
                            ""
                        };
                        format!("• {}{mark}", c.name)
                    })
                    .collect();
                format!("Companies:\n{}", lines.join("\n"))
            }
        }
        "/use" => {
            if arg.is_empty() {
                "Usage: /use <company name>".into()
            } else {
                let companies = state.store.list_companies().map_err(|e| e.to_string())?;
                let lower = arg.to_ascii_lowercase();
                let found = companies
                    .iter()
                    .find(|c| c.name.to_ascii_lowercase() == lower)
                    .or_else(|| {
                        companies
                            .iter()
                            .find(|c| c.name.to_ascii_lowercase().starts_with(&lower))
                    });
                match found {
                    Some(c) => {
                        let mut cfg = bridge.config.clone();
                        cfg.default_company_id = Some(c.id.clone());
                        cfg.default_agent_id = None;
                        state
                            .store
                            .set_chat_bridge_options(bridge.platform, cfg)
                            .map_err(|e| e.to_string())?;
                        if let Ok(status) = state.store.chat_bridge_status() {
                            state.chat.notify(status);
                        }
                        format!("Switched active company to {}.", c.name)
                    }
                    None => {
                        format!("No company matching `{arg}`. Send /companies to see the list.")
                    }
                }
            }
        }
        "/pause" | "/resume" => {
            let target_status = if cmd == "/pause" {
                AgentStatus::Paused
            } else {
                AgentStatus::Active
            };
            if arg.is_empty() {
                format!("Usage: {cmd} <agent name>")
            } else {
                let company = active_company(state, bridge)?;
                let db = state
                    .store
                    .company(&company.id)
                    .map_err(|e| e.to_string())?;
                let agents = db.list_agents().map_err(|e| e.to_string())?;
                let lower = arg.to_ascii_lowercase();
                let exact: Vec<_> = agents
                    .iter()
                    .filter(|a| a.name.to_ascii_lowercase() == lower)
                    .collect();
                let matches: Vec<_> = if !exact.is_empty() {
                    exact
                } else {
                    agents
                        .iter()
                        .filter(|a| a.name.to_ascii_lowercase().starts_with(&lower))
                        .collect()
                };
                match matches.as_slice() {
                    [] => format!("No agent matching `{arg}` in {}.", company.name),
                    [only] => {
                        state
                            .engine
                            .set_agent_status(&company.id, &only.id, target_status)
                            .map_err(|e| e.to_string())?;
                        let verb = if target_status == AgentStatus::Paused {
                            "Paused"
                        } else {
                            "Resumed"
                        };
                        format!("{verb} {}.", only.name)
                    }
                    many => {
                        let names: Vec<_> = many.iter().map(|a| a.name.as_str()).collect();
                        format!("Ambiguous agent `{arg}`: {}", names.join(", "))
                    }
                }
            }
        }
        _ => {
            return handle_bridge_skill_command(state, bridge, &cmd, arg, reply_msg_id, now);
        }
    };

    Ok(OutboundReply {
        text: reply_text,
        buttons: vec![],
        reply_to_message_id: Some(reply_msg_id.to_owned()),
        link_task: None,
        record_delivery_for: None,
    })
}

fn build_status_summary(state: &AppState) -> Result<String, String> {
    let companies = state.store.list_companies().map_err(|e| e.to_string())?;
    if companies.is_empty() {
        return Ok("No companies yet.".into());
    }
    let connected_harnesses: std::collections::HashSet<AdapterKind> = state
        .store
        .list_harness_connections()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.harness)
        .collect();
    let now = now_ms();
    let mut sections = Vec::new();
    for company in &companies {
        let Ok(db) = state.store.company(&company.id) else {
            continue;
        };
        let running = db
            .list_runs(
                &RunFilter {
                    status: Some(RunStatus::Running),
                    ..Default::default()
                },
                20,
            )
            .unwrap_or_default();
        let inbox = db.list_inbox_items(false, now).ok();
        let needs = inbox.as_ref().map(|i| i.needs_count).unwrap_or(0);
        let unread = inbox.as_ref().map(|i| i.unread_count).unwrap_or(0);
        let agents = db.list_agents().unwrap_or_default();
        let budget_held = agents
            .iter()
            .filter(|a| {
                a.holds
                    .iter()
                    .any(|h| matches!(h, AgentHold::BudgetReached { .. }))
            })
            .count();
        let disconnected_tools = agents
            .iter()
            .filter(|a| {
                a.status == AgentStatus::Active
                    && matches!(
                        a.adapter,
                        AdapterKind::ClaudeCode
                            | AdapterKind::Codex
                            | AdapterKind::Opencode
                            | AdapterKind::Cursor
                            | AdapterKind::Pi
                            | AdapterKind::Antigravity
                    )
                    && !connected_harnesses.contains(&a.adapter)
            })
            .count();
        let mut line = format!(
            "{}: {} running · {} needs you · {} unread",
            company.name,
            running.len(),
            needs,
            unread
        );
        if db.spend_fault().ok().flatten().is_some() {
            line.push_str(" · spend fault active");
        }
        if budget_held > 0 {
            line.push_str(&format!(" · {budget_held} budget-held"));
        }
        if disconnected_tools > 0 {
            line.push_str(&format!(" · {disconnected_tools} tool disconnected"));
        }
        sections.push(line);
    }
    Ok(sections.join("\n"))
}

fn build_inbox_summary(state: &AppState, bridge: &StoredChatBridge) -> Result<String, String> {
    let company = active_company(state, bridge)?;
    let db = state
        .store
        .company(&company.id)
        .map_err(|e| e.to_string())?;
    let list = db
        .list_inbox_items(false, now_ms())
        .map_err(|e| e.to_string())?;
    let needs: Vec<_> = list
        .items
        .iter()
        .filter(|i| i.done_at.is_none() && i.kind.needs_answer())
        .take(10)
        .collect();
    if needs.is_empty() {
        return Ok(format!(
            "{}: nothing waiting on you ({} unread).",
            company.name, list.unread_count
        ));
    }
    let lines: Vec<String> = needs
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let title = clip(&item.title, 80);
            let opts_suffix = if item.kind == InboxItemKind::Decision && !item.options.is_empty() {
                let labels: Vec<String> = item
                    .options
                    .iter()
                    .take(4)
                    .map(|opt| clip(&db.clean_inbox_label(opt), 24))
                    .filter(|opt| !opt.is_empty())
                    .collect();
                if labels.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", labels.join(" / "))
                }
            } else {
                String::new()
            };
            format!(
                "{}. [{}] {title}{opts_suffix}",
                i + 1,
                kind_label(item.kind),
            )
        })
        .collect();
    Ok(format!(
        "{} — Needs you ({}, {} unread):\n{}",
        company.name,
        list.needs_count,
        list.unread_count,
        lines.join("\n")
    ))
}

fn build_skills_summary(state: &AppState, bridge: &StoredChatBridge) -> Result<String, String> {
    let company = match active_company(state, bridge) {
        Ok(c) => c,
        Err(msg) => return Ok(msg),
    };
    let catalog = crate::slash::catalog(
        state,
        SlashCatalogParams {
            surface: SlashSurface::Bridge,
            company_id: Some(company.id.clone()),
            agent_id: None,
            chat_id: None,
            adapter: None,
        },
    )
    .map_err(|f| f.0.message)?;
    let lines: Vec<String> = catalog
        .entries
        .into_iter()
        .filter(|e| e.kind == SlashKind::Skill)
        .take(15)
        .map(|e| {
            let alias = if e.requires_qualification {
                e.qualified_name
            } else {
                e.name
            };
            if e.description.is_empty() {
                format!("/{alias}")
            } else {
                format!("/{alias} — {}", clip(&e.description, 80))
            }
        })
        .collect();
    if lines.is_empty() {
        Ok(format!(
            "No slash-invocable skills available in {}.",
            company.name
        ))
    } else {
        Ok(format!("Skills in {}:\n{}", company.name, lines.join("\n")))
    }
}

fn handle_bridge_skill_command(
    state: &AppState,
    bridge: &StoredChatBridge,
    cmd: &str,
    arg: &str,
    reply_msg_id: &str,
    now: i64,
) -> Result<OutboundReply, String> {
    let unknown = || OutboundReply {
        text: "Unknown command. Send /help to see available commands.".into(),
        buttons: vec![],
        reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
        link_task: None,
        record_delivery_for: None,
    };
    let company = match active_company(state, bridge) {
        Ok(c) => c,
        Err(_) => return Ok(unknown()),
    };
    let db = state
        .store
        .company(&company.id)
        .map_err(|e| e.to_string())?;
    let agents = db.list_agents().map_err(|e| e.to_string())?;
    let teams = db.list_teams().map_err(|e| e.to_string())?;

    let (target_agent, target_team, body_text) = match resolve_quick_task_target(
        &company.name,
        bridge,
        &agents,
        &teams,
        arg,
        reply_msg_id,
        true,
        true,
    ) {
        Ok(parsed) => parsed,
        Err(reply) => return Ok(reply),
    };

    let skill_input = if body_text.is_empty() {
        cmd.to_owned()
    } else {
        format!("{cmd} {body_text}")
    };
    let Ok(exec) = crate::slash::execute_sync(
        state,
        SlashExecuteParams {
            surface: SlashSurface::Bridge,
            input: skill_input,
            company_id: Some(company.id.clone()),
            agent_id: target_agent.as_ref().map(|a| a.id.clone()),
            task_id: None,
            chat_id: None,
            confirm_agent_update: None,
        },
        true,
    ) else {
        return Ok(unknown());
    };
    let SlashOutcome::DispatchReady {
        invocation: Some(invocation),
        ..
    } = exec.outcome
    else {
        return Ok(unknown());
    };
    // Remote bridge safety: only active company/team/external skills may be invoked;
    // never personal skills, native CLI passthrough, or harness mutations.
    if invocation.kind != SlashKind::Skill
        || !matches!(
            invocation.skill_scope,
            Some(SkillScope::Company | SkillScope::Team | SkillScope::External)
        )
    {
        return Ok(unknown());
    }

    let allowed = state
        .store
        .take_chat_task_rate_slot(bridge.platform, bridge.config.max_tasks_per_hour, now)
        .map_err(|e| e.to_string())?;
    if !allowed {
        return Ok(OutboundReply {
            text: format!(
                "Hourly chat task limit reached ({}/hour). Try again later or raise the cap in Settings -> Chat bridge.",
                bridge.config.max_tasks_per_hour
            ),
            buttons: vec![],
            reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
            link_task: None,
            record_delivery_for: None,
        });
    }

    let (title, description) = if body_text.is_empty() {
        (clip(&invocation.label, TITLE_CLIP_CHARS), String::new())
    } else {
        let mut lines = body_text.lines();
        let first_line = lines.next().unwrap_or(body_text).trim();
        let title = clip(first_line, TITLE_CLIP_CHARS);
        let description =
            if body_text.contains('\n') || first_line.chars().count() > TITLE_CLIP_CHARS {
                body_text.to_owned()
            } else {
                String::new()
            };
        (title, description)
    };

    let assigned_label = target_agent
        .as_ref()
        .map(|a| a.name.clone())
        .or_else(|| target_team.as_ref().map(|t| t.name.clone()));
    let skill_name = invocation.label.clone();

    let task = state
        .engine
        .create_task(
            &company.id,
            NewTask {
                title,
                description,
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: true,
                assignee_agent_id: target_agent.map(|a| a.id),
                assignee_team_id: target_team.map(|t| t.id),
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: invocation.skill_path.clone(),
                invocation: Some(invocation),
            },
        )
        .map_err(|e| e.to_string())?;

    let text = match assigned_label {
        Some(who) => format!(
            "Created task #{} using skill {skill_name} (assigned to {who}).",
            task.number
        ),
        None => format!("Created task #{} using skill {skill_name}.", task.number),
    };
    Ok(OutboundReply {
        text,
        buttons: vec![],
        reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
        link_task: Some((company.id, task.id)),
        record_delivery_for: None,
    })
}

#[allow(clippy::too_many_arguments, clippy::result_large_err)]
fn resolve_quick_task_target<'a>(
    company_name: &str,
    bridge: &StoredChatBridge,
    agents: &[Agent],
    teams: &[Team],
    text: &'a str,
    reply_msg_id: &str,
    allow_empty_body: bool,
    allow_unassigned: bool,
) -> Result<(Option<Agent>, Option<Team>, &'a str), OutboundReply> {
    if let Some(rest) = text.strip_prefix('@') {
        let mut split = rest.splitn(2, char::is_whitespace);
        let mention = split.next().unwrap_or("").trim();
        let remainder = split.next().unwrap_or("").trim();
        if mention.is_empty() || (!allow_empty_body && remainder.is_empty()) {
            return Err(OutboundReply {
                text: "Send `@AgentName <task description>` or `@TeamName <task description>`."
                    .into(),
                buttons: vec![],
                reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
                link_task: None,
                record_delivery_for: None,
            });
        }
        let lower = mention.to_ascii_lowercase();
        let exact_agents: Vec<_> = agents
            .iter()
            .filter(|a| a.name.to_ascii_lowercase() == lower)
            .collect();
        let exact_teams: Vec<_> = teams
            .iter()
            .filter(|t| t.name.to_ascii_lowercase() == lower)
            .collect();
        let (matched_agents, matched_teams) = if !exact_agents.is_empty() || !exact_teams.is_empty()
        {
            (exact_agents, exact_teams)
        } else {
            (
                agents
                    .iter()
                    .filter(|a| a.name.to_ascii_lowercase().starts_with(&lower))
                    .collect(),
                teams
                    .iter()
                    .filter(|t| t.name.to_ascii_lowercase().starts_with(&lower))
                    .collect(),
            )
        };
        if matched_agents.len() == 1 && matched_teams.is_empty() {
            Ok((Some(matched_agents[0].clone()), None, remainder))
        } else if matched_teams.len() == 1 && matched_agents.is_empty() {
            Ok((None, Some(matched_teams[0].clone()), remainder))
        } else if matched_agents.is_empty() && matched_teams.is_empty() {
            Err(OutboundReply {
                text: format!("No agent or team matching `@{mention}` in {company_name}."),
                buttons: vec![],
                reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
                link_task: None,
                record_delivery_for: None,
            })
        } else {
            let mut choices: Vec<String> = matched_agents.iter().map(|a| a.name.clone()).collect();
            choices.extend(matched_teams.iter().map(|t| format!("{} (team)", t.name)));
            Err(OutboundReply {
                text: format!("Ambiguous `@{mention}`: {}", choices.join(", ")),
                buttons: vec![],
                reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
                link_task: None,
                record_delivery_for: None,
            })
        }
    } else {
        // Default intake agent from settings, or sole top-level non-independent agent.
        let default_agent = bridge
            .config
            .default_agent_id
            .as_ref()
            .and_then(|id| agents.iter().find(|a| &a.id == id).cloned())
            .or_else(|| {
                let top: Vec<_> = agents
                    .iter()
                    .filter(|a| a.reports_to.is_none() && !a.independent)
                    .collect();
                if top.len() == 1 {
                    Some(top[0].clone())
                } else {
                    None
                }
            });
        match default_agent {
            Some(agent) => Ok((Some(agent), None, text)),
            None if allow_unassigned => Ok((None, None, text)),
            None => Err(OutboundReply {
                text: "No default intake agent is set. Prefix your message with `@AgentName` or pick a default agent in Settings -> Chat bridge."
                    .into(),
                buttons: vec![],
                reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
                link_task: None,
                record_delivery_for: None,
            }),
        }
    }
}

fn handle_quick_task(
    state: &AppState,
    bridge: &StoredChatBridge,
    text: &str,
    reply_msg_id: &str,
    now: i64,
) -> Result<OutboundReply, String> {
    let company = active_company(state, bridge)?;
    let db = state
        .store
        .company(&company.id)
        .map_err(|e| e.to_string())?;
    let agents = db.list_agents().map_err(|e| e.to_string())?;
    let teams = db.list_teams().map_err(|e| e.to_string())?;

    let (target_agent, target_team, body_text) = match resolve_quick_task_target(
        &company.name,
        bridge,
        &agents,
        &teams,
        text,
        reply_msg_id,
        false,
        false,
    ) {
        Ok(parsed) => parsed,
        Err(reply) => return Ok(reply),
    };

    // Enforce hourly rate limit BEFORE creating the task.
    let allowed = state
        .store
        .take_chat_task_rate_slot(bridge.platform, bridge.config.max_tasks_per_hour, now)
        .map_err(|e| e.to_string())?;
    if !allowed {
        return Ok(OutboundReply {
            text: format!(
                "Hourly chat task limit reached ({}/hour). Try again later or raise the cap in Settings -> Chat bridge.",
                bridge.config.max_tasks_per_hour
            ),
            buttons: vec![],
            reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
            link_task: None,
            record_delivery_for: None,
        });
    }

    let mut lines = body_text.lines();
    let first_line = lines.next().unwrap_or(body_text).trim();
    let title = clip(first_line, TITLE_CLIP_CHARS);
    let description = if body_text.contains('\n') || first_line.chars().count() > TITLE_CLIP_CHARS {
        body_text.to_owned()
    } else {
        String::new()
    };

    let target_label = target_agent
        .as_ref()
        .map(|a| a.name.clone())
        .or_else(|| target_team.as_ref().map(|t| t.name.clone()))
        .unwrap_or_else(|| "Unassigned".into());

    let task = state
        .engine
        .create_task(
            &company.id,
            NewTask {
                title: title.clone(),
                description,
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: true,
                assignee_agent_id: target_agent.map(|a| a.id),
                assignee_team_id: target_team.map(|t| t.id),
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .map_err(|e| e.to_string())?;

    Ok(OutboundReply {
        text: format!("Created #{} for {target_label}: {title}", task.number),
        buttons: vec![],
        reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
        link_task: Some((company.id, task.id)),
        record_delivery_for: None,
    })
}

/// Builds a confirm-first voice transcript message with **Create task** and **Cancel** buttons.
pub(crate) fn build_voice_confirm_reply(
    state: &AppState,
    bridge: &StoredChatBridge,
    transcript: &str,
    reply_msg_id: &str,
) -> Result<OutboundReply, String> {
    let company = active_company(state, bridge)?;
    if !bridge.config.voice_confirm_first {
        return handle_quick_task(state, bridge, transcript, reply_msg_id, now_ms());
    }
    let expires_at = now_ms().saturating_add(CHAT_CALLBACK_RETENTION_MS);
    let confirm_tok = generate_callback_token();
    let cancel_tok = generate_callback_token();
    let group_id = format!("voice:{confirm_tok}");
    state
        .store
        .create_chat_callback(NewChatCallback {
            token: confirm_tok.clone(),
            platform: bridge.platform,
            company_id: company.id.clone(),
            action_kind: "voice_confirm".into(),
            target_id: group_id.clone(),
            payload_json: json!({ "transcript": transcript }).to_string(),
            expires_at,
        })
        .map_err(|e| e.to_string())?;
    state
        .store
        .create_chat_callback(NewChatCallback {
            token: cancel_tok.clone(),
            platform: bridge.platform,
            company_id: company.id.clone(),
            action_kind: "voice_cancel".into(),
            target_id: group_id,
            payload_json: "{}".into(),
            expires_at,
        })
        .map_err(|e| e.to_string())?;

    Ok(OutboundReply {
        text: format!("Heard: \"{}\"", clip(transcript, 600)),
        buttons: vec![
            InlineButton {
                label: "Create task".into(),
                callback_data: confirm_tok,
            },
            InlineButton {
                label: "Cancel".into(),
                callback_data: cancel_tok,
            },
        ],
        reply_to_message_id: (!reply_msg_id.is_empty()).then(|| reply_msg_id.to_owned()),
        link_task: None,
        record_delivery_for: Some((company.id, "voice_confirm".into())),
    })
}

pub(crate) fn append_footer(original: &str, footer: &str) -> String {
    if original.trim().is_empty() {
        footer.to_owned()
    } else if original.contains(footer) {
        original.to_owned()
    } else {
        format!("{original}\n\n{footer}")
    }
}

pub(crate) fn approval_footer(approval: &Approval) -> &'static str {
    match approval.status {
        ApprovalStatus::Approved => "✓ Approved",
        ApprovalStatus::Rejected => "✓ Rejected",
        ApprovalStatus::Pending => "✓ Updated",
    }
}

/// Records an outbound reply linked to a task so swipe-reply immediately comments on it.
pub(crate) fn record_task_reply_delivery(
    state: &AppState,
    platform: ChatPlatform,
    company_id: CompanyId,
    task_id: TaskId,
    chat_id: &str,
    sent_message_id: &str,
    text: &str,
) {
    let _ = state.store.record_chat_delivery(NewChatDelivery {
        platform,
        company_id,
        inbox_item_id: None,
        task_id: Some(task_id),
        approval_id: None,
        kind: "task_created".into(),
        external_chat_id: chat_id.to_owned(),
        external_message_id: sent_message_id.to_owned(),
        text_snapshot: text.to_owned(),
    });
}

fn computer_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "this computer".into())
}

pub(crate) fn config_allows_remote_read_only() -> &'static str {
    "Do this on the computer itself."
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{ChatBridgeConfig, InboxItemSource};
    use zerohead_store::Store;

    #[test]
    fn kind_labels_never_mislabel_non_questions_as_question() {
        assert_eq!(kind_label(InboxItemKind::Question), "Question");
        assert_eq!(kind_label(InboxItemKind::ActionNeeded), "Action needed");
        assert_eq!(kind_label(InboxItemKind::SpendAnomaly), "Spend spike");
        for kind in [
            InboxItemKind::ActionNeeded,
            InboxItemKind::Decision,
            InboxItemKind::Review,
            InboxItemKind::Note,
            InboxItemKind::Approval,
            InboxItemKind::TeamTask,
            InboxItemKind::InReview,
            InboxItemKind::FailedRun,
            InboxItemKind::RoutineResult,
            InboxItemKind::RoutinePaused,
            InboxItemKind::ExpiredAccount,
            InboxItemKind::SkillProposal,
            InboxItemKind::SpendAnomaly,
        ] {
            assert_ne!(kind_label(kind), "Question", "{kind:?} mislabeled");
        }
    }

    #[test]
    fn chat_bridge_preview_strips_boilerplate_and_title_duplication() {
        let (preview, _) = inbox_body_preview_with_limits(
            "### Pricing tier\n\nSummary: Pick Starter ($29) or Pro ($49).\n\n### Background\n- Long appendix that should not flood chat.",
            "Pricing tier",
            true,
            BODY_CLIP_CHARS,
            3,
            3,
        );
        assert_eq!(preview, "Pick Starter ($29) or Pro ($49).");
        assert!(!preview.contains("Summary:"));
        assert!(!preview.contains("Long appendix"));

        let (dup, _) = inbox_body_preview_with_limits(
            "Release checklist.",
            "Release checklist",
            true,
            BODY_CLIP_CHARS,
            3,
            3,
        );
        assert!(dup.is_empty());

        let _ = (ChatBridgeConfig::default(), InboxItemSource::Agent);
        let dir = tempfile::tempdir().unwrap();
        let _store = Store::open(dir.path()).unwrap();
    }

    #[tokio::test]
    async fn bridge_slash_skills_preserves_builtins_and_blocks_personal_and_native() {
        let dir = tempfile::tempdir().unwrap();
        let server = crate::Server::start(crate::Config {
            home: dir.path().join("data"),
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            web_dir: None,
            allowed_hosts: Vec::new(),
            engine: zerohead_engine::EngineConfig::default(),
            push: None,
            connect_url: None,
            harness: crate::harness::HarnessOptions {
                home: Some(dir.path().join("home")),
                ..Default::default()
            },
            update: crate::update::UpdateOptions::default(),
            composio_cli: crate::ComposioCliOptions::default(),
        })
        .await
        .unwrap();
        let state = &server.state;
        let device = zerohead_core::DeviceId::from("local");
        let co = crate::rpc::dispatch(
            state,
            &device,
            "companies.create",
            json!({"name":"Acme"}),
            false,
        )
        .ok()
        .unwrap();
        let co_id = CompanyId::from(co["company"]["id"].as_str().unwrap());
        let alice = crate::rpc::dispatch(
            state,
            &device,
            "agents.create",
            json!({"company_id":co_id,"name":"Alice","title":"Dev","adapter":"claude_code","paused":true}),
            false,
        )
        .ok()
        .unwrap();
        let alice_id = AgentId::from(alice["agent"]["id"].as_str().unwrap());
        // Add a second top-level agent so there is no single implicit default intake agent.
        let _bob = crate::rpc::dispatch(
            state,
            &device,
            "agents.create",
            json!({"company_id":co_id,"name":"Bob","title":"Ops","adapter":"claude_code","paused":true}),
            false,
        )
        .ok()
        .unwrap();

        // Save company skill (bridge-enabled), chat-only company skill, and personal skill.
        crate::rpc::dispatch(
            state,
            &device,
            "skills.save",
            json!({
                "company_id":co_id,"path":"skills/triage.md",
                "frontmatter":{"name":"Triage","description":"Triage incoming issues","surfaces":["bridge","tasks"]},
                "body":"Triage $ARGUMENTS"
            }),
            false,
        )
        .ok()
        .unwrap();
        crate::rpc::dispatch(
            state,
            &device,
            "skills.save",
            json!({
                "company_id":co_id,"path":"skills/chat-only.md",
                "frontmatter":{"name":"Chat Only","surfaces":["chat"]},
                "body":"Chat only"
            }),
            false,
        )
        .ok()
        .unwrap();
        // Descriptionless bridge-enabled company skill must never leak its body excerpt in `/skills`.
        const BRIDGE_BODY_MARKER: &str = "BRIDGE_PRIVATE_BODY_MARKER_4455";
        crate::rpc::dispatch(
            state,
            &device,
            "skills.save",
            json!({
                "company_id":co_id,"path":"skills/quiet.md",
                "frontmatter":{"name":"Quiet","surfaces":["bridge"]},
                "body": format!("{BRIDGE_BODY_MARKER} internal runbook steps.")
            }),
            false,
        )
        .ok()
        .unwrap();
        crate::rpc::dispatch(
            state,
            &device,
            "personal_skills.save",
            json!({
                "path":"skills/private.md",
                "frontmatter":{"name":"Private","surfaces":["all"]},
                "body":"Private personal skill"
            }),
            false,
        )
        .ok()
        .unwrap();

        let bridge = StoredChatBridge {
            platform: ChatPlatform::Telegram,
            enabled: true,
            config: ChatBridgeConfig {
                enabled: true,
                default_company_id: Some(co_id.clone()),
                ..Default::default()
            },
            secrets_sealed: None,
            bot_label: Some("test".into()),
            paired_chat_id: Some("c1".into()),
            paired_user_id: Some("u1".into()),
            paired_label: Some("Owner".into()),
            paired_at: Some(1),
            pair_code_hash: None,
            pair_code_expires_at: None,
            cursor: None,
            hook_url: None,
            voice_api_key_sealed: None,
            last_connected_at: None,
            last_error: None,
            updated_at: 1,
        };
        let now = now_ms();

        // Built-in /help still matches first and mentions /skills.
        let help = handle_slash_command(state, &bridge, "/help", "m1", now).unwrap();
        assert!(help.text.contains("/status"));
        assert!(help.text.contains("/skills"));

        // /skills lists company bridge skills (without body-derived excerpts) and omits personal
        // and chat-only skills.
        let listed = handle_slash_command(state, &bridge, "/skills", "m2", now).unwrap();
        assert!(listed.text.contains("/triage — Triage incoming issues"));
        assert!(listed.text.contains("/quiet"));
        assert!(
            !listed.text.contains(BRIDGE_BODY_MARKER),
            "bridge /skills must not leak body-derived when_to_use: {}",
            listed.text
        );
        assert!(!listed.text.contains("private"));
        assert!(!listed.text.contains("chat-only"));

        // /triage @Alice bug report creates assigned task with invoked_skill_path.
        let assigned =
            handle_slash_command(state, &bridge, "/triage @Alice bug report", "m3", now).unwrap();
        assert!(
            assigned
                .text
                .starts_with("Created task #1 using skill Triage (assigned to Alice)."),
            "{}",
            assigned.text
        );
        let (_, task_id) = assigned.link_task.unwrap();
        let task = state
            .store
            .company(&co_id)
            .unwrap()
            .get_task(&task_id)
            .unwrap();
        assert_eq!(task.invoked_skill_path.as_deref(), Some("skills/triage.md"));
        assert_eq!(task.assignee_agent_id.as_ref(), Some(&alice_id));
        assert_eq!(task.title, "bug report");

        // /triage without @Agent creates unassigned task when no default agent exists.
        let unassigned =
            handle_slash_command(state, &bridge, "/triage check queue", "m4", now).unwrap();
        assert!(
            unassigned
                .text
                .starts_with("Created task #2 using skill Triage."),
            "{}",
            unassigned.text
        );

        // Save a company skill whose slash alias collides with the reserved `/note` command.
        crate::rpc::dispatch(
            state,
            &device,
            "skills.save",
            json!({
                "company_id":co_id,"path":"skills/note.md",
                "frontmatter":{"name":"Note Skill","surfaces":["bridge"]},
                "body":"Should never shadow reserved /note"
            }),
            false,
        )
        .ok()
        .unwrap();

        // Personal skills, native CLI passthrough, control commands, and unknown commands are blocked.
        for blocked in [
            "/personal:private",
            "/private",
            "/claude:review",
            "/agy:plan",
            "/model sonnet",
            "/unknown-cmd remember this",
            "/chat-only",
        ] {
            let reply = handle_slash_command(state, &bridge, blocked, "m5", now).unwrap();
            assert!(
                reply.link_task.is_none() && reply.text.contains("Unknown command"),
                "expected {blocked} to be blocked, got: {}",
                reply.text
            );
        }

        // A company skill named `note` must never shadow the reserved `/note` bridge command.
        let note_reply =
            handle_slash_command(state, &bridge, "/note remember this", "m6", now).unwrap();
        assert!(
            note_reply.link_task.is_none(),
            "company skill `note` must not create a task for reserved /note: {}",
            note_reply.text
        );

        server.shutdown().await;
    }
}
