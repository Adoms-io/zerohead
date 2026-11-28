# 05 — Technical Design (First Build)

The contract every contributor builds against: directory ownership, shared formats, the client protocol, the agent adapter interface, the engine's rules and the storage schema. `plan/03` and `plan/04` say *what* to build; this file says *how the pieces fit*.

If you need to deviate, change this file in the same commit and say why in `plan/06-build-log.md`.

## 1. Repository layout

```text
Cargo.toml          workspace, members = ["crates/*"]
crates/
  core/             zerohead-core        domain types, IDs, errors, RPC and event types. No IO.
  store/            zerohead-store       SQLite: install database, per-company databases, migrations, queries
  runner/           zerohead-runner      process spawning, platform module, agent adapters, run event stream
  memory/           zerohead-memory      company memory: Markdown in git, search index, change feed, undo
  engine/           zerohead-engine      wakeups, scheduler, task checkout, run lifecycle, budgets, approvals
  server/           zerohead-server      HTTP + WebSocket API, agent tool endpoint (MCP), pairing, static web app
  link/             zerohead-link        zerohead Connect client: relay socket and end-to-end encryption
  cli/              zerohead             the binary: serve, pair, status, connect
  fake-agent/       zerohead-fake-agent  test-only fake agent CLI
web/                React PWA (pnpm)
connect/            Connect service: accounts and relay (TypeScript, Cloudflare Workers)
sidecar/            TypeScript sidecar for SDK-only agents (Cursor)
```

Dependency direction: `core` ← `store` ← `engine` ← `server` ← `cli`. `runner`, `memory` and `link` depend on nothing in the workspace except, optionally, `core`. `engine` uses `store`, `runner` and `memory`.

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
| Unsafe | Only inside `runner::platform`. |
| Paths | Never built by string concatenation. Use `Path`/`PathBuf`. |
| Dependencies | Permissive licences only (MIT, Apache-2.0, BSD, ISC, Zlib). |
| Naming | The product is `zerohead`. No Paperclip names anywhere. |
| TypeScript types | Generated from `core` with `ts-rs` into `web/src/api/generated/`, and committed. CI fails if they are stale. |
| Web | pnpm, React 19, Vite, Tailwind v4, TypeScript strict, vitest. |

### Tests

- Unit tests sit next to the code; integration tests in `crates/<name>/tests/`.
- The end-to-end gate is `crates/server/tests/e2e.rs`: start the server on a random port with a temp data directory, pair a device, create a company, an agent and a task, let a heartbeat run the fake agent, read the streamed run log, and see the task finish. Every layer of the stack must keep it green.
- **No test may run a real agent CLI or touch the network.** Tests use `zerohead-fake-agent`.
- No test or dev script may leave a server or agent process running.

### Configuration

| Setting | Env var | Default |
|---|---|---|
| Data directory | `ZEROHEAD_HOME` | The platform data directory + `zerohead` (`dirs::data_dir()`) |
| Listen address | `ZEROHEAD_BIND` | `127.0.0.1` |
| Port | `ZEROHEAD_PORT` | `4747` |
| Scheduler tick | `ZEROHEAD_TICK_MS` | `2000` |
| Concurrent runs | `ZEROHEAD_MAX_RUNS` | `2` |

Data directory layout:

```text
<data dir>/
  instance.sqlite
  companies/<company-id>/
    company.sqlite
    memory/                 git repo of Markdown pages
    memory-index.sqlite     search index, rebuilt from memory/
    runs/<run-id>.ndjson    one run's event log
```

## 3. Client protocol

One WebSocket at `/ws` carries everything the app needs, as JSON text frames. The same messages later travel through the Connect relay, encrypted, so nothing in the protocol may depend on HTTP features.

```text
request    {"id":"7","method":"tasks.create","params":{…}}
success    {"id":"7","ok":true,"result":{…}}
failure    {"id":"7","ok":false,"error":{"code":"not_found","message":"…"}}
event      {"event":"task.updated","company_id":"…","seq":42,"data":{…}}
```

- The first request must be `auth.login {token}`. Anything else first fails with `unauthenticated`.
- Methods are `noun.verb`. Each has a params struct and a result struct in `core::rpc`.
- Events arrive after `events.subscribe {company_id}`. `seq` increases per connection.
- Error codes: `unauthenticated`, `forbidden`, `not_found`, `invalid`, `conflict`, `budget_exceeded`, `internal`.

Plain HTTP is only for what a WebSocket can't do:

| Route | Purpose |
|---|---|
| `GET /api/health` | `{"ok":true,"version":"…"}` |
| `POST /api/pair` | `{code, device_name}` → `{token, device_id}` |
| `POST /mcp` | Tool endpoint for running agents (section 6) |
| `GET /*` | The web app |

### Pairing

- `zerohead pair` (and first start) prints a one-time code, valid for 10 minutes, and a URL `http://localhost:<port>/pair#code=<code>`.
- The app posts the code to `/api/pair` and stores the returned device token. The server stores only a SHA-256 hash of the token.
- Devices can be listed and revoked.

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

Events: `company.created`, `company.updated`, `project.created`, `project.updated`, `agent.created`, `agent.updated`, `task.created`, `task.updated`, `comment.created`, `run.started`, `run.event`, `run.finished`.

## 4. Domain model

Enums:

| Enum | Values |
|---|---|
| `TaskStatus` | `backlog`, `todo`, `in_progress`, `in_review`, `blocked`, `done`, `cancelled` |
| `TaskKind` | `work`, `chat`, `routine_run` |
| `RunStatus` | `queued`, `running`, `succeeded`, `failed`, `cancelled`, `timed_out` |
| `AdapterKind` | `claude_code`, `codex`, `opencode`, `cursor`, `pi`, `http`, `process` |
| `AgentStatus` | `active`, `paused` |
| `WakeReason` | `assignment`, `comment`, `schedule`, `manual`, `approval` |
| `Actor` | `user`, `system`, or `agent:<agent id>` |

Install database (`instance.sqlite`): `companies`, `devices`, `pairing_codes`, `settings`.

Company database (`company.sqlite`), one per company, so no table has a company ID column:

| Table | Key columns |
|---|---|
| `projects` | `id`, `name`, `path` (working folder), `environment` (`local` for now) |
| `agents` | `id`, `name`, `title`, `reports_to` (agent id or null), `adapter` (kind), `adapter_config` (JSON), `status`, `heartbeat_interval_s` (null = only when woken), `instructions` |
| `tasks` | `id`, `number` (1, 2, 3 … per company), `title`, `description`, `status`, `kind`, `priority`, `project_id`, `assignee_agent_id`, `parent_task_id`, `created_by` (actor), `checkout_run_id`, `status_version` |
| `task_blockers` | `task_id`, `blocked_by_task_id` |
| `task_comments` | `id`, `task_id`, `author` (actor), `body` |
| `wakeups` | `id`, `agent_id`, `task_id` (or null), `reason`, `status` (`pending`, `claimed`, `done`), `run_id` |
| `runs` | `id`, `agent_id`, `task_id` (or null), `status`, `started_at`, `finished_at`, `exit_code`, `error`, `session_id`, `result_text`, `input_tokens`, `output_tokens`, `cost_e7` |
| `activity` | `id`, `actor`, `action`, `entity_type`, `entity_id`, `details` (JSON) |

Every table also has `created_at`, and `updated_at` where rows change. Agents form a strict tree through `reports_to`. Migrations are numbered SQL files applied in order, tracked with `PRAGMA user_version`. Later layers add tables with new migrations; nobody edits a migration that has shipped in an earlier layer.

## 5. Agent adapters (`runner`)

The runner knows nothing about tasks or companies. It starts one agent process for one prompt and reports what happens.

```rust
pub struct RunSpec {
    pub run_id: String,
    pub adapter: AdapterKind,
    pub config: serde_json::Value,     // adapter-specific: command override, model, extra args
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

- Every adapter accepts a `command` override in `config`. Tests point the `claude_code` adapter at `zerohead-fake-agent`, which speaks Claude Code's stream format, so the real parser is exercised without a real agent.
- `runner::platform` owns the OS differences: killing a process tree (Job Objects on Windows, process groups elsewhere), and finding a shell (Git Bash if installed, otherwise PowerShell, on Windows). Prefer the `process-wrap` crate over hand-written code.
- A timeout or cancel kills the whole tree and still ends the stream with `Finished`.
- `crates/runner/ADAPTER-NOTES.md` and `crates/runner/tests/fixtures/` hold the real CLI flags and captured output the parsers are written against.

## 6. Agent tools (`/mcp`)

Running agents reach zerohead through one MCP endpoint, `POST /mcp`, with a bearer token minted for that run and valid only while it runs. Agents never get the device token.

Core-loop tools: `task_get`, `task_list_mine`, `task_comment`, `task_set_status`, `task_create`.

Rules the server enforces, because model output is an untrusted claim:

- An agent may read and change only tasks assigned to itself or to agents below it in the tree.
- `task_create` may assign only to itself or a direct report.
- `task_set_status` to `done` fails while the task has open blockers.
- Every tool call is written to `activity` with the run's ID.

Later layers add `memory_search`, `memory_read`, `memory_write`, `memory_list` and `approval_request`.

## 7. Engine rules

**Wakeups.** A wakeup for an agent is created when:

- a task is assigned or reassigned to it (`assignment`);
- someone else comments on a task assigned to it (`comment`);
- the user runs it by hand (`manual`);
- its heartbeat interval elapses (`schedule`);
- an approval it was waiting on is decided (`approval`).

Pending wakeups for the same agent and task collapse into one.

**Scheduler.** Every tick: for each active agent with pending wakeups and no running run, while fewer than the concurrent-run limit are active, claim its wakeups, create a run, check the task out, build the prompt, start the adapter, and pump events to the run's NDJSON log and to subscribers.

**Checkout.** A task is checked out with one atomic update that succeeds only if `checkout_run_id` is null. The checkout is released when the run finishes, whatever the outcome.

**Runaway protection.** These rules exist so a bug can never burn a user's subscription overnight:

- A finished run never wakes its own agent. An agent's own comments and status changes create no wakeup for itself.
- A failed run is not retried automatically. It leaves a `system` comment on the task.
- Each agent may start at most 12 runs per hour. Past that the agent is paused and the pause is written to `activity`.
- A run is killed after 30 minutes by default (`timed_out`).

**Restart recovery.** On start, runs still marked `queued` or `running` become `failed` with error `orphaned`, their checkouts are released, and pending wakeups are kept.

**Prompt.** Built from the agent's title and instructions, the task (title, description, recent comments, blockers), and how to use the tools. Later layers add the memory summary.

## 8. Company memory (`memory`)

A standalone crate that owns one company's `memory/` git repo and its search index. It shells out to the `git` command, which zerohead already needs for coding work.

- Folders: `decisions/`, `skills/`, `knowledge/`, `handoffs/`.
- API: open or create the repo; read, list and write pages (each write is one commit with an author and message); a change feed read from git history; undo by reverting a commit; full-text search (SQLite FTS5 in `memory-index.sqlite`, rebuilt from the files); a short summary of the pages most relevant to a piece of text, capped in size.
- Changes proposed by low-trust agents are stored as pending and only committed when approved.

## 9. zerohead Connect

Three pieces, specified in `plan/03`:

- `connect/`: the account service (Better Auth on D1) and the relay (one Durable Object per computer) on Cloudflare Workers.
- `crates/link`: the computer's side. It signs in with the device-code flow, keeps one outbound WebSocket to the relay, and carries the client protocol from section 3 over it.
- `web/`: the phone's side, in the same web app.

**End-to-end encryption.** Use HPKE (RFC 9180) rather than a hand-written handshake: `DHKEM(P-256, HKDF-SHA256)`, `HKDF-SHA256`, `AES-256-GCM`. The phone opens a session to the computer's public key, and both directions derive their keys from that HPKE context (the reply direction through the exporter, as Oblivious HTTP does). Both sides must pass the same committed test vectors. **This design has not had a security review**; say so wherever it is described.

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
