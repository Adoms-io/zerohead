# All-connector default and agent settings in hiring and management

Built in build 118 (API level 26, company migration `0022_use_all_connectors.sql`).

## Part A: Every agent can use every connector

### 1. Settings and data model

- `CompanySettings.agents_use_all_connectors: bool` (`company_settings.agents_use_all_connectors INTEGER NOT NULL DEFAULT 1`, `#[serde(default)]` on the struct so older servers read as `false` in clients).
  - Updated through `companies.update_settings` (`agents_use_all_connectors: Option<bool>`).
- `Agent.use_all_connectors: Option<bool>` (`agents.use_all_connectors INTEGER`, nullable).
  - `None` (`NULL`): follow the company setting.
  - `Some(true)` (`1`): this agent can use every enabled connector.
  - `Some(false)` (`0`): explicit grants only.
  - Updated through `agents.update` (`use_all_connectors: Option<Option<bool>>`, serde `double_option`) and `agent_update`.

### 2. Single store rule (`CompanyDb::effective_connector_grants`)

- `CompanyDb::effective_connector_grants(agent_id: Option<&AgentId>)` returns:
  - for a live (not archived, not deleted) agent whose `use_all_connectors.unwrap_or(settings.agents_use_all_connectors)` is `true`: all explicit grants on that agent plus a synthetic `ConnectorGrant { scope: ConnectorGrantScope::Connector, .. }` for every enabled connector where the agent has no explicit grant;
  - otherwise: explicit grants only (for a live agent);
  - for an archived or deleted agent: nothing;
  - when `agent_id` is `None`: explicit grants only.
- Explicit narrower grants (`Tools`) always win over the synthetic all-tools grant because synthetic grants are only added for connectors where the agent holds no explicit grant.
- `connectors.grants` still returns explicit grants only.
- Every place that turns grants into agent access uses `effective_connector_grants`:
  - the MCP gateway (`tools/list`, `tools/call`, and per-call approval resolution),
  - the run scheduler (deciding whether the agent needs a run-scoped MCP token).
- Per-call approval rules (`auto`, `always_ask`, `auto_readonly`) are unchanged: a synthetic connector grant uses the connector's own `approval_mode`.

### 3. Clients

- Gated on `ALL_CONNECTORS_API_LEVEL = 26`.
- **Settings** adds a **Connectors for agents** card (`Every agent can use every connector`).
- **Agent detail** adds a **Uses every connector** line (`Company setting (On/Off)` / `On` / `Off`) and notes in the **Tools from connectors** card when every enabled connector is open to the agent.
- **Connector detail → Who may use it** explains when every agent can use the connector under the company setting and lists any agents opted out (`use_all_connectors === false`).
- **Connectors list** summarizes `"every agent may use it"` / `"every agent except N may use it"` when enabled and the company setting is on.
- **Terminal UI** shows **Uses every connector** in an agent's metadata at API level 26.

## Part B: Full settings on `hire_agent` and manager `agent_update`

### 1. `hire_agent` takes all optional agent settings

- `HireAsk` and `HireRequest` carry optional `adapter_config`, `heartbeat_interval_s`, `trust`, `can_edit_own_instructions`, `use_all_connectors`, `team_id`, and a snapshot `team_name` (while keeping `model` working).
- `adapter_config` is merged with `model` and checked by `agent_config::prepare` before inserting the approval or hiring at once (conflicting `model` in both places is refused). Env secrets (`adapter_config.env`) are allowed, stored inside `approvals.hire` in SQLite so the agent gets them on approval, and never returned or logged anywhere else:
  - `hire_details` writes only env key names (never secret values) into `approval.details`.
  - `agent_config::mask_approval` and `mask_event` mask `HireRequest.adapter_config` as `{"env": {"KEY": {"set": true}}}` on every `Approval` returned from `engine` (`approvals.list`, `approvals.get`, `approvals.decide`) and every `ApprovalRequested` / `ApprovalDecided` event.
- `trust` can never exceed the hiring agent's own trust (checked when asking and re-checked on Approve).
- `team_id` must belong to the hiring agent's `plan/23` `reach.teams_below` (checked when asking and re-checked on Approve); on immediate hire or approval, the team is placed on the new agent in the same transaction and `refresh_team_holds` runs in the engine.
- Both `approvals.decide` (`HireCard.tsx`, `web/src/lib/hiring.ts`, TUI `hire_approval_words`) and `hire_details` render all requested settings in plain words, showing secret names only.

### 2. Manager `agent_update` tool

- Managers (`plan/23` `reach`) can update any live agent in `reach.below` in one transaction (`CompanyDb::update_agent_by` + `Engine::update_agent_by`):
  - allowed fields: `name`, `title`, `instructions` (sets `instructions_author` to `agent:<caller>`), `adapter`, `adapter_config` (prepared and validated via `agent_config::prepare`), `heartbeat_interval_s` (`Option<Option<u64>>`), `trust` (never higher than caller's own trust), `can_edit_own_instructions`, `use_all_connectors`;
  - never changes `status`, `reports_to`, `team_id`, or independence;
  - if `adapter` changes, checks `hire_tool_block` so agents can only switch to connected CLI harnesses;
  - refuses self, agents outside `reach.below`, archived agents, or deleted agents in plain words naming the manager's reach;
  - records activity `agent.updated` by `agent:<caller>` and emits `AgentUpdated` (masked) without waking anyone.

## Decided while building

- `agent_update` validates new `adapter` values against connected CLI harnesses (`hire_tool_block`) rather than allowing `http`/`process`, matching `hire_agent` so an agent cannot configure arbitrary URLs or shell commands for a subordinate.
- `hire_agent` stores a `team_name` snapshot on `HireRequest` at request time so approval cards render the team name cleanly without needing an extra lookup or breaking if the team is later renamed/deleted before approval.
- `ConnectorsForAgentsCard` is a separate card in Settings (with a `Plug` icon, matching `OwnInstructionsCard` and `HiringCard`) rather than folded into another section.
- `AgentConnectorsCard` adds a plain note when every enabled connector is open to the agent and keeps the explicit per-connector grants list below it so narrower tool-level grants remain visible and editable.
- `effective_connector_grants` returns no grants at all for archived or deleted agents even when the company setting is on.
