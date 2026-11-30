# 02 — Twist & Differentiation Guide

The reference system (`v2026.1117.0`) grew rapidly across 450+ migrations, ~200 schema tables, 125+ route files, 3 UI shells, and 15+ adapters. A large share of that surface area is **historical compatibility and organic feature accretion**, not irreducible product value.

This guide shows:
1. **How to cut ~70% of the reference system's complexity while keeping ~95% of its architectural superpower.**
2. **Where the cleanest architectural seams live** so you can plug in **your own product twist** cleanly without fighting the core kernel.
3. **Concrete differentiation directions** where the reference system deliberately stopped or left gaps open.

---

## 1. Brutal Complexity Audit: Build vs. Simplify vs. Skip

| reference-system Subsystem | Upstream Footprint | Recommendation | How to Simplify (Clean-Room Design) |
|---|---|---|---|
| **UI Shells** | 3 shells (Coordinator, Streamlined, Classic) + legacy Dashboard + nightly Responsibilities | **Simplify to 1** | Build **one** modern Coordinator-first shell (Chat-first task detail + unified My Work/Blocked Inbox + Org/Workspaces sidebar). Skip Classic shell and Streamlined toggle entirely. |
| **Human-in-the-Loop Governance** | 4 overlapping systems: `approvals` (4 types) + `decisions` (HMAC-signed + queues + bundles) + `interactions` (cards) + `execution_policies` (stages) | **Unify into 1 Engine** | Build **one unified `GovernanceGate` primitive**: every human gate (hire approval, plan approval, tool `Ask first`, confirmation card, review stage escalation, structured decision) shares one DB table, one Inbox queue, one HMAC-signed payload/effect contract, and one audit trail! |
| **Adapters & Runner** | 15+ server-side adapters + legacy direct CLI spawning + `refsys_runner` | **Simplify to 3** | Build **(1) Unified Native Runner (`ACP` + native CLI harnesses for Claude/Codex/OpenCode/etc.)**, **(2) `http` webhook adapter**, and **(3) `process` script adapter**. Zero legacy server-side CLI parsers to maintain. |
| **Work Primitives** | Issues + Agent Chats + Cases + Reusable Workflows + Routines + Status Cards | **Unify Core + 2 Layers** | Keep the reference system's best insight (*everything is a durable `Task`*) and give `Task` optional `kind` (`work \| chat \| routine_run \| workflow_case`) + optional `workflowDoc` + deferred handoff right on the task model instead of building a parallel `cases` universe. |
| **Sandbox Providers** | 10 sandbox plugins (boxd, Daytona, E2B, Modal, Cloudflare, K8s, CreateOS, exe.dev, Novita, fake) | **Start with 2** | Design the clean `EnvironmentDriver` interface (`copy \| in_place` realization), then implement **Local/Worktree** + **1 Cloud Sandbox** (e.g., Docker/Firecracker or E2B/Daytona) + **SSH**. Add others only when customers demand them. |
| **Connectors Catalog** | 100+ bespoke app connectors + legacy Google splits + Composio history | **MCP-First** | Implement the **4-Gate Tool Gateway + Named MCP Gateways** first; treat standard MCP servers (OAuth 2.1 + Streamable HTTP/stdio) as your primary connector format, adding bespoke first-party connectors only for your top 3–5 hero integrations (e.g., GitHub, Slack, Linear/Jira, Google Workspace). |
| **RBAC & Security** | 22 permission keys + Responsible User Ceiling + Low-Trust Quarantine + Private Tasks | **Keep Core, Trim Keys** | **Keep** Responsible User Ceiling, Private visibility, and Low-Trust Sandbox Quarantine (these are huge moats). Simplify the 22 permission keys into **8–10 crisp capability scopes** (`org:admin`, `members:manage`, `agents:manage`, `tasks:write`, `tasks:assign`, `tools:govern`, `secrets:manage`, `audit:read`). |
| **Financial Ledger** | 7-decimal costs + reservations + hard stops + subscriptions + invoice reconciliation + provider billing imports | **Phase It** | **Build Day 1**: `numeric(24,7)` cost events, `unpriced != $0`, monthly/project caps, start reservations, hard-stop pause + auto-retry. **Defer**: manual provider invoice reconciliation and seat-subscription amortization until enterprise demand arrives. |
| **External Consumer Bots** | OpenAI Dot, Grok Bot, Meta Muse (fragile consumer-UI pairing workarounds) | **Skip Initially** | Expose a clean **Public Assistant MCP Server** + standard A2A/HTTP webhook agent contract instead of fragile browser-pairing hacks for third-party consumer apps. |
| **Experimental Sprawl** | Conference Room (`local_trusted` raw Claude SSE), Smoke Lab, ASD-STE100 toggle, Customer Success Ed25519 broker | **Skip** | Don't replicate internal reference-system Cloud operational scaffolding until you actually operate a multi-tenant cloud fleet. |

> **Net Result**: Instead of **~200 tables and 125 route files**, your clean-room v1 lands around **~35–45 well-factored tables and ~25 route modules** — small enough for a solo founder or tiny team to master completely, yet structurally ready to scale to everything the reference system does.

---

## 2. Clean Architectural Seams for Your Own Twist

Because the reference system separates **Control Plane** from **Execution Plane**, you have **7 clean seams** where you can swap out the reference system's philosophy for your own product identity without breaking durability, security, or cost safety:

```mermaid
flowchart TB
    subgraph Kernel["Immutable Safety Kernel (Keep the reference system's Rigor)"]
        K1["Atomic Task Checkout & Durable State"]
        K2["Responsible User Ceiling & Secret Redaction"]
        K3["Exact Cost Ledger & Hard-Stop Reservations"]
        K4["Deterministic Status Arbiter & Crash Recovery"]
    end

    subgraph Seams["7 Pluggable Differentiation Seams (Apply Your Twist Here)"]
        S1["1. Org Metaphor & Domain Model"]
        S2["2. Multi-Agent Collaboration Topology"]
        S3["3. Smart Model Routing & Economics"]
        S4["4. Native Company Memory & Knowledge Graph"]
        S5["5. Human Attention & Decision UX"]
        S6["6. Vertical Workflow Specialization"]
        S7["7. Distribution, Cloud & Marketplace"]
    end

    Kernel --> Seams
```

---

### Seam 1 — Organizational Metaphor & Domain Model
**The reference system's Bet**: A rigid corporate reporting tree (`Board -> CEO -> Managers -> Workers`) built around software-style tickets (`Issues`, `Projects`, `Goals`).

**Twists You Can Build**:
- **Agency / Multi-Client OS**: Add a first-class **`Client / Engagement`** layer above Projects with client-facing read-only portals, billable vs. COGS margin tracking (comparing LLM cost against client retainer/milestone price), and strict per-client data isolation.
- **Outcome / KPI-Driven Pods (Evolution of Responsibilities)**: Make **Outcomes & Live Metrics** (not tickets) the root primitive — every agent pod owns a live metric (e.g., *support SLA*, *pipeline conversion*, *uptime*, *test coverage*) and autonomously spawns/closes tasks to keep its bar green.
- **Personal Chief-of-Staff / Solo Founder OS**: Drop heavy corporate RBAC/org-chart boilerplate in the default UX; center around one founder, their personal life/business Areas, connected calendar/email/Slack/GitHub, and a small squad of specialized agents that feel like trusted co-founders.

---

### Seam 2 — Multi-Agent Collaboration Topology
**The reference system's Bet**: Strict single-assignee tasks, hierarchical delegation trees (max depth 2), and **explicitly no autonomous agent-to-agent chatrooms** (to avoid infinite token-burning banter).

**Twists You Can Build**:
- **Bounded Multi-Agent War Rooms / Councils**: Allow 2–5 specialist agents (e.g., *Architect*, *Security Auditor*, *Implementer*, *Product Critic*) to debate inside a **round-bounded, budget-capped structured room** (e.g., max 2 rounds, fixed token cap) that **must compile into a concrete artifact** (a signed Plan, ADR, or Decision Card).
- **Explicit DAG / Pipeline Workflows (Enforced, Not Advisory)**: the reference system's Cases deliberately keep Mermaid diagrams *advisory*. You could make **typed DAG workflows** a first-class executable primitive — with deterministic branching, parallel fan-out/fan-in joins, conditional quality gates, and automated evaluator loops (code compiles + tests pass + eval score > 0.9 before handing to human review).
- **Parallel Tournament / Best-of-N Execution**: On high-value tasks, automatically spin up 2–3 isolated Git worktrees running different models (e.g., Claude vs. Codex vs. Gemini), run an automated test+judge harness, and present the winning diff (or side-by-side comparison) to the human.

---

### Seam 3 — Execution, Model Routing & Cost Economics
**The reference system's Bet**: Bring-your-own-key / bring-your-own-CLI harness; accounts rotate round-robin in pools but stay static per task.

**Twists You Can Build**:
- **Phase-Aware Auto-Routing**: Automatically use a frontier reasoning model for **Plan & Review** turns, a fast/cheap coding model for **Implementation & Boilerplate** turns, and a local/tiny model for **Triage, Summarization & Watchdogs** — cutting real-world company burn by 50–70% transparently.
- **Local-First / Sovereign AI Runner**: Optimize the Runner daemon for hybrid privacy — sensitive PII/code stages route strictly to local `vLLM / Ollama / llama.cpp` or private VPC endpoints while non-sensitive research routes to cloud models, enforced by policy tags on the task.
- **Speculative Budget & ROI Attribution**: Tie every dollar of token spend not just to a ticket, but to measurable outputs (*cost per merged PR*, *cost per resolved support ticket*, *cost per qualified lead*, *human hours saved*).

---

### Seam 4 — Native Company Memory & Shared Knowledge Graph
**The reference system's Bet**: Persistent memory lives either in flat per-agent `AGENTS.md` files, optional external memory connectors (Mem0, Zep, Supermemory), or a bundled `llm-wiki` plugin.

**Twists You Can Build**:
- **First-Class Living Company Brain**: Build a versioned, permission-scoped **Company Knowledge Graph / Wiki** directly into the core control plane. Every completed task automatically extracts verified decisions, architecture facts, runbooks, and user preferences (with human-in-the-loop promotion and citation back to source tasks/commits), automatically injected into future agents' context.
- **Institutional Learning Loop**: Turn the reference system's passive Feedback Voting (👍/👎) into an **active self-improving loop** — negative votes automatically draft concrete patches to agent instructions (`AGENTS.md`), company skills, or eval test suites, queued as one-click Governance Gates for the human to approve.

---

### Seam 5 — Human Attention & Decision UX
**The reference system's Bet**: Desktop web app inspired by Linear + Slack/Chat, with a rich sidebar and inbox tabs.

**Twists You Can Build**:
- **Swipeable "CEO Decision Feed" (Mobile / Async-First)**: Compress an entire fleet's overnight work into a 5-minute morning briefing: stacked high-signal cards (*Plan diff*, *Rendered preview + test screenshot*, *Outbound email draft*, *Spend anomaly*) with instant **Approve / Request Tweaks (voice note) / Snooze / Reject**.
- **Voice-Native Executive Loop**: Talk to your company while walking or driving — get a spoken morning brief of completed work and blockers, speak decisions aloud, and let the control plane transcribe, verify against signed decision specs, and unblock your agents.
- **Autonomy Dials per Domain**: Give users an intuitive 4-level slider per project or responsibility (*L1: Draft Only -> L2: Propose & Wait -> L3: Act & Notify -> L4: Autonomous within Guardrails*) that compiles down to Execution Policies, Tool Gateway `Ask first` rules, and Budget Caps automatically.

---

### Seam 6 — Vertical-First Productization
**The reference system's Bet**: Horizontal platform (*"any company, any role"*), which leaves setup, agent prompts, tool wiring, and workflows largely to the user.

**Twists You Can Build**:
Pick one deeply painful vertical and ship an **opinionated, ready-in-60-seconds control plane** powered by this exact architecture:
1. **Autonomous Software Factory**: Deep GitHub/GitLab/CI/Preview-URL integration, automated bug reproduction, PR review bots, flaky-test watchdogs, and automatic release notes.
2. **Autonomous Security & Compliance Ops**: Low-trust sandboxed triage of Dependabot/CVE/bug-bounty reports, automated patch verification, SOC2 evidence collection, and immutable HMAC-signed audit trails.
3. **Autonomous Growth / Content / Research Studio**: End-to-end research -> fact-check -> draft -> visual asset generation -> distribution calendar with brand-voice skills and human editorial gates.
4. **Autonomous Customer Ops & Support Engineering**: Ingests support tickets + Sentry traces + codebase -> reproduces bug -> drafts fix PR + customer reply -> waits for single human approval to ship both.

---

### Seam 7 — Distribution, Cloud & Ecosystem Model
**The reference system's Bet**: Open-source self-hosted CLI (`npx refsys run`) + hosted reference-system Cloud + ClipMart templates.

**Twists You Can Build**:
- **Zero-Ops Hybrid SaaS (Cloud Control Plane + Local/VPC Runner)**: Users sign up in 10 seconds in the browser (no Node 24 / Postgres setup), then run one lightweight command (`myos runner join <token>`) on their laptop or private VPC to attach local codebases and GPUs over an outbound-only encrypted WebSocket.
- **Verified Playbook & Agent Marketplace**: Built natively around the Markdown Export/Import package format, with cryptographic signing, automated benchmark/eval scores on every published agent/workflow, and one-click installation with sandboxed trial runs (`test-drive`).

---

## 3. Pre-Build Twist Worksheet (Decide Before Writing Line 1)

Before scaffolding the codebase, answer these 8 questions to lock in your product's sharp edge:

1. **Who is User #1?** *(Solo technical founder? Small engineering team? Digital agency? Non-technical ops lead?)*
2. **Horizontal OS or Vertical Weapon?** *(General AI company builder, or hyper-optimized for software engineering / ops / agency / research?)*
3. **What is your core primitive?** *(Linear-style Tasks? Outcome/Metric Areas? Executable DAG Workflows? Client Engagements?)*
4. **Where does your Runner live by default?** *(100% local laptop? Cloud SaaS + local Runner daemon? Cloud-managed microVMs/sandboxes?)*
5. **What is your single killer "unfair advantage" over the reference system?** *(Unified Governance Gate? Executable DAG + parallel tournament runs? Native living Company Memory + self-healing skills? Mobile/voice CEO briefing? Hybrid local/cloud smart model routing?)*
6. **How do agents talk to each other?** *(Strict tree like the reference system, or bounded budget-capped multi-agent war rooms / review councils?)*
7. **Which 2 adapters & 3 connectors launch in MVP?** *(e.g., Claude Code + Codex via unified Runner; GitHub + Slack + generic MCP Gateway.)*
8. **Open-source self-hosted, managed cloud, or hybrid?** *(Determines whether Phase 1 starts with `local_trusted` + embedded PG or multi-tenant Auth + Postgres from day one.)*

---

## 4. zerohead's Answers (2026-11-28)

| # | Question | zerohead's answer |
|---|---|---|
| 1 | Who is User #1? | A solo technical founder: one developer running agents on their own computer and checking in from their phone. |
| 2 | Horizontal or vertical? | Horizontal: a general AI company platform from day one. |
| 3 | Core primitive | Tasks. Chats, routine runs and workflows are tasks too. |
| 4 | Where does the Runner live? | On the user's own computer by default, with a WSL distro, an SSH machine or a cloud sandbox as per-project options (see `plan/03`). |
| 5 | Unfair advantage | Living company memory. It remembers decisions and preferences (what was approved or rejected, and why), learned skills (how-tos written from finished tasks and updated when they fail), project knowledge (facts about each codebase, customer and document), and agent handoffs (what each agent was doing, so work resumes cleanly). Design in `plan/04`. |
| 6 | How do agents talk? | A strict org tree, like the reference system: agents pass work up and down the reporting line through tasks and comments. |
| 7 | MVP adapters and connectors | Agents: Claude Code, Codex, OpenCode, Cursor (through its SDK), Pi (through its SDK), and HTTP/script agents. Connectors: GitHub, a generic MCP gateway, Slack, and Google Workspace. |
| 8 | Self-hosted, cloud or hybrid? | Hybrid: free open-source self-hosting, plus zerohead Connect for remote access and a managed cloud with one server per customer (see `plan/03`). |
