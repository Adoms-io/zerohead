# 36. Company templates and portable export/import

Status: built 2026-12-11 (API level 36, zero SQLite migrations, 149 RPC methods). Builds on `plan/22` (teams, team budgets, and team memory), `plan/20` (routines), `plan/14` (independent agents and per-agent memory), `plan/16` (paused-first agent creation), and `plan/05` (`crates/memory`, `crates/engine/src/agent_config.rs`).

## 1. Why

Two real problems share one solution:

- **Blank-slate onboarding is slow.** A new user who installs zerohead starts with an empty company: zero teams, zero agents, empty memory, no routines, and no budgets. Writing good agent instructions, wiring a reporting tree, and structuring `memory/decisions/`, `memory/skills/`, and `memory/knowledge/` from scratch takes hours before the first useful run happens.
- **Working setups are trapped inside one `company.sqlite`.** An owner who runs multiple product companies (for example, Dwellyo and zerohead) — or who wants to back up a company's org chart and memory in git, clone a proven engineering/growth setup onto a second machine, or share a template with another founder — has no clean way to export the *structure* of a company without dragging along secrets, local paths, run logs, tasks, and spend history.

This plan defines one **Company Bundle** format used for all three jobs:

1. **Exporting** any existing company into a clean, secret-free, git-diffable folder or `.zerohead.tar.gz` archive.
2. **Importing** a bundle into a new company on any machine, safely remapping agent tools/models to the harnesses connected there and starting every agent **paused** so importing never spends money.
3. **Built-in starter templates** embedded in the `zerohead` binary, using the exact same bundle format and importer — zero network dependency and zero second code path.

## 2. The Company Bundle format

A Company Bundle has two identical representations:

- **Plain directory** (e.g. `./my-company.zerohead/`): human-readable, diffable, easy to keep in git and review in pull requests.
- **Single-file archive** (`<slug>.zerohead.tar.gz`): a gzipped POSIX tar archive of that exact directory tree, for one-click download/upload in the web app or sharing with someone else.

### 2.1 Directory layout

```text
my-company.zerohead/
├── company.toml                  # Versioned manifest (schema_version = 1)
├── agents/
│   ├── ceo/
│   │   └── instructions.md       # Multiline instructions as plain Markdown
│   ├── eng-lead/
│   │   └── instructions.md
│   └── research-solo/
│       ├── instructions.md
│       └── memory/               # Only for independent agents (plan/14)
│           ├── decisions/
│           ├── knowledge/
│           └── skills/
├── memory/                       # Company & team memory (committed HEAD tree)
│   ├── decisions/
│   │   └── principles.md
│   ├── knowledge/
│   │   └── product.md
│   ├── skills/
│   │   └── code-review.md
│   └── teams/
│       └── engineering/          # Keyed by team slug, NEVER database UUID
│           └── conventions.md
└── tasks.toml                    # Optional: only when --include-task-templates is passed
```

### 2.2 Manifest (`company.toml`)

TOML is the canonical format because it is readable, supports comments for template authors, and diffs cleanly in git. (`company.json` with the exact same schema is also accepted on import for tooling.)

```toml
schema_version = 1

[company]
name = "Acme Studio"
description = "Small product engineering and growth company."

[settings]
agents_edit_own_instructions = false
agents_hire_without_approval = false
agents_use_all_connectors = true
outside_calls_need_approval = true
agents_delete_without_approval = false

# Optional workspace slots (names only — local paths are NEVER exported)
[[projects]]
slug = "app"
name = "Main repository"

[[teams]]
slug = "engineering"
name = "Engineering"
parent_agent = "ceo"          # slug of parent agent, or parent_team = "…", or omitted (top)

[[agents]]
slug = "ceo"
name = "Ada"
title = "Chief of Staff"
# reports_to / team omitted -> reports to You (the owner)
independent = false
trust = "trusted"
heartbeat_interval_s = 3600
instructions_file = "agents/ceo/instructions.md"

  [agents.runtime]
  recommended_adapter = "claude_code"
  recommended_model = "sonnet"
  # Non-secret adapter hints only (permission_mode, sandbox, thinking,
  # allowed_tools, disallowed_tools, tools, exclude_tools, auto_approve).
  # Never env, headers, command, session_dir, or url.
  disallowed_tools = "WebFetch"

[[agents]]
slug = "backend"
name = "Bo"
title = "Backend Engineer"
team = "engineering"          # reports_to is derived from the team on import (plan/22)
trust = "trusted"
instructions_file = "agents/backend/instructions.md"

  [agents.runtime]
  recommended_adapter = "codex"
  recommended_model = "gpt-5"

[[routines]]
slug = "morning-brief"
title = "Morning briefing"
agent = "ceo"
schedule = { kind = "weekdays", days = ["mon", "tue", "wed", "thu", "fri"], at = "08:30" }
time_zone = "local"           # "local" adopts the importing machine's IANA zone, or explicit e.g. "America/New_York"
notify = "each_time"          # each_time | only_when_needed | never
paused = false                # desired schedule state once agents are resumed
instructions = """
Summarize yesterday's finished tasks, open blockers, and today's top priorities.
"""

[[budgets]]
scope = "company"             # company | team | agent
limit_dollars = 50.00         # converted to limit_e7 on import (exact integer math, no float drift)
warn_percent = 80
hard_stop = true
reservation_dollars = 0.50

[[budgets]]
scope = "team"
team = "engineering"
limit_dollars = 30.00
warn_percent = 80
hard_stop = true
```

### 2.3 Determinism and slugs

- **No database UUIDs or timestamps** appear anywhere in a bundle. Teams, agents, projects, and routines are referenced by lowercase ASCII slugs (`[a-z0-9][a-z0-9-]{0,47}`), generated deterministically from names on export (`"Engineering"` → `"engineering"`, collisions disambiguated as `"engineering-2"`).
- **Team memory rewriting:** `MemoryRepo` stores team pages under `memory/teams/<team-id>/…` (`plan/22` milestone 4). On export, `<team-id>` is rewritten to `<team-slug>`. On import, `<team-slug>` is rewritten to the newly created `TeamId`. Any `memory/teams/<unknown>/…` folder for a deleted team is skipped with a notice.
- **Independent agent memory:** an independent agent's memory (`plan/14`, stored under `<company_dir>/agents/<id>/memory/`) is exported into `agents/<slug>/memory/` and imported into `<new_company_dir>/agents/<new_id>/memory/`.
- **Deterministic ordering:** teams, agents, routines, budgets, and tar entries are sorted by slug/path with normalized LF line endings and zeroed tar mtime/uid/gid, so exporting an unchanged company twice produces byte-identical files (clean `git diff`).

## 3. Strict secret and runtime stripping (hard invariant)

Exporting is designed so a user can publish a bundle to a public GitHub repo without leaking credentials, private runtime data, or machine-specific paths. This invariant is enforced in a dedicated Rust crate (`crates/bundle` or module in `crates/engine`) — never left to the UI.

### 3.1 Always stripped (never exported)

| Category | What is stripped | Why |
|---|---|---|
| **Adapter secrets** | `adapter_config.env` and `adapter_config.headers` (both values and keys) | Holds API keys, bearer tokens, and private headers (`crates/engine/src/agent_config.rs`). |
| **Machine-local adapter settings** | `adapter_config.command`, `adapter_config.session_dir`, `adapter_config.url` (for `http`/`process` agents) | Paths on one computer or private webhook URLs do not belong in portable bundles. (`http`/`process` agents export with a warning and remap to a connected harness on import.) |
| **Connectors & outside auth** | `connectors`, `connector_grants`, `connector_calls`, `triggers`, `trigger_events`, Composio accounts/tokens, OpenRouter key, `connector.key` | Credentials and third-party accounts are install/owner-specific. |
| **Local project paths** | `projects.path` | Exporting `/home/alice/secret-client` leaks local usernames and fails on another OS. Exported `[[projects]]` keep `slug` and `name` only; the owner points them to local folders after import. |
| **Runtime & financial history** | `runs`, `run_events`, `wakeups`, `costs`, `budget_incidents`, `spend_fault`, `approvals`, `inbox_items`, `agent_reports`, `activity`, `tasks`, `task_comments` | Runtime state, conversation transcripts, and spend records are private operational data, not company design. |
| **Archived & deleted agents** | Any agent with `archived_at IS NOT NULL` or `deleted_at IS NOT NULL` | Only the live org chart is exported; archived agents' private memory is never exported. |
| **Transient & unapproved memory** | `memory/handoffs/`, `memory-pending/` proposals, `memory/.git/` history, `memory-index.sqlite` | Handoffs are stale run logs; `.git` history can retain previously deleted secrets; pending proposals were never approved by the owner. |

### 3.2 Secret-scan warning on export

Even after structural stripping, a user might have pasted an API key into a memory page or agent instruction by mistake. Before writing the final bundle, the exporter runs a fast deterministic scan across all exported `.md` and `.toml` text for high-confidence secret shapes (`sk-…`, `sk-ant-…`, `ghp_…`, `gho_…`, `xoxb-`, `xapp-`, `AIza…`, `AKIA…`, `-----BEGIN … PRIVATE KEY-----`, `zhc_`, `zhd_`):

- Default: reports every matched file and line number (never printing the matched secret itself) as a warning in CLI output and in the Web export confirmation sheet before download.
- `--strict` (CLI) or **Block export if anything looks like a secret** (Web): refuses to export until the owner removes the match or confirms override.

### 3.3 Optional non-secret task templates

By default, **no tasks** are exported. Passing `--include-task-templates` (CLI) exports only open `backlog`/`todo` tasks explicitly tagged or selected by the owner into `tasks.toml` (`title`, `description`, `priority`, `assignee_agent` or `assignee_team` slug, `project` slug) — never comments, runs, costs, or closed tasks.

## 4. Harness and model remapping on import

A bundle authored on a machine running Claude Code and Codex must import cleanly onto a machine that only has OpenCode or Pi connected (or no harness connected yet).

### 4.1 Mapping rules

On import, the server inspects `state.harnesses.list()` (connected harnesses) and OpenRouter key status (`crates/store/src/openrouter.rs`), then builds a preview mapping for every agent in the bundle:

1. **Exact match connected:** if `recommended_adapter` is connected on this computer, keep it along with its compatible non-secret `adapter_config` keys (validated through `crates/engine/src/agent_config.rs::prepare`).
2. **Not connected → automatic fallback:** if `recommended_adapter` is not connected, map it to the computer's primary connected harness (in owner preference order, or the only connected harness), clearing incompatible adapter-specific keys (`permission_mode`, `sandbox`, `thinking`, `provider`, etc.) and clearing `recommended_model` unless the fallback harness accepts the same model ID.
3. **No harness connected yet:** keep `recommended_adapter` (or default to `claude_code`), warn clearly in the preview (`"Claude Code is not connected yet — connect it in Settings → Agent tools before resuming these agents"`), and still allow import because all imported agents start **paused**.
4. **Owner overrides:** in the Web import preview (and via CLI `--adapter <kind>` to override all agents, or `--map claude_code=codex` per adapter), the owner can pick any connected harness and model before confirming.

### 4.2 Spending safety and atomic import

- **Everything starts paused:** every imported agent is created with `AgentStatus::Paused` (`paused: true` in `NewAgent`), and imported routines start paused (or skipped while their agent is paused — recommended: import routines with their desired schedule preserved while agents are paused, or pause routines too; §7 Q3). **Importing a bundle never starts a run and spends $0.00.**
- **Optional introduction on resume:** mirroring `plan/16`'s **Wait before its first run**, the import dialog offers a checkbox (off by default, since template agents already have full instructions): **Queue an introduction run when each agent is resumed**. When ticked, agents are created via `create_agent_with_introduction` with `paused: true`, so each agent's introduction runs once only when the owner resumes it.
- **All-or-nothing creation:** import validates the entire bundle first (schema version, slug syntax, team/manager tree acyclicity via `teams::settle`, `adapter_config` validation, routine schedule & IANA zone check, memory path & size checks). It writes into a staging company directory and only inserts the row into `instance.sqlite` (`companies`) after `company.sqlite` and `MemoryRepo` succeed; any error removes the staging directory cleanly so no half-imported company is ever left behind.
- **Archive hardening:** when reading a `.zerohead.tar.gz`, enforce strict limits before extracting to memory/staging:
  - Reject symlinks, hard links, device nodes, absolute paths, and any `..` path component.
  - Cap at **500 files**, **16 MiB** total uncompressed size (defending against gzip bombs), and **256 KiB** per memory page (matching `MAX_PAGE_BYTES` in `crates/memory/src/lib.rs`).
  - All memory paths pass `MemoryRepo`'s `validate_path` and land in one clean initial git commit (`"Imported from template: <name>"` or `"Imported from bundle"`).

## 5. Built-in starter templates

Shipped directly inside the `zerohead` binary (embedded from `templates/` in the repo via `include_str!`), using the exact same `company.toml` + `agents/` + `memory/` layout as user bundles so every starter template is tested by the same validator and importer.

### 5.1 Initial curated catalog (3 templates)

| Template ID | Display name | Org structure | Routines & budgets | Starter memory |
|---|---|---|---|---|
| `solo-saas-founder` | **Solo SaaS Founder** | **Ada** (Chief of Staff, reports to You), **Bo** (Full-Stack Engineer, reports to Ada), **Cy** (Growth & Support, reports to Ada) | Weekday 08:30 morning briefing (Ada); Weekly product & metrics review (Ada); $50/mo company budget (hard stop) | `knowledge/product.md` (fill-in template), `decisions/principles.md`, `skills/shipping-checklist.md` |
| `software-eng-team` | **Software Engineering Team** | **Ada** (Tech Lead, reports to You) managing team **Engineering** with **Bo** (Backend), **Cy** (Frontend), and **Dee** (QA & Review) | Daily issue & PR triage (Ada); Weekly dependency & test health check (Dee); $80/mo company budget + $60/mo Engineering team budget | `decisions/architecture.md`, `skills/code-review.md`, `teams/engineering/conventions.md` |
| `growth-outreach-studio` | **Growth & Outreach Studio** | **Ada** (Growth Lead, reports to You) managing team **Growth** with **Bo** (Content Writer) and **Cy** (Research & Outreach) | Daily market/community signal digest (Cy); Mon/Thu content draft queue (Bo); $40/mo company budget | `knowledge/icp-and-positioning.md`, `skills/editorial-voice.md`, `teams/growth/channels.md` |

Each starter template keeps instructions concise, practical, and aligned with zerohead's real MCP tools (`memory_search`, `memory_write`, `task_create`, `flag_for_owner`, `report_up`, `task_assign`). Each includes a short `knowledge/start-here.md` page explaining what the owner should fill in before resuming the first agent.

## 6. CLI, protocol, and UI

### 6.1 CLI commands (`crates/cli`)

- `zerohead company templates` — lists built-in starter templates (ID, name, agent count, one-line summary).
- `zerohead company export <company> --out <path>` — writes either a directory (if `<path>` ends in `/` or has no `.tar.gz` suffix) or a `.zerohead.tar.gz` archive. Flags: `--include-handoffs` (off by default), `--include-task-templates` (off by default), `--strict` (abort on secret-scan warning). Works directly against `Store::open_read_only` (or a running server) without starting or waking anything.
- `zerohead company import <source> [--name <name>] [--adapter <kind>] [--map <from=to>...] [--dry-run] [--introduce] [--yes]` — `<source>` is a built-in template ID (`solo-saas-founder`), a bundle directory, or a `.zerohead.tar.gz` file. Prints a structured preview (teams, agents + harness mapping, routines, budgets, memory pages, warnings) and creates the company on confirmation (`--yes` skips the prompt; `--dry-run` stops after the preview).

### 6.2 RPC and HTTP endpoints (new `API_LEVEL`)

- `templates.list` — returns the built-in starter templates (metadata + preview summary: teams, agents, routines, budgets, memory page count).
- `companies.export_preview {company_id}` — dry-runs the exporter in memory and returns counts of what will be exported, what is stripped, and any secret-scan warnings (file + line numbers, never secret values).
- `GET /api/companies/:companyId/export` (authenticated session, same cookie/token auth as `/ws`, works locally and over Connect) — streams `<slug>.zerohead.tar.gz` with `Content-Disposition: attachment` and `Cache-Control: no-store`. (Over Connect's 1 MiB E2EE frame limit, either chunked RPC `companies.export_bundle` or streaming base64 chunks under the 16 MiB cap so remote browsers can export too.)
- `companies.import_preview {source}` — accepts either `{template_id}` or an uploaded `.zerohead.tar.gz` bundle (base64 or chunked upload, capped at 16 MiB compressed) and returns the parsed org preview, automatic harness/model mapping table, and any validation errors or warnings. Writes nothing.
- `companies.import_commit {source, name, adapter_overrides, introduce_on_resume}` — creates the new company atomically with all agents paused and emits `company.created`.

### 6.3 Web app and TUI

- **New company flow (Web):** **New company** offers three tabs:
  1. **Blank company** (existing one-field dialog).
  2. **Starter template** (the 3 built-in cards with org-chart preview).
  3. **Import bundle** (file picker / drag-and-drop for `.zerohead.tar.gz`).
- **Import preview step (Web):** shows company name input, the team/agent tree with per-agent harness dropdowns (pre-filled from connected harnesses, with a one-click `"Use <Harness> for all"` bar), routine and budget summary, memory page count, and a clear banner: *"All agents start paused. Review memory and instructions, then resume when ready."*
- **Export button (Web):** in **Settings → Company** (or More → Company settings), **Export company bundle** opens a confirmation sheet calling `companies.export_preview` first — listing what is included, confirming that secrets/connectors/tasks/runs/spend are stripped, showing any secret-scan warnings, and offering **Download `.zerohead.tar.gz`**.
- **TUI:** `New company` menu adds **From starter template** (selecting from `templates.list`), and `zerohead company export` / `import` covers archive/directory workflows on the command line.

## 7. Defaults and open decisions

Each item has a recommended default. The owner can change any of them before Milestone 1 starts:

1. **Manifest format:** *Recommended:* **`company.toml`** as canonical (clean multiline strings, comments, great git diffs) with `company.json` accepted on import. *Alternative:* `company.json` only (zero extra TOML dependency, but noisier diffs and no comments).
2. **Exporting agent instructions:** *Recommended:* **Separate `agents/<slug>/instructions.md` files** referenced from `company.toml` so instructions are editable in any Markdown editor and diff cleanly, while still accepting inline `instructions = "…"` on import for tiny single-file templates.
3. **Imported routine state:** *Recommended:* keep each routine's configured `paused` flag (so routines don't lose their intended active/paused state), because while an agent is paused `routines::decide` already skips cleanly without firing — **or** force every imported routine `paused = true` until the owner turns it on. *Recommended default:* **force imported routines `paused = true`** too, with a note in the preview (`"Routines start paused — turn them on when you're ready"`), so resuming an agent to test one manual task never unexpectedly fires an hourly routine.
4. **Importing into an existing company vs. always creating a new company:** *Recommended:* **Always create a new company** in Milestone 1–4. Merging a template into an existing company (name/slug collisions, existing budgets, memory conflicts) is much harder to get right and can be a later milestone if actually needed.
5. **Projects on export:** *Recommended:* export project `slug` and `name` only (never `path`), so the imported company creates no bogus filesystem paths and prompts the owner to attach a local folder when needed.
6. **Secret scan behavior on export:** *Recommended:* **Warn by default** in CLI and Web (blocking only with `--strict` or the Web checkbox), because false positives in documentation shouldn't trap a user, while high-confidence warnings still catch accidental key pastes.

## 8. Milestones

| # | What | Proves |
|---|---|---|
| 1 | **Bundle schema, exporter, and secret stripping (`crates/bundle`):** `company.toml` + `agents/<slug>/instructions.md` + `memory/` (with `teams/<id>` ↔ `teams/<slug>` and independent agent memory rewriting), deterministic directory & `.zerohead.tar.gz` writers, strict stripping of secrets/connectors/runtime/archived agents/handoffs/`.git`, and secret-scan warnings. | Exporting a real company with secrets, connectors, runs, costs, archived agents, and team memory produces a deterministic bundle containing zero secrets and zero runtime rows; round-trip tests verify byte-identical re-exports. |
| 2 | **Safe importer & harness remapper:** hardened `.zerohead.tar.gz` / directory reader (zip-slip, symlink, size/file-count caps), acyclic team/manager validation, connected-harness & model fallback remapping via `agent_config::prepare`, atomic staging-directory company creation with all agents and routines paused. | Importing a bundle written for Claude Code onto a machine with only Codex connected (or zero harnesses connected) succeeds atomically, spends $0, starts zero runs, and rolls back cleanly on any malformed archive. |
| 3 | **Built-in starter templates:** author and embed `solo-saas-founder`, `software-eng-team`, and `growth-outreach-studio` under `templates/`, tested by importing and re-exporting every template in `cargo test`. | All 3 built-in templates validate, import cleanly with every harness combination, and produce working org charts, team memory, routines, and budgets. |
| 4 | **CLI (`zerohead company export | import | templates`):** interactive preview + `--dry-run`, `--adapter`, `--map`, `--strict`, `--yes`, `--introduce`. | Full backup, git versioning, and cross-machine cloning work directly from the terminal. |
| 5 | **Server RPCs, Web UI, TUI & docs:** `templates.list`, `companies.export_preview`, `companies.import_preview`, `companies.import_commit`, export download route at a new `API_LEVEL`; Web **New company** template/import tabs with harness remapper and **Settings → Company → Export**; TUI starter template picker; site docs page (`Templates & export`). | A brand-new user can spin up a starter company in under 30 seconds in the browser, and an existing owner can export/import companies locally or over Connect. |
