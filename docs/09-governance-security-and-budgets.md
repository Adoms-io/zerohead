# 09 — Governance, Security, Secrets, Budgets & Portability

This document specifies Paperclip's security architecture, authentication & authorization engines, low-trust containment, secret vaults & redaction, sub-cent financial/budget accounting, formal Approvals, HMAC-signed Decisions, multi-stage Execution Policies, and Company Portability.

---

## 1. Deployment Modes, Authentication & Identity Flows

### 1.1 Deployment Mode Matrix (Enforced by Config Schema)
| Mode | Exposure | Bind Presets | Authentication | Use Case |
|---|---|---|---|---|
| **`local_trusted`** *(default)* | `private` *(enforced)* | `loopback` only | Implicit local `local-board` user (real DB row in `auth_users` + `instance_admin`). Local agent subprocesses are explicitly blocked from impersonating implicit board (`local-agent-process-boundary`). | Solo developer laptop, zero login friction. |
| **`authenticated`** | `private` | `lan`, `tailnet`, `custom` | Better Auth email+password sessions; `auth.baseUrlMode = auto`; Host header checked against `PAPERCLIP_ALLOWED_HOSTNAMES`. | Team LAN / Tailscale VPN. |
| **`authenticated`** | `public` | `custom` / reverse proxy | Better Auth sessions; **requires** `auth.baseUrlMode = explicit` + HTTPS `PAPERCLIP_PUBLIC_URL`; stricter `doctor` checks; disables browser first-admin claim. | Internet-facing / cloud hosting. |

### 1.2 Exact Actor Resolution Order (Every Request)
1. **No `Authorization: Bearer`** + `local_trusted` -> `local_implicit` board actor (never allowed if bearer header is present!).
2. **No Bearer** + `authenticated` -> Better Auth session cookie -> `session` board actor (or Cloud trusted tenant headers -> `cloud_tenant`).
3. **Bearer present** -> Check hashed **Board API key** (`pcp_board_*`, minted via CLI auth challenge) first.
4. Else check hashed **Agent API key** (verifies agent exists, not `terminated`/`pending_approval`, updates `lastUsedAt`).
5. Else verify **Per-Run Agent JWT** (HS-signed with `PAPERCLIP_AGENT_JWT_SECRET`; claims `sub`, `company_id`, `adapter_type`, `run_id`, `iat`, `exp`).
6. Else `401 Unauthorized` with named cause — **an invalid bearer token is NEVER silently downgraded to `local_implicit` or anonymous**.

### 1.3 Bootstrap, Board Claim & CLI Auth Flows
- **Local -> Authenticated Migration (Board Claim)**: When switching an existing local install to `authenticated` while `local-board` is the sole admin, startup logs a 24-hour high-entropy one-time URL (`/board-claim/<48-hex-token>?code=<24-hex-code>`). Signing in and clicking **Claim ownership** atomically promotes the user to `instance_admin`, demotes `local-board`, and grants active `owner` membership across all companies.
- **Fresh Authenticated Bootstrap**: `authenticated+private` allows browser first-admin claim (`POST /api/bootstrap/claim`, atomic table lock, first wins); `authenticated+public` requires CLI `paperclipai auth bootstrap-ceo` (mints a single-use DB invite).
- **CLI Device-Code Login (`paperclipai auth login`)**: CLI creates a challenge (`POST /api/cli-auth/challenges`), opens the browser approval page displaying command/client/requested scope (`board` or `instance_admin`), polls until approved, and stores the minted `pcp_board_*` token locally keyed by normalized `apiBase`.
- **Invites & Join Requests**: Single-use invite links (copy-link only, no email delivery). **Human invites** activate immediately on sign-in with the invite's role; **Agent invites** create a `join_requests` entry requiring `joins:approve`, after which the agent claims its API key using a one-time `claimSecret`.

---

## 2. Unified RBAC, Responsible User Ceiling & Privacy

### 2.1 Single Authorization Engine (`authorizationService.decide`)
Humans and agents are both **principals** sharing one membership and grant model: `(companyId, principalType, principalId, permissionKey, scope)`.

- **Company Membership Roles (Implicit Grant Bundles)**:
  - **`owner`**: Full company control including `users:manage_permissions` and `joins:approve`.
  - **`admin`**: Owner minus `users:manage_permissions`.
  - **`operator`** *(default for invites; legacy `member`)*: Manage agents, skills, tasks, connections, profiles, runtime, audit, commentary — **no** `joins:approve`, **no** `users:manage_permissions`.
  - **`viewer`**: `commentary:view` only (read-only).
- **22 Permission Keys (Additive Only — No Deny Layer)**:
  `agents:create`, `agents:read`*, `agents:configure`, `agents:suggest-changes`*, `skills:create`, `skills:suggest-changes`*, `environments:manage`, `tools:admin`, `tools:manage_connections`, `tools:manage_profiles`, `tools:view_audit`, `audit:view_agent_actions`, `commentary:view`, `tools:use`, `tools:manage_runtime`, `inbox:manage`*, `users:invite`, `users:manage_permissions`, `tasks:assign`, `tasks:assign_scope`*, `tasks:manage_active_checkouts`*, `joins:approve` (* = explicit grant only).
- **Scoped Grants**: Optional JSONB `scope` constrains grants to specific `projectIds`, `agentIds`, `subtreeRootAgentId`, `responsibleUserOnly`, or specific tools/connections.
- **Standard Agent Creation Defaults**: New standard-trust agents receive `canCreateAgents`, `canCreateSkills`, and 15 scoped grants (including `tasks:assign_scope` on their own subtree and `inbox:manage` scoped to `responsibleUserOnly`). Low-trust and built-in managed agents receive **none**.
- **LLM-Directed Board-Only Denials**: When an agent hits a board-only route (budgets, secrets, members, plugins, agent termination), the server returns `403 { code: "board_access_required", remediation: "This action is board-only by design and this denial is final... Stop working on this step and reply now..." }` with a deep link to the relevant UI page so the model stops burning tokens searching for workarounds!

### 2.2 The Responsible User Authority Ceiling
- Every task, routine, and heartbeat run carries a server-derived `responsibleUserId` (the human on whose behalf the agent acts — **never accepted from client request bodies**, returning `422 issue_write_attribution_spoof_rejected`).
- When an agent executes a write, connection change, or secret read, **both** the agent AND the responsible user must hold the required authority; otherwise `403 issue_write_responsible_user_ceiling` / `RESPONSIBLE_USER_UNAUTHORIZED`.
- **Cross-Issue Influence Cap**: Standard-trust agents can read/write any visible company issue, capped at **`CROSS_ISSUE_INFLUENCE_LIMIT = 20`** writes to issues other than their woken task per run (`429 cross_issue_influence_cap_exceeded`).

### 2.3 Private Tasks & Private Projects
- Projects and issues support `visibility: "open" | "private"` (controlled by `PAPERCLIP_ISSUE_PRIVACY_MODE = enforce | shadow | off`).
- Private issues are visible ONLY to owners (responsible user, creator, assigned user), assignee, private-project members (`project_access_members`), and explicit `issue_access_grants` subjects.
- **Strict Inheritance**: Subtasks of a private task or tasks inside a private project automatically inherit privacy and cannot be made public while inheriting (`422`).
- Private tasks appear to unauthorized viewers as locked opaque references without titles, are filtered out of WebSocket frames, decision training, search, and run history, and tagged `task_shareable: false` in Sentry.

### 2.4 Low-Trust Containment & Artifact Quarantine
Designed for untrusted inputs (e.g., public GitHub PR review bots or anonymous inbound voice/chat guests):
- **Two Core Presets**: `standard` vs `low_trust_review`. Resolved across `Agent`, `Project`, `Issue`, and `Run` — **narrowest boundary always wins**, failing closed if no concrete scope (`rootIssueId`, `projectIds`, or `issueIds`) is defined.
- **Mandatory Hard Walls**: Managed low-trust runs refuse to start unless (a) isolated workspaces are enabled, (b) `executionWorkspace.mode = isolated_workspace`, (c) environment uses a **`sandbox` driver** (never host `local`), (d) secrets are limited strictly to `allowedSecretBindingIds`, and (e) tools are limited to `allowedToolClasses` (e.g., `git.read`, `github.pr.read`, `tests.local`).
- **Source-Trust Quarantine**: Every issue, comment, document, or work product created by a low-trust agent is tagged `sourceTrust.disposition = "quarantined"`. Higher-trust agents see placeholder text instead of raw untrusted prose until a human/authorized reviewer creates a sanitized **`promoted`** copy — **never auto-promoted**.
- **Sanitized Child-Stop Relay**: Low-trust children cannot comment directly on parent tasks; when blocked/cancelled, the system posts a prose-free link+status relay comment (`source: "child_stop_relay"`).

---

## 3. Secrets, Vaults, Proposals & Linear-Time Redaction

### 3.1 Secret Scopes & Vault Providers
- **Scopes**:
  - **`company`**: Shared value for all authorized company runs.
  - **`user`** (*Per-User Secrets*): Shared definition (`user_secret_definitions`), individual private values supplied by each human; runs resolve the **responsible user's** value and fail pre-dispatch if missing (never shown back even to admins).
  - **`instance`**: Private agent/project/plugin-owned operational secrets.
- **Virtual Secret Folders**: Pure view layer derived from slash-separated names (`prod/stripe/api_key`) with `?path=` deep linking.
- **Vault Providers**:
  - `local_encrypted` *(default)*: AES-GCM encryption using a 32-byte master key (`~/.paperclip/instances/<id>/secrets/master.key` or `PAPERCLIP_SECRETS_MASTER_KEY`).
  - `aws_secrets_manager`: Per-company routing record (prefix/KMS/tags; uses host AWS credential chain, never stores AWS creds in DB); supports external reference discovery and atomic `AWSCURRENT` write-through with compensating rollback.
- **Strict Mode (`PAPERCLIP_SECRETS_STRICT_MODE=true`)**: Rejects plaintext values for sensitive env keys (`*_API_KEY`, `*_TOKEN`, `*_SECRET`) across agents, projects, routines, hires, and imports — enforcing `{ type: "secret_ref", secretId, version: "latest" | <n> }`.
- **Delivery Modes**: `env` (injected at launch), `api` (on-demand `POST /api/agents/me/secrets/:key/value` with `Cache-Control: no-store` and audit logging), or `both`.
- **Agent Secret Proposals**: Verified live runs can propose creating or binding a secret (`<= 20` pending/agent, `<= 20/min`, 14-day expiry). Ciphertext is encrypted immediately, registered for log redaction, reviewed by fingerprint/length only, and scrubbed on resolution.

### 3.2 Redaction Architecture (Clean-Room Requirement)
Paperclip redacts secrets across agent serialization (`***REDACTED***`), HTTP 4xx/5xx error logs, run logs, live PRP events, and Ed25519 PEM keys (including streaming chunk carry-over buffers so secrets split across chunk boundaries cannot leak).
- **Upstream Defects to Avoid in Your Clone**:
  1. Never run naive string replacement on already-serialized JSON (it corrupts JSON quotes and breaks transcript parsing) — redact parsed string leaves structurally.
  2. Never persist raw child environment variables into provider session files (e.g., ACPX session caches).
  3. Use a **linear-time Aho-Corasick automaton** (with streaming `maxPatternLen - 1` carry-over buffer) over all live bound secret values (+ JSON-escaped, URL-encoded, and base64 forms) applied at every durable writer, backed by canary-secret CI sweep tests.

---

## 4. Sub-Cent Cost Ledger, Budgets & Accounting

### 4.1 Cost & Finance Ledger
- **Exact Money**: Stored as `numeric(24, 7)` cents with exact 7-decimal string twins (`costCentsExact: "12.3456789"`) in API responses; currencies are **never** converted or mixed.
- **Cache-Adjusted & Provenance Tracking**: Records `inputTokens`, `cachedInputTokens`, `outputTokens`, `provider`, `biller`, `billingType`, `costStatus` (`reported | estimated | unpriced`), `idempotencyKey`, `providerRequestId`, and `pricingProvenance` (rate card vs provider invoice).
- **Non-Zero Conservative Rule**: Usage with unknown pricing is recorded as **`unpriced`** (never `$0.00`).
- **Usage Kinds**: Tracks not only `agent` runs, but also platform overhead (`decision`, `fast_response`, `prompt_injection`, `responsibility_summary`) reported under `"Paperclip services"` so there is zero hidden spend.
- **AI Subscriptions**: Tracks monthly/annual seat prices per connected provider account, supports linking duplicate accounts for one seat fee, and compares subscription quota windows alongside metered API spend.

### 4.2 Budget Policies, Reservations & Hard Stops
- **Three Parallel Scopes**: `company` (`calendar_month_utc`), `agent` (`calendar_month_utc`), and `project` (`lifetime`).
- **Start Reservations (`reservationCents`)**: At run admission, the company accounting lock holds `max(reservationCents)` across active hard-stop policies; each unfinished run reserves `max(reservation, streamedSpend)`. If `recordedSpend + heldReservations >= cap`, new runs are deferred (`"Available budget is reserved by unfinished runs"`). Reservations gate admission only and release upon accounting settlement.
- **Thresholds & Hard Stop**:
  - `warnPercent` (default 80%) -> soft warning `budget_incidents` row.
  - `100%` (or untrustworthy spend when `unpricedUsagePolicy = "block"` or completed runs await accounting for `< 10 min`) -> **hard-stop incident**: pauses ONLY the breached scope (company, agent, or project), rejects new work immediately, and cancels in-flight runs via the delivery coordinator.
- **Raise & Auto-Continue**: Resolving an incident with `raise_budget_and_resume` (new `amount > observed`) automatically files **one idempotent Retry** for every task run cancelled by that hard stop without charging an attempt!
- **Accounting Operations**: `/accounting/health` (pending/unpriced items), `/accounting/inspect` + `/accounting/repair` (optimistic fingerprint guard), `/accounting/invoices` (import up to 2,000 lines with automatic line-by-line reconciliation), `/accounting/events/:id/adjustments` (immutable audited corrections), and `/accounting/provider-costs/import` (OpenAI/Anthropic billing API delta sync).

---

## 5. Approvals, Signed Decisions & Execution Policies

Paperclip provides **three complementary human-in-the-loop governance engines**:

### 5.1 Formal Approvals (`approvals`)
Board-only review gates for coarse organizational actions:
- **4 Types**: `hire_agent`, `approve_ceo_strategy`, `budget_override_required`, `request_board_approval`.
- **Lifecycle**: `pending -> approved | rejected | revision_requested -> (resubmit) pending`. Never expire; approving `hire_agent` activates the agent and creates its initial budget policy; resolution wakes the requesting agent with `PAPERCLIP_WAKE_REASON=approval_resolved`.

### 5.2 Signed Decision Engine (`decisions`, `decision_queues`, `decision_models`, `decision_training`)
*"Agents propose, people decide."* Structured, tamper-proof action proposals:
- **Structure**: Issue-bound agent run proposes a Decision (`title`, `body`, `1–8` options with `<= 10` typed effects each: `comment_on_issue`, `create_issue`, `update_issue_status`, `assign_issue`, `cancel_issue_tree` [destructive+strict], `resolve_blocker`; up to 4 user text `inputs` interpolated via `{{input.<id>}}`; `expiresAt` default 7d, max 30d; cap 50 open/agent).
- **Tamper-Proof HMAC Signing & Staleness Detection**: Options + `targetSnapshots` are HMAC-signed (`decision-spec-v1`) and re-verified before execution. `strict` effects skip safely (`target_changed`) if the target issue mutated while waiting. Each effect executes in its own audited transaction.
- **Decision Bundles & Queues**: Batch up to 50 decisions under one bundle; organize Inbox items across custom named **Decision Queues** (`prs`, `plans`, `questions` seed rules) with per-item `decideBy` / `snoozedUntil` triage and rule-key accept/reject statistics.
- **Decision Models**: Shared company small-model API (`OpenAI gpt-6-luna` / `OpenRouter typesafe/jev-1.13`) for structured boolean/choice/score classification inside built-in features (billed as Paperclip services; raw prompts not retained).
- **Decision Training Examples**: Human-only capture of any resolved `interaction`, `approval`, or `execution_decision` as an immutable cutoff snapshot (issue + comments + runs + Git commit SHA as of the decision moment; auto-redacts deleted comments) exportable as **NDJSON (`export.jsonl`)** for fine-tuning / evals.

### 5.3 Multi-Stage Execution Policies (`issue_execution_decisions`)
Runtime-enforced review/approval workflows attached to individual issues:
- **Stages**: Ordered `review` and `approval` stages, each with `participants` (agents or humans, automatically excluding the original executor to prevent self-review).
- **Runtime Interception**: When the executor moves the issue to `done`, the server intercepts it -> sets `in_review`, assigns Stage 1's participant. Approving (`PATCH status: "done"` + mandatory non-blank comment) advances to the next stage; requesting changes returns to `in_progress` + original executor (resubmits return to the *same* stage).
- **Round-Cap Human Escalation**: After `maxReviewRounds` (default **3**) consecutive agent-initiated change-request rounds, the server holds the issue in `in_review` and **escalates to the responsible human** (sticky hold until the human decides; human change requests reset the counter to 0).

---

## 6. Company Portability (Export / Import)

Replaces the retired Cloud Sync with a **human-readable, Markdown-first portable bundle** (local folder, `.zip` up to 1 GiB default / 64 GiB max, or GitHub URL/shorthand):
- **Layout**: `README.md`, `COMPANY.md`, `agents/<slug>/AGENTS.md`, `projects/<slug>/PROJECT.md`, `skills/<slug>/SKILL.md`, `tasks/<slug>/TASK.md` (+ `documents/*.md`), `images/`, content-addressed `blobs/`, and `.paperclip.yaml`.
- **Secret Scrubbing by Omission**: Exports declare required env var **names** only — secret values, internal DB IDs, approvals, cost history, and activity logs never leave. New Ed25519 agent identities are generated on import.
- **Chunked Resumable Upload & Safe Import**: Large zips upload in resumable hashed chunks; dry-run preview shows `create | rename | skip | replace` collisions (safe company imports block `replace`); imported agents and routines start **paused** by default until explicitly activated.
