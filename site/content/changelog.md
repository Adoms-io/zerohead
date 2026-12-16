---
title: Changelog
description: Shipped releases of zerohead through v0.22.1, including updates to the local server, web app, terminal UI, adapters, and safety controls.
seo:
  title: Changelog · zerohead
---

Every shipped release of zerohead is signed and published at zerohead.app. By default, zerohead checks once a day for a newer release and installs it between runs without cutting active work short. Read [Updates](/docs/using-zerohead/updates) to switch to notify-only or turn checks off, or follow the [Install guide](/docs/get-started/install) to install the latest release.

## 0.22.1 — 2026-12-16

### Fixed

- The website header stays in place when you switch between Classic and Alpine or between light and dark. The appearance buttons in app settings keep their width too.

### Improved

- Classic now shows the mountain landscape in warm greys on the website and on the desktop app’s Home screen. Alpine keeps the full-colour artwork.

## 0.22.0 — 2026-12-16

### Added

- **Alpine design.** Choose Alpine in **Settings → General → Appearance** for a pine sidebar, new typography and mountain artwork. Classic stays the default. Both designs support light and dark modes. Select **Follow system** to match your device.
- **Website appearance.** Switch between Classic and Alpine or light and dark from the top bar. The app and website remember your choices separately. A circle of squares spreads from the button when you switch. With reduced motion enabled, the change is instant.
- **Workspace search.** Press **Ctrl+K** or **Cmd+K** to find a screen, agent or task. Use **New task** to create work from across the workspace.
- **Monthly spending on Home.** See spending alongside running tasks and check the remaining budget when your company has a monthly limit.

### Fixed

- Unsent assistant messages stay with their original conversation when you switch assistants through search.

## 0.21.0 — 2026-12-16

### Added

- **Per-task model and effort overrides:** Set an optional model or effort override on individual tasks from the web app, terminal UI, MCP tools, or agent CLI without changing the agent's default setup. Runs record whether they used the agent's default or a task override, and agents cannot override their own tasks.
- **Sub-agent project attachments and default inheritance:** Attach projects and a default project to each agent. New work tasks inherit the assignee's default project automatically, and managers can only assign work inside their attached projects.
- **Toggle-gated full sub-agent control:** Turn on **Full sub-agent control** in Settings (off by default, with per-agent overrides; always off for independent and low-trust agents) to let managers inspect and configure their own subordinates, manage subordinate budgets and connector grants, trigger or cancel runs, and inspect bounded run logs — while keeping strict downward scope, allowlisted adapter settings, and existing hire/delete approval gates intact.
- **Owner photo/video task uploads and Company Media Library:** Upload photos and videos when creating a task, on a task page, or on a task comment — locally and over zerohead Connect — with staged uploads committed before agents wake and surfaced under **Task attachments** in run prompts. Browse, filter, preview, download, jump to source, and manage all company media from **More → Media** (`/media`).

## 0.20.5 — 2026-12-15

### Improved

- **Composio multi-account clarity:** Noted in Settings → [Composio](/docs/using-zerohead/composio) (web and terminal UI) and the Composio docs that CLI sign-in connects one account per app for tools, while triggers and multiple accounts for the same app require a Composio project API key.

## 0.20.4 — 2026-12-15

### Improved

- **Composio CLI vs. project key clarity:** Noted in Settings → [Composio](/docs/using-zerohead/composio) (web and terminal UI) that CLI sign-in connects apps and tools, not triggers, and that triggers require a Composio project API key.

## 0.20.3 — 2026-12-15

### Fixed

- **Composio CLI (`0.6.6`) app sign-in links:** Fixed connecting apps through `@composio/cli@0.6.6` when `composio link --no-browser --no-wait` returns a bare dashboard sign-in URL without a pre-created account ID; zerohead now opens the link and binds the newly active account automatically once sign-in finishes.

## 0.20.2 — 2026-12-14

### Improved

- **Dense full-width Connectors grid and inline rename:** Upgraded [Connectors](/docs/using-zerohead/connectors) to a full-width responsive multi-column grid (up to 5 columns on wide displays) with compact cards, a quick filter when more than 6 connectors exist, and inline renaming directly on each card and on connector detail pages.
- **Cleaner Composio account names:** Extracted human labels (`display_name`, `alias`, email, username, `word_id`) from Composio accounts and replaced raw 12-character account IDs with clean numbered fallbacks (`Gmail (2)`, `Gmail (3)`, …) on import.

## 0.20.1 — 2026-12-14

### Fixed

- **Composio CLI (`0.6.6`) subcommands and parsing:** Fixed [Composio](/docs/using-zerohead/composio) app browsing, tool listing, account listing, and account removal when signed in through the pinned `@composio/cli@0.6.6` binary (`dev toolkits list`, `tools list <slug>`, `connections list`, `connections remove --yes`, `logout -y`, and `link --no-browser --no-wait`), updated connection parsing for `0.6.6`'s toolkit-keyed JSON output, and added redacted failure logging plus an offline real-binary contract test.

## 0.20.0 — 2026-12-14

### Added

- **Mark as done split button and transactional subtask cascade (`API_LEVEL = 48`, zero migrations):** Added opt-in `include_subtasks` support to `tasks.update`, MCP `task_set_status` / `task_update`, and `zerohead agent task {status,update} --include-subtasks` ([The zerohead CLI inside a run](/docs/agents/the-cli-inside-a-run)), completing open descendant subtasks atomically in a single SQLite transaction (skipping already-closed and chat tasks, allowing internal subtree blockers while rejecting external open blockers with blocking task details, enforcing org-tree scope for agent calls, preserving active run checkout state, recording per-task activity, Inbox, and live events, and emitting deduplicated external `Unblocked` and `ChildrenDone` wakeups). [Task pages](/docs/using-zerohead/tasks-and-runs) now include a hairline **Mark as done** split button showing the recursive open subtask count (`Mark this and N subtasks as done`) when open descendants exist.

### Changed

- **Documentation and repository maintenance:** Aligned the [adapter guides](/docs/agents/claude-code) and [CLI reference](/docs/reference/command-line) documentation with current shipped behavior, and added GitHub Sponsors funding configuration (`.github/FUNDING.yml`).

## 0.19.1 — 2026-12-14

### Fixed

- **Task title overflow:** Wrapped long unbreakable strings (such as URLs) in page titles and subtitles so [Task pages](/docs/using-zerohead/tasks-and-runs) keep titles inside the main column instead of overlapping the right sidebar.

## 0.19.0 — 2026-12-13

### Added

- **Spend-anomaly detection (`API_LEVEL = 47`, zero migrations):** Detects per-agent UTC daily priced spend spikes (> 4× the last 7 complete days' average and at least $1.00, or quiet 7-day history with at least $1.00 today) from the scheduler pass at most every 10 minutes, surfacing one deduplicated to-read **Spend spike** item per agent per day across [Inbox](/docs/using-zerohead/inbox) (with an **Open spending** link to [Budgets & approvals](/docs/using-zerohead/budgets-and-approvals)), [Notifications](/docs/using-zerohead/notifications), [Chat bridge](/docs/using-zerohead/chat-bridge), and the TUI without reopening dismissed spikes on restart.
- **Task Unblocks relations:** [Task pages](/docs/using-zerohead/tasks-and-runs) now show open tasks waiting on an open task in the hairline relations section, sorted and deduplicated, and automatically hidden once the task closes.
- **Weekly reflection starter routines:** All three starter [Templates](/docs/using-zerohead/templates) now ship with a paused Friday **Weekly reflection** [Routine](/docs/using-zerohead/routines) (`notify = "only_when_needed"`) that reviews recent runs and tasks and records concrete process improvements in memory or reusable skills under `skills/`.

## 0.18.0 — 2026-12-13

### Added

- **Agent self-service Routines:** Added 7 org-tree-scoped MCP tools (`routine_list`, `routine_create`, `routine_update`, `routine_pause`, `routine_resume`, `routine_delete`, `routine_run_now`) so agents can manage scheduled [Routines](/docs/using-zerohead/routines) for themselves or live subordinates below them under existing rate and open-task limits, with `Actor::Agent` activity attribution.
- **Scoped connector discovery and Composio Triggers:** Added `connector_list` (safe metadata only) and 6 trigger MCP tools (`trigger_types`, `trigger_list`, `trigger_create`, `trigger_update`, `trigger_delete`, `trigger_events`) enforced by org-tree scope and effective connector grants on accessible non-CLI [Composio](/docs/using-zerohead/composio) connectors, with `Actor::Agent` activity attribution and trigger cap-hold release kept owner-only.
- **Agent CLI parity and documentation:** Added matching `zerohead agent` CLI subcommands (`agent routines`, `agent routine ...`, `agent connectors`, `agent triggers`, `agent trigger ...`), runner tool summaries, updated built-in agent prompt guidance, and updated [The zerohead CLI inside a run](/docs/agents/the-cli-inside-a-run) documentation (zero SQLite migrations, no `API_LEVEL` bump).

## 0.17.1 — 2026-12-13

### Added

- **`action_needed` Inbox kind and push alerts:** Added `action_needed` (`AgentFlagKind::ActionNeeded`, `InboxItemKind::ActionNeeded`, API level 46, zero SQLite migrations) supporting `wait: true` on `flag_for_owner` and `report_up`, live `"Action needed"` push notifications and separate `action_needed` live-status counts, chat bridge mirroring and reply-to-answer unblocking, MCP/CLI schema and prompt/template guidance, inline reply in Web Inbox and TUI Inbox, and updated [Inbox](/docs/using-zerohead/inbox), [Notifications](/docs/using-zerohead/notifications), and [Chat bridge](/docs/using-zerohead/chat-bridge) documentation.

### Fixed

- **Standalone agent-blocked tasks:** Standalone agent-blocked tasks without a literal `?` now surface under **Needs you** and push as `"Action needed"` (`task_blocked:<id>`, upgrading legacy `note` rows) instead of being downgraded to silent `To read` notes, while literal `?` remains strictly `"Question"` and delegated, dependency-blocked, and pending-approval tasks remain suppressed.

## 0.17.0 — 2026-12-13

### Added

- **Manager orchestration backend:** Tree-scoped MCP read/discovery/update tool parity (`agent_list`, `team_list`, `task_list_below`, `task_update`, `project_list`, `run_list_recent`, and extended `task_create` with `blocked_by`/`project_id`), write-time blocker DAG acyclicity checks, transactional deduplicated `Unblocked` and `ChildrenDone` wakeups, API level 45, and CLI/prompt/template parity.
- **Manager orchestration web UI:** Hairline task relations section on task pages (subtasks, blockers, and dependency picker) and interactive Team org-delegation flow view following `@zerohead/design`.

### Changed

- **Public website (`zerohead.app`):** Refreshed homepage with click-to-copy install block, quiet trust strip, and dark/light UI screenshots; expanded SEO/GEO structured data (JSON-LD), `/llms.txt` and `/llms-full.txt`, and use-case & comparison guides.

## 0.16.3 — 2026-12-12

### Fixed

- **Inbox and task status:** Eliminated false `"Question"` tagging across store Inbox sync, live push notifications, decision count labels (`"N decision(s)"` separate from `"N question(s)"`), and the task detail `"Blocked, waiting on you"` banner by ignoring open child tasks, non-question blocker text, and `?` inside code or URLs, while recording non-question blocked context as quiet `To read` notes.

### Changed

- **Inbox presentation and agent guidance:** Decluttered Inbox cards across the web app, terminal UI, and chat bridges (removed the amber left stripe to follow the design system, added shared concise preview stripping for boilerplate prefixes and duplicated titles, and tightened chat bridge clipping and decision option rendering), and tightened decision-only Inbox guidance in built-in agent prompts, MCP tool schemas, and starter templates.

## 0.16.2 — 2026-12-12

### Fixed

- **Task continuation from the task page dock (web and TUI):** Sending a follow-up message on a `Done` task with a live assignee now saves the comment and reopens the task to `Todo` so the agent wakes with the new context, shows honest dock hints for `Done`, `Cancelled`, and archived or deleted assignees, jumps back from older `?round=` views, shows inline send confirmation, and scrolls the new message and state into view when scrolled down.

## 0.16.1 — 2026-12-12

### Changed

- **Settings organization:** Split the consolidated 22-card Settings screen into five URL-addressable sections (**General**, **Company**, **Tools & integrations**, **Notifications & bridge**, and **Devices & remote**) with a sticky desktop left rail and mobile horizontal strip, transparent redirects for legacy `/settings#<anchor>` links, zero-company `/settings/*` access, targeted in-app deep links, and matching section groups in the terminal UI Settings overview.

## 0.16.0 — 2026-12-12

### Added

- **Standalone continuous chat (`/chat`):** Install-owned 1-on-1 AI chat that defaults to **Independent (no company)**, works with zero companies or across company switches, streams replies live over local WebSocket and zerohead Connect, and supports per-chat harness, model, and effort selection plus an optional read-only **Independent / Company** context toggle that clears the harness session on disconnect, across the web app and terminal UI (`H` / More → Chat). See [Standalone Chat](/docs/using-zerohead/chat).
- **Per-tool connector controls:** Per-tool enable and disable switches (fail-closed in tool listings, direct calls, and approved calls), compact multi-column **Read tools** and **Write tools** sections with toggled descriptions and bulk enable/disable controls in the web app and terminal UI (`v`/`e`/`E`/`X`), and a company-wide **Granular connector control** switch in Settings (off by default so all live agents can use all enabled tools; `G` in TUI). See [Connectors](/docs/using-zerohead/connectors).
- **Local project folder picker:** Browse local host directories and create subfolders directly inside **More → Projects** and **Memory → Skills** in the web app and terminal UI (`Ctrl+B` / **Browse…**), restricted to local computer sessions and refused on remote Connect sessions.
- **Agent media attachments:** Agents can attach PNG, JPEG, WebP, and GIF images (up to 10 MiB), MP4, WebM, and MOV videos (up to 50 MiB), and `http(s)` links to tasks and Personal Assistants via MCP `attach_media` and to Standalone Chat via workspace-confined attachment blocks, with magic-byte sniffing, SVG, symlink, and sensitive-directory rejection, local `HttpOnly` cookie and HTTP `Range` delivery, end-to-end encrypted chunked delivery over zerohead Connect, inline galleries and lightboxes across Assistants, Tasks, and Chat, and sanitized terminal UI summaries. See [Media attachments](/docs/using-zerohead/media-attachments).

### Changed

- **Instant task dispatch from the bottom dock:** Pressing Enter or Send in the bottom task box on an agent's page, Home, or Tasks now creates the task immediately (with a compact inline **Assign task to** selector on Home and Tasks), while **Add details** beside Send opens the full **New task** sheet prefilled with the draft.
- **Calmer, more scannable Inbox cards:** Tightened `To read` and `Earlier` card density with 1-line previews and `Needs you` cards with 1–2 line previews, tucked run feedback and full Markdown bodies behind **Details** / **Hide details**, suppressed duplicate title/body text and boilerplate prefixes (`Summary:`, `Status:`, `TL;DR:`, etc.) across web and TUI, trimmed redundant system-generated Inbox drafts while preserving approval details, and tightened `flag_for_owner` and `report_up` prompt guidance.

### Fixed

- **Task detail page layout:** Sized the desktop grid rows (`auto 1fr`) so a tall History and Links rail no longer stretches a vertical gap between the header and body, balanced the desktop rail width (`252px`), and made the sidebar `Links` list toggleable and collapsed by default.

## 0.15.2 — 2026-12-12

### Changed

- **Cleaner Inbox previews:** Stripped redundant internal UUIDs and resolved known agent, team, task, connector, and routine IDs to human names; collapsed verbose multi-section updates and code or diff blocks to a concise lead preview with **Show more** / **Show less** (`e` in TUI); and instructed agents to keep owner-facing summaries short and UUID-free.
- **Simplified Connectors and triggers:** Placed Triggers first on Composio apps, moved **Who may use it** above **Tools**, collapsed large Composio tool lists behind **Show all** with instant search, tucked per-agent overrides behind **Customize per agent** when company-wide access is on, and streamlined **Add trigger** with smart defaults.

## 0.15.1 — 2026-12-11

### Fixed

- **Composio triggers:** Routed webhook and expiry events for imported accounts, verified Composio's raw UTF-8 `whsec_` webhook signatures alongside base64 keys, sent `user_id` on trigger setup and `"version": "V3"` on webhook setup (safely replacing explicit duplicate subscriptions), normalized flat trigger config forms, rejected CLI connectors explicitly, and surfaced redacted Composio validation errors.

## 0.15.0 — 2026-12-11

### Added

- **Model discovery and unified effort:** Proper model names, per-model effort levels, and zero-token local model and tier discovery across connected harnesses and OpenRouter.
- **Personal Assistants:** Ongoing 1-on-1 chat threads for independent agents in the web app and terminal UI, with private memory and one-click promotion to tracked tasks. See [Personal Assistants](/docs/using-zerohead/assistants).
- **Automatic fallback models:** Ordered per-agent and company default fallback chains for subscription usage windows, sign-outs, and transient overload errors. See [Fallback models](/docs/using-zerohead/fallback-models).
- **Company Skills and learning loop:** Structured Markdown skills in company, team, and agent memory, progressive disclosure in prompts, run feedback (`👍`/`👎`), and read-only external skill folder import or linking. See [Company Skills](/docs/using-zerohead/skills).
- **Per-task Git worktrees and optional sandboxes:** Isolated branches per task with diff, merge, pull request, and discard actions, plus optional Docker and SSH execution sandboxes. See [Worktrees and sandboxes](/docs/using-zerohead/worktrees).
- **Chat-app bridge:** Optional Telegram, Slack, WhatsApp, and Telegram voice-note bridge for Inbox mirroring, approvals, replies, and quick tasks under a strict single-owner allowlist. See [Chat bridge](/docs/using-zerohead/chat-bridge).
- **Company starter templates and portable export/import:** Built-in starter templates and secret-stripped company bundles for exporting and importing setups paused-first. See [Templates and Export](/docs/using-zerohead/templates).
- **Antigravity (`agy`) agent harness:** First-class Antigravity support with model and effort discovery and quota fallback. See [Antigravity](/docs/agents/antigravity).
- **Signed release notes ("What's new"):** Displayed before and after updating across the web app, terminal UI, and CLI.

## 0.14.0 — 2026-12-11

### Added

- **Owner Inbox and escalation:** Owner Inbox with `flag_for_owner` and employee `report_up` workflows, live unread counts, and answer propagation. See [Inbox and reporting up](/docs/using-zerohead/inbox).
- **Routine notification modes:** Per-routine notification settings (`each_time`, `only_when_needed`, `never`). See [Routines](/docs/using-zerohead/routines).

## 0.13.0 — 2026-12-10

### Added

- **Composio CLI sign-in:** Direct Composio CLI sign-in and tool execution without requiring a project key. See [Composio](/docs/using-zerohead/composio).
- **Live push status notifications:** Per-company live status notifications on paired devices. See [Notifications](/docs/using-zerohead/notifications).

### Fixed

- Kept the sidebar agents list from scrolling unnecessarily when a working agent ring pulses.

## 0.12.0 — 2026-12-10

### Added

- **Manager pause, resume, and deletion controls:** Added `agent_pause`, `agent_resume`, and optional immediate agent deletion controls.

## 0.11.0 — 2026-12-10

### Added

- **Composio account import and connector defaults:** Direct Composio account import across user IDs, full toolkit and tool paging, optional outside tool call approvals, company-wide default connector access, and full agent settings on `hire_agent` and `agent_update`.

### Changed

- Removed hiring caps.

### Fixed

- Clearer blocked-ask handling and browser tab working indicator updates.

## 0.10.1 — 2026-12-09

### Fixed

- Sidebar scroll behavior and minor UI alignment polish.
