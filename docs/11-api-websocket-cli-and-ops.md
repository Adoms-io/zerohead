# 11 — REST API, WebSocket Protocol, CLI & Operations

This document specifies Paperclip's external programmatic interfaces (REST HTTP API, real-time WebSocket protocol, and two-layer `paperclipai` CLI) together with its production operations model (databases, object storage, service supervision, hot restarts, Tailscale HTTPS brokering, observability, and environment configuration).

---

## 1. REST API Architecture & Conventions

### 1.1 Transport, Validation & Error Contract
- **Base URL**: `/api` (local default `http://localhost:3100/api`). Machine-readable schema served live at `GET /api/openapi.json` (CLI: `paperclipai access openapi`).
- **Scoping Rule**: Resource creation and collection listing live under `/api/companies/{companyId}/...`; individual entity operations address globally unique IDs directly (`/api/issues/{id}`, `/api/agents/{id}`, `/api/approvals/{id}`).
- **Validation**: Every request body and query parameter is validated server-side with **Zod** (`400` on schema failure). JSON (`Content-Type: application/json`) everywhere except explicit multipart asset/logo/attachment/transfer uploads.
- **Canonical HTTP Status Semantics**:
  - `400` Validation / malformed query or payload
  - `401` Missing or invalid credentials (never silently downgraded)
  - `403` Authenticated but forbidden (missing grant, wrong company, board-only, trust ceiling, platform-managed lock)
  - `404` Resource not found **or hidden by company/private-task boundary** (anti-enumeration)
  - `409` Conflict (active run lock, checkout owned by another run, optimistic revision/statusVersion/fingerprint mismatch, expired/resolved state)
  - `422` Business-rule rejection (e.g., entering `blocked` without blocker/descriptor, attribution spoof, unexecuted review stage, missing rejection reason)
  - `429` Rate or blast-radius cap (`cross_issue_influence_cap_exceeded`, `BOARD_CHAT_BUSY`, CLI auth polling with `Retry-After`)
  - `503` Health/readiness gate (`starting`, `recovering`, `draining`, or DB unreachable)

### 1.2 LLM-Directed & Structured Denial Contracts
Paperclip treats AI agents as primary HTTP clients and formats `403/409/422/429` responses to stop token-burning retry loops:
- **Board-Only Denials (`403`)**: When an agent hits a board-only route (budgets, secrets, members, plugins, agent termination), the response returns:
  ```json
  {
    "error": "Board access required",
    "code": "board_access_required",
    "remediation": "This action is board-only by design and this denial is final: no agent credential, tool or other API route can do it, so do not search for one. Stop working on this step and reply now: tell the person that a board user must do it. [Open budgets](/PAP/activity/budgets)"
  }
  ```
- **Structured Issue-Write Denials**: `{ error, details: { code, boundary, whoCanAct, sanctionedPath, ... } }` with typed codes: `issue_write_not_visible` (`403`), `issue_write_actor_class_excluded` (`403`), `issue_write_responsible_user_ceiling` (`403`), `issue_write_responsible_user_unavailable` (`403`), `cross_issue_influence_run_context_required` (`403`), `issue_write_assignee_run_lock` (`409`), `issue_write_attribution_spoof_rejected` (`422`), `cross_issue_influence_cap_exceeded` (`429`).

### 1.3 Audit Linkage, Idempotency, Concurrency & Pagination
- **Run Audit Header**: Agents send `X-Paperclip-Run-Id: <heartbeatRunId>` on every mutation (also embedded in per-run JWT claims) to bind comments, checkouts, edits, and decisions to the originating run.
- **Idempotency Keys**: Supported/required on `cost-events` (`<= 200` chars), `finance-events`, `decisions` & `decide` (`1–500` chars), `interactions` (e.g. `confirmation:<issueId>:plan:<revisionId>`), agent comments, task retries (UUID required), wakeups, accounting adjustments, and chunked import transfers (content-derived hash).
- **Optimistic Concurrency Guards**: `expectedRevision` (connections, AI pools, observability, documents), `expectedConfigurationRevision` (agent config), `expectedStatusVersion` (issue status transitions), `expectedExecutionPolicy` (policy edits), and accounting repair fingerprints.
- **Pagination**: Cursor-based (`cursor` / `afterId` + `nextCursor`) on high-churn feeds (artifacts, execution workspaces, issues with `sortField=id&sortDir=asc`) and offset-based (`limit`, `offset`, headers `X-Page-Limit`, `X-Page-Offset`, `X-Next-Offset`) on administrative lists.

### 1.4 Complete REST Endpoint Family Catalog
*(All paths under `/api`, except MCP endpoints under `/mcp/*`)*

| Domain | Representative Endpoints |
|---|---|
| **Health & Discovery** | `GET/HEAD /liveness`, `GET/HEAD /ready`, `GET /health`, `GET /openapi.json`, `GET /llms/agent-configuration.txt`, `GET /llms/agent-configuration/:adapterType.txt`, `GET /llms/agent-icons.txt`, `GET /skills/available|index|:name` |
| **Auth, Bootstrap & Invites** | `GET /auth/get-session`, `GET/PATCH /auth/profile`, `POST /bootstrap/claim`, `GET/POST /board-claim/:token[/claim]`, `POST/GET /cli-auth/challenges[/:id[/approve\|cancel]]`, `GET /cli-auth/me`, `POST /cli-auth/revoke-current`, `GET/POST /companies/:cid/invites`, `GET/POST /invites/:token[/accept\|revoke\|onboarding\|skills/*]`, `GET/POST /companies/:cid/join-requests[/:id/approve\|reject]`, `POST /join-requests/:id/claim-api-key` |
| **Instance Admin & Drain** | `GET/PATCH /instance/settings[/general\|/experimental]`, `GET/POST/DELETE /instance/task-drain` (`?upgradeReadiness=1`, `?idleSleepSafety=1`), `POST /instance/database-backups`, `GET /instance/scheduler-heartbeats`, `GET/POST /instance/lifecycle[/unarchive-primary]`, `GET/POST/PUT /admin/users[/:id/promote-instance-admin\|demote-instance-admin\|company-access]` |
| **Companies & Portability** | `CRUD /companies[/:id]`, `PATCH /companies/:id/branding`, `POST /companies/:id/logo`, `POST /companies/:id/archive`, `GET /companies/stats`, `GET /companies/:cid/artifacts`, `GET/PUT/DELETE /companies/:cid/observability[/test]`, `GET/PUT/POST /companies/:cid/prompt-injection-prevention[/models\|/test]`, `POST /companies/:cid/exports[/preview]`, `POST /companies/:cid/imports[/preview\|/apply]`, `POST/PUT/GET /companies/import/transfers[/:id/parts/:idx\|/preview\|/apply]` |
| **Members & Preferences** | `GET /companies/:cid/members`, `GET /companies/:cid/user-directory`, `PATCH /companies/:cid/members/:id[/role-and-grants\|/permissions]`, `POST /companies/:cid/members/:id/archive`, `GET /companies/:cid/users/:slug/profile`, `GET/PUT /companies/:cid/resource-memberships/me[/projects/:id\|/agents/:id\|/documents/:id]`, `GET/PUT /sidebar-preferences/me`, `GET/POST /companies/:cid/inbox-dismissals` |
| **Agents & Runs** | `GET/POST /companies/:cid/agents`, `GET/PATCH/DELETE /agents/:id`, `PATCH /agents/:id/permissions`, `GET /agents/:id/identity`, `GET /agents/me[/inbox-lite]`, `POST /agents/:id/pause\|resume\|terminate`, `CRUD /agents/:id/keys`, `POST /agents/:id/wakeup`, `POST /agents/:id/heartbeat/invoke`, `GET /agents/:id/runtime-state`, `GET /companies/:cid/heartbeat-runs`, `GET /heartbeat-runs/:runId`, `GET /companies/:cid/live-runs`, `CRUD /agents/:id/instructions/*` |
| **Issues, Docs & Recovery** | `GET/POST /companies/:cid/issues`, `GET/PATCH /issues/:id`, `POST /issues/:id/checkout\|release\|retry`, `CRUD /issues/:id/comments`, `CRUD /issues/:id/documents[/:key/revisions\|lock\|unlock]`, `CRUD /issues/:id/annotations`, `CRUD /issues/:id/attachments`, `CRUD /issues/:id/interactions`, `GET/POST /issues/:id/privacy-constraints\|access-grants[/:gid/revoke]`, `GET/POST /issues/:id/recovery-actions`, `GET/POST /issues/:id/feedback-votes\|feedback-traces` |
| **Goals, Projects, Folders & Cases** | `CRUD /companies/:cid/goals`, `CRUD /companies/:cid/projects`, `CRUD /companies/:cid/folders`, `CRUD /companies/:cid/cases`, `POST /cases/:id/handoffs`, `CRUD /companies/:cid/case-workflows`, `CRUD /companies/:cid/responsibilities*`, `CRUD /companies/:cid/status-cards`, `GET /companies/:cid/summary-slots` |
| **Approvals & Decisions** | `GET/POST /companies/:cid/approvals`, `POST /approvals/:id/approve\|reject\|request-revision\|resubmit`, `CRUD /companies/:cid/decisions[/:id/decide\|dismiss\|cancel]`, `POST /companies/:cid/decision-bundles`, `CRUD /companies/:cid/decision-queues*`, `GET/PUT/POST /companies/:cid/decision-model[/availability\|/test\|/history]`, `CRUD /companies/:cid/decision-training[/preview\|/export.jsonl]` |
| **Secrets & Vaults** | `GET /companies/:cid/secret-providers`, `CRUD /companies/:cid/secret-provider-configs[/:id/default\|health]`, `CRUD /companies/:cid/secrets[/catalog]`, `POST /secrets/:id/rotate`, `GET /agents/me/secrets`, `POST /agents/me/secrets/:key/value`, `CRUD /agents/me/secret-proposals`, `GET/POST /companies/:cid/secret-proposals[/:id/approve\|reject]` |
| **Costs, Budgets & Accounting** | `POST /companies/:cid/cost-events`, `GET /companies/:cid/costs/{summary,by-user,by-agent,by-agent-model,by-provider,by-biller,by-project,data-quality}`, `POST /companies/:cid/costs/retry-accounting`, `GET/PUT /companies/:cid/budgets[/overview\|policies]`, `POST /companies/:cid/budget-incidents/:id/resolve`, `POST /companies/:cid/finance-events`, `GET/POST /companies/:cid/accounting/{health,inspect,repair,invoices,events/:id/adjustments,provider-costs/import}` |
| **Connections, MCP & Channels** | `CRUD /companies/:cid/connections*`, `CRUD /companies/:cid/connection-intents*`, `CRUD /companies/:cid/ai-connection-pools[/:pid/inspection]`, `CRUD /companies/:cid/mcp-gateways*`, `POST /companies/:cid/tool-gateway/*`, `GET/POST /mcp/paperclip`, `GET/POST /mcp/runtime-tools`, `CRUD /companies/:cid/channels*` |
| **Skills, Routines & Plugins** | `CRUD /companies/:cid/skills*`, `CRUD /companies/:cid/skill-sources*`, `GET/PUT /companies/:cid/skill-policy`, `CRUD /companies/:cid/routines*`, `POST /routines/:id/triggers/:tid/webhook`, `CRUD /plugins*`, `CRUD /adapters*`, `CRUD /companies/:cid/environments*`, `GET/PATCH /execution-workspaces/:id[/close-readiness\|/runtime-services/:action]` |
| **Support Inspection** | `GET /api/customer-success/v1/*` (Ed25519 60 s permit-authenticated read-only catalog) |

---

## 2. Real-Time WebSocket Live Events Protocol

### 2.1 Transport, Upgrade Auth & Keepalive
- **Endpoint**: `ws(s)://<host>/api/companies/{companyId}/events/ws` (attached to the main HTTP server via `server.on("upgrade")`, `maxPayload: 64 KiB`).
- **Upgrade Authorization** (`Authorization: Bearer` wins over `?token=`):
  1. **No token + `local_trusted`**: Permitted only if the TCP peer passes `localAgentProcessBoundary().grantsImplicitBoard(socket)` (rejects managed local agent subprocesses).
  2. **No token + Cloud-managed**: Validates trusted `x-paperclip-cloud-*` tenant headers and company membership.
  3. **No token + `authenticated`**: Validates Better Auth session cookie + `instance_admin` or active `company_memberships` row.
  4. **Bearer / `?token=`**: Matches active, unrevoked `agent_api_keys` hash for that exact `companyId` with **no `scopeConfig`** (scoped agent keys and `pcp_board_*` keys are rejected on WS).
  - Failure sends raw `HTTP/1.1 403 Forbidden`; reverse proxies that drop Upgrade cause the UI to fall back gracefully to polling `GET /api/companies/:cid/live-runs`.
- **Keepalive & Framing**: Text frames only (binary frames close with `1003`). Server pings every **30 s** and terminates unresponsive sockets on missed pong.

### 2.2 Interest Negotiation, Backpressure & Per-Event Re-Authorization
- **Handshake & Run Interests**:
  1. On connect, server sends `live.hello` advertising `capabilities: ["run-interests"]`.
  2. Client replies with `live.interests { version: 1, revision, runIds: [...] }` declaring which active runs it currently views.
  3. Server streams high-frequency `heartbeat.run.event`, `heartbeat.run.log`, and `heartbeat.run.tool_progress` frames **only** for subscribed `runIds`, while coalescing background run churn into **1-Hz `heartbeat.run.activity`** pulses so inactive tabs stay lightweight.
  4. If a client falls behind its outbound queue budget, the server sends `live.resync` (triggering TanStack Query cache invalidation) or closes with `1013` (*Try Again Later*) to prevent server memory exhaustion.
- **Zero-Trust Per-Event Projection (`visibleEvent`)**:
  Every outbound event is re-authorized per connected socket right before delivery (using a shared per-event DB read cache to avoid $O(N)$ queries):
  - **Live Revocation**: Re-checks that the user membership or agent key is still `active` / unrevoked on every event; revoked sessions stop receiving events immediately without waiting for disconnect.
  - **Private Data Stripping**: Private issues, runs, cases, projects, and skills are dropped if the viewer lacks read permission; raw `activity.logged.details` are stripped for non-local actors and replaced with a safe projected envelope (`issueIdentifier`, `issueTitle`, `notificationDetails`, actor avatar/name).
  - **Live Redaction**: All run events pass through `createLiveRunEventRedactor` before serialization.
  - **Per-Viewer Toast Hint**: Attaches `toastEligible: boolean` (true only for tasks the viewer created, commented on, is assigned to, or was `@`-mentioned in — never for own actions).
- **Allow-Listed Event Types**: `heartbeat.run.status`, `heartbeat.run.queued`, `heartbeat.run.activity`, `heartbeat.run.event`, `heartbeat.run.log`, `heartbeat.run.tool_progress`, `activity.logged`, `agent.session.goal.changed`, `agent.status`, `agent.runtime_state.updated`, `external_object.updated`, `agent_setup_progress.updated`, `live.hello`, `live.resync`, and `plugin.*`.

---

## 3. Complete `paperclipai` CLI Reference

### 3.1 Two-Layer Model & Configuration Resolution
The `paperclipai` binary (requires **Node.js `>= 24.11.0`**) cleanly separates local host operations from remote control-plane API calls:
1. **Setup & Host Layer** (no API credentials required; manages `~/.paperclip/instances/<id>/`): installation, onboarding, health diagnostics, DB backups, OS service supervision, worktree sandboxing, and runtime downloads.
2. **Control-Plane Layer** (thin HTTP client; never runs LLMs locally — wakes server-managed runs instead): manages companies, issues, agents, budgets, secrets, approvals, plugins, and routines.

- **API Base Resolution Order**: `--api-base` -> `PAPERCLIP_API_URL` -> selected profile in `~/.paperclip/context.json` -> local `config.json` port -> `http://localhost:3100`.
- **Credential Hygiene**: `~/.paperclip/context.json` stores `apiKeyEnvVarName` (the **name** of the env var, never raw secrets) alongside `persona` (`board | agent`), `companyId`, and `agentId`. Device-login board tokens live separately in the platform config directory keyed by normalized `apiBase`.

### 3.2 Managed Installation & Auto-Rollback Lifecycle
`npx paperclipai install [--canary | --version x.y.z | --ref <git-ref>]` maintains a self-contained payload store under `~/.paperclip/cli/` (`installs/`, `install.json` manifest retaining two prior payloads, `current` symlink) and a user shim at `~/.local/bin/paperclipai`.
- **Update Pipeline (`paperclipai update`)**:
  1. Detects install mode (managed / global npm / npx / git checkout).
  2. Takes a **pre-update PostgreSQL backup** (aborts if DB unreachable unless `--no-backup`).
  3. Downloads & smoke-tests the new payload version.
  4. Atomically swaps the `current` symlink and triggers a **hot restart** if a background service is active.
  5. Polls `/api/health` for the expected version; if unhealthy, **automatically rolls back** to the previous payload (`paperclipai update --rollback` triggers manual rollback; schema migrations require restoring the pre-update DB backup).

### 3.3 Full Command Catalog

| Group | Commands & Key Behavior |
|---|---|
| **Install & Channels** | `install`, `update [--check\|--dry-run\|--latest\|--canary\|--version\|--rollback]`, `uninstall`, `channels` (`stable \| beta \| nightly \| canary`) |
| **Bootstrap & Local Server** | `onboard [--yes] [--bind loopback\|lan\|tailnet] [--install-service] [--run]`, `run [-i <id>] [--repair/--no-repair] [--force]`, `configure [--section server\|database\|storage\|secrets\|logging\|llm]`, `doctor [--repair]`, `env`, `allowed-hostname <host>`, `db:backup [--dir] [--retention-days]` |
| **OS Service Supervisor** | `service install\|status\|start\|stop\|restart [--wait] [--expected-version]\|logs [-f]\|uninstall` (launchd on macOS, systemd user unit on Linux; never sudo) |
| **Auth, Context & Tokens** | `connect` (interactive TTY wizard), `auth login [--instance-admin]`, `auth whoami\|logout\|revoke-current`, `auth bootstrap-ceo [--expires-hours]`, `auth challenge create\|get\|approve\|cancel`, `context show\|list\|use\|set`, `token board\|agent create\|list\|revoke`, `agent local-cli <agent>` (mints key + installs skills to `~/.claude/skills` & `~/.codex/skills`) |
| **Dev Isolation & Eval** | `worktree:make\|init\|env\|list\|merge-history\|reseed\|repair\|cleanup` (isolated git worktree + per-worktree embedded PG + **seed quarantine** disabling timers/pausing routines/blocking active tasks), `env-lab up\|status\|down\|doctor` (SSH fixture), `test-drive` (throwaway sandboxed `local_trusted` instance refusing external PG) |
| **Runtimes & Assistant MCP** | `runtime setup <cursor\|pi\|kimi\|antigravity>` (pinned SHA-256 verified companion installs), `runtime import-remote <dir> --sha256`, `mcp login --device --url https://HOST/mcp/paperclip`, `mcp proxy --url ...` (stdio MCP bridge) |
| **Control-Plane Resources** | `company` (incl. `export` / `import` with `--dry-run`, `--collision`), `project`, `goal`, `issue`, `agent`, `prompt`, `run` (list/live/get/events/log/cancel), `heartbeat run -a <id>`, `routine` + `routines disable-all` (direct offline DB kill switch), `approval`, `activity`, `dashboard`, `cost`, `workspace`, `access` (`health`, `whoami`, `openapi`, `invite`, `join`, `member`, `admin`, `board-claim`, `instance`), `adapter`, `asset`, `skill/skills`, `secrets`, `teams`, `plugin`, `feedback` (`report`, `export`), `connections`, `email` |

---

## 4. Database, Object Storage & Backup Operations

### 4.1 PostgreSQL Modes & Connection Pools
- **Embedded PostgreSQL 18 (Default)**: When `DATABASE_URL` is unset, Paperclip runs `embedded-postgres` (`^18.1.0-beta.16`) on port **`54329`** storing data under `~/.paperclip/instances/<id>/db/`. Automatically initializes the `paperclip` database and applies Drizzle migrations on boot. *(Note: Embedded PG cannot run as `root`.)*
- **External PostgreSQL / Docker / Supabase**: Set `DATABASE_URL` for runtime traffic and `DATABASE_MIGRATION_URL` for a DDL-capable direct connection (e.g., Supabase `:5432` direct for migrations + `:6543` transaction pooler with `DATABASE_PREPARED_STATEMENTS=false` for runtime). Heavy production migrations run `CREATE INDEX CONCURRENTLY` outside transactions.
- **Dedicated Internal Pools**: Beyond the main app pool (`DATABASE_POOL_MAX=10`, random `30–60 min` max lifetime), each server process isolates small critical pools so slow queries never starve liveness: `paperclip-controller-lease` (`<= 2`), `paperclip-runner-checkpoint` (`<= 3`), `paperclip-file-storage` (`<= 2`), `paperclip-workspace-finalization-lock` (`1`), and plugin lifecycle listener (`1`).
- **Automatic Thinned Backups**: Hourly gzipped snapshots on disk with configurable retention tiers (**Daily** keep-all for $N$ days, **Weekly** 1/week for $N$ weeks, **Monthly** 1/month for $N$ months). Remember: restoring encrypted secrets and Ed25519 agent identities requires both the DB backup and the matching `PAPERCLIP_SECRETS_MASTER_KEY`.

### 4.2 Storage Backends & Conditional-Write Contract
- **`local_disk` *(default)***: Stores assets under `~/.paperclip/instances/<id>/data/storage/`.
- **`s3`** *(AWS S3, Cloudflare R2, MinIO)*: Stores attachments, **company skill packages** (`skill-packages/`), **run log segments** (`run-logs/segments-v1/<company>/<agent>/<run>/`), **encrypted 24-hour provider traces** (`provider-traces/segments-v1/...`), optional **durable agent files** (`PAPERCLIP_DURABLE_AGENT_FILES=true`, one-way migration), and **encrypted remote task workspace snapshots** (7-day versioned retention requiring `s3:ListBucketVersions` and `s3:DeleteObjectVersion`).
- **Startup Conditional-Write Gate**: S3 backends must support `If-None-Match: *` and ETag `If-Match` conditional writes; startup probes this invariant and fails fast if unsupported to prevent multi-writer log corruption.

---

## 5. Process Supervision, Hot Restart & Networking

### 5.1 OS Supervision & Crash-Safe Leases
- **macOS (`launchd`)**: User agent `ing.paperclip.paperclipai` (`~/Library/LaunchAgents/`).
- **Linux (`systemd --user`)**: Unit `paperclipai.service` configured with **`KillMode=mixed`** so `SIGTERM` goes exclusively to the Node server first, allowing it to flush checkpoints and cleanly shut down embedded PostgreSQL before child processes are reaped.
- **Controller Instance Lease**: Active servers maintain a PostgreSQL lease (`PAPERCLIP_CONTROLLER_INSTANCE_LEASE`). If the server loses lease renewal for ~60 seconds while holding in-progress work, it logs a fatal error and executes `process.exit(1)` so the supervisor restarts cleanly and another instance can safely assume ownership.
- **OS-Backed Directory Locks**: Cross-process directory merge locks use OS-backed SQLite lock files (`locks/directory-merge/*.lock.sqlite`, introduced in `v2026.1012.0`) instead of stale lock directories.

### 5.2 Hot Restart, Drain & Upgrade Readiness
- **Readiness Probes**:
  - `GET /api/liveness`: Anonymous, no DB — returns `200` after boot recovery (`503` while starting).
  - `GET /api/ready`: Anonymous, no DB — returns `200` only when ready; `503` with `Retry-After: 1` during `starting | recovering | draining` (wire load balancers here).
- **Task Drain & Idle Holds**: `POST /api/instance/task-drain` pauses picking up new runs instance-wide (with TTL). Supports `purpose: "idle"` holds (`5–300 s`) paired with optional `PAPERCLIP_DB_BACKUP_IDLE_CHECKPOINT_ENABLED=1` to verify a fresh backup before sleeping an ephemeral cloud instance.
- **Hot-Restart Window**: `paperclipai service restart` acquires `hot-restart.lock` and adopts in-flight runs automatically (`--wait` drains first). `GET /api/instance/task-drain?upgradeReadiness=1` reports `{ ready, activeRuns, recoverableRuns, blockingRuns, supportedOutageMs: 300000, recoveryGraceMs: 420000 }` — remote Paperclip Runner turns continue autonomously across a **<= 5 minute** server outage (7-minute recovery grace) as long as the restarted server shares the same PostgreSQL database and secrets master key.
- **Browser Offline Resilience**: During restarts, the web UI displays *"Connection interrupted. Reconnecting automatically…"*, serves a 24-hour read cache of sidebar/agents/projects/recent tasks (zero tokens cached), and queues outgoing edits/messages with their original idempotency ID (*"Sending when reconnected…"*).

### 5.3 Tailscale Private Access & Least-Privilege HTTPS Broker
- **Bind Presets (`--bind` / `PAPERCLIP_BIND`)**: `loopback` (`127.0.0.1`), `lan` (`0.0.0.0`), `tailnet` (auto-discovers `tailscale ip -4`), or `custom`. `authenticated + private` validates Host headers against `PAPERCLIP_ALLOWED_HOSTNAMES` (`paperclipai allowed-hostname <host>`).
- **Tailscale HTTPS Broker (`paperclip-tailscale-https-broker.service`)**: Optional isolated Linux daemon running as dedicated user `paperclip-tsbroker` accepting requests from the Paperclip runtime UID over a Unix socket (`/run/paperclip-tailscale-broker/broker.sock`) to publish cert-valid `https://` tailnet previews for workspace dev servers.
  - **Hard Security Invariants**: Deny-by-default; **never touches `:443`**; rejects privileged/protected ports; never modifies user-created Tailscale Serve routes; logs every allow/deny/mutation to an append-only audit log; fails closed on misconfiguration and never silently falls back to HTTP.

---

## 6. Telemetry, Observability & Environment Variable Catalog

### 6.1 Observability Stack
- **Product Telemetry**: Anonymized lifecycle counters on by default; disable via `PAPERCLIP_TELEMETRY_DISABLED=1` or `DO_NOT_TRACK=1`.
- **OpenTelemetry (Opt-In)**: Activated by `OTEL_EXPORTER_OTLP_ENDPOINT` (`grpc | http/protobuf | http/json`, fail-open, flushed on shutdown).
- **Sentry (Opt-In)**: `SENTRY_DSN_BACKEND`, `SENTRY_DSN_FRONTEND`, `PAPERCLIP_SENTRY_RUN_FAILURES=off|unexpected|all`; attaches `run_url`, `task_url`, `task_identifier`, and `task_shareable` (`false` for private tasks).
- **Per-Company Agent Observability Export**: Configurable under Company Settings (`Braintrust US` or custom `OTLP` endpoint + up to 16 secret-managed headers + opt-in prompt/response/tool-content capture). Export failures log `agent_observability.unavailable` and never block agent work.

### 6.2 Essential Environment Variable Reference

| Category | Key Variables | Default / Notes |
|---|---|---|
| **Server & Bind** | `PORT`, `HOST`, `PAPERCLIP_BIND`, `PAPERCLIP_BIND_HOST`, `PAPERCLIP_TAILNET_BIND_HOST`, `SERVE_UI`, `TRUST_PROXY`, `PAPERCLIP_HOME`, `PAPERCLIP_INSTANCE_ID` | `3100`, `127.0.0.1`, `~/.paperclip`, `default`; malformed `TRUST_PROXY` aborts boot |
| **Auth & Exposure** | `PAPERCLIP_DEPLOYMENT_MODE`, `PAPERCLIP_DEPLOYMENT_EXPOSURE`, `PAPERCLIP_PUBLIC_URL`, `PAPERCLIP_ALLOWED_HOSTNAMES`, `PAPERCLIP_AUTH_BASE_URL_MODE`, `BETTER_AUTH_SECRET`, `BETTER_AUTH_TRUSTED_ORIGINS`, `PAPERCLIP_AGENT_JWT_SECRET` (`_TTL_SECONDS`, `_ISSUER`, `_AUDIENCE`), `PAPERCLIP_TOOL_ACTION_SIGNING_SECRET`, `PAPERCLIP_MCP_AUTHORIZATION_ORIGIN` | `local_trusted`; `PAPERCLIP_TOOL_ACTION_SIGNING_SECRET` has no fallback; `BETTER_AUTH_SECRET` falls back to JWT secret |
| **Database** | `DATABASE_URL`, `DATABASE_MIGRATION_URL`, `DATABASE_POOL_MAX`, `DATABASE_IDLE_TIMEOUT_SECONDS`, `DATABASE_CONNECT_TIMEOUT_SECONDS`, `DATABASE_MAX_LIFETIME_SECONDS`, `DATABASE_PREPARED_STATEMENTS`, `DATABASE_APPLICATION_NAME` | Unset `DATABASE_URL` = embedded PG 18 (`:54329`); set `PREPARED_STATEMENTS=false` for PgBouncer/Supabase poolers |
| **Secrets & Storage** | `PAPERCLIP_SECRETS_MASTER_KEY`, `PAPERCLIP_SECRETS_MASTER_KEY_FILE`, `PAPERCLIP_SECRETS_STRICT_MODE`, `PAPERCLIP_STORAGE_PROVIDER` (`local_disk\|s3`), `PAPERCLIP_STORAGE_LOCAL_DIR`, `PAPERCLIP_STORAGE_S3_{BUCKET,REGION,ENDPOINT,PREFIX,FORCE_PATH_STYLE}`, `PAPERCLIP_DURABLE_AGENT_FILES` | `local_encrypted` + `local_disk` defaults |
| **Orchestration & Safety** | `HEARTBEAT_SCHEDULER_ENABLED`, `HEARTBEAT_SCHEDULER_INTERVAL_MS`, `PAPERCLIP_CONTROLLER_INSTANCE_LEASE`, `PAPERCLIP_ISSUE_PRIVACY_MODE`, `PAPERCLIP_HTTP_ADAPTER_PRIVATE_ENDPOINT_ALLOWLIST`, `PAPERCLIP_IMPORT_ZIP_MAX_BYTES`, `PAPERCLIP_RUNNER_API_TOOLS_ENABLED` | `true`, `30000 ms`, lease ON, privacy `enforce`, zip cap `1 GiB` |
| **Managed / Operator** | `PAPERCLIP_MANAGED_CONFIG`, `PAPERCLIP_CLOUD_TENANT_SERVER_TOKEN`, `PAPERCLIP_HIDDEN_SETTINGS`, `PAPERCLIP_SETTING_DEFAULTS`, `PAPERCLIP_DB_BACKUP_IDLE_CHECKPOINT_ENABLED` | Fail-closed JSON/schema validation at boot |
| **Retention & GC** | `PAPERCLIP_WORKSPACE_REAPER_COOLDOWN_DAYS` (`1`), `PAPERCLIP_WORKSPACE_COMPACTION_DELAY_HOURS` (`1`), `PAPERCLIP_NATIVE_HARNESS_BACKUP_EXPIRATION_DAYS` (`7`), `PAPERCLIP_GIT_RESTORE_POINTS_ENABLED`, `PAPERCLIP_SKILL_VERSION_RETENTION_ENABLED` | Git expiration dry-run by default |
| **Runtime-Injected *(Server-Owned)*** | `PAPERCLIP_API_URL`, `PAPERCLIP_API_KEY`, `PAPERCLIP_COMPANY_ID`, `PAPERCLIP_AGENT_ID`, `AGENT_HOME`, `PAPERCLIP_RUN_ID`, `PAPERCLIP_TASK_ID`, `PAPERCLIP_WAKE_REASON`, `PAPERCLIP_WORKSPACE_{CWD,PATH,REPO_ROOT,BRANCH}`, `PAPERCLIP_AGENT_KEY_ID`, `PAPERCLIP_AGENT_{PUBLIC,PRIVATE}_KEY` | Always override user config; `PAPERCLIP_API_KEY` rejected in static configs |
