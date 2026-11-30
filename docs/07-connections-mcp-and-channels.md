# 07 — Connections v3, MCP Access Governance & Channels

This document specifies the reference system's entire external integration plane: the **Connections v3** catalog (100+ apps), the 4-gate tool access model, delegated agent setup with human handoffs, the **MCP Access Governance & Tool Gateway** engine, **Prompt Injection Prevention**, **Assistant Connections (Public MCP)**, **MCP Apps / Elicitations / Tasks**, AI connection routing & usage checks, and all **8 communication channels** (Slack, Discord, Telegram, Teams, GitHub Review Bots, AgentMail, iMessage Photon, Speko Voice).

---

## 1. Connections v3 Architecture & App Catalog

Sidebar surface: **Connectors** (routes under `/apps`). Powered by a typed `AppDefinition` JSON catalog (`100+` built-in apps) plus plugin-contributed connectors and custom MCP servers.

### 1.1 Object Hierarchy
```text
Application (logical service, e.g., GitHub, Linear, Notion, OpenAI)
 └── Connection (configured endpoint + transport + authType + status[draft|active|disabled|archived] + stable uid)
      ├── Installs (attached to `company` or specific `agent`s)
      ├── Grants (credential ownership & identity)
      │    ├── kind: `user` (Just me — used only when owner is run's responsible user)
      │    ├── kind: `organization` (Shared — usable for any allowed human audience)
      │    └── kind: `agent` (Dedicated agent account — always that agent)
      │    └── Delegations (owner lends personal grant to a specific agent)
      └── Tool Catalog Entries (discovered tools with inputSchema, riskLevel, versionHash, schemaHash, uiMeta, icons)
```

### 1.2 Connection Categories (100+ Built-In Apps)
- **Model Providers (AI Connections)**: Anthropic (Claude subscription `setup-token` or API key), OpenAI (ChatGPT subscription or API key), OpenRouter, xAI/Grok, GitHub Copilot (PAT), Amazon Bedrock, and **Custom Model Providers** (OpenAI Responses API for Codex, Anthropic Messages API for Claude, Chat Completions API for OpenCode/Hermes, or local Ollama/vLLM endpoints relative to the agent's execution environment).
- **MCP Aggregators**: Composio, Arcade, Executor, and Zapier. Discover upstream already-linked accounts under one unified app card with source chips (`the reference system / Composio / Arcade / Installed / All`). When an agent requests an app without a native connector, the reference system offers a ranked aggregator card.
- **Developer Tools**: GitHub (tools + Copilot + managed `git`/`gh`), 1Password (8 governed service-account vault actions), Supabase (11 Management API actions), Vercel (team-scoped REST API, preview-by-default deploy safety, optional Vercel Connect workload OIDC token source), Cloudflare, Sentry, Braintrust, **Browser Use Cloud** (remote browser sessions with live viewer iframe + per-run budget caps), Daytona, Unikraft, Netlify, Railway, PagerDuty, Postman, Context7, Superagent.
- **Productivity & Data**: Linear, Jira, Asana, Notion, Airtable, Calendly, Todoist, Miro, Make, Fireflies, ClickHouse, Neon, PostHog, Mixpanel, Bitly, Enterpret, Gauge, GSC Wizard, Windsor.ai, Shopify, Stripe, Box, Cloudinary, Ditto, Webflow, Wix.
- **Google Workspace**: Unified Google Workspace connector (Gmail + Drive/Docs/Sheets/Slides + Calendar, gated behind `enableGoogleWorkspaceConnector` while Google app verification completes; falls back to Composio/Arcade when off). Enforces hard safety boundaries (e.g., Gmail allows drafts/read/archive but permanently blocks send/trash/spam; Drive blocks delete/share; unreviewed tools start Off).
- **AI Search & Memory (Experimental)**: Exa, Firecrawl, Tavily, Parallel Search, You.com, Hugging Face; Memory connectors (**Honcho, Mem0, Zep, Supermemory, Cognee**) shipping editable **Connection Instructions** (`<= 2,000 chars`) injected into authorized agent turns (edits replace incompatible sessions automatically).
- **Custom MCP Servers**: Paste any HTTP/HTTPS MCP URL (probes OAuth dynamic registration / CIMD, Bearer, custom headers, or open URL) or paste an existing MCP JSON config; labeled `Unverified server` and governed by the exact same 4 gates.
- **Peer connections between two instances of the reference system**: Connect Instance A to Instance B's `/mcp/refsys` endpoint via user OAuth — agents on A can create/read tasks on B strictly under the connecting user's identity, with auto-namespaced tools and peer safety instructions.

### 1.3 AI Connections, Provider Defaults, Usage Checks & Task-Pinned Pools
- **Strict Attribution**: Agents never silently borrow a teammate's AI key. Every run verifies `(1) binding match + (2) responsible user allowed + (3) connection installed on agent`.
- **Personal Defaults**: Each human marks a personal default per provider (crown icon); agents set to *"Responsible user's default"* seamlessly bill each user's own account.
- **Usage Checks (`GET .../ai-connections/:id/usage`)**: Manual on-demand provider quota snapshot for Anthropic, OpenAI, Grok subscriptions and OpenRouter credit caps.
- **Task-Pinned AI Connection Pools (`enableAiConnectionRouters` + router plugin `ai.connections.route`)**:
  - Rotates new tasks across an ordered pool of AI accounts (mixed providers allowed: OpenAI->Codex, Anthropic->Claude, Grok->Grok, OpenRouter->OpenCode) using `round_robin` or `usage_aware` (skips accounts `>= 90%` usage).
  - **Task Pinning**: Once a task's first run picks a pool member, that task stays pinned to that exact account/harness for life — preventing mid-conversation context breakage. If all members are exhausted, tasks enter a quiet **Pool exhausted** wait without burning retries.

---

## 2. MCP Access Governance & Tool Gateway

The reference system governs every connector tool call through **four gates** evaluated at call time inside the Tool Gateway:

> **Rule of thumb:** *Profiles decide whether an agent can **see** a tool; Policies decide whether this **exact call** is allowed right now.*

```mermaid
flowchart LR
    AGENT["Agent / External Client"] -->|"x-ref-tool-gateway-token or pcgw_ Bearer"| GW["Tool Gateway"]
    GW --> G1["1. Connection Enabled + Active Grant + Install Check"]
    G1 --> G2["2. Profile Visibility (Narrowest Binding: issue > routine > project > agent > company; + Explicit Scoped Grants)"]
    G2 --> G3["3. Priority Policy Engine (block > require_approval > rate_limit > allow > trust_rule)"]
    G3 -->|Deny / Rate-Limited| AUDIT["Redacted Call Event Audit"]
    G3 -->|Ask First| AR["Persist Action Request (Pinned to Canonical Args Hash) -> Human Review"]
    AR -->|Approve & Run / Always Allow| EXEC["Execute Upstream Tool (OAuth Refresh, No Auto-Replay on 409)"]
    G3 -->|Allow| EXEC
    EXEC --> PIP["4. Prompt Injection Prevention (Regex Always + Optional OpenRouter Classifier)"]
    PIP -->|Blocked| AUDIT
    PIP -->|Clean| RESP["Return Result to Agent + Audit"]
```

### 2.1 Governance Primitives
- **Risk Classification & Schema-Hash Quarantine**: Every discovered tool is classified `read | write | destructive` (from provider annotations + verb heuristics) and hashed (`versionHash`, `schemaHash`). Managed connectors automatically **quarantine** newly added or schema-mutated tools until reviewed, preventing rug-pull attacks where an upstream server silently widens tool behavior.
- **Profiles & Bindings**: Named bundles of `include/exclude` selectors (`application`, `connection`, `catalog_entry`, `tool_name`, `risk_level`) bound to `company | agent | project | routine | issue | gateway` (narrowest scope wins).
- **Policies**: Ordered by numeric `priority` with rich condition groups (`arguments` regex/equality/in/exists, `actor`, `context`, `risk`, `credentialScope`, `trustBoundary`, `timeWindow`):
  - `allow`, `block`, `require_approval`, `rate_limit` (`limit` + `windowSeconds` + `keyBy`), and `trust_rule`.
- **Ask-First Review & Trust-Rule Promotion**:
  - Pending action requests bind to `canonicalArgumentsHash` and redacted `canonicalArgumentsSummary` (`<= 4,000 chars`).
  - Human clicks **Approve & run** (the reference system executes the stored call itself — agent never replays), **Always allow** (mints a `trust_rule` pinned to `versionHash + schemaHash` for that agent+tool+project, automatically invalidated if the tool schema changes!), or **Decline** (blocks retries unless the declining responsible user posts a fresh comment).
- **Named MCP Gateways (`/mcp/gateways/:publicId`)**: Expose curated, profile-governed toolsets to *external* MCP clients over POST-only Streamable HTTP (`MCP 2025-03-26`) using `pcgw_*` bearer tokens (90-day default TTL, scoped `allowedActions`, optional `onDemandToolsConfig` exposing `search_tools` + `run_tool`, header/metadata forwarding policies).
- **Delegated Agent Connection Setup & Connection Intents (`/mcp/runtime-tools`)**:
  - Standard agents holding `tools:manage_connections` / `tools:manage_profiles` (bounded by their responsible user's current permissions) can search (`connections_search`), request (`connection_request`), and configure connections via the same APIs as the UI.
  - Any step requiring a human (`authenticate`, `consent`, `enter_credentials`, `confirm_identity`) returns a `requiredUserAction` handoff card on the task pointing to the reference system's setup screen (the agent never sees OAuth links or raw credentials) and automatically wakes the agent when the human finishes.

### 2.2 Prompt Injection Prevention Pipeline
Runs on **every tool result** returned through the Tool Gateway (never on tool arguments):
- **Detects**: `ignore_previous_instructions`, `reveal_system_prompt`, `instruction_hijack`, `secret_exfiltration`.
- **Two-Stage Defense**:
  1. Built-in regex/phrase detector (always on, free).
  2. Optional company-shared OpenRouter safeguard classifier (default `openai/gpt-oss-safeguard-20b`, billed as cost event; skips sensitive-redacted payloads; falls back to built-in on timeout/budget/error).
- **Enforcement**: Flagged results are **blocked completely** (`prompt_injection_blocked`); the agent never sees the malicious text, and findings are recorded in `tool_gateway.call_failed` audit events.

### 2.3 Advanced MCP Extensions
- **MCP Apps (`io.modelcontextprotocol/ui`, SEP-1865)**: Tools returning `ui://` HTML views render in opaque-origin `srcdoc` iframes (`sandbox="allow-scripts allow-popups"`, no `allow-same-origin`, strict CSP built from declared HTTPS origins), bridging `tool-input`, `tool-result`, `tools/call`, `ui/message`, and `ui/update-model-context` (`<= 16 KB`) over `postMessage`.
- **MCP Elicitations**: Mid-call upstream form/URL prompts pause the tool call, show a `human_only` card in task chat (max 10 fields, refuses password/key/OTP inputs in forms), and deliver the human's answer exactly once on replay.
- **MCP Tasks (`enableMcpTasks`)**: Durable polling for long-running async MCP tool calls (`io.modelcontextprotocol/tasks`), surviving server restarts and cancelling upstream on Stop.

---

## 3. Assistant Connections (Public MCP Server)

Allows external AI assistants (**Claude Code, Codex, OpenCode, browser assistants**) to join a reference-system organization **as the signed-in human** over `POST /mcp/refsys` (stateless JSON-RPC HTTP):

- **Authentication**: OAuth 2.1 with S256 PKCE, Dynamic Client Registration / Client ID Metadata Documents (`/.well-known/oauth-protected-resource/mcp/refsys`), **15-minute access tokens**, and **30-day rotating refresh tokens** (replay of a consumed refresh token revokes the entire family). Local stdio clients use `refsys mcp login --device` (`/mcp-device`, 10-min code) + `refsys mcp proxy`.
- **Scopes**: `refsys:read` (required), `refsys:write`, `refsys:configure`, `offline_access` — always intersected with the user's live organization role.
- **37-Tool Direct Catalog**: Identity (`refsys_connection`), agents/projects/tasks search & CRUD, comments, finish/block, documents/revisions, deliverables, pending approvals (read-only links), agent/project/skill configuration, presigned SHA-256 file upload/download (`/mcp/files/upload|download`, 10-min links), and closed-catalog `refsys_search_api` / `refsys_call_api`.
- **Idempotency & Signed Event Webhooks**: Every mutation carries a caller UUID `requestId` for durable replay receipts. Clients can subscribe via `events/subscribe` to verified webhook pushes for `refsys.task.status_changed`, `refsys.task.comment_created`, and `refsys.task.document_updated` (IDs only, no leaked bodies).
- **Pre-Built Assistant Plugins (`integrations/assistant-plugins/`)**: Generated Claude Code and OpenAI/Codex plugin bundles pairing `.mcp.json` with shared workflow skills (`delegate-work`, `follow-up-results`, `review-my-team`).

---

## 4. Communication Channels (Chat, GitHub, Email & Voice)

All messaging channels share a unified **Chat SDK runtime** (`chat_endpoints`, `chat_identity_links`, `chat_conversations`, `chat_publications`, durable outbox): **one connection = one workspace/bot + one permanent agent**, mapping each thread/DM to an authoritative reference-system task.

- **Identity & Guest Boundary**: Linked external senders act with their real reference-system permissions. Enabling **Allow unlinked people** admits unknown senders ONLY as **restricted guests** forced into isolated workspaces + sandboxes (cannot approve, hire, spend, manage access, or reassign; refused if sandbox unavailable).

| Channel | Gating / Auth | Threading, Interactive UX & Special Mechanics |
|---|---|---|
| **Slack** | `Chat connectors` (Managed Cloud setup, App Config Token auto-manifest, or manual `xoxb-` + Signing Secret; public HTTPS required, no Socket Mode) | One Slack app per agent with avatar; channel @-mention or DM -> task; thread replies continue even after Done; **editable live progress message** (10 s grace, 30 s cooldown, up to 400-char sanitized public progress note, fresh reply for final answer); **Block Kit interactive cards & modals** for questions, confirmations, checklists, item verdicts, suggested tasks, and connection handoffs (permission rechecked server-side); governed Slack agent tools (read/post/pin/canvases/lists; channel creation & deletes require reference-system approval). |
| **Discord** | `Chat connectors` (Bot token + App ID + Server ID + Message Content Intent) | Root @-mention opens a **Discord thread** bound to a task; native slash command registration; **Discord Modals** (`<= 5` inputs) with 10-min CAS correction drafts for invalid form submits. |
| **Telegram** | `Chat connectors` (`@BotFather` token + `REF_CHAT_WEBHOOK_PUBLIC_URL` on ports 443/80/88/8443) | Auto-calls `setWebhook` with generated secret token; DMs & addressed group messages map to tasks; handles media + `video_note` (normalized to MPEG4) + streamed/edited message drafts. |
| **Microsoft Teams** | `Chat connectors` (Entra single-tenant app + Azure Bot + RSC permissions `ChannelMessage.Read.Group` / `ChatMessage.Read.Chat`; M365 commercial cloud) | RSC delivers all channel messages -> the reference system applies trigger & sender authz; supports Teams **file-consent card transfers** with scheduled consent expiry reconciliation. |
| **GitHub Code Review Bots** | `GitHub review bots` (Manifest-based GitHub App creation or BYO App ID + `.pem` + webhook secret; reference-system Cloud relay available for local instances) | Dedicated low-trust agent reviews PRs on @-mention or auto-events (opened/sync/reopened/ready) with draft/bot/author/branch/label/ignored-file filters; agent submits structured **1–5 score assessment** -> server publishes authoritative **`the reference system Review` GitHub Check Run** (passing score default 5; never lets agent pick arbitrary check status) + maintains one live-edited summary comment per PR; external contributors supported via member sponsors. |
| **Managed GitHub `git`/`gh` Launcher** | Managed GitHub Connection | Standalone PATH shim (`git` & `gh`) that intercepts networked commands and fetches short-lived tokens per invocation from the control-plane credential broker (`POST /runtime-tools/github/credentials`), scrubs inherited SSH/tokens, sets `GIT_AUTHOR_*`, blocks `gh repo create/fork` (redirecting to governed tools), and runs preflight `push_write_credential_missing` checks. |
| **AgentMail (Email)** | **Default ON** (API key; `agentmail.to` or custom domain) | Dedicated email inbox per agent; supports **outbound persistent Live connection** (works behind NAT with no public URL!) or webhooks; mail thread -> task; internal task comments **never** send email (only explicit reply/send tools leave the reference system). |
| **iMessage Photon** | `Chat connectors` (Photon Cloud project ID + secret; Pro shared DMs-only or dedicated number with opt-in groups) | **Mandatory identity linking** — unlinked senders always refused (no restricted-guest mode); link-by-discovery workflow. |
| **Speko Voice / Phone** | `Chat connectors` (Speko agent ID + API key + callback signing secret; public HTTPS) | In-browser voice ("Talk to agent", 10-min cap), opt-in outbound E.164 phone callbacks, and inbound company phone numbers (anonymous callers start low-trust sandboxed tasks; accessing an existing task requires a **live 6-digit spoken verification code** approved in the reference-system UI). |
