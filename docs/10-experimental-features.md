# 10 — Experimental, Emerging & Retired Features

The reference system uses a strict, tiered feature-flag architecture to ship ambitious UX experiments, third-party assistant bridges, and cloud-managed previews without destabilizing the core control plane. This document covers the feature-flag mechanism, every experimental and emerging subsystem in `v2026.1117.0` (including nightly/source-visible features), and retired features with their modern replacements.

---

## 1. Feature-Flag Architecture & Operator Controls

### 1.1 Storage, Tiers & Evaluation Precedence
Experimental toggles live on `instance_settings.experimental` (JSONB), read via `GET /api/instance/settings/experimental` and mutated by instance admins via `PATCH /api/instance/settings/experimental` (strict Zod schema — unknown keys return `400`).

Every flag belongs to one of three platform tiers (published per release in `feature-catalog.json`):

| Tier | Who Controls It | Persistence | Behavior |
|---|---|---|---|
| **`preference`** | Instance admin (UI/API) | Stored in DB | Standard toggleable feature. |
| **`managed`** | Cloud control plane (`REF_MANAGED_CONFIG`) | Never persisted to DB; re-asserted on every read | Locked with *"Managed by reference-system Cloud"* badge; writes returning a different value fail with `403`. |
| **`floor`** | Operator hard gate (`REF_HIDDEN_SETTINGS`) | Env-only overlay | Hides UI surfaces and (for protected endpoints like `company.import`) returns `403 settings_operator_managed`. |

- **Fail-Closed Boot Parsing**: Malformed JSON, unknown keys, non-managed feature keys, or credential-looking fields (`api_key`, `token`, `secret`, `password`, `credential` at any depth) inside `REF_MANAGED_CONFIG` or `REF_SETTING_DEFAULTS` **abort server startup**.
- **Per-User vs. Instance-Wide Flags**:
  - Instance-wide flags gate APIs and sidebar entries for the entire instance (turning off returns `404` or `403` cleanly without deleting stored data).
  - Personal UI shell toggles (such as `classicWorkspaceEnabled`) are stored per user via user preferences so operators can opt in/out independently.
- **Hidden Settings Wildcards**: `REF_HIDDEN_SETTINGS` accepts comma-separated surface keys (`instance.profile`, `instance.experimental.*`, `company.secrets.vaults`, etc.) plus `!` negations; explicit/page-level hides always win.

---

## 2. Cases & Reusable Workflows (`enableCases`)

**Purpose**: Coordinate long-running work that outlives a single agent turn (e.g., *triage -> implement -> verify -> fix -> ship* or *research -> draft -> edit*) without scattering context, conversation history, workspace state, and review rules across disconnected tickets.

### 2.1 Data Model & Core Concepts
- **Case**: Persistent record with company-scoped identifier (e.g. `PAP-C12`), optional unique `key` (e.g. `<release>/<slug>`), `type`, `status`, `title`, `summary`, structured `fields` (JSONB), `labels`, `attachments`, optional parent/child case links (e.g., campaign -> deliverables), and links to tasks with roles `origin | work | reference`.
- **Primary Task**: Exactly **one** task carries the case and moves from agent to agent, preserving a single conversation thread and a single execution workspace across all handoffs.
- **Workflow Keyed Document**: On case creation, workflow instructions are written into the primary task's keyed `workflow` document. It contains plain prose describing phases, owners, evidence requirements, human-check points, and correction-round limits — plus an optional Mermaid `stateDiagram-v2` diagram as a visual map.
- **Advisory Phases**: Phase names (`triage`, `build`, `review`, `done`) and Mermaid diagrams are **advisory labels, not an execution engine**. Real enforcement (budgets, execution policies, approvals, privacy boundaries, completion contracts) still comes from normal task governance.

### 2.2 Deferred Atomic Handoff State Machine
To guarantee two agents never collide on the same task or workspace during a handoff, the reference system uses a crash-safe, outbox-style handoff state machine (`case_handoffs`):

```mermaid
stateDiagram-v2
    [*] --> PendingTransfer: Outgoing agent records handoff & ends turn
    PendingTransfer --> WaitingEditConflict: Workflow doc edited concurrently
    WaitingEditConflict --> CancelledBeforeTransfer: Operator cancels & re-handoffs
    PendingTransfer --> AppliedWaitingDelivery: Outgoing run stopped AND workspace settled
    AppliedWaitingDelivery --> Delivered: Reassigned to next agent + wake queued
    AppliedWaitingDelivery --> DeliveryCancelled: Task cancelled / reassigned manually
    PendingTransfer --> WaitingTaskCompletion: Target phase == "done"
    WaitingTaskCompletion --> CaseClosed: Task completion passes all gates
    WaitingTaskCompletion --> CancelledBeforeTransfer: Run stopped / task reassigned / cancelled
```

- **Key Guarantees**:
  1. **Deferred Transfer**: Reassignment does NOT happen while the outgoing run is still active or its workspace sync/finalization is incomplete.
  2. **Session Preservation**: If a case cycles back to an agent that worked an earlier phase (e.g. *build -> verify -> fix*), that agent resumes its own prior session. An agent can also hand off to itself to enter a new phase cleanly.
  3. **Edit Conflict Protection**: If a human edits the task's `workflow` document while a handoff is waiting to apply, the reference system refuses to overwrite it and parks the handoff in conflict state.
  4. **Safe Closure**: Handing off to phase `done` does not immediately close the case; the case closes **only** when the primary task's completion passes all normal gates (execution policy reviews, approvals, pending interaction cards).

### 2.3 Reusable Workflows & UI
- **Reusable Workflows (`case_workflows`)**: Company-shared `{ name, prompt }` templates managed via agent tools or Workflows API (no UI editor/delete yet). Starting a case **copies** the prompt into the task's `workflow` doc so editing the template never mutates in-flight cases mid-turn.
- **Per-Handoff Sync Modes**: Each handoff chooses `Keep` (current doc), `Switch` (another template), `Refresh` (re-pull latest prompt from current template), or `Detach` (keep prose, sever template link). Prompt snapshots are frozen when the handoff is accepted and applied atomically once the outgoing run settles.
- **Cases UI**: Read-only list (`/cases`, 50/page, URL-persisted search/filter/sort/group/column visibility) and Case Detail page displaying *Work* (primary task, workflow, phase, agent), *Details* (fields), *Documents* (aggregated across primary + linked tasks without duplicating files), *Attachments*, *Handoffs* history, *Related tasks/cases*, and *View in Audit*.
- **Privacy**: Cases never widen visibility — they inherit access boundaries from originating tasks and projects, and handoffs fail if the target agent lacks permission to read the task.

---

## 3. Areas & Responsibilities Dashboard (`enableResponsibilities`)

> **Release note:** Documented on the `nightly` docs branch (PR `#204`, base `v2026.1117.0`, migrations `0492–0497`); live `/experimental/responsibilities.md` returns 404 until GA.

**Purpose**: Replace the classic operational metrics dashboard (agent counts, ticket counts, raw spend) with a **person-centered accountability home** organized around outcomes the human actually cares about.

### 3.1 Private Per-User Hierarchy
When enabled, `/responsibilities` becomes the default company home (**Dashboard** in sidebar; classic dashboard stays reachable at `/dashboard`):
- **Strictly Private Per User**: Every person within a company has their own private Areas & Responsibilities dashboard — not even company admins can read or edit another person's dashboard. All conversations spawned from it (*"Create my dashboard"*, *"Edit my dashboard"*, bar-setting, status requests, routine offers) are private to that user + agent.
- **Structure**:
  1. **Area** (e.g., *Fundraising*, *Hiring*, *Product*): Foldable container card (fold state persisted per browser/company/user). Deliberately shows item counts rather than status scorecards.
  2. **Responsibility**: A single plain-English sentence defining *"what must be true"* (e.g., *"Every customer question receives an accurate answer within 24 hours"*).
  3. **The Bar & Metrics**: Optional target statement (*"how you know it's going well"*) plus time-series metric readings (`Record a reading` manually or by an assigned agent). Out-of-order older readings append to history under a row lock without overwriting the latest displayed reading.
  4. **Filed Work**: Existing **Projects**, **Tasks**, **Routines**, and **Skills** linked under the responsibility so status and activity roll up naturally.
  5. **Status Reports & Standing Checks**: Agents assigned to a responsibility write periodic status reports (or respond to an on-demand *"Request an update"* mini-task) and execute scheduled **standing checks** (routines filed under that responsibility).

### 3.2 Agent-Interview Authoring, Proposals & Undoable Versions
- **Interview Flow**: Empty dashboards offer **"Start with `<CEO agent>`"** which opens a private task conversation (*"Create my dashboard"*) with a structured intake card (role, priorities, bottlenecks, off-limits topics, and whether public-web lookup is allowed).
- **Proposal Cards**: Agents never silently rewrite a user's dashboard; they emit a structured proposal card grouped by Area (`New / Rename / Remove area`, `New / Reword / Move / Let go responsibility`, with agent rationale per item). Users can drop individual items (`×` / `Keep`), click **Apply changes**, or send **Not right** feedback (newer proposals replace pending ones).
- **Bounded Version History (`responsibility_dashboard_versions`)**: Snapshots (deduped by `snapshot_hash`) are recorded immediately before and after every applied change set and every restore, bounded to `RESPONSIBILITY_DASHBOARD_VERSION_LIMIT` per user. **Undo** and **Restore** restore areas, sentences, order, status, filed links, owner agent, and bar text — while preserving metric reading history untouched.
- **Agent Authority & Delete Confirmation**: Through the reference-system Runner tools (`list/get/find_responsibilities`, `create/update/delete_area|responsibility`, `file/unfile`, `list/update_routine`), an agent may only read/modify the dashboard of the **specific human who directed its current run** (never routine runs, other users' tasks, or agent-spawned subtasks). Any delete requires an accepted confirmation card (`responsibility-delete:<id>` / `responsibility-area-delete:<id>`).
- **Task Delegation Modes**: Creating a task directly under a confirmed responsibility asks *"How should the agent work?"*:
  - **Plan it with me** (propose plan, wait for approval)
  - **Prepare it, I decide** *(default)*
  - **Handle it and tell me** (end-to-end execution, then report)
- **Routine Offers (`suggest_routine`)**: After completing a task that looks recurring, an agent may offer once in the done thread: **Make it a routine** (pre-filled with agent, project, responsibility links, and user's local timezone) or **No thanks**. Suppressed for routine-created tasks, onboarding tasks, and cancelled work.

---

## 4. Status Cards & Summary Slots (`enableStatusCards`)

**Purpose**: Persistent, self-updating natural-language monitoring tiles that track arbitrary slices of company activity without wasting LLM tokens when nothing has changed.

### 4.1 LLM-Compiled Query Architecture
1. **Creation**: User enters a single natural-language prompt (*"What do you want to keep an eye on?"* — defines both scope and summary style) and picks an agent (defaults to the built-in **Summarizer** agent).
2. **Compilation Run**: The reference system spawns a real setup task assigned to that agent, which compiles the prompt into a **structured company-search query JSON** + auto-generated card title, runs the query, and writes the initial full summary in the same turn.
3. **Zero-Token Change Detection**: On subsequent checks, the reference system re-executes the compiled structured query directly against PostgreSQL and hashes the matching state into a **fingerprint**. **Tokens are spent only when the fingerprint changes** (unless the user triggers manual Refresh).
4. **Mention Expansion**: Issues cited inside a written summary (`PAP-123` or URLs) automatically join the card's watched set (capped at 200 valid company issues).

### 4.2 Policies, Guardrails & Drift Prevention
- **State Machine**: `compiling` (*Setting up*) -> `active` (display: `Fresh | Stale | Updating`) | `error` (run ended without writing summary; last good summary kept + Retry) | `paused_budget` (daily token cap reached) | `paused_hours` (outside active window; changes batch until window opens).
- **Auto-Update Policies**:
  - `manual` *(default)*: Marks card `Stale` until human clicks Refresh.
  - `interval`: `5 | 15 | 30 | 60` minutes (runs only if fingerprint changed).
  - `reactive`: Debounced (`30 | 60 | 120 | 300 s`) + hourly cap (default `6/hr`).
- **Triggers**: Configurable toggles for `statusTransitions` (on), `membershipChanges` (on), `humanComments` (on), `assigneeChanges` (on), and `anyUpdate` (off).
- **Guardrails (auto runs only; manual Refresh bypasses)**:
  - **Active Hours**: Start/end time + timezone (cross-midnight supported).
  - **Daily Token Cap**: Default `100,000` tokens/UTC day.
- **Incremental vs. Full-Rebuild Drift Guard**: Normal updates pass the previous summary plus a diff of changed issues. The reference system forces a **full rebuild** whenever: >10 issues changed, the prompt/agent changed, the query recompiled, the card was restored from archive, or **9 consecutive incremental updates** have occurred (preventing summary hallucination drift).
- **Agent Ownership Limits**: Agents with `tasks:assign` may create/manage up to **20** own cards (prompt `<= 4,000` chars vs. `20,000` for humans).
- **Summary Slots**: Companion surface (`/summary-slots`) using the same Summarizer agent to display concise rolling status summaries on project and workspace headers.

---

## 5. External Agents (OpenAI Dot, Grok Bot, Meta Muse)

**Purpose**: Invite an existing consumer/personal remote AI assistant into a reference-system company as a first-class agent. The remote platform keeps its own model, connectors, and persistent memory; the reference system supplies task lifecycle, permissions, approvals, and artifact storage.

### 5.1 Common Constraints & Security Model
- **Prerequisites**: Authenticated deployment + **stable public HTTPS** (`REF_PUBLIC_URL`; loopback/tailnet URLs are rejected). Separate from personal Assistant MCP connections (personal assistant connections cannot impersonate company agents).
- **Blind Spots**: The reference system **cannot observe token usage or provider billing** (requires acknowledging *"Allow externally billed provider"*) and **cannot hard-kill remote execution** — stopping a run revokes reference-system API/task authority immediately, while the remote assistant may keep thinking until it hits a revoked call.

### 5.2 Provider Comparison

| Provider | Feature Flag & Deps | Pairing & Wake Mechanism | Guardrails & Failure Handling |
|---|---|---|---|
| **OpenAI Dot** | `OpenAI Dot` + Assistant MCP | Generated setup prompt with **15-min one-use pairing code** -> Dot registers private MCP plugin `"the reference system Dot"` -> browser confirmation (`Allow agent connection`, no human sign-in in Dot's browser) -> verifies connection + task updates + harmless test event. | One active assignment at a time (others queue). Optional toggles (all default OFF): *Read task attachments*, *Workspace files & commands* (requires local Runner + Linux `bubblewrap`; cannot read home dir or injected creds). **15-min stall detector** flags unresponsive runs. Dot can also initiate tasks from ChatGPT. |
| **Grok Bot** | `Grok Bot` + Assistant MCP + Runner | 4-step wizard (*Save & exit*): (1) Identify Bot; (2) Add the reference system custom MCP plugin + one-use browser pairing code; (3) Bot creates **webhook-only Grok routine** (no schedule) -> paste Webhook URL + Key into the reference system; (4) Verify round-trip challenge (`Assignment delivered` + `Reply received`). | **Warning**: Grok plugins are account-wide across bots. Unverified/revoked/on-hold states queue new work. Uncertain termination enters **`Recovery needed`** hold requiring manual human attestation (*"I inspected Grok and resolved the old work"*) + re-verify before clearing. |
| **Meta Muse** *(Early Preview)* | `Muse — Personal agent` + Runner | Paste setup prompt into `muse.ai` -> approve hostname in Muse vault -> verifies *Paired*, *Receiver detected*, and independent *Background reply verified*. | Trials only (not live-qualified). **30 days** without authenticated activity forces reconnect. Because revocation prevents confirming remote stop, panel offers manual **`Attest this worker stopped`** and **`Record detector removal observation`** actions. |

---

## 6. Task-Pinned AI Routing & Connection Pools (`enableAiConnectionRouters`)

**Purpose**: Distribute agent workload across multiple provider accounts (e.g., multiple Anthropic/OpenAI/Grok/OpenRouter seats) **without switching accounts mid-conversation** (which would destroy prompt cache locality and session state).

- **Activation**: Requires instance-admin API toggle `enableAiConnectionRouters: true` (no UI card; Cloud-managed) **plus** an installed router plugin declaring capability `ai.connections.route`.
- **Pool Setup**: Create a pool combining healthy accounts (`OpenAI -> Codex`, `Anthropic -> Claude`, `Grok -> Grok`, `OpenRouter -> OpenCode`; mixed providers allowed), order rotation, optionally enable **usage-aware skipping** (default threshold **90%**), and set per-account default model/effort. Pools start paused until enabled.
- **Pinning & Exhaustion Semantics**:
  - A single rotation cursor per pool is shared across all agents bound to it.
  - The **first run of a task** selects and permanently pins the `(account, harness)` pair for that task's entire lifetime (even across session resets/compactions).
  - Editing pool membership affects only newly starting unpinned tasks.
  - If every account in the pool exceeds the usage threshold, the task pauses cleanly with a **`Pool exhausted`** banner + next recheck timestamp **without consuming retry budget**, and resumes automatically once quota opens.
- **API**: `/api/companies/:cid/ai-connection-pools` (CRUD + `/inspection`), protected by `tools:manage_connections` and optimistic concurrency via `expectedRevision`.

---

## 7. External Objects, File Viewer & Plan Decomposition

### 7.1 External Objects (`enableExternalObjects`)
- **Detection**: Scans titles, descriptions, comments, keyed documents, properties, and plugin hooks on create/update. Recognizes GitHub PRs (`github.com/{owner}/{repo}/pull/{n}`), GitHub issues (`/issues/{n}`), generic URLs, and plugin-registered trackers.
- **Rendering**: Inline status icons before link text, `Properties -> Relationships` rows (sorted by urgency, collapsed into *References* beyond 5), `Related Work -> External objects` pills with `×N` repetition counters, list filters, and sidebar project rollups.
- **Lazy Refresh (~5 min TTL)**: No background poller — refreshes lazily on view or agent API request. Liveness states: `Fresh | Stale | Requires auth | Unreachable` (non-fresh pills render dashed borders). Uses `GITHUB_TOKEN` / `GH_TOKEN` / `REF_GITHUB_TOKEN` company secrets for private repos.
- **PR Review Wait Banner**: Surfaces *"Pull request review requested"* + next check time + manual **Check status** button; clears automatically on PR merge/close.

### 7.2 File Viewer & Safe Previews (`enableFileViewer`)
- **Pure UI Gate**: Accessed via `g f` on any task page, header icon, `⌘K -> Open file in this issue…`, Workspace card links, or clickable file-link chips in comments/docs/artifacts.
- **Browse & View Modes**: File tree sorted by **recently changed first** (paginated at 100 entries/folder), fuzzy path search, line-numbered code viewer with deep-link line highlight, **Markdown Rendered/Raw toggle**, inline images/video, and deep-linkable URLs encoding `(workspace, file, line)`.
- **Lazy CSV & Locked-Down HTML Previews**:
  - Artifacts tab lazily previews CSV attachments in a table (`<= 500` rows × `100` columns).
  - HTML reports render in a strict zero-network iframe sandbox (no external network fetches, no parent DOM access).
- **Security & Size Caps**: Strictly **read-only**; rejects path traversal; hides `.git` and `node_modules`; enforces a **sensitive-path blocklist** (`.env`, SSH keys, `.npmrc`, `.netrc`, kubeconfig, `.aws/`, `.ssh/`, `.docker/`, `.kube/`); caps previews at **512 KB text** and **10 MB image/video** (larger files remain downloadable). Clearly labels **Live workspace** vs. **Saved copy** (remote S3 snapshot timestamp) and warns rather than serving stale files if a live sandbox with unsaved edits is unreachable.

### 7.3 Task Plan Decomposition Panel (Developer Mode)
- **Always-On Backend Guarantee**: Whenever a plan is approved, the reference system decomposes it into subtasks **exactly once** using an idempotent claim table (`issue_plan_decompositions`, keyed by unique plan fingerprint) so retries or crashes mid-creation never duplicate subtasks.
- **Panel**: On the chat-style task page, decomposition history appears in the side-panel **Plan** tab automatically; enabling this developer flag also renders the diagnostic card (`Completed | In flight`, `3 of 3 child tasks created`, `Idempotent claim` badge, child chips) on the Classic task page.

---

## 8. Feedback Voting, Conference Room & Developer/Platform Previews

### 8.1 Feedback Voting & Redacted Trace Bundles
- **UX**: 👍 (*Helpful*) / 👎 (*Needs work* + optional reason) on every **agent comment** (`issue_comment`) and **document revision** (`issue_document_revision`).
- **Consent & Storage**: First vote prompts for company-level sharing consent (**Keep local** vs. **Share this vote**; editable in Settings -> *AI feedback sharing*). Every vote persists locally as a Vote + **Trace Bundle** capturing the voted text, task metadata, and raw adapter session artifacts (`claude/session.jsonl`, `codex/session.jsonl`, `opencode` session files).
- **Outbound Redaction**: Before uploading shared bundles (gzipped to `REF_FEEDBACK_EXPORT_BACKEND_URL`, lifecycle `local_only -> pending -> sent | failed`), the reference system masks signed/encrypted JWTs, explicit credentials, secret fields, emails, and phone numbers while preserving filenames, hostnames, and IDs.
- **Export CLI**: `refsys feedback report [--payloads]` and `refsys feedback export [--out]` generate local reviewable zip archives.

### 8.2 Conference Room / Board Chat (`enableConferenceRoomChat`)
> **Source-only experimental feature** (not listed on the live `v2026.1117` Experimental docs page).

- **What It Is**: A board-level concierge chat at `/<prefix>/board-chat` alongside a resizable live **Agent Feed**, anchored to a standing **"Board Operations"** issue (`comments` authored by `board-concierge`).
- **Strict Local-Only Guard**: `POST /api/board/chat/stream` (SSE) rejects any deployment mode other than `local_trusted` (`403 DEPLOYMENT_MODE_UNSUPPORTED`) because it spawns the operator's local `claude` CLI headless with permissions bypassed using `skills/refsys-board/SKILL.md`. Protected by `MAX_CONCURRENT_BOARD_CHATS` (`429`), ~120 s timeout, and SIGTERM on disconnect.
- **Design Context**: Upstream explicitly rejected unbounded autonomous agent-to-agent chatrooms; newer product direction favors structured Coordinator Agent Chat and bounded human-triggered multi-agent rooms that resolve into durable tasks, plans, or decisions.

### 8.3 Additional Experimental, Developer & Managed Flags
| Flag / Feature | Category | Behavior |
|---|---|---|
| **Fast Responses** | Experimental | Uses a fast small model to post immediate low-latency acknowledgments while a heavier agent run boots. |
| **Simplified English (`ASD-STE100`)** | Experimental | Instructs agents and interaction cards to write concise Simplified Technical English for clearer human decisions. |
| **Built-in Agents (`enableBuiltInAgents`)** | Experimental / Managed | Enables system-managed specialist agents (`briefs`, `learning`, `reflection-coach`, `summarizer`). Routes return `404` when off; zero default company grants. |
| **Beta Skills** | Experimental | Exposes unreleased bundled skills in the Skill catalog. |
| **Auto-Restart Dev Server When Idle** | Developer Mode | Automatically restarts a stale `pnpm dev:once` dev server once all active local runs complete. |
| **Server Info Debug View** | Developer Mode | Adds a *Server* block to the account drawer showing last restart time, running git commit SHA, and dirty working tree counts (polled every ~2 s in dev). |
| **Smoke Lab** | Developer Mode | Interactive test harness for exercising adapters, wakeups, and UI flows in development. |
| **Customer Success Inspection Broker** | Cloud / Support | Read-only `/api/customer-success/v1/*` inspection API gated by Ed25519-signed **60-second permits** and repeatable-read transactions against a curated diagnostic catalog (zero writes, zero secret reads). |

---

## 9. Retired & Graduated Features

| Feature | Status | Replacement / Notes |
|---|---|---|
| **Cloud Sync** | **Retired (`v2026.1012.0`)** | Removed host-to-host live sync and `refsys cloud push`. Replaced by **Company Export / Import** portable Markdown packages (`/company/settings/cloud-upstream` redirects to Export). |
| **Auto-Create Recovery Tasks** | **Retired (`v2026.1012.0`)** | Removed setting that spawned separate *"Unblock liveness incident"* blocker tickets. Replaced by first-class **`issue_recovery_actions`** directly on source tasks, **Task Watchdogs**, and the **Blocked Inbox**. |
| **`acpx_local` Adapter** | **Folded / Retired** | Folded into unified `refsys_runner` (`engine: acp`). |
| **Legacy Composio Broker** | **Replaced** | Replaced by native **Connections v3** + **Tool Gateway** + **Named MCP Gateways**. |
| **`enableAgentChat`, `enableApps`, `enablePublicMcp`, `enableGitHubReviewBots`, `enableMcpAggregators`, `enableAwsConnector`, `Task Watchdogs`, `Coordinator`, `Artifacts V1`** | **Graduated / Compat** | Promoted to standard product features (or retained only as no-op compatibility keys in settings schemas). |
