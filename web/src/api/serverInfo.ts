/**
 * What the computer says about itself in its first answer (`connect.status`, `auth.login`):
 * `server: {version, api_level, min_app_level}`. The app has two numbers of its own, and judges
 * by them. The server's version text is only for showing.
 */

/** This app's level. It goes up when the app starts to need a newer computer (below) or the app changes in a way an old computer cannot serve. */
export const APP_LEVEL = 1;
/** The lowest `api_level` the computer must have for this app to work with it. */
export const MIN_SERVER_API_LEVEL = 1;
/**
 * From this level the computer has the seen mark on runs and `runs.list {unseen_failed}`. Below
 * it, failed runs are left out of what needs the owner and are never marked seen (`plan/05` §9).
 */
export const SEEN_MARK_API_LEVEL = 2;

/**
 * From this level the computer answers `costs.by_task`: what each task has cost, in one call.
 * Below it the Tasks list leaves the cost out (it never asks one request per task).
 */
export const TASK_COSTS_API_LEVEL = 3;

/**
 * From this level the computer supports agent onboarding: `agents.create {introduce: true}`
 * creates an introduction task and wakes the new agent once, `Agent` carries who last wrote its
 * instructions, and the agent can call `set_my_instructions`. Below it New agent opens
 * the same steps and sends no `introduce`.
 */
export const ONBOARD_API_LEVEL = 6;

/** Whether the computer supports the New agent steps and the introduction run. */
export function hasAgentOnboarding(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ONBOARD_API_LEVEL;
}

/**
 * From this level the computer remembers other computers (`remotes.list`, `remotes.add_by_code`,
 * `remotes.rename`, `remotes.remove`, `remotes.changed`, and `remote_id` on `auth.login`).
 * Below it a client does not call those methods and does not send `remote_id`.
 */
export const REMOTES_API_LEVEL = 7;

/** Whether the computer can remember other computers. */
export function hasRemotes(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= REMOTES_API_LEVEL;
}

/**
 * From this level the computer updates itself (`update.status`, `update.check`, `update.apply`,
 * `update.set_mode` and the `update.changed` event). Below it a client calls none of them and
 * shows nothing about updates (`plan/10`).
 */
export const UPDATE_API_LEVEL = 8;

/** Whether the computer can update itself. */
export function hasUpdates(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= UPDATE_API_LEVEL;
}

/**
 * From this level the computer verifies and serves signed release notes on `update.status`
 * (`available_notes`, `installed_notes`, `whats_new_unseen`) and accepts `update.dismiss_notes`
 * (`plan/37`).
 */
export const UPDATE_NOTES_API_LEVEL = 36;

/** Whether the computer provides signed release notes on `update.status`. */
export function hasUpdateNotes(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= UPDATE_NOTES_API_LEVEL;
}

/**
 * From this level the computer archives and deletes agents (`agents.archive`, `agents.restore`,
 * `agents.delete`, `agents.list {archived}` and the `agent.deleted` event). Below it the app shows
 * no Archive action and no archive (`plan/12`).
 */
export const ARCHIVE_API_LEVEL = 9;

/** Whether the computer can archive and delete agents. */
export function hasArchive(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ARCHIVE_API_LEVEL;
}

/**
 * From this level an agent can work on its own (`independent` on agents, `agent_id` on every
 * `memory.*` call and event, `plan/14`). Below it a client sends neither and shows no switch.
 */
export const INDEPENDENT_API_LEVEL = 10;

/** Whether agents can work on their own on this computer. */
export function hasIndependentAgents(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= INDEPENDENT_API_LEVEL;
}

/**
 * From this level the computer supports Composio (`composio.status`, `set_key`, `remove_key`,
 * `test_key`, `toolkits`, `connect`, `accounts`, `disconnect`, `toolkit_tools`,
 * `update_version` and the `composio.changed` event, `plan/11`). Below it the app hides all
 * Composio controls and calls none of those methods.
 */
export const COMPOSIO_API_LEVEL = 11;

/** Whether the computer supports Composio toolkits and sign-in. */
export function hasComposio(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= COMPOSIO_API_LEVEL;
}

/**
 * From this level the computer can sign in to Composio through its CLI
 * (`composio.cli_status`, `cli_login`, `cli_logout`, `cli_install`; `plan/28`).
 */
export const COMPOSIO_CLI_API_LEVEL = 30;

/** Whether the computer offers Composio's CLI as well as a project key. */
export function hasComposioCli(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= COMPOSIO_CLI_API_LEVEL;
}

/**
 * From this level the computer supports Composio triggers (`composio.set_triggers`,
 * `triggers.*`, the `trigger.*` events and `triggers` on the Composio status, `plan/11` §6).
 * Below it the app shows no Triggers section and calls none of those methods.
 */
export const TRIGGERS_API_LEVEL = 12;

/** Whether the computer supports Composio triggers. */
export function hasTriggers(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TRIGGERS_API_LEVEL;
}

/**
 * From this level Claude Code takes `disallowed_tools` (Tools blocked), and a run always loads the
 * owner's own settings and MCP servers (no Maximum turns or "Load my…" switches any more).
 */
export const BLOCK_TOOLS_API_LEVEL = 16;

/** Whether the computer can block tools for a Claude Code agent. */
export function hasBlockTools(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= BLOCK_TOOLS_API_LEVEL;
}

/**
 * From this level the computer keeps one OpenRouter key for the install (`openrouter.*`, the
 * `openrouter.changed` event, `plan/15`). Below it the app offers no OpenRouter chip, card or line.
 */
export const OPENROUTER_API_LEVEL = 13;

/** Whether the computer keeps an OpenRouter key for agents on Pi and OpenCode. */
export function hasOpenRouter(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= OPENROUTER_API_LEVEL;
}

/**
 * From this level `agents.create` takes `paused` (`plan/16` §4): the agent is made paused and its
 * introduction waits for Resume. Below it the steps show no "Wait before its first run".
 */
export const PAUSED_CREATE_API_LEVEL = 14;

/** Whether the computer can make an agent paused. */
export function hasPausedCreate(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= PAUSED_CREATE_API_LEVEL;
}

/**
 * From this level `connect.account` takes `marketing_opt_in` on a sign-up ("Email me news about
 * zerohead", plan/18) and passes it to the service. Below it the form shows no box and sends
 * nothing, which the service reads as "no".
 */
export const MARKETING_API_LEVEL = 15;

/** Whether the computer passes the sign-up's choice about email on. */
export function hasMarketingOptIn(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= MARKETING_API_LEVEL;
}

/** From this level the computer keeps routines (`routines.*`, `routine.*` events; `plan/20`). */
export const ROUTINES_API_LEVEL = 17;

/** Whether the computer keeps routines: More → Routines and an agent's routines. */
export function hasRoutines(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ROUTINES_API_LEVEL;
}

/**
 * From this level the computer can link itself to Connect from the app and show a pairing code
 * (`connect.account`, `connect.pair_start`, `connect.pair_cancel`, `connect.remove_device`).
 * Below it the app says to update the computer, and the command line still links it.
 */
export const PAIR_API_LEVEL = 5;

/** Whether the computer can pair a device by code from the app. */
export function hasPairing(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= PAIR_API_LEVEL;
}

/**
 * From this level the computer has `harness.*`: which agent tools (Claude Code, Codex, ...) are
 * installed and connected, and it starts no run for an agent whose tool is not connected. Below
 * it the app shows no Agent tools screen and never says an agent waits for a connection.
 */
export const HARNESS_API_LEVEL = 4;

/** Whether the computer has the agent tools list and the connection rule. */
export function hasHarnesses(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= HARNESS_API_LEVEL;
}

/**
 * From this level the computer has the company's settings (`companies.settings`,
 * `companies.update_settings`, `company.settings_updated`) and `can_edit_own_instructions` on
 * agents (`plan/21`). Below it the app calls none of them and shows neither switch.
 */
export const OWN_INSTRUCTIONS_API_LEVEL = 18;

/** Whether agents can be let change their own instructions. */
export function hasOwnInstructions(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= OWN_INSTRUCTIONS_API_LEVEL;
}

/** Agents hiring without the owner's approval, a company setting (API level 25). */
export const HIRE_WITHOUT_APPROVAL_API_LEVEL = 25;

export function hasHireWithoutApproval(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= HIRE_WITHOUT_APPROVAL_API_LEVEL;
}

/**
 * Every agent can use every enabled connector by default (`agents_use_all_connectors` on
 * `CompanySettings`, `use_all_connectors` on `Agent`; API level 26).
 */
export const ALL_CONNECTORS_API_LEVEL = 26;

export function hasAllConnectors(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ALL_CONNECTORS_API_LEVEL;
}

/**
 * Composio accounts read directly (`composio.import`, multiple accounts per toolkit, all
 * toolkits/tools paged) and `outside_calls_need_approval` on `CompanySettings` (API level 27).
 */
export const COMPOSIO_DIRECT_API_LEVEL = 27;

export function hasComposioDirect(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= COMPOSIO_DIRECT_API_LEVEL;
}

/**
 * From this level the computer has teams (`teams.*`, `team.updated`, `team.deleted`, `team_id` on
 * agents and `agents.update`; `plan/22`). Below it the app calls none of them and draws no team.
 */
export const TEAMS_API_LEVEL = 19;

/** Whether the computer groups agents in teams. */
export function hasTeams(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TEAMS_API_LEVEL;
}

/** From this level a budget can cover a team (`scope: "team"`, `team_id`; plan/22 milestone 2). */
export const TEAM_BUDGET_API_LEVEL = 20;

/** Whether the computer has team budgets. */
export function hasTeamBudgets(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TEAM_BUDGET_API_LEVEL;
}

/**
 * From this level a task can be given to a team (`assignee_team_id` on tasks and on
 * `tasks.create`/`tasks.update`, `asked_agent_id` on tasks; plan/22 milestone 3). Below it the
 * app offers no team in a task's assignee and says no team task needs the owner.
 */
export const TEAM_TASKS_API_LEVEL = 21;

/** Whether the computer can give a task to a team. */
export function hasTeamTasks(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TEAM_TASKS_API_LEVEL;
}

/**
 * From this level company memory has a folder per team (`teams/<team id>/`, plan/22 milestone 4)
 * that only the team's people and the agent above it reach. The memory screens name it by its
 * team only from here.
 */
export const TEAM_MEMORY_API_LEVEL = 22;

/** Whether the computer has team memory. */
export function hasTeamMemory(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TEAM_MEMORY_API_LEVEL;
}

/** Whether the computer can say what each task has cost. */
export function hasTaskCosts(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TASK_COSTS_API_LEVEL;
}

/** Whether the computer has the seen mark on runs. */
export function hasSeenMark(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= SEEN_MARK_API_LEVEL;
}

export interface ServerInfo {
  version: string | null;
  apiLevel: number;
  minAppLevel: number;
}

function level(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.floor(value) : 0;
}

/** A missing `server` field, or a missing number in it, counts as level 0: a computer from before it existed. */
export function readServerInfo(answer: unknown): ServerInfo {
  const server =
    answer && typeof answer === "object" ? (answer as { server?: unknown }).server : undefined;
  const fields = server && typeof server === "object" ? (server as Record<string, unknown>) : {};
  return {
    version: typeof fields["version"] === "string" ? fields["version"] : null,
    apiLevel: level(fields["api_level"]),
    minAppLevel: level(fields["min_app_level"]),
  };
}

/** Which side has to be updated, if either. The computer being too old comes first: reloading would not help. */
export function versionProblem(info: ServerInfo): "server_outdated" | "app_outdated" | null {
  if (info.apiLevel < MIN_SERVER_API_LEVEL) return "server_outdated";
  if (APP_LEVEL < info.minAppLevel) return "app_outdated";
  return null;
}

/**
 * From this level the computer has the live notification (`live` on `push.subscribe`,
 * `push.set_live`; plan/27). Below it the switch is hidden and `live` is not sent.
 */
export const LIVE_API_LEVEL = 29;

/** Whether this computer can show one notification that follows the agents. */
export function hasLiveNotifications(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= LIVE_API_LEVEL;
}

/** The level at which managers may delete without the owner's approval (`agents_delete_without_approval`). */
export const DELETE_WITHOUT_APPROVAL_API_LEVEL = 28;

export function hasDeleteWithoutApproval(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= DELETE_WITHOUT_APPROVAL_API_LEVEL;
}

/**
 * From this level the computer keeps the owner's Inbox (`inbox.*`, `inbox.updated`,
 * `inbox.bulk_read`), `flag_for_owner`, `report_up`, and routine `notify` (`plan/29`).
 */
export const INBOX_API_LEVEL = 31;

export function hasInbox(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= INBOX_API_LEVEL;
}

/**
 * From this level the computer discovers and caches model catalogs (`harness.models`,
 * `openrouter.models`, `harness.models_updated`, `openrouter.models_updated`, and unified
 * `effort` in `adapter_config`; `plan/30`). Below it a client makes zero catalog calls and
 * falls back cleanly to its built-in proper-name catalog.
 */
export const MODEL_CATALOG_API_LEVEL = 32;

export function hasModelCatalog(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= MODEL_CATALOG_API_LEVEL;
}

/**
 * From this level the computer supports chat-first Personal Assistants (`assistants.*`,
 * `Task.last_message_at`, `Task.promoted_from_task_id`, `kind`/`include_chat` on `tasks.list`;
 * `plan/31`).
 */
export const ASSISTANTS_API_LEVEL = 33;

export function hasAssistants(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ASSISTANTS_API_LEVEL;
}

/**
 * From this level the computer supports automatic fallback models on quota, sign-out, or
 * transient overload (`fallback_chain`/`fallback_mode` on agents, `default_fallback_chain` on
 * company settings, `fallback.cooldowns`, `fallback.clear_cooldown`, `fallback.changed`;
 * `plan/32`).
 */
export const FALLBACK_MODELS_API_LEVEL = 34;

export function hasFallbackModels(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= FALLBACK_MODELS_API_LEVEL;
}

/**
 * From this level the computer supports Company Skills, run feedback, and external skill folders
 * (`skills.*`, `skills.sources.*`, `company_skills_need_approval`, `skill.feedback_updated`,
 * `skill.sources_updated`; `plan/33`).
 */
export const SKILLS_API_LEVEL = 35;

export function hasSkills(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= SKILLS_API_LEVEL;
}

/**
 * From this level the computer supports the Antigravity (`agy`) agent harness
 * (`AdapterKind::Antigravity`; `plan/38`). Below it the app does not offer Antigravity.
 */
export const ANTIGRAVITY_API_LEVEL = 37;

export function hasAntigravity(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ANTIGRAVITY_API_LEVEL;
}

/**
 * From this level the computer supports company starter templates and portable bundle export/import
 * (`templates.list`, `companies.export`, `companies.import_preview`, `companies.import`; `plan/36`).
 */
export const TEMPLATES_API_LEVEL = 38;

export function hasTemplates(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TEMPLATES_API_LEVEL;
}

/**
 * From this level the computer supports per-task Git worktrees and optional execution sandboxes
 * (`projects.inspect_git`, `tasks.worktree_*`, `environments.check`, `task.worktree_updated`;
 * `plan/34`).
 */
export const WORKTREES_API_LEVEL = 39;

export function hasWorktrees(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= WORKTREES_API_LEVEL;
}

/**
 * From this level the computer supports the chat-app bridge (Telegram, Slack, WhatsApp:
 * `chat.*` RPCs and `chat.changed` install event; `plan/35`).
 */
export const CHAT_BRIDGE_API_LEVEL = 40;

export function hasChatBridge(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= CHAT_BRIDGE_API_LEVEL;
}

/**
 * From this level the computer supports per-tool enable/disable (`Connector.disabled_tools`,
 * `ConnectorsUpdateParams.disabled_tools`) and the company-wide granular connector access switch
 * (`CompanySettings.granular_connector_access`; `plan/41`).
 */
export const CONNECTOR_TOOL_CONTROLS_API_LEVEL = 41;

export function hasConnectorToolControls(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= CONNECTOR_TOOL_CONTROLS_API_LEVEL;
}

/**
 * From this level the computer supports standalone continuous chat (`standalone_chat.*` RPCs and
 * `standalone_chat.{updated,delta,deleted}` install events; `plan/42`).
 */
export const STANDALONE_CHAT_API_LEVEL = 42;

export function hasStandaloneChat(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= STANDALONE_CHAT_API_LEVEL;
}

/**
 * From this level the computer supports host directory browsing and folder creation
 * (`fs.list_dirs`, `fs.create_dir`; `plan/43`). Local-only: refused on remote sessions.
 */
export const FOLDER_PICKER_API_LEVEL = 43;

export function hasFolderPicker(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= FOLDER_PICKER_API_LEVEL;
}

/**
 * From this level the computer supports agent media attachments (`attachments.list`,
 * `attachments.read`, `attachments.delete`, `standalone_chat.attachments`,
 * `attachment.{created,deleted}`, `standalone_chat.attachment_{created,deleted}`, and local
 * HTTP `/api/attachments/*` delivery; `plan/44`).
 */
export const ATTACHMENTS_API_LEVEL = 44;

export function hasAttachments(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= ATTACHMENTS_API_LEVEL;
}

/**
 * From this level `tasks.update` accepts `include_subtasks: true` alongside `status: "done"` to
 * atomically mark open non-chat descendant subtasks done in the same transaction. Below it, the
 * task header offers only the single-task Mark as done button.
 */
export const TASK_CASCADE_DONE_API_LEVEL = 48;

/** Whether the computer supports cascading Mark as done to open subtasks in one transaction. */
export function hasTaskCascadeDone(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TASK_CASCADE_DONE_API_LEVEL;
}

/**
 * From this level a task can carry its own model and effort override (`Task.model_override`,
 * `Task.effort_override`, `Task.model_override_set_by`, `TasksCreateParams`/`TasksUpdateParams`
 * override fields, and `Run.model_source`), and `tasks.update` accepts `model_override` /
 * `effort_override` (a `null` clears one). Below it the task page shows no override controls and
 * runs never say "task override" (`plan/49`).
 */
export const TASK_MODEL_OVERRIDE_API_LEVEL = 49;

/** Whether the computer supports per-task model and effort overrides. */
export function hasTaskModelOverride(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= TASK_MODEL_OVERRIDE_API_LEVEL;
}

/**
 * From this level agents carry projects (`Agent.project_ids`, `Agent.default_project_id`,
 * `agents.create`/`agents.update`/`hire_agent` accept them, `tasks.create` inherits an
 * assignee's default project; `plan/50`). Below it the agent page shows no Projects line and
 * the New agent steps no project picker.
 */
export const AGENT_PROJECTS_API_LEVEL = 50;

/** Whether the computer supports attaching projects to agents. */
export function hasAgentProjects(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= AGENT_PROJECTS_API_LEVEL;
}

/**
 * From this level a company can turn on full sub-agent control by default
 * (`CompanySettings.agents_full_subagent_control`, `companies.update_settings` accepts it),
 * agents carry `Agent.full_subagent_control` (null = follow the company, some = this agent's
 * own), `agents.create`/`agents.update` accept it, and a gated agent gets the tree-scoped MCP
 * tools (`agent_list`, `team_list`, `task_list_below`, …) plus the extra `agent_update`
 * properties; `plan/49`, API level 51. Below it the Settings card, the agent page's line and
 * the hire facts say nothing about it.
 */
export const SUBAGENT_CONTROL_API_LEVEL = 51;

/** Whether the computer supports full sub-agent control. */
export function hasSubagentControl(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= SUBAGENT_CONTROL_API_LEVEL;
}

/** Owner task uploads and the company Media library. */
export const MEDIA_LIBRARY_API_LEVEL = 52;

export function hasMediaLibrary(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= MEDIA_LIBRARY_API_LEVEL;
}

export const PERSONAL_SKILLS_API_LEVEL = 54;
export function hasPersonalSkills(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= PERSONAL_SKILLS_API_LEVEL;
}

export const SLASH_COMMANDS_API_LEVEL = 55;
export function hasSlashCommands(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= SLASH_COMMANDS_API_LEVEL;
}

export const SLASH_DISPATCH_API_LEVEL = 56;
export function hasSlashDispatch(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= SLASH_DISPATCH_API_LEVEL;
}
