# 02 — Domain Model & Database Schema

This document provides the complete clean-room relational data model inferred from the reference system's ~200+ Drizzle PostgreSQL schema modules. Tables are organized into **14 logical domains**, along with Entity-Relationship diagrams, canonical enums, critical partial unique indexes, and concurrency/idempotency patterns.

> **PostgreSQL Features Used Heavily:** UUID primary keys, `jsonb` for extensible configs/receipts, `numeric(24, 7)` for sub-cent money precision, `pg_trgm` GIN indexes for fast fuzzy search, partial unique indexes (`WHERE ...`) as atomic concurrency/idempotency fences, `CHECK` constraints for structural invariants, and `CREATE INDEX CONCURRENTLY` for zero-downtime migrations.

---

## 1. High-Level Entity Relationship Diagram

```mermaid
erDiagram
    COMPANIES ||--o{ COMPANY_MEMBERSHIPS : has
    COMPANIES ||--o{ AGENTS : employs
    COMPANIES ||--o{ GOALS : defines
    COMPANIES ||--o{ PROJECTS : owns
    COMPANIES ||--o{ ISSUES : tracks
    COMPANIES ||--o{ ROUTINES : schedules
    COMPANIES ||--o{ COMPANY_SKILLS : libraries
    COMPANIES ||--o{ COMPANY_SECRETS : vaults
    COMPANIES ||--o{ TOOL_APPLICATIONS : connects
    COMPANIES ||--o{ BUDGET_POLICIES : enforces
    COMPANIES ||--o{ APPROVALS : governs
    COMPANIES ||--o{ DECISIONS : proposes

    AGENTS ||--o{ AGENTS : "reports_to (tree)"
    AGENTS ||--o{ HEARTBEAT_RUNS : executes
    AGENTS ||--o{ AGENT_WAKEUP_REQUESTS : receives
    AGENTS ||--o{ AGENT_TASK_SESSIONS : maintains
    AGENTS ||--o| AGENT_IDENTITY_KEYS : "Ed25519 keypair"
    AGENTS }o--o| ENVIRONMENTS : "default_environment"

    GOALS ||--o{ GOALS : "parent_goal"
    GOALS }o--o{ PROJECTS : "project_goals"

    PROJECTS ||--o{ PROJECT_WORKSPACES : has
    PROJECTS ||--o{ EXECUTION_WORKSPACES : spawns
    PROJECTS ||--o{ ISSUES : contains

    ISSUES ||--o{ ISSUES : "parent_id (tree)"
    ISSUES ||--o{ ISSUE_COMMENTS : thread
    ISSUES ||--o{ ISSUE_DOCUMENTS : keyed_docs
    ISSUES ||--o{ ISSUE_ATTACHMENTS : files
    ISSUES ||--o{ ISSUE_WORK_PRODUCTS : deliverables
    ISSUES ||--o{ ISSUE_THREAD_INTERACTIONS : cards
    ISSUES ||--o{ HEARTBEAT_RUNS : runs
    ISSUES ||--o| EXECUTION_WORKSPACES : bound_to

    HEARTBEAT_RUNS ||--o{ HEARTBEAT_RUN_EVENTS : emits
    HEARTBEAT_RUNS ||--o{ COST_EVENTS : incurs
    HEARTBEAT_RUNS ||--o| NATIVE_RUN_RESULTS : claims
    HEARTBEAT_RUNS ||--o| STATUS_DECISIONS : arbitrates
```

---

## 2. Canonical Enums & Constants

| Domain | Enum | Values |
|---|---|---|
| **Deployment** | `DeploymentMode` | `local_trusted`, `authenticated` |
| | `DeploymentExposure` | `private`, `public` |
| | `BindMode` | `loopback`, `lan`, `tailnet`, `custom` |
| **Companies** | `CompanyStatus` | `active`, `paused`, `archived` |
| **Agents** | `AgentStatus` | `active`, `paused`, `idle`, `running`, `error`, `pending_approval`, `terminated` |
| | `AgentLifecycleState` | `pending_approval`, `preparing`, `verifying`, `ready`, `pausing`, `paused`, `resuming`, `terminating`, `cleaning_up`, `terminated`, `rejected` |
| | `AgentRole` | `ceo`, `cto`, `cmo`, `cfo`, `security`, `engineer`, `designer`, `pm`, `qa`, `devops`, `researcher`, `general` |
| | `AgentAdapterType` | `refsys_runner`, `claude_local`, `codex_local`, `opencode_local`, `cursor`, `cursor_cloud`, `gemini_local`, `grok_local`, `kimi_local`, `pi_local`, `hermes_local`, `hermes_gateway`, `openclaw_gateway`, `process`, `http` (+ external plugin types) |
| **Issues / Tasks** | `IssueStatus` (stored) | `backlog`, `todo`, `in_progress`, `in_review`, `done`, `blocked`, `cancelled` |
| | `IssueDisplayStatus` (derived UI) | `backlog`, `todo`, `in_progress`, `monitoring`, `in_review`, `done`, `blocked`, `cancelled` (+ nightly `waiting`) |
| | `IssuePriority` | `critical`, `high`, `medium`, `low` |
| | `IssueWorkMode` | `standard` (Auto), `planning` (Plan), `ask` (Ask), `skill_test` |
| | `IssueVisibility` | `open`, `private` |
| | `IssueReviewPolicy` | `anyone`, `not_creator`, `human_only` |
| **Interactions** | `InteractionKind` | `suggest_tasks`, `ask_user_questions`, `request_confirmation`, `request_checkbox_confirmation`, `request_item_verdicts`, `connection_intent`, `suggest_routine`, `propose_responsibility_bar`, `propose_automation`, `propose_dashboard_changes` |
| **Runs** | `HeartbeatRunStatus` | `queued`, `running`, `succeeded`, `failed`, `timed_out`, `cancelled`, `scheduled_retry`, `interrupted` |
| | `InvocationSource` | `timer`, `assignment`, `on_demand`, `automation` |
| | `RuntimeMode` | `legacy`, `native` |
| | `RunLivenessState` | `completed`, `advanced`, `plan_only`, `empty_response`, `blocked`, `failed`, `needs_followup` |
| **Trust & Auth** | `TrustPreset` | `standard`, `low_trust_review` |
| | `MembershipRole` | `owner`, `admin`, `operator` (legacy `member`), `viewer` |
| | `SecretScope` | `company`, `user`, `instance` |
| **Money** | `BillingType` | `api`, `subscription`, `metered_api`, `subscription_included`, `subscription_overage`, `credits`, `fixed`, `unknown` |
| | `CostStatus` | `reported`, `estimated`, `unpriced` |
| | `BudgetScopeType` | `company`, `agent`, `project` |
| | `BudgetWindowKind` | `calendar_month_utc`, `lifetime` |
| **Governance** | `ApprovalType` | `hire_agent`, `approve_ceo_strategy`, `budget_override_required`, `request_board_approval` |
| | `ApprovalStatus` | `pending`, `approved`, `rejected`, `revision_requested` |
| | `DecisionStatus` | `open`, `decided`, `expired`, `cancelled` |
| **Connectors** | `ConnectionTransport` | `mcp_remote`, `rest_api`, `local_stdio`, `chat_sdk`, `runtime_auth`, `plugin` |
| | `ToolRiskLevel` | `read`, `write`, `destructive` (plus `low`, `medium`, `high`, `critical`) |
| | `ToolPolicyType` | `allow`, `block`, `require_approval`, `rate_limit`, `trust_rule` |

---

## 3. Domain-by-Domain Table Inventory

### Domain 1: Instance, Auth & Multi-Tenancy
- **`instance_settings`**: Singleton row storing `general` settings (censor logs, backup retention policy, feedback sharing default), `experimental` feature-flag JSON, and `defaultEnvironmentId`.
- **`controller_instances`**: Fenced server-boot leases (`bootId`, PID, host hash, process start timestamp, lease expiry). Used to prove whether a prior server died before taking over runs/leases.
- **`auth_users`, `auth_sessions`, `auth_accounts`, `auth_verifications`**: Better Auth identity tables. Even in `local_trusted`, a real `local-board` user row exists so user-attributed features behave identically.
- **`instance_user_roles`**: Instance-wide roles (`instance_admin`), independent of company memberships.
- **`board_api_keys`**: Hashed `pcp_board_*` CLI/API bearer keys with `name`, `expiresAt`, `lastUsedAt`, `revokedAt`.
- **`cli_auth_challenges`**: Short-lived device-code style browser approval challenges for `refsys auth login`.
- **`companies`**: Core tenant object (`id`, `name`, `description`, `status`, `pauseReason`, `issuePrefix` unique, `issueCounter`, `budgetMonthlyCents`, `spendMonthUtc`, `spentMonthlyCents`, `defaultResponsibleUserId`, `defaultDecisionOwnerUserId`, `budgetOwnerUserId`, `requireBoardApprovalForNewAgents`, `interactionResolverGovernance` JSONB, feedback-sharing consent fields).
- **`company_logos`, `company_onboarding_seeds`, `company_observability`, `company_transfer_runs`**: Company branding assets, onboarding state, Braintrust/OTLP export configs, and chunked import/export transfer jobs.
- **`tailscale_connections`, `announcement_dismissals`, `user_company_preferences`, `user_workspace_preferences`, `user_sidebar_preferences`, `company_user_sidebar_preferences`**: Per-user preferences (including `classicWorkspaceEnabled`, personal primary agent, sidebar order, dismissed announcements).

### Domain 2: Unified Access Control & Principals
- **`company_memberships`**: Unified table for **both humans and agents** (`companyId`, `principalType: user|agent`, `principalId`, `membershipRole`, `status: active|pending|suspended`).
- **`principal_permission_grants`**: Additive explicit permission grants (`companyId`, `principalType`, `principalId`, `permissionKey`, `scope` JSONB for subtree/project/agent/tool narrowing).
- **`invites`**: Single-use human or agent invitation tokens (`allowedJoinTypes`, default role, expiry, revoked state).
- **`join_requests`**: Approval queue for agent (and gated) join attempts (`claimSecretHash` for agent API key claiming).
- **`project_memberships`, `agent_memberships`, `document_memberships`**: Personal UI curation (joined/left projects & agents, starred documents) — **explicitly NOT ACLs**.
- **`project_access_members`**: Real ACL membership for **private projects**.
- **`issue_access_grants`**: Real ACL sharing grants for **private tasks** (`subjectType: user|agent`, `subjectId`, `revokedAt`).
- **`run_identity_contexts`**: Immutable snapshots of the acting principal + responsible user authority for a run.
- **`company_workload_identity_keys`**: Workload identity signing keys for cloud/federated auth.

### Domain 3: Organization, Agents & Persistent Files
- **`agents`**: Core employee record (`companyId`, `name`, `role`, `title`, `icon`, `appearance` JSONB, `status`, `lifecycleState`, `lifecycleRequiredPluginIds`, `lifecycleHolds`, `lifecycleVersion`, `lifecycleError`, `lifecycleOperation`, `harnessVerifiedDigest`, `reportsTo` self-FK tree, `capabilities`, `adapterType`, `adapterConfig`, `runtimeConfig`, `defaultEnvironmentId`, `budgetMonthlyCents`, `spentMonthlyCents`, `pauseReason`, `errorReason`, `permissions` JSONB, `lastHeartbeatAt`, `createdByUserId`).
- **`agent_api_keys`**: Hashed long-lived bearer keys with optional `scopeConfig` and `responsibleUserId`.
- **`agent_identity_keys`**: Persistent Ed25519 keypairs per agent (private PEM encrypted with local secrets provider).
- **`agent_config_revisions`**: Immutable snapshots of agent config mutations for audit & rollback (guarded by `expectedConfigurationRevision`).
- **`agent_file_roots`**: Durable manifest for persistent `AGENT_HOME` files (`AGENTS.md`, `SOUL.md`, `HEARTBEAT.md`, `TOOLS.md`, custom notes) when S3-backed.
- **`agent_instruction_revisions`, `agent_instruction_heads`, `agent_instruction_working_copies`**: Legacy instruction revision compatibility + active run working-copy sync tracking.
- **`agent_runtime_state`**: Cumulative token/cost counters, last run status, and `stateJson` (including `providerRateLimits` windows).
- **`agent_task_sessions`, `agent_session_goal_actions`**: Per-`(company, agent, adapterType, taskKey)` persistent provider session parameters, display IDs, and active session goals.
- **`agent_setup_progress`, `managed_agent_profiles`, `remote_agent_profiles`, `built_in_managed_resources`**: Onboarding setup state, built-in agent profiles (e.g., Summarizer), and external/managed agent bindings.
- **`agent_commentary`**: Agent-submitted product/operational feedback entries (complaints/suggestions).

### Domain 4: Goals, Projects, Tasks & Collaboration
- **`goals`**: Hierarchical outcome tree (`companyId`, `parentId`, `title`, `description`, `level`, `status`, `ownerAgentId`).
- **`projects` & `project_goals`**: Work containers (`goalId` + M:N `project_goals`, `visibility: open|private`, `privacyOwnerUserId`, `personalOwnerUserId`, `status`, `leadAgentId`, `decisionOwnerUserId`, `env` JSONB, `gitAuthorizationGrantId`, `pauseReason`, `executionWorkspacePolicy`).
- **`folders`**: Company-scoped organizational folders (up to 4 levels deep) used by Skills and Routines.
- **`issues`**: The central work object (~65 columns!):
  - **Identity & Hierarchy**: `id`, `companyId`, `issueNumber`, `identifier` (e.g., `PAP-42`), `projectId`, `goalId`, `parentId`, `requestDepth`.
  - **Standing Chat Binding**: `conversationAgentId`, `conversationUserId`, `conversationState` (`active|waiting`), `conversationSessionGeneration`, `conversationBoundaryCommentId` — enforced by a `CHECK` constraint + unique index `(companyId, conversationAgentId, conversationUserId)` guaranteeing **exactly one standing conversation per user × agent**.
  - **Privacy**: `visibility` (`open|private`), `privacyRootIssueId`, `privacyParentIssueId`.
  - **Workflow & Optimistic Concurrency**: `status`, `statusVersion` (CAS counter), `lastStatusDecisionId`, `workMode`, `harnessKind`, `priority`, `reviewPolicy`.
  - **Ownership & Execution Locks**: `assigneeAgentId`, `assigneeUserId`, `checkoutRunId`, `executionRunId`, `executionAgentNameKey`, `executionLockedAt`, `responsibleUserId`, `createdByAgentId`, `createdByUserId`.
  - **Provenance**: `originKind` (`manual`, `routine_execution`, `task_watchdog`, `onboarding_first_task`, `stranded_issue_recovery`, `harness_liveness_escalation`, `stale_active_run_evaluation`, `issue_productivity_review`, `plugin:<key>`), `originId`, `originRunId`, `originIssueId`, `originFingerprint`.
  - **Policy & State**: `executionPolicy` (multi-stage review/approval), `executionState`, `assigneeAdapterOverrides`, `sourceTrust` (quarantine/promotion metadata), `unblockDescriptor`.
  - **Monitors**: `monitorNextCheckAt`, `monitorWakeRequestedAt`, `monitorLastTriggeredAt`, `monitorAttemptCount`, `monitorNotes`.
  - **Workspace Binding**: `projectWorkspaceId`, `executionWorkspaceId`, `workspaceBindingRevision`, `workspaceSelection`, `workspacePendingSelection`, `executionWorkspacePreference`, `executionWorkspaceSettings`.
- **`issue_relations`**: Directed dependency edges (`blocked_by`), validated acyclic within the same company.
- **`labels` & `issue_labels`**: Company-scoped colored tags.
- **`issue_comments`**: Conversational messages & system notices (`authorType`, `runId`, `responsibleUserId`, presentation tone/density, metadata rows).
- **`issue_create_idempotency_keys`, `issue_thread_interaction_idempotency_keys`**: Durable retry deduplication fences.
- **`issue_thread_interactions` & `issue_question_response_deliveries`**: First-class interactive cards (`ask_user_questions`, `request_confirmation`, `suggest_tasks`, `connection_intent`, etc.) with resolver policy governance and response delivery tracking.
- **`documents`, `document_revisions`, `issue_documents`, `routine_documents`**: Keyed Markdown documents (e.g., `plan`, `workflow`) with version history and document locking.
- **`document_annotation_threads`, `document_annotation_comments`, `document_annotation_comment_reactions`, `document_annotation_anchor_snapshots`**: Google-Docs-style passage-anchored margin comments that re-anchor across revisions (`active | stale | orphaned`).
- **`assets`, `issue_attachments`, `issue_work_products`, `link_previews`**: Uploaded files, formal deliverables (`pull_request`, `commit`, `document`, `image`, `video`, `preview_url`, `data`, `file`), and URL metadata cards.
- **`issue_read_states`, `issue_inbox_archives`, `inbox_dismissals`, `user_inbox_agent_policies`**: Per-user unread markers, personal inbox archive/restore, snoozes/dismissals.
- **`issue_tree_holds` & `issue_tree_hold_members`**: Explicit task/subtree pause holds that suppress dispatch and resume affected tasks cleanly when lifted.
- **`issue_reference_mentions`, `external_objects`, `external_object_mentions`**: Detected GitHub PR/issue URLs and generic links with live status cache (~5 min TTL).
- **`issue_plan_decompositions`**: Exactly-once idempotent claim ledger for turning approved plans into subtasks.

### Domain 5: Heartbeat Execution, Native Runner & Recovery
- **`agent_wakeup_requests`**: Durable wake queue with coalescing (`coalescedCount`) and **10+ partial unique idempotency indexes** (for retries, question responses, connection intents, tool action deliveries, tree-hold resumes, chat completions, stalled blockers, review path recovery).
- **`heartbeat_runs`**: Complete run ledger (~80 columns):
  - Scope (`company` vs `issue`), `invocationSource`, `triggerDetail`, `status`, `responsibleUserId`.
  - Accounting state (`costAccountingPending`, `costAccountedAt`, `usageJson`, `resultJson`).
  - Runtime binding (`runtimeMode`, `runnerProfileJson`, `runnerInstanceId`, `nativeSessionId`, `driverKind`, `completionContractId`, `nextEventSeq`, `nativeSourceCursors`, `nativePhase`).
  - Log storage pointers (`logStore`, `logRef`, `logBytes`, `logSha256`, `logCompressed`, `stdoutExcerpt`, `stderrExcerpt`).
  - Process & controller lease identity (`controllerBootId`, `controllerLeaseExpiresAt`, `controllerProcess`, `processPid`, `processGroupId`, `processHostHash`, `lastOutputAt`).
  - Retry & liveness (`retryOfRunId`, `scheduledRetryAt`, `scheduledRetryAttempt`, `issueCommentStatus`, `livenessState`, `continuationAttempt`).
- **`heartbeat_run_events`, `provider_trace_records`**: Structured execution timeline events and encrypted raw trace pointers.
- **`completion_contracts`, `native_run_results`, `native_run_finalizations`, `native_runner_checkpoints`, `native_harness_backups`, `native_provider_artifacts`**: Native Runner durability, encrypted checkpoints for restart re-adoption, and output artifact references.
- **`work_assessments`, `status_decisions`, `status_decision_effects`**: Evidence classification outputs, pure arbiter decisions, and the idempotent side-effect ledger.
- **`issue_recovery_actions`, `issue_recovery_full_passes`, `issue_recovery_deferrals`, `heartbeat_run_watchdog_decisions`, `issue_watchdogs`, `automatic_run_brakes`, `fast_responses`**: Recovery actions, watchdog configurations, silent-run decisions, runaway run brakes, and instant acknowledgement bubbles.
- **`runner_api_response_reservations`**: Tracks disk/object quota for `save_api_response` captures (4 GiB/run, 20 GiB/company).

### Domain 6: Execution Environments, Sandboxes & Workspaces
- **`environments`**: Reusable execution backends (`local`, `ssh`, `sandbox`, `plugin`) with `config`, `envVars`, and managed-environment markers.
- **`environment_leases` & `sandbox_creation_operations`**: Tracks live/reusable sandbox allocations and pre-recorded creation intents (so a crash mid-create never leaks an untracked paid VM).
- **`environment_custom_image_templates` & `environment_custom_image_setup_sessions`**: Interactive setup sandboxes and captured reusable images (`active | superseded | revoked | failed`).
- **`project_workspaces`**: Baseline project repositories/folders, base refs, and default runtime service configs.
- **`execution_workspaces`**: Per-task/subtask isolated working copies (`mode`, `strategyType`, `cwd`, `repoUrl`, `baseRef`, `branchName`, `providerType`, `providerRef`, `derivedFromExecutionWorkspaceId`, `cleanupEligibleAt`, remote workspace metadata).
- **`execution_workspace_repositories`, `execution_workspace_repository_roots`, `execution_workspace_repository_access`**: Multi-repo project checkouts (shared clones + `.refsys-repositories/` worktrees).
- **`execution_workspace_snapshots` & `execution_workspace_restore_points`**: S3 encrypted remote snapshots (with writer epochs and retention pins) and Git restore points.
- **`workspace_operations`, `workspace_runtime_services`, `execution_workspace_runtime_leases`**: Operation logs (prepare/save/restore/cleanup) and managed dev/preview server processes.

### Domain 7: Connections v3, AI Routing & MCP Access Governance
- **`tool_applications`, `tool_connections`, `tool_connection_installs`, `connection_grants`, `connection_grant_members`, `connection_grant_delegations`, `tool_oauth_states`, `connection_token_issuances`**: Full Connections v3 hierarchy (App -> Connection -> Install -> Grant -> Delegation).
- **`tool_catalog_entries`, `tool_profiles`, `tool_profile_entries`, `tool_profile_bindings`, `tool_policies`**: Discovered tool schemas (`versionHash`, `schemaHash`, `riskLevel`, `uiMeta`, `icons`), allow/deny profiles bound to company/agent/project/routine/issue/gateway, and priority-ordered policies (`allow`, `block`, `require_approval`, `rate_limit`, `trust_rule`).
- **`tool_mcp_gateways`, `tool_mcp_gateway_tokens`, `tool_gateway_sessions`, `tool_runtime_slots`, `tool_stdio_command_templates`**: Named external MCP gateways, `pcgw_*` tokens, internal agent sessions, and managed local stdio process slots.
- **`tool_invocations`, `tool_action_requests`, `tool_action_deliveries`, `tool_call_events`, `tool_rate_limit_counters`, `tool_gateway_rate_limit_counters`, `tool_access_audit_events`**: Ask-first approval requests (pinned to canonical argument hash), execution receipts, rate-limit buckets, and audit logs.
- **`tool_mcp_app_views`, `tool_mcp_skills`, `tool_mcp_tasks`, `tool_mcp_elicitations`**: Advanced MCP extensions (sandboxed UI views, durable async tool tasks, mid-call form/URL elicitations).
- **`tool_connection_app_snapshots`, `tool_connection_app_syncs`, `connection_event_deliveries`, `connection_intent_deliveries`**: Upstream aggregator discovery (Composio/Arcade/Executor) and connection-intent handoffs.
- **`ai_connection_defaults`, `ai_provider_defaults`, `ai_connection_routing`, `ai_subscriptions`, `ai_subscription_prices`, `ai_subscription_connections`, `adapter_auth_sessions`**: Personal provider defaults, task-pinned connection pools, subscription seat/pricing tracking, and interactive CLI login sessions.
- **`prompt_injection_prevention`, `browser_use_*`, `public_mcp`**: Classifier config, Browser Use Cloud sessions/cost caps, and Assistant Connections (Public MCP OAuth clients, tokens, refresh families, webhook subscriptions, file transfers).

### Domain 8: Communication Channels
- **`chat_endpoints`, `chat_endpoint_resources`, `chat_external_principals`, `chat_identity_links`, `chat_conversations`, `chat_deliveries`, `chat_publications`, `chat_message_links`, `chat_actions`, `chat_agent_routes`, `chat_endpoint_leases`, `chat_sdk_state`**: Unified Chat SDK channel engine mapping external threads/users to reference-system issues/principals with durable delivery outboxes.
- **Provider-specific sidecars**: `chat_slack_registrations`, `chat_slack_manager_grants`, `chat_discord_command_owners`, `chat_telegram_draft_ids`, `chat_teams_file_transfers`, `chat_github` (`chat_github_configurations`, `chat_github_registrations`, `chat_github_reviews`), `chat_completion_deliveries`, `email` (AgentMail inboxes/threads), `chat_voice_sessions`, `chat_voice_callbacks`, `chat_voice_reports`, `chat_voice_inbound` (Speko phone lines/calls).

### Domain 9: Company Skills & Skill Studio
- **`company_skills`**: Skill catalog rows (`key`, `slug`, `sourceType`, `trustLevel`, `currentVersionId`, `sharingScope`, `accessSourceId`, `forkedFromSkillId`).
- **`company_skill_versions` & `company_skill_repository_snapshots`**: Immutable revisions backed by S3/disk `tar-gzip-v1` archive + SHA-256 manifest + Git restore recipes (`skill_package_deletions`, `company_skill_mutation_receipts`).
- **`company_skill_sources`**: Tracked GitHub repositories with 5-minute sync state, branch tracking, and project auto-attachments.
- **`company_skill_policies`**: Versioned opt-in restriction policy document per company.
- **`company_skill_test_inputs`, `company_skill_test_run_templates`, `company_skill_test_runs`**: Skill Studio test bench linked to hidden expiring harness issues.

### Domain 10: Routines & Automation
- **`routines` & `routine_revisions`**: Recurring task templates with `{{variable}}` schemas, concurrency/catch-up/activity-gate policies, `responsibleUserId`, and optimistic revision history.
- **`routine_triggers` & `routine_webhook_test_receipts`**: `schedule` (cron + IANA TZ + `nextRunAt`), `webhook` (`publicId`, secret ref, HMAC/bearer signing mode, `replayWindowSec`, `setupPending`), `api`, and `heartbeat` (standing check) triggers.
- **`routine_runs`**: Execution log linking each trigger fire to its created/coalesced execution issue (`linkedIssueId`, `coalescedIntoRunId`, `createdByRunId`).

### Domain 11: Secrets & Vaults
- **`company_secret_provider_configs`**: External vault routing records (AWS Secrets Manager; GCP/Vault placeholders) — never stores host AWS credentials.
- **`user_secret_definitions` & `user_secret_declarations`**: Definitions for per-user secrets (`scope='user'`).
- **`company_secrets` & `company_secret_versions`**: Versioned secret metadata + encrypted payloads (`local_encrypted` AES-GCM or `external_reference` ARN).
- **`company_secret_bindings`**: Binds secret definitions to agents, projects, environments, or plugins (`env | api | both`).
- **`company_secret_proposals`**: Agent-submitted requests to create or bind secrets (encrypted immediately, 14-day expiry, scrubbed on resolution).
- **`secret_access_events`**: Redacted audit trail of every secret read/resolution.

### Domain 12: Budgets, Costs & Financial Accounting
- **`cost_events`**: Immutable usage ledger (`numeric(24, 7)` cents, `inputTokens`, `cachedInputTokens`, `outputTokens`, `provider`, `biller`, `billingType`, `costStatus`, `idempotencyKey`, `providerRequestId`, `pricingProvenance`, `usageKind: agent|decision|fast_response|prompt_injection|responsibility_summary`).
- **`finance_events`**: Non-inference and invoice-level charges/credits/fees/adjustments (per currency, never mixed).
- **`budget_policies`**: Per-`(company|agent|project)` caps with `amount`, `reservationCents`, `warnPercent`, `hardStopEnabled`, `unpricedUsagePolicy`, `enforcementVersion`.
- **`budget_incidents`, `budget_evaluation_work`, `budget_resume_claims`**: Soft warnings and hard-stop pause incidents with idempotent auto-retry resume claims.
- **`accounting` tables**: Invoices, invoice line reconciliation, immutable cost adjustments, and projection integrity checkpoints.
- **`execution_admissions`, `execution_admission_project_charges`, `project_task_execution_policies`**: Run start admission & active reservation holds.

### Domain 13: Governance, Approvals, Decisions & Execution Policies
- **`approvals`, `approval_comments`, `issue_approvals`**: Formal board approval requests (`hire_agent`, `approve_ceo_strategy`, `budget_override_required`, `request_board_approval`).
- **`decisions`, `decision_bundles`, `decision_target_issues`, `decision_effect_executions`**: Agent-proposed structured decisions with HMAC-signed specs (`signedSpec`), target snapshots for staleness detection, and per-effect transactional execution logs.
- **`decision_queues`, `decision_queue_items`, `decision_triage`, `decision_triage_events`, `decision_retention`**: Sidecar Inbox queues, seed rules (`prs`, `plans`, `questions`), snooze/`decideBy` triage.
- **`decision_models`, `decision_training_examples`, `feedback_votes`, `feedback_exports`**: Small-model decision classifier config, immutable human-labelled decision snapshots (JSONL export), and 👍/👎 trace voting.
- **`issue_execution_decisions`**: Audit ledger of multi-stage review/approval stage outcomes (`approved | changes_requested`).
- **`activity_log`**: Company-wide append-only immutable audit log of every mutation.

### Domain 14: Plugins & Experimental Domain Extensions
- **`plugins`, `plugin_config`, `plugin_company_settings`, `plugin_state`, `plugin_entities`, `plugin_database_namespaces`, `plugin_migrations`, `plugin_jobs`, `plugin_job_runs`, `plugin_webhooks`, `plugin_logs`, `plugin_managed_resources`, `resource_lifecycle_events`, `plugin_lifecycle_acknowledgments`, `plugin_lifecycle_resource_cursors`**: Complete out-of-process plugin runtime persistence.
- **Cases & Workflows**: `cases`, `case_handoffs`, `case_access_sources`, `case_documents`, `case_attachments`, `case_events`, `case_issue_links`, `case_labels`, `workflows` (plus legacy `pipelines` / `pipeline_cases`).
- **Areas & Responsibilities**: `responsibility_areas`, `responsibilities`, `responsibility_links`, `responsibility_metrics`, `responsibility_metric_readings`, `responsibility_status_reports`, `responsibility_dashboard_versions`, `responsibility_summary_invocations`.
- **Status Cards & Summaries**: `status_cards`, `status_card_updates`, `summary_slots`.
- **External Agents**: `dot_runner`, `grok_bot`, `muse_runner` pairing & receiver state.
- **Cleanup / Deletion Outboxes**: `stored_object_deletions`, `tool_connection_content_deletions`, `issue_connection_content_deletions`, `google_pending_revocations`.

---

## 4. Critical Database Design Patterns to Replicate

1. **Partial Unique Indexes as Distributed Locks & Idempotency Fences**:
   - `issues_onboarding_first_task_uq`: Guarantees at most 1 onboarding task per company even under concurrent POST races.
   - `issues_open_routine_execution_uq`: Enforces single active execution issue per routine fingerprint for `coalesce_if_active`.
   - `agent_wakeup_requests_*_uq`: Prevents duplicate wakes for task retries, question deliveries, tree-hold resumes, and blocker stalls while ignoring `skipped`/`cancelled` rows so retries can cleanly re-fire later.
   - `budget_incidents_policy_window_threshold_idx WHERE status = 'open'`: Prevents duplicate open budget incidents for the same window.
2. **Compare-and-Swap (`statusVersion`, `expectedRevision`)**:
   - Issues increment `statusVersion` on status transitions; native status commits fail with `NativeStatusRaceError` if a human edited the issue mid-finalization, forcing reassessment against fresh state.
   - Skills, routines, observability, AI pools, and subscriptions use explicit optimistic revision checks returning `409 Conflict`.
3. **7-Decimal Sub-Cent Money (`numeric(24, 7)`)**:
   - LLM token costs regularly involve fractions of a cent (e.g., `$0.0001234`). Storing `numeric(24, 7)` cents and returning exact decimal string twins (`costCentsExact`) eliminates floating-point rounding drift during monthly reconciliation.
4. **Scoped Projection Indexes for Polling/Live-Event Cost**:
   - Hot queries (queued runs, pending budget cancellations, unpresented native responses, due monitors) use dedicated partial indexes so the database never scans historical `heartbeat_runs` rows or decodes massive JSONB context payloads.
