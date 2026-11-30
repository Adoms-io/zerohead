# 03 — Core Product & UX Surfaces

This document specifies every core user-facing concept, workflow, state machine, UI shell, conversational surface, and design principle in the reference system.

---

## 1. Core Product Hierarchy & Mental Model

```text
Instance
 └── Company (hard isolation boundary; mission/goal, monthly budget, issue prefix e.g. PAP)
      ├── Goals (unbounded tree: Company Goal -> Team Goal -> Project Goal; no numeric % rollup)
      │    └── Projects (M:N with Goals; visibility open|private; repos/local folder; lifetime budget; workspace policy)
      │         └── Issues / Tasks (stable ID e.g. PAP-42; parent/subtask tree; exclusive checkout; keyed docs; artifacts)
      │              └── Execution Workspaces (isolated Git worktree or shared folder)
      │                   └── Heartbeat Runs (finite execution turns with transcript, diffs, cost, liveness)
      ├── Agents (strict reporting tree: Board -> CEO -> Managers -> Workers; adapter/runner, budget, permissions, files)
      ├── Routines (scheduled/webhook task generators)
      ├── Skills (company library + GitHub sources + Skill Studio)
      ├── Connectors (apps, AI accounts, chat/email/voice channels, MCP gateways)
      └── Governance (Inbox/Decisions, Formal Approvals, Audit/Costs/Budgets)
```

### Key Product Principles (`DESIGN.md` & `PRODUCT.md`)
- **Board-level abstraction wins**: Every screen answers in order: *(1) what is happening, (2) does it need me, (3) what do I do about it.*
- **Conversation stays attached to work objects**: the reference system is *not* a free-floating chatbot; every Agent Chat is backed by a real task and hands real execution off to linked, assigned tasks.
- **Progressive disclosure**: Top layer = human-readable summary, plan, and decision cards; middle layer = folded turn summary (`Worked · 38s · 3 tools · +34 −3 · 12.3k tokens`) + inline diffs + artifacts; bottom layer = raw tool calls and transcripts.
- **Output-first**: Work isn't finished until deliverables (documents, PRs, screenshots, CSVs, HTML reports, preview URLs) are surfaced and inspectable.
- **Canonical copy**: The UI always calls work items **Tasks** (even though API paths use `/api/issues`).
- **Single CSS Token Layer**: Tailwind v4 with all colors, semantic statuses, brand agent gradients, spacing, and motion defined solely in `ui/src/index.css` (OKLCH semantic variables, light/dark modes, no inline hex values).

---

## 2. UI Shells & Navigation Architecture

The reference system supports **three shell presentations** over the exact same underlying data:

| Shell | Availability | Navigation Structure |
|---|---|---|
| **Coordinator Workspace** *(Default)* | Standard for everyone (no feature flag) | Top: Org switcher + Quick Search (`⌘K`) + **New task** button.<br>Work group: **Chat** (unread badge), **Tasks**, **Inbox** (`/decisions`, open-decision badge).<br>Collapsible **More**: Search, Dashboard, Projects, Routines, Artifacts, Agents, Skills, Connectors, Audit, Settings (+ experimental Cases / Status).<br>**Pinned**: User-ordered mix of pinned More pages + pinned Agents (browser-local per account, drag/keyboard reorderable).<br>**Recents**: Session mix of opened tasks, chats, and expandable projects (shows up to 12 recent tasks per project). |
| **Streamlined UI** | Enabled by default (`enableStreamlinedUi`) | Focused task-chat detail page, contextual side panes, simplified sidebar. |
| **Classic Workspace** | Personal opt-in (`Settings -> Experimental -> Classic workspace`) | Legacy multi-tab task page (Chat / Activity / Related work), fixed Properties rail, separate Dashboard/Inbox/Goals/Costs routes. Supports optional `enableCombinedInboxTasks` to fold Inbox views into Tasks. |

### Mobile UX
- Fixed opaque bottom navigation bar (**Chat · Tasks · Inbox · New task**, plus **Home** when Areas & Responsibilities is enabled) that glides out on downward scroll and returns on upward scroll.
- Properties panel, document comment threads, and Conference Room feed become bottom sheets; Model/Effort picker and Decision History open full-screen; Mine rows support swipe-to-archive; `>= 16px` input font size prevents Safari zoom; installable as standalone PWA.

---

## 3. Task (Issue) Lifecycle & Derived Display States

### 3.1 Authoritative Stored Status State Machine

```mermaid
stateDiagram-v2
    [*] --> backlog
    backlog --> todo : ready
    todo --> in_progress : atomic POST /checkout (expectedStatuses + X-Ref-Run-Id)
    in_progress --> in_review : submit / execution policy stage / pending gate
    in_progress --> done : complete (or native status arbitration)
    in_progress --> blocked : blocker + unblockDescriptor or blockedByIssueIds
    in_progress --> todo : release (clears lock + assignee on unfinished)
    in_review --> in_progress : changes requested (returns to executor)
    in_review --> done : final stage approved
    blocked --> todo : blockers resolved (auto-wake) / unblock
    todo --> cancelled
    in_progress --> cancelled
    in_review --> cancelled
    blocked --> cancelled
    done --> todo : explicit reopen:true
    cancelled --> todo : explicit reopen:true
```

### Critical Task Rules & Invariants
1. **Atomic Checkout**: Transitioning `todo -> in_progress` requires `POST /api/issues/:id/checkout` with `expectedStatuses` and `X-Ref-Run-Id`. If another agent owns the task, the server returns `409 Conflict` (terminal — agents must never retry, except adopting a stale lock from a dead/finished run).
2. **Agent Subtask Depth Cap**: Agents can only create trees **2 levels deep** (root -> child). If an agent requests a grandchild, the server creates it as a sibling under the parent and returns `parentAdjusted: { reason: "max_agent_depth", applied: true }`. Humans can nest arbitrarily deep.
3. **Blocker Rules**: `blockedByIssueIds` validates same-company, no self-blocking, and **acyclic** graphs. Entering `blocked` requires at least one of: unresolved `blockedByIssueIds`, pending interaction/approval, or an explicit `unblockDescriptor { owner, action }`. **Cancelled blockers do NOT resolve dependencies**; only `done` wakes dependents (`issue_blockers_resolved`).
4. **Parent Auto-Wake**: When all children of a parent task reach terminal states, the parent assignee wakes with `issue_children_completed`.
5. **Cascade Cancel Prompt**: Canceling a task with active subtasks opens a modal listing readable active descendants allowing *Cancel task only* or *Cancel task and subtasks*.
6. **Clean Close of Active Runs**: Manually setting an issue to `done` or `cancelled` while a native Runner run is active stops the run first and confirms termination before releasing the task.

### 3.2 Derived UI Display States (For Agent-Owned Tasks)
While the database keeps `status = in_progress` (or `in_review`/`blocked`) for execution & recovery consistency, the UI derives a **read-only Display Status** for agent-assigned tasks:

| Condition (Evaluated Top-to-Bottom) | Displayed Badge | Meaning |
|---|---|---|
| Active run is `running` | **In Progress** (pulsing Live) | Agent is actively executing right now |
| Only queued run(s) waiting on concurrency slot | **Waiting** *(nightly)* / queued hold | Shows `Waiting for <agent> · N slots max · P of Q in line` |
| Open recovery action / retries exhausted | **Blocked** | Needs intervention or retry |
| Pending interaction, review, or approval | **In Review** | Waiting on human or agent reviewer |
| Scheduled monitor due later (no active run/review/recovery) | **Monitoring** (blue clock) | Agent parked with `set_task_monitor`; has its own non-draggable board column |
| Remaining work, no active run | **Todo** | Idle / ready for pickup |

*(Human-owned tasks always display their stored status verbatim.)*

---

## 4. Task Views, Filtering & Inbox Triage

### 4.1 Tasks Page (`/issues`) — Two View Groups
- **My Work** (personal triage, unread bolding, archive + undo, keyboard shortcuts):
  - **Mine**: Tasks assigned to you, created by you, directly commented on by you, or holding an open question for you. **Automatic work is excluded by default** (routine runs — even manually triggered ones, chat-channel tasks, agent-created tasks, and advisory PR review bots stay out of Mine until a person directly intervenes or a real human request targets them).
  - **Unread**: Participated tasks with new activity since your `issue_read_states` watermark.
  - **Blocked**: Triaged by 6 canonical blocked-reason chips in priority order: `Needs decision`, `Blocked chain stalled`, `Needs attention`, `Recovery required`, `External wait`, `Owner paused`.
  - **Recent**: Your recently visited tasks.
  - **Everything**: Mixed feed of tasks, approvals, failed runs, and join requests.
  - **Archived** *(nightly)*: Personally archived tasks (restorable; auto-unarchived if someone else replies or opens a new decision).
- **Organization**:
  - **Needs attention**: Tasks with an open decision (mirrors Inbox).
  - **All tasks** *(default for new users)*, **Active**, **Backlog**, **Done**.
  - List & Kanban Board modes (with card density, cold-lane collapse for Done/Cancelled, column paging, saved column order, URL-synced filters/sorts).
  - **Agent-created task filter**: Hidden by default on task/project lists (checkbox **Show agent-created tasks** reveals routines, watchdogs, channel tasks, and delegations while still showing ancestors/subtasks for tree context). Separate **Routine tasks** checkbox (`originKind=routine_execution`).

### 4.2 Coordinator Inbox (`/decisions`)
The centralized human decision queue following compact card design:
- **Tabs / Sections**: **Needs you** (filtered by All assignees / Assigned to you / Unassigned / Company alerts), **Waiting** (provider rate-limit waits grouped per account/reset window + personal snoozes), and **History** (searchable decision receipts & failed runs).
- **Deduplication**: If an agent opens multiple confirmation cards on one task, only the **newest** shows in Inbox (if cancelled/failed, the prior reappears). Quality-review confirmations stay separate.
- **Contextual Artifact Inspection**: Clicking a plan, document, attachment, or approval opens it in a contextual side tab while highlighting its source card — preventing duplicate stale forms.
- **Multiplayer**: Claim, reassign/transfer, personal archive/snooze with Undo, and live WebSocket updates across operators.

---

## 5. Task Chat & Conversational Execution Surface

The default Task Detail page replaces static ticket forms with a **two-pane conversational workspace** (center conversation + resizable right side pane).

### 5.1 Live Turn Rendering (Center Column)
- **Message Bubbles**: Viewer's own comments align right; agents and teammates align left with avatar/role header; system notices center. Markdown editor preserves code/symbols verbatim (`snake_case`, `a=b`, `x => y`), collapses GitHub URLs to `owner/repo#123` chips, and turns task document links into inline chips.
- **Folded Turns**: Everything an agent does between two replies groups into one **Turn**:
  - *Live*: Streams open with pulsing status line (`Thinking` / `Running a command` / `Searching the web` / `Starting a subagent` + elapsed timer).
  - *Completed*: Folds into a single scannable line: `✓ Worked · 38s · 3 tools · +34 −3 · 12.3k tokens` (expandable on click).
- **Rich Runner Telemetry Rows**:
  - **Thinking blocks**: Left-rail shimmer -> collapsed `Thought for 12s`, plus Codex headline reasoning bullets.
  - **Tool rows**: Categorized icon (terminal, search, read, edit, web, delegation, MCP), monospace target, exit code chip, duration, and red **Blocked** policy-refusal reason.
  - **Inline Diffs & Changed Files**: File edits show `+N −M` expandable diffs; turns modifying files end with a **"Changed in this turn"** summary card.
  - **Subagent Cards**: Collapsible cards showing subagent prompt, nested tools, elapsed time, and result (parallel subagents group into `"Running 3 subagents · 1 done"`).
  - **Hooks, Auto-Reviews, Web Searches & Status Chips**: Dedicated rows for `PreToolUse` hooks, Codex auto-review verdicts, web searches with favicons, model switches, wait countdowns, and harness chips (`Compacting context`, `Retrying (2 of 5)`, `MCP server failed to start`).
  - **Generated Images**: Wrapping thumbnail grid opening an interactive gallery with keyboard nav & downloads.
  - **Fast Responses** *(experimental)*: Optional small-model instant acknowledgement bubble clearly labeled as platform-generated, not the agent's answer.
- **History Paging**: Cold task opens load the initial request + latest exchange + plan/documents immediately, putting older history behind **More messages** (zero eager download of giant threads).

### 5.2 Composer, Work Modes, Steering & Interrupts
- **Per-Message Work Modes** (cycled via `⌘+.` / `Shift+Tab` or `+` menu):
  - **Auto (`standard`)**: Full execution and deliverables.
  - **Plan (`planning`)**: Shapes the task's `plan` document without modifying code. On the reference-system Runner, puts Codex/Claude into native plan mode and surfaces an **Approve plan / Request changes** confirmation gate (newer plan revisions supersede old approval cards).
  - **Ask (`ask`)**: Read-only Q&A; never edits code or saves task plans.
- **Target Controls**: Switch assignee (hands off task; sending to `done`/`cancelled`/`blocked` reopens it), override **model** and **effort** level (plus Codex Fast mode) per turn.
- **Docked Agent Plan List**: While running, the agent's live step checklist docks right above the composer (`2/5` progress bar, collapsed on mobile, disappears on run end).
- **Mid-Run Queue, Auto-Steer & Interrupt**:
  - Messages or card answers submitted mid-run queue above the composer.
  - **Steer** pushes the message directly into an active turn (supported on native Codex & Pi). Ordinary user follow-ups on steerable runs show a **5-second auto-steer countdown** (`Sending in 4s` with Edit/Cancel).
  - **Interrupt** cleanly cancels the active turn and starts a fresh turn with the queued input (mandatory for plan approvals).
  - Plain messages sent while a run is still *preparing* fold automatically into its first turn rather than cancelling setup.
- **Interaction Card Dismissal**: Dismissing an ordinary question hides it into a compact `"Unanswered question"` row and signals the agent to move on; **dismissal NEVER approves gated requests** (tool actions, credentials, plans, or execution-policy reviews).
- **Enter vs Shift+Enter**: Enter submits by default (`enableLegacyComposerSubmit` flips back to `⌘/Ctrl+Enter`).
- **Background New-Task Creation**: Submitting New Task (`C`) closes the dialog immediately and saves asynchronously with a persistent idempotency key; failures restore the draft + attachments cleanly without clobbering any newer draft.

### 5.3 Resizable Side Pane
- Tabs opened via `+`: **Properties** (Work, Relationships, Execution, Monitor, Watchdog, Context Window `%` + **Compact now**, Provider **Usage Limit** readout, Workspace, About), **Plan** (revision history, diff, lock toggle, pinned Approve/Request Changes bar, decomposition chips), **Artifacts**, **Tasks** (ancestors, subtasks, created-from links), **File Viewer**, and **Skill Tabs**.

---

## 6. Agent Chat (Persistent 1:1 Conversations)

Standard for all workspaces (one persistent conversation per `(company, user, agent)`):
- **Task-Backed Architecture**: Every Agent Chat is stored as an `issues` row with `conversationAgentId` and `conversationUserId`, inheriting the exact same composer, transcript, tools, files, and document panels. Teammates can read it under normal company visibility, but only the owning human can send messages into it.
- **Chat Directory**: Secondary rail listing pinned agents first (drag/keyboard reorderable), then active conversations newest-first with unread counters, then remaining chat-capable roster alphabetically. Opening a contact never creates a DB row or starts a run until the first message is sent.
- **Handoff & Task Proposals**: Chat is for brainstorming, planning, and delegation — never long-running implementation.
  - Runner agents can emit **Task Proposal** cards (draft tasks that don't exist until the user clicks **Accept selected drafts**).
  - Accepted plans copy into each spawned task's `plan` document atomically before scheduling.
  - When a chat-created task reaches `done`, the chat agent wakes and posts a batched completion update back into the conversation.
- **Proactive Agent Messages (`send_chat_message`)**: From any ordinary execution task or routine, an agent can proactively post a digest or update to its standing chat with the task's responsible human (`POST /api/agents/me/chat/messages` with `idempotencyKey`), linking `From PAP-42` and marking the chat unread without waking the chat agent.
- **Session Reset (`/new`)**: Starts fresh provider context inside the same conversation with a visual boundary divider while preserving visible message history, plans, and linked tasks (also resumes a paused chat).
- **Agent Side Panel**: Defaults to the agent's company-wide Tasks (up to 200) and Artifacts (up to 500) so you can inspect everything an agent has produced while talking to it.

---

## 7. Keyed Documents, Inline Annotations & Artifacts

### 7.1 Keyed Documents & Locking
- Issues, routines, and cases support named Markdown documents keyed by slug (`^[a-z0-9][a-z0-9_-]*$`, with `plan` and `workflow` as canonical keys).
- Every save creates an immutable revision with diffing and rollback (`#document-plan` deep links).
- **Document Locking**: Locking a document (e.g. after plan sign-off) makes it read-only for humans; if an agent attempts to write to a locked doc, the server **automatically redirects the write to a derived key** (e.g., `plan-2`) rather than failing.

### 7.2 Google-Docs-Style Document Annotations
- Selecting any passage in a Plan, Artifact, Routine, or Case document opens an anchored comment thread (`⌘⇧M` / `Ctrl+Shift+M`).
- Threads support open / resolved / reopened states, reactions, and deep links.
- Anchors store text/context snapshots and **re-anchor automatically across document edits** (`active -> stale -> orphaned`), preserving orphaned discussion history even if the passage is deleted.
- Adding or replying to a document annotation wakes the task assignee just like a thread comment.

### 7.3 Artifacts Shelf & Previews
- Unified company-wide **Artifacts** view (`/artifacts`) aggregates **Documents**, **Attachments**, and **Work Products** (`pull_request`, `commit`, `document`, `image`, `video`, `preview_url`, `data`, `file`).
- View modes: **Task Stacks** (default paper-stack cards), All files, Images, Videos, Documents, Text, Files; grouped by Task, Parent task, or None.
- **Safe Built-In Previews**:
  - **CSV Viewer**: Lazy table preview with sticky headers, row numbers, and Rendered/Raw toggle (capped at 500 rows × 100 cols in viewer, downloadable in full).
  - **HTML Report Sandbox**: Renders self-contained interactive HTML reports inside a locked-down sandbox iframe (scripts allowed, **zero network/cookies/storage/forms/popups/navigation**).
  - **Media Gallery**: Inline images & videos (`.mp4`, `.webm`, `.mov`) with keyboard navigation.

---

## 8. Command Palette, Announcements & Offline Resilience

- **Command Palette (`⌘K` / `Ctrl+K`)**: Global quick-jump across **Actions** (`C` New task, New agent, New project, `g f` Open file), **Pages**, and fuzzy-ranked search results (**Projects** promoted first with subsequence matching like `mkw -> Marketing Website`, then **Tasks**, then **Agents**). Global shortcuts: `?` shortcuts list, `/` focus search, `C` new task, `g f` file viewer.
- **In-App Announcements**: Server-fetched (SSRF-hardened public HTTPS feed), zero-telemetry product cards with 3 s settle delay, cross-tab dismissal sync (`BroadcastChannel`), and offline dismissal queue.
- **Offline / Outage Resilience**: Single connection banner, `useQueryView` loaded-data-wins rendering, 24-hour per-user read cache, idempotent outbox for queued offline messages/edits, and automatic chunk-error reload on deploy.
