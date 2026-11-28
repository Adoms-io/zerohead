# 05 — Paperclip Runner & Adapter Layer

This document covers the entire agent execution layer: the standalone **Paperclip Runner** (`paperclip-runnerd` + PRP WebSocket protocol + Native Status Arbitration), every built-in adapter (`15+` runtimes), external adapter plugins, the sandboxed UI transcript parser contract, Agent YAML (`paperclip/v1`), persistent agent files, and Ed25519 agent cryptographic identity.

---

## 1. Paperclip Runner (Native Runtime Architecture)

Paperclip Runner replaces fragile child-process stdout scraping with a **durable, out-of-process Rust/TypeScript daemon (`paperclip-runnerd`)** communicating with the control plane over a strongly typed, language-neutral JSON-Schema protocol (**PRP v1**).

### 1.1 Wire Topology & Trust Boundary

```mermaid
sequenceDiagram
    participant Server as Control Plane (Node.js)
    participant Runner as paperclip-runnerd (Local / SSH / Sandbox)
    participant Harness as Provider Harness (Codex / Claude ACP / OpenCode / Pi / ...)

    Server->>Server: Persist runtimeMode='native', mint 1-use Bootstrap Ticket
    Server->>Runner: Spawn / Attach runnerd with Bootstrap Ticket (no broad API key)
    Runner->>Server: Dial OUT wss /api/runner/v1/connect/:runId (or Sandbox Listener :43127)
    Server->>Runner: Verify ticket binding -> Exchange for short-lived Connection Lease
    Runner->>Server: Reconnect Handshake (lastProcessedCmd, nextSeq, lastAckedSeq, unackedRange)
    Server->>Runner: Send Command + Projected Authorized Semantic Tools
    Runner->>Harness: Open / Resume Provider Session & Start Turn
    loop Streaming Execution
        Harness-->>Runner: Deltas, Tool Calls, Diffs, Plans, Subagents, Context %, Rate Limits
        Runner->>Runner: Persist PRP event to local outbox BEFORE sending
        Runner->>Server: Stream PRP events
        Server->>Runner: Ack cumulative source cursor (runner prunes acked data)
    end
    Harness->>Runner: Call paperclip_finish / paperclip_block -> paperclip.run_result.v1
    Runner->>Server: Deliver terminal result + usage receipts
    Server->>Server: Finalize workspace -> Classify Evidence -> Arbitrate Status -> CAS Commit
    alt Warm Lifecycle (local Codex / OpenCode default 5m)
        Runner->>Runner: Park warm idle runner (7m reconnect grace on server restart)
    else Per-Turn Lifecycle
        Runner->>Harness: Cleanly kill process group (incl. nohup/setsid jobs) & exit
    end
```

### 1.2 Protocol Guarantees (PRP v1)
- **Standalone Package**: `@paperclipai/paperclip-runner` builds and passes deterministic conformance fixtures across **both TypeScript and Rust** without importing server, UI, DB, or CLI code.
- **Bootstrap Tickets & Leases**:
  - One-use, short-lived bootstrap ticket bound to `(companyId, agentId, issueId, runId, runnerInstanceId, sessionId, turn, verifiedArtifactDigest)`. Raw tickets are never persisted.
  - Exchanged at WebSocket connect for a short-lived connection lease. Cancellation, timeout, supersession, or environment-lease loss immediately revokes runner authority.
  - `runnerd` **never receives a broad Paperclip API key**; actor identity and company scope come exclusively from the authenticated connection binding.
- **Durable At-Least-Once Transport**:
  - `runnerd` persists every event to disk *before* transmitting it.
  - Server acknowledges a cumulative `sourceCursor`; `runnerd` only prunes acknowledged events after validating the cursor.
  - Reconnects report `(lastProcessedCommand, nextSourceSeq, lastAckedSourceSeq, unackedRange)` so the server replays at most one pending command and accepts byte-equivalent event retries.
- **Idempotent Commands**: Reusing a `commandId` with identical canonical input returns the stored receipt (capped at 512 mutation receipts/run); reusing it with different input **fails closed**.
- **Fail-Closed Versioning**: Unknown required protocol/schema versions or discriminators reject immediately before provider execution.
- **Process Cleanup**: On turn end, `runnerd` terminates the entire process tree including `nohup`/`setsid` background processes, and supports `--oom-score-adj` + `--task-memory-cgroup` so OOMing tool commands die before the agent process.

### 1.3 Warm Idle Runners & Restart Continuity
- **Lifecycle Modes**: `Automatic` (default) | `per_turn` | `warm` (custom idle window up to 24 h).
- **Default Behavior (`v2026.1117.0+`)**: Local **Codex** and **OpenCode** (non-managed connection) stay warm for a **5-minute idle window** (cutting follow-up p50 TTFT from ~12–22 s to ~4.2–4.7 s); Claude ACPX, Grok, Pi, Cursor, and remote targets default to `per_turn` unless the environment/plugin configures warm tasks.
- **7-Minute Reconnect Grace**: If the Paperclip server restarts or redeploys, remote/warm runners continue the active turn and wait up to 7 minutes to reconnect before cleanly suspending/exiting with durable state intact.
- **Crash Recovery & Fenced Controller Ownership**:
  - Remote runners persist encrypted `native_runner_checkpoints`. On restart, the server binds the PRP listener *first*, classifies every active native run (reattach live verified via Linux boot ID + start ticks, resume dead from durable root, finalize from persisted result, or hold for operator confirmation), and rotates controller epochs before starting schedulers.
  - Restarts do **not** consume the run's failure retry budget.

### 1.4 Projected Semantic Actions & Built-In Runner Tools
Catalog presence in `@paperclipai/paperclip-runner` never grants permission. Per run, `PaperclipSemanticDispatcher` projects **only** operations that have a production binding AND pass actor/company/mode/claim checks:

| Tool | Purpose & Guardrails |
|---|---|
| `paperclip_finish` / `paperclip_block` | Authoritative way native runs report task disposition (`done`, `blocked`, `needs_review`, `yielded`). While a native run holds a task, direct `PATCH /api/issues/:id` status edits return `409 native_run_status_reported_by_finish`. Rejections stay correctable in the same turn. |
| `resolve_review` | Exclusive tool granted to a reviewer agent during an Agent Review Handoff (accepts or rejects with specific required changes). |
| `search_api` / `call_api` | Lexical OpenAPI discovery (max 10 results) + HTTP call through the real server router (URL `<= 16 KiB`, body `<= 10 MiB`, sensitive endpoints blocked). |
| `save_api_response` / `download_artifact` / `read_tool_result` | Saves large GET responses (`<= 1 GiB`, 4 GiB/run, 20 GiB/company quota) or tool outputs (`> 500 KB`) as immutable artifacts; streams UTF-8 byte ranges (`4–24,576 B`) with `nextOffsetBytes` pagination. |
| `generate_image` | Server-side OpenAI `gpt-image-2` generation (keeps API key out of agent shell, bills cost event against agent budget, `<= 20 MiB`). |
| `set_task_title` / `set_task_monitor` / `register_deliverable` | Rename task, schedule/clear a one-shot future monitor check, or declare formal deliverables (`pull_request`, files, previews). |
| `get_workspace` / `list_workspaces` / `select_workspace` / `prepare_repository` / `list_project_repositories` / `create_project` / `list_projects` | Workspace/project discovery and next-turn selection with durable idempotency. |
| `search_skills` / `load_skill` / `create_skill` / `update_skill` | Discover and read accessible company skills on demand without changing assignments; author/edit managed skills with optimistic version IDs. |
| `send_chat_message` | Proactively post task/routine results into the agent's 1:1 Agent Chat with the responsible human. |
| `request_human_input` (`paperclip.question_set.v1`) | Structured single-select, multi-select, and free-text forms translated across provider-native UIs and durable Paperclip thread interactions. |

---

## 2. Completion Contracts & Native Status Arbitration

A critical Paperclip architectural principle: **a Runner result is an untrusted claim, never a direct status write.**

```mermaid
flowchart LR
    RES["paperclip.run_result.v1 (Untrusted Model Claim)"] --> VAL["1. Schema & Terminal Validation"]
    VAL --> EVID["2. classifyNativeEvidence() (Compare claims vs DB records)"]
    EVID --> ARB["3. arbitrateNativeStatus() (Pure Function, Zero I/O)"]
    ARB --> CAS["4. commitNativeStatusDecision() (Transactional CAS on statusVersion)"]
    CAS --> EFF["5. status_decision_effects Ledger (Idempotent Wakes / Gates / Checkout Release)"]
    CAS -.->|"NativeStatusRaceError"| EVID
```

### Pipeline Mechanics
1. **Persisted Completion Contract** (`completion_contracts`): Created server-side per native task. Default authority is low-risk `agent_claim_policy` (accepts a schema-valid `done` claim when criteria are claimed satisfied and no blocking work remains — while tools, budgets, approvals, and PR deliverables keep independent hard gates). Strict contracts require `durable_evidence`.
2. **Evidence Classification** (`classifyNativeEvidence`): Checks cited run events, work products, approvals, interactions, and attachments against Postgres, scoring each reference `accepted | missing | rejected | unverifiable`.
3. **Pull Request Deliverable Verification**: For repository implementation tasks declaring `pull_request` work products or GitHub PR artifacts, **opening a PR does not satisfy Done**. Before accepting `done`, the server verifies up to 20 PRs against GitHub (10 s shared abort) using company-scoped credentials and requires **verified merge proof** (agent-edited metadata cannot spoof merge status). Unmerged PRs return corrective feedback or park on a monitor/review stage.
4. **Governance Precedence**: The pure arbiter (`arbitrateNativeStatus`) ALWAYS evaluates higher-authority conditions first:
   - Already terminal (`done`/`cancelled`) -> preserve (`terminal_status_preserved`).
   - Workspace finalization failed -> preserve + retryable finalization error.
   - Pending approval, interaction card, or execution-policy stage -> force `in_review` and bind gate.
   - Task-wide blocker -> `blocked` with resolved human/agent/board unblock owner (`canAssignTasksToHumans` enforced).
   - `yielded` / `response_wake` with no blocking work -> park cleanly as `response_wake_waiting_for_input` ("Waiting for a reply") without triggering infinite loops.
   - Incomplete claim / bare `needs_review` with no concrete attention request -> at most **one** bounded corrective continuation (`native-completion-incomplete`), then surface a visible recovery action (never spams generic "Native completion review" cards).
5. **Transactional CAS Commit & Effect Ledger**: `commitNativeStatusDecision` validates `(priorStatus, statusVersion, priorDecisionId)` in one transaction, records `status_decisions`, updates `issues`, and writes idempotent `status_decision_effects` rows. If the process crashes mid-delivery, `native-finalization-reconciler` replays pending effects from the ledger without re-asking the model or arbiter.
6. **Agent Review Handoffs**: When a review card is addressed to another agent, the status transaction saves the card AND one durable reviewer wake atomically. The reviewer runs on the child task holding the child execution lock in a narrow **review role** (context + history + docs + `resolve_review` only — no general mutation tools). Acceptance completes the child and unblocks dependents; rejection returns specific requested changes to the worker.

---

## 3. Context Window, Compaction, Rate Limits & Steering

- **Context Window Tracking**: Task Properties display `64% of 272k` (amber near auto-compaction, red at 95%), hover token/cache breakdown, and compaction count for Codex and Claude Runner agents.
- **One-Click Compact (`Compact now`)**: Board-only button (unavailable mid-run) triggers a short harness-native compaction run without altering task status, posting a `Context compacted · 230k → 38k tokens` divider in chat.
- **Provider Rate-Limit Windows**: Tracks `paperclip.provider.rate_limits.v1` windows (e.g., `5h 78% · resets 15:40`, `using credits`, `Limited until 15:40`). Exhaustion cancels queued automatic runs with `provider_limit_wait` and schedules a provider-quota monitor until reset.
- **Mid-Turn Steering Matrix**:
  - **Codex (`turn/steer`)** & **Pi (`pi/steer`, `pi/follow_up`)**: True live mid-turn steering + 5-second UI auto-steer countdown.
  - **Claude ACP, Cursor ACP, Copilot ACP, Kimi, Grok, Cursor Cloud**: No live steering (concurrent prompt cancels/replaces); composer offers **Wait** (deliver after turn) or **Interrupt** (stop turn + start fresh).

---

## 4. Built-In & External Adapter Layer

### 4.1 Core Adapter Contract (`@paperclipai/adapter-utils`)
Every adapter implements `ServerAdapterModule`:
- `type`: unique adapter identifier
- `execute(context) -> Promise<AdapterExecutionResult>`: launches or calls runtime, injects `PAPERCLIP_*` & `AGENT_HOME` & `connectionInstructions`, streams output via live sinks, captures usage/cost/session/errorFamily/clearSession
- `testEnvironment(context)`: preflight probe (binary installed, version floor, auth valid, hello probe, `retryable` flag for transient infra faults)
- `sessionCodec`: `{ deserialize, serialize, getDisplayId }`
- `models` / dynamic model discovery & `agentConfigurationDoc` (exposed via `/api/llms/agent-configuration/:type.txt`)
- Optional `listSkills` / `syncSkills` and sandboxed `ui-parser.js`

### 4.2 Shared Engine Mode (`auto` | `acp` | `cli`)
`claude_local`, `codex_local`, `gemini_local`, and `kimi_local` support an explicit `engine` selector (`auto` defaults to ACP when bidirectional process sessions exist; **never silently falls back** to CLI if a sandbox only supports one-shot exec — fails with an actionable setup error).

### 4.3 Complete Built-In Adapter Matrix

| Adapter (`adapterType`) | Transport / Invocation | Auth Mechanism | Session Persistence | Usage / Cost & Special Features |
|---|---|---|---|---|
| **`paperclip_runner`** | PRP WebSocket <-> `paperclip-runnerd` -> qualified provider drivers (`codex`, `opencode`, `acpx`, `cursor_cloud`, `claude_managed`, `aws_agentcore`, `grok_bot`, `openai_dot`, `muse`) | Server-held run credentials + AI Connections (never broad API key) | Native session identity + encrypted checkpoints + warm 5m idle | Richest UX: diffs, subagents, plans, steering, compaction, usage limits, status arbitration. Auto-selected on macOS/Linux glibc `>= 2.39` (x64/ARM64; OpenCode/Pi legacy on Linux ARM64). |
| **`claude_local`** | `claude --print - --output-format stream-json --verbose` or `claude-agent-acp` | `ANTHROPIC_API_KEY`, Bedrock/Vertex, or Claude subscription `setup-token` | Claude session ID (resumed if `cwd` matches) | Min CLI version checks; sandbox `IS_SANDBOX=1` + `CLAUDE_CODE_SHELL_PREFIX` OOM protection (`oom_score_adj=1000`); `--add-dir` symlinked skills; OpenRouter attribution headers; `stalledToolTimeoutSec=1800`. |
| **`codex_local`** | `codex exec --json -` (stdin) or `codex-acp` | Per-agent managed `CODEX_HOME` (ChatGPT login or `OPENAI_API_KEY` / `CODEX_API_KEY`) | `previous_response_id` chain | 30m `outputInactivityTimeoutMs` (resets on Linux CPU/disk/child activity); `PAPERCLIP_CODEX_PROVIDERS` managed `config.toml` block; `fastMode`; `cheap` model profile; Runner pins Codex `0.160.0` + `generate_image`. |
| **`opencode_local`** | `opencode run --format json` (or Runner `opencode serve` 1.18.34) | Provider keys via `env` / `PAPERCLIP_OPENCODE_PROVIDERS` / OpenRouter temp cred | `--session <id>` | Required `provider/model`; isolated `XDG_CONFIG_HOME`; `OPENCODE_DISABLE_PROJECT_CONFIG`; warm 5m local Runner; supports Linux->macOS ARM64 SSH native runtime. |
| **`cursor`** | `agent -p --output-format stream-json` (stdin) | Cursor CLI login or `CURSOR_API_KEY` / `CURSOR_AUTH_TOKEN` | `--resume <session>` | Supports `--mode plan\|ask`; Runner uses `paperclipai runtime setup cursor` (rejects ambient MCP/hook config; diagnostic counters only). |
| **`cursor_cloud`** | Official Cursor Cloud Agents SDK (one run per heartbeat) | `env.CURSOR_API_KEY` secret ref | Durable Cursor agent reused per repo/ref/env | Downloads Cursor artifacts as deliverables (`<= 16 MiB` each, SHA-256 verified); runs recorded `unpriced`. |
| **`gemini_local`** | `gemini --prompt ... --output-format stream-json` or `gemini --acp` | `GEMINI_API_KEY` / `GOOGLE_API_KEY` / Google login (`selectedAuthType` written to managed `settings.json`) | `--resume` (retries fresh on unknown session or max-tokens error) | Symlinks skills into `~/.gemini/skills`; `GEMINI_SANDBOX=false` in Docker. |
| **`grok_local`** | `grok --single --output-format streaming-json` | `XAI_API_KEY` (metered cost) or SuperGrok (`GROK_HOME`, unpriced) | `--resume <sessionId>` | Stages skills in `.claude/skills`; streaming reasoning; Runner on Linux x64 / macOS ARM64. |
| **`kimi_local`** | `kimi acp` (default) or `kimi -p --output-format stream-json` | `kimi login`, `config.toml`, or `KIMI_MODEL_NAME`+`KIMI_MODEL_API_KEY` (`KIMI_API_KEY` on Runner) | `-r <session_id>` from `session.resume_hint` | Pinned `@moonshot-ai/kimi-code 2.3.3`; `--skills-dir` per-run injection. |
| **`pi_local`** | `pi -p` (does NOT inherit ambient server `PAPERCLIP_*` env) | `env` keys + `PAPERCLIP_PI_PROVIDERS` (`models.json`) | `--session` under `~/.pi/paperclips/` | `stdoutLogMode: compact` deduplicates repeated full-message frames; supports live steering on Runner. |
| **`hermes_local`** | `hermes chat -q` (Python 3.10+) | Host Hermes CLI config | `--resume` (`persistSession`) | Built-in memory/tools/skills; normalizes ASCII/setext tables to GFM; reclassifies benign stderr. |
| **`hermes_gateway`** | HTTP(S) `POST /v1/runs`, SSE `/events` (poll fallback), `/stop` | `API_SERVER_KEY` + custom headers | `X-Hermes-Session-Key` (`issue\|agent\|run\|none`) | Remote already-running Hermes server; reconnect interval `2000ms`. |
| **`openclaw_gateway`** | WebSocket (`connect.challenge` -> `req connect` -> `req agent` -> `agent.wait`) | Token / `x-openclaw-token` / password + signed device keypair + `autoPairOnFirstConnect` | `sessionKeyStrategy` (`issue\|fixed\|run`) | Invite prompt onboarding flow; streams `event agent` frames. |
| **`process`** | Arbitrary host command + args in `cwd` | Host user + injected `PAPERCLIP_*` | None | Plain stdout/stderr; API/import only (hidden from standard create dropdown). |
| **`http`** | Single HTTP webhook (`POST` JSON `{runId, agentId, context, connectionInstructions}`) | Shared secret headers | None | Fire-and-forget 2xx ack; remote calls back to Paperclip API; SSRF guard blocks private IPs unless allowlisted. |

*(Note: `acpx_local` is retired — its capabilities merged into `engine: "acp"` on `claude_local`, `codex_local`, `gemini_local`, `kimi_local`.)*

### 4.4 External Adapter Plugins & Sandboxed UI Transcript Parser
- **External Adapters**: Installable from npm or local path via Adapter Manager (`POST /api/adapters/install`), exporting `createServerAdapter()` + `ui-parser.js` + optional `cli/format-event.ts`. External adapters can **override built-in types** (pausing the override snaps agents back to the built-in on the next run).
- **UI Transcript Parser Contract (`paperclip.adapterUiParser: "1.0.0"`)**: Served at `GET /api/adapters/:type/ui-parser.js` and executed in a **browser sandbox** with zero imports, zero DOM/Node APIs, pure determinism, and error tolerance (emits `assistant`, `thinking`, `user`, `tool_call`, `tool_result`, `system`, `stderr`, `stdout`).

---

## 5. Agent Lifecycle, Configuration YAML, Persistent Files & Ed25519 Identity

### 5.1 Agent Lifecycle State Machine
```mermaid
stateDiagram-v2
    [*] --> pending_approval : agent-initiated hire (if approval required)
    [*] --> preparing : direct board create
    pending_approval --> preparing : board approves hire
    pending_approval --> rejected : board rejects hire
    preparing --> verifying : environment & required plugins ready
    verifying --> ready : harness verification passes
    verifying --> verifying : retryRequired (stops after 3 generic test failures; retryable env faults excluded)
    ready --> pausing : pause / budget hard stop / env plugin swap
    pausing --> paused
    paused --> resuming : resume / raise budget
    resuming --> ready
    ready --> terminating : board-only terminate
    paused --> terminating : board-only terminate
    terminating --> cleaning_up : revoke keys & plugin cleanup
    cleaning_up --> terminated
```
- **Deletion Rule**: Agents can only be deleted *after* termination completes — and agents with any `cost_events` or `finance_events` history **cannot be purged** (`409 agent_cost_history_retained`), preserving financial audit integrity.

### 5.2 Persistent Agent Files (`AGENT_HOME`)
- Each managed agent owns a persistent directory (`AGENTS.md`, `SOUL.md`, `HEARTBEAT.md`, `TOOLS.md`, plus arbitrary notes/files) stored in `managed` (Paperclip storage) or `external` (absolute host path) mode.
- **Current Semantics (Last-Sync-Wins)**: Versioned instruction revisions are legacy/superseded. Each run gets a private writable copy (`AGENT_HOME`) initialized from a baseline manifest; on turn completion, only changed/deleted files relative to baseline sync back under an agent lock (unrelated concurrent edits survive; limits: `<= 100,000` entries, `256 MiB/file`, `2 GiB` total, entry file UTF-8 `<= 1 MiB` undeletable, symlinks/hardlinks rejected).
- **Durable S3 Mode (`PAPERCLIP_DURABLE_AGENT_FILES=true`)**: Manifest stored in Postgres `agent_file_roots`, immutable file bytes in S3, local directory acts as disposable cache (30-day object GC grace).

### 5.3 Declarative Agent Configuration YAML (`apiVersion: paperclip/v1`, `kind: Agent`)
The Agent **Advanced** tab edits the agent's entire configuration (profile, reporting line, adapter/runtime config, permissions/trust, instruction files, skill pins, tool connections/profiles/policies, channels) plus one-shot **command sections** (`apiKeys.create/revoke`, `secrets.create/rotate/approve`, `channelOperations`, `revisions.restore`) as strict YAML 1.2 (`< 8 MiB`, no anchors/aliases):
- **Omitted = unchanged**; explicit empty (`null`, `[]`, `{}`) clears; lists replace wholesale; secrets stay masked (`***REDACTED***`).
- Shows a **change plan preview** before executing ordered per-domain API saves (non-transactional across domains, keeping draft on partial save with optimistic concurrency checks).

### 5.4 Cryptographic Agent Identity (Ed25519) & Team Catalog
- **Ed25519 Identity**: Every agent receives a persistent Ed25519 keypair at creation (private PEM encrypted in DB via local secrets provider). Public key readable at `GET /api/agents/:id/identity` (`keyId: "sha256:<fingerprint>"`). Managed runs receive non-overridable `PAPERCLIP_AGENT_KEY_ID`, `PAPERCLIP_AGENT_PUBLIC_KEY`, `PAPERCLIP_AGENT_PRIVATE_KEY` (excluded from independently hosted HTTP/gateway/managed-API agents). Paperclip provides no signing API — consumers define challenge semantics.
- **Team Catalog**: Versioned starter blueprints (*Core Executive Team*, *Product-Engineering Pod*, *Product-Design*, *Content Team*) bundling agents, reporting chains, starter projects, routines, and skills with dry-run **preview -> install** (adapter-agnostic: operator picks harnesses and reporting parent at install time).
