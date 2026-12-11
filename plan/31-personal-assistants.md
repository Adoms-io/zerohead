# 31. Personal Assistants (chat-first)

Status: built (2026-12-11, API level 33, company migration `0026_personal_assistants.sql`). Builds on `plan/07` §10 ("Later: Assistants"), `plan/14` (agents that work on their own), `plan/24` (one task's page), and `plan/29` (the Inbox). Every recommended default from §10 was implemented: inside the active company reusing `Agent.independent = true` and `TaskKind::Chat`, bounded prompt transcript (20 turns / 16,000 chars), phone bottom bar `Home, Inbox, Assistants, Tasks, More` (moving `Team` under `More` at level 33), and opening `"Meet <Name>"` chat thread for new independent agents.

## 1. Why

Today zerohead is built around an org tree and a ticket workflow. Even after `plan/14` gave independent agents their own memory and removed them from the tree, talking to one still feels like filing tickets:

- **Every exchange is a task.** To ask an assistant a quick question, brainstorm, or follow up on something personal, the owner has to create a task with a title and status on `/tasks`. That clutters the company's task board with one-off conversations.
- **`auto_done_task` closes the conversation after one turn.** In `crates/store/src/company/tasks.rs`, a succeeded run with nothing pending marks its task `done` and posts `AUTO_DONE_NOTE` ("Marked done: the run finished and nothing was left to do."). A conversation shouldn't close itself the moment the assistant replies.
- **Assistants sit in Team instead of their own space.** Independent agents appear at the bottom of `/agents` ("On their own") and click through to an admin settings page rather than an active conversation.
- **No chat-first prompt or thread continuity.** `crates/engine/src/prompt.rs` frames every run around ticket statuses (`task_set_status`, `task_list_mine`, blockers, and at most the last 10 comments), and `crates/engine/src/scheduler.rs` passes `resume_session: None` on every run even though `RunSpec.resume_session` and `runs.session_id` already exist.

On 2026-11-30 (`plan/07` §10), the owner asked for a separate **Assistants** section (Grok-bot style, minus the chief of staff): each assistant reports directly to the owner with no org hierarchy and no coordinating agent in between, and the owner talks to each one in direct 1-on-1 ongoing conversations rather than creating tickets.

## 2. How Assistants relate to independent agents (`plan/14`)

An assistant **is** an independent agent (`Agent.independent = true` from `plan/14`). We do not invent a second agent type or a second safety stack.

### Reused as-is (zero duplication)

- **Identity & flat structure:** `agents` row with `independent = true`, `reports_to = None`, `team_id = None`; server already refuses managers above or reports below (`plan/14` §2).
- **Private memory:** `<company dir>/agents/<agent id>/memory` (`MemoryRepo`), with git history, search, Undo, and proposals for low-trust agents. Through zerohead's tools the assistant cannot read company memory, and no team agent can read its memory (`plan/14` §7).
- **Own working folder:** `<company dir>/agents/<agent id>/` when no project is attached.
- **Safety kernel:** Monthly budgets (agent and company caps), hard stops, reservations, spend faults, hourly run limit (`runs_per_hour`), subscription usage windows, connector grants, per-call approvals (`external_action` and `approval_request`), redaction, and restart recovery.
- **Archive & delete lifecycle (`plan/12`):** Archiving stops the assistant and makes its chats and memory read-only; restoring brings it back paused; deleting removes its folder and private memory.
- **Same harnesses & settings:** Claude Code, Codex, OpenCode, Cursor, Pi (including OpenRouter from `plan/15`), and any fallback chain (`plan/32`).

### What is new

- **First-class ongoing conversation threads** backed by `TaskKind::Chat` (already defined in `crates/core/src/model.rs`, unused until now) rather than creating a parallel `chat_threads` subsystem.
- **Dedicated Assistants section** in the Web app and TUI for 1-on-1 chat, quick switching between assistants, starting/archiving threads, and promoting a chat turn to a real company task.
- **Conversational prompt framing and longer turn history** when `task.kind == TaskKind::Chat`, plus optional adapter session resume (§5).
- **No ticket-board clutter:** Chat threads stay out of `/tasks` and `task_list_mine`, and `auto_done_task` never closes them.

## 3. Scope: inside a company vs install-wide personal space

Two designs were weighed for where assistants live in zerohead's storage layout (`instance.sqlite` vs `companies/<id>/company.sqlite`):

| Option | How it works | Pros | Tradeoffs |
|---|---|---|---|
| **A. Inside the active company (Recommended)** | Assistants are `independent = true` agents in the active company's `company.sqlite`, with chat threads as `TaskKind::Chat` in that company. | Zero duplication of `CompanyDb`; company budgets, Spending, Connectors, Approvals, Inbox, Activity, and Connect sync all work together immediately; promoting a chat turn to a company task stays inside one transaction and one database; matches `plan/14`. | An owner with multiple companies switches companies to see another company's assistants (or creates a dedicated "Personal" company). |
| **B. Install-wide personal space** | Either parallel tables in `instance.sqlite`, or a hidden reserved `Personal` company in `companies`. | Assistants follow the owner regardless of which company is selected in the switcher. | Parallel tables in `instance.sqlite` would duplicate half of `CompanyDb` (agents, runs, costs, budgets, approvals, connectors, inbox). A hidden `Personal` company splits Spending, Budgets, Connectors, and Inbox across two databases — a hidden company's spend would escape the main company's budget cap and Composio/MCP connectors would have to be configured twice. |

**Recommendation: Option A.** Most zerohead users are solo founders running one company (or a few distinct workspaces where separate budgets and connectors are desirable). Option A keeps one source of truth for spend, approvals, connectors, and Inbox, and lets **Turn into task** promote a chat turn straight into the active company's task board. If multi-company owners later want cross-company personal assistants, a visible user-created "Personal" company (or pinning a company as personal) is cleaner than a hidden shadow database. See §10 Q1.

## 4. Conversations: `TaskKind::Chat` vs a dedicated table

`crates/core/src/model.rs` already defines `TaskKind::{Work, Chat, RoutineRun}`. Every run (`runs.task_id`), wakeup (`wakeups.task_id`), comment (`task_comments.task_id`), approval (`approvals.task_id`), Inbox item (`inbox_items.task_id`), cost roll-up (`costs.by_task`), and checkout lock (`tasks.checkout_run_id`) keys on `TaskId`.

Using `tasks` with `kind = 'chat'` instead of a separate `chat_threads` table avoids duplicating every foreign key, event stream, and log reader while keeping chats cleanly separated by a small set of strict rules:

1. **Always one independent agent, never a team or hierarchy.** A `Chat` task must have `assignee_agent_id = Some(agent_id)` pointing to a non-archived, non-deleted agent with `independent = true`, `assignee_team_id = None`, `parent_task_id = None`, and `blocked_by = []`. The store refuses any change that breaks this invariant.
2. **Excluded from Tasks lists and agent work queues by default.**
   - `TaskFilter` gains `pub kind: Option<TaskKind>` and `pub include_chat: bool` (default `false`). Unless `kind == Some(TaskKind::Chat)` or `include_chat == true`, `list_tasks` filters `AND kind != 'chat'`.
   - Older clients calling `tasks.list` without the new parameter never see chat threads in `/tasks`, and the sidebar's open-task count excludes chats.
   - The MCP tool `task_list_mine` excludes `kind == 'chat'` so an assistant's scheduled heartbeat or work check never treats open chats as tickets to close.
3. **Never auto-closed.** `CompanyDb::auto_done_task` (`crates/store/src/company/tasks.rs`) adds `AND t.kind != 'chat'`. A chat stays `in_progress` across turns until the owner explicitly archives it (`status = done`), and reopening an archived chat sets it back to `in_progress` without waking the assistant until the owner sends a message.
4. **No agent status mutations.** `task_set_status` via MCP refuses `kind == 'chat'` (`"This is a chat thread. Reply in your message instead of changing its status."`).
5. **Lightweight thread fields (next company migration, e.g. `0026_personal_assistants.sql`):**
   - `ALTER TABLE tasks ADD COLUMN last_message_at INTEGER;` — updated atomically when a chat thread is created, when the owner sends a message, and when an assistant run finishes on that thread. Backfilled to `updated_at` for existing rows.
   - `ALTER TABLE tasks ADD COLUMN promoted_from_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL;` — set on a `TaskKind::Work` task created via **Turn into task**, linking back to the source chat thread (read-only provenance).
   - `CREATE INDEX idx_tasks_chat ON tasks (assignee_agent_id, status, last_message_at DESC) WHERE kind = 'chat';`
6. **Thread title:** Optional when starting a chat. If omitted, the server derives a one-line title from the first message (first non-empty line, trimmed to 60 chars, ellipsis if cut). The owner can rename it anytime via `assistants.update_thread`.

## 5. Context, prompt, and session continuity

### Conversational prompt (`crates/engine/src/prompt.rs`)

When `brief.task.kind == TaskKind::Chat`, `prompt::build_with_managing` uses a chat-specific section instead of `task_section` and ticket-board instructions:

- **Framing:** `"You are <Name>, <title>, working directly for the owner through zerohead. This is an ongoing 1-on-1 conversation with the owner."`
- **Instructions:** Reply directly in your final response (do not call `task_comment` just to repeat your answer, and do not try to close the thread); use your private memory (`memory_read`, `memory_search`, `memory_write`) to remember preferences, context, and decisions across conversations; ask with `approval_request` before risky actions; outside connectors follow the same grants and approvals.
- **Conversation history in prompt:** Instead of the work-task limit (`RECENT_COMMENTS = 10` + one `last_run`), assemble the recent turn transcript from `task_comments` (owner messages) interleaved chronologically with finished runs' `result_text` (assistant replies) — up to the last **20 turns** and capped at **16,000 characters** (oldest turns trimmed first with a one-line marker `"(Earlier messages omitted; check your memory if needed.)"`). All untrusted tool/memory quotes keep the existing `quote_memory` prefixing; the owner's own messages are clearly marked `Owner (<time>):` and the assistant's prior replies `You (<time>):`.

### Adapter session resume (`RunSpec.resume_session`)

`crates/runner/src/lib.rs` already has `RunSpec.resume_session`, and Claude Code, Codex, Cursor, and OpenCode already wire it up (while Pi intentionally ignores it because its per-run `--agent-dir` is deleted when the run ends; `crates/runner/ADAPTER-NOTES.md`).

However, relying *only* on CLI session resume has two sharp edges:
1. It does not work on Pi (including OpenRouter via Pi), and breaks whenever a run fails over to a different adapter/model (`plan/32`) or when the CLI prunes an old local session file.
2. Zerohead's spending rule forbids blind automatic retries if a resumed session fails mid-flight.

**Recommended approach for v1:**
- **Always include the bounded prompt transcript** (works identically across all 5 harnesses + HTTP/Process, survives model fallbacks from `plan/32`, and is completely inspectable).
- **Optional session resume** is gated behind a clean condition: only pass `resume_session` when the chat thread's previous run succeeded on the **exact same `(effective_adapter, effective_model)`** within the last 6 hours AND the adapter supports resume (`ClaudeCode`, `Codex`, `Cursor`, `Opencode`). When resuming, send only the new owner message(s) since that run rather than repeating the entire transcript. If the user starts a **New chat**, `resume_session` is `None` and history starts fresh (while private memory still carries over). See §10 Q3 for whether to enable session resume in v1 or defer it to a follow-up milestone.

## 6. User experience

### Web app (`web/src/components/AppShell.tsx` & `web/src/pages/AssistantsPage.tsx`)

Follows `DESIGN.md` (stone/water/light, no gradients, hairline dividers, drawn full-width screen like Home and Tasks, no cards-inside-cards):

- **Desktop sidebar (`AppShell.tsx`):**
  - `navItems` becomes: `Home`, `Inbox`, **`Assistants`** (Lucide `MessageSquare`, count = active/running chats or unread assistant items when > 0), `Tasks`, `Team`, `Memory`. Gated behind `hasAssistants(connection.server)` (`ASSISTANTS_API_LEVEL`).
  - In the sidebar's **Agents** list below the nav: keep team agents grouped by team as today, and group `independent` agents under a quiet **Assistants** label (or keep their live status strip visible) where clicking an assistant opens `/assistants/:agentId` (its latest chat) instead of its settings page.
  - On **Team** (`/agents`), the "On their own" group stays visible with a quiet note (`"Managed in Assistants"`) linking each row to `/assistants/:agentId` (and a Settings link to `/agents/:id`) so nothing breaks existing links or bookmarks.
- **Phone bottom bar (`tabItems`):**
  - Today (`plan/29`) the phone bar holds `Home`, `Inbox`, `Tasks`, `Team`, `More` (with Memory in More). Adding a 6th tab crowds 360 px.
  - **Recommended:** `Home`, `Inbox`, **`Assistants`**, `Tasks`, `More` — moving `Team` under `More` alongside `Memory`, because chat-first assistants are tapped daily on a phone while org-tree edits are occasional (see §10 Q2).
- **Routes:**
  - `/assistants` — opens the most recently active assistant's latest chat (or a clean empty state: `"No assistants yet."` with **New assistant** when none exist).
  - `/assistants/:agentId` — opens that assistant's latest open chat (or ready composer to start one).
  - `/assistants/:agentId/:threadId` — opens a specific chat thread.
- **Layout (two-pane on desktop, single-pane with back crumb on phone):**
  - **Left rail (~240 px on desktop, collapsible drawer / index view on phone):**
    - Assistant switcher: each assistant's `AgentFace` (with live water/amber ring), name, short role, and `+ New assistant` button. Clicking `+ New assistant` opens `NewAgentDialog` pre-set to `independent: true`, skipping the "Who it reports to" step and skipping the ticket-style introduction prompt (or running a short conversational greeting in its first chat thread!).
    - Under the active assistant: **New chat** button, then its open threads newest-first (title + relative time + dot if working or waiting on you), plus a collapsed **Archived** fold.
  - **Main conversation area:**
    - **Header:** assistant face, name, state dot & text (`"Working"`, `"Idle"`, `"Waiting on you"`, or hold reason), inline-editable thread title, and quiet links: **Memory** (`/agents/:id/memory`), **Settings** (`/agents/:id`), **Archive** (behind confirmation only if a run is active, else instant with Undo/Reopen).
    - **Message stream (oldest to newest):**
      - **Owner turns:** clean stone-bordered/indented message with timestamp.
      - **Assistant turns:** rendered with `SafeMarkdown` (same rules as `TaskDetailPage.tsx`: blocked images, `safeExternalUrl`). While running, shows the live step inline with a water dot (`"Reading your memory…"`, `"Searching the code…"`) using `web/src/lib/whatHappened.ts`. Once finished, shows a collapsed disclosure right below the reply: `"What <Name> did · 12s · $0.03"` opening `Story` + changed files + memory pages read/written + `"Show the raw log"` link.
      - **Inline approvals:** Pending `Approval` items on the thread appear inline right where the assistant paused, with **Approve** (opening `ApproveSheet`) and **Look first** — no context switch needed.
      - **Failed / timed-out turns:** Shown inline with the redacted error and `"It will not be retried automatically. Send a message below to try again."`
      - **Turn into task:** Quiet action in each turn's overflow menu (`Turn into task`) opens a prefilled `TaskCreateForm` sheet (title suggested from turn, description quoting the turn, assignee picker across the company's team agents & teams, project picker). Submitting calls `assistants.promote_to_task` and shows a subtle inline confirmation link (`"Created task #42"`), leaving the chat thread open and untouched.
    - **Docked composer (bottom):**
      - Exact same keyboard & touch behavior as `TaskDetailPage.tsx`: one-row auto-growing `<textarea>` (`field-sizing: content`), `Enter` sends on desktop, `Shift+Enter` newline, IME-safe (`isComposing` / `keyCode === 229`), `pointer: coarse` keeps `Enter` as newline, ref latch blocking double-send.
      - Above the box: `"Sending this wakes <Name>."`, or while a run is going: `"<Name> is replying. Sending queues a follow-up."` plus a **Stop** button (behind `ConfirmSheet`).
      - If the assistant is paused, archived, held by budget, disconnected, or waiting on an OpenRouter key: shows the exact hold line inline with the link to fix it (Settings / Spending / Resume). For archived assistants, the composer is disabled (`"<Name> is archived. Restore <Name> to continue chatting."`).

### Terminal UI (`crates/tui`)

Gated at `ASSISTANTS_API_LEVEL`:
- New **Assistants** screen reachable via `A` from Home/global nav or under **More → Assistants**.
- Two-level flow matching existing TUI patterns (`browse.rs`, `inbox.rs`):
  - **Assistant & thread list:** switch between independent agents (`Tab` / `←` `→`), pick a thread (`↑` `↓` `Enter`), `n` new chat, `a` toggle archived threads.
  - **Chat view:** scrollable transcript with `what_happened.rs` collapsed/expandable tool summaries (`d` toggle details), `m` compose and send a message (`Enter` sends, `Esc` cancels), `p` promote latest turn to a company task, `x` stop active run (via `confirm.rs`, defaulting to Go back), `r` refresh.

## 7. Protocol (`API_LEVEL` bump)

Advances `API_LEVEL` to the next available level (`ASSISTANTS_API_LEVEL`; `MIN_APP_LEVEL` stays `1`). Older clients (`api_level < ASSISTANTS_API_LEVEL`) never call `assistants.*`, hide the Assistants nav item, and keep seeing only non-chat tasks in `tasks.list`.

| Method | Scope | Params → Result |
|---|---|---|
| `assistants.list_threads` | Company | `{company_id, agent_id?, include_archived?}` → `{threads: ChatThreadSummary[]}` |
| `assistants.create_thread` | Company | `{company_id, agent_id, message, title?}` → `{thread: Task, comment: TaskComment}` |
| `assistants.send_message` | Company | `{company_id, thread_id, body}` → `{comment: TaskComment}` |
| `assistants.update_thread` | Company | `{company_id, thread_id, title?, archived?}` → `{thread: Task}` |
| `assistants.promote_to_task` | Company | `{company_id, thread_id, title, description, assignee_agent_id?, assignee_team_id?, project_id?, priority?}` → `{task: Task}` |

`ChatThreadSummary` includes: `id`, `agent_id`, `title`, `status`, `last_message_at`, `last_preview` (trimmed first line of newest message or reply), `has_running_run`, `pending_approvals`, `unseen_failed`, `cost_e7`, `created_at`.

`tasks.list` adds optional `kind?: TaskKind` and `include_chat?: bool` (both omitted by default → returns non-chat tasks only). Reading a thread's full history uses the existing `tasks.get`, `tasks.comments`, `runs.list {task_id}`, `runs.log`, and `approvals.list` methods — zero duplicated log-streaming RPCs.

**Events:** Reuses existing company events (`task.created`, `task.updated`, `comment.created`, `run.started`, `run.event`, `run.finished`, `approval.created`, `approval.decided`, `inbox.updated`). Clients route `task.kind === "chat"` updates to the Assistants store and exclude them from the Tasks list.

## 8. Safety, Inbox, and notifications

- **Finite runs, never daemons.** One owner message queues one `WakeReason::Comment` wakeup, which starts one bounded run under `run_timeout` and exits when done.
- **No self-waking loops.** An assistant cannot wake itself by commenting or finishing a run (`actor.agent_id() != Some(agent)` in `add_comment_bundle`). Assistants cannot message other assistants.
- **Serialized turns, no parallel pile-up.** `has_active_run(&agent.id)` still enforces one run at a time per assistant. If the owner sends two messages while the assistant is mid-reply, both comments are saved immediately and coalesced into one pending wakeup (`INSERT_WAKEUP` `ON CONFLICT DO NOTHING`), so the next turn reads both messages together.
- **Budgets, rate limits, and approvals always apply.** Sending a message while the assistant is held by a budget, spend fault, hourly run limit, usage window, disconnected harness, or missing OpenRouter key saves the message and leaves the wakeup pending — never bypassing a hold, never charging an estimate until a run actually starts.
- **Inbox & notifications (`plan/29`, `plan/27`):**
  - Normal chat replies do **not** create Inbox items (otherwise every back-and-forth message would spam the owner's Inbox).
  - Pending approvals, failed runs, and explicit `flag_for_owner` / `report_up` calls from an assistant **do** create Inbox items as today, linking directly into `/assistants/:agentId/:threadId`.
  - When a chat reply finishes while the owner is away from the thread, optional push notification behavior stays quiet by default (same as normal tasks; approvals and failures still push per `plan/29` §6).
- **Secrets & isolation:** Chat messages go through the same input validation and run redaction as task comments; an assistant's private memory stays isolated to `agents/<id>/memory`.

## 9. Tests

- **Store (`crates/store`):** migration `0026+` adds `last_message_at` and `promoted_from_task_id`; `create_chat_thread` refuses non-independent or archived agents; `list_tasks` excludes `kind = 'chat'` by default and returns only chats when `kind = Some(Chat)`; `auto_done_task` never closes `kind = 'chat'`; `send_message` updates `last_message_at` and queues one wakeup atomically (coalescing rapid messages); `promote_to_task` creates a `Work` task with `promoted_from_task_id` without modifying the chat.
- **Engine (`crates/engine`):** chat prompt framing omits ticket-status instructions and includes chronological owner/assistant turns within the 20-turn / 16,000-char cap; private memory is quoted under `OWN_MEMORY_NOTICE`; budgets, `runs_per_hour`, usage windows, and approvals block chat runs identically to work runs; zero self-wakeups on assistant finish.
- **Server (`crates/server`):** `assistants.*` RPCs, MCP `task_set_status` refusal on chat threads, `task_list_mine` excluding chats, `promote_to_task` permissions, and `API_LEVEL` gating.
- **Web (`web/`):** Vitest tests for `AssistantsPage`, composer keyboard/IME/double-send guards, inline approval & `whatHappened` fold, `Turn into task` promotion, `TasksPage` excluding chats, and `api_level < ASSISTANTS_API_LEVEL` hiding; Playwright E2E with `zerohead-fake-agent` at 1280×800 and 360×780 in dark and light themes.
- **TUI (`crates/tui`):** Assistant switcher, thread creation, sending a message, promoting a turn, stop confirmation, and API-level gating.

## 10. Decisions for the owner

Each question has a recommendation.

1. **Where do assistants live?**
   - **Recommended:** **Inside the active company**, reusing `independent = true` agents (`plan/14`) so budgets, Spending, Connectors, Approvals, Inbox, and `Turn into task` all share one database and cap.
   - **Other:** A separate install-wide "Personal" space (keeps assistants visible across all companies, at the cost of splitting budgets, connectors, and Inbox).
2. **Phone bottom bar placement (`360 px`)?**
   - **Recommended:** `Home`, `Inbox`, **`Assistants`**, `Tasks`, `More` (moving `Team` under `More` alongside `Memory`), since assistants are used daily on a phone while org-tree edits are occasional.
   - **Other:** Keep `Team` in the bottom bar and put `Assistants` under `More`.
3. **CLI session resume (`RunSpec.resume_session`) in v1?**
   - **Recommended:** **Prompt-fed history only in v1** (last 20 turns / 16,000 chars + private memory). It works identically across every adapter including Pi/OpenRouter and survives automatic model fallbacks (`plan/32`) with zero stale-session errors; add optional `resume_session` optimization later if long threads need cheaper token caching.
   - **Other:** Enable `resume_session` in v1 for Claude Code, Codex, Cursor, and OpenCode when the prior turn succeeded on the same adapter and model within 6 hours.
4. **Are all `independent` agents automatically shown in Assistants?**
   - **Recommended:** **Yes.** `plan/14` was created specifically for personal assistants; keeping one concept avoids a confusing split between "independent agent" and "assistant". Existing independent agents appear in Assistants immediately, and can still receive work tasks or routines when wanted.
   - **Other:** Add a separate `chat_only` flag to hide non-chat independent agents from Assistants.
5. **Introduction when creating a new assistant?**
   - **Recommended:** Start the new assistant with an **opening chat thread** ("Meet <Name>") where it greets the owner and asks what to remember — instead of a ticket on `/tasks`.
   - **Other:** Keep the current ticket-style introduction task (`agents.intro_task_id`).

## 11. Milestones

1. **Store & migration:** company migration adding `last_message_at`, `promoted_from_task_id`, and `idx_tasks_chat`; `TaskFilter` excluding `Chat` by default; `auto_done_task` skipping `Chat`; atomic `create_chat_thread`, `send_chat_message`, `update_chat_thread`, and `promote_chat_to_task` with unit tests.
2. **Engine & MCP rules:** chat prompt builder in `crates/engine/src/prompt.rs` (chronological turn transcript + cap + chat framing), MCP guards (`task_set_status` refused on `Chat`, `task_list_mine` excludes `Chat`), and engine tests proving budgets, rate limits, private memory, and no self-waking loops.
3. **Server RPC & API level:** `assistants.*` methods, `tasks.list` `kind`/`include_chat` filter, Inbox deep-link support for `Chat` tasks, bump `API_LEVEL` (`ASSISTANTS_API_LEVEL`), server integration tests.
4. **Web app:** `Assistants` nav item and phone tab, `/assistants` two-pane chat UI (`AssistantsPage`), assistant & thread rail, `New assistant` shortcut, `SafeMarkdown` + live `whatHappened` fold + inline `ApproveSheet`, `Turn into task` sheet, `hasAssistants` gating, unit tests, and Playwright E2E in dark and light themes at desktop and phone widths.
5. **Terminal UI:** `Assistants` screen (`A` / More → Assistants), assistant/thread switcher, message composer, promote to task, stop confirmation, and API-level gating.
6. **Docs:** New site docs page for Personal Assistants (`site/content/docs/2.using-zerohead/`) and updates to Companies and agents and Inbox pages.

### What is not done by this plan

- Group chats with multiple assistants or assistant-to-assistant messaging (explicitly out of scope — no chief of staff, no agent loops).
- Persistent long-lived agent daemon processes between turns (every turn remains one finite run).
- Voice input, file-upload attachments in chat, or cross-company shared assistants.
- Streaming token-by-token typing animations beyond zerohead's existing structured `RunEvent::Text` / `whatHappened` live updates.
