# 04 — First Build

What zerohead's first usable build contains and how it fits together. Decided 2026-11-28 unless marked **Proposed**.
Where this file and `plan/01` disagree, this file wins. Delivery, remote access and stack decisions live in `plan/03`.

## Scope

The core (companies, agents in a strict org tree, tasks and heartbeats), plus:

| Area | In the first build |
|---|---|
| Company memory | The memory MVP: Markdown in git, agent writes with a change feed and undo, summaries plus tools (below) |
| Budgets and approvals | Dollar budgets and subscription usage windows with hard stops, plus approval gates for risky actions |
| Phone access | zerohead Connect: accounts, the relay and the hosted app (`plan/03`) |
| Agents | Claude Code, Codex, OpenCode, Cursor (through its SDK), Pi (through its SDK), and HTTP/script agents |
| Connectors | GitHub, a generic MCP gateway, Slack, Google Workspace |

## Build order (Proposed)

Each milestone ends with something usable. CI runs on Windows, macOS and Linux from the first one.

1. **Core loop on localhost:** the Rust server, SQLite storage, the web app, companies, agents, tasks and heartbeats, with Claude Code and Codex.
2. **Memory MVP.**
3. **Budgets and approvals,** with Web Push to the installed PWA over LAN or Tailscale.
4. **Remaining agents:** OpenCode, Cursor, Pi, and HTTP/script agents.
5. **zerohead Connect:** sign-in on the computer and the phone, the relay, and the hosted app.
6. **Connectors:** GitHub, the MCP gateway, Slack, Google Workspace.

## Companies and storage

- One install can run several companies. Each company lives in its own folder, with its own SQLite file and its own memory repo, so exporting a company means copying its folder.
- A small install-level SQLite file holds what isn't per company: settings, the company list, device sessions and the Connect sign-in.
- Because each company has its own database, tables need no company ID column, and one company's data can't leak into another company's queries.
- **Layout (Proposed):**

  ```text
  <data dir>/
    instance.sqlite
    companies/<company-id>/
      company.sqlite
      memory/            git repo of Markdown pages
  ```

## Company memory

- **Storage:** Markdown pages in a git repo per company. People can read and edit them, and zerohead builds its search index from them (proposed: SQLite full-text search).
- **What it holds (Proposed folders):**

  | Folder | Contents |
  |---|---|
  | `decisions/` | What was approved or rejected and why, and the user's preferences |
  | `skills/` | How-tos written from finished tasks, updated when they fail |
  | `knowledge/` | Facts about each codebase, customer and document |
  | `handoffs/` | What each agent was doing, so work resumes cleanly after a restart or a change of agent |

- **Writes:** agents update memory as they finish work. Every change is a git commit shown in a change feed, and undo reverts it. Changes from low-trust agents wait for the user's approval.
- **Reaching agents:** each run starts with a short summary of the relevant memory, and agents can search, read and write memory through tools that zerohead serves over MCP.

## Budgets

Tracked separately, because users pay for agents in two ways:

- **API keys**, including the Cursor SDK's token-based pricing: dollar budgets with hard caps, start reservations and warnings, as in `plan/01` Phase 1. Unknown prices count as unpriced, never as $0.
- **Subscriptions** used through the CLIs, such as Claude Max or ChatGPT Pro: usage-window limits like "5h window, 78% used", which pause or queue work when a window runs out.

## Agents

| Agent | How zerohead drives it |
|---|---|
| Claude Code | Its CLI |
| Codex | Its CLI |
| OpenCode | Its CLI |
| Cursor | The Cursor SDK (`@cursor/sdk`, TypeScript), which needs a Cursor API key |
| Pi | Pi's SDK (`@earendil-works/pi-coding-agent`, TypeScript), or its RPC mode (`pi --mode rpc`, JSON lines over stdin and stdout) |
| HTTP / script | Any agent reachable over HTTP or run as a process |

**SDK sidecar (Proposed):** the Rust runner can't load TypeScript SDKs directly, so the Cursor SDK runs in a small TypeScript sidecar that the runner starts and talks to over JSON lines. Ship the sidecar as a single executable (e.g. built with `bun build --compile`), so users don't need Node installed. Pi can use its RPC mode and skip the sidecar.

## Sources

- Cursor SDK announcement: https://cursor.com/blog/typescript-sdk
- Pi SDK docs, which point to RPC mode for non-Node integrations: https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/sdk.md
