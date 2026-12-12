# 46. Agentic GUI — Phased Implementation Plan

> **Status:** Planned (not implemented). Covers all proposed directions — **Phase 1** (Schema-Driven Interactive UI Blocks), **Phase 2** (Global Control-Plane Command Bar / Operator), and **Phase 3** (Bounded Live Lenses / Adaptive Views) — so each phase can be implemented independently in future PRs without re-litigating architecture, security, or design constraints.

---

## 1. Why

zerohead (`v0.16.0`) already has strong deterministic control-plane screens (Home, Inbox, Tasks, Team, Memory/Skills, Routines, Connectors, Spending, Settings) and three conversational/dispatch entry points (the Home quick-task dock, company-scoped Personal Assistants at `/assistants`, and install-owned Standalone Chat at `/chat`).

Two friction points remain for a solo technical founder:

1. **Unstructured agent-to-owner interactions.** When an agent asks a multi-part question, proposes an org/routine/budget change, or summarizes status across tasks and spend, it writes plain Markdown. The owner must parse prose, navigate across several CRUD screens, and re-type changes by hand.
2. **Multi-step setup and triage overhead.** Common founder intents (*"Create a QA team under Ada with a $30/mo budget and a weekday routine on repo X"*, *"Why is Ada held and what did she spend this week?"*, *"Pause every routine using connector Y"*) span 4–6 screens and multiple RPCs.

An **agentic GUI** closes both gaps — turning agent output into structured, actionable controls and enabling natural-language control-plane operations — **without** sacrificing zerohead's calm aesthetic, strict Content-Security-Policy, or human-in-the-loop safety guarantees.

---

## 2. Hard Invariants & Anti-Goals

Every phase in this plan obeys five non-negotiable rules derived from `PRODUCT.md`, `DESIGN.md`, and `connect/PROTOCOL.md`:

1. **Zero LLM-generated HTML, CSS, or JavaScript.** Hosted builds under `connect.zerohead.app` enforce `script-src 'self'; style-src 'self'` with no `unsafe-inline`, no `eval`, and no untrusted iframes. Every interactive card is rendered by a **static, typed React/TUI component registry** hydrated from schema-validated JSON.
2. **No silent mutations ("Safety over convenience").** Neither an agent nor the global operator may silently mutate budgets, policies, connectors, credentials, or org structure through UI blocks. Every write intent is rendered as a reviewable **Action Proposal** with a deterministic diff and requires an explicit owner confirmation click.
3. **No spoofed approvals or privilege escalation.** UI blocks cannot bypass `approvals`, `hire_agent`, `delete_agent`, local-only boundaries (`fs.*`, Chat Bridge credentials, Connect pairing), or budget/usage holds. Every confirmed action re-runs full server-side authorization and validation on execution.
4. **Stone, water, and light (`DESIGN.md`).**
   - Flat raised surfaces (`--raised`, `--rounded-card`), hairline borders (`--line`), no shadows, gradients, glass, or glow.
   - **One-colour rule:** amber (`--light`) is used *only* when a UI block is actively waiting on the owner's decision (unresolved `DecisionCard` or pending `ActionProposal`). Resolved or informational blocks return to plain neutral stone text.
   - **No multi-panel dashboards** replacing Home or the sidebar.
5. **No fourth chat silo and no runaway spend.** Interactive cards live inside existing streams (Assistants, Tasks, Inbox, Standalone Chat) and an optional `Cmd/Ctrl+K` overlay. Operator turns never auto-retry, respect budget/usage windows, and record spend transparently.

---

## 3. Architecture Overview (Three Phases)

| Phase | Scope | Primary Surface | Backend Impact | Risk / Complexity |
|---|---|---|---|---|
| **Phase 1** | Schema-Driven Interactive UI Blocks | Assistants, Tasks, Inbox, Standalone Chat (+ TUI & Chat Bridge fallback) | `crates/core/src/ui_blocks.rs`, 2 SQLite migrations, `present_ui` MCP tool, `zerohead-ui` parser, block resolution RPCs | Medium — builds the shared typed UI primitive layer |
| **Phase 2** | Global Control-Plane Command Bar (`Cmd/Ctrl+K` "Ask or Act") | App-wide modal/drawer + Home dock toggle | Operator settings (`instance.sqlite`), read-only inspection runtime, `operator.ask` / `operator.apply_plan` RPCs + streaming events | High — introduces an explicit install-level operator model and deterministic plan executor |
| **Phase 3** | Bounded Live Lenses (Pinned Views) | Optional saved views under Home / More (read-only) | Typed query-lens definitions in `company.sqlite` / memory; reuses Phase 1 read-only block renderers | Low–Medium — gated on Phase 1 & 2 adoption |

---

## 4. Phase 1 — Schema-Driven Interactive UI Blocks

### 4.1 Core Data Model (`crates/core/src/ui_blocks.rs`)

Exported to TypeScript via `ts-rs` (matching `crates/core/src/attachments.rs` from `plan/44`).

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UiBlockStatus {
    Active,
    Resolved,
    Dismissed,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum UiBlockPayload {
    /// Structured question / form waiting on the owner's choice or short input.
    DecisionCard {
        title: String,
        summary: Option<String>,
        fields: Vec<DecisionField>,       // cap: 6
        submit_label: Option<String>,     // default "Send answer"
    },
    /// Multi-step typed control-plane change bundle requiring explicit confirmation.
    ActionProposal {
        title: String,
        rationale: Option<String>,
        operations: Vec<ProposedAction>,  // cap: 10
        impact_notes: Vec<String>,        // e.g. budget or policy warnings computed server-side
    },
    /// Live reference to existing zerohead entities (hydrated from RPC/query cache, never stale).
    EntitySnapshot {
        title: Option<String>,
        refs: Vec<EntityRef>,             // cap: 8 (task, agent, team, routine, connector, budget)
    },
    /// Compact structured comparison or status readout (plain text + tabular numerals).
    MetricTable {
        title: String,
        columns: Vec<String>,             // cap: 5
        rows: Vec<Vec<String>>,           // cap: 20
        footnote: Option<String>,
    },
    /// Reviewable checklist (e.g. release steps, verification items; read-only or owner-checkable).
    ChecklistCard {
        title: String,
        items: Vec<ChecklistItem>,        // cap: 12
        interactive: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "input", rename_all = "snake_case")]
#[ts(export)]
pub enum DecisionField {
    SingleChoice {
        key: String,
        label: String,
        options: Vec<ChoiceOption>,       // cap: 8; each has value, label, optional hint
        default_value: Option<String>,
        required: bool,
    },
    MultiChoice {
        key: String,
        label: String,
        options: Vec<ChoiceOption>,       // cap: 8
        required: bool,
    },
    Text {
        key: String,
        label: String,
        placeholder: Option<String>,
        multiline: bool,
        max_len: Option<u32>,             // capped server-side at 2000
        required: bool,
    },
    Toggle {
        key: String,
        label: String,
        default_value: bool,
    },
}
```

#### Typed `ProposedAction` Allowlist

`ProposedAction` is a closed, strongly typed enum — never arbitrary JSON-RPC pass-through:

- `CreateTeam { name, parent_team_id, manager_agent_id }`
- `CreateAgent { name, role, adapter, model, effort, manager_agent_id, team_id, instructions, paused }`
- `UpdateAgent { agent_id, patch }` *(safe non-secret fields only: name, role, instructions, model, effort, team_id, paused)*
- `CreateTask { title, description, assignee_agent_id, assignee_team_id, project_id, priority }`
- `UpdateTask { task_id, status, assignee_agent_id, assignee_team_id }`
- `CreateRoutine { name, schedule, prompt, assignee_agent_id, notify }`
- `ToggleRoutine { routine_id, paused }`
- `SetBudget { scope, target_id, monthly_limit_cents }`
- `ToggleConnectorTool { connector_id, tool_name, disabled }`
- `UpdateCompanyPolicy { field, enabled }` *(strict allowlist of non-security-weakening company preferences only; never touches secrets, remote access, or approval/sandbox-weakening toggles such as `outside_calls_need_approval`, `agents_hire_without_approval`, `agents_delete_without_approval`, `low_trust_requires_sandbox`, or `company_skills_need_approval`)*

**Explicitly excluded from `ProposedAction`:** deleting companies, deleting agents permanently without existing approval flow, weakening approval/sandbox safety gates, reading/writing API keys/secrets, changing Connect/pairing/Chat Bridge credentials, or executing arbitrary shell commands.

### 4.2 Caps & Server-Side Validation (`crates/server/src/ui_blocks.rs`)

- **Per-run / per-turn cap:** at most **4** UI blocks per run or Standalone Chat turn.
- **Payload size cap:** serialized JSON <= **32 KiB** per block.
- **String hygiene:** control characters stripped, strict UTF-8 length caps on titles (140 chars), labels (80 chars), descriptions (600 chars), cell values (200 chars).
- **Entity reference verification:** before persisting an `EntitySnapshot` or `ActionProposal`, the server validates that every referenced `EntityId` exists in the active company (never leaks cross-company IDs) and computes authoritative `impact_notes` server-side (e.g., *"Increases monthly budget by $30"*, *"Resumes 2 paused agents"*).
- **Idempotency & optimistic concurrency:** `ActionProposal` stores a `state_hash` of referenced entities at creation time and an idempotency key on resolution so double-clicks never duplicate teams/agents/tasks.

### 4.3 Storage & Migrations

1. **Company DB (`company/0032_ui_blocks.sql`):**
   - Table `ui_blocks`: `id TEXT PRIMARY KEY`, `company_id TEXT NOT NULL`, `run_id TEXT`, `task_id TEXT`, `comment_id TEXT`, `assistant_thread_id TEXT`, `assistant_message_id TEXT`, `agent_id TEXT`, `kind TEXT NOT NULL`, `status TEXT NOT NULL`, `payload_json TEXT NOT NULL`, `resolution_json TEXT`, `state_hash TEXT`, `created_at INTEGER NOT NULL`, `resolved_at INTEGER`.
   - Indexes on `(task_id, created_at)`, `(assistant_thread_id, created_at)`, and `(status)` for fast hydration.
2. **Instance DB (`instance/0021_standalone_chat_ui_blocks.sql`):**
   - Table `standalone_chat_ui_blocks`: `id TEXT PRIMARY KEY`, `chat_id TEXT NOT NULL REFERENCES standalone_chats(id) ON DELETE CASCADE`, `turn_id TEXT NOT NULL`, `kind TEXT NOT NULL`, `status TEXT NOT NULL`, `payload_json TEXT NOT NULL`, `resolution_json TEXT`, `created_at INTEGER NOT NULL`, `resolved_at INTEGER`.
   - Note: Standalone Chats (`RunSpec.mcp = None`) allow only non-mutating `zerohead-ui` blocks (`DecisionCard`, `MetricTable`, `ChecklistCard`), regardless of whether read-only company context is attached. `ActionProposal` and `EntitySnapshot` are rejected in Standalone Chat so `RunSpec.mcp = None` never becomes a mutation channel.

### 4.4 Agent Emission Paths

- **Company Agents (Tasks & Assistants) — MCP tool `present_ui`:**
  - Registered in `crates/server/src/mcp.rs` alongside `flag_for_owner`, `report_up`, and `attach_media`.
  - Arguments: `{ block: UiBlockPayload, wait_for_owner?: bool }`.
  - When `wait_for_owner: true` on a `DecisionCard` during a task run, integrates with the existing `flag_for_owner` / `blocked` inbox pipeline so the card automatically surfaces on **Home** and **Inbox** as a single actionable amber item (respecting the existing 1-open-question-per-task limit).
  - Prompt guidance added to `crates/engine/src/prompt.rs`: use `present_ui` sparingly when structured choices, compact tables, or multi-step proposals beat prose; never emit decorative cards.
- **Standalone Chat (`plan/42` compatibility — preserving `RunSpec.mcp = None`):**
  - Follows the exact pattern established in `plan/44` (`zerohead-attach`): fenced ```` ```zerohead-ui ```` JSON blocks in the assistant's output are parsed, stripped from raw markdown, strictly validated against the non-mutating allowlist, and stored in `standalone_chat_ui_blocks`. Invalid JSON falls back safely to plain text with zero crash.

### 4.5 Protocol & RPCs (Target `API_LEVEL = 45`)

- `ui_blocks.list` (`{ company_id, task_id?, assistant_thread_id? }`) → returns blocks ordered by `created_at`.
- `ui_blocks.resolve` (`{ company_id, block_id, action: "submit" | "apply" | "dismiss", answers?, selected_op_indices?, force_on_drift? }`) →
  - For `DecisionCard`: validates required fields, marks `Resolved`, appends a clean plain-English owner reply to the task comment / assistant thread (and unblocks the task if `wait_for_owner` was set), and emits `ui_block.updated`.
  - For `ActionProposal`: re-checks `state_hash` (if drifted and `!force_on_drift`, returns structured drift summary without mutating), executes selected `ProposedAction` items through the exact same internal service layer as normal RPCs, writes an `Activity` entry per applied change, and stores per-step outcomes in `resolution_json`.
- `ui_blocks.toggle_check` (`{ company_id, block_id, item_index, checked }`) → toggles checked state on an interactive `ChecklistCard` and emits `ui_block.updated`.
- `standalone_chat.ui_blocks` & `standalone_chat.resolve_ui_block` for `/chat` blocks.
- Real-time events: `ui_block.created`, `ui_block.updated`, `standalone_chat.ui_block_created`, `standalone_chat.ui_block_updated`.

### 4.6 Frontend, TUI, and Chat Bridge Rendering

- **Web (`web/src/components/ui-blocks/`):**
  - `UiBlockStream.tsx`: renders blocks inline under a task passage, Inbox item expansion, Assistant message, or Standalone Chat turn.
  - `DecisionCard.tsx`: uses `--raised`, `--rounded-card`, amber heading/badge *only* while `Active`; single main button (`--action`) for submit; once resolved, collapses to a calm one-line summary (*"Answered: Option B · 2m ago"*) with a `Details` disclosure.
  - `ActionProposalCard.tsx`: shows each `ProposedAction` as a concise hairline-divided row with optional checkbox to include/exclude, server-computed `impact_notes`, drift notice if stale, and `Apply N changes` / `Dismiss`. After applying, turns into a plain linked receipt (*"Created team QA, hired Ada-QA, set $30/mo budget"*).
  - `EntitySnapshotCard.tsx`: compact hairline rows hydrating live state (agent running/held indicator, task status, budget usage bar) directly from TanStack Query hooks.
  - `MetricTableCard.tsx` & `ChecklistCard.tsx`: horizontal-scroll safe on mobile (`<600px`), tabular numerals (`tabular-nums`), 44 px minimum touch targets.
- **TUI (`crates/tui/src/ui_blocks.rs`):** Renders active `DecisionCard` and `ActionProposal` rows in Tasks / Inbox / Chat detail views using existing `Confirm` and `Form` overlays.
- **Chat Bridge (`plan/35`):** Never sends raw JSON. Serializes `DecisionCard` options as numbered replies or inline buttons (reusing `chat_callbacks`), and `ActionProposal` as a concise summary prompting review in the web app for multi-step writes (preserving the safety boundary from `plan/35`).

---

## 5. Phase 2 — Global Control-Plane Command Bar (`Cmd/Ctrl+K` "Ask or Act")

### 5.1 Dual-Mode UX (Zero-Latency First, AI Operator Second)

Triggered via `Cmd/Ctrl+K` anywhere in the app (and a small **Ask / Plan** toggle beside the Home bottom dock).

1. **Instant Local Mode (0 ms, no LLM, works offline/zero-company):**
   - Fuzzy jump to any company, agent, open task, routine, connector, memory page, or Settings section (`/settings/general`, `/settings/company`, `/settings/tools`, `/settings/notifications`, `/settings/devices`).
   - Quick deterministic commands (`Pause all routines`, `Switch theme`, `New task`, `Open Chat`).
2. **Operator Mode (NL Inspect & Plan — triggered on Enter for natural-language input):**
   - Streams a concise plain-English response inside the drawer, optionally attaching Phase 1 `EntitySnapshot`, `MetricTable`, or `ActionProposal` blocks.
   - Examples:
     - *Read-only triage:* `"Why are agents paused right now?"` → inspects holds, usage windows, and budgets; answers in 3 lines with live `EntitySnapshot` links.
     - *Multi-step orchestration:* `"Spin up a Docs team under Maya with a $25/mo budget and a Friday changelog routine"` → returns a single **Action Proposal** card with 3 reviewable operations and one **Apply 3 changes** button.
   - **Follow-up in place:** short ephemeral conversation (up to 6 turns) inside the drawer to refine a plan (*"Make the budget $15 and start paused"*), with a button to dismiss or promote a thread into `/assistants` / `/chat`.

### 5.2 Solving the Local-First LLM Question (`OperatorSettings`)

Because zerohead runs locally with no built-in cloud LLM key:

- New `instance` migration (`instance/0022_operator_settings.sql`) storing `OperatorConfig`:
  - `enabled: bool` (default `false` until configured)
  - `adapter: AdapterKind` (must be an already-connected harness — Claude Code, Codex, OpenCode, Pi, Cursor, Antigravity — or OpenRouter via Pi/OpenCode)
  - `model: Option<String>`
  - `effort: Option<EffortLevel>`
  - `max_turns_per_hour: u32` (default `30`, rate-limited)
- Configured in **Settings → Tools & Integrations** (`OperatorCard.tsx`, directly beside Agent tools and OpenRouter).
- If unconfigured, `Cmd/Ctrl+K` still works in full **Instant Local Mode** and shows a quiet one-line link (*"Connect an operator model in Settings → Tools & Integrations to ask questions or plan changes"*).
- Every operator turn writes a cost record (`source = "operator"`) visible in Spending so nothing is hidden.

### 5.3 Isolated Read-Only Inspector Runtime (`crates/engine/src/operator.rs`)

- **Strict read-only toolset:** The operator subprocess runs in an empty temporary working directory with a dedicated read-only MCP endpoint exposing *only*:
  - `inspect_overview` (company state, active holds, pending approvals count, unread inbox count)
  - `inspect_agents` (org tree, teams, statuses, adapters, models, current tasks)
  - `inspect_tasks` (filtered open/blocked/failed tasks + recent run summaries)
  - `inspect_spend` (budgets, current month spend, usage window states)
  - `inspect_routines` & `inspect_connectors` (enabled connectors, granular access mode, trigger states — **never** secret values)
  - `inspect_settings` (non-secret company policy flags)
  - `emit_operator_plan` (emits a validated Phase 1 `UiBlockPayload` — `ActionProposal`, `EntitySnapshot`, or `MetricTable`)
- **Zero write tools, zero built-in shell/file/web tools:** Running a coding-agent harness in an empty temp directory with a read-only MCP server is *not* sufficient on its own because built-in Bash/filesystem/network tools could still read `~/.zerohead` or invoke the `zerohead` CLI under prompt injection. Every adapter eligible for the Operator runtime must explicitly disable all built-in shell, filesystem, and network tools (enforcing a strict MCP-only tool allowlist to the read-only inspector endpoint); adapters that cannot enforce zero built-in tools are excluded from `OperatorConfig.adapter`. Untrusted text from tasks/memory is also wrapped in explicit data delimiters (matching `plan/42`'s read-only company context framing).
- **Hard timeouts:** 45 s per operator turn, single attempt, cancelable at any time (`operator.cancel`).

### 5.4 Protocol & RPCs (Target `API_LEVEL = 46`)

- `operator.config_get` / `operator.config_set` (local-only for changing adapter/credentials; read-only remotely).
- `operator.ask` (`{ session_id?, company_id?, prompt }`) → starts an operator turn, returns `{ session_id, turn_id }`.
- `operator.cancel` (`{ session_id, turn_id }`).
- `operator.apply_plan` (`{ company_id, plan_id, selected_op_indices, force_on_drift? }`) → delegates to the shared Phase 1 `ActionProposal` executor with full idempotency, drift checking, and `Activity` audit logging.
- Real-time events: `operator.delta` (coalesced text stream), `operator.completed` (final text + validated `UiBlock[]`), `operator.failed`.

---

## 6. Phase 3 — Bounded Live Lenses (Adaptive Views Without Dashboards)

### 6.1 Why Not a Free-Form Adaptive Canvas?

Replacing zerohead's sidebar and calm single-column screens with an LLM-assembled multi-panel canvas would:
- Break `DESIGN.md` (*"Screens hold few things. Don't build dashboards of many panels."*).
- Slow down the 2-second founder check-in on mobile.
- Create brittle layout drift across themes, viewports, and Connect CSP.

### 6.2 What to Build Instead (Only After Phases 1 & 2 Prove Value)

**Saved Lenses (Pinned Views)** — optional, read-only, single-column views defined by a tiny typed query spec (not code) that either the owner or the Phase 2 Operator can propose and pin under **More** (or a single compact section below Home's main list):

```rust
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SavedLens {
    pub id: LensId,
    pub company_id: CompanyId,
    pub title: String,
    pub description: Option<String>,
    pub sections: Vec<LensSection>,   // cap: 4 vertical sections, 1 column max-w 760px
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum LensSection {
    FilteredTasks { status: Vec<TaskStatus>, team_id: Option<TeamId>, limit: u8 },
    TeamBudgetSummary { team_ids: Option<Vec<TeamId>> },
    AgentRoster { filter: AgentFilter },
    RoutineSchedule { include_paused: bool },
    SpendComparison { days: u16 },
}
```

- **Zero LLM calls on page load:** Opening a Saved Lens executes deterministic SQLite queries via one RPC (`lenses.evaluate`) and renders using Phase 1's `EntitySnapshot` and `MetricTable` components.
- **No maintenance burden:** Lenses live as declarative JSON in `company/0033_saved_lenses.sql` (max 10 per company), editable or deletable in one click.
- **Exit gate to start Phase 3:** Only schedule after Phases 1 and 2 have shipped and founder feedback shows recurring read-only triage queries worth pinning.

---

## 7. Verification & Rollout Roadmap

Each phase ships as its own PR(s) against `main`:

1. **PR Series A — Phase 1 (Interactive UI Blocks):**
   - Milestone A1: `crates/core/src/ui_blocks.rs` + `ts-rs` bindings + `company/0032` & `instance/0021` migrations + validation unit tests (cap enforcement, invalid payload rejection, cross-company ID isolation).
   - Milestone A2: `present_ui` MCP tool, Standalone Chat `zerohead-ui` parser, `ui_blocks.*` RPCs, `ActionProposal` executor with drift + idempotency tests.
   - Milestone A3: Web `UiBlockStream` + 5 block renderers wired into `AssistantsPage`, `TaskDetailPage`, `InboxPage`, `StandaloneChatPage`; TUI renderer; Chat Bridge plain-text/button degradation; Vitest + Playwright (dark/light/mobile + Connect CSP checks).
2. **PR Series B — Phase 2 (Control-Plane Command Bar):**
   - Milestone B1: Instant Local `Cmd/Ctrl+K` palette (zero backend changes — ships immediate keyboard navigation value even before AI Operator).
   - Milestone B2: `OperatorConfig` (`instance/0022`), read-only inspector MCP endpoint, `operator.*` RPCs & streaming events, prompt-injection & write-isolation tests.
   - Milestone B3: Operator drawer UI, `OperatorCard` in Settings → Tools & Integrations, Home dock toggle, cost tracking tests, and site docs (`24.agentic-gui.md`).
3. **PR Series C — Phase 3 (Optional Saved Lenses):**
   - Deferred until Phases 1–2 are validated in real daily use.
