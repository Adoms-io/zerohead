# 15: OpenRouter as a provider

Agents can run on models reached through OpenRouter using one sealed API key managed by zerohead, without pasting keys into every agent or touching any tool's own settings folder.

> **Status: Built 2026-12-07, milestones 1–5, on §9's recommendations** (Pi and OpenCode only; one key per install, the agent's own `OPENROUTER_API_KEY` wins; an OpenRouter card in the New agent steps (a chip while the small sheet of `plan/13` existed) with a free-text model; a zero price with tokens is unpriced; no attribution headers; no milestone 6). API level 13, instance migration `0012_openrouter.sql`. Decided while building: the key check's client lives in `zerohead-connectors`, and the test address is set at run time by `Server::point_openrouter_at` (feature `test-openrouter`, loopback `http://` only) rather than read from the environment in the library; `openrouter.waiting` lists agents with no pending run too (0 runs) and is empty while a key is set; removing the key deletes its row; a saved config is not checked again when the key changes; `test_key` counts as reading, but a remote session is still refused; a key is 8 to 1,024 characters; the web form and New agent sheet take the key state as a prop; notices use the neutral alert, never green or red; in the terminal UI, OpenRouter is chosen in the full agent form (More settings), not the step-by-step sheet, and its limit words show only under Use OpenRouter. Only the loopback stand-in has answered the key check; no real run against OpenRouter, Pi or OpenCode has been made.

## 1. What already works today

Two of zerohead's five harness adapters can already be pointed at OpenRouter **by hand** in **More settings** (`AgentForm`), though neither has been verified against a real CLI or OpenRouter:

- **Pi (`crates/runner/src/pi.rs`, `crates/engine/src/agent_config.rs`).**
  - **Proven by help text** (`crates/runner/tests/fixtures/pi/help/help.txt` lines 18–19, 156): Pi 1.7.0 accepts `--provider <name>` (requires `--model`), `--model <pattern>` (`provider/id` and optional `:<thinking>`), and reads `OPENROUTER_API_KEY` from the environment (`OPENROUTER_API_KEY - OpenRouter API key`).
  - **Proven by code** (`crates/runner/src/pi.rs`): the adapter passes `--provider`, `--model`, and `config.env` into a child process whose `--agent-dir` is a fresh private per-run folder holding only `mcp.json`. It never reads `~/.pi/agent/auth.json`, so Pi signs in purely through environment variables.
  - **By hand today:** choose **Pi**, set `provider` to `openrouter`, set `model` to `<vendor>/<model>` (for example `anthropic/claude-sonnet-4-5`, matching Pi's OpenRouter model ID convention — **from docs**, `https://docs.pi.dev/latest/providers.md` and `https://github.com/earendil-works/pi`), and add `OPENROUTER_API_KEY` in `env`. **Unverified against a real Pi 1.7.0 run.**
- **OpenCode (`crates/runner/src/opencode.rs`, `crates/engine/src/agent_config.rs`).**
  - **Proven by help text** (`crates/runner/tests/fixtures/opencode/help/run-help.txt` lines 15, 31): `opencode run --standalone --format json --model <provider/model#variant>`.
  - **From official docs, not run locally** (`https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/cli/providers.mdx` and `https://openrouter.ai/docs/guides/guides/opencode`): `opencode run --standalone` reads `OPENROUTER_API_KEY` from the process environment and routes `--model openrouter/<vendor>/<model>` through OpenRouter.
  - **Caveat (from official docs, `cli/providers.mdx`, recorded in `ADAPTER-NOTES.md`):** a saved OpenRouter account in `~/.local/share/opencode/opencode.db` beats `OPENROUTER_API_KEY` in the environment, and zerohead leaves `XDG_DATA_HOME` untouched so saved credentials remain reachable. **Unverified against a real OpenCode v2.4.2 run.**
- **Claude Code (`crates/runner/src/claude_code.rs`) — blocked by hand today.**
  - **From docs, unverified locally** (`https://openrouter.ai/docs/guides/guides/claude-code-integration`): OpenRouter's Anthropic-compatible endpoint uses `ANTHROPIC_BASE_URL=https://openrouter.ai/api`, `ANTHROPIC_AUTH_TOKEN=<openrouter key>`, and **`ANTHROPIC_API_KEY=""` (explicitly empty)** so Claude Code does not fall back to direct Anthropic auth.
  - **Proven by code** (`crates/engine/src/agent_config.rs` lines 414–417): `check_list` refuses an empty environment value (`the value must not be empty; remove the entry to unset it`), so `ANTHROPIC_API_KEY=""` cannot even be saved by hand. OpenRouter's docs also warn that a prior Claude Code sign-in conflicts unless `/logout` is run globally.
- **Codex (`crates/runner/src/codex.rs`) — not possible by hand today.**
  - **From docs, unverified locally** (`https://openrouter.ai/docs/guides/guides/codex`): Codex routes to OpenRouter through a custom provider block (`model_provider = "openrouter"`, `[model_providers.openrouter]` with `base_url = "https://openrouter.ai/api/v1"`, `env_key = "OPENROUTER_API_KEY"`, `wire_api = "responses"`, `supports_websockets = false`).
  - **Proven by code** (`crates/runner/src/codex.rs` line 80): free-form `args` (such as `-c model_provider=...`) are rejected.

### What is missing today (even for Pi and OpenCode)

1. **One key in one place:** the owner must paste `OPENROUTER_API_KEY` into every agent's `env` list and rotate every agent by hand when the key changes.
2. **Sealed storage and verification:** `adapter_config.env` is masked on the wire but stored unsealed in `company.sqlite`, with no check against OpenRouter (`GET /api/v1/key`) before saving.
3. **Missing-key safety and Home notice:** removing or forgetting the key lets runs start, fail against OpenRouter, and (when no usage arrives) charge budget estimates; Home has no single card telling the owner agents are waiting for a key.
4. **Creating an agent:** the New agent sheet (`NewAgentDialog.tsx`, `plan/13`) only picks a connected harness with empty `adapter_config`, so OpenRouter and a model slug cannot be chosen there.
5. **Price safety in the stream parsers:** `pi_stream.rs` currently emits `Usage` on both streaming deltas (`message_update`) and final messages (`message_end`), and both `pi_stream.rs` and `opencode_stream.rs` turn a `0` cost with non-zero tokens into `cost_e7: Some(0)` (`$0.00`) instead of unpriced `None` (§3).

## 2. Scope

Two approaches were compared:

- **(a) OpenRouter as a model source for harnesses zerohead already drives, with one sealed OpenRouter key entered once.**
- **(b) A new built-in `openrouter` adapter where zerohead calls OpenRouter's HTTP API itself.**

### Recommendation: option (a), scoped to **Pi** and **OpenCode**

**Why not (b):** OpenRouter is an LLM inference router, not an agent harness. Calling it directly from zerohead would force zerohead to build and maintain its own coding-agent loop (file read/edit/write tools, shell execution, tool-call parsing across hundreds of models, context compaction, prompt caching, and an MCP client). That breaks `PRODUCT.md` ("Agents are driven through their own command-line tools") and `plan/05` §5 ("Only a connected harness runs agents").

**Harness-by-harness assessment under option (a):**

| Harness | In scope? | Evidence & reasoning |
|---|---|---|
| **Pi** (`pi`) | **Yes (primary)** | Native `OPENROUTER_API_KEY`, `--provider openrouter --model <vendor/model>` (**proven by help text**, `tests/fixtures/pi/help/help.txt`). Runs in a private `--agent-dir` so `~/.pi/agent/auth.json` is never read or collided with. Default harness when both Pi and OpenCode are connected. |
| **OpenCode** (`opencode`) | **Yes (primary)** | Native `OPENROUTER_API_KEY` and `--model openrouter/<vendor>/<model>` in `--standalone` (**proven by help text** `run-help.txt`; **from official docs**, `cli/providers.mdx`, `openrouter.ai/docs/guides/guides/opencode`). Note: a saved OpenRouter account in `~/.local/share/opencode/opencode.db` takes precedence over the env var, which Settings and docs state plainly. |
| **Claude Code** (`claude_code`) | **No (excluded)** | Technically reachable via `ANTHROPIC_BASE_URL=https://openrouter.ai/api`, `ANTHROPIC_AUTH_TOKEN`, and `ANTHROPIC_API_KEY=""` (**from docs**, `https://openrouter.ai/docs/guides/guides/claude-code-integration`), but unwise here for three reasons: (1) OpenRouter's guide warns prior Claude sign-ins conflict unless the owner runs `/logout`, breaking their own Claude Code subscription; (2) Claude Code computes `result.total_cost_usd` **client-side** from Anthropic's hardcoded price table (**from docs**, `https://code.claude.com/docs/en/costs`), which would report wrong dollar amounts to zerohead's budgets on OpenRouter routes or non-Claude models; (3) Claude Code sends Anthropic-specific Messages API features and OpenRouter itself recommends pinning routing to Anthropic, so it is a poor fit for arbitrary OpenRouter models. |
| **Codex** (`codex`) | **No for v1 (defer)** | Technically reachable via `-c` TOML overrides (`model_provider="openrouter"`, `base_url="https://openrouter.ai/api/v1"`, `env_key="OPENROUTER_API_KEY"`, `wire_api="responses"`, `supports_websockets=false`; **from docs**, `https://openrouter.ai/docs/guides/guides/codex`), without touching `~/.codex/config.toml`. Deferred because: (1) Codex's JSONL stream **never** reports a price (`cost_e7: None`, **proven by fixtures** `tests/fixtures/codex/stream/*.jsonl`), so every OpenRouter-via-Codex run would stay unpriced against dollar budgets; (2) the adapter no longer passes `--ignore-user-config` (`ADAPTER-NOTES.md`), so a user's `~/.codex/config.toml` can collide with `model_providers.openrouter`; (3) OpenRouter's Responses API translation across non-OpenAI models is unverified here. Can be added later if the owner asks (§9 Q1). |
| **Cursor** (`cursor`) | **No** | `cursor-agent` routes through Cursor's own service and account, not an OpenRouter API key (**from docs**, `https://cursor.com/docs/cli/reference/authentication`). |

## 3. Price and budgets

### What OpenRouter reports

**From docs** (`https://openrouter.ai/docs/guides/guides/usage-accounting`): OpenRouter includes a `usage` object in API responses (automatically on current endpoints) with native token counts and `usage.cost` (a decimal USD credit charge), plus `usage.cost_details` (for Bring-Your-Own-Key requests, `usage.cost` can be `0` while upstream charges appear in `cost_details.upstream_inference_cost`).

### What reaches zerohead's stream parsers

| Harness | Stream field | How it reaches `cost_e7` | What happens when missing or `0` |
|---|---|---|---|
| **Pi** (`crates/runner/src/pi_stream.rs`) | `message_end.message.usage.cost.total` (**from docs**, `https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/json.md` & `message-types.md`, fixture `docs-example-message-update.jsonl`) | Extracted from raw JSON decimal text under `"cost"` → `"total"` via `extract_cost_total_e7` → `decimal_to_e7` (half away from zero; `$1.00 = 10_000_000` e7; negative rejected as `None` in `engine/src/budgets.rs`). | **Parser changes needed (Milestone 1):** see below. When absent or `0` with non-zero tokens, `cost_e7: None` (unpriced). |
| **OpenCode** (`crates/runner/src/opencode_stream.rs`) | `part.cost` (or top-level `cost` / `total_cost_usd`) on `step_finish` / `usage` / `result` (**assumed** — v2.4.2 `--format json` schema is unpublished, `ADAPTER-NOTES.md`; **from GitHub issues/PRs** on `anomalyco/opencode`, OpenCode passes provider-reported cost on `step_finish`, with known BYOK `cost: 0` cases) | Extracted from raw JSON decimal text via `json_number` → `decimal_to_e7` (`$1.00 = 10_000_000` e7; negative rejected as `None`). | When absent or `0` with non-zero tokens, `cost_e7: None` (unpriced). When no usage event is recognized at all, the engine charges the budget reservation as `estimated_cost_e7` (`plan/05` §7). |

### Two parser fixes required before shipping OpenRouter

Reading `crates/runner/src/pi_stream.rs` and `crates/runner/src/opencode_stream.rs` turned up two hazards that break zerohead's spending invariant (`PRODUCT.md`: *"Usage with an unknown price is never counted as free"*; `plan/05` §2: *"Unknown prices are `null`, never 0"*):

1. **Zero cost with non-zero tokens (`Some(0)` vs `None`).**
   - In `crates/runner/tests/fixtures/pi/stream/docs-example-message-update.jsonl`, Pi's example emits `"usage":{"input":100,"output":1,...,"cost":{"total":0}}`, and `pi_stream.rs` parses that as `cost_e7: Some(0)`. `opencode_stream.rs` does the same for `"cost": 0`.
   - **From source/issues** (`github.com/earendil-works/pi`, `packages/ai/src/models.ts` `calculateCost`; `github.com/anomalyco/opencode` BYOK issues): both harnesses emit `cost: 0` when a model is absent from their local price table, when OpenRouter BYOK puts the charge in `cost_details.upstream_inference_cost`, or on partial streaming updates.
   - In `crates/engine/src/budgets.rs`, `cost_e7: Some(0)` is stored as a **priced** `$0.00` row — silently bypassing dollar budgets and showing `$0.00` instead of unpriced tokens.
   - **Fix:** in both `pi_stream.rs` and `opencode_stream.rs`, if parsed `cost_e7 == Some(0)` while `input_tokens > 0 || output_tokens > 0`, emit `cost_e7: None` (unpriced). (Trade-off: genuinely free `:free` OpenRouter models will also record as unpriced tokens rather than `$0.00`; that is strictly safer and avoids misclassifying paid BYOK/uncatalogued models as free — see §9 Q5.)
2. **Pi `message_update` double-counting.**
   - `pi_stream.rs` currently calls `parse_usage` on every `message_update` (line 127) **and** again on `message_end` (line 148). `ADAPTER-NOTES.md` (line 424) notes `message_end.message` is the authoritative message; `engine/src/budgets.rs` inserts a `costs` row for **each** `RunEvent::Usage`.
   - **Fix:** emit `RunEvent::Usage` in `pi_stream.rs` from `message_end` only (not from streaming `message_update` deltas), updating `pi_stream.rs`'s fixture tests and `web/src/lib/fixtures/events/pi-pieces.json` via `ZEROHEAD_UPDATE_FIXTURES=1 cargo test -p zerohead-runner`.

### Why zerohead does not backfill via `GET /api/v1/generation`

OpenRouter offers `GET /api/v1/generation?id=<gen_id>` (**from docs**, `https://openrouter.ai/docs/guides/guides/usage-accounting`), but neither Pi's documented JSONL stream nor OpenCode's stream reliably exposes OpenRouter's per-request generation IDs. Backfilling would require scraping undocumented fields, extra post-run HTTP calls, and still miss multi-turn calls. Instead, zerohead follows its existing contract:

- Positive price reported by the harness → counted toward budgets (`cost_e7`).
- Usage reported with missing or zero price → stored as unpriced tokens (`cost_e7: None`), never `$0.00`, never counted toward a dollar budget.
- No usage reported at all (for instance if OpenCode v2.4.2's unpublished format differs) → engine charges the largest applicable budget reservation as `estimated_cost_e7` (`plan/05` §7).
- **Defense in depth:** the docs page recommends also setting a credit limit on the API key itself in OpenRouter's dashboard (`https://openrouter.ai/settings/keys`), which OpenRouter enforces server-side with HTTP `402`/`403` (**from docs**, `https://openrouter.ai/docs/api-reference/authentication/get-current-key`).

### Honest status & `limitNote` wording

Neither Pi 1.7.0 nor OpenCode v2.4.2 has been run live against OpenRouter here, so we do not yet claim whether Pi 1.7.0 forwards OpenRouter's exact billed `usage.cost` vs its static catalog calculation, or whether OpenCode v2.4.2 emits `part.cost` on `step_finish`.

`web/src/lib/limitNote.ts` extends `limitNote(adapter, { openrouter?: boolean })`:

- **Pi on OpenRouter:** `"Counts toward your budgets when Pi reports a price. Usage with no price stays unpriced (never $0), and a run with no usage report is charged an estimate."`
- **OpenCode on OpenRouter:** `"Counts toward your budgets when OpenCode reports a price. Usage with no price stays unpriced (never $0), and a run with no usage report is charged an estimate."`

## 4. The key

### Scope: one OpenRouter key per install (recommended; §9 Q2)

- Stored in `instance.sqlite` in a single-row table `openrouter_config` (`crates/store/migrations/instance/0012_openrouter.sql`, after Composio triggers' reserved `0011`), mirroring `composio_config` (`instance/0010_composio.sql`):
  - `id INTEGER PRIMARY KEY CHECK (id = 1)`
  - `api_key_sealed TEXT`
  - `key_verified_at INTEGER`
  - `key_error TEXT`
  - `updated_at INTEGER NOT NULL`
- **Why per-install:** matches harnesses (`harness_connections`), subscription usage windows (`usage_windows`), and Composio (`composio_config`). A solo founder sets their OpenRouter key once on their computer rather than repeating it per company, and the sealed key stays out of `companies/<id>/company.sqlite`.
- **Per-agent escape hatch:** if a single agent explicitly sets `OPENROUTER_API_KEY` in its own `adapter_config.env`, that value still overrides the install key for that agent.
- **Never store `data.label`:** OpenRouter's `GET /api/v1/key` returns a `data.label` field that often embeds a prefix/suffix of the key itself (`sk-or-v1-...`). zerohead ignores `data.label` and never stores or displays any part of the key.

### Sealing, verification, and secrecy

- **Sealing:** encrypted with `<data dir>/connector.key` via `zerohead_connectors::vault` (`XChaCha20Poly1305`), bound to AAD context `&["instance", "openrouter_key"]`.
- **Crate boundaries (`plan/05` §1):** `crates/engine` does not depend on `crates/connectors`. `EngineConfig` receives a small `OpenRouterKeySource` trait / callback built by `crates/server` (the same pattern `EngineConfig` uses for `adapters` and `Config::push`), keeping crypto and HTTP out of `engine` and letting engine tests inject an in-memory key source.
- **Verification (`GET https://openrouter.ai/api/v1/key`):**
  - **From docs** (`https://openrouter.ai/docs/api-reference/authentication/get-current-key`): `GET https://openrouter.ai/api/v1/key` with `Authorization: Bearer <key>` returns HTTP 200 with `{"data": {...}}` for a valid key and HTTP 401 for an invalid key.
  - `openrouter.set_key` pulls `api_key` from raw JSON params before typed deserialization (so a bad-param error never quotes the secret, matching `connectors.create` and `composio.set_key`), trims whitespace, refuses empty/NUL/control/overlong values, verifies it against `GET https://openrouter.ai/api/v1/key` (10 s timeout, redirects disabled, response body capped at 64 KiB, `rustls`), seals it, stores it in `instance.sqlite`, and broadcasts the install event `openrouter.changed {status}`.
  - `openrouter.test_key` re-verifies the stored key on a background task (never blocking the socket) and updates `key_verified_at` / `key_error` without touching the stored ciphertext.
  - A network timeout, 429 or 5xx on `test_key` records `key_error` (`"OpenRouter could not be reached. Try again later."`) and never deletes the stored key.
- **Never leaked:**
  - `openrouter.status` returns `{key: {set: bool}, verified_at?, error?}` — never the key.
  - `openrouter.set_key`, `openrouter.remove_key`, and `openrouter.test_key` refuse remote sessions (hosted / Connect relay / `remote_id` proxy) with `conflict` `"Do this on the computer itself."`, matching `composio.*` and `update.*`.
  - At run time, the engine opens the sealed key into a `Zeroizing` string, passes `OPENROUTER_API_KEY` **only** via `RunSpec.env` (when the agent's own `config.env` does not already set `OPENROUTER_API_KEY`), and adds the key value to `RunSpec`/runner redaction secrets (`config.secrets` → `redact::for_run`) so any echo in stdout, stderr, or errors is replaced with `[redacted]`.
  - **Never** passed on argv (never `--api-key`), **never** written to `~/.pi`, `~/.config/opencode`, `~/.local/share/opencode`, `~/.claude`, `~/.codex`, or any per-run temp config file.

### When the key is missing or removed while agents use it

Follows the exact safety model of disconnecting a harness (`plan/05` §5, "Harnesses"):

- **Runs already going finish** untouched (nothing is cancelled mid-run).
- **No new run starts:** in the scheduler (`plan_wakeups`), before claiming a wakeup for an agent where `uses_openrouter(agent.adapter, &agent.adapter_config)` is true and `agent.adapter_config.env` has no `OPENROUTER_API_KEY`:
  - If the install OpenRouter key is not set, **leave the wakeup pending** — no run is created, failed, or retried, and no budget estimate is charged.
  - If the key store or `connector.key` cannot be read (**fail closed**), log the error and start no run for that agent.
- **`agents.run_now`** on such an agent returns `conflict`: `"Add your OpenRouter key first. Open Settings, then OpenRouter, and paste your key."`
- **Removing the key** in Settings requires a two-button confirmation (`"Remove the OpenRouter key? Agents using OpenRouter will wait until you add a key again."`) and emits `openrouter.changed {status}`.
- **Adding a key back:** drops pending wakeups older than 7 days for agents that were waiting on the OpenRouter key (`wakeup.dropped` activity entry), matching `harness.connect`; newer wakeups run on the next scheduler tick.
- **Runtime 401/402 from OpenRouter:** if the saved key is later revoked or out of credits at OpenRouter, that run fails with the harness's redacted error (not retried, surfaces as an unseen failed run on Home); zerohead does not delete the key automatically.

## 5. How an agent uses OpenRouter, and the owner's side

### Representation in `adapter_config` (no company migration needed)

One pure predicate `uses_openrouter(adapter, config)` shared in Rust (`engine::openrouter`) and mirrored in `web/src/lib/openrouter.ts` and `crates/tui/src/openrouter.rs`:

- `AdapterKind::Pi`: `provider == "openrouter"`, or (`provider` unset and `model` starts with `"openrouter/"`). When zerohead's UI saves a Pi OpenRouter agent, it writes `{"provider": "openrouter", "model": "<vendor/model>"}`.
- `AdapterKind::Opencode`: `model` starts with `"openrouter/"`. When zerohead's UI saves an OpenCode OpenRouter agent, it writes `{"model": "openrouter/<vendor/model>"}`.
- **Why no separate boolean field:** no contradictory states (such as `use_openrouter: true` with `provider: "openai"`), no company SQLite migration, and hand-configured OpenRouter agents automatically gain the install key, missing-key hold, Home notice, and `limitNote`.
- **Validation in `crates/engine/src/agent_config.rs`:**
  - When `uses_openrouter` is true, the OpenRouter model slug (Pi's `model` or OpenCode's suffix after `openrouter/`) must be non-empty, single-line, have no whitespace or control characters, not start with `-`, and match either `<vendor>/<model>` (non-empty on both sides of `/`) or `@preset/<slug>`.

### Protocol (`API_LEVEL` 13)

`API_LEVEL` advances to **13** (`OPENROUTER_API_LEVEL = 13`; level 11 is Composio milestones 1–4, level 12 is reserved for Composio triggers per `plan/11` §7). `MIN_APP_LEVEL` stays `1`.

| Method / Event | Scope | Params → Result |
|---|---|---|
| `openrouter.status` | Install | none → `{key: {set: bool}, verified_at?, error?}` |
| `openrouter.set_key` | Install (local only) | `{api_key}` → `{status}` |
| `openrouter.remove_key` | Install (local only) | none → `{status}` |
| `openrouter.test_key` | Install (local only) | none → `{ok: bool, status}` |
| `openrouter.waiting` | Company | `{company_id}` → `{agents: [{agent_id, runs}]}` (active agents waiting on the OpenRouter key and their pending wakeup counts, matching `harness.waiting`) |
| `openrouter.changed` | Install event | `{status}` (sent to all logged-in connections, relay included, no `company_id`) |

**Older computers (`api_level < 13`):** the web app and terminal UI call none of `openrouter.*`, hide Settings → OpenRouter, hide the OpenRouter option in New agent and `AgentForm`, and show no OpenRouter notice on Home. Hand-configuring `provider`/`model`/`env` in `AgentForm` continues to work unchanged.

### Screens (quiet, stone/water/light per `DESIGN.md`)

- **Settings → OpenRouter (`web/src/components/OpenRouterCard.tsx`):**
  - Follows `DESIGN.md`: flat raised card, tokens only, **no green and no red** (status label in plain supporting text: `Set` / `Not set`).
  - Short explanation: `"Run Pi and OpenCode agents on models from OpenRouter with one key. zerohead seals the key on this computer, passes it only in each run's environment, and never writes it to your tool folders."`
  - Masked password input + main button **Save and test key** (one press, one call via ref latch). When set: `"Last verified <time>."`, **Test key**, **Replace key**, **Remove key** (outline/plain buttons, Remove behind `ConfirmSheet`).
  - Quiet footnote: `"If you saved an OpenRouter key inside OpenCode itself, OpenCode uses that key first."`
  - Remote sessions see status and `"Do this on the computer itself. You can see whether a key is set from here, and not change it."`
  - When neither Pi nor OpenCode is connected yet, one quiet line links to Settings → Agent tools (`"Connect Pi or OpenCode in Agent tools to run agents on OpenRouter."`).
- **New agent sheet (`web/src/components/NewAgentDialog.tsx`, `plan/13`):**
  - When `api_level >= 13` and at least one of **Pi** or **OpenCode** is connected, **Runs on** adds an **OpenRouter** chip alongside the connected tools (§9 Q3).
  - Choosing **OpenRouter** reveals:
    1. One borderless **Model** line under the chips (`placeholder="anthropic/claude-sonnet-4-5"`, required; Create waits until name, what it does, and model are filled).
    2. When **both** Pi and OpenCode are connected, one quiet inline selector `"Through Pi"` / `"Through OpenCode"` (Radix menu matching `"Reports to You"`, defaulting to **Pi**). When only one is connected, it uses that harness quietly (`"Through Pi"` / `"Through OpenCode"` in `--text-muted`).
    3. The quiet `limitNote` line in `--text-muted` (never amber).
    4. If no OpenRouter key is set yet, one quiet link `"Add your OpenRouter key in Settings"` (like `"Connect a tool first"`): Create still works and the agent waits until the key is saved.
  - Create sends one `agents.create { ..., adapter: "pi" | "opencode", adapter_config: ..., introduce: true }` per press.
- **Full agent form (`AgentForm.tsx`) and Agent detail (`AgentDetailPage.tsx`):**
  - For **Pi** and **OpenCode** at `api_level >= 13`, a **Use OpenRouter** checkbox sets/clears the OpenRouter fields (`provider: "openrouter"` + `model: "<vendor/model>"` for Pi; `model: "openrouter/<vendor/model>"` for OpenCode, stripping/adding the `openrouter/` prefix cleanly in the input).
  - Shows `limitNote` for OpenRouter and, when the key is missing (and `env.OPENROUTER_API_KEY` is not set), an inline notice linking to Settings → OpenRouter.
  - `AgentDetailPage` shows e.g. `Pi · OpenRouter · anthropic/claude-sonnet-4-5`, and when blocked by a missing key shows `"Waiting for an OpenRouter key"` with a link to Settings.
- **Home (`web/src/lib/agentsState.ts`, `HomePage.tsx`):**
  - New `NeedItem` kind `openrouter_key_missing`, placed right next to `tool_not_connected`, emitted **only** when `api_level >= 13`, the install key is not set, and at least one live active agent in the company uses OpenRouter without its own `env.OPENROUTER_API_KEY`.
  - Card title: `"OpenRouter key is not set"`.
  - Meta line (reusing `waitingWords` from `web/src/lib/harness.ts`): `"Ada has 3 runs waiting for OpenRouter. They start when you add a key; runs older than 7 days are dropped then."` or `"Ada waits for it and will not start a run."`
  - Action: **Add key** → `/settings#openrouter`.
  - If no live active agent uses OpenRouter, Home stays completely quiet.
- **Terminal UI (`crates/tui/`):**
  - **Settings → OpenRouter** (at `api_level >= 13`): status, last verified, error; local-only `s` Set/Replace key (masked buffer that prints nothing, following `keys.rs` so Enter never jumps to a write button), `t` Test key, `x` Remove key (behind `confirm.rs` starting on Go back).
  - **Team** (New agent / Edit agent / Agent detail): `Use OpenRouter` toggle and required `Model` field for Pi and OpenCode, `limitNote`, and missing-key hold line.
  - **Home:** same `"OpenRouter key is not set"` waiting item in `agentsState` order.
- **Site docs (`site/content/docs/2.using-zerohead/`):**
  - New page `10.openrouter.md` ("OpenRouter"), matching `9.composio.md`: adding the key in Settings, connecting Pi or OpenCode, picking a `vendor/model` slug, how prices and budgets work (including recommending an OpenRouter key credit cap and noting OpenCode's saved-account precedence), and an honest note of what is not yet verified live.
  - One-sentence update in `4.budgets-and-approvals.md` ("What counts") noting OpenRouter through Pi and OpenCode.

## 6. Models

Two ways for the owner to pick a model:

1. **Free text `<vendor>/<model>` (recommended for v1; §9 Q4).**
   - The owner types or pastes an OpenRouter model slug (`anthropic/claude-sonnet-4-5`, `openai/gpt-5`, `deepseek/deepseek-r1`, `openrouter/auto`, or `@preset/<name>`).
   - **Why now:** OpenRouter lists 300+ models whose slugs, variants (`:thinking`, `:free`, `:nitro`), and prices change weekly. Free text makes zero background network calls (`PRODUCT.md` principle 4), adds no large JSON cache (~1–2 MB for `GET /api/v1/models`), avoids showing stale prices that could be mistaken for zerohead's own billing rate, and works immediately for newly launched models.
2. **Fetched & cached list from `GET https://openrouter.ai/api/v1/models` (optional follow-up milestone).**
   - **From docs** (`https://openrouter.ai/docs/api-reference/models/get-models`): `GET /api/v1/models` returns `{data: [{id, name, context_length, pricing: {prompt, completion}, supported_parameters}]}`.
   - If the owner wants a searchable picker later, add `openrouter.models {search?}`: fetched **only on demand** (never on startup or in the background), cached in memory for 15 minutes, filtered by default to models whose `supported_parameters` include `"tools"` (zerohead agents need tool calls for `/mcp`), displaying reference per-million-token prompt/completion prices, while always keeping free-text entry available as fallback.

## 7. Tests

No test ever calls real OpenRouter (`https://openrouter.ai`) or starts a real agent CLI.

- **Stand-in OpenRouter server (loopback only):** a small Rust HTTP server (`127.0.0.1:0`, matching `crates/connectors/tests/composio_standin/` and `examples/composio_standin.rs`) serving `GET /api/v1/key` with an expected key and programmable faults (`401`, `403`, `429`, `500`, slow response/timeout, invalid JSON, missing `data`, oversized body).
- **Test-only base-URL override, refused in releases:**
  - The OpenRouter client hardcodes `https://openrouter.ai` in normal and release builds; no environment variable, flag, or config key can change it.
  - A test-only Cargo feature `test-openrouter` on `zerohead-server` and `zerohead` enables `ZEROHEAD_TEST_OPENROUTER_URL`, which accepts **only** loopback HTTP addresses (`127.0.0.1`, `localhost`, `::1`) and refuses everything else.
  - `scripts/check-release-features.sh` (and `scripts/test-release-features.sh`) explicitly fail if `test-openrouter` is present on `zerohead` or `zerohead-server`, and a dedicated `no_openrouter_override` test verifies a non-feature build ignores every override variable (mirroring `crates/connectors/tests/no_composio_override.rs` and `crates/update/tests/no_override.rs`).
- **Synthetic keys built at run time:** tests generate keys dynamically (for example `format!("sk-or-test-{}", Uuid::now_v7())`); no realistic key is committed.
- **Parser & budget tests (`crates/runner`, `crates/engine`):**
  - `pi_stream.rs` and `opencode_stream.rs`: positive decimal cost → exact `cost_e7`; `cost: 0` with non-zero tokens → `cost_e7: None` (never `$0.00`); negative cost → `None`; Pi `message_update` + `message_end` emits one `Usage` event (no double counting); run with no usage report charges `estimated_cost_e7`.
- **Store, server & engine tests (`crates/store`, `crates/engine`, `crates/server`):**
  - `openrouter.set_key`, `status`, `test_key`, `remove_key`, `waiting`, `openrouter.changed`; key sealed under `connector.key`, never returned in responses, events, activity logs, or validation errors; remote/Connect relay and `remote_id` proxy sessions refused on write/test methods.
  - `zerohead-fake-agent` runs for both `pi` and `opencode` proving: `OPENROUTER_API_KEY` is in the child's environment only, never in `/proc/<pid>/cmdline`, never in `mcp.json` or `opencode.json`, never written to temp `HOME`'s `.pi` / `.config/opencode`; any echo of the key in stdout/stderr/errors is `[redacted]`; per-agent `env.OPENROUTER_API_KEY` overrides the install key; removing the key leaves wakeups pending (no run, no estimate) and refuses `agents.run_now`; re-saving drops wakeups older than 7 days and lets fresh wakeups run; an unreadable key store fails closed.
- **Web & TUI tests:**
  - `vitest` unit tests for `openrouter.ts`, `limitNote.ts`, `agentsState.ts`, `OpenRouterCard`, `NewAgentDialog`, `AgentForm`, and API level `< 13` hiding.
  - Playwright E2E (`web/e2e/openrouter.spec.ts`) against the loopback stand-in and fake agent, capturing screenshots in dark and light themes at desktop and phone widths.
  - `crates/tui` tests for Settings → OpenRouter (masked buffer, confirmation, remote guard), New/Edit agent OpenRouter toggle, Home missing-key card, and API level `< 13` gating.

## 8. Milestones

Each milestone is sized for one build and one review pass:

| # | What | Proves |
|---|---|---|
| 1 | Parser price-safety fixes (`pi_stream.rs` `message_end`-only usage + zero-cost → unpriced; `opencode_stream.rs` zero-cost → unpriced; fixture updates) and `engine::openrouter` (`uses_openrouter`, slug validation in `agent_config.rs`) | Unpriced or `$0` OpenRouter runs are never counted as `$0.00` or double-counted |
| 2 | Sealed install key (`instance/0012_openrouter.sql`), OpenRouter `GET /api/v1/key` client + loopback stand-in + `test-openrouter` feature + `check-release-features.sh` + `no_openrouter_override`, RPC `openrouter.*` and `openrouter.changed` (`API_LEVEL` 13), remote-session refusal | The key is verified, sealed under `connector.key`, never leaks, and cannot be redirected in a release build |
| 3 | Engine run injection (`OpenRouterKeySource`, `RunSpec.env` + redaction), missing-key hold (fail closed, `agents.run_now` conflict, 7-day wakeup drop on key save, `openrouter.waiting`), `zerohead-fake-agent` tests for Pi and OpenCode | Runs get `OPENROUTER_API_KEY` only via env, never in argv/files/harness folders, and wait cleanly when the key is absent |
| 4 | Web app: Settings → OpenRouter card, New agent sheet OpenRouter chip + model + `limitNote`, `AgentForm` toggle & `AgentDetailPage`, Home missing-key card, `OPENROUTER_API_LEVEL` (13) gating, unit tests + Playwright E2E in both themes | The owner can save a key, create an OpenRouter agent, and see Home's notice when the key is removed |
| 5 | Terminal UI (Settings → OpenRouter, Team New/Edit agent, Home card, level 13 gating) and site docs (`10.openrouter.md`, `4.budgets-and-approvals.md`) | Parity between web, terminal UI, and docs |
| 6 *(optional)* | On-demand cached `openrouter.models` picker (only if the owner chooses it in §9 Q4) | Searchable tool-capable model list with free-text fallback |

### What is not done by this plan

- Live verification against real OpenRouter, real Pi 1.7.0, or real OpenCode v2.4.2 (requires an explicit smoke run with the owner's own key after Milestone 3).
- Claude Code, Codex, or Cursor on OpenRouter.
- Automatic OpenRouter balance/credit polling or enforcing OpenRouter key limits inside zerohead.
- Per-request cost backfill via `GET /api/v1/generation`.
- Separate OpenRouter keys per company in Settings (per-agent `env.OPENROUTER_API_KEY` override still works).
- OpenRouter provider-routing presets UI (owners can still pass `@preset/<name>` as the model slug).

## 9. Decisions for the owner

Each question has a recommendation.

1. **Which harnesses are in scope?**
   - **Recommended:** **Pi** and **OpenCode** now; no built-in zerohead LLM loop; exclude Claude Code (OAuth `/logout` conflict and client-side Anthropic price table); defer Codex (reports no price at all, `~/.codex/config.toml` collision risk) until after Pi and OpenCode are verified live.
   - **Other:** Also include Codex in v1 (accepting that every Codex-on-OpenRouter run stays unpriced on dollar budgets).
2. **One key per install or one key per company?**
   - **Recommended:** **One key per install** in `instance.sqlite` (matching harnesses and Composio), while keeping per-agent `env.OPENROUTER_API_KEY` as an override when one agent needs a different key.
   - **Other:** One key per company in `company.sqlite` (useful if separate companies are billed to different OpenRouter accounts, at the cost of entering the key once per company).
3. **How should the New agent sheet offer OpenRouter?**
   - **Recommended:** An **OpenRouter** chip in **Runs on** whenever Pi or OpenCode is connected (plus a quiet `"Through Pi"` / `"Through OpenCode"` selector when both are connected, defaulting to Pi) and one borderless **Model** field underneath.
   - **Other:** No OpenRouter chip — a **Use OpenRouter** switch that appears only after selecting Pi or OpenCode.
4. **How should the owner choose a model?**
   - **Recommended:** **Free text** `<vendor>/<model>` in v1 (zero unsolicited network calls, works with new models and presets, no stale prices), with an optional on-demand cached picker (`GET /api/v1/models`, filtered to tool-capable models) as Milestone 6 only if wanted.
   - **Other:** Build the fetched, cached model picker in v1 alongside free text.
5. **How should zerohead treat `cost: 0` with non-zero tokens from Pi or OpenCode?**
   - **Recommended:** Treat as **unpriced** (`cost_e7: None`, never `$0.00`), because neither harness distinguishes a free `:free` model from an uncatalogued model or BYOK where upstream cost is omitted.
   - **Other:** Trust `cost: 0` as `$0.00` (accepting the risk that uncatalogued or BYOK OpenRouter models could bypass dollar budgets as free).
6. **OpenRouter attribution headers (`HTTP-Referer`, `X-Title`)?**
   - **Recommended:** Do not inject custom headers into Pi or OpenCode in v1; each harness owns its own HTTP requests to OpenRouter, and zerohead only calls `GET /api/v1/key`.
   - **Other:** Configure attribution headers if either harness exposes a clean env var for them later.
