# 38. Antigravity (`agy`) agent harness

Status: built (2026-12-11, `API_LEVEL = 37`, zero SQLite migrations). Builds on `plan/05` §5 (agent adapters, harnesses, `/mcp`, secrets), `plan/30` (zero-token model & effort discovery), and `plan/32` (automatic fallback models and cooldowns).

> **Live `agy 1.5.29` verification outcome (2026-12-11):**
> - `agy -p --output-format stream-json` exits `2` (`-p` consumes `--output-format` as its prompt). The adapter omits `-p` and runs `agy --input-format stream-json --output-format stream-json`, writing one NDJSON `{"event":"user","message":{"content":"..."}}` line to stdin before closing it.
> - `agy --settings '{"mcpServers":...}'` exits `1` (`unknown setting "mcpServers"`), and `mcp_config.json` does not expand `${VAR}` / `${env:VAR}` in HTTP `serverUrl`/`headers`. `agy` does, however, spawn `stdio` MCP servers from `~/.gemini/config/mcp_config.json` with the run's environment (`ZEROHEAD_AGENT_SESSION` and `ZEROHEAD_BIN`). Therefore zerohead registers one static, secret-free `stdio` entry (`zerohead agent mcp-stdio`) in `~/.gemini/config/mcp_config.json` (via `antigravity_config.rs`, modeled on `cursor_config.rs`), keeping the bearer token strictly inside the private `0600` `ZEROHEAD_AGENT_SESSION` file.

## 1. Why

zerohead currently supports five local agent harnesses (`claude_code`, `codex`, `cursor`, `opencode`, `pi`) plus `http` and `process`. Adding Google Antigravity (`agy`) lets owners run Antigravity agents—with Gemini 4 models (such as Gemini 4 Neon, Hydrogen, and Carbon) and any third-party models unlocked on their Antigravity account—under zerohead's existing task checkout, company memory, `/mcp` tool governance, budgets, usage windows, and fallback chains.

### Evidence baseline: what is verified vs what needs Milestone 0

Everything below separates what was **verified live** on this machine (2026-12-11, read-only `--help` / `--version` only, no prompts run, no auth/config mutated) and from local Antigravity skill docs (`antigravity_guide`, `agy-customizations`), what comes from **public Antigravity docs**, and what **needs Milestone 0 live verification** before implementation:

| Fact | Status | Source |
|---|---|---|
| Binary is `agy` (`1.5.29` at `~/.local/bin/agy`); `antigravity` on `PATH` is a Windows IDE wrapper that fails on Linux (`Could not locate 'Antigravity IDE.exe'`) | **Verified live** | `which agy antigravity`, `agy --version`, `antigravity --help` |
| Headless flags: `-p`/`--print`, `--output-format` (`text`, `json`, `stream-json`), `--input-format` (`text`, `stream-json`), `--dangerously-skip-permissions`, `--mode` (`accept-edits`, `auto`, `plan`), `--model`, `--effort` (`none\|low\|medium\|high\|xhigh\|max`), `--sandbox`, `--disable-slash-commands`, `--conversation`/`-r`/`--resume`, `--settings`, `--add-dir`, `--print-timeout` | **Verified live** | `agy --help` |
| Subcommands: `login --status` (exits `0` if signed in, `1` otherwise), `models`, `usage [--json \| --output-format text\|json\|stream-json]`, `mcp add\|remove\|list\|enable\|disable`, `acp`, `conversations`, `update` | **Verified live** | `agy --help`, `agy <subcommand> --help` |
| Config paths & MCP transport: `~/.gemini/antigravity-cli/settings.json`; `~/.gemini/config/mcp_config.json` uses `mcpServers` with Streamable HTTP `url` (legacy `2024-11-05` SSE unsupported; zerohead `/mcp` already serves `2025-06-18` and `2025-03-26`) | **Verified in offline skill docs** | `antigravity_guide/references/cli.md`, `agy-customizations/docs/mcp_servers.md` |
| Vendor installer URL: `curl -fsSL https://antigravity.google/cli/install.sh \| bash` (Unix), `irm https://antigravity.google/cli/install.ps1 \| iex` (Windows) | **Documented (web docs); verify script in M0** | `antigravity.google` docs; inspect script for `sudo` / env switches in M0 |
| Exact `agy -p --output-format stream-json` NDJSON event schema, `stdin` prompt handling, `--settings` support for `mcpServers`, `agy models` output format, `agy login --status` text, `agy usage --json` schema, and quota/auth error strings | **Needs Milestone 0 verification** | Live fixture capture in a temporary workspace/home during M0 |

---

## 2. How zerohead runs Antigravity

zerohead adds `AdapterKind::Antigravity` (`"antigravity"`), implemented in `crates/runner/src/antigravity.rs` and `crates/runner/src/antigravity_stream.rs`, running one `agy` subprocess per zerohead run through `crate::process::start`.

### 2.1 Execution command and flags

Default invocation (matching `claude_code.rs` and `cursor.rs`):

```text
agy -p --output-format stream-json --mode <mode> [--dangerously-skip-permissions] [--sandbox] [--model <model>] [--effort <effort>] [--resume <session_id>]
```

- **Target binary:** `agy` (never `antigravity`). Overridable via `adapter_config.command` or `Engine::connected_program`.
- **Headless print mode:** `-p --output-format stream-json`. Verify in M0 whether `agy -p` reads the prompt from `stdin` when no positional prompt argument is passed (like `claude -p` and `cursor-agent -p`). If `agy -p` ignores `stdin` in text mode, use `--input-format stream-json --output-format stream-json` and send one NDJSON user turn on `stdin` before closing `stdin`, keeping the prompt out of `ps` / argv and free of command-line length limits.
- **System instructions (`spec.system_append`):** `agy --help` has no `--append-system-prompt` flag, so `antigravity.rs` prepends `spec.system_append` to the prompt via `crate::codex::prompt_text(&spec)` (the same pattern used by Codex, Cursor, OpenCode, and Pi).
- **Permissions and sandbox:**
  - `mode`: `auto` (default) | `accept-edits` | `plan` (passed to `--mode`).
  - `skip_permissions`: `bool`, default `true` (passes `--dangerously-skip-permissions`), because zerohead runs are unattended and cannot answer interactive approval prompts. Confirm in M0 whether `--dangerously-skip-permissions` combines cleanly with `--mode` or supersedes it (if mutually exclusive, pass `--dangerously-skip-permissions` when `skip_permissions` is true, and `--mode <mode>` otherwise).
  - `sandbox`: `bool`, default `false` (passes `--sandbox` when true).
- **Model and effort:**
  - `model`: passed to `--model <model>`. Validated against leading `-` and control characters (same rule as `cursor::model_problem`).
  - `effort`: Antigravity's `--effort` accepts `none | low | medium | high | xhigh | max`. zerohead stores unified `EffortLevel` names and maps `off` → `"none"` when invoking `agy` (`low`, `medium`, `high`, `xhigh`, `max` pass verbatim). `minimal` and `ultra` are not offered by `agy` and are rejected by `agent_config::prepare` for `antigravity`.
- **Session resume:** When `spec.resume_session` is set, validate the ID (`!is_empty()`, `<= 128` chars, not starting with `-`, safe ID characters) and pass `--resume <session_id>`.
- **Slash commands / skills:** Evaluate in M0 whether `--disable-slash-commands` should be passed or omitted. By default, follow `claude_code.rs` (load the owner's local customizations/skills unless a conflict arises; keep `disable_slash_commands` off unless M0 shows prompt text starting with `/` breaks headless runs).
- **Working directory, environment, and process tree cleanup:**
  - `command.current_dir(&spec.cwd)`, `.envs(&config.env)`, `.envs(&spec.env)`.
  - `agent_session::add(&mut command, &spec)` injects `ZEROHEAD_AGENT_SESSION` (private `0600` JSON file in a `0700` temp dir) and `ZEROHEAD_BIN` so `zerohead agent …` works inside Antigravity runs too.
  - `process::start` enforces `spec.timeout` and `platform::kill_tree` on exit, cancellation, timeout, or drop, and removes all `PrivateFile` handles on drop.

### 2.2 Streaming parser (`crates/runner/src/antigravity_stream.rs`)

`Parser` implements `StreamParser` against NDJSON lines from `stdout`, captured as fixtures under `crates/runner/tests/fixtures/antigravity/stream/`:

- **Session ID:** Emit `RunEvent::Session { id }` once when the init/session line provides a `conversation_id` / `session_id`.
- **Assistant text:** Emit `RunEvent::Text { text }` for assistant text / `agent_response` / `text_delta` messages. If `agy` emits incremental `text_delta` chunks rather than full message blocks, either buffer per-turn/pre-tool-call in `antigravity_stream.rs` or add `"antigravity": ""` to `MERGES_TEXT` in `web/src/lib/whatHappened.ts` (and TUI `what_happened.rs`) so "What happened" joins pieces cleanly without extra spaces.
- **Tool calls & results:** Emit `RunEvent::ToolCall { name, summary }` and `RunEvent::ToolResult { name, ok, summary }` using `crate::summary::tool_input` and `one_line`. Update `summary.rs` (`tool_input`) and `web/src/lib/whatHappened.ts` (`BUILTIN_TOOLS`) for any Antigravity built-in tool names observed in M0 (e.g., `run_command`, `view_file`, `replace_file_content`, `grep_search`, `find_by_name`, `list_dir`) so "What happened" turns them into plain sentences.
- **Usage & quota windows:** Emit `RunEvent::Usage { input_tokens, output_tokens, cost_e7: None }` only when a usage payload is present (never fabricate zero usage), and `RunEvent::UsageWindow` if `stream-json` emits quota/window utilization.
- **Completion rule:** `zero_exit_succeeds()` returns `true` only when the stream saw a terminal success event (no `is_error`, no error event) and `agy` exited `0` (matching `claude_stream.rs` and `codex_stream.rs`).

---

## 3. MCP tool endpoint (`/mcp`) wiring and secret safety

Running agents reach zerohead's tools via `POST /mcp` with a per-run bearer token valid only for that run (`RunSpec.mcp`).

- **Preferred (Option A — zero global config mutation):** Pass `--settings <private_file.json>` created via `mcp_file::write_named("zerohead-agy-", None, "settings", ".json", ...)` (mode `0600` inside a `0700` temp directory on Unix, user-only ACL on Windows, deleted on drop):
  ```json
  {
    "mcpServers": {
      "zerohead": {
        "url": "http://127.0.0.1:4747/mcp",
        "headers": {
          "Authorization": "Bearer <run_token>"
        }
      }
    }
  }
  ```
  Never pass inline JSON to `--settings`, because argv is visible in process listings. Verify in Milestone 0 that `agy -p --settings <file.json>` loads `mcpServers` (or the exact key `agy`'s `settings.json` uses) and connects to Streamable HTTP `/mcp` with the `Authorization` header.
- **Fallback (Option B — if `--settings` ignores `mcpServers` in `-p` mode):**
  1. Check in M0 whether `~/.gemini/config/mcp_config.json` supports `${ZEROHEAD_MCP_TOKEN}` / `${ZEROHEAD_MCP_URL}` env-var expansion (like Cursor's `cursor_config.rs` and OpenCode's `{env:ZEROHEAD_MCP_TOKEN}`), or an isolated `--gemini-dir` / `GEMINI_CLI_HOME` that preserves keyring auth.
  2. If `agy -p` neither reads `mcpServers` from `--settings` nor expands env vars in `mcp_config.json`, run Antigravity via `agy acp --stdio --dangerously-skip-permissions` as a single-run subprocess (`session/new` accepts `mcpServers` directly over stdin JSON-RPC, keeping the bearer token off argv and off disk completely). Decision #1 in §9 records Option A as the primary path and `agy acp` / `mcp_config.json` as the M0-gated fallback.
- **Redaction:** `redact::for_run(&spec, &config.secrets)` puts the run's MCP token (and all `env` values >= 8 chars) on the redaction list for `stdout`, `stderr`, and error messages.

---

## 4. Harness lifecycle (`crates/runner/src/harness.rs`)

Add `AdapterKind::Antigravity` to `HARNESSES`:

```rust
const ANTIGRAVITY: Spec = Spec {
    label: "Antigravity",
    program: "agy",
    vendor_url: "https://antigravity.google/docs/cli/reference.md",
    install: "curl -fsSL https://antigravity.google/cli/install.sh | bash",
    sign_in: &["login", "--status"],
    install_env: &[],
    homes: &[".local/bin", ".antigravity/bin", ".gemini/bin"],
};
```

- **Locate (`harness::locate`):** Finds `agy` by owner-supplied path, on `PATH`, or in `homes` (`~/.local/bin`, etc.).
- **Check (`harness::check`):**
  - Runs `agy --version` (15s timeout, `platform::kill_tree`), capturing `1.5.29` (first non-empty line).
  - Runs `agy login --status` (5s timeout, stdin closed). `agy login --help` states: *"Check current authentication status and exit (0 if signed in, 1 otherwise)"*. In Milestone 0, capture exact stdout/stderr for signed-in and signed-out states and add its exact phrases to `read_sign_in` (so crashes or missing binaries still report `SignIn::Unknown`, preserving `harness.rs`'s existing rule that exit code alone is not sufficient unless M0 observes silent exit 0/1).
- **Install (`harness::install_plan`):**
  - On Unix, runs `bash -o pipefail -c "curl -fsSL https://antigravity.google/cli/install.sh | bash"` after showing the exact command to the owner. Inspect `install.sh` in M0 to verify it never invokes `sudo` (or confirm whether an env var disables prompts / sudo, matching `CODEX_NON_INTERACTIVE` / `CLAUDE_INSTALL_ALLOW_SUDO`).
  - On Windows, `install_plan` returns `None` (same as the other five harnesses whose scripts are `bash`; owner installs `agy` via Antigravity's documented Windows installer and presses **Connect**).
- **Connect / Disconnect:**
  - Under Option A (`--settings <private_file>`) or `agy acp`, `has_settings_entry(AdapterKind::Antigravity)` is `false` — Connect records the program path & version without mutating `~/.gemini/config/mcp_config.json`, and runs initial model discovery (`harness.models`).
  - Only if M0 forces Cursor-style `~/.gemini/config/mcp_config.json` registration would `has_settings_entry` become `true` with `antigravity_config.rs` guarding/adding/removing solely the `"zerohead"` entry.

---

## 5. Model & effort discovery (Plan 30 integration)

Fits directly into `crates/runner/src/models.rs` (`discover_antigravity`), `instance.sqlite` (`model_catalogs` row `catalog_key = "antigravity"`, no migration needed), and `harness.models` / `harness.models_updated`.

- **Zero-token discovery probe:**
  - Run `agy models` inside an empty `probe_dir` (`run_capture`, 8s timeout, 512 KiB cap, `platform::kill_tree`, no prompt sent, zero tokens spent).
  - Also test in Milestone 0 whether `agy acp --stdio` `initialize` / `session/new` (in an empty temp dir with zero prompts) returns richer structured JSON (`modelId`, `displayName`, `effortLevels` / `thought_level`, `isDefault`, `account` tier), and whether `agy usage --json` exposes plan/tier metadata. Use whichever local zero-token probe yields structured JSON with per-model effort levels, falling back to parsing `agy models` text output.
  - Scrub stderr/stdout with `scrub_secrets` and pass any plan/tier label through `sanitize_account_note` (plain tier words only—never email addresses, user IDs, or tokens).
- **Effort levels:**
  - `agy --effort` supports `none | low | medium | high | xhigh | max`. Map `"none"` ↔ `EffortLevel::Off` in `models.rs` and `antigravity.rs`.
  - Per-model `effort_levels` and `default_effort` populate the dynamic Effort picker in Web and TUI; models without reasoning controls leave `effort_levels` empty so the UI hides Effort for them.
- **Curated fallback catalog (`ModelSource::Fallback`):**
  - When `agy` has not been probed or discovery fails, serve a built-in curated proper-name list in `crates/runner/src/models.rs`, `crates/tui/src/models.rs`, and `web/src/lib/models.ts` (e.g., Gemini 4 Neon, Gemini 4 Hydrogen, Gemini 4 Carbon, using the exact stable model IDs verified by `agy models` in Milestone 0).

---

## 6. Usage, quota windows, and fallback integration (Plan 32 integration)

- **`unpriced != $0`:** Antigravity runs on the owner's Google/Antigravity account quota rather than per-token API invoices unless `stream-json` explicitly emits a USD cost. `antigravity_stream.rs` sets `cost_e7: None` whenever no explicit cost field is present (never `Some(0)`), and emits `RunEvent::Usage` only when token/usage metadata is present. Runs that end with zero `Usage` events trigger `budgets::estimate_unreported` as usual.
- **Quota & 5-hour/model windows (`agy usage --json`):**
  - Inspect `agy usage --json` (and any rate-limit lines in `agy -p --output-format stream-json`) in Milestone 0.
  - When `stream-json` reports a quota window reaching 100% (or a failure with a reset timestamp), emit `RunEvent::UsageWindow { label, used_pct, resets_at }` so `crates/engine/src/usage.rs` holds `AdapterKind::Antigravity` until `resets_at` and surfaces it on **Spending → Usage** (with **Clear**).
  - If `agy` tracks separate quota windows per model family rather than one global window, prefer model-scoped fallback cooldowns (`AdapterCooldown` keyed by `(adapter, model_key)`) on per-model quota exhaustion so other Antigravity models stay available, while using adapter-wide `UsageWindow` holds only when the entire Antigravity account is exhausted.
- **Fallback chains (`crates/engine/src/fallback.rs`):**
  - Add `AdapterKind::Antigravity` to `is_harness_adapter` and `adapter_display_name` (`"Antigravity"`).
  - Add Antigravity's verified auth-expired, quota-window, and transient 429/`RESOURCE_EXHAUSTED` strings from Milestone 0 to `classify_failure` (keeping the strict guard so coding/tool/timeout/config errors never trigger fallback).
  - Auth failures place `AdapterKind::Antigravity` on a 1-hour `AuthExpired` cooldown and create a deduplicated `adapter_auth` Inbox item (*"Antigravity is signed out — run `agy login` or check Settings → Agent tools."*).
  - Same-tool fallback (`antigravity` → `antigravity` on a different model, e.g. Gemini 4 Hydrogen → Gemini 4 Neon) inherits `mode`, `sandbox`, and `skip_permissions` via `target_config_for_agent`; cross-tool fallback uses `target_to_config`.

---

## 7. Changes by crate and surface

| Layer | Files | Change |
|---|---|---|
| **Core** | `crates/core/src/model.rs`, `crates/core/src/connect.rs` | Add `AdapterKind::Antigravity` (`"antigravity"`), update enum test, bump `API_LEVEL` (currently `34`, next available level when built, gated as `ANTIGRAVITY_API_LEVEL` in clients), regenerate `web/src/api/generated/AdapterKind.ts` via `cargo test -p zerohead-core`. |
| **Store** | — | **No SQLite migrations needed** (`agents.adapter`, `costs.adapter`, `runs.effective_adapter`, `harness_connections.harness`, `model_catalogs.catalog_key`, `adapter_cooldowns.adapter`, `usage_windows.adapter` are all `TEXT` with no `CHECK` constraint on adapter names). |
| **Runner** | `crates/runner/src/antigravity.rs`, `antigravity_stream.rs`, `lib.rs`, `harness.rs`, `models.rs`, `summary.rs` | Implement `Antigravity` adapter & `StreamParser`, register in `built(kind)` & `HARNESSES`, add `discover_antigravity` + fallback catalog, add Antigravity tool input mappings in `summary::tool_input`, add fixture & golden command-line tests (`tests/antigravity_adapter.rs`, `tests/agent_session.rs`, `tests/no_proxy.rs`). |
| **Engine** | `crates/engine/src/agent_config.rs`, `fallback.rs` | Add `ANTIGRAVITY` settings schema (`command`, `model`, `effort` in `off\|low\|medium\|high\|xhigh\|max`, `mode` in `auto\|accept-edits\|plan`, `sandbox`, `skip_permissions`), add `AdapterKind::Antigravity` to `is_harness_adapter`, `adapter_display_name`, and `classify_failure`. (`hiring.rs` and `harness.rs` already read `harness::spec`, and `openrouter.rs` already excludes non-Pi/OpenCode.) |
| **Server & CLI** | `crates/server/src/harness.rs`, `crates/cli/src/harness.rs` | Update `Harnesses::spec` unsupported-tool message and `zerohead harness` `parse_name` to accept `antigravity` / `agy`. |
| **Web** | `web/src/lib/{format,harness,agentSettings,models,limitNote,whatHappened}.ts`, `web/src/components/agent/toolIcons.tsx`, `NewAgentDialog.tsx`, `AgentLines.tsx` | Add `"antigravity"` label, `HARNESS_ADAPTERS` (gated on `ANTIGRAVITY_API_LEVEL`), `KIND_SPECS.antigravity` (`command`, `model`, `effort`, `mode`, `sandbox`, `skip_permissions`), fallback catalog, `limitNote`, icon, `BUILTIN_TOOLS` / `MERGES_TEXT` if needed, and Vitest coverage. |
| **TUI** | `crates/tui/src/{team,team_ui,models,fallback,state}.rs` | Add `AdapterKind::Antigravity` to `ADAPTERS`, `adapter_label`, `spec_for`, `ANTIGRAVITY_FIELDS`, `fallback_catalog`, `adapter_name`, and `state.rs` harness list; `Settings → Agent tools` picks it up from `harness.list`. |
| **Docs** | `site/content/docs/3.agents/6.antigravity.md`, `site/content/docs/2.using-zerohead/17.fallback-models.md`, `site/content/privacy.md` | Add Antigravity agent docs page (shifting `6.scripts-and-http.md` → `7.scripts-and-http.md` and `7.the-cli-inside-a-run.md` → `8.the-cli-inside-a-run.md`), mention Antigravity in fallback docs, and note local zero-token `agy models` / `agy login --status` checks in `privacy.md`. |

---

## 8. Milestones

0. **Live CLI verification & fixture capture (1 day, local read-only / temp home).**
   - Capture sanitized fixtures under `crates/runner/tests/fixtures/antigravity/` for:
     - `agy models` (and check whether `agy acp --stdio` `initialize` / `session/new` returns structured models, tier, and `thought_level` / effort metadata with zero tokens spent).
     - `agy login --status` (signed-in and signed-out stdout/stderr & exit codes).
     - `agy usage --json` (and `agy usage --output-format stream-json`).
     - `agy -p --output-format stream-json` from a minimal disposable run (session init, assistant `text_delta` / message, built-in tool call + result, `/mcp` tool call + result, token usage, quota/rate-limit failure, and `--resume` continuation).
   - Verify whether `agy -p` reads the prompt from `stdin` (or requires `--input-format stream-json`), whether `--settings <file.json>` loads `mcpServers` for `/mcp` without modifying `~/.gemini/config/mcp_config.json`, whether `--dangerously-skip-permissions` + `--mode` combine cleanly, and whether `https://antigravity.google/cli/install.sh` avoids `sudo` and interactive prompts.
1. **Core & Runner (`AdapterKind::Antigravity`, adapter, parser, harness, discovery).**
   - `AdapterKind::Antigravity` in `crates/core/src/model.rs` + regenerated TS types.
   - `antigravity.rs`, `antigravity_stream.rs`, `harness.rs` (`ANTIGRAVITY` spec + `read_sign_in`), `models.rs` (`discover_antigravity` + fallback catalog), `summary.rs`, and full fixture/golden-args/redaction unit tests.
2. **Engine, Server, & CLI.**
   - `agent_config.rs` (`ANTIGRAVITY`), `fallback.rs` (`is_harness_adapter`, `classify_failure`), `crates/server/src/harness.rs`, `crates/cli/src/harness.rs`, `API_LEVEL` bump, and integration tests with a stand-in `agy` binary (`zerohead-fake-agent` / script fixture).
3. **Web UI.**
   - `agentSettings.ts`, `models.ts`, `harness.ts`, `format.ts`, `limitNote.ts`, `toolIcons.tsx`, `whatHappened.ts`, `ANTIGRAVITY_API_LEVEL` gating, and Vitest tests (plus `web/src/lib/fixtures/events/antigravity-*.json` parity test).
4. **Terminal UI (`crates/tui/`).**
   - `team.rs`, `team_ui.rs`, `models.rs`, `fallback.rs`, `state.rs` + TUI unit/navigation tests.
5. **Docs.**
   - `site/content/docs/3.agents/6.antigravity.md` (with `7.scripts-and-http.md` and `8.the-cli-inside-a-run.md` renumbered), `17.fallback-models.md`, and `privacy.md`.

---

## 9. Open decisions (with recommended defaults)

1. **Per-run `/mcp` isolation: `--settings <private_file>` vs `agy acp` vs `~/.gemini/config/mcp_config.json`.**
   - *Recommendation:* Use `--settings <private_file>` with `agy -p --output-format stream-json` if Milestone 0 confirms `--settings` loads `mcpServers` (zero mutation of `~/.gemini/`, tokens never on argv, immediately deleted on drop). If `--settings` ignores `mcpServers`, prefer `agy acp --stdio` per-session `mcpServers` over mutating the user's `~/.gemini/config/mcp_config.json`, using the Cursor-style `mcp_config.json` path only if neither supports per-run HTTP headers.
2. **Default permission settings on unattended zerohead runs.**
   - *Recommendation:* Default `mode = "auto"`, `skip_permissions = true` (`--dangerously-skip-permissions`), and `sandbox = false` (matching Claude Code's `bypassPermissions`, Cursor's `--force`, and OpenCode's `auto_approve: true`), while exposing `mode` (`auto`, `accept-edits`, `plan`), `sandbox`, and `skip_permissions` inline on the agent's page so owners can tighten an agent at any time.
3. **Model & effort discovery source (`agy models` vs `agy acp`).**
   - *Recommendation:* Prefer structured JSON if `agy acp` `initialize` / `session/new` returns full model + effort + tier metadata with zero tokens spent (just like Claude Code `initialize` and Codex `app-server`); otherwise parse `agy models` directly. Never spend tokens during discovery.
4. **Model-scoped vs adapter-wide cooldowns on Antigravity quota errors.**
   - *Recommendation:* If Milestone 0 shows Antigravity enforces separate quotas per model family (e.g. Gemini vs third-party models), record model-scoped `QuotaOverloaded` cooldowns so fallback within Antigravity (`Gemini 4 Hydrogen` → `Gemini 4 Neon`) works immediately, reserving adapter-wide `UsageWindow` holds for account-wide limits.
