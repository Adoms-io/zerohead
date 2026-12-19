//! zerohead Connect as the app sees it: whether the install is linked, the relay connection, and
//! the devices that reach this computer through Connect (design section 9).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{AttachmentId, DeviceId, RemoteId, StandaloneChatId, StandaloneChatMessageId};

/// The server's API level. Raise it by one whenever the server gains something an app may
/// depend on (a method, a field, an event, a form of message), so an app that needs it can tell
/// an older computer apart. 1: `server` in `auth.login` and `connect.status`, the
/// `device_refused` close reason, and batches for relay sessions. 2: the seen mark on runs
/// (`seen_at`, `runs.mark_seen`, `run.updated`) and `runs.list {unseen_failed}`. 3: `costs.by_task`.
/// 4: `harness.*`, the list of agent harnesses and their connection; an agent whose harness is
/// not connected starts no run.
/// 5: pairing a device by code from the app (`connect.account`, `connect.pair_start`,
/// `connect.pair_cancel`, `connect.remove_device`, `pairing` in `connect.status`).
/// 6: agent onboarding (`introduce` on `agents.create`, `instructions_author` and
/// `instructions_updated_at` on `Agent`, and the `set_my_instructions` tool).
/// 7: remembered computers (`remotes.list`, `remotes.add_by_code`, `remotes.rename`,
/// `remotes.remove`, the `remotes.changed` event, and `remote_id` on `auth.login`).
/// 8: updates (`update.status`, `update.check`, `update.apply`, `update.set_mode` and the
/// `update.changed` event).
/// 9: archiving and deleting an agent (`agents.archive`, `agents.restore`, `agents.delete`,
/// `archived` on `agents.list`, `archived_at` and `deleted_at` on `Agent`, the `agent.deleted`
/// event).
/// 10: agents that work on their own (`independent` on `Agent`, `agents.create` and
/// `agents.update`; `agent_id` on every `memory.*` method and on the `memory.*` events).
/// 11: Composio (`composio.status`, `set_key`, `remove_key`, `test_key`, `toolkits`, `connect`,
/// `accounts`, `disconnect`, `toolkit_tools`, `update_version`, `composio.changed` event,
/// `Connector.kind = "composio"` and `Connector.composio`).
/// 12: Composio triggers (`composio.set_triggers`, `triggers` on `ComposioStatus`,
/// `triggers.list`, `types`, `create`, `update`, `delete`, `events`, and the `trigger.event`,
/// `trigger.updated` and `trigger.deleted` events).
/// 13: OpenRouter (`openrouter.status`, `set_key`, `remove_key`, `test_key`, `waiting` and the
/// `openrouter.changed` event; an agent on OpenRouter with no key waits).
/// 14: `paused` on `agents.create` (the agent is made paused; with `introduce`, its
/// introduction waits for the owner to resume it).
/// 15: `marketing_opt_in` on `connect.account` (the sign-up's "Email me news about zerohead";
/// the service asks the address to confirm before anyone is opted in).
/// 16: Claude Code's `disallowed_tools` (Tools blocked); its `max_turns`, `inherit_user_mcp` and
/// `inherit_user_settings` are gone (a run always loads the owner's settings and MCP servers).
/// 17: routines (`routines.list`, `create`, `update`, `pause`, `resume`, `delete`, `run_now`,
/// the `routine.updated` and `routine.deleted` events, and `routine_id` on `tasks.list`).
/// 18: hiring and own instructions (`plan/21`): the agents' tool `hire_agent` and approvals of
/// kind `hire_agent` with `hire`, `companies.settings`, `companies.update_settings` and the
/// `company.settings_updated` event, and `can_edit_own_instructions` on `Agent` and
/// `agents.update`.
/// 19: teams (`plan/22`): `teams.list`, `create`, `update`, `delete`, the `team.updated` and
/// `team.deleted` events, `team_id` on `Agent` and `agents.update`, and the agents' tool
/// `move_to_team`.
/// 20: team budgets (`plan/22` milestone 2): the `team` scope on `Budget`, `BudgetIncident` and
/// `budgets.set`, with `team_id` and `budget_team_id`.
/// 21: a task for a team (`plan/22` milestone 3): `assignee_team_id` and `asked_agent_id` on
/// `Task`, `assignee_team_id` on `tasks.create` and `tasks.update`, and the agents' tool
/// `task_assign`.
/// 22: team memory (`plan/22` milestone 4): `teams/<team id>/` in company memory, read and
/// written with the memory tools only by the team's people and the agent above it.
/// 23: the events `budget.updated` and `budget.deleted`, for a budget set, changed or removed
/// in any scope (also a team's or an agent's budget removed with it).
/// 24: managers (`plan/23`): the agents' tools `team_create`, `team_update`, `team_delete`,
/// `agent_archive`, `agent_restore` and `delete_agent`, a wider `move_to_team`, approvals of kind
/// `delete_agent` with `delete`, and `agent:<id>` as the actor on team and archive activity.
/// 25: `agents_hire_without_approval` on `CompanySettings` and `companies.update_settings`: with
/// it on, `hire_agent` makes the agent at once, active, with no approval. Hiring has no caps.
/// 26: `agents_use_all_connectors` on `CompanySettings` and `companies.update_settings`, and
/// `use_all_connectors` on `Agent` and `agents.update`; `hire_agent` takes every agent setting
/// and `agent_update` updates agents below a manager.
/// 27: Composio accounts read directly (`composio.import`, `user_id` and `imported` on
/// `ConnectorComposio`, multiple accounts per toolkit, all apps/tools paged) and
/// `outside_calls_need_approval` on `CompanySettings` and `companies.update_settings`.
/// 28: managers pause, resume and delete (`agent_pause`, `agent_resume`, and
/// `agents_delete_without_approval` on `CompanySettings` and `companies.update_settings`).
/// 29: live notifications (`plan/27`): `live` on `push.subscribe`, `push.set_live`, and
/// `{live}` on both answers. The live notification itself is a push, not a method.
/// 30: Composio through its CLI (`composio.cli_status`, `cli_login`, `cli_logout`, `cli_install`;
/// `plan/28`). The project key remains for triggers, Windows, and **Use a project key instead**.
/// 31: the owner's Inbox (`inbox.*`, `inbox.updated`, `inbox.bulk_read`), `flag_for_owner`,
/// `report_up`, and routine notification modes (`plan/29`).
/// 32: model discovery and unified effort (`harness.models`, `openrouter.models`,
/// `harness.models_updated`, `openrouter.models_updated`, and `effort` across all five harnesses;
/// `plan/30`).
/// 33: Personal Assistants (`assistants.*`, `Task.last_message_at`, `Task.promoted_from_task_id`,
/// `kind` and `include_chat` on `tasks.list`; `plan/31`).
/// 34: automatic fallback models on quota, sign-out, or transient overload (`fallback_chain` and
/// `fallback_mode` on `Agent` and `agents.update`, `default_fallback_chain` on `CompanySettings`
/// and `companies.update_settings`, `effective_adapter`/`effective_model`/`effective_effort`/
/// `fallback_reason`/`fallback_index` on `Run`, `fallback.cooldowns`, `fallback.clear_cooldown`,
/// and `fallback.changed`; `plan/32`).
/// 35: Company Skills and the learning loop (`skills.*`, `skills.sources.*`,
/// `CompanySettings.company_skills_need_approval`, `skill.feedback_updated`,
/// `skill.sources_updated`, `InboxItemKind::SkillProposal`; `plan/33`).
/// 36: signed release notes (`available_notes`, `installed_notes`, `whats_new_unseen` on
/// `UpdateStatus`, and `update.dismiss_notes`; `plan/37`).
/// 37: Antigravity (`agy`) agent harness (`AdapterKind::Antigravity`; `plan/38`).
/// 38: Company templates and portable export/import (`templates.list`, `companies.export`,
/// `companies.import_preview`, `companies.import`; `plan/36`).
/// 39: Per-task Git worktrees and optional sandboxes (`WorkspaceMode`, `SandboxMode`,
/// `TaskWorktree`, `projects.inspect_git`, `tasks.worktree_*`, `environments.check`,
/// `task.worktree_updated`; `plan/34`).
/// 40: Chat-app bridge (Telegram, Slack, WhatsApp: `chat.*` RPCs and `chat.changed` install
/// event; `plan/35`).
/// 41: Compact connector tools, per-tool enable/disable, and granular access control
/// (`Connector.disabled_tools`, `ConnectorsUpdateParams.disabled_tools`,
/// `CompanySettings.granular_connector_access`,
/// `CompanySettingsUpdateParams.granular_connector_access`; `plan/41`).
/// 42: Standalone continuous chat (`standalone_chat.*` RPCs and `standalone_chat.{updated,delta,deleted}`
/// install events; `plan/42`).
/// 43: Project folder picker (`fs.list_dirs`, `fs.create_dir`; `plan/43`).
/// 44: Agent media attachments (`attachments.list`, `attachments.read`, `attachments.delete`,
/// `standalone_chat.attachments`, `attachment.{created,deleted}`,
/// `standalone_chat.attachment_{created,deleted}`, `attach_media` MCP tool, and local HTTP
/// `/api/attachments/*` delivery; `plan/44`).
/// 45: Tree-scoped manager discovery/update MCP tools (`agent_list`, `team_list`,
/// `task_list_below`, `task_update`, `project_list`, `run_list_recent`), extended `task_create`,
/// write-time blocker DAG acyclicity, and transactional `WakeReason::Unblocked` /
/// `WakeReason::ChildrenDone` wakeups.
/// 46: `action_needed` Inbox kind (`InboxItemKind::ActionNeeded`, `AgentFlagKind::ActionNeeded`)
/// for standalone agent blockers and owner-only unblocks.
/// 47: `spend_anomaly` Inbox kind (`InboxItemKind::SpendAnomaly`): one agent's spend jumped far
/// above its own recent daily average, recorded by the scheduler's pass at most once per agent
/// per day.
/// 48: transactional subtask cascade on `tasks.update` (`include_subtasks`: when `true` alongside
/// `status: "done"`, atomically marks the task and all open non-chat descendants `done`, rejecting
/// external open blockers and emitting `task.updated` for every transitioned task).
/// 49: per-task model and effort overrides (`Task.model_override`, `Task.effort_override`,
/// `Task.model_override_set_by`, `TasksCreateParams`/`TasksUpdateParams` override fields, the
/// `ModelSource` enum and `Run.model_source`), and `Run.effective_adapter` /
/// `Run.effective_model` / `Run.effective_effort` populated for every run, not only fallbacks.
/// 50: agent project attachments (`Agent.project_ids`, `Agent.default_project_id`,
/// `HireRequest.project_ids`, `HireRequest.default_project_id`, the project attachment fields on
/// `AgentsCreateParams` and `AgentsUpdateParams`, and `TasksCreateParams.project_id` distinguishing
/// an omitted value from an explicit `null` so a work task may opt out of inheriting its
/// assignee's `default_project_id`).
/// 51: full sub-agent control (`CompanySettings.agents_full_subagent_control`,
/// `Agent.full_subagent_control`, the same fields on `AgentsCreateParams`,
/// `AgentsUpdateParams` and `CompanySettingsUpdateParams`, and the new `HireRequest` fields
/// `fallback_mode`, `fallback_chain`, `workspace_mode` and `paused`).
/// 52: owner photo and video uploads on a task (`attachments.upload_start`,
/// `attachments.upload_chunk`, `attachments.upload_finish`, `attachments.upload_abort`) and the
/// company media library (`attachments.list_company`, `MediaLibraryItem`, `MediaSourceKind`).
/// 53: shared install-level voice service (`voice.status`, `voice.configure`, `voice.test`,
/// `voice.changed` install event), `notes/` and `people/` memory folders with 3-tier people
/// resolution (`people.resolve`), and Connect-safe chunked Quick Capture (`capture.audio_start`,
/// `capture.audio_chunk`, `capture.audio_finish`, `capture.audio_abort`, `capture.create`).
/// 54: install-owned personal skills and extended skill metadata.
/// 55: cached harness commands and the slash catalog and dispatcher.
/// 56: runtime slash command execution across Standalone Chat, Assistants, Tasks, and Chat Bridge
/// (`StandaloneChatMessage.{message_kind,invocation}`, `Task.{invoked_skill_path,invocation}`,
/// `TaskComment.invocation`, and optional `SlashOutcome::ControlNotice` payload fields).
pub const API_LEVEL: u32 = 56;

/// First level with runtime slash command execution across surfaces.
pub const SLASH_DISPATCH_API_LEVEL: u32 = 56;

pub const SLASH_COMMANDS_API_LEVEL: u32 = 55;

/// First level with the personal skill library.
pub const PERSONAL_SKILLS_API_LEVEL: u32 = 54;

/// API level that introduced Quick Capture, shared voice config, and `people.resolve`.
pub const QUICK_CAPTURE_API_LEVEL: u32 = 53;

/// The lowest app level this server still supports. Raise it only when the server stops
/// supporting what older apps use, so those apps say they must be reloaded.
pub const MIN_APP_LEVEL: u32 = 1;

/// What a client learns about the server it talks to, in `auth.login` and `connect.status`:
/// `{"version": "0.1.0", "api_level": 10, "min_app_level": 1}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ServerInfo {
    /// The server binary's version.
    pub version: String,
    /// [`API_LEVEL`].
    pub api_level: u32,
    /// [`MIN_APP_LEVEL`].
    pub min_app_level: u32,
}

impl ServerInfo {
    /// This server, with the version of the binary that runs it.
    pub fn current(version: &str) -> Self {
        Self {
            version: version.to_owned(),
            api_level: API_LEVEL,
            min_app_level: MIN_APP_LEVEL,
        }
    }
}

/// The relay connection of a running server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RelayState {
    /// The install is not linked: no connection is made to any service.
    NotLinked,
    /// Opening the relay connection.
    Connecting,
    Online,
    /// The relay could not be reached or the connection dropped; it is tried again at `retry_at`.
    Offline,
    /// Another computer connected with this computer's credential. The link stopped and is not
    /// retried until the server restarts or the computer is linked again.
    Replaced,
    /// The service says this computer is no longer linked. The link stopped.
    Unlinked,
    /// The stored link could not be used; `detail` says why.
    Failed,
}

/// The Connect account the install is linked to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectAccount {
    pub user_id: String,
    pub email: String,
    pub name: String,
}

/// A device that has reached, or been refused by, this computer through Connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectDevice {
    /// The device's ID at the Connect service.
    pub connect_device_id: String,
    /// Its entry in the install's device list, while it has one. A refused device has none.
    pub device_id: Option<DeviceId>,
    /// The name it was registered under at the service.
    pub name: String,
    /// Refused on this computer: its sessions are turned away whatever the service says.
    pub refused: bool,
    /// Sessions open now.
    pub sessions: u32,
    pub first_seen_at: i64,
    pub last_seen_at: Option<i64>,
}

/// Everything the app shows about Connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectStatus {
    pub linked: bool,
    /// The service address the install is linked to.
    pub service_url: Option<String>,
    /// This computer's ID at the service.
    pub computer_id: Option<String>,
    pub account: Option<ConnectAccount>,
    pub relay: RelayState,
    /// Why the relay is not online, in words.
    pub detail: Option<String>,
    /// When the next connection attempt is due, while `offline`.
    pub retry_at: Option<i64>,
    pub devices: Vec<ConnectDevice>,
    /// The pairing code on show, if the owner asked for one (level 5). Never the code itself:
    /// that goes only to the connection that asked for it.
    #[serde(default)]
    pub pairing: Option<PairingState>,
}

/// Where a pairing code stands (PROTOCOL.md §10): shown and waiting, used by a device, or gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PairingPhase {
    /// Shown, not used yet.
    Waiting,
    /// A device used it. `device_name` and `connect_device_id` say which.
    Paired,
    /// Ten minutes passed without a device, or the service no longer knows the code.
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PairingState {
    pub phase: PairingPhase,
    /// When the code stops working (Unix milliseconds).
    pub expires_at: i64,
    /// The name the device gave, once one has used the code.
    pub device_name: Option<String>,
    /// The device's ID at the Connect service, to find it in `devices`.
    pub connect_device_id: Option<String>,
}

/// One remembered computer, as a client may see it. The device credential and the keys stay
/// in `connect-remotes.json` and are never in this struct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RemoteComputer {
    pub id: RemoteId,
    /// The name the owner gave it on this computer.
    pub name: String,
    /// The computer's ID at the Connect service.
    pub computer_id: String,
    /// This computer's device ID at that computer, at the Connect service.
    pub device_id: String,
    pub added_at: i64,
    /// When a local client last had a session open to it. Absent until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_connected_at: Option<i64>,
}

/// What `auth.login` says once the connection is bound to a remembered computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemoteBinding {
    pub id: RemoteId,
    pub name: String,
    /// The device ID at the Connect service, the one a refusal names.
    pub connect_device_id: String,
}

/// An event that concerns the whole install rather than one company. It reaches every
/// signed-in connection, and its frame has no `company_id`:
/// `{"event":"connect.changed","seq":43,"data":{"status":{…}}}`.
/// `remotes.changed` is the list of remembered computers, and it is sent only to connections
/// that are not themselves remote.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data")]
#[ts(export)]
pub enum InstallEvent {
    /// The relay state, the account or the Connect devices changed.
    #[serde(rename = "connect.changed")]
    ConnectChanged { status: Box<ConnectStatus> },
    /// The list of remembered computers changed.
    #[serde(rename = "remotes.changed")]
    RemotesChanged { remotes: Vec<RemoteComputer> },
    /// The update state changed: a check, a phase, the mode. Sent to every signed-in connection,
    /// remote ones included (they may see the state, not change it).
    #[serde(rename = "update.changed")]
    UpdateChanged {
        status: Box<crate::update::UpdateStatus>,
    },
    /// The install-level Composio key state changed. Sent to every signed-in connection, remote
    /// ones included (they may see the state, not set or remove the key).
    #[serde(rename = "composio.changed")]
    ComposioChanged {
        status: Box<crate::composio::ComposioStatus>,
    },
    /// The install's OpenRouter key was set, checked or removed. Sent to every signed-in
    /// connection, remote ones included (they may see the state, not change it).
    #[serde(rename = "openrouter.changed")]
    OpenRouterChanged {
        status: Box<crate::openrouter::OpenRouterStatus>,
    },
    /// The install's chat-app bridge state changed (`plan/35`, API level 40). Sent to every
    /// signed-in connection, remote ones included (secrets are never included).
    #[serde(rename = "chat.changed")]
    ChatChanged {
        status: Box<crate::chat::ChatBridgeStatus>,
    },
    /// A standalone chat was created, updated, or finished a turn (`plan/42`, API level 42).
    #[serde(rename = "standalone_chat.updated")]
    StandaloneChatUpdated {
        chat: Box<crate::standalone_chat::StandaloneChatSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        message: Option<crate::standalone_chat::StandaloneChatMessage>,
    },
    /// Streaming text delta or activity indicator for an in-flight standalone chat reply.
    #[serde(rename = "standalone_chat.delta")]
    StandaloneChatDelta {
        chat_id: StandaloneChatId,
        message_id: StandaloneChatMessageId,
        seq: u64,
        delta: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        activity: Option<String>,
    },
    /// A standalone chat was deleted (`plan/42`, API level 42).
    #[serde(rename = "standalone_chat.deleted")]
    StandaloneChatDeleted { chat_id: StandaloneChatId },
    /// An attachment was added to a standalone chat (`plan/44`, API level 44).
    #[serde(rename = "standalone_chat.attachment_created")]
    StandaloneChatAttachmentCreated {
        chat_id: StandaloneChatId,
        attachment: Box<crate::attachments::Attachment>,
    },
    /// An attachment was deleted from a standalone chat (`plan/44`, API level 44).
    #[serde(rename = "standalone_chat.attachment_deleted")]
    StandaloneChatAttachmentDeleted {
        chat_id: StandaloneChatId,
        attachment_id: AttachmentId,
    },
    #[serde(rename = "personal_skills.changed")]
    PersonalSkillsChanged {},
    #[serde(rename = "harness.commands_updated")]
    HarnessCommandsUpdated { harness: crate::AdapterKind },
    /// The install-level voice transcription configuration changed (API level 53). Sent to every
    /// signed-in connection, remote ones included (secrets are never included).
    #[serde(rename = "voice.changed")]
    VoiceChanged {
        status: Box<crate::capture::VoiceStatus>,
    },
}

/// An install event as sent to a client. `seq` is the connection's event counter, shared with
/// company events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InstallEventFrame {
    pub seq: u64,
    #[serde(flatten)]
    pub event: InstallEvent,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{AuthLoginParams, AuthLoginResult, RemotesListResult};
    use serde_json::json;

    #[test]
    fn an_install_event_frame_has_no_company_id() {
        let status = ConnectStatus {
            linked: false,
            service_url: None,
            computer_id: None,
            account: None,
            relay: RelayState::NotLinked,
            detail: None,
            retry_at: None,
            devices: vec![],
            pairing: None,
        };
        let frame = InstallEventFrame {
            seq: 3,
            event: InstallEvent::ConnectChanged {
                status: Box::new(status),
            },
        };
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["event"], "connect.changed");
        assert_eq!(value["seq"], 3);
        assert_eq!(value["data"]["status"]["relay"], json!("not_linked"));
        assert!(value.get("company_id").is_none());
    }

    #[test]
    fn remembered_computers_round_trip_at_api_level_eight() {
        const { assert!(API_LEVEL >= 8) };
        let remote = RemoteComputer {
            id: crate::ids::RemoteId::new(),
            name: "Home".into(),
            computer_id: "computer-1".into(),
            device_id: "device-1".into(),
            added_at: 10,
            last_connected_at: None,
        };
        let list = RemotesListResult {
            remotes: vec![remote.clone()],
            local_name: "This computer".into(),
        };
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(json["local_name"], "This computer");
        assert!(json["remotes"][0].get("credential").is_none());
        assert_eq!(
            serde_json::from_value::<RemotesListResult>(json).unwrap(),
            list
        );
        let frame = InstallEventFrame {
            seq: 4,
            event: InstallEvent::RemotesChanged {
                remotes: vec![remote.clone()],
            },
        };
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["event"], "remotes.changed");
        assert!(value.get("company_id").is_none());
        let binding = RemoteBinding {
            id: remote.id.clone(),
            name: remote.name.clone(),
            connect_device_id: remote.device_id.clone(),
        };
        let login = AuthLoginResult {
            device: crate::model::Device {
                id: crate::ids::DeviceId::from("d"),
                name: "Laptop".into(),
                created_at: 1,
                last_seen_at: None,
                connect_device_id: None,
            },
            server: None,
            remote: Some(binding.clone()),
        };
        let login_json = serde_json::to_value(&login).unwrap();
        assert_eq!(login_json["remote"]["connect_device_id"], "device-1");
        let params = AuthLoginParams {
            token: "local-token".into(),
            remote_id: Some(remote.id),
        };
        let params_json = serde_json::to_value(&params).unwrap();
        assert_eq!(params_json["remote_id"], binding.id.as_str());
        assert_eq!(
            serde_json::from_value::<AuthLoginParams>(params_json).unwrap(),
            params
        );
    }
}
