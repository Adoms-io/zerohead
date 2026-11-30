# 08 — Company Skills, Routines & Plugin System

This document details the reference system's three extensibility and automation pillars: **Company Skills & Skill Studio** (agent know-how), **Routines** (scheduled/event-driven recurring work), and the **Out-of-Process Plugin System** (platform extensions, UI slots, managed DB namespaces, connectors, and sandbox drivers).

---

## 1. Company Skills & Skill Studio

The reference system distinguishes clearly between three layers:
- **Skills** = Company-scoped Markdown/asset instruction bundles loaded by agents on demand.
- **Adapters** = Bridges to AI execution harnesses.
- **Plugins** = Instance-level out-of-process Node workers extending the platform itself.

### 1.1 Skill Format & Progressive Loading
- A skill is a folder anchored by `SKILL.md` (YAML frontmatter `name`, routing `description` `"Use when... Don't use when..."`, `slug`, canonical `key`, `metadata`) plus optional `references/`, `scripts/`, and `assets/` directories.
- **Token-Efficient Delivery**: At heartbeat start, agents only see the `name` and `description` of enabled skills; full Markdown bodies load on demand. On the reference-system Runner, agents can also call `search_skills` and `load_skill` to discover and read any company skill they have access to without modifying their skill assignments.
- **Trust Classification**: Derived automatically from the highest-risk file in the package: `markdown_only < assets < scripts_executables`.
- **Organization**: Company library with nested folders (up to 4 levels), tags, and rails: `All skills`, `My Skills` (private), `Company`, `Projects` (auto-mirrored), `Bundled`, and `System -> Unfiled`.
- **Shipped Catalogs**:
  - *Bundled (7)*: `doc-maintenance`, `issue-triage`, `status-card-query`, `task-planning`, `wireframe`, `qa-acceptance`, `github-pr-workflow` (plus core `refsys`, `refsys-create-agent`, `refsys-board`, `para-memory-files`, `complain`, `suggestion-box`).
  - *Optional (7)*: `agent-browser`, `release-announcement`, `simplified-english`, `ramp`, `design-critique`, `last30days`, `prepare-mcp-integration`.

### 1.2 Skill Sources & 5-Minute GitHub Sync
Skills can be authored in Studio, imported from `skills.sh` / Gists / URLs, scanned from registered project folders (~30 well-known harness paths like `.claude/skills`, `.agents/skills`, `.cursor/skills` — strictly path-confined to approved roots), or tracked via **GitHub Skill Sources**:
- **Auto-Attachment to Projects**: Linking a GitHub repository to a project automatically creates a skill source tracking that workspace branch (queue caps: 20/project, 100/company). Skills derived from a **private project** inherit that project's visibility ACL (detaching or deleting the project never leaks them company-wide).
- **5-Minute Automatic Sync**: Background worker checks tracked branches roughly every 5 minutes using the setup user's authorized GitHub connection (skipping unchanged commits, bounded by per-source work allowance). New versions are minted **only when files actually change**; running or version-pinned agents keep their pinned snapshot.
- **Bounded Packaging**: Repository mode packages all supported files at the scanned commit once per company (`<= 9,990` files, `<= 61 MiB`, single file `<= 1 MiB`, symlinks/submodules omitted with warnings; **never executes repository code or installers**). If a repo exceeds limits, the reference system falls back to packaging only skill folders + referenced files.
- **Forking & Disconnecting**: Synced GitHub skills are read-only; clicking **Make a copy** forks an editable reference-system-managed skill with commit lineage and optionally re-points attached agents. Disconnecting a source lets you either **Keep editable copies** or **Delete skills** (blocked while attached to agents).

### 1.3 Immutable Versioned Storage (Out of PostgreSQL)
- Starting in `v2026.1117.0`, skill packages live in configured **file or S3 object storage** as immutable `tar-gzip-v1` archives + SHA-256 manifests (`company_skill_repository_snapshots` + `company_skill_versions`).
- **Write Ordering**: Create/edit/fork writes and read-back-verifies the archive *before* committing the new head version in Postgres (protected by `expectedVersionId` + `idempotencyKey`).
- **Cold-Miss Acquisition & Retention**: `verified local cache -> S3 archive -> legacy DB -> exact-commit Git restore recipe`. Active/recovering runs persist durable version pins (`skill_run_pins`) preventing deletion. Unused Git caches with verified restore recipes expire after 30 days; authored skills remain durable permanently.

### 1.4 Skill Studio (Authoring & Test Bench)
Three-pane IDE at `/skills/studio`:
1. **Left — File Tree & Editor**: Rich Markdown editor with frontmatter panel; every **Save** immediately mints an immutable version (`v1`, `v2`, ...) with optimistic conflict detection (`409` preserves draft).
2. **Middle — Saved Test Inputs**: Namespaced reusable inputs (e.g., `onboarding/happy-path`).
3. **Right — Test Runs**: Select an agent + run template (*Default*, *No template*, or custom), execute on a **hidden expiring harness task** (`workMode: skill_test`, low-privilege: cannot mutate connections or propose secrets), inspect output documents/attachments, and answer agent questions inline.

### 1.5 Company Skill Policy (Open-by-Default Governance)
- **Core Rule**: *Skill permissions are opt-in restrictions, not opt-in capabilities.* Unconfigured companies allow all authenticated company agents to create/import/edit/test skills (`defaultEffect: "allow"`).
- Platform safety invariants (company isolation, approved local roots, no code execution during import, secret redaction) can **never** be disabled by policy.
- Administrators can install a revision-guarded policy document (`<= 1,000` priority-ordered rules matching `all_agents | agents | roles` × actions `skills.{create,import,install,edit,update,test,reset,remove}` × resources `skillIds | skillKeys | sourceTypes | sourceLocators`) and dry-run it via `POST .../skill-policy/evaluate`.

---

## 2. Routines (Scheduled, Webhook & Standing Automation)

A **Routine** is a versioned, recurring task template (`routines`, `routine_revisions`, `routine_triggers`, `routine_runs`). Routines do not execute code themselves — firing a routine creates/updates an **execution issue** (`originKind = 'routine_execution'`) assigned to the target agent, which wakes the agent through normal heartbeat admission.

### 2.1 Trigger Types
| Trigger Kind | Mechanism | Key Security & Reliability Features |
|---|---|---|
| **`schedule`** | Standard cron expression + IANA timezone (DST-accurate) | Dispatched via saved future deadlines (`nextRunAt`) in the shared scheduler (no polling loop); cannot enable if required `{{variables}}` have no defaults. |
| **`webhook`** | Public endpoint `POST /api/routine-triggers/public/:publicId/fire` | Secret shown once on create/rotate; signing modes: `app_webhook` (Bearer or `X-Hub-Signature-256`), `bearer`, `hmac_sha256` (timestamped `X-Ref-Signature` + `X-Ref-Timestamp` with configurable `replayWindowSec` 30–86400 s, default 300 s), `github_hmac`, `fireflies_hmac`, `none`. Idempotency via `Idempotency-Key` / `X-GitHub-Delivery` (trigger or routine scope). **Setup-pending test mode**: validates signature and records content-free test receipts without spawning tasks until activated. Payload appended inside a fenced **untrusted external data** block (`<= 16,384 chars`). |
| **`api`** | Programmatic `POST /api/routines/:id/run` (`202 Accepted`) | Supports overriding variables, assignee, project, workspace, and `idempotencyKey`. |
| **`heartbeat`** *(Standing Check)* | Evaluated on agent timer wakes (`enableResponsibilities`) | **Creates no issue per wake**. Agent checks its active standing checks and reports `{ outcome: "nothing_needed" | "acted", note, issueId? }` to `POST /api/routines/:id/standing-check-results`. |

### 2.2 Policies, Variables & Authority
- **Concurrency Policy** (when an active execution issue already exists):
  - `coalesce_if_active` *(default)*: Marks run `coalesced` and attaches follow-up to the existing live issue.
  - `skip_if_active`: Marks run `skipped` linked to the active issue.
  - `always_enqueue`: Always creates a new execution issue (used for independent incident loops like Sentry failure repair).
- **Catch-Up Policy**: `skip_missed` *(default)* vs `enqueue_missed_with_cap` (bounded catch-up after downtime/pause).
- **Activity Gate (`activityGatePolicy: "require_external_activity"`)**: Skips scheduled ticks (`failureReason: "no_external_activity"`) if zero external activity occurred in the company/project since the last dispatched run — ignoring read-state changes and the routine's own previous runs to prevent idle token burn!
- **Variables & Secrets**: Auto-detects `{{name}}` placeholders typed as `text | textarea | number | boolean | select | date` with defaults; attaches company `secret_ref` env bindings pinned per `routine_revision_id`.
- **Responsible User**: Every routine carries a `responsibleUserId` (only humans with `tasks:assign` can transfer it — agents cannot). Automatic runs inherit the routine's responsible user; manual human runs use the clicking human.
- **Routine Suggestions (`suggest_routine`)**: When an agent finishes a plausibly recurring task, it can offer a one-time card (*"Make it a routine?"* with cadence picker) that converts the task into an active routine on accept.
- **Emergency Kill Switch**: `refsys routines disable-all -C <company>` pauses all routines via direct local DB access even when the server is down.

---

## 3. Out-of-Process Plugin System (`@refsys/plugin-sdk`)

The reference system's plugin architecture extends the platform safely without letting third-party code crash the server or bypass tenancy/authorization.

### 3.1 Process Isolation & Lifecycle
```mermaid
flowchart LR
    HOST["reference-system Server Host (Manifest Validator, Capability Enforcer, Job Scheduler, Webhook Ingress, DB Migrator, Secret Resolver)"]
    RPC["JSON-RPC 2.0 over stdio (One Node Worker Process per Installed Plugin)"]
    WORKER["Plugin Worker (definePlugin + runWorker)"]
    UIBUNDLE["Pre-Built ESM UI Bundle (/_plugins/:id/ui/* -> Bridge Only, No Direct Fetch)"]

    HOST <--> RPC <--> WORKER
    HOST -->|"Serves ESM Slots"| UIBUNDLE
    UIBUNDLE -.->|"getData / performAction / stream"| HOST
```

- **Statuses**: `installed -> ready | disabled | error | upgrade_pending | uninstalled`.
- **Upgrade Capability Gate**: If a new plugin version requests capabilities not previously approved by the operator, the plugin parks in **`upgrade_pending`** (worker stopped) until the operator explicitly approves the new permissions.
- **Supervision & Resilience**: Activation timeout retries with `5s -> 15s -> 45s -> 120s` backoff; crash-loop breaker trips after `> 5` restarts in 10 minutes; graceful shutdown gives `10s` drain -> `SIGTERM` -> `5s` -> `SIGKILL`.
- **Multi-Tenancy Fencing**: Every RPC invocation carries a host-minted `PluginInvocationContext { scope: { companyId } }` — cross-tenant calls fail closed with `INVOCATION_SCOPE_DENIED`. Plugins not declaring `multiCompanyConfig: true` reject conflicting second-company configs (`CROSS_TENANT_CONFIG`).

### 3.2 Manifest Capabilities & Extension Surfaces (`RefPluginManifestV1`)
| Surface | Capabilities & Mechanism |
|---|---|
| **Domain Read/Write Clients** | Static allowlisted capabilities (`issues.read/create/update`, `agents.read/pause/resume/invoke`, `agent.sessions.*`, `projects.read`, `costs.read`, `activity.log.write`, `secrets.read-ref`, `http.outbound`, etc.). |
| **Managed Resources** | `agents.managed`, `projects.managed`, `routines.managed`, `skills.managed` — plugins declare & reconcile owned agents, projects, routines, and skills (`plugin:<key>` issue origin). |
| **Isolated Postgres DB Namespaces** | `database.namespace.migrate/read/write` — host assigns a dedicated schema namespace, runs filename-ordered SQL migrations before worker start, records SHA-256 checksums in `plugin_migrations` (rejects mutated migrations), allows FK/reads against whitelisted `public` core tables, and **blocks DDL/writes outside the plugin namespace** (`ctx.db.query` = SELECT only; `ctx.db.execute` = namespace-local DML only). |
| **KV State & Entities** | Scoped KV store (`plugin_state`) and indexed entity records (`plugin_entities`) when a full SQL namespace isn't needed. |
| **Events & Durable Lifecycle Inbox** | `events.subscribe` for real-time domain events (`issue.*`, `agent.run.*`, `approval.*`, `budget.*`) plus durable `onResourceLifecycle` inbox with retry/acknowledgement cursors and `onAgentLifecycle` hooks (`preparing -> verifying -> pausing -> resuming -> terminating -> cleaning_up`). |
| **Scheduled Jobs & Webhooks** | Host-scheduled non-overlapping cron jobs (`plugin_jobs` / `plugin_job_runs`) and host-owned inbound webhooks (`POST /api/plugins/:id/webhooks/:endpointKey`, logged in `plugin_webhook_deliveries`). |
| **Connectors & Agent Tools** | `connectors.provide` (full `AppDefinition[]` with `mcp_remote`, `local_stdio`, or in-worker `transport: "plugin"` tools, gateway-enforced 30s timeout, vault credentials injected per call so worker never accesses vault) and `agent.tools.register`. |
| **Environment, Workspace & AI Router Drivers** | `environment.drivers.register` (sandbox providers), `workspaces.manage` (custom workspace storage backends), `ai.connections.route` (task-pinned connection pools), `objectReferenceProviders` (external URL detectors). |
| **Custom API & WebSocket Routes** | `api.routes.register` mounted under `/api/plugins/:id/api/*` (including proxied authenticated `wss://` streams up to 5 min). |
| **UI Contribution Slots** | Pre-built ESM bundles (`@refsys/plugin-sdk/ui`) rendered into `page`, `detailTab` (project/issue/agent/workspace), `taskSidePanel`, `dashboardWidget`, `sidebar`, `routeSidebar`, `settingsPage`, `companySettingsPage`, `toolbarButton`, `contextMenuItem`, `commentAnnotation`, `appShellOverlay`, `organizationSwitcher`, and `launchers`. |

### 3.3 First-Party Reference Plugins
- **`@refsys/plugin-llm-wiki`**: Full autonomous company knowledge base — provisions its own `llm_wiki` Postgres namespace (3 migrations + multi-space isolation), mounts a path-confined `localFolders` root (`wiki/` + `raw/`), manages a `Wiki Maintainer` agent + 3 routines + 6 skills, optionally distills reference-system issues/comments, and exposes 10 `wiki_*` agent tools + sidebar Wiki page.
- **`@refsys/plugin-workspace-diff`**: Minimal read-only plugin (`ui.detailTab.register` + `workspaces.read`) adding a **Changes** split/unified diff tab (`@pierre/diffs`) to project and execution workspaces with strict safety caps (`200` files, `512 KiB/file`, `1 MiB` total patch, `O_NOFOLLOW` symlink checks, 10 s git timeout).
