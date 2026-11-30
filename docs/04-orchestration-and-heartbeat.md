# 04 — Orchestration & Heartbeat Execution Engine

The reference system does **not** keep agent processes running in infinite background loops. Instead, agents execute in **finite, auditable heartbeat runs** coordinated by durable database state. This document details the complete scheduling, queuing, fairness, throttling, recovery, and watchdog architecture.

---

## 1. Finite Heartbeat Model & Wakeup Coalescing

### 1.1 Execution Lifecycle

```mermaid
flowchart LR
    TRIG["Wake Trigger (Timer / Assignment / Comment / Approval / Routine / On-Demand / Recovery)"]
    COALESCE{"Active run or queued wake for same scope?"}
    WAKE["agent_wakeup_requests (queued / coalesced)"]
    RUN_Q["heartbeat_runs (status: queued)"]
    GATE{"Claim & Admission Gates (Invokable, Budget, Daily Cap, Pause Holds, Blockers, Staleness, Slot)"}
    RUN["heartbeat_runs (status: running)"]
    TERM["Terminal Status (succeeded / failed / timed_out / cancelled / interrupted)"]
    POST["Post-Run Pipeline (Cost Accounting, Native Arbitration OR Missing-Disposition Check, Continuations)"]

    TRIG --> COALESCE
    COALESCE -->|Yes| WAKE
    COALESCE -->|No| RUN_Q
    WAKE -.->|"Merged into queued run"| RUN_Q
    RUN_Q --> GATE
    GATE -->|Deferrable wait| RUN_Q
    GATE -->|Hard refusal| TERM
    GATE -->|Admitted| RUN
    RUN --> TERM
    TERM --> POST
```

### 1.2 Wakeup Sources & Per-Agent Heartbeat Policy
| Wake Source (`invocationSource`) | Trigger Examples | Default |
|---|---|---|
| `timer` | Recurring interval tick (`intervalSec`, default 300 s) | **Opt-in (`enabled: false`)**; skips tick if `skipTimerWhenNoActionableWork: true` |
| `assignment` | Task assigned to agent, comment on assigned open task, blockers resolved, children completed | Enabled (`wakeOnAssignment: true`) |
| `on_demand` | Manual "Run now", chat message, Retry, handoff | Enabled (`wakeOnDemand: true`) |
| `automation` | Routine fire, scheduled task monitor (`monitor_due`), stranded-issue recovery, native continuation, Task Watchdog | Enabled (`wakeOnAutomation: true`) |

Per-agent `runtimeConfig.heartbeat` defaults:
- `enabled`: `false` (routines are preferred over blind polling timers)
- `intervalSec`: `300`
- `cooldownSec`: `10`
- `maxConcurrentRuns`: `20` (default per agent)
- `skipTimerWhenNoActionableWork`: `true`

> **Important Distinction:** Having `heartbeat.enabled = false` only turns off the periodic timer. The agent still wakes on assignments, comments, chats, routines, and manual triggers. **Pausing** an agent blocks *all* wake sources (messages are saved and delivered once the pause lifts).

### 1.3 Coalescing & Startup Race Protection
- If an agent already has a queued wake or active run for the same task/scope, incoming wakes increment `coalescedCount` on the pending request instead of spawning duplicate runs.
- **Startup Ordering Rule**: `reapOrphanedRuns()` MUST finish before the heartbeat timer or queue promoter starts. Otherwise, a fresh wake can coalesce into a stale `running` row left by a crashed process, bump its `updatedAt`, and trick the orphan reaper into thinking it's alive.

---

## 2. Four-Tier Fair Dispatch Queue

When an agent reaches `maxConcurrentRuns`, freed slots claim the next queued run using a deterministic, starvation-proof 4-tier priority scheduler (`queued-run-dispatch-order.ts`). The UI's `"Waiting for <agent> · N slots max · P of Q in line"` indicator computes queue position using the exact same rules.

### Dispatch Priority Tiers
| Priority | Tier | What Belongs Here |
|---|---|---|
| **1 (Highest)** | **Person** | Runs explicitly requested by a human (assignment, comment, chat message, manual Retry) **and** any non-recovery run belonging to a task tree created by a human (`createdByUserId` on self or any ancestor up to 32 levels deep — includes agent subtasks and parent resumes `issue_children_completed` so half-finished human work isn't starved by new tasks). |
| **2** | **Work** | Autonomous agent-created or routine-created work trees. |
| **3** | **Recovery** | System recovery wakes (even on a person's tree). Clean tool-loop continuations inherit task tier but still consume recovery share. |
| **4 (Lowest)** | **Old Recovery Backlog** | Older system recovery retries. |

Within any tier, ordering is: **Readiness (`in_progress` first) -> Task Priority (`critical > high > medium > low`) -> Age (oldest first)**.

### Starvation-Prevention Fairness Bounds
1. **Oldest-Run Aging Share**: Every **4th** (`OLDEST_DISPATCH_SHARE`) dispatch goes to the longest-waiting ready run that has waited at least **60 minutes** (`QUEUED_RUN_AGING_MS`), preferring person-requested runs. This bounds maximum wait time even under deep active task trees.
2. **Recovery Share**: Every **4th** (`RECOVERY_DISPATCH_SHARE`) start from lower-tier work is reserved for Recovery (held only while a direct person-asked run is ready, never blocked forever by a deep tree).
3. **Tenant Isolation**: Queues are strictly per-agent (and agents belong to one company), so priority trees never starve another agent or company.

> **Upstream Lesson to Improve in Your Clone**: The upstream reference system (`#17955`) evaluates queued-run staleness relationally (task closed/reassigned/blocked) without a maximum queue age bound or claim-attempt ceiling. Add a configurable `maxQueueAgeMs` and `maxClaimDeferrals` in your clean-room design so broken deferrable runs surface cleanly instead of lingering indefinitely.

---

## 3. Config Freshness & Session Fingerprinting

Configuration edits (agent model, instructions, project env, secrets, skills, workspace settings, environment config) **never mutate an in-flight run**. They are sampled cleanly at the next run boundary.

### Session Fingerprint (`session-fingerprint-inputs.ts`)
Before resuming a saved provider session or attaching to a warm Runner, the server computes a deterministic **effective-config fingerprint**:

| Included in Fingerprint (Changes Force Fresh Session / Process Replacement) | Excluded from Fingerprint (Safe to Keep Warm Session) |
|---|---|
| Selected model, effort/provider permission settings for active provider | Agent display name, title, icon, avatar, config revision row ID/timestamp |
| Resolved instruction bundle & connection instructions snapshot | Turn timeouts, legacy kill grace |
| Pinned skill versions (canonicalized independent of map key order) | Unselected provider's permission keys |
| Projected environment variable names + value hashes (never raw secrets in logs) | Wake scheduling (`runtimeConfig.heartbeat`) |
| Runner lifecycle policy (`per_turn` vs `warm`, warm idle window, lease reuse) | Environment row `updatedAt`, selection source, log-streaming/RPC timeout settings |
| Effective workspace policy, repository URL/ref, managed AI account identity | Generic issue/project `updatedAt` timestamps |

- **Fail-closed classification**: Any newly added or unknown config key hashes conservatively into the fingerprint so silent stale-session bugs cannot slip through.
- **Native Env Projection Limits**: Max 128 projected variable names, 64 KiB per value, 256 KiB total; ambient host secrets are never projected.

---

## 4. Durable Continuation Scheduler & Stranded-Issue Reconciliation

Because heartbeats are finite, multi-step work relies on two complementary durable mechanisms:

### 4.1 Explicit Continuations (Immediate, Zero Polling Lag)
When a native Runner run yields (`reportedWorkDisposition = yielded`) with a typed continuation (`same_agent`, `retry`, `delegated_issue`, `response_wake`, or `monitor`), the Native Status Arbiter commits an `enqueue_continuation` side effect into the effect ledger, which immediately writes an idempotent `agent_wakeup_requests` row (or schedules a future `monitorNextCheckAt` deadline).

### 4.2 Stranded-Issue Reconciliation (`reconcileStrandedAssignedIssues`)
Runs once at server startup (after orphan reaping & due-retry promotion) and on every Heartbeat Scheduler tick (`HEARTBEAT_SCHEDULER_INTERVAL_MS`, default **30,000 ms**, minimum **10,000 ms**).

**Core Liveness Invariant:**
> *Every open agent-assigned issue (`todo`, `in_progress`, or relevant `in_review`) MUST have either (a) a live execution path (`queued | running | scheduled_retry`), (b) a durable reason to wait, or (c) a visible terminal/blocking disposition.*

**Mandatory Skip Guards (Never Wake If Any Hold):**
1. Live execution path already exists.
2. Pending interaction card, approval, or active execution-policy review stage.
3. Explicit passive wait (`response_wake_waiting_for_input`) with no newer user comment.
4. Scheduled task monitor (`monitorNextCheckAt`) or provider-quota wait monitor active.
5. Task or ancestor subtree is paused (`issue_tree_holds`).
6. Prior run was explicitly cancelled by an operator Stop.
7. Assigned agent is paused, terminated, pending approval, or budget hard-stopped.
8. Rewake throttle cooldown active, or recovery budget exhausted (escalates to a **board-owned** `issue_recovery_actions` record instead of looping forever).

When none of the guards hold, the reconciler enqueues an automated wake (`wakeReason: issue_continuation_needed`, `source: issue.continuation_recovery`).

---

## 5. Retries, No-Progress Throttling & Missing-Disposition Handoff

### 5.1 Task Recovery Retry Policy
For infrastructure/transient recovery failures:
- **Backoff schedule**: Initial attempt + 5 retries at **30s, 60s, 120s, 240s, 480s** with persisted `±20%` jitter, stopping 30 minutes after the first failure (a longer provider `Retry-After` or rate-limit reset takes precedence).
- Restarts, phase changes, or periodic rescans **never replenish** the retry budget.
- Operator **Retry** (`POST /api/issues/:id/retry` with required UUID `idempotencyKey`) binds to a lineage of up to 32 failed predecessors; after exhaustion, permits one alternative attempt (local workspace with fresh session, or fresh isolated workspace attempt with `priorWorkspace` hint).
- **Provider Capacity / Limits**:
  - Native Codex `"Model at capacity"`: Automatic retry after **1 minute**, then **2 minutes**, keeping the same session/workspace.
  - Provider usage-limit exhaustion: Cancels automatic queued runs with `errorCode = provider_limit_wait` and schedules a durable recheck at the provider's reset timestamp (without burning retries or spamming cancellation toasts).

### 5.2 No-Progress Rewake Throttle (`issue-rewake-throttle.ts`)
Prevents infinite token-burning loops when an agent keeps succeeding without moving the issue forward:
- Tracks consecutive successful runs on an issue that produced **zero issue-visible progress** (status arbiter's own `issue.updated` row is excluded from counting as progress).
- After **2 consecutive no-progress runs**, continuation wakes enter an **escalating cooldown: starts at 2 minutes, caps at 30 minutes**.
- The wake intent stays durably queued (`issue_rewake_throttled`) and dispatches at the cooldown deadline — never silently dropped. Any new human comment, fresh progress, or explicit Resume immediately clears the cooldown.

### 5.3 Missing-Disposition Handoff & Comment-Required Backstop
- **Comment-Required Backstop**: Every issue-bound agent run must leave a comment. If it finishes without one, `issueCommentStatus` moves to `retry_queued` and wakes the agent once with `missing_issue_comment` (if still missing -> `retry_exhausted`).
- **Missing-Disposition Handoff**: Every successful legacy/direct run must leave a concrete outcome (`done`/`cancelled`, `in_review` with a valid reviewer path, `blocked` with blockers/unblock owner, or explicit continuation). If not, the reference system queues **exactly one** corrective wake (`finish_successful_run_handoff`). If that also fails to settle, the task moves to `blocked` with a board-owned recovery action (`Missing disposition recovery blocked`).

---

## 6. Watchdogs: Silent Active Runs vs. Scoped Task Watchdogs

The reference system separates two completely distinct watchdog systems:

### 6.1 Silent Active-Run Watchdog (Automatic, Platform-Owned)
Monitors running processes for stalled stdout/activity:
- **Suspicion threshold**: `5 minutes` of silence -> UI warning severity.
- **Critical threshold**: `15 minutes` of silence -> escalates to operator decision (`Continue` vs `Cancel`).
- **Continue re-arm**: Clicking `Continue` silences alerts for `30 minutes`.
- **Adapter & Platform Nets**: Codex runs carry a 30-minute `outputInactivityTimeoutMs` (reset on output or Linux CPU/disk/child-process activity); ACP Claude enforces `stalledToolTimeoutSec` (default 1800 s); a 1-hour platform safety net catches completely wedged legacy processes; native Runner connections silent for 90 s end and trigger recovery.

### 6.2 Task Watchdogs (Opt-In, Agent-Powered Subtree Verification)
A **Task Watchdog** is a configured agent attached to a specific parent issue (`PUT /api/issues/:issueId/watchdog { agentId, instructions }`, max 1 per issue) that verifies a **stopped task subtree** before trusting "all green":

1. **Trigger**: Fires when *every* leaf in the watched subtree (down to max **100 levels**, ignoring `originKind = 'task_watchdog'` nodes) is at rest (`done`, `cancelled`, `blocked`, `in_review`, or awaiting interaction) with no live execution path.
2. **Fingerprint Deduplication**: Computes a SHA-256 `stopFingerprint` over every stopped leaf's ID, status, blockers, pending interactions, and watchdog config. If unchanged from `lastReviewedFingerprint`, no duplicate review runs.
3. **Reusable Review Task**: Creates/reuses one review task (`originKind = 'task_watchdog'`, `originId = watchedIssueId`) and wakes the watchdog agent (`wakeReason = task_watchdog_stopped_subtree`).
4. **Server-Enforced Authority Contract** (custom instructions can *only narrow*, never expand):
   - **Allowed inside watched subtree**: Comment, create descendant follow-ups, assign/reassign subtree tasks, transition `todo / in_progress / in_review / blocked`, reopen `done / cancelled` with audit comment, manage blockers, set one-shot monitors, resolve eligible non-human-only interactions, and update its own watchdog task.
   - **Strictly Forbidden**: Any mutation outside the watched subtree or company; editing settings/budgets/secrets/agents/plugins; approving formal `approvals` rows; advancing typed execution-policy stages; cancelling live runs or force-releasing checkouts; editing its own watchdog config or creating nested watchdogs; deleting comments/docs/artifacts.
