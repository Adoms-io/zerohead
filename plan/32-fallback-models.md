# 32. Automatic fallback models on quota or sign-out

Status: planned (drafted 2026-12-11; not built yet). Builds on `crates/engine/src/usage.rs`, `crates/engine/src/scheduler.rs`, `crates/engine/src/budgets.rs`, `crates/engine/src/openrouter.rs`, `plan/15` (OpenRouter), and `plan/29` (the Inbox). Requires the next API level (32+ when built; current `API_LEVEL` is 31 after `plan/29`), the next instance migration (`0015+`; current is `0014_composio_cli.sql`), and the next company migration (`0026+`; current is `0025_inbox_and_routine_notify.sql`).

## 1. Why

When an agent's primary harness hits a limit or loses its session today, work stops completely:

- **Subscription usage windows hold every agent on that adapter.** In `crates/engine/src/usage.rs` and `crates/engine/src/budgets.rs`, a full window (`used_pct >= 100.0`, such as Claude Code's 5-hour or 7-day window) sets `AgentHold::UsageExhausted` and blocks every agent on that adapter until `resets_at` — often hours or days away.
- **Sign-out and transient quota/overloaded errors fail runs and repeat.** When Claude Code, Codex, or Cursor gets signed out (`"not logged in"`, `"authentication required"`, `"token expired"`) or hits HTTP 429 / 529 overloaded (`"provider overloaded"`, `"rate limit"`), the run fails, is never retried, and the next wakeup hits the exact same broken primary again.
- **Owners often already have a backup connected.** Many solo founders have both Claude Code and Codex connected, or Claude Code plus Pi/OpenCode on OpenRouter (`plan/15`). They want an ordered fallback chain (for example, `Claude Code (Opus)` → `Codex` → `OpenRouter (anthropic/claude-sonnet-4-5)`) so work keeps moving automatically and returns to the primary as soon as the window resets or the cooldown expires — without ever bypassing dollar budgets or looping.

## 2. Trigger conditions — and what never triggers fallback

Fallback is strictly for **provider availability failures**, never for task errors, coding mistakes, or owner safety stops.

### Triggers (only these three)

| Trigger | How zerohead detects it | Availability window / cooldown |
|---|---|---|
| **1. Subscription usage window full** (`usage_window`) | Existing install-wide `usage_limits` latch (`crates/engine/src/usage.rs`, `used_pct >= 100.0` and `resets_at > now`), OR a run failing with an explicit usage-limit message before doing work. | Until `resets_at` (same `UNKNOWN_RESET_MS = 1 h` fallback and `MAX_HOLD_MS = 8 d` cap as `usage.rs`), or until the owner runs `usage.clear`. |
| **2. Auth / signed-out failure** (`auth_expired`) | Classifier matches known auth failures in `RunFinish.error` / stream error events (HTTP 401, `"not logged in"`, `"not authenticated"`, `"authentication required"`, `"authentication failed"`, `"unauthenticated"`, `"login required"`, `"please run /login"`, `"token expired"`, `"invalid api key"` — unifying the patterns already in `crates/runner/src/cursor_stream.rs` and `crates/runner/src/harness.rs`). | Install-wide cooldown on `(adapter, auth_scope)` for **1 hour** (cleared immediately on `harness.connect`, `openrouter.set_key`, `openrouter.test_key` success, or manual `fallback.clear_cooldown`). Also creates one deduplicated Inbox item telling the owner to sign in again (§6). |
| **3. Transient provider quota / overloaded** (`quota_overloaded`) | Classifier matches HTTP 429 / 529 / capacity / quota errors (`"429"`, `"529"`, `"too many requests"`, `"rate limit"`, `"overloaded"`, `"provider overloaded"`, `"quota exceeded"`, `"insufficient_quota"`, `"capacity"` — e.g. `pi_stream.rs` `"529 overloaded"`, `codex_stream.rs` `"overloaded"`, `cursor_stream.rs` `"The model is overloaded"`). | Install-wide cooldown on `(adapter, model_key)` for **15 minutes** (or a parsed `Retry-After` capped at 1 hour; cleared immediately by `fallback.clear_cooldown`). |

### Explicitly NEVER triggers fallback

- **Tool errors or coding failures:** test failures, compiler errors, non-zero shell exit codes, MCP tool refusals, connector errors, missing project folders, or generic non-zero CLI exit codes without a recognized auth/quota/overload signature.
- **Bad instructions, invalid config, or prompt refusals:** `RunnerError::InvalidConfig`, `RunnerError::InvalidPrompt`, or model safety refusals.
- **Budget stops (`BudgetReached`, `BudgetReserved`, `SpendFault`):** Hard spending limits apply to the agent, team, and company regardless of which model runs. Budget checks always run **before** fallback resolution and never trigger fallback.
- **Hourly run limit (`limited_until` / `runs_per_hour`):** Runaway protection limits the agent, not one provider.
- **Cancelled runs (`RunStatus::Cancelled`):** Owner stopped, paused, or archived the agent.
- **Timed-out runs (`RunStatus::TimedOut`):** The run already consumed its timeout budget and may have partial side effects.
- **Primary harness deliberately disconnected by the owner (or primary OpenRouter key removed):** Disconnecting a harness in Settings is an explicit owner stop (`plan/05` §5); zerohead will not silently route around an intentional disconnect onto another provider. (By contrast, if a *fallback* entry in the chain points to a disconnected harness or lacks an OpenRouter key, that fallback entry is skipped and the next entry is considered.)

### Pre-start vs mid-run failover (side-effect safety)

Fallback happens at two points, with a strict guard against duplicating side effects:

1. **Pre-start selection (common case, zero wasted runs):** In `scheduler::plan_wakeups`, before claiming a run, the engine walks `[primary, fallback_1, ..., fallback_N]`. It skips any target whose adapter has an active `usage_hold`, an active `adapter_cooldown`, a disconnected harness (for fallback entries only), or a missing OpenRouter key (for fallback entries only). The first available target is claimed and launched directly — no failed primary run is created.
2. **Post-failure handoff within the same wakeup (early failure only):** If the selected target starts and immediately fails with one of the three trigger reasons **before any tool call succeeded** (zero `ToolResult { ok: true, .. }` events observed on that run), the engine:
   - records the install-wide cooldown (or usage window),
   - marks that target index as attempted on the wakeup,
   - if an untried, available fallback remains in the chain, re-queues the wakeup once for the next untried target (still under `runs_per_hour` and budget checks).
   - **If one or more tool calls already succeeded during the run** (files may have been edited, shell commands or outside connectors run), zerohead does **not** automatically re-run the prompt on a fallback in the same wakeup: it records the cooldown (so the *next* wakeup automatically uses the fallback) and ends the run cleanly as failed so partial work is never blindly duplicated.

## 3. Fallback chain configuration

### Data shape (`FallbackTarget`)

```rust
pub struct FallbackTarget {
    pub adapter: AdapterKind,
    /// Model slug (`claude-sonnet-4-6`, `o3`, `anthropic/claude-sonnet-4-5`, `openrouter/anthropic/...`).
    /// `None` uses the adapter's default model.
    pub model: Option<String>,
    /// Optional provider (used by Pi, e.g. `"openrouter"`; inferred when `model` starts with `"openrouter/"`).
    pub provider: Option<String>,
    /// Optional reasoning/thinking effort (`low`, `medium`, `high`, `xhigh`, `max`, `off`, `minimal`).
    /// Mapped to Pi's `thinking` today and to native effort flags where an adapter supports them.
    pub effort: Option<String>,
}
```

### Where chains are configured

1. **Per agent (`agents` table):**
   - `fallback_chain`: ordered JSON list of `FallbackTarget` (default `[]`, max **5** entries).
   - `fallback_mode`: `Option<FallbackMode>`:
     - `None` / `inherit` (default): use `fallback_chain` if non-empty, otherwise inherit the company's default fallback chain.
     - `custom`: use only this agent's `fallback_chain`.
     - `off`: never fall back for this agent, even when the company has a default chain.
2. **Company-wide default (`company_settings` table):**
   - `default_fallback_chain`: ordered JSON list of `FallbackTarget` (default `[]`, max **5** entries), edited via `companies.update_settings` (under Settings → Fallbacks). Applies to every agent whose `fallback_mode` is unset/`inherit` and whose own chain is empty.

### Validation rules (checked on save, re-checked at run time)

- **Harness adapters only:** Only `claude_code`, `codex`, `opencode`, `cursor`, and `pi` are valid fallback targets (`http` and `process` are custom services/scripts, not interchangeable LLM harnesses).
- **Connected harness required on save:** Matches `plan/16` §7 ("the app creates agents only for a connected tool"). Saving a fallback target for a disconnected harness is refused (`invalid`).
- **OpenRouter validation:** If `engine::openrouter::uses_openrouter(target.adapter, &target_config)` is true, the model slug must pass `openrouter::slug_problem`. If the install OpenRouter key is not set yet, saving is allowed with a quiet inline notice (matching `plan/15` §5), and that fallback target is skipped at run time until a key is added.
- **Adapter config & effort validation:** Each target is normalized into a clean `adapter_config` object and validated through `crates/engine/src/agent_config.rs` (`prepare` / `check_strings`). Unsupported `effort` values for a given adapter are rejected cleanly with plain words at save time (e.g., Pi validates against `THINKING_LEVELS`; adapters without a native effort flag reject non-empty `effort` until supported).
- **No duplicates or self-fallback:** A chain cannot repeat `(adapter, provider, model)` and cannot duplicate the agent's primary `(adapter, provider, model)`. (When an agent inherits a company default whose entry matches the agent's own primary, that matching entry is skipped silently at run time rather than failing.)
- **Clean per-adapter config isolation:** When running on a fallback target with a *different* adapter than the primary (e.g., Claude Code → Codex or Pi/OpenRouter), the engine builds `RunSpec.config` strictly from the fallback target's `{model, provider, effort}` plus the connected harness binary and install OpenRouter key (if applicable). It **never** copies primary-adapter-specific keys (`permission_mode`, `disallowed_tools`, `sandbox`, etc.) onto a different adapter. UI and docs note plainly that Claude-Code-only `disallowed_tools` do not carry over to Codex or Pi.

### Automatic return to primary

There is no sticky "switched" flag. On **every** new wakeup, `plan_wakeups` starts at index `0` (primary):
- The moment `usage_hold(primary.adapter, now)` clears (reset time passed or owner clicked Clear in Spending) AND no active `adapter_cooldown` covers the primary (cooldown expired, harness reconnected, OpenRouter key re-verified, or owner clicked **Try primary now**), the next run automatically uses the primary again.

## 4. Cost and safety invariants

1. **Hard budgets always apply — never bypassed by fallback.**
   - `start_check(db, &agent.id, now)` checks company, team, and agent budgets **before** starting any primary or fallback run. A `BudgetReached`, `BudgetReserved`, or `SpendFault` hold stops the agent cold and never triggers fallback.
2. **Subscription → paid API warning (required before enabling paid fallback).**
   - A subscription harness (Claude Code, Codex, Cursor) uses subscription windows; falling back to OpenRouter (Pi/OpenCode) or an API-key-billed model spends real dollars per token.
   - Whenever the owner adds a metered/OpenRouter fallback to an agent on a subscription primary, or to the company default chain, the UI displays an explicit confirmation notice:
     - *"If Claude Code hits its limit or signs out, runs will use OpenRouter (`anthropic/claude-sonnet-4-5`), which charges your OpenRouter balance. Your monthly budgets in zerohead still apply."*
     - If neither the company nor the agent has a hard-stop monthly budget configured, the notice explicitly says so and offers a direct link to Spending to set one first.
3. **Accurate cost and usage-window attribution (two engine bugs to prevent):**
   - **`record_usage` (`crates/engine/src/budgets.rs`):** Today reads `agent.adapter` and `agent.adapter_config["model"]` when inserting `costs` rows. Must be updated to record the run's actual `effective_adapter` and `effective_model` so Spending and task costs reflect what actually ran and billed.
   - **`record_usage_window` (`crates/engine/src/usage.rs:97`):** Today loads `db.get_agent(agent_id)?.adapter`! If a Claude Code agent fell back to Codex and Codex reported a 100% usage window, attributing that window to `agent.adapter` (Claude Code) would corrupt install-wide holds. Must be updated to use the active run's `effective_adapter` (passed on `RunContext`).
4. **No fallback loops; strictly bounded attempts.**
   - A wakeup stores `attempted_fallbacks` (indices already tried, persisted on `wakeups` so restarts cannot reset it).
   - Each index `0..=N` (max 6 total: 1 primary + up to 5 fallbacks) is tried **at most once per wakeup**.
   - If **every** target is unavailable *before* launching (all on usage window / cooldown / missing key / disconnected): the wakeup stays pending, no run is created, no budget estimate is charged, and the agent gets a clear hold (`AgentHold::FallbackExhausted { earliest_retry_at, reasons }`) showing the earliest time any target will recover.
   - If every tried target fails during the wakeup: the final run ends as `failed`, the wakeup is marked `done` (never retried automatically), and an Inbox item surfaces the failure.
5. **Hourly run limit (`runs_per_hour`) still holds.**
   - Pre-start skips spawn 0 runs and consume 0 hourly slots. Each actual spawned fallback attempt counts as a run toward `runs_per_hour`, preventing any runaway burst.

## 5. Store migrations and engine wiring

### Instance migration (next instance migration, e.g. `0015_fallback_cooldowns.sql`)

Cooldowns live in `instance.sqlite` alongside `harness_connections`, `usage_windows`, and `openrouter_config`, because harness auth and provider rate limits are install-wide across all companies:

```sql
CREATE TABLE adapter_cooldowns (
    adapter    TEXT    NOT NULL,
    model_key  TEXT    NOT NULL, -- '' for adapter-wide (auth_expired), or normalized model slug (quota_overloaded)
    reason     TEXT    NOT NULL CHECK (reason IN ('auth_expired', 'quota_overloaded')),
    detail     TEXT    NOT NULL DEFAULT '',
    until_at   INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (adapter, model_key)
);
```

### Company migration (next company migration, e.g. `0026` or `0027_fallback_models.sql`)

```sql
ALTER TABLE agents ADD COLUMN fallback_chain TEXT NOT NULL DEFAULT '[]';
ALTER TABLE agents ADD COLUMN fallback_mode  TEXT CHECK (fallback_mode IN ('inherit', 'custom', 'off'));

ALTER TABLE company_settings ADD COLUMN default_fallback_chain TEXT NOT NULL DEFAULT '[]';

ALTER TABLE runs ADD COLUMN effective_adapter TEXT;
ALTER TABLE runs ADD COLUMN effective_model   TEXT;
ALTER TABLE runs ADD COLUMN fallback_reason   TEXT CHECK (fallback_reason IN ('usage_window', 'auth_expired', 'quota_overloaded'));
ALTER TABLE runs ADD COLUMN fallback_index    INTEGER;

ALTER TABLE wakeups ADD COLUMN attempted_fallbacks TEXT NOT NULL DEFAULT '[]';
```

### Engine wiring (`crates/engine/src/`)

- **New module `crates/engine/src/fallback.rs`:**
  - `classify_failure(adapter, error, observed_usage_full) -> Option<FallbackReason>` — pure, unit-tested against fixtures from Claude Code, Codex, Cursor, Pi, and OpenCode.
  - `resolve_target(store, db, agent, attempted, now) -> Resolution` (`Use(ResolvedTarget)` | `HoldUntil(i64)` | `PrimaryBlocked`), checking usage windows, `adapter_cooldowns`, harness connection, and OpenRouter key for each candidate in order.
  - `set_cooldown` / `clear_cooldown` / `clear_auth_cooldown_for_adapter` (called automatically when `harness.connect`, `openrouter.set_key`, or `openrouter.test_key` succeeds).
- **`crates/engine/src/budgets.rs` (`apply_holds`):**
  - When `usage_hold(agent.adapter, now)` is active, check whether the agent has an available fallback target. If yes, do **not** put `AgentHold::UsageExhausted` on the agent (so `plan_wakeups` does not skip it and the sidebar does not claim it is paused!). Instead, surface `Agent.active_fallback` (read-only status computed in `apply_holds` or `agents.list`) so the UI shows it is running on a backup. If no fallback is available, apply `AgentHold::UsageExhausted` (when no chain is configured) or `AgentHold::FallbackExhausted` (when a chain is configured and every target is down/full).
- **`crates/engine/src/scheduler.rs`:**
  - `Planned` and `RunContext` carry `effective_adapter`, `effective_model`, `effective_config`, `fallback_reason`, `fallback_index`, and `had_successful_tool: AtomicBool`.
  - `claim_wakeup` records the chosen `effective_adapter`, `effective_model`, `fallback_reason`, `fallback_index` on the `runs` row and appends `target_index` to `wakeups.attempted_fallbacks`.
  - `start_adapter` uses `effective_adapter` and `effective_config` (and checks `openrouter_key_for` against `(effective_adapter, effective_config)`, not `agent.adapter`!).
  - `pump_events` passes `effective_adapter` to `record_usage_window` and `(effective_adapter, effective_model)` to `record_usage`, and flips `had_successful_tool` on any `RunEvent::ToolResult { ok: true, .. }`.
  - `finish` inspects failed runs via `classify_failure`: records the install-wide cooldown, logs `adapter.cooldown_set` + `run.fallback_selected` in Activity, creates the deduplicated `adapter_auth:<adapter>` Inbox item on `auth_expired`, and — **only** when `!had_successful_tool` and another untried target exists — re-queues the wakeup cleanly for the next target.

## 6. Visibility, UI, and protocol

### Protocol (`API_LEVEL` bump)

Advances `API_LEVEL` to the next available level (`FALLBACK_MODELS_API_LEVEL`; `MIN_APP_LEVEL` stays `1`). Older clients ignore the optional fields on `Agent`, `CompanySettings`, and `Run`.

| Method / Event | Scope | Params → Result |
|---|---|---|
| `agents.update` | Company | Adds optional `fallback_chain?: FallbackTarget[]`, `fallback_mode?: "inherit" \| "custom" \| "off"` |
| `companies.update_settings` | Company | Adds optional `default_fallback_chain?: FallbackTarget[]` |
| `fallback.cooldowns` | Install | none → `{cooldowns: AdapterCooldown[]}` |
| `fallback.clear_cooldown` | Install (local only) | `{adapter, model_key?}` → `{cooldowns: AdapterCooldown[]}` ("Try primary now") |
| `fallback.changed` | Install event | `{cooldowns: AdapterCooldown[]}` (sent to all sessions when a cooldown is set or cleared) |

`Run` gains optional fields: `effective_adapter?: AdapterKind`, `effective_model?: string`, `fallback_reason?: "usage_window" | "auth_expired" | "quota_overloaded"`, `fallback_index?: number`.

### What the owner sees (Web + TUI)

- **"What happened" (`web/src/lib/whatHappened.ts` & `crates/tui/src/what_happened.rs`):**
  - At the top of any run that used a fallback, one plain sentence:
    - `"Ran on Codex instead of Claude Code because Claude Code's usage window was full."`
    - `"Ran on OpenRouter (anthropic/claude-sonnet-4-5) instead of Claude Code because Claude Code was signed out."`
    - `"Ran on Codex instead of Claude Code because Claude Code was rate-limited."`
- **Runs list & one run (`/runs`, `/runs/:id`):** Shows the actual adapter/model that ran (e.g., `Codex (fallback)`), never misattributing a fallback run to the primary adapter.
- **Agent detail page (`/agents/:id`, following `plan/16` inline-edit pattern):**
  - New **Fallback models** line under the tool/model facts: shows `"Follows company default (Codex)"`, `"Codex → OpenRouter (anthropic/claude-sonnet-4-5)"`, or `"Off"`. Pressing it edits the mode and ordered list in place (add, reorder ↑/↓, remove, pick connected harness + model + optional effort), showing the paid-API warning sheet when adding OpenRouter to a subscription primary.
  - While the primary is full or on cooldown and a fallback is covering: a quiet note `"Using fallback: Codex. Claude Code resets at 15:20."` (or `"Claude Code is on cooldown until 14:40"` with a **Try primary now** button).
- **Company Settings (`/settings`):**
  - New **Default fallback models** section: configure the company-wide ordered fallback chain, with the same paid-API/budget warning when OpenRouter is included.
  - Active cooldowns are also listed quietly on Spending → Usage (next to subscription usage windows) with **Clear** ("Try primary now"), local-only like `usage.clear`.
- **Inbox (`plan/29`) & Activity:**
  - Normal `usage_window` or transient `quota_overloaded` failover is **quiet** (no Inbox noise — fallback is doing what the owner asked) and recorded in Activity (`run.fallback_selected`).
  - `auth_expired` creates one deduplicated Inbox item (`kind: "to_read"`, cause key `adapter_auth:<adapter>`): `"Claude Code is signed out. Agents with a fallback are using their backup model; others are waiting."` Closes automatically once the harness reconnects or a run on it succeeds.
  - Exhausting every target in the chain creates the normal failed-run Inbox item (when runs failed) or surfaces on Home when all targets are held.
- **Terminal UI (`crates/tui`):**
  - Agent detail shows `Fallback` line + inline editor (`team.rs` / `team_ui.rs`) to switch mode and add/remove/reorder targets, with the same paid-API warning via `confirm.rs`.
  - Settings gets `Default fallback models` and Spending → Usage lists active cooldowns with `c` Clear (behind `confirm.rs`).

## 7. Tests

No test ever calls a live provider or real CLI.

- **Classifier & unit tests (`crates/engine/src/fallback.rs`):** Every trigger pattern (Claude Code/Codex/Cursor/Pi/OpenCode usage window, auth expired, 429/529 overloaded) triggers the right `FallbackReason`; tool errors, test failures, bad config, timeouts, cancellations, and budget stops NEVER trigger fallback.
- **Scheduler & fake-agent tests (`crates/engine/tests/`):**
  - Full `usage_window` on primary → pre-start selects fallback #1 directly (0 primary runs spawned); once clock passes `resets_at`, next wakeup automatically returns to primary.
  - `auth_expired` with 0 completed tool calls → sets 1-hour install cooldown, logs `adapter_auth` Inbox item, hands off once to fallback #1 in the same wakeup; `harness.connect` clears the cooldown immediately.
  - Mid-run 429 **after** a tool call succeeded → sets 15-minute cooldown, does NOT re-run in the same wakeup, and the next wakeup uses fallback #1.
  - Loop guard: 2 fallbacks all failing → tries primary (0), fallback 1 (1), fallback 2 (2) once each and stops cleanly as failed with wakeup marked `done` (never cycles back to 0).
  - Budget guard: company/team/agent hard-stop budget reached → blocks immediately and NEVER invokes fallback; a fallback run on OpenRouter records `costs.adapter = pi`, `costs.model = anthropic/...`, and counts toward the agent/team/company budget.
  - Usage-window attribution: Claude Code agent falling back to Codex that emits `UsageWindow` records the window against `codex`, NOT `claude_code`.
- **Store & server tests (`crates/store`, `crates/server`):** Migrations, validation (rejecting disconnected harnesses, `http`/`process`, duplicates, invalid OpenRouter slugs, invalid effort), `fallback.clear_cooldown` local-only guard, and `API_LEVEL` gating.
- **Web & TUI tests:** `whatHappened.ts` fallback sentences, agent & company fallback editors, paid-API confirmation warning, cooldown clear button, API-level gating, and Playwright E2E with `zerohead-fake-agent`.

## 8. Decisions for the owner

Each question has a recommendation.

1. **Same-wakeup handoff vs next-wakeup-only when a run fails with sign-out or 429?**
   - **Recommended:** **Same-wakeup handoff only when zero tool calls succeeded** (pre-work failure — instant recovery with zero risk of repeating side effects); **next-wakeup-only** if any tool call already succeeded.
   - **Other:** Next-wakeup-only in all cases (simpler, zero extra runs per wakeup, but the first task to hit a surprise sign-out or 429 waits for the owner to poke it).
2. **Default cooldown lengths?**
   - **Recommended:** **Usage window:** until `resets_at` (existing behavior). **Sign-out (`auth_expired`):** **1 hour** (cleared early when the owner reconnects or clicks **Try primary now**). **Transient 429/overloaded (`quota_overloaded`):** **15 minutes** (or `Retry-After`, capped at 1 hour).
   - **Other:** Flat **1 hour** for both sign-out and transient quota/overloaded errors.
3. **Require a hard-stop monthly budget before enabling a paid/OpenRouter fallback on a subscription agent?**
   - **Recommended:** **Warn loudly with a confirmation sheet and one-click link to Spending**, but do not hard-block saving (some owners enforce their spending cap on the OpenRouter API key itself, as `plan/15` §3 recommends).
   - **Other:** Refuse saving an OpenRouter fallback unless the company or agent has a hard-stop monthly budget set.
4. **How many fallback targets per chain?**
   - **Recommended:** Up to **5** targets (1 primary + up to 5 fallbacks), plenty for every connected harness without encouraging long chains.
   - **Other:** Up to **3** targets.
5. **Inbox noise on failover?**
   - **Recommended:** **Only `auth_expired` (signed out) and total chain failure** create Inbox items; routine `usage_window` and transient `quota_overloaded` failovers stay quiet in "What happened" and Activity so fallback works silently as intended.
   - **Other:** Create a `to_read` Inbox item every time an agent falls back.

## 9. Milestones

1. **Core types & migrations:** `FallbackTarget`, `FallbackMode`, `FallbackReason`, `AdapterCooldown`, `AgentHold::FallbackExhausted`; instance migration (`adapter_cooldowns`) and company migration (`agents.fallback_*`, `company_settings.default_fallback_chain`, `runs.effective_*` / `fallback_*`, `wakeups.attempted_fallbacks`).
2. **Classifier, resolution & attribution fixes:** `crates/engine/src/fallback.rs`, validation in `agent_config.rs`, `record_usage` and `record_usage_window` attributed to `effective_adapter`/`effective_model`, `apply_holds` fallback awareness, unit tests.
3. **Scheduler failover & safety guards:** Pre-start target selection, early-failure same-wakeup handoff (zero-tool-call guard, `attempted_fallbacks` loop prevention), budget-before-fallback enforcement, `auth_expired` Inbox item, auto-clear on `harness.connect` / `openrouter.set_key`, fake-agent integration tests.
4. **Server RPC & API level:** `agents.update` & `companies.update_settings` fallback fields, `fallback.cooldowns`, `fallback.clear_cooldown` (local-only), `fallback.changed` event, bump `API_LEVEL` (`FALLBACK_MODELS_API_LEVEL`).
5. **Web app:** `whatHappened.ts` fallback sentences, Run/Runs actual-adapter display, Agent detail inline Fallback editor, Company Settings default fallback editor, paid-API confirmation warning, Spending cooldown clear, `hasFallbackModels` gating, unit + Playwright E2E tests.
6. **Terminal UI & docs:** TUI agent/company fallback editors, Spending cooldown clear, `what_happened.rs` fallback sentences, and site docs page + updates to Budgets and OpenRouter docs.

### What is not done by this plan

- Automatic fallback for `http` or `process` adapters.
- Automatic translation of Claude-Code-only `disallowed_tools` or adapter-specific sandbox flags onto other harnesses.
- Proactive background polling of providers to test whether auth or rate limits recovered before a cooldown expires (`PRODUCT.md` principle 4: no unsolicited background network traffic).
- Per-task model overrides or automatic quality/latency-based model routing (this plan is strictly availability failover on quota, sign-out, or transient provider overload).
