# 09 — Terminal UI

Design and milestone plan for zerohead's terminal UI (`zerohead tui`): every screen the web app has, usable over SSH without a browser.

## 1. Library

**Choice:** `ratatui` `0.30.2` (MIT, `default-features = false, features = ["crossterm"]` so unused `termwiz` / `termina` backends and `ratatui-macros` are excluded from `Cargo.lock`) with `crossterm` `0.29.0` (MIT, `event-stream` feature for async key/resize events alongside `tokio`).

- **Why:** `ratatui` + `crossterm` is the standard Rust terminal stack, works natively on Linux, macOS and Windows with no C dependencies, ships `TestBackend` for deterministic headless rendering tests, and supports `unsafe_code = "deny"` in our crate (`ratatui::init()` / `ratatui::restore()` handle raw mode, alternate screen and panic cleanup without unsafe code in `zerohead-tui`).
- **Licences:** `ratatui` (`0.30.2`) and `crossterm` (`0.29.0`) are both MIT. Every transitive dependency they add is permissive (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0), matching `plan/05` §2.
- **Binary-size cost:** Measured on the unstripped debug `zerohead` binary (no `--release` build run in this milestone): `68,273,648` bytes (~65.1 MiB) before adding `zerohead-tui` vs `77,263,256` bytes (~73.7 MiB) after (`+8,989,608` bytes, ~+8.6 MiB unstripped debug including DWARF info). Because `ratatui` and `crossterm` are pure Rust with no assets or native libraries, the stripped release impact is expected to be roughly 0.4–0.8 MiB.

## 2. Where it lives

- **New crate:** `crates/tui` (`zerohead-tui`), added to the workspace in `Cargo.toml`.
- **Entry point:** `zerohead tui` subcommand in `crates/cli` (inherits the global `--home`, `--bind` and `--port` flags).
- **Dependency direction:** `zerohead-tui` depends on `zerohead-core` (protocol types) and `zerohead-store` (only for local pairing via `instance.sqlite`), plus `ratatui`, `crossterm`, `tokio`, `tokio-tungstenite`, `futures-util`, `ureq`, `serde`, `serde_json`, `thiserror`, `tracing` and `jiff` (the device's local offset only; Rust std has no time zone). It does not depend on `server`, `engine`, `runner` or `memory` (only as `dev-dependencies` in integration tests). `crates/cli` depends on `zerohead-tui`.
- **Room for multiple computers (later):** Connection details are wrapped behind a `Target` enum (`Target::Local { home, addr }` today; `Target::Remote` later when the local server remembers other computers). The sidebar header reserves a computer label line (`This computer`) and `C` is reserved for switching computers once that feature lands.

## 3. Signing in to local `/ws`

The server requires the first message on `/ws` to be `auth.login {token}` within 10 seconds (`crates/server/src/ws.rs`). To sign in on the same computer without a browser:

1. **Saved credential:** `zerohead tui` reads `<data dir>/tui-device.json`, holding `{"device_id": "…", "token": "…"}`.
2. **Reuse first:** If the file exists, the TUI connects to `ws://<addr>/ws` and sends `auth.login {token}`.
3. **Auto-pair on first run or revocation:** If `<data dir>/tui-device.json` is missing, or if `auth.login` returns `unauthenticated` (for example, the device was revoked in Settings):
   - First verify `<data dir>/instance.sqlite` already exists (so a typo in `--home` never silently creates an empty database).
   - Open `Store::open(&home)` directly (SQLite WAL mode supports concurrent access with the running server, just like `zerohead pair`), create a short-lived one-time pairing code (60 seconds), and immediately redeem it via `POST http://<addr>/api/pair` with `{"code": code, "device_name": "Terminal (<hostname>)"}` (trimmed to 1–100 chars).
   - Redeeming over `POST /api/pair` instead of inserting directly into `devices` proves that the server listening at `<addr>` is actually backed by `<data dir>`. If a different server runs on `--port`, `/api/pair` returns `unauthenticated` and `zerohead tui` exits with a clear mismatch message rather than leaving an orphan device.
   - Save the returned `device_id` and `token` to `<data dir>/tui-device.json`, then log in over `/ws`.
4. **Permissions and secrecy:**
   - `<data dir>/tui-device.json` is a credential. On Unix it is written atomically via `<data dir>/tui-device.json.tmp` created with mode `0600` and renamed into place (matching `connect-link.json`). If an existing file has wider Unix permissions on load, `zerohead tui` tightens it back to `0600` on the opened file. If that tighten fails, the credential is not used.
   - On Windows it relies on the per-user `%LOCALAPPDATA%\zerohead` directory ACL, matching `connect-link.json` and `connector.key`.
   - The token is never printed, logged or shown in `Debug` output.
   - If the server is not running at `<addr>`, `zerohead tui` prints a plain message ("Cannot reach the zerohead server at http://… Make sure `zerohead serve` is running.") and exits without modifying the data directory.

## 4. Screen map and keys

### Global keys

| Key | Action |
|---|---|
| `1` / `2` / `3` / `4` | Switch to **Home**, **Tasks**, **Team**, **Memory** |
| `m` | Open/close **More** menu (`5` Runs, `6` Projects, `7` Spending, `8` Connectors, `9` Activity, `0` Approvals, `,` Settings) |
| `c` | Switch company (when more than one company exists) |
| `C` | Reserved for switching computer (later) |
| `j` / `k` or `↑` / `↓` | Scroll / move selection |
| `Enter` | Open selected item or trigger selected action |
| `Esc` / `Backspace` | Close overlay or go back |
| `r` | Reload current screen from the server (read-only; never starts or retries a run) |
| `?` | Toggle keybindings help |
| `q` / `Ctrl-C` | Quit |

### Every web screen mapped to the terminal

| Web screen (`web/src/pages/`) | Terminal screen | Actions & keys | Rules preserved |
|---|---|---|---|
| `FirstCompanyPage` | **Create first company** (shown when `companies.list` is empty) | Type name, `Enter` → `companies.create` | No sidebar until a company exists |
| `PairPage` | Replaced locally by auto-pair (§3); later: **Enter pairing code** for remote computers | Enter code when connecting to a remote computer without local DB access | Token never echoed |
| `HomePage` | **Home** (`1`) | View state sentence, needs cards (top 3; `e` toggles Show all N), Running now + live step, Finished today; M2 adds `a` Approve (opens confirmation), `b` Raise budget, `k` Acknowledge spend fault (opens confirmation), `n` New task, `Enter` open item | Approve opens confirmation modal (like `ApproveSheet`), never decides on one press; never calls `runs.mark_seen` |
| `TasksPage` | **Tasks** (`2`) | Sentence title, filter tabs (`f`: Open / Waiting on you / Finished / All) + status/agent/project filters (`F`), cost column (`costs.by_task` at API level ≥ 3), `n` New task, `Enter` open task | Never calls `runs.mark_seen`; one `costs.by_task` call for the list |
| `TaskDetailPage` | **Task detail** | Crumb, meta, pending approval card (`a` opens Approve confirmation, `l` Look first), "What happened" plain sentences, `g` raw log, `i` changed files / memory pages, comment input (`w`, `Enter` sends `tasks.comment` with explicit warning "Sending this wakes `<Agent>`"), `d` Details drawer (edit fields, `R` Run now once, blockers, sub-tasks, runs) | Calls `runs.mark_seen` for this task's unseen failed runs on open, matching `useMarkFailedRunsSeen` |
| `AgentsPage` | **Team** (`3`) | Org tree outline with agent state lines, `n` New agent (step-by-step onboarding at API level ≥ 6 with `introduce: true`, or full form), `R` Run now (once per press, blocked with notice if tool not connected), `Enter` open agent | Same connected-harness check; no auto-retry |
| `AgentDetailPage` | **Agent detail** | Role, instructions (with author/date), adapter & settings, budget, recent runs, `e` edit settings/instructions, `p` pause/resume, `R` Run now, `n` create task for agent | `env` and `headers` values shown as `[set]`, never revealed |
| `MemoryPagesPage`, `MemoryPageViewPage`, `MemoryNewPage`, `MemorySearchPage`, `MemoryChangesPage`, `MemoryProposalsPage` | **Memory** (`4`) with sub-views (`p` Pages, `/` Search, `h` History/Changes, `v` Proposals) | Read Markdown, `n` new page / `e` edit (`$EDITOR` or inline editor), `x` delete (confirmation), search via `memory.search`, view commit diff & `u` Undo (confirmation), review proposals (`a` Approve / `d` Reject, both with confirmation) | No unconfirmed destructive changes |
| `RunsPage` | **Runs** (`m` → `5`) | Filter by agent/task/status, list newest first, `Enter` open run | Never calls `runs.mark_seen` on the list |
| `RunDetailPage` | **Run detail** | Plain-sentence summary + `g` toggle raw log, live streaming `run.event` tail, `x` Cancel run (confirmation) | Calls `runs.mark_seen` when opened for an unseen failed run; never elsewhere |
| `ProjectsPage` | **Projects** (`m` → `6`) | List projects with paths, `n` create, `e` rename/update path | Plain rows |
| `BudgetsPage`, `CostsPage`, `UsagePage` | **Spending** (`m` → `7`) with sub-tabs (`1` Budgets, `2` Costs, `3` Usage) | Spend fault banner (`k` Acknowledge with confirmation), set/delete company & agent budgets (delete with confirmation), incidents log; costs by agent/day & period; usage windows + `x` Clear window (confirmation) | Integer `$0.0000001` money formatting; unpriced usage never shown as `$0.00` |
| `ConnectorsPage`, `ConnectorDetailPage` | **Connectors** (`m` → `8`) | Presets + list, `n` add preset/custom (masked credential input), `t` Test (`connectors.test`), toggle per-tool approval, `g` grant/revoke agents, call log, `x` delete (confirmation) | Credentials never echoed or returned |
| `ActivityPage` | **Activity** (`m` → `9`) | Newest-first audit log with load-more paging | Read-only |
| `ApprovalsPage`, `ApprovalDetailPage` | **Approvals** (`m` → `0`) | Pending & decided lists, full details + external action arguments, `a` Approve / `d` Reject (confirmation modal with optional reason) | Exact two-step confirmation parity with `ApproveSheet` / `ApprovalDecision` |
| `SettingsPage`, `AgentToolsPage` | **Settings** (`m` → `,`) with **Agent tools** sub-screen (`t`) | Connection status, server version, paired devices + `x` revoke (confirmation), Connect status + pairing (`connect.pair_start`, refuse/allow/remove), Agent tools (`harness.list`, `c` check, `i` install with confirmation, `o` connect, `d` disconnect with confirmation) | Browser-only controls (Web Push subscribe, browser light/dark toggle) are noted as web-only and omitted |

### Safety invariants

- **Explicit confirmation:** Approve, Decline/Reject, Acknowledge spend fault, Cancel run, Delete (page, budget, connector), Revoke device, Undo memory change, Clear usage window, Install/Disconnect harness all require a dedicated confirmation step before sending the RPC.
- **No accidental wakes or retries:** Nothing in `zerohead-tui` starts, retries or wakes a run automatically. Only the explicit user actions that correspond to the web app's buttons call `agents.run_now`, `tasks.create` (with assignee), `tasks.comment`, `approvals.decide`, or `agents.create {introduce: true}` — strictly once per confirmed press.
- **Strict `runs.mark_seen` boundary:** `runs.mark_seen` is called only when opening `RunDetail` for a failed run or `TaskDetail` for a task with unseen failed runs, and only when `server.api_level >= 2`. Home, Tasks list, Runs list, and sidebar focus never call it.

## 5. Look (`DESIGN.md` in a terminal)

Stone, water and light — quiet, dark, flat, with no red, green or blue.

### Colour mapping

| Role (`DESIGN.md`) | True colour (`COLORTERM=truecolor\|24bit`) | 256-colour (default over SSH) | `NO_COLOR` / `TERM=dumb` |
|---|---|---|---|
| `stone-page` (working) | `#191917` | `234` | `Reset` |
| `stone-side` (working) | `#141412` | `233` | `Reset` |
| `stone-raised` (working) | `#272623` | `235` | `Reset` |
| `quiet-page` / `side` / `raised` | `#16171a` / `#111215` / `#242529` | `234` / `233` / `235` | `Reset` |
| `needs-page` / `side` / `raised` | `#1b1a17` / `#151412` / `#292723` | `234` / `233` / `235` | `Reset` |
| `stopped-page` / `side` / `raised` | `#111214` / `#0c0d0f` / `#1f2023` | `233` / `232` / `234` | `Reset` |
| `stone-current` (active nav item) | `#2c2b28` | `236` | `REVERSED` |
| `stone-line` (hairline divider) | `#3d3b37` | `238` | `DIM` |
| `text` | `#ece7dc` | `254` | `Reset` |
| `text-secondary` | `#c2bcaf` | `250` | `Reset` |
| `text-muted` | `#a8a295` | `247` | `DIM` |
| `water` (running indicator **only**, never text) | `#9fcdc4` | `116` | `BOLD` glyph only |
| `light` (amber — **only** what needs the owner) | `#e9a43e` | `214` | `BOLD + UNDERLINED` |

### Rules enforced in code

- **One-colour rule:** `light` (amber) is used exclusively for what needs the owner (`Needs`/`Stopped` state underline, Home needs count, waiting/held agent lines, unseen failed runs, amber running line).
- **Water is never text:** `water` is used only on the running line's moving segment (`┃`), the brand mark's dot, and running agent dots (`●`). The words beside them use `text` or `text-secondary`.
- **No red, green or blue:** Seen failures use plain text with an alert glyph (`▲`) and the word `"Failed"`. Completed items are plain text.
- **Four agents' states:** `Stopped` > `Needs` > `Working` > `Quiet`. The state selects the subtle surface tint, the Home title sentence, and the running line (still stone `│` when quiet; stone `│` with a 2-cell water `┃` travelling down it while running; amber `│` when needs/stopped, with the travelling water `┃` if an agent is still running). Setting `ZEROHEAD_NO_MOTION=1` freezes the moving segment while keeping the state visible in glyphs and words.

## 6. Live updates

- After `auth.login`, `zerohead tui` loads `companies.list`, selects the first company, sends `events.subscribe {company_id}`, and fetches the initial snapshot (`agents.list`, `approvals.list {status: pending}`, `memory.proposals`, `budgets.list`, `runs.list {limit: 100}`, `runs.list {unseen_failed: true, limit: 500}` at API level ≥ 2, `tasks.list`, `projects.list`, `memory.list`, `costs.summary`, `costs.by_task` at API level ≥ 3, plus `harness.list` / `harness.waiting` at API level ≥ 4, and `runs.log` for active runs).
- Incoming `EventFrame` messages (`company.*`, `agent.*`, `task.*`, `run.started`, `run.updated`, `run.finished`, `run.event`, `approval.requested`, `approval.decided`, `memory.changed`, `memory.proposal_created`, `memory.proposal_resolved`, `budget.incident`, `budget.fault_raised`, `budget.fault_cleared`, `usage.limited`, `usage.cleared`, `project.*`, `connector.*`) and `InstallEventFrame` (`connect.changed`) update the in-memory store immediately, mirroring `web/src/api/events.ts`. `connect.changed` is stored and not drawn; Settings is still a placeholder.
- The socket reader never waits on the UI channel. A full channel drops the event, remembers the overflow, and still delivers RPC responses. The loop does not await the network: refresh, run logs, subscribe and reconnect are spawned. A dropped socket reconnects once (`Reconnecting`). `r` reloads while connected and calls `connect_local` again while disconnected.
- If a budget incident, fault or usage limit changes agent holds or totals, the TUI issues a targeted read-only refresh (`agents.list`, `budgets.list`, `costs.summary`, `harness.waiting`). It never polls in a tight loop and never retries mutations.

## 7. Small terminals (80×24 and below)

| Width | Layout |
|---|---|
| `>= 96` cols (e.g. `120×40`) | 26-col sidebar + 1-col vertical running line + main area (capped at 84 cols) + 1-line bottom keybar |
| `72..=95` cols (including `80×24`) | 22-col compact sidebar + 1-col vertical running line + main area + 1-line bottom keybar; agent lines and meta text truncate cleanly with `…` |
| `40..=71` cols | Sidebar collapses to a 1-line top navigation strip + 1-line horizontal running line (no moving segment, matching phone layout in `DESIGN.md`) + full-width main area + 1-line keybar |
| `< 40` cols or `< 12` rows | Centered message `"Terminal too small (need at least 40x12)"`; never panics or clips |

## 8. Milestones

Each milestone lands as one commit with unit, `TestBackend` rendering, and (where protocol calls are added) local-server integration tests:

- **M1 (done):** `plan/09-terminal-ui.md`, `crates/tui`, `zerohead tui`, local auto-sign-in (`tui-device.json`), shell navigation (`Home` + `More` + company switcher + help + `Not built yet.` placeholders for other screens), live `/ws` event updates, read-only **Home** matching `agentsState.ts`, tests at `80×24` and `120×40`, and `AGENTS.md` updates.
- **M2 — Home actions & First company (done):** Trimmed `ratatui` features to `crossterm` only, interactive Home cards (Approve confirmation modal, Acknowledge spend fault confirmation, Raise budget form, Create task form) with in-flight repeat guards, and the sidebar-free `FirstCompany` screen.
- **M3 — Tasks & Task detail (done):** Tasks list with filters and one `costs.by_task`, Task detail with the same "What happened" sentences as the app, comment box with the wake warning, Details editor (one `tasks.update` on Save), and `runs.mark_seen` when that task is opened.
- **M4 — Runs & Approvals (done):** Runs list with filters on the loaded newest 100, Run detail with the live log and a raw-log toggle, a Cancel confirmation that starts on Go back and only cancels a running run, `runs.mark_seen` when that failed run is opened, and Approvals list and detail with the existing two-step confirmation and a decided list stored apart from Home's pending list.
- **M5 — Team & Projects (done):** Org tree with agent state lines, Agent detail (role, instructions with author and date, adapter settings with `[set]` secrets, budget, recent runs), step-by-step Create agent (`introduce: true` at API level ≥ 6 with wakeup confirmation and Meet screen, or full form below level 6 / on More settings), edit settings/instructions, Pause/Resume confirmation, Run now (once per press, blocked with the app's notice if tool not connected), create task for agent, and Projects list + create/edit.
- **M6 — Memory (done):** Pages list, Markdown viewer, create/edit (inline editor)/delete (confirmation), search, change feed + diff + Undo (confirmation), proposals review with Approve and Reject (both confirmed). Every call is one the app already makes, with the same arguments.
- **M7 — Spending, Connectors & Activity:** Budgets, incidents, costs, usage windows + Clear; Connectors list/presets/detail/test/grants/calls; Activity feed.
- **M8 — Settings, Agent tools & multi-computer hook:** Connection & devices (revoke), Connect status & pairing, Agent tools (check/install/connect/disconnect), and integration with the parallel multi-computer switching feature.

## 9. Decisions made

### M1

1. **Auto-pair via `Store` + `POST /api/pair`:** Rather than calling `Store::add_device` directly, `zerohead tui` creates a 60-second pairing code in `instance.sqlite` and redeems it over `POST http://<addr>/api/pair`. This proves `<addr>` and `<data dir>` belong to the same install and uses the server's normal pairing path.
2. **Credential file `<data dir>/tui-device.json` (mode `0600`):** Stored beside `connect-link.json` in `<data dir>` using the same atomic temporary-file pattern, so each `--home` keeps its own credential and tests never touch the owner's real data directory.
3. **Local day and pause clocks:** "Finished today" cuts the day at this device's local midnight, and pause clocks ("Paused until 15:20") are local and unlabeled, matching `agentsState.ts`. The offset comes from `jiff` (`TimeZone::system()` when the UI starts; tests pass a fixed offset and do not depend on the machine's zone). The month name in the stopped sentence, and "Months start at 00:00 UTC" on the budget form, stay UTC via the civil-date arithmetic.
4. **Dark palette only in the terminal:** `DESIGN.md`'s dark stone/water/light palette is used in TrueColor and 256-colour modes, with `NO_COLOR` / `TERM=dumb` falling back to `Color::Reset` + text weight and glyphs. A light terminal theme is deferred unless requested.
5. **Read-only Home in M1:** All four agents' states, needs cards (with `e` to expand beyond 3), Running now with plain-language latest step, and Finished today render live; interactive actions on Home wait for M2 so M1 stays small and focused.
6. **Direct key shortcuts + `m` More menu:** `1`–`4` match the four main sidebar sections (`Home`, `Tasks`, `Team`, `Memory`), and `m` opens the More menu (`5`–`0`, `,`) while those keys also work directly for fast SSH navigation.

### M2

7. **Minimal `ratatui` features (`crossterm` only):** Switching `ratatui` to `default-features = false, features = ["crossterm"]` removes `ratatui-termina`, `ratatui-termwiz`, `termina`, `termwiz`, `ratatui-macros` and their transitive dependencies (`Cargo.lock` dropped from 512 to 455 packages, `-57`). We do not use underline colours, calendar widgets or `ratatui-macros`.
8. **Resolving `k` on Home between navigation and Acknowledge spend fault:** `SpendFault` is always index 0 in `needs` when active. Pressing `k` on Home first scrolls up if `scroll > 0`, then moves selection up if `selected_need > 0`, and when already at index 0 (`scroll == 0`) with a `SpendFault` card opens the Acknowledge confirmation dialog; `K` (Shift-K) opens it from any card, and `Enter` on the card also opens it. This keeps vim-style `j`/`k` navigation unbroken while honouring `k` for Acknowledge spend fault.
9. **Confirmation safety against double-tap or held keys:**
   - `ApproveDialog` opens with focus on `Reason`, and `Enter` in `Reason` intentionally does neither submit nor jump to `Confirm`. The owner must explicitly move focus (`Tab`/`↓`) to `Confirm approval` (or `Confirm rejection`) and press `Enter` once.
   - `AcknowledgeDialog` opens with focus on `Cancel`, so an accidental `Enter` closes harmlessly; moving to `Confirm acknowledge` and pressing `Enter` sends `budgets.acknowledge_fault` once.
   - All mutating forms (`FirstCompanyForm`, `ApproveDialog`, `AcknowledgeDialog`, `BudgetDialog`, `TaskCreateDialog`) set `submitting = true` synchronously when emitting a `KeyAction` and ignore all further keys (except `Ctrl-C`) until the background RPC finishes.
   - Once that confirm has been sent, further Enter and Space are ignored until a key that is not Enter or Space. Moving focus is that key, and it is processed. A check that only rejects the form (an empty title, a bad amount, projects that could not be loaded) does not latch, so the first real press still submits. A failed call needs a fresh press after the error is shown. Key repeat never sends the method again.
10. **Raise budget form scope on Home:** `b` targets the selected `CompanyBudget` or `HeldAgent` card (or the first such card in `needs`), supporting all four `BudgetForm` fields (`limit`, `warn_percent`, `hard_stop`, `reservation`) with integer-only `parse_dollars_to_e7` validation matching `web/src/lib/money.ts`. Destructive budget removal (`budgets.delete`) stays in M7 (Spending) rather than Home's Raise budget modal.
11. **Create task form fields on Home:** `n` opens `TaskCreateDialog` with Title, Description, Status, Priority, Kind, Assignee (default `Unassigned`, with `"Assigning an active agent wakes it up."` hint) and Project (loaded via `projects.list` in `load_company_snapshot`). Parent-task and `blocked_by` pickers wait for M3 (Tasks).
12. **The event loop never awaits the network.** Mutating RPCs, company refresh, run-log loads, subscribe and reconnect run on spawned tasks and report back on a channel, so `"Saving…"` renders immediately and keys keep working. The socket reader uses `try_send`: a full event channel drops the event, sets an overflow flag, and still delivers the RPC response. The next tick refreshes the company. See decision 9 for the confirm latch after a call returns.
13. **Fix round, after the M1 and M2 reviews:**
    - `r` while disconnected calls `connect_local` again, replaces the event receiver, resubscribes and reloads. A dropped socket reconnects once by itself. A failed attempt stays disconnected until `r`.
    - The running line redacts as `whatHappened.ts` does: assignments, values after secret flags, the word after `Bearer`, and a page's host rather than its URL. A URL-shaped word in a command fallback is also reduced to its host.
    - Approve keeps Confirm pinned and scrolls the request. An external approval shows the full argument summary (the same redacted text the app shows, not cut further) and the once-only sentence, and does not show `details`. A conflict names the decision that counts.
    - Enter on "Stop runs when the limit is reached" moves to the next field. Space toggles it, and the row says what on and off mean.
    - A failed `tasks.list`, `projects.list`, `memory.list` or `costs.summary` sets the incomplete line. When projects could not be loaded, Create task sends nothing.
    - The sidebar counts pending approvals only. `proposal_title` strips `.md` without caring about case.
    - On Unix, tightening `tui-device.json` uses the opened file, and a failed tighten refuses the credential. Windows still inherits the data directory.

### M3

14. **`costs.by_task` once per company snapshot**, when the API level is 3 or more. Not once per row, and not at all below level 3. A failed call sets the incomplete line and leaves the costs unset, so the list says "Costs could not be loaded." An unknown price is never `$0`.
15. **Details stay on the machine until Save.** The web patches status, priority, assignee, project and parent as each one changes, and an assignee change wakes the agent. The terminal keeps the draft local and sends one `tasks.update` on Save, so cycling a field cannot wake anyone. Run now is its own confirmation, focused on Cancel, and it wakes the saved assignee with one `agents.run_now`, not the assignee still sitting in the draft.
16. **What happened matches the app.** `crates/tui/src/what_happened.rs` says the same sentences as `web/src/lib/whatHappened.ts`, including the same redaction. Home's running line stays the slightly stricter copy from M1 and M2. A raw log line is redacted the same way, one word at a time.
17. **`runs.mark_seen` when the task is opened.** One call per unseen failed run of that task, and only at API level 2 or more. Success, or any refusal other than `internal`, is never repeated. A timeout or `internal` is tried again only when the owner leaves and opens that task again. There is no timer, and a held key sends nothing more. Home, the Tasks list and the sidebar do not call it. Opening the run itself waits for M4.
18. **`l` opens the Approve confirmation in this milestone.** The web's Look goes to the approval's own screen, which is M4. Until then, `a` and `l` both open the confirmation that already exists, and neither decides on that press.
19. **A sub-task carries its parent.** `n` on a task opens Create task with that `parent_task_id`, and the dialog says which task it sits under. `n` on Home still creates a task with no parent. Blockers are part of the Details draft and go out with Save.
20. **The comment box.** `w` focuses it; until then `j` and `k` still scroll the page. Enter on an empty draft says "Write something before sending." and does not call. A draft with words sends `tasks.comment` once, then further Enter and Space do nothing until another key. Letters type while it is focused, including the screen shortcuts. When the task has an assignee the dock says "Sending this wakes \<name\>."
21. **List filters stay on the tasks already loaded.** `f` cycles Open, Waiting on you, Finished and All. `F` narrows further by status, agent and project without another `tasks.list`. The title sentence counts that narrowed set. Finished today is status done, from this device's local midnight.
22. **Tasks live in their own modules** (`tasks_model`, `what_happened`, `browse`, `screens`). Home is not split. Details and Run now are an overlay on the task page, so the draft survives Cancel and the event loop only hears the call. Create task and Approve stay dialogs, and a dialog on top takes the keys.
23. **The API level is kept on `AppState`**, so the screen and the key handler can see levels 2 and 3 without a new argument.

### M4

Decisions 17 and 18 stay as the record of M3. These replace them.

24. **Run filters stay on the runs already loaded.** `runs.list` has no status field, so the status filter is client-side on the newest 100. Agent and task filters use that same loaded set. The web refetches with `agent_id` and `task_id`; the terminal does not, so cycling a filter cannot wake a run or ask the server again. `f` cycles status. `F` opens the agent and task filters, Tab moves between them, and Left and Right cycle the value. `h` also cycles the agent or task filter backward; `l` is not a filter key.
25. **Cancel confirms, and only a running run can be cancelled.** The dialog starts on Go back. Confirm sends `runs.cancel` once, then further Enter and Space do nothing until another key. A queued run cannot be cancelled, matching the server and the web button. The web is one click; the terminal adds the confirm. The server returns an empty result, and the run's new status arrives as an event. The notice on success is "Cancelling this run."
26. **`l` opens the approval.** On a task, `l` opens that approval's screen on Approvals. `a` still opens the existing Approve confirmation. On Approvals, `a` approves and `d` rejects through that same dialog (`d` sets the decision to rejected after the dialog opens). Neither key decides on the first press. The once-only warning and the full argument summary stay as they are.
27. **Decided approvals are a separate load.** Opening Approvals asks `approvals.list` once, with no status filter, and stores the result apart from Home's pending-only list. A failed load says "Could not load decided approvals." and is not an empty list. Pending empty is "Nothing is waiting for you." A loaded empty decided list is "Nothing decided yet." A later success is not wiped by a stale error. A snapshot refresh retries a failed load; pressing `0` again while it has failed does not.
28. **`runs.mark_seen` when the failed run is opened.** Opening an unseen failed run, including from the Home failed-run card, calls `runs.mark_seen` once, with the same retry rules and the same seen sets as opening its task. The Runs list does not call it. Home, the Tasks list and the sidebar still do not.
29. **One run's sentences come from the same describer as the app.** Run detail uses `describe_run` and the same end step, with comments and approval requests left out. `g` toggles the raw log, redacted one line at a time. The live tail is the events already applied into the run log, and opening a run loads its log when it is missing. A running run with no steps says "Working."

### Fix round

Decisions 16 and 29 stay as the record of what M3 and M4 intended. This corrects the parts the review found wrong.

30. **Sentences, the log, the approval page, and Details.** A shell wrapper is unwrapped only when it is the first word: `sh`, `bash`, `zsh`, `dash` or `ksh` with a lowercase `-[letters]c` quoted body, and `pwsh` or `powershell` (an optional `.exe`, including paths with spaces and leading switches such as `-NoProfile`) with `-Command` or `-c`. A shell later in the line stays as written, and quote characters are trimmed from a word before an assignment, a secret option or `Bearer` is recognised, so secrets stay hidden even inside un-unwrapped quotes and raw log lines. Home's running line is unchanged. A tool result with an empty name answers the oldest pending call, and the outcome is stored on that call. "Started " is said only when the run has stopped with the call still open. Deciding an approval stores it at the front of the decided list, or replaces the same id, and leaves that page (resetting scroll). A local decision before visiting Approvals does not skip the first `approvals.list` load; a later Approvals load merges and keeps any local decision the server list does not have yet. A run log is merged by sequence on a live event, on `runs.log`, and when a snapshot replaces the company, then cut from the front to 2,000. Scroll stays inside the wrapped visual line count. A live run follows the end until the owner scrolls up; End or `G` jumps to the end and follows again when the log is live. Opening a running run, or a task that has one, follows; a finished run starts at the top and does not enable tail follow. Leaving the page clears the scroll. Details keeps the assignee, the project and the parent by id. The parent list skips that task and every task under it. The popup sizes to its content up to the room it is given, pins Save and Cancel, and scrolls the fields by wrapped visual rows so the focused field's active end stays in view. Enter in the description inserts a newline, and Save keeps the description's spaces. An empty title says "Title must not be empty." Run now stays closed when the saved assignee is paused, and says so. Create task still keeps its choices by position. A task's sentences include decided approvals (deduplicated by id against pending approvals), connector names from one best-effort `connectors.list` (a failure leaves the names empty and the company complete), the page title and the project path. A task with no runs still says "No run has worked on this task yet." after "You wrote". Each step shows a clock time, and `s` shows the rest of that step on the task and the run. A timeout is read wherever "timed out after ", a number and ` s` appear. A failure needs ": " and words after it before it is split; a bare line is said whole. A title collapses a run of `-` and `_` into one space. Open and Waiting on you show their counts. The extra filter for no assignee says "Nobody yet"; the Details picker still says "Unassigned". When extra filters leave no task, and the company has tasks, the list says "No task matches these filters." with subtitle "Press x to clear filters." A company with no tasks keeps one empty state, and the list subtitle is "Press n to write one and give it to an agent." `x` on the tasks list clears the extra filters, and only while they are on. A list selection stays inside the list on Tasks, Runs and Approvals. An open run is found in the newest runs and in the unseen failed runs; an open task, run or approval that cannot be found is closed. Comment and Details text ignore Ctrl, Alt and control characters, and Ctrl-U clears the focused field. After a failed comment, save, Run now or cancel, Enter does not send again until another key. The key bar leaves off Refresh and Quit while a comment, Details, Run now or Cancel has the keys. The task key bar is "w Comment  d Details  a Approve  g Log  i Files  s All  Esc", so Refresh and Quit still fit at 80 columns; `l` still opens the approval. A decided approval's key bar is Esc Back, and its status names the actor once. Backspace leaves a task, a run and an approval, the same as Esc. Popup interiors use the raised background. A failed run is kept and shown as unseen only at API level 2 or newer.

### M5

31. **Step-by-step onboarding at API level 6 or newer, full form below or via More settings.** At API level ≥ 6, `n` on Team opens the step-by-step flow (Role → Tool when connected tools != 1 → Manager when agents exist) and states explicitly on the last step that creating wakes the agent once to read company memory and write its own instructions (`agents.create {introduce: true}`), then shows `"Meet <name>"` with `Open <name>` and `Done`. Below API level 6, or when the owner chooses `More settings`, the full form opens (`introduce: false`). Enter inside text inputs advances focus rather than submitting.
32. **Secrets in `env` and `headers` are never revealed or echoed.** Saved rows always render as `<NAME>  [set]` even if a malformed payload contained a string, and go back to the server as `{"set": true}` unless replaced or removed. Newly typed or replacement values are masked with `•` in the form. In Edit mode, saving without touching adapter settings omits `adapter` and `adapter_config` from `agents.update`, matching `AgentForm.tsx`, and switching to a different adapter opens a `"Change the adapter?"` confirmation starting on `Keep current`.
33. **Pause/Resume and Run now confirm once per deliberate press.** `R` on Team or Agent detail checks paused status and connected harness first (showing `"Connect <Tool> first. <Name> starts no run until it is connected."` without opening a modal or sending an RPC), otherwise opens a confirmation starting on `Cancel`. `p` on Agent detail opens a Pause/Resume confirmation starting on `Go back`. All mutating overlays on Team and Projects share the in-flight + held-Enter/Space latch (cleared only on another key). Viewing Team, Agent detail, or Projects never calls `runs.mark_seen`.

### M6

34. **Memory is one screen with four tabs, and every call is the app's.** Pages (`p`), Search (`/`), Changes (`h`) and Proposals (`v`) over `memory.list`, `read`, `write`, `delete`, `search`, `changes`, `change_diff`, `undo`, `proposals`, `approve`, `reject`, with the web app's arguments. No server change. Markdown is drawn as readable text (headings, nested lists, quotes, code blocks, links as text); `g` switches a proposal between Rendered and Raw Markdown. Amber is used only for proposals that wait on the owner; the diff uses weight and signs, never red or green. Every piece of server text has control and bidi characters removed before it is drawn.
35. **Inline editor, no `$EDITOR`.** Suspending raw mode and the alternate screen against the event stream and restoring both safely on every exit path is a risk on a screen that holds the owner's writing, so the editor is inside the program: a real cursor (arrows, Home, End, Backspace, Delete, Enter newline, Ctrl-U clears to the line start), at most 200,000 characters, a Ctrl-P preview of the start of the page, and an optional change note. Esc on unsaved text warns first and discards on the second Esc.
36. **One write per deliberate press.** Save, Delete, Undo, Approve and Reject use the same latch as the rest of the terminal: a call in flight blocks a second one, and a held Enter or Space does nothing until another key. After a failure a fresh Enter needs one other key first (decisions 9 and 30). Every destructive change (Delete, Undo, Approve, Reject) asks first, and each confirmation starts on Go back or Cancel. Reject sends no reason, as the app does.
37. **Edits are checked at save.** A save sends the revision it started from (`"absent"` for a new page). A conflict opens a banner with Load new version, Keep editing and Save anyway (which uses the newest revision, or `"absent"` when the page was deleted). There is no live conflict banner while typing; the server's check catches it.
38. **Events mark, they do not fetch.** `memory.changed` puts the change at the front of a loaded feed (respecting the path filter), marks the open page stale ("Changed since you opened it. Press r to reload.") and drops other cached pages; `r` reloads what is open. Edit and Delete wait until the page is freshly read, and are blocked while it is stale or failed to load. Search runs once per Enter. Nothing on this screen starts, retries or wakes a run, and `runs.mark_seen` is not called from it.
39. **Home's proposal card opens that proposal;** pressing `4` inside a Memory sub-screen returns to the pages list. While text is being typed on Memory, letters never quit, navigate or refresh.
