# 06 — Build Log

Status of the first build, the decisions made while building it, and what has and hasn't been verified. Updated at every layer boundary.

## Status by layer

Each layer is a branch with its own pull request, stacked on the one above it in this table. Nothing is merged; every pull request waits for the owner.

| Layer | Branch | Pull request | State | How it was checked |
|---|---|---|---|---|
| Plans | `docs/first-build-plan` | #2 | Open | Docs only |
| Foundation | `build/01-foundation` | — | In progress | — |
| Core loop | `build/02-core-loop` | — | Not started | — |
| Company memory | `build/03-memory` | — | Not started | — |
| Budgets and approvals | `build/04-budgets-approvals` | — | Not started | — |
| More agents | `build/05-agents` | — | Not started | — |
| zerohead Connect | `build/06-connect` | — | Not started | — |
| Connectors | `build/07-connectors` | — | Not started | — |

## Decisions made during the build

Made by the orchestrating agent while the owner was away (night of 2026-11-28). Each can be reversed; the cost of reversing is noted where it isn't trivial.

| # | Decision | Why | Cost to reverse |
|---|---|---|---|
| 1 | Nothing is merged and `main` is untouched. All work is a stack of pull requests on top of #2. | `AGENTS.md` says the owner reviews and merges. | None |
| 2 | Agents reach zerohead through an MCP tool endpoint (`/mcp`) with a per-run token. | Claude Code, Codex, OpenCode and Pi all speak MCP, so one interface serves every agent. | Medium: the tools would need another transport |
| 3 | SQLite through `rusqlite` with SQLite compiled in. | Nothing to install on any OS, and full-text search is built in. | Low |
| 4 | Company memory calls the `git` command instead of linking a git library. | zerohead already needs git for coding work, and it avoids a C library on Windows. | Low |
| 5 | Runaway protection defaults: no automatic retry of failed runs, at most 12 runs per agent per hour, runs killed after 30 minutes, a finished run never wakes its own agent. | A scheduling bug must never burn a subscription overnight. | None: they are settings |
| 6 | Tests never run a real agent CLI. They use a fake agent that speaks Claude Code's output format. | Same reason, and tests must work offline. | None |
| 7 | Connect's end-to-end encryption uses HPKE (RFC 9180) with P-256, HKDF-SHA256 and AES-256-GCM. | A standard construction with libraries in both Rust and the browser, instead of a hand-written handshake. | Medium. **Not security reviewed.** |
| 8 | Default port 4747, loopback only; data in the platform data directory or `ZEROHEAD_HOME`. | Needed a default. | None |
| 9 | Each layer is pushed once, when it is integrated. | CI runs on Windows, macOS and Linux, and hosted Windows and macOS minutes are billed at a multiple on private repos. | None |

## Not verified live

Things built against mocks or documentation only, because they need accounts, keys or machines that weren't available:

_(filled in as layers land)_

## Questions for the owner

_(filled in as they come up; none of them block the build)_
