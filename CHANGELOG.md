# Changelog

All notable changes to zerohead are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.22.1] - 2026-12-16

### Fixed

- The website header stays in place when you switch between Classic and Alpine or between light and dark. The appearance buttons in app settings keep their width too.

### Improved

- Classic now shows the mountain landscape in warm greys on the website and on the desktop app’s Home screen. Alpine keeps the full-colour artwork.

## [0.22.0] - 2026-12-16

### Added

- **Alpine design.** Choose Alpine in **Settings → General → Appearance** for a pine sidebar, new typography and mountain artwork. Classic stays the default. Both designs support light and dark modes. Select **Follow system** to match your device.
- **Website appearance.** Switch between Classic and Alpine or light and dark from the top bar. The app and website remember your choices separately. A circle of squares spreads from the button when you switch. With reduced motion enabled, the change is instant.
- **Workspace search.** Press **Ctrl+K** or **Cmd+K** to find a screen, agent or task. Use **New task** to create work from across the workspace.
- **Monthly spending on Home.** See spending alongside running tasks and check the remaining budget when your company has a monthly limit.

### Fixed

- Unsent assistant messages stay with their original conversation when you switch assistants through search.

## [0.21.0] - 2026-12-16

### Added
- **Per-task model and effort overrides (API level 49):** Tasks now accept optional `model_override` and `effort_override` settings across the web app, terminal UI, MCP tools (`task_create`, `task_update`), and `zerohead agent task` CLI. Overrides apply per run without mutating the agent's default config, record `model_source` provenance on runs, and prevent agents from overriding their own tasks.
- **Sub-agent project attachments and default inheritance (API level 50):** Attach one or more projects and an optional default project to any agent across the web app, terminal UI, hiring flow, and MCP tools. Work tasks (and non-chat work introductions) automatically inherit the assignee's default project, while managers stay scoped to projects attached to them.
- **Toggle-gated full sub-agent control (API level 51):** Added an explicit owner-controlled setting in Settings → **Full sub-agent control** (off by default) plus per-agent tri-state overrides (Follow company / On / Off; always off for independent and low-trust agents). When enabled, managers unlock subordinate-scoped MCP tools (`agent_get`, `agent_update`, `agent_run_now`, `agent_connector_grants`, `agent_connector_grant_set`, `budget_list`, `budget_set`, `budget_delete`, `run_log`, `run_cancel`, `skill_list`) while preserving hard safety boundaries (downward org-tree scope, allowlisted adapter settings, no secret leakage, no widening connector revokes, bounded run logs, and orthogonal hire/delete approval gates).
- **Owner photo/video task uploads and Company Media Library (API level 52):** Upload photos (PNG, JPEG, WebP, GIF up to 10 MiB; SVG rejected) and videos (MP4, WebM, MOV up to 50 MiB) when creating a task, on a task page, or on a task comment — locally and over zerohead Connect via chunked `/ws` uploads staged before agent wakeups. Browse all company media across tasks, Personal Assistants, and company-linked Standalone Chats on **More → Media** (`/media`) with filters, search, SQL-pushed keyset pagination, inline preview, download, deep source links, and delete. Task runs also receive a `## Task attachments` prompt section (with read-only local paths on non-sandboxed runs).

## [0.20.5] - 2026-12-15

### Improved
- **Composio multi-account note:** Clarified in Settings → Composio (Web and TUI) and the Composio docs that CLI sign-in connects one account per app for tools, while triggers and multiple accounts for the same app require a Composio project API key.

## [0.20.4] - 2026-12-15

### Improved
- **Composio settings card triggers note:** Clarified in Settings → Composio (Web and TUI) that CLI sign-in connects apps and tools, not triggers, and that triggers require a Composio project API key.

## [0.20.3] - 2026-12-15

### Fixed
- **Composio CLI (`0.6.6`) bare-URL `link` output:** Updated `parse_link` and `composio_cli::connect` to accept the bare dashboard sign-in URL printed by `@composio/cli@0.6.6` (`composio link <toolkit> --no-browser --no-wait`) without a pre-created `connected_account_id`, and updated the CLI poller and account refresh to discover and bind the newly active account once sign-in finishes in the browser.

## [0.20.2] - 2026-12-14

### Improved
- **Connectors page layout & inline rename:** Switched `/connectors` to a full-width, denser responsive multi-column grid (up to 5 columns on wide screens) with a quick filter box when more than 6 connectors are present, and added inline renaming directly on connector cards and on connector detail pages (`connectors.update`).
- **Composio imported account naming:** Extended Composio account label extraction (`display_name`, `alias`, `data.email`, `username`, `name`, `word_id`) and replaced raw 12-character Composio account ID suffixes with clean numbered fallbacks (`Gmail (2)`, `Gmail (3)`, …) when no label is returned.

## [0.20.1] - 2026-12-14

### Fixed
- **Composio CLI (`0.6.6`) compatibility:** Updated `zerohead-connectors` to invoke `@composio/cli@0.6.6`'s actual subcommands and flags (`dev toolkits list --limit 100 [--query]`, `tools list <slug> --limit 1000 [--query]`, `connections list`, `connections remove <id> --yes`, `logout -y`, and `link <slug> --no-browser --no-wait`), parsed `connections list`'s toolkit-keyed JSON output (including `{}` when empty), added redacted `tracing::warn!` logging on non-zero CLI exits, and added an offline real-binary contract test.

## [0.20.0] - 2026-12-14

### Added
- **Mark as done split button & transactional subtask cascade (`include_subtasks`, API level 48, zero SQLite migrations):** Added opt-in `include_subtasks` support to `tasks.update`, MCP `task_set_status` / `task_update`, and `zerohead agent task {status,update} --include-subtasks`, executing recursive descendant completion atomically inside a single SQLite transaction (skipping already-closed and chat tasks, allowing internal subtree blockers while rejecting external open blockers with blocking task details, enforcing org-tree scope for agent calls, preserving active run checkout state, recording per-task activity/Inbox/live events, and emitting deduplicated external `Unblocked`/`ChildrenDone` wakeups). Added a calm hairline **Mark as done** split button on Web task detail pages (`MarkDoneSplitButton`, gated on API level 48) showing the recursive open subtask count (`Mark this and N subtasks as done`) when open descendants exist.

### Changed
- **Documentation & repository maintenance:** Aligned adapter and CLI reference documentation (`zerohead.app` docs) with current shipped behavior, and added GitHub Sponsors funding configuration (`.github/FUNDING.yml`).

## [0.19.1] - 2026-12-14

### Fixed
- Web app: wrapped long unbreakable strings (such as URLs) in page titles and subtitles (`.say`, `.sub`) so task titles no longer overflow into the right sidebar on task detail pages.

## [0.19.0] - 2026-12-13

### Added
- Spend-anomaly detection (`InboxItemKind::SpendAnomaly`, API level 47, zero SQLite migrations): detects per-agent UTC daily priced spend spikes (> 4× the prior 7 complete days' average and >= $1.00, or quiet 7-day history with >= $1.00 today) from the scheduler pass at most every 10 minutes; records at most one deduplicated to-read **Spend spike** Inbox item per agent per UTC day (never reopening dismissed items on restart), with Web Inbox (`Open spending` link to `/budgets/costs`), Chat bridge mirroring and `Mark read` button, live `"Spend spike"` push alerts, and TUI Inbox support.
- Task **Unblocks** relations (web): task detail pages now list open tasks waiting on an open task in the relations section (sorted and deduplicated, omitted once the task is done or cancelled).
- Weekly reflection starter routines: all three starter templates (`solo-saas-founder`, `software-eng-team`, `growth-outreach-studio`) now include a paused Friday **Weekly reflection** routine (`notify = "only_when_needed"`) to review recent runs and tasks and capture reusable lessons in memory or `skills/` via `memory_write`.

## [0.18.0] - 2026-12-13

### Added
- Agent self-service Routines: added 7 org-tree-scoped MCP tools (`routine_list`, `routine_create`, `routine_update`, `routine_pause`, `routine_resume`, `routine_delete`, `routine_run_now`) so agents can manage scheduled routines for themselves or live subordinates below them under existing rate and open-task limits, with `Actor::Agent` activity attribution.
- Scoped connector discovery and Composio Triggers: added `connector_list` (safe metadata only) and 6 trigger MCP tools (`trigger_types`, `trigger_list`, `trigger_create`, `trigger_update`, `trigger_delete`, `trigger_events`) enforced by org-tree scope and effective connector grants on accessible non-CLI Composio connectors, with `Actor::Agent` activity attribution and trigger cap-hold release kept owner-only.
- Agent CLI, prompts, and docs (zero SQLite migrations, no `API_LEVEL` bump): added full `zerohead agent` CLI parity (`agent routines`, `agent routine ...`, `agent connectors`, `agent triggers`, `agent trigger ...`), runner tool summaries, built-in agent prompt guidance, and updated CLI-inside-a-run documentation.

## [0.17.1] - 2026-12-13

### Added
- `action_needed` Inbox kind (`AgentFlagKind::ActionNeeded`, `InboxItemKind::ActionNeeded`, API level 46, zero SQLite migrations) supporting `wait: true` on `flag_for_owner` and `report_up`, live `"Action needed"` push notifications and separate `action_needed` live-status counts, chat bridge mirroring and reply-to-answer unblocking, MCP/CLI schema & prompt/template guidance, inline reply in Web Inbox and TUI Inbox, and updated Inbox/Notifications/Chat bridge documentation.

### Fixed
- Standalone agent-blocked tasks without a literal `?` now surface under **Needs you** and push as `"Action needed"` (`task_blocked:<id>`, upgrading legacy `note` rows) instead of being downgraded to silent `To read` notes, while literal `?` remains strictly `"Question"` and delegated, dependency-blocked, and pending-approval tasks remain suppressed.

## [0.17.0] - 2026-12-13

### Added
- Manager orchestration backend: tree-scoped MCP read/discovery/update tool parity (`agent_list`, `team_list`, `task_list_below`, `task_update`, `project_list`, `run_list_recent`, and extended `task_create` with `blocked_by`/`project_id`), write-time blocker DAG acyclicity checks, transactional deduplicated `Unblocked` and `ChildrenDone` wakeups, API level 45, and CLI/prompt/template parity.
- Manager orchestration web UI: hairline task relations section on task pages (subtasks, blockers, and dependency picker) and interactive Team org-delegation flow view following `@zerohead/design`.

### Changed
- Public website (`zerohead.app`): refreshed homepage with click-to-copy install block, quiet trust strip, and dark/light UI screenshots; expanded SEO/GEO structured data (JSON-LD), `/llms.txt` and `/llms-full.txt`, and use-case & comparison guides.

## [0.16.3] - 2026-12-12

### Fixed
- Inbox & task status: eliminated false `"Question"` tagging across store Inbox sync, live push notifications, decision count labels (`"N decision(s)"` separate from `"N question(s)"`), and the task detail `"Blocked, waiting on you"` banner by ignoring open child tasks, non-question blocker text, and `?` inside code or URLs, while recording non-question blocked context as quiet `To read` notes.

### Changed
- Inbox presentation & agent guidance: decluttered Inbox cards across web, TUI, and chat bridges (removed the amber `border-left` stripe per `DESIGN.md`, shared concise preview stripping for boilerplate prefixes and duplicated titles, and tightened chat bridge clipping and decision option rendering), and tightened decision-only Inbox guidance in built-in agent prompts, MCP tool schemas, and starter templates.

## [0.16.2] - 2026-12-12

### Fixed
- Task continuation from the task page dock (web & TUI): sending a follow-up message on a `Done` task with a live assignee now saves the comment and reopens the task to `Todo` so the agent wakes with the new context, shows honest dock hints for `Done`, `Cancelled`, and archived/deleted assignees, jumps back from older `?round=` views, shows inline send confirmation, and scrolls the new message/state into view when scrolled down.

## [0.16.1] - 2026-12-12

### Changed
- Settings: split the consolidated 22-card Settings screen into five URL-addressable sections (**General**, **Company**, **Tools & integrations**, **Notifications & bridge**, and **Devices & remote**) with a sticky desktop left rail and mobile horizontal strip (`plan/45`), transparent redirects for legacy `/settings#<anchor>` links, zero-company `/settings/*` access, targeted in-app deep links, and matching section groups in the TUI Settings overview.

## [0.16.0] - 2026-12-12

### Added
- Standalone continuous chat (`/chat`, API level 42): install-owned 1-on-1 AI chat that defaults to **Independent (no company)**, works with zero companies or across company switches, streams replies live over local WebSocket and zerohead Connect, supports per-chat harness/model/effort selection and an optional read-only **Independent / Company** context toggle that clears the harness session on disconnect, across Web UI and TUI (`H` / More → Chat).
- Connectors: per-tool enable/disable (`Connector.disabled_tools`, fail-closed in `tools/list`, direct calls, and `approval_run`), compact multi-column **Read tools** and **Write tools** sections with toggled descriptions and bulk enable/disable controls in the web app and TUI (`v`/`e`/`E`/`X`), and a company-wide **Granular connector control** switch in Settings (`granular_connector_access`, off by default so all live agents can use all enabled tools; `G` in TUI).
- Project folder picker: browse local host directories and create subfolders directly inside **More → Projects** and **Memory → Skills** in the web app (`FolderPickerSheet`) and terminal UI (`Ctrl+B` / **Browse…**), backed by local-only `fs.list_dirs` and `fs.create_dir` RPCs (`API_LEVEL = 43`, refused on remote Connect sessions).
- Agent media attachments (`plan/44`, API level 44): agents can attach PNG/JPEG/WebP/GIF images (<= 10 MiB), MP4/WebM/MOV videos (<= 50 MiB), and `http(s)` links to tasks/Personal Assistants via MCP `attach_media` and to Standalone Chat via workspace-confined `zerohead-attach` blocks (preserving `RunSpec.mcp = None`), with magic-byte sniffing, SVG/symlink/sensitive-dir rejection, local `HttpOnly` cookie + HTTP `Range` delivery, E2EE chunked `/ws` delivery under Connect's `blob:` CSP, inline `AttachmentGallery` + `AttachmentLightbox` across Assistants/Tasks/Chat, and sanitized TUI summaries.

### Changed
- Instant task dispatch from the bottom dock (`plan/39`): pressing Enter or Send in the bottom task box on an agent's page, Home, or Tasks now creates the task immediately (with a compact inline **Assign task to** selector on Home and Tasks), while **Add details** beside Send opens the full **New task** sheet pre-filled with the draft.
- Inbox: make cards calmer and more scannable (`plan/40`): tighten `To read` and `Earlier` card density with 1-line (`~120` char) previews and `Needs you` cards with 1–2 line (`~180` char) previews, tuck `RunFeedbackBar` and full Markdown bodies behind **Details** / **Hide details**, suppress duplicate title/body text and boilerplate prefixes (`Summary:`, `Status:`, `TL;DR:`, etc.) in both web and TUI, trim redundant system-generated Inbox drafts (preserving `Approval.details`), and tighten `flag_for_owner` / `report_up` prompt guidance.

### Fixed
- Task detail page: size the desktop grid rows (`auto 1fr`) so a tall History/Links rail no longer stretches a vertical gap between the header and body, balance the desktop rail width (`252px`), and make the sidebar `Links` list toggleable and collapsed by default.

## [0.15.2] - 2026-12-12

### Changed
- Inbox: strip redundant internal UUIDs and resolve known agent, team, task, connector, and routine UUIDs to human names; collapse verbose multi-section updates and code/diff blocks to a concise lead preview with **Show more** / **Show less** (`e` in TUI); and instruct agents to keep owner-facing summaries short and UUID-free.
- Connectors & triggers: simplify the connector detail page (placing Triggers first on Composio apps, moving **Who may use it** above **Tools**, collapsing large Composio tool lists behind **Show all** with instant search, and tucking per-agent overrides behind **Customize per agent** when company-wide access is on) and streamline **Add trigger** with smart defaults (**Create a task**, auto-selected single trigger/agent, and optional/prefilled settings plus task caps tucked under **More options**).

## [0.15.1] - 2026-12-11

### Fixed
- Composio triggers: route webhook and expiry events for imported accounts, verify Composio's raw UTF-8 `whsec_` webhook signatures alongside base64 keys, send `user_id` on trigger setup and `"version": "V3"` on webhook setup (safely replacing explicit duplicate subscriptions), normalize flat trigger config forms, reject CLI connectors explicitly, and surface redacted Composio validation errors.

## [0.15.0] - 2026-12-11

### Added
- Model discovery and unified effort: proper model names, per-model effort levels, and zero-token local model/tier discovery across connected harnesses and OpenRouter.
- Personal Assistants: ongoing 1-on-1 chat threads for independent agents in the web app and TUI, with one-click promotion to tracked tasks.
- Automatic fallback models: ordered per-agent and company default fallback chains for subscription usage windows, sign-outs, and transient overload errors.
- Company Skills and learning loop: structured Markdown skills in company, team, and agent memory, progressive disclosure in prompts, run feedback (`👍`/`👎`), and read-only external skill folder import/link.
- Per-task Git worktrees and optional sandboxes: isolated branches per task with diff/merge/PR/discard actions, plus optional Docker and SSH execution sandboxes.
- Chat-app bridge: optional Telegram, Slack, WhatsApp, and voice-note bridge for Inbox mirroring, approvals, replies, and quick tasks under a strict single-owner allowlist.
- Company starter templates and portable export/import: built-in templates and secret-stripped company bundles for exporting and importing setups paused-first.
- Antigravity (`agy`) agent harness: first-class Antigravity support with model/effort discovery and quota fallback.
- Signed release notes ("What's new") displayed before and after updating across the web app, TUI, and CLI.

## [0.14.0] - 2026-12-11

### Added
- Owner Inbox with `flag_for_owner` and employee `report_up` workflows, live unread counts, and answer propagation.
- Routine notification modes (`each_time`, `only_when_needed`, `never`).

## [0.13.0] - 2026-12-10

### Added
- Composio CLI sign-in and direct tool execution without requiring a project key.
- Live push status notifications per company.

### Fixed
- Kept the sidebar agents list from scrolling unnecessarily when a working agent ring pulses.

## [0.12.0] - 2026-12-10

### Added
- Manager pause and resume controls (`agent_pause`, `agent_resume`) and optional immediate agent deletion (`agents_delete_without_approval`).

## [0.11.0] - 2026-12-10

### Added
- Direct Composio account import across user IDs, full toolkit and tool paging, and optional outside tool call approvals.
- Company-wide default connector access (`agents_use_all_connectors`) and full agent settings on `hire_agent` and `agent_update`.

### Changed
- Removed hiring caps.

### Fixed
- Clearer blocked ask handling and browser tab working indicator updates.

## [0.10.1] - 2026-12-09

### Fixed
- Sidebar scroll behavior and minor UI alignment polish.
