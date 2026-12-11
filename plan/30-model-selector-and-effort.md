# 30. Model selector and effort levels (discovered from each tool)

Built 2026-12-11 (API level 32, instance migration `0015_model_catalogs.sql`).

## 1. Why

Three things make choosing how an agent thinks harder than it should be today.

- **Raw aliases in the UI.** The model menus in `web/src/lib/agentSettings.ts` (`MODELS`) show bare CLI identifiers such as `opus`, `fable`, `opusplan`, `sonnet[1m]`, `gpt-6.2-sol`, and `sonnet-4-thinking`, and the terminal UI (`crates/tui/src/team.rs`) is a plain text box with no menu at all. An owner who just wants "Claude Opus 5.5" or "GPT-6 Luna" should not have to decode internal aliases or remember which version `fable` currently points to.
- **Hardcoded lists drift from the owner's subscription.** `MODELS.codex` lists `gpt-6.2-sol` and `gpt-6.2-astra` even when the owner is signed in to a ChatGPT Free account that can only run `gpt-6-luna` and `gpt-5.6-luna`. `MODELS.cursor` lists only three strings (`auto`, `gpt-5`, `sonnet-4-thinking`) even though `cursor-agent models` knows the exact list unlocked by the owner's Cursor tier. Whenever a vendor releases or retires a model, zerohead's hardcoded array goes stale until the next zerohead release.
- **Missing and inconsistent effort controls.** Today only Pi exposes a reasoning setting (`thinking` in `crates/engine/src/agent_config.rs` and `crates/runner/src/pi.rs`). Claude Code (`--effort`), Codex (`-c model_reasoning_effort=...`), Cursor (per-effort model variants), and OpenCode (`provider/model#variant`) all support reasoning effort, yet zerohead gives the owner no way to set it—and different models inside the same harness support different effort levels (for example, Haiku 4.5 has no effort setting, Opus 4.6 has four levels, and Opus 5.5 has five).

The owner asked: *"Is there no way to get it from the SDKs based on subscription level of the user? If there is, plan for it as well."*

**Answer: yes.** For all three subscription-backed harnesses (Claude Code, Codex, and Cursor), the installed CLI/SDK protocol already returns the account's subscription-filtered model list, proper display names, and per-model effort levels—locally, in under a second, with **zero tokens spent**. OpenCode, Pi, and OpenRouter also expose zero-token model discovery mechanisms.

---

## 2. Per-harness discovery matrix

Everything below distinguishes what was **verified live** on this computer (2026-12-11, read-only, zero tokens spent), what is **documented / verified against captured fixtures** in `crates/runner/tests/fixtures/`, and what needs a **Milestone 0 live check**.

| Harness | Discovery mechanism | Status | Reflects subscription / account? | Display names? | Per-model effort levels? | Run flag for effort |
|---|---|---|---|---|---|---|
| **Claude Code** | `claude -p --input-format stream-json --output-format stream-json --verbose --no-session-persistence --permission-mode plan --strict-mcp-config --disable-slash-commands --setting-sources ""` → send one `initialize` `control_request` (the exact Claude Agent SDK `supportedModels()` wire handshake) | **Verified live** (`claude 2.1.345`) | **Yes** (`account.subscriptionType`, e.g. `Claude Max`; also `claude auth status` → `planTier`) | **Yes** (`displayName`, `resolvedModel`, `description`, `overflow`) | **Yes** (`supportsEffort`, exact `supportedEffortLevels` array per model) | `--effort <level>` |
| **Codex** | `codex app-server` (stdio JSON-RPC 2.0) → `initialize` → `initialized` → `account/read` + `model/list` (`includeHidden: false`) | **Verified live** (`codex-cli 0.177.0`) | **Yes** (on a ChatGPT `free` account, returned only Free-tier models `GPT-6-Luna` and `GPT-5.6-Luna`, plus `account.planType`) | **Yes** (`displayName`, `description`, `isDefault`) | **Yes** (`supportedReasoningEfforts` + `defaultReasoningEffort` per model) | `-c model_reasoning_effort="<level>"` |
| **Cursor** | `cursor-agent models` (plus `cursor-agent about` for `Subscription Tier`) | **Verified live** (`cursor-agent 2026.11.22`) | **Yes** (lists models enabled for the signed-in account; `about` reports tier e.g. `Premium`) | **Yes** (`<id> - <Display Name>` lines, with `(current, default)` on `auto`) | **Yes, via variant IDs** (sibling `-low`/`-medium`/`-high`/`-xhigh`/`-max` IDs folded per base model) | `--model <resolved_variant_id>` (see note below) |
| **OpenCode** | `opencode models --verbose` (plus `opencode auth list --format json` if needed) | **Fixture + docs; Milestone 0 check** | **Yes, by configured providers** (lists models for providers the owner is signed in to) | **Yes** (`name` / provider grouping in `--verbose`) | **Yes** (`reasoning` + `variants` map per model; confirm exact format in M0) | `--model <provider/model>#<effort>` |
| **Pi** | `pi --list-models` (and check `--mode rpc` in M0 for JSON output) | **Fixture + docs; Milestone 0 check** | **Catalog only** (zerohead isolates `--agent-dir` and never reads `~/.pi/agent`; auth is per-agent `env` keys or OpenRouter) | **Partial / catalog** (confirm columns & names in M0; fallback enriches names) | **Catalog-level** (Pi maps `--thinking` across `off..max`; confirm per-model flag in M0) | `--thinking <level>` (already wired) |
| **OpenRouter** *(for Pi & OpenCode)* | `GET https://openrouter.ai/api/v1/models` (check `GET /api/v1/models/user` with sealed key in M0) | **Documented REST API; Milestone 0 check** | **Optional** (`/models` is public catalog; `/models/user` filters by account provider/ZDR rules if supported) | **Yes** (`name`, e.g. `Anthropic: Claude Sonnet 5.5`, plus `context_length`) | **Yes, capability flag** (`supported_parameters` contains `"reasoning"`) | Via Pi (`--thinking`) or OpenCode (`#<effort>`) |

### Per-harness details and observed caveats

1. **Claude Code (verified live).**
   - Running `claude` in `stream-json` mode with `--setting-sources "" --strict-mcp-config --disable-slash-commands --no-session-persistence --permission-mode plan` and sending `{"type":"control_request","request_id":"init-1","request":{"subtype":"initialize"}}` took **0.72 seconds**, fired **0 user hooks** (compared to 6 hooks and 2.39s without `--setting-sources ""`), preserved the owner's `claude.ai` OAuth login (unlike `--bare`, which skips OAuth/keychain), wrote no session file, and sent no prompt.
   - The `control_response` returned `account.subscriptionType: "Claude Max"` and 14 models with exact metadata:
     - Primary models (`overflow` absent/false): `default` (resolves to `claude-opus-5-5`), `opus` (`Opus 5.5`), `fable` (`Fable 5.2`), `sonnet` (`Sonnet 5.5`), `haiku` (`Haiku 5.5`) — each with `supportedEffortLevels: ["low","medium","high","xhigh","max"]`.
     - Secondary/older models (`overflow: true`): `claude-fable-5-1`, `claude-haiku-4-5-20251001` (notice: **`supportsEffort` is absent** — effort must be hidden for it!), `claude-sonnet-5`, `claude-opus-5`, `claude-fable-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6` (only `["low","medium","high","max"]`, no `xhigh`), `claude-sonnet-4-6` (only `["low","medium","high","max"]`).
   - We prepend `"Claude "` when normalizing display names that omit the vendor prefix (e.g. `Opus 5.5` → `Claude Opus 5.5`) so names stay clear beside other harnesses, while keeping the stable `value` (`opus`, `fable`, `sonnet`, `haiku`, or explicit version ID) stored underneath.
   - On a run, `crates/runner/src/claude_code.rs` passes `--effort <level>` when `effort` is set.

2. **Codex (verified live).**
   - `codex app-server` over stdio JSON-RPC responded in under a second with `account/read` (`account.type: "chatgpt"`, `account.planType: "free"`) and `model/list` (`includeHidden: false`) returning only the models unlocked for that tier: `gpt-6-luna` (`GPT-6-Luna`, `isDefault: true`, `defaultReasoningEffort: "medium"`, efforts `low | medium | high | xhigh | max`) and `gpt-5.6-luna` (`GPT-5.6-Luna`). With `includeHidden: true`, internal/other models also showed a per-model `ultra` level (`gpt-5.6-terra`), confirming per-model effort lists vary and should be read directly from `supportedReasoningEfforts`.
   - `codex app-server` is marked `[experimental]` in `codex --help`, so our parser treats its JSON defensively and falls back cleanly if a future Codex version changes the protocol.
   - On a run, `crates/runner/src/codex.rs` passes `-c model_reasoning_effort="<level>"` on both `codex exec` and `codex exec resume` (explicitly documented in `codex exec --help` and `codex exec resume --help`).

3. **Cursor (verified live).**
   - `cursor-agent models` returned 366 lines for the signed-in `Premium` account (`<id> - <Display Name>`), because Cursor flattens every combination of base model, thinking mode, effort (`-none`, `-minimal`, `-low`, `-medium`, `-high`, `-xhigh`, `-max`), and `-fast` into separate IDs (e.g., `claude-opus-5-5-low` through `claude-opus-5-5-max`).
   - **Critical caveat:** `cursor-agent --help` mentions bracket overrides (`--model 'claude-opus-4-8[context=1m,effort=high,fast=false]'`), but in Cursor's CLI that syntax is a known doc mismatch that only works in `.cursor/agents/` frontmatter, not on the CLI `--model` flag. Passing the exact ID printed by `cursor-agent models` is what works.
   - **How zerohead keeps Cursor's menu clean:** when parsing `cursor-agent models`, zerohead folds sibling effort-suffixed IDs (`-none`, `-minimal`, `-low`, `-medium`, `-high`, `-xhigh`, `-max`) that share the same base slug (keeping `-fast` and `-thinking` families distinct, e.g. `Claude Opus 5.5 1M` and `Claude Opus 5.5 1M Fast`) into one `ModelOption` whose `effort_model_ids` map records the exact Cursor CLI ID for each effort level. When the agent runs, `crates/runner/src/cursor.rs` looks up `(model, effort)` → exact Cursor ID (or uses `model` directly if the owner saved a concrete ID). That shrinks ~360 raw lines into a clean, searchable ~40–60 model list with a proper Effort dropdown.

4. **OpenCode (fixture + docs; confirm in Milestone 0).**
   - `crates/runner/tests/fixtures/opencode/help/help.txt` confirms `opencode models`, and `run-help.txt` confirms `--model, -m string` takes `provider/model#variant` (no separate `--variant` flag in v2).
   - Milestone 0 will install `opencode` in a temporary home, capture `opencode models --help` and `opencode models --verbose` output as fixtures under `crates/runner/tests/fixtures/opencode/`, and confirm how provider/model names and `#variant` effort names are formatted.

5. **Pi (fixture + docs; confirm in Milestone 0).**
   - `crates/runner/tests/fixtures/pi/help/help.txt` (Pi 1.7.0) confirms `--list-models [search]` and `--thinking <level>` (`off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`).
   - Because zerohead runs Pi in an isolated `--agent-dir` (`crates/runner/src/pi.rs`), discovery runs `pi --list-models` with `--agent-dir <empty tempdir>` and `PI_CODING_AGENT_DIR` removed so zerohead still never touches the owner's `~/.pi/agent`. Milestone 0 will capture `pi --list-models` output (and check whether `--mode rpc` offers a JSON model list) as fixtures.

6. **OpenRouter (documented REST API; confirm in Milestone 0).**
   - Fits directly into `crates/connectors/src/openrouter.rs` alongside `check_key`.
   - `GET https://openrouter.ai/api/v1/models` returns `{ data: [{ id, name, context_length, pricing, supported_parameters }] }`. Models whose `supported_parameters` include `"reasoning"` expose reasoning effort options; others do not.
   - Milestone 0 will verify whether `GET /api/v1/models/user` (with the sealed key when set) works cleanly and should be preferred when a key is present, falling back to `/api/v1/models`.

---

## 3. Data model and protocol

### 3.1 Core types (`crates/core/src/harness.rs`, exported via `ts-rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EffortLevel {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelSource {
    /// Read from the installed CLI/SDK or OpenRouter API.
    Discovered,
    /// Built-in curated catalog used when the CLI/API has not been queried or could not be reached.
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModelOption {
    /// Stable ID saved in `adapter_config.model` (e.g. "opus", "gpt-6-luna", "anthropic/claude-sonnet-5.5").
    pub id: String,
    /// Human-readable name shown in Web and TUI (e.g. "Claude Opus 5.5", "GPT-6 Luna").
    pub label: String,
    /// Underlying version when `id` is an alias (e.g. "claude-opus-5-5" for "opus").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Valid effort levels for this model, in ascending order. Empty means no effort control.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_levels: Vec<EffortLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<EffortLevel>,
    /// Used when effort maps to a distinct CLI model ID (Cursor). Stored in catalog only;
    /// `adapter_config` still stores the clean `(model, effort)` pair (or a resolved ID if typed manually).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub effort_model_ids: BTreeMap<EffortLevel, String>,
    /// True when this is the harness's own default model.
    #[serde(default)]
    pub is_default: bool,
    /// Older / overflow models shown below a divider or behind "Show older models".
    #[serde(default)]
    pub secondary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_note: Option<String>,
    pub source: ModelSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessModels {
    pub harness: AdapterKind,
    pub source: ModelSource,
    /// Plain-English tier label only, e.g. "Claude Max", "ChatGPT Free", "Cursor Premium".
    /// Never an email address, org ID, or token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<i64>,
    pub models: Vec<ModelOption>,
    /// Non-fatal reason discovery fell back to cache or built-in list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}
```

### 3.2 Caching in `instance.sqlite`

One new instance migration (`crates/store/migrations/instance/0015_model_catalogs.sql`):

- Table `model_catalogs`:
  - `catalog_key TEXT PRIMARY KEY` (`"claude_code"`, `"codex"`, `"cursor"`, `"opencode"`, `"pi"`, `"openrouter"`)
  - `source TEXT NOT NULL` (`"discovered"` | `"fallback"`)
  - `account_note TEXT`
  - `cli_version TEXT`
  - `models_json TEXT NOT NULL`
  - `fetched_at INTEGER NOT NULL`
  - `problem TEXT`

When to refresh:
- **On `harness.connect`**: runs model discovery right after recording the connection (bounded by the 8s timeout; if discovery fails, Connect still succeeds and keeps the fallback catalog with `problem` noted).
- **On `harness.check`**: if the harness is connected and signed in, refreshes the model catalog alongside the check.
- **On `openrouter.set_key`**: kicks off an async OpenRouter catalog refresh.
- **Daily background task**: once every 24 hours while `zerohead serve` is running, refreshes connected harnesses (and OpenRouter if a key is set) with jitter, skipping if an update hold is active.
- **On demand**: via `harness.models { harness, refresh: true }` or `openrouter.models { refresh: true }` from the UI's Refresh button. In-flight refreshes per catalog key are coalesced so repeated clicks never spawn duplicate CLI processes.

### 3.3 RPCs and events (API level 32)

- **`harness.models`**: params `{ harness?: AdapterKind, refresh?: bool }` → returns `{ catalogs: Vec<HarnessModels> }`.
  - Without `refresh`, returns instantly from `model_catalogs` (falling back to the built-in curated catalog if no row exists yet).
  - With `refresh: true`, runs discovery for the requested connected harness(es), stores the result (keeping the last `discovered` models if the new probe fails, while recording `problem`), and broadcasts `harness.models_updated`.
  - Allowed from both local and remote (Connect) sessions: discovery is read-only and spends zero tokens.
- **`openrouter.models`**: params `{ refresh?: bool }` → returns `{ source: ModelSource, fetched_at?: i64, models: Vec<ModelOption>, problem?: String }`.
- **Event `harness.models_updated`**: `{ harness: AdapterKind }` (and `openrouter.models_updated`) so open web/TUI sessions update pickers live.

### 3.4 Unified `effort` in `adapter_config`

In `crates/engine/src/agent_config.rs` and `crates/runner/src/`:
- Add optional `effort` (`Ty::OneOf(&["off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"])`) to `claude_code`, `codex`, `cursor`, `opencode`, and `pi`.
- **Backwards compatibility for Pi's `thinking`:**
  - Existing Pi agents saved with `adapter_config.thinking` continue to work unchanged.
  - `crates/runner/src/pi.rs` reads `config.effort.or(config.thinking)` and passes `--thinking <level>`.
  - `agent_config::prepare` for Pi accepts either `effort` or `thinking`; when `effort` is sent, it stores `effort` and drops any legacy `thinking` key so the config stays single-source. Older clients below API level 32 that still send `thinking` keep working without error.
- **Per-adapter run execution:**
  - `claude_code`: `--effort <effort>`
  - `codex`: `-c model_reasoning_effort="<effort>"` (on both `exec` and `exec resume`)
  - `cursor`: if `effort` is set, resolve `(model, effort)` through the harness's cached `effort_model_ids` map in `Engine` before constructing `RunSpec` (or pass the resolved ID in `adapter_config` for the run) so `cursor-agent --model` always gets a valid CLI ID. If the owner typed a custom concrete Cursor model ID without a mapping, pass `model` as-is and ignore/omit unsupported effort rather than emitting broken bracket syntax.
  - `opencode`: when `effort` is set and `model` is set without `#`, pass `--model <model>#<effort>`. (If `model` is unset, confirm in Milestone 0 whether OpenCode accepts a standalone variant flag or requires a model; if it requires a model, validate that in `agent_config.rs` just like Pi's `provider` requires `model`.)
  - `pi`: `--thinking <effort>` (falling back to legacy `thinking`).
- **Validation rule (`agent_config.rs`):** `agent_config::prepare` validates `effort` against the global `EffortLevel` enum (not the live cache), so saving an agent while offline or with a custom "Other model…" never fails unexpectedly. Per-model level filtering is enforced in the UI and checked softly at save time when catalog data is present.

---

## 4. UI and UX (Web + TUI)

### 4.1 Proper human names everywhere

- **Never show raw aliases in pickers or at-rest lines when a label is known.**
  - Examples: `Claude Opus 5.5` (stores `opus`), `Claude Fable 5.2` (stores `fable`), `Claude Sonnet 5.5` (stores `sonnet`), `GPT-6 Luna` (stores `gpt-6-luna`), `Anthropic: Claude Sonnet 5.5` (stores `anthropic/claude-sonnet-5.5`).
  - Default item shows what the tool's default actually resolves to when discovered: e.g. `Default (Claude Opus 5.5)` or `Default (GPT-6 Luna)`, rather than a vague `Default`.
  - Under the picker (subtle caption, not inside the option label): show the subscription source when discovered (`"From your Claude Max plan · Updated 2h ago"` + a quiet **Refresh** action), or `"Using built-in list — Refresh to check your account"` when on fallback.
- **Large catalogs stay calm.**
  - For short lists (Claude Code primary models, Codex): a clean menu with a divider or toggle for `secondary` (older) models (`Show older models`).
  - For large lists (Cursor's ~50 base models, OpenCode's multi-provider list, OpenRouter's hundreds of models): a searchable picker (combobox/popover with instant client-side filter by name or vendor) instead of an unreadable 400-option native `<select>`.
- **New Agent steps (`NewAgentDialog.tsx`)**:
  - When the owner picks a connected tool on Step 2 ("Which tool runs it?"), keep the step fast: default model works with zero extra clicks, and for the OpenRouter card replace the bare text input (`anthropic/claude-sonnet-4-5`) with the same searchable OpenRouter model picker (with `"Other model…"` escape hatch).

### 4.2 Dynamic Effort selector

- One consistent field label across every harness: **Effort** (replacing Pi's **Thinking level** in the UI; API/storage stays backwards-compatible with `thinking`).
- **Visibility rule:**
  - Shown **only** when the selected model (or, when Model is `Default`, the harness's `is_default` model) has `effort_levels.length > 0`.
  - Hidden when the selected model does not support effort (for example, `Claude Haiku 4.5` or non-reasoning OpenRouter models), unless the agent already has a saved `effort` value (in which case show it so the owner can clear it to `Default`).
- **Options:** `Default` (or `Default (Medium)` when `default_effort` is known), followed by **only** that model's `effort_levels` in human words:
  - `off` → `Off`, `minimal` → `Minimal`, `low` → `Low`, `medium` → `Medium`, `high` → `High`, `xhigh` → `Extra high`, `max` → `Max`, `ultra` → `Ultra`.
- **When switching models:** if the agent has `effort: "xhigh"` and the owner switches to `Claude Opus 4.6` (which supports up to `max`, without `xhigh`) or `Claude Haiku 4.5` (no effort), the UI resets the draft effort to `Default` and shows a one-line inline note (`"Effort reset to Default — Claude Opus 4.6 does not use Extra high."`).

### 4.3 Graceful legacy alias handling & "Other model…" escape hatch

- Existing agents with saved `opus`, `sonnet`, `haiku`, `fable`, `sonnet[1m]`, `opus[1m]`, `opusplan`, `gpt-6.2-sol`, `sonnet-4-thinking`, etc. keep working with **zero database migration**.
- Label lookup order for any saved `model` string:
  1. Match `ModelOption.id` in the harness's live/cached catalog.
  2. Match `ModelOption.resolved_id` or a value in `ModelOption.effort_model_ids` (e.g. an existing Cursor agent saved as `claude-opus-5-5-high` displays cleanly as `Claude Opus 5.5 1M` with Effort `High`).
  3. Match the built-in curated alias-to-label map (e.g. `opus` → `Claude Opus`, `sonnet[1m]` → `Claude Sonnet (1M context)`, `opusplan` → `Claude Opus (Plan) + Sonnet`, `gpt-6.2-sol` → `GPT-6.2 Sol`).
  4. Otherwise display the saved ID as-is (so custom/fine-tuned/local models always remain visible and editable).
- **"Other model…"** stays as the last option in every model picker, opening the raw text field for any unlisted or newly released model ID. When a custom model ID is chosen, the Effort picker offers the harness's union of supported effort levels (with `Default` first) so power users are never blocked.

### 4.4 Terminal UI (`crates/tui/`)

- In `crates/tui/src/team.rs` and `team_ui.rs`:
  - Upgrade the `model` field from a plain text input to a selectable list powered by `harness.models` / `openrouter.models`, showing human `label`s, with `/` or type-to-filter for long lists and an **Other model…** entry at the bottom.
  - Add the dynamic **Effort** picker right below **Model**, following the exact same visibility and per-model level rules as the web app.
- In Settings → Agent tools (`crates/tui/src/settings.rs`):
  - Show the harness's discovered tier note and model count (`"Claude Max · 14 models"`), with `r` to refresh models alongside Check.

---

## 5. Safety, privacy, and invariants

- **Zero paid tokens spent.** Discovery never sends a prompt, never starts a run, and never bills the owner's subscription or API balance. Tests enforce this against stand-in CLI scripts that fail loudly if any prompt or generation call is made.
- **No user hooks, plugins, or session clutter.** Claude Code's discovery runs with `--setting-sources "" --strict-mcp-config --disable-slash-commands --no-session-persistence --permission-mode plan`. Pi's discovery runs with a fresh empty `--agent-dir` and `PI_CODING_AGENT_DIR` unset.
- **No secret or PII leakage.**
  - `account_note` stores only the plan/tier words (`"Claude Max"`, `"ChatGPT Free"`, `"Cursor Premium"`)—never email addresses, user IDs, organization IDs, or credentials.
  - Discovery stderr/stdout is scrubbed of credential patterns (`sk-`, `uak_`, `ak_`, bearer tokens) before any `problem` string is persisted or sent to clients.
  - OpenRouter's sealed key is never logged, cached in the catalog, or sent to any client.
- **Strict timeouts and process-tree cleanup.**
  - Every CLI discovery probe runs through `crates/runner/src/harness.rs` with an **8-second** hard timeout, `platform::kill_tree` on exit or timeout, and a **512 KiB** output cap.
  - OpenRouter `GET /api/v1/models` uses a **10-second** timeout and a **4 MiB** response body cap (matching `crates/connectors/src/openrouter.rs` patterns).
- **Offline and older-version resilience.**
  - If a CLI is missing, offline, times out, exits non-zero, or returns unknown output, zerohead keeps the previous `discovered` cache if one exists, otherwise serves the built-in curated proper-name fallback catalog (`source: fallback`).
  - Creating or editing an agent is never blocked by a failed discovery probe.
- **Never wakes or retries runs.** Refreshing or reading models never creates tasks, runs, or wakeups.
- **No real network/CLI calls in automated tests.** Unit and integration tests run against captured fixtures and stand-in CLI binaries / loopback OpenRouter stand-in, matching `crates/runner/tests/fixtures/` and `crates/server/src/openrouter.rs`.

---

## 6. Milestones

0. **Live CLI & SDK verification and fixture capture (1 day).**
   - Capture sanitized fixtures of the already-verified outputs for **Claude Code** (`initialize` `control_response`), **Codex** (`app-server` `account/read` + `model/list`), and **Cursor** (`cursor-agent models` + `cursor-agent about`) under `crates/runner/tests/fixtures/`.
   - Install **OpenCode** and **Pi** in a temporary home (no mutation of the owner's real config) to capture real `opencode models --verbose` and `pi --list-models` (and check `pi --mode rpc`) outputs, and confirm OpenCode's exact `#variant` effort names and whether `#variant` requires an explicit `--model`.
   - Verify **OpenRouter** `GET /api/v1/models` (and `GET /api/v1/models/user` if available) payload size and `supported_parameters` values.
   - Smoke-test that `claude -p ... --effort low`, `codex exec -c model_reasoning_effort="low"`, and `cursor-agent --model <variant_id>` accept the exact flags planned here (with `--help` / dry checks; no unintended spend).
1. **Core types, curated fallback catalog, and runner discovery probes.**
   - Add `EffortLevel`, `ModelSource`, `ModelOption`, `HarnessModels` to `crates/core/src/harness.rs` (`ts-rs` exports).
   - Build per-harness discovery modules and parsers in `crates/runner/src/models.rs` (Claude Code `initialize`, Codex `app-server`, Cursor `models` + variant folding, OpenCode `models`, Pi `--list-models`) + OpenRouter `list_models` in `crates/connectors/src/openrouter.rs`, plus the curated proper-name fallback catalog and legacy alias label map.
   - Fixture tests for every parser, malformed-output fallback, timeout kill-tree, and secret scrubbing.
2. **Engine `effort` setting and adapter CLI flags.**
   - Add `effort` to `crates/engine/src/agent_config.rs` (keeping Pi's `thinking` backwards-compatible) and wire flags in `claude_code.rs`, `codex.rs`, `cursor.rs` (with catalog ID resolution), `opencode.rs`, and `pi.rs`.
   - Golden command-line tests in every adapter crate.
3. **Store cache, RPCs, and refresh scheduling.**
   - Instance migration `0015_model_catalogs.sql`, `harness.models` / `openrouter.models` RPCs, `harness.models_updated` event, connect/check/set_key hooks, daily refresh loop, and bump `API_LEVEL` to `32`.
   - Server integration tests with stand-in CLIs and loopback OpenRouter stand-in.
4. **Web UI.**
   - Replace hardcoded `MODELS` menus in `web/src/lib/agentSettings.ts`, `AgentLines.tsx`, and `NewAgentDialog.tsx` with `harness.models` / `openrouter.models` (gated at `MODEL_CATALOG_API_LEVEL = 32`, falling back cleanly on older computers).
   - Human names only, searchable combobox for large catalogs, subscription source note + Refresh button, dynamic **Effort** field, graceful legacy alias display, and `"Other model…"`.
   - Component tests covering discovery, fallback, effort visibility per model, model-switch effort reset, and legacy aliases.
5. **Terminal UI.**
   - Upgrade `crates/tui/src/team.rs`, `team_ui.rs`, and `settings.rs` to use `harness.models` / `openrouter.models` with filterable model picker, dynamic **Effort** picker, and `r` refresh in Settings → Agent tools.
6. **Docs.**
   - Update site docs for Agent tools, OpenRouter, and privacy (documenting that zerohead queries each connected tool locally for its available models without sending prompts, and fetches OpenRouter's public model list when OpenRouter is used).

---

## 7. Open decisions (with recommended defaults)

1. **Cursor effort folding vs flat list.**
   - *Recommendation:* Fold Cursor's sibling effort-suffixed IDs (`-low`, `-medium`, `-high`, `-xhigh`, `-max`) under one base model with a dynamic **Effort** picker (keeping `-fast` and `-thinking` families separate so nothing is hidden), and resolve back to Cursor's exact variant ID at run time. *Alternative:* show all ~360 raw Cursor rows flat in a searchable list with no separate Effort field.
2. **Claude Code `value` vs `resolvedModel` stored on save.**
   - *Recommendation:* Store Claude Code's stable alias (`opus`, `sonnet`, `fable`, `haiku`) for primary models while displaying its current `displayName` (`Claude Opus 5.5`), and store explicit version IDs (`claude-opus-4-6`) for pinned/older models. That way an agent on `Claude Opus 5.5` automatically tracks Anthropic's latest Opus release unless the owner explicitly pins an older version.
3. **Refresh cadence.**
   - *Recommendation:* Refresh automatically on harness Connect / Check, on OpenRouter key save, once every 24 hours in the background, and whenever the owner presses Refresh. Never block opening an agent's page on a live CLI probe (always render from cache immediately).
4. **Pi's `thinking` key migration.**
   - *Recommendation:* Unify the UI label as **Effort** and store `effort` for all five harnesses, while keeping `thinking` accepted and read as a fallback in `pi.rs` and `agent_config.rs` so existing Pi agents and older clients never break.
