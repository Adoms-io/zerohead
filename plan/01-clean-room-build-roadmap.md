# 01 — Clean-Room Build Roadmap

> **zerohead note (2026-11-28):** where this roadmap conflicts with `plan/03` (stack, database, packaging, layout) or with zerohead's answers in `plan/02` §4 (product focus, first agents and connectors), those win. In particular: a Rust server instead of the TypeScript monorepo below, SQLite instead of Postgres, four first agents (Claude Code, Codex, OpenCode, HTTP/script), and four first connectors (GitHub, a generic MCP gateway, Slack, Google Workspace).

This roadmap turns the full Paperclip architecture specification (`docs/01`–`docs/11`) into a pragmatic, **6-phase clean-room implementation plan**. It preserves every core invariant that makes Paperclip reliable while avoiding upstream legacy bloat and real production defects discovered in Paperclip's issue history.

---

## 1. Recommended Clean-Room Tech Stack & Repo Layout

Start with a lean TypeScript monorepo (you can swap the Runner daemon to Rust or Go in Phase 3, or start in TypeScript and compile/rewrite hot paths only when needed):

```text
my-agent-os/
├── packages/
│   ├── shared/          # Canonical Zod schemas, enums, state machines, API/WS types
│   ├── db/              # Drizzle ORM schema + SQL migrations + PG pool/embedded-PG wrapper
│   ├── core/            # Pure domain services (AuthZ, Status Arbiter, Budget Engine, Redactor)
│   ├── adapters/        # Minimal adapter interface (ACP/Runner, Claude/Codex CLI, HTTP, Process)
│   └── runner/          # Out-of-process execution daemon (PRP WebSocket + warm idle + local tools)
├── apps/
│   ├── server/          # HTTP API (Hono/Fastify/Express) + WS live broker + Scheduler + Lease
│   ├── web/             # React 19 + Vite + Tailwind v4 + TanStack Query + Coordinator UI Shell
│   └── cli/             # Unified CLI (setup/service layer + typed HTTP control-plane client)
└── docs/                # ADRs, protocol specs, API docs
```

### Stack Decisions That Pay Off Early
- **PostgreSQL from Day 1** (embedded PG for local dev + standard Postgres in prod): Advisory locks, `SELECT ... FOR UPDATE SKIP LOCKED`, partial unique indexes, `numeric(24,7)`, and transactional outbox queues eliminate the need for Redis/Kafka until massive scale.
- **Single Pure Domain Kernel (`packages/core`)**: Keep the **Status Arbiter**, **Authorization Engine**, **Budget Evaluator**, and **Aho-Corasick Secret Redactor** as pure, deterministic modules with zero HTTP/process dependencies so they can be property-tested exhaustively.
- **Schema-First API (`packages/shared`)**: Generate OpenAPI JSON and CLI/Web client types directly from Zod schemas so the API, UI, CLI, and agent tool specs never drift.

---

## 2. Six-Phase Implementation Roadmap

```mermaid
flowchart LR
    P1["Phase 1\nControl-Plane MVP\n(Wk 1–3)"] --> P2["Phase 2\nChat, Plans & Worktrees\n(Wk 4–6)"]
    P2 --> P3["Phase 3\nNative Runner & Arbitration\n(Wk 7–10)"]
    P3 --> P4["Phase 4\nRBAC, Secrets, Budgets & Decisions\n(Wk 11–14)"]
    P4 --> P5["Phase 5\nConnections, MCP, Skills & Routines\n(Wk 15–18)"]
    P5 --> P6["Phase 6\nSandboxes, Channels, Plugins & Ops\n(Wk 19–22)"]
```

---

### Phase 1 — Core Control Plane MVP (Weeks 1–3)
**Goal**: A working single-operator (`local_trusted`) autonomous company where you can create a company, hire agents in an org tree, assign tasks, watch finite heartbeats run live, enforce basic monthly budgets, and inspect costs and logs.

| Workstream | Concrete Deliverables |
|---|---|
| **Data Model (`~15` tables)** | `companies`, `users`, `agents`, `goals`, `projects`, `issues`, `issue_comments`, `issue_dependencies`, `agent_wakeup_requests`, `heartbeat_runs`, `agent_task_sessions`, `cost_events`, `budget_policies`, `budget_incidents`, `activity_log`. |
| **Auth & Security Baseline** | `local_trusted` loopback boundary + per-run HS256 Agent JWT (`sub`, `company_id`, `run_id`, `exp`) + `X-Paperclip-Run-Id` audit binding + **Aho-Corasick streaming secret redactor** wired into every log writer from day one. |
| **Orchestration Kernel** | Atomic issue checkout (`POST /issues/:id/checkout` with stale-lock adoption), wake coalescing, 4-tier fair dispatch queue (`Person > Work > Recovery > Old Recovery`) with 60-min aging and concurrency cap, 30 s scheduler tick, and crash recovery on boot. |
| **Minimal Adapters (3)** | `claude_local`, `codex_local`, and `http` (with anti-SSRF private IP blocklist + DNS pinning). Structured NDJSON run log storage (local disk). |
| **Exact Cost & Budget MVP** | `numeric(24,7)` cost events with idempotency keys, `unpriced != $0`, monthly company/agent caps with 80% warn + 100% hard-stop pause + **start reservations**. |
| **UI & CLI MVP** | Single **Coordinator-style** React UI (Company Switcher, My Work Inbox, Task List/Detail, Agents Org Chart, Live Run Log Drawer, Costs), WebSocket live stream (`/events/ws`), and CLI (`init/run`, `issue`, `agent`, `heartbeat run`). |

**Exit Criteria**:
- Two agents cannot double-checkout the same task under concurrent load tests.
- Killing the server mid-run cleanly reconciles orphaned runs on restart without stalling or infinite-looping tasks.
- Hitting 100% of an agent's monthly budget cancels in-flight work and blocks new dispatches immediately; raising budget auto-retries cancelled runs once.

---

### Phase 2 — Conversational UX, Planning, Workspaces & Approvals (Weeks 4–6)
**Goal**: Make daily work feel effortless and reviewable — Chat-first task threads, 1:1 Agent Chat, Plan Mode with versioned documents, Git worktree isolation, and formal Approvals/Execution Policies.

| Workstream | Concrete Deliverables |
|---|---|
| **Conversational Surfaces** | Task Chat timeline (folded run turns, diffs, artifacts), standing 1:1 **Agent Chat** (backed by a normal issue + `/new` session reset), composer work modes (`Auto / Plan / Ask`), offline read cache + idempotent outbox queue. |
| **Documents, Annotations & Artifacts** | Keyed versioned issue documents (`plan` canonical, revision history + diff, lock-reroutes-agent-to-derived-key), passage-anchored inline annotations, typed work products / file attachments with safe read-only preview. |
| **Git Worktrees & Subtask Isolation** | Project workspace bindings + **per-task and per-subtask isolated Git worktrees** (`{{identifier}}-{{slug}}`), workspace concurrency policy (`Auto / Serialize / Allow`), managed runtime dev/preview services, terminal workspace reaper with cooldown. |
| **Governance Gates MVP** | Formal **Approvals** (`hire_agent`, `approve_ceo_strategy`, `budget_override_required`, `request_board_approval`), **Interaction Cards** (`request_confirmation`, `ask_user_questions`, `suggested_tasks` with idempotency keys & mid-run answer queueing), and **Multi-Stage Execution Policies** (review/approval stages, no self-review, round-cap escalation to responsible human after 3 agent rejections). |

**Exit Criteria**:
- Starting a task in `Plan` mode produces a keyed `plan` document + approval card; approving it atomically decomposes subtasks **exactly once** (verified under retry/crash injection).
- Parallel subtasks under one parent execute concurrently in isolated Git worktrees without index/branch collisions.

---

### Phase 3 — Native Runner, Steering & Status Arbitration (Weeks 7–10)
**Goal**: Decouple agent execution from the web server process so runs survive server restarts, support mid-turn steering, and move all workflow-state authority strictly server-side.

| Workstream | Concrete Deliverables |
|---|---|
| **Out-of-Process Runner Daemon** | Standalone `runnerd` process connecting to the control plane over an authenticated WebSocket protocol (PRP): one-time bootstrap tickets, renewable connection leases, cumulative event cursor acks, idempotent command dispatch, and **warm idle** harness reuse. |
| **Mid-Turn Steering & Compaction** | `Steer` (inject human message/card response into active turn) vs. `Interrupt` (abort turn + attach interrupted context to scoped wake), live context-window meter (`%` + token breakdown), manual/auto compaction events, and provider rate-limit window tracking (`provider_limit_wait` deferred retry without burning retry attempts). |
| **Completion Contracts & Pure Status Arbiter** | Native runs propose outcomes (`finish`, `block`, `request_review`) rather than mutating issue status directly. Server runs a pure deterministic **Status Arbiter** validating required evidence (comment posted, PR merge verification when configured, no pending interactions) and commits transitions via optimistic CAS (`expectedStatusVersion`). |
| **Watchdogs & Recovery Actions** | First-class `issue_recovery_actions` (`missing_disposition`, `stranded_assigned_issue`, `active_run_watchdog`, `issue_graph_liveness`), silent-run severity indicators, Task Watchdogs (subtree stall detection capped at 100 levels), and **hot-restart run adoption** (runs survive <= 5 min server outage). |
| **Unified ACP Engine** | Support Codex, Claude Code, OpenCode, Cursor, Gemini, Pi, and Kimi through a single ACP/CLI harness contract inside `runnerd` rather than maintaining 15 ad-hoc server-side parsers. |

**Exit Criteria**:
- Restarting the control-plane server mid-turn does not kill active Runner sessions; events replay cleanly from the last acknowledged cursor with zero duplicates.
- An agent returning an empty or contradictory `finish` claim is caught by the Status Arbiter and routed cleanly to recovery/human disposition instead of marking the task `done`.

---

### Phase 4 — Multi-User Auth, RBAC, Privacy, Secrets & Signed Decisions (Weeks 11–14)
**Goal**: Production-grade multi-user and multi-company security so teams can deploy over Tailscale or public HTTPS with strict containment and tamper-proof governance.

| Workstream | Concrete Deliverables |
|---|---|
| **Auth Modes & Onboarding** | `authenticated + private` (LAN/Tailscale) and `authenticated + public` (HTTPS), Better Auth sessions, Board Claim ownership migration, CLI device-code login (`auth login`), hashed Board (`pcp_board_*`) and Agent keys, Invites & Join Requests, and persistent Ed25519 Agent Identities. |
| **Unified Authorization Engine** | Single `authorizationService.decide(actor, action, resource)` for humans and agents: roles (`owner / admin / operator / viewer`), additive scoped permission grants, **Responsible User Ceiling** (server-derived only; spoof returns `422`), `CROSS_ISSUE_INFLUENCE_LIMIT = 20`, and LLM-directed `board_access_required` denials. |
| **Privacy & Low-Trust Quarantine** | Private projects & tasks with strict downward inheritance + per-event WebSocket re-authorization & payload projection. **`low_trust_review`** containment preset (mandatory sandbox + isolated workspace + secret/tool allowlists + `quarantined` output disposition requiring explicit human promotion + sanitized prose-free child-stop relays). |
| **Secrets & Vaults** | Company vs. Per-User secret scopes (pre-dispatch presence checks), virtual slash folders, `local_encrypted` (AES-GCM) + external vault driver (AWS Secrets Manager), strict mode rejecting plaintext sensitive env vars, on-demand run-bound secret reads (`Cache-Control: no-store`), and board-reviewed **Agent Secret Proposals**. |
| **HMAC-Signed Decisions & Queues** | Structured agent decision proposals (`1–8` options, typed effects, staleness snapshots, HMAC-signed spec verified pre-execution), Decision Bundles, customizable **Decision Queues** (`prs`, `plans`, `questions`), and NDJSON **Decision Training** cutoff snapshots. |

**Exit Criteria**:
- Canary-secret CI test verifies zero bound secret values appear in run logs, DB rows, HTTP error logs, WebSocket frames, or PG backups — even when split across streaming chunk boundaries or JSON-escaped.
- Revoking a user or agent key stops WebSocket event delivery on the very next frame without waiting for socket close.

---

### Phase 5 — Connections, MCP Governance, Skills & Routines (Weeks 15–18)
**Goal**: Give agents governed, auditable access to the outside world, reusable domain knowledge, and autonomous recurring workflows.

| Workstream | Concrete Deliverables |
|---|---|
| **Connections & 4-Gate Tool Gateway** | OAuth/API-key connector catalog, 4-gate enforcement (`Connection -> Grant -> Agent Access -> Action Permission: Allowed / Ask first / Off`), **Delegated Agent Setup** (agent opens `connection_intent` -> human approves OAuth), and **Named MCP Gateways** aggregating external MCP tools behind unified policy + audit trails. |
| **Prompt Injection Defense** | Built-in tool-result scanning + optional classifier check on untrusted external tool outputs before returning them to the agent context. |
| **Public Assistant MCP Server** | Expose your control plane itself as an OAuth/device-code authenticated MCP server (`/mcp/paperclip`) + `mcp proxy` CLI so external tools (Claude Desktop, Cursor, ChatGPT) can interact with your company under scoped human permissions. |
| **Company Skills & Skill Studio** | Versioned skill bundles (`SKILL.md` + assets in S3/disk), 5-minute GitHub source sync, **Skill Studio** (browser editor + isolated test runs), and open-by-default Skill Policies. |
| **Routines & Standing Checks** | Cron, webhook (HMAC-signed), and API-triggered routines with concurrency policies (`skip / coalesce / always`), catch-up windows, activity gates, versioned revisions, and offline emergency kill switch (`routines disable-all`). |

**Exit Criteria**:
- An agent attempting an `Ask first` external tool call pauses cleanly, renders an inline approval card showing exact arguments, executes once upon human approval, and logs the full receipt.

---

### Phase 6 — Sandboxes, Channels, Plugins, Portability & Production Ops (Weeks 19–22)
**Goal**: Reach cloud-scale isolation, meet users in their chat/code tools, enable safe third-party extensibility, and ship rock-solid day-2 operations.

| Workstream | Concrete Deliverables |
|---|---|
| **Execution Environments & Sandboxes** | Environment driver interface (`local`, `ssh`, `sandbox`) with explicit workspace realization (`copy` vs. `in_place`, fail-loud writable-path checks), custom sandbox image builder, and 2–3 high-leverage sandbox providers first (e.g., Docker/Firecracker or E2B/Daytona/Modal/Kubernetes) + S3 encrypted remote workspace snapshots. |
| **Bidirectional Channels** | Start with **GitHub Review Bots** (managed `git`/`gh` credential launcher + low-trust sandboxed PR review) and **Slack** (thread-to-task routing, approval buttons, streaming updates); add Discord/Telegram/Teams/Email/Voice as modular channel adapters. |
| **Out-of-Process Plugin SDK** | JSON-RPC worker runtime with manifest capabilities, isolated Postgres schemas per plugin, scheduled plugin jobs, webhook ingress, UI extension slots, and 1–2 flagship bundled plugins (e.g., `workspace-diff`, `company-wiki`). |
| **Company Portability** | Markdown-first Company Export/Import (local folder, chunked resumable zip, GitHub repo) with strict secret-scrubbing-by-omission, dry-run collision preview, regenerated agent identities, and paused-by-default activation. |
| **Production Operations** | S3 conditional-write storage (`If-None-Match` / `If-Match`), controller DB lease (`exit(1)` on loss), `/api/liveness` & `/api/ready`, `task-drain` & `upgradeReadiness`, managed CLI install/update with auto-backup + auto-rollback, systemd (`KillMode=mixed`) & launchd supervisors, Tailscale HTTPS broker, and OpenTelemetry/Sentry hooks. |

---

## 3. Twelve Real Upstream Pitfalls & Defects to Avoid from Day One

Studying Paperclip's real GitHub issues, release notes, and architecture docs surfaced **12 high-cost mistakes** that took Paperclip months and hundreds of migrations to retrofit. Bake these into Phase 1–3 from the start:

| # | Upstream Defect / Pain Point | Clean-Room Prevention Rule |
|---|---|---|
| 1 | **Naive JSON String-Replace Redaction Corruption** *(corrupted JSON quotes and broke final `result` records)* | Never regex-replace serialized JSON. Redact **parsed string leaves** structurally using a linear-time **Aho-Corasick automaton** with a streaming `maxPatternLen - 1` carry-over buffer at every durable writer, verified by canary-secret CI tests. |
| 2 | **Provider Session Env Leakage (`#14614`)** *(ACPX session cache serialized raw child process env vars to disk)* | Explicitly strip/allowlist environment keys before writing any harness session file; pass volatile tokens via short-lived JWTs or on-demand API (`Cache-Control: no-store`) where possible. |
| 3 | **DOT-2 Infinite Continuation Loop** *(agents finishing without changing state re-woke infinitely)* | Enforce **bounded continuation budgets**, exponential rewake throttling (`2m -> 30m`), and deterministic **Status Arbitration** that converts repeated no-op exits into `missing_disposition` human cards. |
| 4 | **Missing `queued`-Run Age Bound (`#17955`)** *(runs stuck in `queued` indefinitely without watchdog timeout)* | Apply hard TTL / staleness sweepers to **every** non-terminal run state (`queued`, `starting`, `running`, `finishing`), not just `running`. |
| 5 | **Startup Orphan-Reap vs. Timer Coalescing Race (`#1731`)** *(boot recovery raced with the first scheduler tick)* | Run startup orphan reconciliation **to completion before** opening `/api/ready` or starting the heartbeat scheduler loop. |
| 6 | **Shared Checkout Collisions on Parallel Subtasks** *(early Paperclip ran sibling subtasks in one directory)* | Default to **per-task and per-subtask isolated Git worktrees** from Phase 2; never let two concurrent runs share one mutable working tree unless explicitly opted into `Allow`. |
| 7 | **Integer-Cent Cost Truncation & `$0` Unknown Pricing** *(early integer cents lost micro-token accuracy and hid unpriced spend)* | Store all money as **`numeric(24, 7)` cents** with exact string twins from Migration 001; treat unknown pricing as explicit **`unpriced`** (blocking hard-stop scopes conservatively), never `$0.00`. |
| 8 | **Unbounded Cross-Issue Agent Blast Radius** *(runaway agents mass-editing dozens of tickets)* | Enforce the **Responsible User Ceiling** + a per-run **cross-issue write cap** (e.g. `20`) + max agent subtask depth (`2`) from the first version of the Issues API. |
| 9 | **Stale Directory Lock Folders (`v2026.1012.0` migration pain)** *(crashed processes left `<hash>.lock/` dirs behind)* | Use **OS-backed kernel file locks** (`flock` / SQLite lock files) or PostgreSQL session advisory locks from day one so crashes automatically release locks. |
| 10 | **Embedded PostgreSQL Abrupt Kill on `systemd` Stop** *(default `KillMode=control-group` killed PG before Node flushed)* | Ship `KillMode=mixed` in systemd units and orderly signal trapping (`SIGTERM` -> drain -> close pools -> stop embedded PG) from the first service installer. |
| 11 | **Polling Loops Instead of Transactional Delivery & Cursors** *(high DB load and duplicate WS/run events)* | Use transactional DB outboxes, cumulative cursor acks on Runner WS, and `live.interests` + 1-Hz background coalescing on client WebSockets. |
| 12 | **Retrofitting Multi-Shell & Legacy Adapter Sprawl** *(3 UI shells, 15+ custom CLI parsers, 200+ tables)* | Build **one** unified chat-first Coordinator shell, **one** unified Governance Gate model, and **one** Runner/ACP harness contract (see [02 — Twist & Differentiation Guide](02-twist-and-differentiation-guide.md)). |
