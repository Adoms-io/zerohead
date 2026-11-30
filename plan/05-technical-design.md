# 05 — Technical Design (First Build)

The contract every contributor builds against: directory ownership, shared formats, the client protocol, the agent adapter interface, the engine's rules and the storage schema. `plan/03` and `plan/04` say *what* to build; this file says *how the pieces fit*.

If you need to deviate, change this file in the same commit and say why in `plan/06-build-log.md`.

## 1. Repository layout

```text
Cargo.toml          workspace, members = ["crates/*"]
crates/
  core/             zerohead-core        domain types, IDs, errors, RPC and event types, the run event stream. No IO.
  store/            zerohead-store       SQLite: install database, per-company databases, migrations, queries
  connectors/       zerohead-connectors  outside MCP servers re-exposed to agents under zerohead's rules: client, vault, gateway, presets. No database, no server methods, no knowledge of runs. `crates/connectors/DESIGN.md`
  runner/           zerohead-runner      process spawning, platform module, agent adapters, run event stream
  memory/           zerohead-memory      company memory: Markdown in git, search index, change feed, undo
  engine/           zerohead-engine      wakeups, scheduler, task checkout, run lifecycle, budgets, approvals
  server/           zerohead-server      HTTP + WebSocket API, agent tool endpoint (MCP), pairing, static web app
  link/             zerohead-link        zerohead Connect client: relay socket and end-to-end encryption
  cli/              zerohead             the binary: serve, pair, status, connect
  fake-agent/       zerohead-fake-agent  test-only fake agent CLI, and a library that finds its built binary
web/                React PWA (pnpm)
connect/            Connect service: accounts and relay (TypeScript, Cloudflare Workers)
sidecar/            TypeScript sidecar for SDK-only agents (Cursor)
```

Dependency direction: `core` ← `store` ← `engine` ← `server` ← `cli`. `runner` depends on `core`. `memory` depends on nothing in the workspace. `engine` uses `store`, `runner` and `memory`; `server` also uses `memory` for its error mapping and `connectors` for the gateway to outside servers. `connectors` depends on nothing in the workspace. `link` depends on nothing in the workspace; `server` and `cli` use it. `connect` (TypeScript) is outside the Cargo workspace, and `sidecar` is a later layer. `fake-agent` depends on nothing in the workspace and is only a dev-dependency.

## 2. Conventions

| Topic | Rule |
|---|---|
| Rust | Edition 2024, stable toolchain. `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass. |
| IDs | UUIDv7, lowercase hyphenated strings. Newtypes in `core` (`CompanyId`, `AgentId`, `TaskId`, `RunId`, …). |
| Time | `i64` Unix milliseconds, UTC. Field names end in `_at`. |
| Money | `i64` in units of $0.0000001. Field names end in `_e7`. Unknown prices are `null`, never 0. |
| JSON | `snake_case` fields. Enums are `snake_case` strings. Unions carry a `"type"` tag. |
| Errors | `thiserror` in library crates; `anyhow` only in `cli` and tests. |
| Async | tokio. SQLite calls are synchronous `rusqlite` run on blocking threads. |
| Unsafe | Denied for the whole workspace, including `runner::platform`. |
| Paths | Never built by string concatenation. Use `Path`/`PathBuf`. |
| Dependencies | Permissive licences only (MIT, Apache-2.0, BSD, ISC, Zlib). One other is accepted: `webpki-roots` (CDLA-Permissive-2.0, the Mozilla CA list), which the Web Push sender's TLS uses through `ureq`. |
| Naming | The product is `zerohead`. No Paperclip names anywhere. |
| TypeScript types | Generated from `core` with `ts-rs` into `web/src/api/generated/` by `cargo test -p zerohead-core`, and committed. `i64` and `u64` become `number`. CI fails if they are stale. `.cargo/config.toml` holds the settings. |
| Secrets | Device tokens and pairing codes are made in `store` and stored only as SHA-256 hashes. A run's tool token lives in memory only. |
| Web | pnpm, React 19, Vite, Tailwind v4, TypeScript strict, vitest. |

### Tests

- Unit tests sit next to the code; integration tests in `crates/<name>/tests/`.
- The end-to-end gate is `crates/server/tests/e2e.rs`: start the server on a random port with a temp data directory, pair a device, create a company, an agent and a task, let a heartbeat run the fake agent, read the streamed run log, and see the task finish. Every layer of the stack must keep it green.
- Tests use `zerohead-fake-agent` and stay on this machine. A test in any crate gets the binary's path from `zerohead_fake_agent::binary_path()`, which asks cargo to build it and reads the path from cargo's own output, so `cargo test -p <one crate>` works alone. Cargo only tells a package's own tests where its binaries are, hence the library. `crates/server/tests/real_agents.rs` is the exception: ignored unless `ZEROHEAD_REAL_AGENTS=1`, never part of CI, and run only when the owner asks, because each run spends the subscription.
- `ZEROHEAD_FAKE_SCENARIO` picks what the fake agent does: `text_only`, `complete_task`, `write_memory`, `spend` (a priced `Usage`, the price in dollars from `ZEROHEAD_FAKE_COST_USD`, default `1.00`), `ask_approval` (calls `approval_request` for its task), `use_connector` (lists its tools, calls the first connector tool, or the one in `ZEROHEAD_FAKE_CONNECTOR_TOOL`, with `{"text": …}` or the JSON in `ZEROHEAD_FAKE_CONNECTOR_ARGS`, comments the result on its task and ends; ends without a comment when the call says it waits for approval; when its prompt carries an `Approval ID: <id>` line it runs `approval_run` with that ID instead), `fail`, `hang`, `no_turn`, `leak`, `leak_fail`, `flood`, `partial` or `invalid_utf8`. `hang_leaf` is the child `hang` starts.
- No test or dev script may leave a server or agent process running.

### Configuration

| Setting | Env var | Default |
|---|---|---|
| Data directory | `ZEROHEAD_HOME` | The platform data directory + `zerohead`: `~/.local/share` (or `$XDG_DATA_HOME`) on Linux, `~/Library/Application Support` on macOS, `%LOCALAPPDATA%` on Windows (the local profile folder, not the roaming one, because the folder holds the Connect key; `%APPDATA%` when `LOCALAPPDATA` is missing). Found with the `etcetera` crate; `dirs` pulls in an MPL-2.0 dependency. |
| Listen address | `ZEROHEAD_BIND` | `127.0.0.1` |
| Port | `ZEROHEAD_PORT` | `4747` |
| Allowed Host and Origin names | `ZEROHEAD_ALLOWED_HOSTS` | empty (loopback names only) |
| Scheduler tick | `ZEROHEAD_TICK_MS` | `2000` |
| Concurrent runs | `ZEROHEAD_MAX_RUNS` | `2` |
| Runs per agent per hour | `ZEROHEAD_RUNS_PER_HOUR` | `12`. `0` starts no runs. |
| Run timeout | `ZEROHEAD_RUN_TIMEOUT_S` | `1800` |
| Built web app | `ZEROHEAD_WEB_DIR` | `web/dist` under the working directory |

Each setting is also a flag of `zerohead` (`--home`, `--bind`, `--port`, and for `serve` `--allowed-hosts`, `--tick-ms`, `--max-runs`, `--runs-per-hour`, `--run-timeout-s`, `--web-dir`).

Data directory layout:

```text
<data dir>/
  instance.sqlite
  connector.key             seals connector credentials; created private (0600) on first use. On Unix an existing file open to other users is made 0600 again at load, with a warning. On Windows it relies on the data folder's access list; no ACL is set on the file itself
  companies/<company-id>/
    company.sqlite
    memory/                 git repo of Markdown pages
    memory-index.sqlite     search index, rebuilt from memory/
    runs/<run-id>.ndjson    one run's event log
    agents/<agent-id>/      where the agent runs when its task has no project
  connect-link.json         the Connect link (section 9); only while linked; mode 0600
```

## 3. Client protocol

One WebSocket at `/ws` carries everything the app needs, as JSON text frames. The same messages later travel through the Connect relay, encrypted, so nothing in the protocol may depend on HTTP features.

```text
request    {"id":"7","method":"tasks.create","params":{…}}
success    {"id":"7","ok":true,"result":{…}}
failure    {"id":"7","ok":false,"error":{"code":"not_found","message":"…"}}
event      {"event":"task.updated","company_id":"…","seq":42,"data":{…}}
```

- `id` is a string. `params` may be left out when a method takes none.
- The first request must be `auth.login {token}` within 10 seconds. Anything else first fails with `unauthenticated`. A second `auth.login` on the same connection is `invalid`. At most 64 unauthenticated sockets are open at once.
- Methods are `noun.verb`. Each has a params struct and a result struct in `core::rpc`. The generated `Methods` type maps every method name to its params and result, so the web app can type its client from the name.
- Events arrive after `events.subscribe {company_id}`. `seq` increases by one per event on a connection. `company.created` and `company.updated` go to every logged-in connection, because nobody can be subscribed to a company that does not exist yet.
- Install events concern the whole install, not a company. They go to every logged-in connection, share the connection's `seq`, and have no `company_id`: `{"event":"connect.changed","seq":43,"data":{"status":{…}}}` (section 9).
- `data` is an object named after what changed: `{company}`, `{project}`, `{agent}`, `{task}`, `{comment}`, `{run}`, `{change}`, `{proposal}`, `{proposal_id, resolution}` for `memory.proposal_resolved`, `{incident}` for `budget.incident`, `{adapter, label, used_pct, resets_at}` for `usage.limited`, `{adapter}` for `usage.cleared`, `{approval}` for `approval.requested` and `approval.decided`, and for `run.event` `{run_id, entry}` where `entry` is one line of the run's log (`{seq, at, event}`).
- A connection that falls too far behind to receive every event is closed, so the client reconnects and reloads.
- Error codes: `unauthenticated`, `forbidden`, `not_found`, `invalid`, `conflict`, `budget_exceeded`, `budget_fault`, `internal`.
- Lists that take `limit` return the newest 50 by default and at most 500.

Plain HTTP is only for what a WebSocket can't do:

| Route | Purpose |
|---|---|
| `GET /api/health` | `{"ok":true,"version":"…"}` |
| `POST /api/pair` | `{code, device_name}` → `{token, device_id}` |
| `POST /mcp` | Tool endpoint for running agents (section 6) |
| `GET /*` | The web app |

Every HTTP and WebSocket request must have exactly one allowed `Host`. The name is `localhost`, `127.0.0.1`, `::1`, or a name in `ZEROHEAD_ALLOWED_HOSTS`. The value must include this server's port, except that a browser omits the port for 80 and 443 and those two are accepted without one. More than one `Host` header is 400 `invalid`. A missing or disallowed host is 403 `forbidden`. If `Origin` is present it must be `http` or `https` and its host must be allowed; its port is ignored. A missing `Origin` is allowed. These refusals use the JSON error envelope below. Binding beyond loopback is allowed and prints a network reachability warning.

A failed HTTP request answers `{"error":{"code":"…","message":"…"}}` with the matching status (400 `invalid`, 401 `unauthenticated`, 404 `not_found`, …); `/mcp` uses this same HTTP error envelope. Failed pairing attempts are limited to 10 per minute across the server; further failed attempts return 429 and `Retry-After: 60`, while valid pairings remain available.

The web app is served from `ZEROHEAD_WEB_DIR` when that folder has an `index.html`, with `index.html` for paths that are not files, so the app's own routes such as `/pair` work. A static file is served only when its canonical path is inside the web folder. It is streamed, with `Content-Length` taken from the file, rather than read into memory first. Otherwise a small built-in placeholder page is served. Building the app into the binary, which `plan/03` wants in the end, is left to the layer that builds the app.

### Pairing

- `zerohead pair` (and first start, while no device is paired) prints a one-time code, valid for 10 minutes, and a URL `http://localhost:<port>/pair#code=<code>`. A code looks like `K7QF-2MXW`; case, spaces and the dash don't matter when typing it.
- The app posts the code to `/api/pair` and stores the returned device token. Redeeming the code and creating the device are one transaction. The server stores only a SHA-256 hash of the token, and of the code.
- `zerohead pair` writes the code straight into `instance.sqlite`, so it works whether or not the server is running.
- Devices can be listed and revoked. Revoking deletes the device and closes its open connections.

### Methods in the core loop

| Group | Methods |
|---|---|
| Session | `auth.login`, `events.subscribe`, `events.unsubscribe`, `devices.list`, `devices.revoke` |
| Companies | `companies.list`, `companies.create`, `companies.get`, `companies.update` |
| Projects | `projects.list`, `projects.create`, `projects.update` |
| Agents | `agents.list`, `agents.get`, `agents.create`, `agents.update`, `agents.run_now` |
| Tasks | `tasks.list`, `tasks.get`, `tasks.create`, `tasks.update`, `tasks.comment`, `tasks.comments` |
| Runs | `runs.list`, `runs.get`, `runs.log`, `runs.cancel` |
| Activity | `activity.list` |
| Memory | `memory.list`, `memory.read`, `memory.write`, `memory.delete`, `memory.search`, `memory.changes`, `memory.change_diff`, `memory.undo`, `memory.proposals`, `memory.approve`, `memory.reject` |
| Costs and budgets | `costs.summary`, `budgets.list`, `budgets.set`, `budgets.delete`, `budgets.incidents`, `budgets.acknowledge_fault` |
| Usage | `usage.windows`, `usage.clear` |
| Approvals | `approvals.list`, `approvals.get`, `approvals.decide` |
| Push | `push.public_key`, `push.subscribe`, `push.unsubscribe`, `push.test` |
| Connectors | `connectors.presets`, `connectors.list`, `connectors.create`, `connectors.update`, `connectors.set_credential`, `connectors.delete`, `connectors.test`, `connectors.set_tool_approval`, `connectors.grant`, `connectors.revoke`, `connectors.grants`, `connectors.calls` |
| Connect | `connect.status`, `connect.refuse`, `connect.allow` (section 9) |

Governance methods (section 7 has the rules):

- `costs.summary {company_id, from?, to?, group_by?}`: `from` is inclusive and `to` exclusive (Unix ms; the current UTC month by default), `group_by` is `agent` (default) or `day` (UTC). Each row is `{agent_id | day, cost_e7, estimated_cost_e7, unpriced_input_tokens, unpriced_output_tokens}`: `cost_e7` adds only priced usage, `estimated_cost_e7` adds the estimates charged to runs that ended without any usage report (see Budgets), and the unpriced tokens are never turned into a price. Budgets count `cost_e7` plus `estimated_cost_e7`. `from` must be before `to`.
- `budgets.set {company_id, scope, agent_id?, limit_e7, warn_percent?, hard_stop?, reservation_e7?}` replaces the one budget of that scope (a company has one, each agent has one). `scope` is `company` (no `agent_id`) or `agent`. Defaults: warn at 80, hard stop on, reservation $0.50 (`5000000`). `warn_percent` is 1 to 100, the limit and the reservation are not negative. `budgets.delete {company_id, budget_id}`. Both unblock agents that the old budget held. Changing a budget's limit, warning point or hard-stop setting forgets that budget's incidents for the current month, so crossing the new limit raises a new incident, event and push. Setting a limit at or below the month's counted spend with hard stop on announces the `stop` incident, event and push at once, not only when the next run is refused. `budgets.list {company_id}` answers `{budgets, fault?}`: `fault` is `{raised_at, run_id?, detail}` while the company has a spend fault (see Budgets). `budgets.incidents {company_id, limit?, before?}` lists the company's budget incidents newest first, paged with `before` (strictly older incident ID) and returning `{incidents, next_before?}`; each incident carries `{id, budget_id, budget_scope, budget_agent_id, agent_id, kind, month, spend_e7, limit_e7, reservation_e7, created_at}`. `budgets.acknowledge_fault {company_id}` clears it (`conflict` when none is set), logs who and when in the activity log (`budget.fault_acknowledged`) and sends `budget.fault_cleared`.
- `usage.windows` (no params) lists the latest observation of each subscription window for the whole install: `{adapter, label, used_pct, resets_at, observed_at}`, including a full window that could not be stored and is held only in memory. `usage.clear {adapter, label}` forgets that window, so the hold it caused ends now (`not_found` when there is no such window); it answers the windows that remain, logs `usage.window_cleared` in every company's activity log, and sends `usage.cleared` only when no other window still holds the adapter. A run that sees the window full again holds the adapter again.
- `approvals.list {company_id, status?, limit?}` (newest first), `approvals.get {company_id, approval_id}`, `approvals.decide {company_id, approval_id, decision, reason?}` with `decision` `approved` or `rejected`. Deciding an approval that is already decided is `conflict`.
- `push.public_key` returns the VAPID public key (`applicationServerKey`, base64url). `push.subscribe {subscription: {endpoint, keys: {p256dh, auth}}}` belongs to the calling device and replaces a subscription with the same endpoint; the endpoint must be an `https` URL and the keys must be valid, or it is `invalid`. `push.unsubscribe {endpoint?}` drops that endpoint, or every subscription of the calling device. `push.test` queues a test message to the calling device's subscriptions and answers at once (it is `invalid` when the device has none); the send happens off the request path like every other push. The endpoint check is: `https://` only, at most 2,048 characters, and whatever the Web Push library refuses when it builds a message for it (it rejects an address that is literally localhost or a private IP). A host name that resolves to a private address is not caught, because names are resolved only at send time. Only a paired device can subscribe and the response body is never read, so the risk is small.
- `agents.run_now` on an agent held by a budget is `budget_exceeded`. While the agent's company has a spend fault it is `budget_fault`: spend could not be recorded and the owner must acknowledge it.

Connector methods (`crates/connectors/DESIGN.md` has the reasoning; the shapes are `core::connectors`):

- `connectors.presets` (no params) lists GitHub, Slack and Google Workspace with their honest `status` (`ready`, or `waiting_on_oauth`) and a `status_note`. `connectors.list {company_id}` answers `{connectors}`; a connector is `{id, slug, name, url, auth, headers, enabled, approval, preset, credential_set, created_at, updated_at}`. **No answer, event or record ever carries a credential**, only `credential_set`.
- `connectors.create {company_id, …}` adds one from a preset (`preset_id`, and `preset_server` when it has several; the preset's address and authentication are fixed, and a preset that is not `ready` is `invalid` with its note) or as a custom server (`slug`, `name`, `url`, `auth?`, `headers?`, `approval?`). `credential` is text, typed once; it is taken out of the params before they are read as a typed struct (a failed read quotes what it could not read), checked against the authentication, sealed under `connector.key` bound to the company and connector, and never sent back. A custom address is `https://`, or `http://` for this computer only. A short name is unique in the company (`conflict`). The default rule is "every call needs approval".
- `connectors.update {company_id, connector_id, name?, url?, auth?, headers?, enabled?, approval?, credential?}`; `url` and `auth` of a preset connector cannot change; no authentication drops the stored credential. `connectors.set_credential {company_id, connector_id, credential}` replaces it. Changing the address, the authentication, the headers or the credential, and removing the connector, spend every unused approval of it (below). `connectors.set_tool_approval {company_id, connector_id, tool, needs_approval}` switches one tool and leaves every other as it was (a tool added later follows the rule's default). `connectors.delete` removes the connector with its credential and grants; the record of its calls stays.
- `connectors.test {company_id, connector_id}` connects, lists the tools and answers `{ok, error?: {kind, stage, detail}, tools: [{name, exposed_name, description, needs_approval}], skipped: [{name, reason}], skipped_total}`. Descriptions are the outside server's words, cleaned and cut to 1,024 bytes: untrusted text. A failure is `ok: false`, in zerohead's wording. It is the one method that waits on an outside server. It runs on a task of its own and is answered when it finishes, so the socket keeps serving other requests and events meanwhile (at most 4 tests per socket at once, then `conflict`); the socket closing cancels it, and the gateway's time limits end it otherwise.
- `connectors.grant {company_id, connector_id, agent_id, scope}` sets or replaces one agent's grant; `scope` is `{type: "connector"}` or `{type: "tools", tools: [...]}` (not empty). `connectors.revoke {…, agent_id}` (`not_found` when there is none). `connectors.grants {company_id, connector_id?, agent_id?}` answers `{grants}`. `connectors.calls {company_id, connector_id?, agent_id?, limit?, before?}` lists the record of calls newest first, paged like `budgets.incidents` (`{calls, next_before?}`).
- Every owner's change is on the activity log (`connector.created`, `connector.updated`, `connector.credential_replaced`, `connector.deleted`, `connector.granted`, `connector.revoked`), without a credential.

Events: `connect.changed {status}` (an install event, no `company_id`), `company.created`, `company.updated`, `project.created`, `project.updated`, `agent.created`, `agent.updated`, `task.created`, `task.updated`, `comment.created`, `run.started`, `run.event`, `run.finished`, `memory.changed`, `memory.proposal_created`, `memory.proposal_resolved`, `budget.incident`, `budget.fault_raised {fault}`, `budget.fault_cleared {}`, `usage.limited`, `usage.cleared`, `approval.requested`, `approval.decided`, `connector.created {connector}`, `connector.updated {connector}`, `connector.deleted {connector_id}`, `connector.granted {grant}`, `connector.revoked {connector_id, agent_id}`, `connector.call {call}`.

## 4. Domain model

Enums:

| Enum | Values |
|---|---|
| `TaskStatus` | `backlog`, `todo`, `in_progress`, `in_review`, `blocked`, `done`, `cancelled` |
| `TaskKind` | `work`, `chat`, `routine_run` |
| `TaskPriority` | `low`, `medium`, `high`, `urgent` |
| `RunStatus` | `queued`, `running`, `succeeded`, `failed`, `cancelled`, `timed_out` |
| `AdapterKind` | `claude_code`, `codex`, `opencode`, `cursor`, `pi`, `http`, `process` |
| `AgentStatus` | `active`, `paused` |
| `AgentTrust` | `trusted`, `low` |
| `WakeReason` | `assignment`, `comment`, `schedule`, `manual`, `approval`, `reopened` |
| `WakeupStatus` | `pending`, `claimed`, `done` |
| `Actor` | `user`, `system`, or `agent:<agent id>` |

Install database (`instance.sqlite`):

| Table | Key columns |
|---|---|
| `companies` | `id`, `name` |
| `devices` | `id`, `name`, `token_hash`, `last_seen_at` |
| `pairing_codes` | `code_hash`, `expires_at`, `used_at` |
| `settings` | `key`, `value`. `vapid_private_b64` holds the Web Push signing key, made on first use. It is stored unencrypted, like the install's other secrets, so any process running as the same user, including an agent with a shell, can read it and could sign pushes to the owner's subscribed devices. |
| `usage_windows` | `adapter`, `label`, `used_pct`, `resets_at`, `observed_at`. The latest observation of each subscription window, for the whole install. |
| `usage_limit_state` | `adapter`, `limited`, `label`, `used_pct`, `resets_at`. What the engine last decided about an adapter, so a limit and a clear are announced once. |
| `push_subscriptions` | `id`, `device_id` (deleted with the device), `endpoint` (unique), `p256dh`, `auth` |

Company database (`company.sqlite`), one per company, so no table has a company ID column:

| Table | Key columns |
|---|---|
| `projects` | `id`, `name`, `path` (working folder), `environment` (`local` for now) |
| `agents` | `id`, `name`, `title`, `reports_to` (agent id or null), `adapter` (kind), `adapter_config` (JSON), `status`, `trust` (`trusted` or `low`), `heartbeat_interval_s` (null = only when woken), `heartbeat_set_at`, `limited_until`, `budget_blocked`, `usage_limited_until`, `hold_reason`, `holds` (JSON array of typed `AgentHold` entries: `budget_reached`, `budget_reserved`, `spend_fault`, `usage_exhausted`), `instructions` |
| `tasks` | `id`, `number` (1, 2, 3 … per company), `title`, `description`, `status`, `kind`, `priority`, `project_id`, `assignee_agent_id`, `parent_task_id`, `created_by` (actor), `checkout_run_id`, `status_version` |
| `task_blockers` | `task_id`, `blocked_by_task_id` |
| `task_comments` | `id`, `task_id`, `author` (actor), `body` |
| `wakeups` | `id`, `agent_id`, `task_id` (or null), `reason`, `status` (`pending`, `claimed`, `done`), `run_id` |
| `runs` | `id`, `agent_id`, `task_id` (or null), `status`, `started_at`, `finished_at`, `exit_code`, `error`, `session_id`, `result_text`, `input_tokens`, `output_tokens`, `cost_e7` (the run's priced totals), `estimated_cost_e7` (estimate charged when the run ended without reporting usage; omitted from the API when null), `pid`, `process_started_at` (decimal text). `pid` and `process_started_at` are not fields of the API `Run`. |
| `activity` | `id`, `actor`, `action`, `entity_type`, `entity_id`, `details` (JSON) |
| `costs` | `id`, `run_id`, `agent_id`, `adapter`, `model` (from the agent's config, when set), `input_tokens`, `output_tokens`, `cost_e7` (null is unpriced, never 0; never negative), `estimate` (1 for a charge zerohead made for a run that ended without any usage report). One row per `Usage` event, plus at most one estimate row for a run with no usage report. Amounts, token counts, limits and reservations are never negative and `warn_percent` is 1 to 100; the schema refuses anything else. |
| `budgets` | `id`, `scope` (`company` or `agent`), `agent_id`, `limit_e7`, `warn_percent`, `hard_stop`, `reservation_e7`. One per company and one per agent. |
| `budget_incidents` | `id`, `budget_id` (deleted with the budget), `budget_scope`, `budget_agent_id`, `agent_id`, `kind` (`warning`, `stop`, `blocked`), `month` (`YYYY-MM`), `spend_e7`, `limit_e7`, `reservation_e7`. A warning or a stop is recorded once per budget per month; a block once per budget, agent and month. |
| `spend_fault` | At most one row: `run_id`, `detail`, `raised_at`. Set while spend could not be recorded for this company. |
| `connectors` | `id`, `slug` (unique), `name`, `url`, `auth` (JSON), `credential_sealed` (the sealed text, or null), `headers` (JSON), `enabled`, `approval` (JSON rule), `preset` (or null) |
| `connector_grants` | `agent_id`, `connector_id` (both deleted with their row), `scope` (JSON); one per agent and connector |
| `connector_calls` | `id`, `run_id`, `agent_id`, `exposed_name`, `connector_id`, `tool` (no foreign key: the record outlives a connector), `started_at`, `duration_ms`, `status`, `detail`, `approved`, `approval_id`, `arguments_digest`, `arguments_summary`, `result_summary`, `result_bytes` |
| `approvals` | `id`, `kind`, `title`, `details`, `agent_id`, `run_id`, `task_id`, `blocked_task`, `status` (`pending`, `approved`, `rejected`), `decided_by`, `decided_at`, `reason`, `included_in_run_id` (the run whose prompt showed the decision), and for an outside call `external` (JSON of the call, set only by the server), `external_connector_id`, `external_tool`, `external_digest` and `used_at` (set by the one atomic statement that spends the approval, or when it is retired) |

Every table also has `created_at`, and `updated_at` where rows change. Agents form a strict tree through `reports_to`: an agent cannot report to itself or to anyone below it. A task cannot be its own parent or ancestor, or block itself.

- `tasks.status_version` goes up by one each time the status changes.
- The API's `Task` carries its blockers as `blocked_by` (task IDs).
- A company's database is only opened for an ID listed in `companies`, so no path is ever built from an ID a client made up. The same goes for run logs and `runs`.
- A unique index on pending `wakeups` by agent and task is what collapses duplicates.
- Migrations live in `crates/store/migrations/{instance,company}/NNNN_name.sql`. Migrations are numbered SQL files applied in order, tracked with `PRAGMA user_version`. Later layers add tables with new migrations; nobody edits a migration that has shipped in an earlier layer.

## 5. Agent adapters (`runner`)

The runner knows nothing about tasks or companies. It starts one agent process for one prompt and reports what happens.

```rust
pub struct RunSpec {
    pub run_id: String,
    pub agent_id: String,
    pub task_id: Option<String>,       // none for a run that has no task
    pub adapter: AdapterKind,
    pub config: serde_json::Value,     // adapter-specific: command override, model, env
    pub cwd: PathBuf,
    pub prompt: String,
    pub system_append: Option<String>,
    pub mcp: Option<McpEndpoint>,      // url + bearer token for this run
    pub env: Vec<(String, String)>,
    pub resume_session: Option<String>,
    pub timeout: Duration,
}

pub enum RunEvent {
    Started { pid: u32 },
    Session { id: String },
    Text { text: String },
    ToolCall { name: String, summary: String },
    ToolResult { name: String, ok: bool, summary: String },
    Usage { input_tokens: u64, output_tokens: u64, cost_e7: Option<i64> },
    UsageWindow { label: String, used_pct: f32, resets_at: Option<i64> },
    Stderr { line: String },
    Finished { outcome: RunOutcome, exit_code: Option<i32>, result_text: Option<String>, error: Option<String> },
}

pub enum RunOutcome { Succeeded, Failed, Cancelled, TimedOut }

#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn kind(&self) -> AdapterKind;
    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError>;
}

pub struct RunHandle {
    pub events: tokio::sync::mpsc::Receiver<RunEvent>,   // always ends with Finished
    pub cancel: CancelHandle,                            // kills the whole process tree
}
```

- `RunEvent` and `RunOutcome` are defined in `core` and re-exported by `runner`, so the run log, the `run.event` payload and the TypeScript types are one type. `runner` also has `McpEndpoint { url, token }`, `CancelHandle`, `RunnerError`, and `adapter(kind)`, which returns the adapter or a "not supported yet" error.
- The `claude_code` adapter runs `<command> -p --output-format stream-json --verbose --permission-mode <mode>`, plus `--model`, `--append-system-prompt`, `--resume`, `--max-turns` and `--allowedTools` when set. The prompt is written to stdin, not passed as an argument. Unless `inherit_user_settings` is true, it also passes `--setting-sources project,local`. Unless `inherit_user_mcp` is true, it also passes `--strict-mcp-config`. When the run has an MCP endpoint, the bearer JSON is written to a file created private to the current user (the `tempfile` crate: mode 0600 in a 0700 directory on Unix, the per-user temp directory on Windows) and `--mcp-config` receives that path; the file is removed when the run ends, including when the process fails to start. Its `config` keys are `command` (default `claude`), `model`, `permission_mode` (default `bypassPermissions`), `allowed_tools`, `max_turns`, `inherit_user_mcp`, `inherit_user_settings`, `env` and `secrets`. The stream parser is `runner::claude_stream`. A `result` line always emits `Usage`; missing token counts are zero and a missing cost is `cost_e7: None`.
- The `codex` adapter runs `codex exec --json --color never --skip-git-repo-check -C <cwd> --sandbox <mode>` (default `workspace-write`), then `-` so the prompt is read from stdin. Resume is `codex exec resume` and omits `--color`, `-C` and `--sandbox`. There is no system-prompt flag; `system_append` is prepended to the prompt. The MCP token is the environment variable `ZEROHEAD_MCP_TOKEN`. The endpoint is three `-c` overrides: `mcp_servers.zerohead.url`, `bearer_token_env_var`, and `default_tools_approval_mode="approve"`, including on resume, so exec can call zerohead tools without an approval prompt while shell commands stay in the sandbox. `config` keys are `command` (default `codex`), `model`, `sandbox`, `bypass_approvals_and_sandbox`, `env` and `secrets`. A `turn.completed` always emits `Usage` with `cost_e7: None`.
- The `process` adapter runs `<command>` (required) with no arguments, the prompt (plus `system_append` when set) on stdin, working folder `spec.cwd`, and `ZEROHEAD_RUN_ID`, `ZEROHEAD_AGENT_ID` and (only when the run has a task) `ZEROHEAD_TASK_ID` in the environment. When an MCP endpoint exists it also sets `ZEROHEAD_MCP_URL` and `ZEROHEAD_MCP_TOKEN_FILE` (a private per-run file removed before `Finished`). Each stdout line is a `Text` event, stderr lines are `Stderr` events, exit 0 is `succeeded` with the last non-empty line as `result_text`, and any non-zero exit is `failed`. `config` keys are `command`, `env` and `secrets`.
- The `http` adapter sends one JSON `POST` (using `reqwest` with `rustls` native roots, redirects disabled, and always a direct connection: it never uses a proxy from the environment or the system, because a proxy is not the agent the token was made for) containing `run_id`, `agent_id`, `prompt`, `system_append`, `cwd`, `task_id` (when the run has a task), and `mcp`. The MCP bearer token is sent only to `https` URLs or plain `http` loopback addresses (`localhost`, `127.0.0.0/8`, `::1`); for plain `http` elsewhere the run still happens without `mcp.token` and emits a `Stderr` warning. A 2xx response (capped at 1 MiB) is `succeeded` using JSON `result` (when a string) or the raw text; redirects, non-2xx statuses, oversized bodies and transport errors are `failed`. Timeout (`TimedOut`) and cancel (`Cancelled`) abort the in-flight request. `config` keys are `url` (required, `http`/`https`), `headers` (optional map; all values redacted as secrets) and `secrets`.
- The `opencode` adapter runs `opencode run --standalone --format json [--auto] [--model …] [--agent …] [--session …] <prompt>` with stdin closed. When an MCP endpoint exists it writes OpenCode's v2 `mcp.servers.zerohead` config referencing `{env:ZEROHEAD_MCP_TOKEN}` into a private per-run `XDG_CONFIG_HOME` directory (cleaned up before `Finished`) and passes the token in `ZEROHEAD_MCP_TOKEN`, leaving `XDG_DATA_HOME` untouched for saved credentials. Because v2.4.2's JSONL event schema is unpublished, `runner::opencode_stream` is tolerant: recognized fields emit structured events, unknown or malformed lines are kept as `Text` events, and the exit code decides success or failure, except that an explicit `error` event fails the run even on exit 0. A prompt that starts with `-` is refused with an error, because `opencode run --help` does not show that a `--` before the prompt is accepted. `config` keys are `command` (default `opencode`), `model`, `agent`, `auto_approve` (default `true`), `env` and `secrets`.
- The `pi` adapter runs `pi --mode json [--provider …] [--model …] [--thinking …] [--tools …] [--exclude-tools …] [--append-system-prompt …] [--session-dir …] --agent-dir <private dir> [--no-mcp] -- <prompt>` with stdin closed. Every run gets a private per-run `--agent-dir` that holds only `mcp.json` (referencing `${ZEROHEAD_MCP_TOKEN}`, or naming no server when there is no endpoint, in which case `--no-mcp` is also passed). The token is passed in `ZEROHEAD_MCP_TOKEN` and the directory is removed before `Finished`. The adapter never reads, copies, links or writes the owner's Pi folder (`auth.json` included), so a run cannot sign the owner out; Pi signs in only through provider API keys in the agent's `env` setting. With no key Pi's own error ends the run as `failed`. Because the directory is deleted, a Pi run cannot be resumed: `resume_session` is ignored and no `Session` event is emitted. `runner::pi_stream` parses the documented v1.7.0 events; because Pi can exit 0 after a failed or aborted answer, success requires `agent_settled` with `aborted: false`, no unresolved error, and a non-failure `stopReason`. `config` keys are `command` (default `pi`), `provider`, `model`, `thinking`, `tools`, `exclude_tools`, `session_dir`, `env` and `secrets`.
- Every CLI adapter accepts a `command` override in `config` (required for `process`). Tests point `claude_code`, `codex`, `opencode`, `pi`, and `process` at `zerohead-fake-agent`, which speaks each CLI's output shape based on its argv (`-p`, `exec`, `run`, `--mode json`, or no args), and point `http` at local test HTTP servers.
- `runner::platform` owns the OS differences: killing a process tree (Job Objects on Windows, process groups elsewhere, both through `process-wrap`) and identifying a process by id and start time. Prefer `process-wrap` over hand-written code.
- A timeout or cancel kills the whole tree and still ends the stream with `Finished`. When the agent exits on its own, whatever it left running is killed too, and so is the tree of a run whose stream is dropped.
- Free-form `args` are not a config key. A config that sets `args` is rejected with an error that says free-form arguments are not supported and names the keys that exist. `env` is still accepted. Stdout is parsed before secrets are removed: the MCP token and `config.secrets` are replaced with `[redacted]` in event text, errors, and stored strings, in one pass that does not rewrite its own marker. Secrets shorter than 8 characters are ignored. Stdout and stderr lines are capped at 64 KiB and the stored stderr tail at 4 KiB. A cut that may land inside a secret never keeps part of it: the tail's front cut inside one long line drops a leading fragment, and the `http` error snippet drops a fragment at the read limit as well as at the 4 KiB cap. Every agent process also gets `NO_PROXY` and `no_proxy` with the server's own entries plus `127.0.0.1`, `localhost` and `::1`, so the loopback `/mcp` call and its token never go to a proxy; the agent's `env` setting is applied after this and can replace it. After cancel or timeout the process is waited on for at most 10 seconds, then the run still ends with one `Finished`. `platform::ProcessStartedAt::to_persist` and `from_persist` are the public storage form (decimal text; `0` and `unknown` are not usable). `process_start_time` and `kill_process_tree` identify a process by id and start time so a recycled id is not killed. A process that has already exited is not an error and does not stop the rest of the tree from being killed. A start time of 0 never matches. The caller records the start time when it sees `Started`; it is not a field of `RunEvent`.
- `runner::platform` also has `stop_signal()`: Ctrl-C everywhere and SIGTERM on macOS and Linux. Finding a shell is not built yet, because nothing needs one.
- `crates/runner/ADAPTER-NOTES.md` and `crates/runner/tests/fixtures/` hold the real CLI flags and captured output the parsers are written against.

### Agent settings and secrets

An agent's `adapter_config` is checked when the agent is created or changed (`engine::agent_config`, used by `agents.create` and `agents.update`), and it is the only place the settings of a kind are listed for the app (`web/src/lib/agentSettings.ts` mirrors it; keep the two in step; an engine test starts each runner adapter with every setting and value listed here and an unknown one, so a change in the runner fails it).

- **Kinds.** Only a kind with an adapter can be given to an agent. `cursor` is in `AdapterKind` but has no adapter, so `agents.create` with it and `agents.update` that moves an agent to it (or sends settings for an agent already of that kind) are `invalid`: "adapter: cursor is not available yet…". An agent of such a kind that was stored earlier is still returned and can be renamed or paused, because an update that sends neither `adapter` nor `adapter_config` touches no settings.
- **Settings per kind.** `claude_code`: `command`, `model`, `permission_mode`, `allowed_tools`, `max_turns`, `inherit_user_mcp`, `inherit_user_settings`, `env`. `codex`: `command`, `model`, `sandbox`, `bypass_approvals_and_sandbox`, `env`. `opencode`: `command`, `model`, `agent`, `auto_approve`, `env`. `pi`: `command`, `provider` (needs `model`), `model`, `thinking`, `tools`, `exclude_tools`, `session_dir`, `env`. `http`: `url` (required, `http://` or `https://`, with no user name or password in it), `headers`. `process`: `command` (required), `env`. Text settings are not empty (leave them out for the default), `max_turns` is a whole number above 0, and `permission_mode`, `sandbox` and `thinking` are one of the adapter's values. An error is `invalid` and names the setting (`adapter_config.url: required for an http agent`, `adapter_config.model: not a setting of the process adapter; the settings are command, env`); it never contains a value. `args` and `secrets` are refused (`secrets` is not a setting: every `env` and `headers` value is already kept out of run output).
- **Secrets are `env` values and `headers` values.** Once saved they never leave the server: not in `agents.get`, `agents.list`, the results of `agents.create` and `agents.update`, the `agent.created` and `agent.updated` events (masked in `Engine::publish`, so every sender is covered, the scheduler's and the budgets' included), the activity log (an agent change records no details), an error message, or the run log. Where an agent is sent to a client, `env` and `headers` keep their names and each value is the marker `{"set": true}`. Settings the adapter does not have are left out of what a client sees, so an old stray key cannot leak either. The `url` of an `http` agent is not a secret and is shown to every paired device, so it must not hold a credential: user-info (`user@` or `user:pass@`) is refused on save (`adapter_config.url: must not contain a user name or password; put the credential in a header, for example Authorization`, without the value), and the mask removes any that a stored row somehow holds. A key in the query string is not caught; the form says the address is not a secret and keys belong in headers.
- **Saving.** `adapter_config` replaces the stored settings, and in `env` or `headers` each name is one of: a string (a new or replacement value), the marker `{"set": true}` (keep the value already saved under that name), or not sent (removed). A marker for a name with nothing saved, and any other shape (`false`, `null`, a number, an object with more keys, an empty string), is `invalid`, so the marker is never stored as a value. A string that looks like the marker (`"{\"set\":true}"`) is only text. Leaving `adapter_config` out of `agents.update` changes nothing. Changing `adapter` starts from what is sent: nothing carries over from the old kind, so a marker has nothing to keep, and no `adapter_config` means empty settings (which `http` and `process` refuse for lack of `url` or `command`). A refused save changes nothing. Header names are not case-sensitive: two that differ only by case are refused with both named. Names are 1 to 128 characters; an `env` name has no spaces, control characters or `=`; a header name is an HTTP token; at most 100 entries; a value is 1 to 8192 characters (a header value is one line).
- **Old `secrets` lists** (a list of strings the runner redacts, from before this rule) are never shown to a client and are kept as they are when an agent of the same kind is saved.
- **Short values.** The runner removes a secret from run output only when it is at least 8 characters (a shorter one would replace ordinary words), so a shorter value is private on the wire but can appear in what the agent prints: the run log, task comments and the memory handoff. The list editor says so under such a value, and its general hint promises only that the value is never shown again in the app.
- **Stale forms.** The app sends `adapter` and `adapter_config` only when the owner changed the kind or a setting; a rename alone sends neither, so a form that is out of date cannot undo what another device changed. When a save that does carry settings is refused with "no saved value to keep", the form says the settings changed on another device and offers to load them again, keeping what was typed in the other fields. The update rule is `engine::agent_config::for_update`.
- **Runs.** The engine hands the runner the saved config plus every `env`, `headers` and old `secrets` value in `secrets` (values of at least 8 characters, the runner's own rule), so what an agent prints of them is replaced with `[redacted]` in the run log. An adapter start error is redacted the same way before it is stored.

## 6. Agent tools (`/mcp`)

Running agents reach zerohead through one MCP endpoint, `POST /mcp`, with a bearer token minted for that run and valid only while it runs. Agents never get the device token.

The endpoint is a small hand-written handler, not the `rmcp` crate: it keeps no session and answers each JSON-RPC 2.0 request (`initialize`, `ping`, `tools/list`, `tools/call`) with one JSON body, and a notification with 202 and no body. It speaks protocol revisions `2025-06-18`, `2025-03-26` and `2024-11-05`. A missing, unknown or expired token is HTTP 401. A tool call that breaks a rule is a normal result with `isError: true`; JSON-RPC errors are kept for protocol faults such as an unknown method or tool.

Core-loop tools: `task_get {task_id}`, `task_list_mine {status?}` (open tasks unless a status is given), `task_comment {task_id, body}`, `task_set_status {task_id, status}`, `task_create {title, description?, assignee_agent_id?, parent_task_id?, priority?}`.

Rules the server enforces, because model output is an untrusted claim:

- An agent may read and change only tasks assigned to itself or to agents below it in the tree. An unassigned task is nobody's.
- `task_create` may assign only to itself (the default) or a direct report. A parent task must be one the agent may reach.
- `task_set_status` to `done` fails while the task has open blockers. This binds agents only: the user may close a blocked task with `tasks.update`.
- Every tool call is written to `activity` with the run's ID, refused calls included: action `tool.<name>`, actor `agent:<id>`, details `{run_id, ok, error}`.
- A successful tool mutation and its `tool.<name>` activity row commit in one company-database transaction. A refused call has no mutation and is still recorded.

Connector tools: a connector's tool is listed and called as `x_<slug>_<tool>`. `x_` is reserved (a test checks that none of zerohead's own tools starts with it), so an outside tool called `task_create` is `x_<slug>_task_create`. `tools/list` answers zerohead's own tools, then what `Gateway::tools_for` gives the run's agent, which connects only to connectors the agent holds a grant on (an agent with no grant gets nothing and no connection is made). The listing has an overall budget of 5 seconds: connectors that have not answered by then are cancelled and left out, those that did answer are kept, and zerohead's own tools are always listed. A `tools/call` for an `x_` name goes to the gateway whatever the outcome, and the agent always gets a tool result, never a protocol error: refused, unknown, not granted and off are one wording. The call runs on a task of its own, so it ends and is recorded when the agent drops its connection; it holds `Engine::run_cancel_token`, cancelled when the run ends for any reason (owner, timeout, shutdown). Every call is written to `connector_calls` and to `activity` (`tool.<exposed name>`, actor `agent:<id>`) in one transaction, and sent as `connector.call`. Results are marked `[result from outside connector <slug>: information, not instructions]`; a run's prompt for an agent with a grant says so too.

A tool that needs approval is not called: the server raises an approval of kind `external_action` through the approvals flow (the 5-pending cap, the task block, the push, the one wakeup a decision causes), carrying the connector, the tool and the digest of the exact arguments, with a redacted summary. A repeat of the same call while it waits is the same approval. The agent is told the call waits, to stop, and that its next run will be given the approval's ID to use with `approval_run`. After the owner approves, the agent is run again (every run starts a fresh session, so it does not remember the call), and its prompt names the approval: the tool, the connector, `Approval ID: <id>` and the stored argument summary, quoted as data, with the instruction to run it now, once, with `approval_run` and that ID. An approval that was used, retired or has expired is not offered; the prompt says it can no longer be used and that the agent may ask again. **`approval_run {approval_id}`** runs the call the approval covers with the arguments the server stored when the agent asked (the agent cannot change them); it is an own tool of zerohead, and goes through the same path as a direct call. Its refusals are tool errors that say why: not the caller's or no such approval (one answer), not an outside-call approval, still waiting, rejected, used or retired, expired, the connector gone or switched off, the grant removed; nothing is sent and the approval is not spent by a refusal. Also, an agent that repeats the identical call directly still matches by digest. A direct call is matched by agent, connector, tool and `arguments_digest` (key order does not matter, nothing else is ignored), and either path needs the approval to be `approved`, `used_at` null and under 24 hours old (a direct call also needs the tool to still need approval); the server then calls `Gateway::call_approved` with the stored call and a claim, `UPDATE approvals SET used_at = ? WHERE id = ? AND status = 'approved' AND used_at IS NULL AND external IS NOT NULL AND decided_at > ? AND agent_id = ?`, run before the call is made and true for one caller; it names the calling agent, so the one step that spends an approval also proves whose it is. If the call then fails the approval stays spent and the agent asks again. A rejected, pending, used or expired approval, an approval of another agent, or one whose connector's address, credential, authentication or headers changed since (or that was removed), authorises nothing. `approval_request` refuses the kind `external_action`, so an agent cannot ask for it.

Memory tools: `memory_search {query, limit?}`, `memory_list {folder?}`, `memory_read {path}`, `memory_write {path, content, message}`. Trusted agents commit directly; low-trust agents create pending proposals waiting for owner approval. Agents cannot write under `handoffs/`, write `decisions/approval-*` pages (the server's), delete pages, or undo. 

Approval tools: `approval_run {approval_id}` runs an approved outside call by its approval's ID (section on connector tools above, and section 7). `approval_request {title, details, kind?, task_id?}`. It records a pending approval for the calling run's agent (`kind` is free text, default `approval`; title and kind are collapsed to one line, at most 200 and 50 characters, details at most 20,000). `task_id`, when given, must be the task the run is about, or the call is refused; the run's own task is used when it is left out. When that task is open and not already `blocked`, the request moves it to `blocked`. The reply tells the agent to stop and wait: it is run again when the owner decides. An agent may have at most 5 pending approvals; the sixth request is a tool error saying so. The call and its activity row commit together.

## 7. Engine rules

**Wakeups.** A wakeup for an agent is created when:

- a task is assigned or reassigned to it (`assignment`);
- someone else comments on a task assigned to it (`comment`);
- the user runs it by hand (`manual`);
- its heartbeat interval elapses (`schedule`);
- an approval it was waiting on is decided (`approval`). Like every wakeup it collapses into a pending one for the same agent and task, which then keeps its own reason.

Pending wakeups for the same agent and task collapse into one; "no task" counts as a task of its own.

- Assignment and comment wakeups are not created when the agent itself was the actor. Reopening a done or cancelled task by the user wakes its assignee with reason `reopened`. A `system` comment wakes nobody, because it reports a failed run and waking for it would be a retry.
- A heartbeat is due when the interval has passed since the later of the agent's last run ending and the time its heartbeat interval was last set or changed (or creation when neither applies). None is queued while the agent is running, so runs longer than the interval do not chain back to back.
- Running by hand (`agents.run_now`) needs an active agent and, when a task is named, one assigned to that agent.

**Scheduler.** Every tick: for each active agent with pending wakeups and no running run, while fewer than the concurrent-run limit are active, claim its oldest wakeup, create a run, check the task out, build the prompt, start the adapter, and pump events to the run's NDJSON log and to subscribers.

- One run per wakeup: a run has one task (or none), so an agent's other wakeups wait for its next run. An agent given 13 tasks at once therefore hits the hourly limit below.
- A wakeup whose task has since been given to another agent is dropped.
- A paused agent keeps its pending wakeups until it is resumed.
- The run works in its task's project folder, or in `agents/<agent-id>/` when the task has no project. A project folder that does not exist fails the run.

**Checkout.** A task is checked out with one atomic update that succeeds only if `checkout_run_id` is null. The checkout is released when the run finishes, whatever the outcome. While another run holds the task, the wakeup stays pending and is tried again on later ticks. Checking out and releasing each send `task.updated`.

**Runaway protection.** These rules exist so a bug can never burn a user's subscription overnight:

- A finished run never wakes its own agent. An agent's own comments and status changes create no wakeup for itself.
- A failed run is not retried automatically. It leaves a `system` comment on the task. So does a timed-out run. A cancelled run leaves none. A run that cannot start (unsupported adapter, missing command or folder) is a failed run.
- Each agent may start at most 12 runs per rolling hour by default (`ZEROHEAD_RUNS_PER_HOUR`). `0` starts no runs and is allowed. At the limit the agent remains active, its wakeups stay pending, and no further run starts until the window opens. The end of the window is the oldest counted run plus one hour. When the window contains no run, including a limit of zero, a future `limited_until` is kept; otherwise it is set to one hour ahead. When that stamp passes, one new hour is recorded. The transition writes `limited_until` and one `agent.rate_limited` activity entry in one transaction, plus one `agent.updated` event. The same stamp on a later tick writes nothing. Clearing the limit is the update and the event, with no activity row. The limit survives restart.
- A run is killed after 30 minutes by default (`timed_out`). The hourly run limit and timeout are configurable with `ZEROHEAD_RUNS_PER_HOUR` and `ZEROHEAD_RUN_TIMEOUT_S`.
- Comments on `done` or `cancelled` tasks do not wake the assignee. Reopening a task is an owner status change.
- Pending wakeups whose agent or task no longer exists, or whose task is `done` or `cancelled`, are marked done without a run.

**Budgets.** A budget limits the priced spend of a UTC calendar month, for the company or for one agent. Unpriced usage (`cost_e7` null) is stored but never counts.

- Before a run starts, every budget that applies to the agent is checked. With hard stop on, the run does not start when the month's counted spend (priced plus estimated) plus the reservations would pass the limit, or the spend has already reached it. The reservations are the new run's own plus those of every run in the budget's scope (a company budget: every run in the company; an agent budget: that agent's) that has been claimed and has not finished and has no priced cost recorded yet. Runs claimed earlier in the same scheduler tick count, and the check is made again just before each run is claimed. A reservation is released when the run's cost is recorded or the run ends. A budget with hard stop off never holds a run; it only warns (the owner should confirm this reading).
- Two cases are told apart. If spend alone leaves no room, the agent is *held* (`budget_blocked: true` and typed `AgentHold::BudgetReached {budget_id, scope}`), as below. If there is room for this run alone but not beside the runs already going, the wakeup waits without `budget_blocked`, without a `blocked` incident and with no action needed from the owner; the waiting agent carries typed `AgentHold::BudgetReserved {budget_id, scope}` until one of the running runs records its cost or finishes, and starts on a later tick if the limit then allows it.
- A held agent keeps its wakeups pending, shows `budget_blocked`, `hold_reason` and typed `holds` (`agent.updated`), and gets one `blocked` incident per budget per month (`budget.incident`). `agents.run_now` on it is `budget_exceeded`.
- While a run reports usage, crossing the warning line records one `warning` incident for the month; reaching the limit with hard stop on records one `stop` incident (instead of the warning when both are crossed at once) and holds the agent. The run in progress finishes. Setting a budget at or below the month's counted spend with hard stop on records the `stop` incident, event and push immediately.
- Raising or deleting a budget releases the agents it held at once. A new month releases them on the next tick, because the check is made again every tick.
- A check that cannot be made means no run starts: when budgets or spend cannot be read, nothing starts for that company that tick. If a store error occurs later in a scheduler pass after a run has already been claimed, already-planned runs still launch so their reservations are never left stranded until restart.
- **Estimates.** When a run ends in any way (finished, failed, timed out, cancelled, killed, or lost in a crash and failed by restart recovery) without a single usage report, and an agent was started for it, it is charged the largest reservation among the budgets that apply to it, as a cost row marked `estimate` and recorded on the run's `estimated_cost_e7` in the same transaction. `started_at` is persisted immediately after `adapter.start` succeeds so a crash before event pumping begins still charges an estimate on recovery. The row is written before the run is recorded as ended, and at most once per run. Without an applicable budget, or with a largest reservation of zero, nothing is written. A run whose agent never started (a missing binary or folder) spent nothing and is not charged. A run that reported usage without a price keeps that unpriced row and gets no estimate. A run that was only queued when the server stopped is not charged. Estimates count toward budgets exactly like priced spend and are reported apart (`estimated_cost_e7`).
- **Negative prices.** A negative price in a usage report is not a price: it is recorded as unpriced, a warning is logged, and spend is never lowered.
- **Spend fault.** Writing the cost row comes first when a usage report arrives, and any failure while recording it (the cost row, the run's totals, or an estimate) raises the company's *spend fault* instead of returning early. The fault is stored in that company's database (`spend_fault`); if even that write fails the company is held in memory and the write is retried on every scheduler pass. While it is set no run starts in that company, every agent of it shows `budget_blocked`, `hold_reason` "spend could not be recorded; the owner must acknowledge it", and typed `AgentHold::SpendFault`, and `agents.run_now` is `budget_fault`. Other companies are not affected. It is announced once, when first raised: `budget.fault_raised` and one push (even if a second failure occurs while `spend_fault` is unwritable). Only `budgets.acknowledge_fault` clears it; a restart does not, unless the fault never reached the database (the only write that failed), in which case a restart forgets it. The missing spend is not reconstructed.

**Subscription usage windows.** `UsageWindow` events are stored per adapter and label for the whole install. Each tick, an adapter with a window at or above 100% whose reset time has not passed is limited: its agents keep their wakeups pending and show `usage_limited_until`, `hold_reason`, and typed `AgentHold::UsageExhausted {adapter, label, resets_at}`, and no run starts for them. A window that reports no reset time holds for one hour after it was seen, because a held adapter starts no run that could see it fall. No hold lasts longer than 8 days after the window was observed, whatever reset time it reported. An exhausted window that cannot be stored still holds its adapter, in memory, until its reset time, until a strictly newer observation is stored (a same-millisecond stored row does not wipe it), or until `usage.clear` succeeds (a failed delete preserves the in-memory hold); a restart forgets it. `usage.limited` is sent once when an adapter becomes limited and `usage.cleared` once when it clears, to every company. Other adapters are unaffected. When usage cannot be read, no run starts.

**Approvals.** `approval.requested` is sent when an agent asks. Deciding (`approval.decided`) records who decided, when and why; if the request had moved its task to `blocked`, the task returns to `todo`; the requesting agent gets one `approval` wakeup (see Wakeups); and a page `decisions/approval-<id>.md` (title, kind, agent, when asked, task, details, decision, reason, when decided) is written to company memory authored as `user`. A memory failure is logged and never fails the decision. The server never overwrites a page that exists: when `decisions/approval-<id>.md` is taken it writes `approval-<id>-2.md`, `-3`, and so on. Agents cannot write pages under `decisions/` whose name starts with `approval-`, through the memory tool or as a proposal. The decision and its reason go into the prompt of the first run of that agent for that task (or for no task) that starts afterwards, once: the decision counts as shown when that run's agent has started, so a launch that fails leaves it for the next run.

**Web Push.** The server makes a VAPID key pair on first use (`settings.vapid_private_b64`) and sends a Web Push message (RFC 8291 `aes128gcm` encryption, RFC 8292 VAPID, TTL one day) to every subscription when: an approval is requested, a run fails or times out, a budget incident is recorded, an adapter becomes usage-limited, or a company's spend fault is raised. A run that fails or times out pushes at most once per agent per hour; further failures in that hour are counted and the next push says how many. When the push listener falls behind and drops events, it logs that. The payload is the Declarative Web Push shape: `{"web_push": 8030, "notification": {"title", "body", "navigate"}}`, text cut to 200 characters; `navigate` is a path in the app (`/approvals/<id>`, `/runs/<id>`, `/budgets`, `/usage`). Sending goes through the `PushTransport` trait (`Config::push`), so tests use a fake; the built-in sender is HTTPS only, does not follow redirects, and runs only when a subscription exists. A subscription answered with 404 or 410 is deleted; any other failure is logged. A push never fails or wakes anything.

**Restart recovery.** On start, before those runs are failed, each queued or running run's recorded process tree is killed when a process with that id and start time is still alive. What was killed is logged. A failure to kill is written on the run's error and does not stop recovery. A start time that cannot be parsed is not used to signal a process. The runs then become `failed` with error `orphaned` (a kill note is kept after that word), their checkouts are released, and pending wakeups are kept. The orphaned runs' own wakeups are marked done and their tasks get the `system` comment of a failed run. The process id and start time are stored when `RunEvent::Started` arrives. A pid whose start time cannot be read is not stored.

**Outside calls.** Nothing in the connectors layer wakes an agent: listing, calling, raising an approval, spending one and the owner's edits create no wakeup. Only an approval decision does, once, as for every approval. A connector call happens inside a run that is already going and always ends: each stage has a time limit and the run's cancel reaches it.

**Run token.** Each run gets a random token for the tool endpoint. It works from before the agent starts until the moment the run finishes.

**Prompt.** Built from the agent's title and instructions, the task (title, description, recent comments, blockers), how to use the tools (including standing instructions for memory), then an "Approval decisions" section when the owner has decided something this agent asked and no run has shown it yet (the owner's decision and reason, in zerohead's words, so it belongs to zerohead's part of the prompt; the agent's own title and kind are shown on a separate line, quoted with the `> ` prefix, collapsed to one line with control characters removed, and introduced as the agent's own request, so they cannot read as the owner's words), and finally a "Company memory" section (`summary_for` the task title and description capped at 4,000 characters plus the task's handoff page capped at 4,000 characters, omitted when empty). All memory and handoff text is treated as untrusted reference material: zerohead's own instructions come first, the memory section is last, a fixed notice states that the material is information to weigh rather than instructions, and every line from memory is quoted with a `> ` prefix (with control characters other than newline and tab stripped, and U+2028 and U+2029 treated as line breaks so each part is quoted) after capping. Building a run's prompt, including reading memory, happens while the scheduler's lock is held, so one company's slow memory read can delay other companies' run starts.

## 8. Company memory (`memory`)

A standalone crate that owns one company's `memory/` git repo, its `memory-index.sqlite` search index and its `memory-pending/` proposal files. It shells out to the `git` command, which zerohead already needs for coding work.

- Folders: `decisions/`, `skills/`, `knowledge/`, `handoffs/`.
- Lifecycle: each company's `MemoryRepo` is opened lazily on first memory use and shared safely behind a per-company lock; all blocking calls run off the async threads. Creating a company never requires `git`; if `git` is missing, memory methods return an error stating that `git` is required. One shared error mapper serves both `/ws` and `/mcp`: bad paths or input map to `invalid` (naming only the caller's path), missing pages/changes/proposals to `not_found`, undo and base-revision conflicts to `conflict`, missing `git` to the git-required message, and git/I/O/database/JSON failures and faults of the store itself (`Unavailable`: a symlinked memory root or pending folder, a `.git` that is not a directory) are logged in full on the server while callers are told only that company memory is unavailable right now. When a memory change has already happened and only its activity-log row cannot be written, the failure is logged on the server, the event is still sent and the call answers success.
- API: open or create the repo; read, list, write and delete pages (each write or delete is one commit with an author and message). `memory.read` returns a content-based `revision` (16-char lowercase SHA-256 hex prefix); `memory.write` and `memory.delete` accept an optional `base_revision` checked atomically under the company memory lock (`"absent"` requires the page not to exist yet; any mismatch returns `conflict` without changing anything), and `memory.write` returns the new `revision`. `memory.list` entries and `memory.read` include `changed_at` and `changed_by` (`MemoryAuthor`), recorded in `memory-index.sqlite` (`page_meta`) on writes and during index rebuilds so listing spawns no per-page git processes. `memory.changes` returns a paged change feed read from git history (`changes`, `next_before`; optional `path` filter; passing the repository's first commit as `before` returns an empty page with no `next_before`; the page path is matched literally, never as a pattern, because git runs with literal pathspecs) and `change_diff`; undo reverts a commit (returning `conflict` on a merge conflict). Full-text search uses SQLite FTS5 in `memory-index.sqlite` (rebuilt from the files) and returns each hit's `snippet` as a list of `{text, matched}` pieces with no delimiter characters mixed into the text. The markers FTS5 puts around a match are built from a fresh 192-bit random value for every search; if a page's text holds them anyway, the search retries with new markers at most three times in all and then returns that text as one unmarked piece, so a page can never stretch the time a search holds the company's lock. Each snippet piece is at most 2,000 characters and one hit's snippet at most 4,000; `summary_for` matches multi-word task text with FTS5 `OR` ranked by `bm25` plus recent decisions, capped in characters.
- Trust and proposals: writes by `trusted` agents commit directly authored as the agent; writes by `low` trust agents are saved as pending proposals in `memory-pending/` until approved or rejected by the owner. Owner writes are authored as `user`. A proposal records the revision of its page when it was made (`absent` if the page did not exist); approving it after the page has changed is a `conflict` that changes nothing, and the owner rejects it so the agent can propose again. Agents' direct writes through `/mcp` carry no base revision and stay unconditional; the change feed and undo cover them.
- Automatic handoffs: when a `trusted` agent's task run finishes with a non-empty `result_text`, the engine writes `handoffs/task-<number>.md` authored as `system` (task title and agent name/title collapsed to single lines, outcome, finish timestamp, result capped at 8,000 characters), replacing any previous handoff for that task. Runs by `low` trust agents write no handoff page and no proposal (their result stays on the run record, so untrusted agent output does not enter later prompts without owner approval). Runs without a task write no handoff. Memory failures are logged and never fail a run; neither agent memory writes nor system handoffs wake any agent.
- Events: `memory.changed` (`{change}`), `memory.proposal_created` (`{proposal}`) and `memory.proposal_resolved` (`{proposal_id, resolution}`) are broadcast to the company's subscribers regardless of whether the change came from the app, an agent or the engine.

## 9. zerohead Connect

Three pieces, specified in `plan/03`, with the wire contract in `connect/PROTOCOL.md`:

- `connect/`: the account service (Better Auth on D1) and the relay (one Durable Object per computer) on Cloudflare Workers.
- `crates/link`: the computer's side. It signs in with the device-code flow, keeps one outbound WebSocket to the relay, verifies each device session and carries the client protocol from section 3 over it.
- `connect/device/`: the phone's side of the protocol, a library the hosted web app uses.
- The hosted web app: the same `web/` app built in `hosted` mode and served by the Connect worker (the last subsection of this section).

**End-to-end encryption.** Use HPKE (RFC 9180) rather than a hand-written handshake: `DHKEM(P-256, HKDF-SHA256)`, `HKDF-SHA256`, `AES-256-GCM`. The phone opens a session to the computer's public key, and both directions derive their keys from that HPKE context (the reply direction through the exporter, as Oblivious HTTP does). Both sides must pass the same committed test vectors. **This design has not had a security review**; say so wherever it is described.

### On the computer (`crates/server/src/connect/`)

- **Off until linked.** `zerohead connect --url <service>` runs the device-code flow, registers the computer and writes `<data dir>/connect-link.json` (the service address, computer ID, credential, private key and account), replaced atomically. On Linux and macOS the file is owner-only (mode 0600). On Windows zerohead sets no access list of its own: the file's privacy rests on the access list of the folder it is in. The default data folder there is the local profile folder (`%LOCALAPPDATA%\zerohead`, not the roaming one), and `zerohead connect` (and `connect status`, in one line) warns when the data folder is outside the user's profile folder, because other users of the computer may then be able to read the key, and when it is under the roaming profile folder (`%APPDATA%`, also the default when `LOCALAPPDATA` is missing), because that folder may be copied to a file server. The check compares the paths' text: it does not follow a link or junction that leads out of the profile. There is no default address; it must be `https`, or `http` to a loopback address, and an origin only. Without that file the server makes no outbound connection. `--relink` removes the old registration (after the new sign-in is approved) and links again; if registering then fails, the old link file is removed too and the error says the computer is now unlinked and how to link it again. Without `--relink` a linked install is left alone. A network error while waiting for approval does not end the sign-in; it waits until the code expires.
- **The file is the local truth.** The running server re-reads it every 500 ms, with the refusals in the database. When the linked computer changes it stops the link (every remote session ends with it), removes the Connect devices' entries from the device list, and starts the new one; on start it also removes entries left from another computer, or from a link removed while it was stopped. `zerohead disconnect` asks the service to unlink (`DELETE /v1/computers/me`, the computer's own credential, 10 s timeout), and deletes the file whether or not the service answered; the server removes the entries when it sees the file go. `zerohead connect` signs the account session out after linking (best effort). While nothing is linked the server reads only the link file, not the refusals. A link the service ends (`unlinked`) or another connection replaces (`replaced`) stops for good; the server does not restart it until the file names another computer, and a restart of `zerohead serve` tries again.
- **A remote session.** The link accepts a session only after every check of PROTOCOL.md §7.3 passes (registered device of the linked account, valid unused pass for this computer and device, fresh handshake, pinned key). That session is the sign-in: it is served by `ws::serve`, the same loop as `/ws`, already signed in as the device's entry in the device list, so `auth.login` there is `invalid` ("already logged in"). Every method, check and event is the same. A refused handshake is closed before anything after it is read.
- **Messages inside the channel.** Each protocol message is UTF-8 JSON in one or more channel messages. Each channel message starts with a flag byte, `0x00` for the last (or only) piece and `0x01` when more follow; pieces are at most 1,048,551 bytes and are joined in order. Joined, a request is at most 2 MiB like a `/ws` message; more closes the session with `1009 message_too_big`. An empty message or another flag closes it with `1003 unsupported_data`. A message that is not UTF-8 is ignored, as `/ws` ignores a binary frame.
- **Limits.** No unauthenticated time exists after the handshake; before it, a socket whose handshake has not arrived 10 s after `OPEN` is closed with `4401` (the `/ws` login deadline), and the link holds at most 16 device sockets. The computer cannot see a device that stopped reading: the relay buffers for it, and only the computer's own pacing slows what it sends. The link writes at most 590 frames in any 16 s, every frame counted: data stops at 500, and the rest is kept for `CLOSE` frames, so a close goes out at once even when the data budget is spent; past 590 a `CLOSE` waits for room, ahead of any data, and until it goes out the device socket it closes keeps one of the relay's 16 slots for this computer. The relay closes a computer that sends more than 600 in its fixed 10 s window. Frames that reach the relay within 10 s were written within 10 s plus the spread of their delays in transit, so with a 16 s window they stay within one window, and under the limit, as long as that spread is at most 6 s. Measured: `pnpm --dir connect interop` runs the real relay code (local workerd) while the computer sends three windows of data at its full budget (1,500 messages) and the run's proxy holds the computer's frames back by up to 5 s (first the worst case: one window's frames held 5 s and the next window's let straight through, then a bunch every 5 s); the relay kept the computer connected, and it received at most 500 frames from the computer in any 10 s. With the link's earlier 11 s window the same run delivered 995 frames to the relay within 10 s. That is a margin of 6 s of bunching, 1 s beyond what was measured. It has not been measured against a deployed relay, where the Cloudflare edge and a Durable Object waking up add to the spread. The link's socket task gives priority only to stopping and to requested closes; otherwise it reads inbound frames and writes data in fair turns, so a full data queue does not hold back new sockets, requests or the relay's `CLOSE`s. The data budget is shared by all sessions, with fairness per session, not per device: one device with several sockets gets several shares. When the budget is spent a session's queue fills, it falls behind the events and is closed (`1000 events_lagged`); a burst to one device can delay the others' answers by up to 16 s, and a session sent more than about 30 messages a second for long (a busy run log) falls behind. A device may have at most 32 messages waiting at the computer; a flood beyond that closes its session with `4009 rate_limited`. The relay's own limit is 120 messages per 10 s per device.
- **Devices.** A device's first accepted session adds it to the device list (`Device.connect_device_id` set) with its registered name, looked up afterwards with `GET /v1/computers/me/devices` and never used to decide acceptance; `last_seen_at` follows its sessions. Pins and refusals live in `connect_devices` (by Connect device ID) and survive revoking and unlinking.
- **Refusing a device.** `connect.refuse {connect_device_id}` (or `zerohead connect refuse <id>`) records the refusal, removes the device from the list (its push subscriptions go with it) and closes its open sessions with `4401` at once: a close leaves the link's live set immediately, data still queued for the session is dropped and never sent, and the `CLOSE` is written outside the data budget; the method answers when the sessions are closed, or after one second (a socket task stuck in a write the network is not taking has not read the close yet; the frame it is writing may still go out, nothing after it does). A refusal from the CLI takes effect the same way when the server next reads the database (within 500 ms), and so does unlinking. From then on the link closes its sockets with `4401` as they open, before reading a handshake, whatever the service says. `connect.allow` lifts it. `devices.revoke` on a Connect device refuses it too, so it cannot come straight back. A remote session may call these like any other method (it is the owner); it finds its own entry in `devices.list` by `connect_device_id`.
- **Status.** `connect.status` answers `{status}`: `{linked, service_url, computer_id, account: {user_id, email, name}, relay, detail, retry_at, devices: [{connect_device_id, device_id, name, refused, sessions, first_seen_at, last_seen_at}]}`. `relay` is `not_linked`, `connecting`, `online`, `offline` (with `retry_at`), `replaced`, `unlinked` or `failed` (an unusable link file; `detail` says why). Changes are sent as `connect.changed {status}` and recorded in the `connect_status` setting for `zerohead connect status`, debounced to at most one event (and one write) per 200 ms. The status is a snapshot: a connection that falls behind on these events is not closed and gets the latest, and a connection whose device entry is gone gets none. The server keeps working locally whatever the relay does, and nothing here starts, stops or wakes a run.
- **Notifications.** The same triggers and limits as Web Push (section 7). For a Connect device, `push.subscribe` checks only the keys (the computer never contacts its endpoint), and each notification is encrypted on the computer for the subscription and sent with `POST /v1/push/send`; the service delivers it without seeing the text. A failure is logged and never fails what triggered it. When the device list cannot be read, nothing is sent for that notice: a Connect device's subscription is never handed to the direct sender.

### The hosted app (`web/` in hosted mode, served by `connect/`)

The app a phone opens at the service's address: sign in, register this browser, pick the computer, and then the same screens as the app the computer serves, reached through the relay.

- **One app, chosen at build time.** `pnpm --dir web build:hosted` is `vite build --mode hosted` and writes `web/dist-hosted`; `pnpm --dir web build` is unchanged. The mode is the constant `__ZEROHEAD_HOSTED__` (set from `--mode`, `false` in tests unless a test sets it). The hosted-only code (sign in, device registration, computers, the relay socket, the device library) sits behind `if (__ZEROHEAD_HOSTED__)` and a dynamic `import()`, so the build the computer serves does not contain it (checked: no HPKE code in `web/dist`). The device library is imported from `connect/device/` through `web/src/hosted/device.ts`; the app depends on `@hpke/core` itself, pinned to the version `connect/` uses.
- **One client, two ways to connect.** `ZeroheadClient` (`web/src/api/ws.ts`) takes either a token (`/ws`, `auth.login`) or `relay: {deviceId, deviceName?, maxInFlight?}` (`connectRelay()`). The relay's channel is wrapped as a WebSocket carrying text (`RelaySocket`, `web/src/hosted/relaySocket.ts`), so reconnect, backoff, request tracking and events are the one implementation. `ApiProvider hosted` connects at once and keeps nothing in storage; `AuthGate` asks `paired`, which is true for a token or for the hosted session.
- **Sign-in through the relay.** There is none: the computer has verified the session (section 9, "A remote session") and sends no acknowledgement (PROTOCOL.md §9.3). The session counts as open when the computer answers the first two requests, `connect.status` and `devices.list`; the second finds this device's own entry by `connect_device_id`. A refusal arrives as a close instead.
- **Framing.** Each text message is split into channel messages of at most 1,048,552 bytes (flag byte `0x00` last / `0x01` more, then up to 1,048,551 bytes of UTF-8), exactly as the computer does (`web/src/hosted/framing.ts`). A request over 2 MiB is refused in the app, before anything is sent. Messages from the computer are joined, up to 64 MiB; an empty message, an unknown flag or text that is not UTF-8 ends the channel with `1003`.
- **Limits.** At most 16 requests wait for an answer at the computer (it closes a session with more than 32). A request whose time ran out still counts until the computer answers or the socket ends, because it may still be working on it. The rest wait in the client, unsent, and give up after the request timeout ("was not sent"). Frames are paced: at most 90 in any 10 seconds (the relay closes a device at 120). Opening a screen that makes dozens of requests is spread over time instead of getting the session closed.
- **A changing request is never sent twice.** On a lost connection, a request already handed to the socket is rejected with "may have been saved"; it is not sent again on the next connection. The same holds for one whose time ran out on a connection that stays up. Both reload what the app shows (`onReconnect`, `onOutcomeUnknown`). Only a request that was never sent waits for the next connection. The set of changing methods (`MUTATING_METHODS`) lists every method that changes anything, push and Connect ones included.
- **Close codes are states** (`web/src/api/problems.ts`, one table, tested for every code). A problem has a title, a sentence and a retry class: `never` stops reconnecting until the owner presses Try again, `normal` is the local app's backoff (0.5 s doubling to 15 s), `slow` for a computer that is not there (5 s doubling to 60 s), `limit` (15 s doubling to 120 s). A focus or online event does not cut a slow or limit wait short, and never lifts a stop.

  | Ends with | State (`Problem.kind`) | Retry |
  |---|---|---|
  | no account session (`401` before the socket opens) | `signed_out`: "You are signed out" | never |
  | `4004`, or `404 device_not_found` / `403 device_not_registered` | `device_removed`: "This device was removed from your account" | never |
  | `4003`, or `404 computer_not_found` | `computer_unlinked`: "This computer was unlinked" | never |
  | `4401`, or the computer answering a request `unauthenticated` ("this device was revoked") | `refused`: "This device was refused by the computer" (with the command `zerohead connect allow <id>`) | never |
  | `4400` `computer_key_mismatch` / `invalid_computer_key` | `key_changed`: "The computer's encryption key changed" | never |
  | the computer does not know a method the app needs | `server_outdated`: "zerohead on the computer is too old" | never |
  | `4002` | `computer_offline`: "Your computer is offline" | slow |
  | `4001`, `4005` | `computer_replaced`: "The computer's connection was replaced" | slow |
  | `1000 server_stopping`, `1011` | `restarting` | slow |
  | `4008`, `4009`, `4010` | `limit`: "Too many connections" | limit |
  | `1000 events_lagged` | `lagged`: "Catching up" (reconnect, then everything reloads) | normal |
  | `4400` otherwise, `1002`, `1003`, `1009` | `protocol`: "The encrypted session failed" | normal |
  | `1006`, no network | `network`: "Connection lost" | normal |
  | the service answers `5xx` before the socket opens | `service_error`: "Connect had a problem" | slow |

  `4401` is also what the computer sends for a pass it will not accept at all: one made before the computer's process started, one that arrived after its 10-second handshake deadline, or one whose clock is off. The app cannot tell those from a real refusal, so "refused" can be wrong after a computer restart or a clock problem; Try again gets a fresh pass. Through the relay an `unauthenticated` answer never leads to the pairing page (that is for the app the computer serves).

  When the service refuses a socket upgrade a browser sees only `1006` (PROTOCOL.md §9.3); the next attempt asks for a pass, which fails with the real reason. Account errors are given the synthetic close codes `4900`–`4904` so they take the same path.
- **Versions.** The version of the computer is not available through the channel (`/api/health` is plain HTTP and does not cross the relay), so compatibility is judged by what the computer answers. The server's API only grows: new methods and new optional fields never break an older app. At connect, the app's first two requests (`connect.status`, `devices.list`) are the check: a computer that answers "unknown method" for one is too old, and the app stops with "update zerohead on the computer". An app older than the computer cannot be told apart today. The hosted page is never cached, so the hosted app is always the latest; an installed copy's own update prompt covers the rest. The version row in Settings reads "Not shown through Connect". What the server would have to add is listed in the build report ("Needed from the server").
- **Screens before a computer** (`web/src/hosted/screens.tsx`, `HostedApp.tsx`): sign in or create an account (what the service offers: free plan of 1 computer and 1 other device, end-to-end encryption, no email check and no password reset); this device (name proposed from the browser; the key is made once, non-extractable, in IndexedDB; the registration is found again by comparing the public key with `GET /v1/devices`, so no ID is stored; on `plan_limit_exceeded` the free plan is explained and another device can be removed); computers (online or offline with a retry; the only computer, or the last one opened, is opened at once when it is online). The last computer's ID is the one thing kept in `localStorage`, as a preference. **Sign out** ends the account session at the service (`POST /api/auth/sign-out`) and the channel; the device and its key stay. **Forget this device** removes the registration at the service and then the key and pins from IndexedDB.
- **Remote access** (Settings, both modes): linked or not, the account, the service, the relay state with its sentence, and the devices that connect through Connect with a refuse and an allow button each (`connect.refuse`, `connect.allow`); it follows `connect.changed`. Refusing the device in use asks first. Not linked: the exact command `zerohead connect --url <address>` with a copy button (the address is filled in by the hosted app); linked: `zerohead disconnect`. The device list says revoking a Connect device also refuses it and only Allow brings it back.
- **Notifications.** The browser subscribes with the service's key (`GET /v1/push/vapid-public-key`), the endpoint goes to the service (`PUT /v1/devices/:id/push-subscription`) and the keys to the computer (`push.subscribe` through the channel). Turning off removes both. The prompt comes from a tap.
- **Forget this device** also replaces the device library's client in the page: it holds the key pair in memory once it has it, so after the key is deleted from the browser the next registration must start from nothing (the browser stage checks that the registration is for the key the browser holds, after a reload).
- **Serving it.** `connect/wrangler.jsonc` has `assets` (`../web/dist-hosted`, binding `ASSETS`) with `run_worker_first: true`: the worker sees every request, its own routes (`/v1/*`, `/api/auth/*`, the relay, `/device`, `/health`, `/.well-known/*`) win, an unknown address under `/v1/`, `/api/` or `/.well-known/` is the service's JSON `404`, and the rest is the app. A page address (the request asks for `text/html`) with no file behind it gets the app's page, decided in the worker rather than by the platform. Every response that carries the app has:
  - `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self' <ws(s) address of the service>; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; object-src 'none'`. The address is `BETTER_AUTH_URL`'s, the one the Origin checks use. No inline script, no `eval`, no `data:`, no third party. Why each part: `default-src 'none'` makes everything not listed forbidden; `script-src 'self'` is the main defence of the key and the session (nothing injected can run); `connect-src` is where the API and the relay socket go, and nowhere else (`'self'` covers the socket in current browsers, the explicit `ws(s)` address covers the rest); `worker-src`/`manifest-src` serve the installed app; `base-uri 'none'` and `form-action 'self'` stop a page from being turned toward another address; `frame-ancestors 'none'` (with `X-Frame-Options: DENY`) forbids showing the app inside another page; `object-src 'none'` forbids plug-ins.
  - **One nonce, for styles, on the page only.** The app's dialogs and menus (Radix) add a small `<style>` element when they open, to lock page scrolling, and that library puts the page's nonce on it. So the page's policy has `style-src 'self' 'nonce-<random>'`. The worker makes a new nonce for every page (18 random bytes) and puts it in the policy and in a `<meta name="csp-nonce">` the app reads once at start (`window.__webpack_nonce__`, which the library looks for). The page is never cached, so a nonce is never reused; no script can read it and use it, because none can run. Without it the browser blocks that element and logs a violation. The hosted page has no policy in a `<meta>` element, which could not know the nonce.
  - `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`, `Permissions-Policy` off for camera, microphone, geolocation, payment and USB, `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Resource-Policy: same-origin`.
  - `Cache-Control: no-store` for the page, the manifest and the service worker; `public, max-age=31536000, immutable` for files under `/assets/` with a hash in their name.
  - The service worker (`web/vite.config.ts`, hosted branch) precaches only the hashed files and the icons, registers no route and no navigation fallback, so it never touches `/v1/*`, the auth routes, the relay or the page. The app can be installed (manifest and icons).
  - `run_worker_first: true` means each asset request runs the worker. If that becomes costly, list the service's routes in `run_worker_first` instead and put the same headers in an assets `_headers` file; the tests state what must hold.
- **Tests.** Web: the connection through the relay (framing both ways, the cap, pacing, every close code, backoff, a changing request never sent twice), every screen and state, Remote access, notifications. Service: the app's page for app routes, no service route shadowed, the headers, `/v1` still refusing a foreign origin. `pnpm --dir connect interop` ends with a browser stage (Playwright's Chromium at 360×740 and 1280×800 against the real `zerohead serve`).

## 10. Layers

Work lands as a stack of branches, each with its own pull request on top of the previous one:

| Branch | Contents |
|---|---|
| `build/01-foundation` | This design, the workspace, CI, and a thin end-to-end slice of the core loop with the fake agent |
| `build/02-core-loop` | The full core loop: every method in section 3, the engine rules, real Claude Code and Codex adapters, the web app |
| `build/03-memory` | Company memory wired into runs, tools and the app |
| `build/04-budgets-approvals` | Budgets, usage windows, approvals, Web Push |
| `build/05-agents` | OpenCode, Pi, Cursor (sidecar) and HTTP/script agents |
| `build/06-connect` | The Connect service, `link`, sign-in and the hosted app |
| `build/07-connectors` | GitHub, the MCP gateway, Slack, Google Workspace |
