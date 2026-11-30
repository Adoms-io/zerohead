# The reference system: architecture blueprint and index of the specs

> **Naming:** these notes do not name the reference system. Where its own identifiers contained its name, the name is replaced by `refsys`, `REF_` or `X-Ref-`, so an identifier here shows the shape of the original, not its exact text.

> **Study snapshot:** the reference repository (`v2026.1117.0` / `master` as of November 28, 2026 — TypeScript, MIT License) and its documentation site.
> **Purpose:** Exhaustive feature-by-feature specification, system architecture reference, and clean-room implementation roadmap for building a similar autonomous agent-company control plane with your own product twist.

---

## What the reference system is

The reference system is an **open-source control plane for autonomous AI companies**. Its core tagline summarizes the architectural boundary:

> *"If an AI coding agent is an employee, the reference system is the company."*

Rather than building another LLM wrapper or general chatbot, the reference system provides the **organizational operating system** around bring-your-own AI runtimes (Claude Code, Codex, OpenCode, Cursor, Gemini CLI, Grok, Pi, Kimi, Hermes, OpenClaw, external assistants, or custom HTTP/process scripts):

| Pillar | What It Solves |
|---|---|
| **Company & Org Hierarchy** | Multi-company isolation on one instance; strict reporting tree (`Board -> CEO -> Managers -> Workers`); goals, projects, and tasks that trace all work back to company mission. |
| **Task-Centric Coordination** | Atomic task checkout (no duplicate work), parent/subtask trees, blockers, keyed versioned documents (Plans), inline annotations, artifacts/work products, and conversational Task Chat + Agent Chat. |
| **Finite Heartbeat Orchestration** | Agents wake on schedule, assignment, comments, routines, or approvals — work, persist state, and sleep. Durable database-backed queues, fair 4-tier scheduling, crash recovery, and status arbitration ensure nothing gets stranded. |
| **Native Runner & Adapter Layer** | Pluggable adapters plus a dedicated out-of-process Rust/TS `refsys-runnerd` daemon over an authenticated, cursor-acknowledged WebSocket protocol (PRP) supporting warm runners, mid-turn steering, inline diffs, and server-side status arbitration. |
| **Workspaces & Sandboxes** | Isolated Git worktrees per task and subtask, remote S3 encrypted workspace snapshots for ephemeral servers, managed dev/preview services, and 10 pluggable sandbox providers (boxd, Daytona, E2B, Modal, Cloudflare, Kubernetes, CreateOS, exe.dev, Novita). |
| **Connections, MCP & Channels** | 100+ app connectors, 4-gate Tool Gateway governance (`Allowed / Ask first / Off`), Named MCP Gateways, Prompt Injection Prevention, Public Assistant MCP (37 tools), and bidirectional channels (Slack, Discord, Telegram, Teams, GitHub Review Bots, AgentMail, iMessage Photon, Speko Voice). |
| **Skills, Routines & Plugins** | Versioned company skills with GitHub 5-minute sync and Skill Studio test runs; cron/webhook/standing-check routines; and an out-of-process JSON-RPC Plugin SDK with isolated Postgres namespaces and UI slots. |
| **Governance, Security & Budgets** | Unified human + agent RBAC (22 permission keys), Responsible User authority ceiling, Low-Trust review containment/quarantine, AES-GCM/AWS secret vaults, sub-cent cost accounting with hard-stop reservations, formal Approvals, HMAC-signed Decisions, and multi-stage Execution Policies. |

---

## Reference technology stack (upstream)

| Layer | Technology |
|---|---|
| **Monorepo & Runtime** | Node.js `>= 24.11.0`, `pnpm 9.15+`, TypeScript 7, Turborepo, Vitest, Playwright |
| **Backend Server** | Node.js HTTP/Express-style API (`/api/*`), Zod request validation, `ws` WebSockets, Pino logging, OpenTelemetry & Sentry (opt-in) |
| **Database** | PostgreSQL 18 (embedded via `embedded-postgres` on port `54329` for zero-config local use, or external Postgres / Supabase), Drizzle ORM (~200+ schema modules, 450+ migrations) |
| **Object Storage** | Local disk (default) or S3-compatible object storage (AWS S3, Cloudflare R2, MinIO) for attachments, run logs, encrypted provider traces, skill packages, agent files, and remote workspace snapshots |
| **Native Runner Daemon** | Standalone Rust/TypeScript package (`@refsys/runner` + `refsys-runnerd`) communicating over authenticated PRP WebSockets |
| **Frontend UI** | React 19, Vite, Tailwind CSS v4 (single CSS token layer in `index.css`), shadcn/Radix UI primitives, TanStack Query, CodeMirror 6, Storybook |
| **Auth** | `local_trusted` (implicit loopback board user) or `authenticated` via Better Auth (sessions) + hashed Board/Agent API keys + per-run HS-signed Agent JWTs + Ed25519 Agent Identity keys |
| **Packaging & Ops** | Single `refsys` CLI (managed installs, auto-backup updates/rollbacks, systemd user / launchd service supervisor with hot restart, Tailscale HTTPS broker) |

---

## Documentation Index

### System & Feature Specifications (`docs/`)

| Document | Scope |
|---|---|
| [01 — Architecture Overview](01-architecture-overview.md) | Control plane vs execution plane, monorepo topology, server boot/shutdown/hot-restart lifecycle, storage & database architecture, real-time architecture, and system diagrams. |
| [02 — Domain Model & Database Schema](02-domain-model-and-database.md) | Complete clean-room relational data model grouped across 14 domains, entity relationships, critical uniqueness/idempotency indexes, locking patterns, and canonical enums. |
| [03 — Core Product & UX Surfaces](03-core-product-and-ux.md) | Companies, Goals, Projects, Tasks/Issues, stored vs derived display states, Coordinator / Streamlined / Classic UI shells, Task Chat, Agent Chat, Composer (modes, steering, interrupts), Documents & Annotations, Artifacts, Command Palette, Offline Resilience, Mobile UX, and Design System principles. |
| [04 — Orchestration & Heartbeat Engine](04-orchestration-and-heartbeat.md) | Wakeup coalescing, 4-tier fair dispatch queue (`Person > Work > Recovery`), aging/fairness bounds, config freshness & session fingerprinting, durable continuation scheduler, stranded-issue reconciliation, rewake throttle, missing-disposition handoff, silent-run & Task Watchdogs. |
| [05 — reference-system Runner & Adapter Layer](05-runner-and-adapters.md) | Native Runner (`server <-> PRP <-> runnerd <-> harness`), bootstrap tickets & connection leases, durable event cursors, warm runners, Completion Contracts & Native Status Arbitration (CAS commit + PR merge proof + agent review handoffs), context/rate-limit tracking, ALL 15+ adapters, external adapter plugins, UI transcript parser contract, Agent YAML (`refsys/v1`), and Ed25519 agent identity. |
| [06 — Execution Environments, Sandboxes & Workspaces](06-workspaces-and-sandboxes.md) | Local, SSH (including macOS Apple Silicon OpenCode), Sandbox, and Plugin environments; Custom Sandbox Images & browser terminal setup; ALL 10 sandbox provider plugins (boxd, Daytona, E2B, Modal, Cloudflare, Kubernetes, CreateOS, exe.dev, Novita, fake); Project vs Execution workspaces, per-subtask isolation, S3 encrypted remote snapshots, terminal workspace reaper & restore points, and managed runtime preview services. |
| [07 — Connections, MCP Governance & Channels](07-connections-mcp-and-channels.md) | Connections v3 catalog (100+ apps), 4-gate access model, delegated agent connection setup & human handoffs, MCP Access Governance & Named Gateways, Prompt Injection Prevention, Assistant Connections (Public MCP + 37 tools + signed webhooks), MCP Apps/Elicitations/Tasks, AI connections/pools/usage, Memory connectors, Browser Use, Peer-to-Peer the reference system, and ALL channels (Slack, Discord, Telegram, Teams, GitHub Review Bots & managed `gh` launcher, AgentMail, iMessage Photon, Speko Voice). |
| [08 — Company Skills, Routines & Plugin System](08-skills-routines-and-plugins.md) | Company Skills, Skill Studio (versioned editing + test harnesses), GitHub skill sources (5-min sync, bounded packaging), S3 package storage, open-by-default Skill Policies; Routines (cron/webhook/API triggers, concurrency/catch-up/activity gates, standing checks, suggestions); Out-of-process Plugin SDK (JSON-RPC workers, capabilities, UI slots, Postgres DB namespaces, jobs, webhooks, connectors, bundled `llm-wiki` & `workspace-diff`). |
| [09 — Governance, Security, Secrets & Budgets](09-governance-security-and-budgets.md) | Deployment modes, actor resolution order, credentials, Board Claim & CLI device-code auth, unified 22-key RBAC, Responsible User ceiling, Private tasks/projects, Low-Trust containment & artifact quarantine, Secrets & Vaults & linear-time redaction, 7-decimal Cost Ledger, Budget Policies/Reservations/Hard Stops/Incidents, Accounting reconciliation, Approvals, HMAC-signed Decisions & Queues/Models/Training, Execution Policies, and Company Portability (Export/Import). |
| [10 — Experimental & Emerging Features](10-experimental-features.md) | Feature-flag architecture (`preference / managed / floor`), Cases & Reusable Workflows (Mermaid state maps + atomic handoffs), Areas & Responsibilities (private dashboards, bars, metrics, status reports, undoable versions), Status Cards & Summary Slots, External Agents (OpenAI Dot, Grok Bot, Meta Muse), Plan Decomposition, External Objects, File Viewer & HTML/CSV sandboxes, Feedback Voting, Conference Room, and Retired features. |
| [11 — REST API, WebSocket, CLI & Operations](11-api-websocket-cli-and-ops.md) | Complete REST API endpoint catalog, error/LLM-directed denial & idempotency conventions, WebSocket live-events + `live.interests` / `live.resync` protocol, Complete CLI command reference (setup + control-plane + context + worktrees + `test-drive` + `mcp` + `runtime`), embedded vs external Postgres, storage backends, systemd/launchd supervisor, hot restart, Tailscale HTTPS broker, observability, and environment variable catalog. |

### Clean-Room Build & Strategy Plans (`plan/`)

| Document | Scope |
|---|---|
| [01 — Clean-Room Build Roadmap](../plan/01-clean-room-build-roadmap.md) | 6-phase implementation roadmap from Day-1 MVP (single-user control plane + 2 adapters + budgets + approvals) through Runner, Sandboxes, MCP Governance, Channels, and Plugins — with milestones, architectural invariants, and real upstream failure modes to avoid from day one. |
| [02 — Twist & Differentiation Guide](../plan/02-twist-and-differentiation-guide.md) | Where the reference system's accidental complexity lives, what to simplify (cut ~70% complexity while keeping ~95% value), clean architectural seams where you can plug in your own twist, and strategic differentiation axes, plus zerohead's answers to the pre-build worksheet. |
| [03 — Delivery Architecture](../plan/03-delivery-architecture.md) | zerohead's own delivery decisions: a native Rust server on Windows, macOS and Linux, PWA clients, per-project execution environments (this PC, WSL, SSH, cloud sandbox), Web Push, account-based remote access through our own relay (zerohead Connect), and the cloud product. |
| [04 — First Build](../plan/04-first-build.md) | Scope and proposed order of zerohead's first usable build, per-company storage, the company memory design, budgets, and how each first agent is driven. |
| [05 — Technical Design](../plan/05-technical-design.md) | The contract the code is built against: repository layout, conventions, the client protocol, the storage schema, the agent adapter interface and the engine's rules. |
| [06 — Build Log](../plan/06-build-log.md) | Status of each layer of the first build, the decisions made while building it, and what has not been verified live. |

---

## Quick Architectural North Star (10 rules that make the reference system work)

1. **Control plane, not execution plane.** The server owns identity, policy, workflow state, and budgets; agent runtimes are untrusted executors that receive narrow run-scoped credentials and propose outcomes.
2. **Every unit of work is a durable task.** Even standing 1:1 Agent Chats, routine executions, skill test runs, and external channel threads map to first-class tasks with uniform visibility, audit, and recovery semantics.
3. **Model output is an untrusted claim.** Native runs never directly mutate task status; the server validates evidence, checks governance gates, runs a pure status arbiter, and commits decisions atomically with compare-and-swap versioning.
4. **Responsible User ceiling everywhere.** Every agent run acts on behalf of a concrete human (derived server-side, never client-supplied); an agent can never exceed its responsible human's permissions or silently borrow another user's credentials.
5. **Atomic checkout + durable continuations.** Exclusive task checkouts prevent double work; finite heartbeats plus a database-backed stranded-issue reconciler guarantee every open assigned task has either a live run, a durable wait, or a visible blocker.
6. **Fail closed at every security boundary.** Unknown policy shapes, missing scopes, untrusted workspace paths, invalid tokens, and malformed config reject rather than degrade silently.
7. **Money is exact and conservative.** Sub-cent precision (7 decimals), idempotent usage receipts, hard-stop start reservations, and `unpriced != $0` prevent runaway token burn.
8. **Everything mutating is idempotent and audited.** `idempotencyKey` + `X-Ref-Run-Id` + optimistic revision guards (`expectedStatusVersion`, `expectedRevision`) make retries and crash recovery safe.
9. **Thin core, rich edges.** Adapters, sandbox providers, connectors, skills, and out-of-process plugins isolate third-party volatility away from the control-plane kernel.
10. **Board-level progressive disclosure.** Default UI answers *"what is happening, does it need me, what did it cost, what did it produce?"* — keeping plans, diffs, deliverables, and decision cards front-and-center, with raw logs and transcripts one click deeper.
