# 01 — System Architecture Overview

This document explains how Paperclip AI is structured end-to-end: the separation between control plane and execution plane, monorepo package boundaries, runtime request/execution lifecycles, database & storage layers, real-time push architecture, and hot-restart / ephemeral-server resilience.

---

## 1. High-Level System Architecture

Paperclip follows a **Control Plane vs. Execution Plane** split:

```mermaid
flowchart TB
    subgraph Clients["User & External Surfaces"]
        UI["React 19 Web App (Coordinator / Streamlined / Classic)"]
        CLI["paperclipai CLI (Setup + Control-Plane Client)"]
        EXT_MCP["External Assistants (Claude Code, Codex, OpenCode via Public MCP)"]
        CHANNELS["Channels & Webhooks (Slack, Discord, Telegram, Teams, GitHub, Email, Voice)"]
    end

    subgraph ControlPlane["Paperclip Server (Node.js 24+ Control Plane)"]
        API["REST API (/api/*) + OpenAPI + AuthN/AuthZ Middleware"]
        WS["Live Events WS (/api/companies/:id/events/ws)"]
        PRP_WS["Runner PRP WS (/api/runner/v1/connect/:runId)"]
        SCHED["Background Coordinators (Heartbeat Queue, Scheduler, Reconciler, Reaper, Routines, Watchdogs)"]
        SERVICES["Core Domain Services (Issues, Agents, Budgets, Secrets, Approvals, Decisions, Skills, Tool Gateway)"]
        ARB["Native Status Arbiter & Finalization Reconciler"]
        PLUGHOST["Plugin Worker Supervisor (JSON-RPC over stdio)"]
    end

    subgraph Persistence["Durable State & Storage"]
        PG[("PostgreSQL 18 (Embedded :54329 or External / Supabase)")]
        OBJ[("Object / Disk Storage (Attachments, Run Logs, Traces, Skill Packages, Workspace Snapshots, Agent Files)")]
        VAULT["Secret Vaults (Local AES-GCM Master Key / AWS Secrets Manager)"]
    end

    subgraph ExecPlane["Execution Plane (Untrusted Runtimes)"]
        RUNNER["paperclip-runnerd (Rust/TS Daemon: Warm or Per-Turn)"]
        LEGACY["Direct Local / SSH / HTTP / Gateway Adapters"]
        SANDBOX["Sandbox Providers (boxd, Daytona, E2B, Modal, Cloudflare, K8s, CreateOS, exe.dev, Novita)"]
        MCP_UP["Upstream Connectors (100+ SaaS REST/MCP, Composio, Arcade, Executor, Memory, AI Providers)"]
    end

    UI <--> API
    UI <--> WS
    CLI <--> API
    EXT_MCP <--> API
    CHANNELS <--> API

    API --> SERVICES
    SCHED --> SERVICES
    SERVICES --> PG
    SERVICES --> OBJ
    SERVICES --> VAULT
    SERVICES --> WS

    SERVICES <--> PRP_WS
    PRP_WS <--> RUNNER
    RUNNER --> SANDBOX
    SERVICES --> LEGACY
    SERVICES <--> PLUGHOST
    PLUGHOST --> SANDBOX
    SERVICES <--> MCP_UP
    RUNNER -.->|"Scoped Semantic Tools / Broker"| API
    LEGACY -.->|"Short-Lived Run JWT"| API
```

### Core Architectural Boundary

| Responsibility | Owned By Control Plane (Server) | Owned By Execution Plane (`runnerd` / Adapters) |
|---|---|---|
| Identity, company tenancy, RBAC, Responsible User | **Yes (Authoritative)** | Never — derived from connection lease / run JWT |
| Workflow state (issue status, locks, approvals, decisions) | **Yes (Authoritative)** | Never — submits claims / semantic tool calls only |
| Budget admission, reservations, hard-stop enforcement | **Yes (Authoritative)** | Reports token/cost usage receipts only |
| Secret decryption & credential brokering | **Yes (Authoritative)** | Receives projected run-scoped env or short-lived brokered tokens |
| Tool discovery filtering, Ask-first approvals, Prompt Injection scan | **Yes (Authoritative)** | Calls Tool Gateway or projected semantic tools |
| Provider process supervision (CLI/ACP/app-server/SDK) | No (delegated) | **Yes** |
| Durable PRP event outbox & reconnect replay | Acks cumulative cursor | **Yes (persist-before-send)** |
| Local / sandbox filesystem execution & Git edits | Prepares/verifies snapshots | **Yes** |

---

## 2. Monorepo & Package Topology

Paperclip is organized as a `pnpm` + Turborepo workspace (`Node >= 24.11.0`, ESM `"type": "module"`). Understanding its package split is essential for designing a clean-room clone with strict dependency boundaries:

```text
paperclip/
├── packages/
│   ├── shared/                  # Pure TS domain types, Zod validators, enums/constants,
│   │                            # app-definition catalog (100+ JSONs), money/frontmatter/portability utils
│   ├── db/                      # Drizzle ORM PostgreSQL schema (~200 schema files), migrations (450+),
│   │                            # connection pools, embedded-postgres 18 supervisor
│   ├── adapter-utils/           # Minimal adapter interfaces (no DB dependency), child process runner,
│   │                            # template rendering, managed git/gh launcher shim, command redaction
│   ├── adapters/                # Built-in adapter packages:
│   │   ├── claude-local/        #   Claude Code (CLI + ACP)
│   │   ├── codex-local/         #   Codex (CLI + ACP)
│   │   ├── opencode-local/      #   OpenCode
│   │   ├── cursor-local/        #   Cursor Agent CLI
│   │   ├── cursor-cloud/        #   Cursor Cloud Agents SDK
│   │   ├── gemini-local/        #   Gemini CLI (CLI + ACP)
│   │   ├── grok-local/          #   Grok Build CLI
│   │   ├── kimi-local/          #   Kimi Code (ACP + CLI)
│   │   ├── pi-local/            #   Pi Coding Agent
│   │   ├── hermes/              #   Hermes Local CLI
│   │   ├── hermes-gateway/      #   Hermes HTTP/SSE Gateway
│   │   └── openclaw-gateway/    #   OpenClaw WebSocket Gateway
│   ├── paperclip-runner/        # Standalone Rust + TS native runner (`paperclip-runnerd`),
│   │                            # JSON-Schema PRP v1 protocol, semantic action catalog, conformance tests
│   ├── mcp-server/              # Standalone MCP helpers / server utilities
│   ├── plugins/
│   │   ├── sdk/                 # @paperclipai/plugin-sdk (worker + UI bridge + test harnesses)
│   │   ├── create-paperclip-plugin/
│   │   ├── plugin-llm-wiki/     # First-party knowledge base plugin
│   │   ├── plugin-workspace-diff/# First-party workspace Git diff viewer tab
│   │   ├── sandbox-providers/   # Standalone provider plugins (boxd, cloudflare, createos, daytona,
│   │   │                        # e2b, exe-dev, kubernetes, modal, novita)
│   │   └── examples/            # hello-world, file-browser, kitchen-sink, smoke examples
│   ├── skills-catalog/          # Shipped bundled & optional skill definitions
│   └── paperclip-eval-kernel/   # Tool/agent evaluation harness
├── server/                      # Control-plane HTTP/WS server (~125 route modules, modular services,
│                                # realtime WS hubs, middleware, storage/secrets providers, maintenance jobs)
├── ui/                          # React 19 + Vite + Tailwind v4 SPA (~80+ pages, Storybook, i18n, offline cache)
├── cli/                         # `paperclipai` CLI (setup/install/service/doctor/worktree + HTTP control-plane client)
├── skills/                      # Core built-in skills (`paperclip`, `paperclip-create-agent`, `paperclip-board`, etc.)
├── integrations/                # Client-side assistant plugins for Claude Code & Codex/ChatGPT
└── tests/                       # Vitest integration, runner-acceptance, lifecycle-baseline, Playwright E2E
```

### Key Dependency Discipline
- **`@paperclipai/shared`** has zero DB/server dependencies; it is the single source of truth for types, constants, and Zod validators shared across `db`, `server`, `ui`, `cli`, and `plugins`.
- **`@paperclipai/adapter-utils`** has zero Drizzle/DB dependency so third-party adapters can compile cleanly outside the monorepo.
- **`@paperclipai/paperclip-runner`** builds and tests completely independently of `server`, `ui`, `cli`, and `db`; JSON Schema fixtures enforce wire-level parity between TypeScript and Rust.
- **Sandbox provider plugins** are deliberately excluded from root workspace lockfile churn so each provider manages its own SDK dependencies cleanly.

---

## 3. Server Boot, Request Pipeline & Shutdown Lifecycle

### 3.1 Startup Sequence (Ordered for Crash Safety)
Order matters critically in Paperclip's server startup to avoid duplicate execution or orphaned-run races:

1. **Configuration & Fail-Closed Preflight**:
   - Load config file (`~/.paperclip/instances/<id>/config.json`) + `.env` + environment overrides.
   - Validate deployment mode/exposure invariants (`local_trusted` requires `exposure=private`; `authenticated+public` requires explicit `publicBaseUrl`).
   - Validate `TRUST_PROXY`, `DATABASE_*` pool parameters, `PAPERCLIP_SETTING_DEFAULTS`, and `PAPERCLIP_MANAGED_CONFIG` (fail closed and refuse boot on any invalid/malformed security config).
   - Detect host capabilities once at boot (e.g., `getconf GNU_LIBC_VERSION` for glibc `>= 2.39` runner qualification).
2. **Database & Storage Initialization**:
   - Start embedded PostgreSQL 18 (port `54329`) if `DATABASE_URL` is unset, or connect to external Postgres.
   - Run Drizzle migrations (using `DATABASE_MIGRATION_URL` if configured separately from a pooled runtime URL).
   - Verify object storage prerequisites (e.g., S3 conditional write support `If-None-Match` / `If-Match` when `storage.provider=s3`).
   - Acquire fenced **Controller Instance Lease** (`controller_instances` row with `bootId`, PID, host hash, heartbeat renewal).
3. **HTTP + WebSocket + PRP Listener Bind (Before Recovery)**:
   - Mount Express/HTTP middleware stack, REST routes, static UI serving (with retained UI asset manifests for zero-downtime deploys), Live Events WebSocket upgrade handler, and Runner PRP WebSocket upgrade handler.
   - `/api/liveness` returns `503 starting`; `/api/ready` returns `503` with `Retry-After: 1` until recovery finishes.
4. **Native & Hot-Restart Recovery (Before Scheduler Starts)**:
   - Check hot-restart marker; adopt surviving local processes / detached runs or classify runs finalized while down, writing `hot-restart-report.json`.
   - Classify all active native Runner runs: reattach live `runnerd` over PRP, dispatch same-run resume for dead runners with durable checkpoints, finalize from persisted results, or hold for explicit operator confirmation.
   - Run `reapOrphanedRuns()` **before** enabling the heartbeat timer (prevents timer ticks from coalescing into dead `running` rows).
5. **Plugin Workers & Background Coordinators**:
   - Load installed adapter plugins and spawn out-of-process plugin workers (running checksummed plugin namespace migrations first).
   - Start the **Transaction-Aware Delivery Work Coordinator**, Heartbeat Scheduler (30 s default tick, 10 s floor), Due-Deadline Scheduler (routines + monitors), Terminal Workspace Reaper, Budget Enforcement Worker, Skill Source Sync (5 min), and Retention/GC sweeps.
6. **Ready**:
   - Flip `/api/liveness` and `/api/ready` to `200 OK`.

### 3.2 HTTP Middleware Pipeline
Every HTTP request passes through a layered middleware stack:
1. `trust-proxy` & `private-hostname-guard` (rejects unallowlisted Host headers in `authenticated+private`).
2. `api-compression`, `api-server-timing`, `private-json-etag`, structured logger with `http-log-redaction` & `redact-sensitive` (masks secret fields on 4xx/5xx logs).
3. `idle-admission` & `cloud-warm-standby` (tracks in-flight requests so idle sleep/drain holds never abort live DB writes).
4. `auth` & `agent-run-authentication` (resolves exact actor: `local_implicit` | Better Auth `session` | `cloud_tenant` | `board_key` | `agent_key` | `agent_jwt`; binds `X-Paperclip-Run-Id`).
5. `board-mutation-guard` & `local-agent-process-boundary` (prevents local agent subprocesses from masquerading as implicit loopback board users!).
6. Route-level Zod `validate` + `assertCompanyAccess` / `assertBoard` / `assertInstanceAdmin` + `authorizationService.decide()`.
7. `error-handler` (consistent `{ error, code?, remediation?, details? }` JSON).

### 3.3 Graceful Shutdown & Hot Restart
- **Controller lease loss**: If the server holds in-progress work and cannot renew its DB controller lease for ~60 s, it logs fatal and executes `exit(1)` so a replacement container/process can safely take over (**crash-only fencing**).
- **Normal shutdown / `--wait` drain**: Stops accepting new scheduler dispatches, suspends idle warm native sessions, waits up to 30 s for native startup detach acknowledgements, drains plugin workers (10 s drain -> SIGTERM -> 5 s -> SIGKILL), closes dedicated DB pools, and exits cleanly (`KillMode=mixed` in systemd ensures embedded Postgres shuts down cleanly in order).
- **Hot restart (`paperclipai service restart`)**: Acquires `hot-restart.lock`, snapshots live detached local PIDs + remote Runner checkpoints, skips destructive drain for adoptable runs (selectively draining stdio-bound ACP runs into bounded retries), swaps binary, and adopts surviving runs on boot. Remote Runner agents tolerate up to **5 minutes of server outage** (7-minute reconnect grace) without losing the active provider turn.

---

## 4. Database Pool & Storage Architecture

### 4.1 Multi-Pool PostgreSQL Strategy
Rather than funneling everything through one pool that can deadlock or starve control-plane leases, Paperclip isolates critical workloads into named PostgreSQL connection pools (visible in `pg_stat_activity`):

| Pool / Application Name | Max Conns | Purpose |
|---|---|---|
| `paperclip:<bootId>` | 10 (configurable `DATABASE_POOL_MAX`) | Main HTTP + service query pool; boot ID isolates restarts in `pg_stat_activity` |
| `paperclip-controller-lease` | `<= 2` | Dedicated controller lease heartbeats (never starved by slow queries) |
| `paperclip-runner-checkpoint` | `<= 3` | Persisting Runner checkpoints & event cursors |
| `paperclip-file-storage` | `<= 2` | Durable agent file & object storage metadata ops |
| `paperclip-workspace-finalization-lock` | Dedicated on-demand (max 24, idle 4) | Session-level advisory locks for workspace finalization (`withDedicatedDbConnection`) |
| `DATABASE_MIGRATION_URL` | Ephemeral DDL pool | Direct port-5432 connection for Drizzle & plugin migrations when runtime uses PgBouncer/Supavisor |

An event-loop stall + DB lock diagnostic monitor warns after 30 s if runner event intake stalls, logging blocking PIDs from `pg_stat_activity` without query literals.

### 4.2 Moving Bulk Data Out of PostgreSQL
A major architectural evolution in late 2026 (`v2026.1117.0`) was **evicting heavy blobs from PostgreSQL into configured storage (`local_disk` or S3/R2/MinIO)**:

| Artifact Class | Storage Location | Encryption & Retention |
|---|---|---|
| **Issue Attachments & Logos** | `storage` (`local_disk` or `s3`) | Content-addressed / company-scoped; DB holds metadata & SHA-256 |
| **Run Logs** | `<prefix>/run-logs/segments-v1/<company>/<agent>/<run>/` | Immutable segments using S3 conditional writes (`If-None-Match: *`) |
| **Raw Provider Traces** | `<prefix>/provider-traces/segments-v1/<company>/<run>/<trace>/<channel>/` | Opt-in; encrypted with key derived from secrets master key; **24-hour TTL** |
| **Company Skill Packages** | `skill-packages/` (gzip tar + SHA-256 manifest) | Verified read-back before clearing legacy DB JSONB; unused Git caches expire after 30 d |
| **Persistent Agent Files (`AGENT_HOME`)** | Local disk default; S3 when `PAPERCLIP_DURABLE_AGENT_FILES=true` | DB `agent_file_roots` holds manifest; S3 holds immutable bytes; 30 d GC grace |
| **Remote Task Workspaces** | S3 encrypted multipart archives (worker-thread crypto pool) | Prepared + post-run snapshots; 7-day grace for superseded versions; enables stateless/ephemeral web servers |
| **Git Restore Points** | Storage backend | Per-point key wrapped by secrets master key; 90-day retention; excludes untracked `.env*` |

---

## 5. Transaction-Aware Background Delivery Coordinator

Instead of dozens of independent `setInterval()` polling loops hammering PostgreSQL when an instance is idle (which also breaks cloud auto-sleep / idle hibernation), Paperclip centralizes background obligations into a **Transaction-Aware Delivery Work Coordinator** (`delivery-work-coordinator.ts`) plus **Scheduled Future Deadlines** (`scheduled-work.ts`):

```mermaid
sequenceDiagram
    participant Service as Domain Service
    participant DB as PostgreSQL
    participant Coord as Delivery Work Coordinator
    participant Worker as Topic Worker (Budget / Chat / Reaper / MCP / Routine)

    Service->>DB: BEGIN TX
    Service->>DB: Write domain row + outbox/deadline row
    Service->>Coord: notifyOnCommit(topic)
    Service->>DB: COMMIT TX
    DB-->>Service: Committed
    Coord->>Worker: Wake topic immediately (zero polling lag)
    Worker->>DB: Claim bounded batch (SELECT ... FOR UPDATE SKIP LOCKED)
    Worker->>Worker: Execute external I/O / projection
    Worker->>DB: Persist receipt / advance cursor / schedule next future deadline
```

**Why this matters for your clone:**
- **Zero idle SQL churn**: When no work is pending, enabled subscriptions, chat progress, terminal workspace reapers, and public MCP webhooks make **zero** periodic DB queries — allowing serverless/hibernating deployments to verify `idleSleepSafety` and sleep cleanly.
- **No lost wakes**: Every domain mutation writes a durable DB obligation *inside* the same transaction, then notifies the coordinator only after `COMMIT`. If the server crashes before notification runs, startup recovery scans pending obligations in bounded pages.
- **One shared coordination backbone** powers: budget cancellation delivery, chat publication/progress, decision effect recovery & expiry, tool review expiry/recovery, public MCP webhooks, skill package migration/retention, routine/monitor future deadlines, and terminal workspace reaping.

---

## 6. Real-Time Push & Offline Resilience Architecture

- **Server -> Browser**: Single authenticated WebSocket per active company (`/api/companies/:companyId/events/ws`).
  - Clients negotiate `live.hello` -> `live.capabilities: ["run-interests"]` and send `live.interests` listing only the `runIds` currently open on screen.
  - Watched runs stream full structured transcript/tool/log events; unwatched runs coalesce into 1-Hz `heartbeat.run.activity` heartbeats to prevent browser flooding.
  - Every event is re-authorized per subscriber socket (revoking a user or making a task private drops live events immediately) using a per-event shared read cache.
  - Hidden browser tabs suspend WS + polling and refresh active queries once when visible again.
- **Browser Resilience**:
  - One app-wide connection banner replaces noisy per-card errors.
  - `useQueryView` state machine (`loading | ready | stale | reconnecting | error`) keeps loaded data visible during outages (`stale` never renders red errors).
  - 24-hour per-user/per-company local read cache (sidebar, agents, projects, inbox page 1, 20 recent tasks — cleared on sign-out, zero tokens cached).
  - Outgoing mutations (comments, task edits, new tasks, decisions) retain drafts and original `idempotencyKey`s across disconnects so reconnects deliver **exactly once**.
  - Stale-bundle auto-reload detects missing JS chunks after a deploy and refreshes seamlessly.
