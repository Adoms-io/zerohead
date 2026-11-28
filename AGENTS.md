# AGENTS.md

Guidance for AI coding agents (Claude Code, Codex, Cursor, etc.) working in this repo.

## Keep this file current (self-updating rule)

This file is the source of truth for agents. **Whenever your change makes anything
here wrong or incomplete, update this file in the same commit.** That includes:

- adding, moving, or removing top-level folders, packages, or apps
- adding or changing setup, build, test, lint, or run commands
- choosing or changing a language, framework, database, or key dependency
- new conventions, gotchas, or decisions a future agent would need to know
- moving the project to a new phase (see "Status")

Keep it short: facts and commands, not essays. Remove stale lines rather than
appending contradictions. If nothing here changed, leave it alone.

## What zerohead is

zerohead is a clean-room build of an open-source **control plane for autonomous
AI companies**: agents (Claude Code, Codex, HTTP/process scripts, ...) work as
employees in an org tree, pick up durable tasks, run in finite heartbeats, and
stay inside budgets and human approval gates. It is inspired by Paperclip AI
(`paperclipai/paperclip`, MIT), studied in `docs/`.

First user: a solo technical founder. It's a general platform (any role) from
day one, and its main edge is living company memory (see `plan/02` §4).

## Status

**Phase 1: building. Foundation layer exists.** The Rust workspace runs the
core loop end to end against a fake agent. Next: the rest of the first build in
`plan/04-first-build.md`; `plan/06-build-log.md` tracks each layer.

## Repo layout

| Path | Contents |
|---|---|
| `README.md` | Architecture blueprint of the reference system and index of the docs |
| `docs/01`–`docs/11` | Feature-by-feature specs (architecture, data model, orchestration, runner, sandboxes, MCP, skills, security, API) |
| `plan/01-clean-room-build-roadmap.md` | 6-phase build roadmap with milestones and exit criteria; `plan/02` §4, `plan/03` and `plan/04` win where they conflict |
| `plan/02-twist-and-differentiation-guide.md` | What to simplify or skip, where zerohead can differ, and zerohead's worksheet answers (§4) |
| `plan/03-delivery-architecture.md` | How zerohead is installed, run and reached; wins over `plan/01` on stack, packaging and layout |
| `plan/04-first-build.md` | Scope and order of the first build, per-company storage, company memory, budgets, and how each agent is driven |
| `plan/05-technical-design.md` | The contract code is built against: layout, conventions, client protocol, schema, adapter interface, engine rules |
| `plan/06-build-log.md` | Status of each layer, decisions made during the build, and what isn't verified live |
| `Cargo.toml`, `crates/` | The Rust workspace: `core`, `store`, `runner`, `engine`, `server`, `cli` (the `zerohead` binary) and `fake-agent` (test only). `plan/05` §1 says what each owns |
| `web/src/api/generated/` | TypeScript types generated from `crates/core`. Never edit by hand |
| `.cargo/config.toml` | Where and how the TypeScript types are generated |
| `.github/workflows/ci.yml` | CI: clippy and tests on Windows, macOS and Linux; format and generated-types checks on Linux |

## Stack

Built so far: the Rust server (`crates/`). The web UI, the Connect service,
company memory, the other agents and the connectors are planned.

- **Server:** one Rust binary, built natively for Windows, macOS and Linux,
  running as a per-user background service. No WSL requirement.
- **Web UI:** React 19 + Vite + Tailwind v4, served by the server and
  installable as a PWA. No desktop app for now.
- **Connect service:** hosted accounts (Better Auth) and our own relay, in
  TypeScript. Each computer keeps one outbound WebSocket to the relay, and
  traffic is end-to-end encrypted. No Cloudflare Tunnels. Runs on Cloudflare
  Workers (D1 for accounts, Durable Objects for the relay).
- **Database:** SQLite everywhere: one file per company plus one for the
  install. The cloud runs one server per customer.
- **Company memory:** Markdown pages in a git repo per company.
- **First agents:** Claude Code, Codex, OpenCode (CLIs), Cursor (TypeScript SDK
  in a sidecar), Pi (SDK or RPC mode), and HTTP/script agents.
- **First connectors:** GitHub, a generic MCP gateway, Slack, Google Workspace.
- **API types:** Rust types are the source of truth; the web app's TypeScript
  types are generated from them with ts-rs.
- **Still open:** paid tiers and domain names. See `plan/03`.

## Commands

Needs stable Rust 1.89 or newer. Run from the repo root.

| Do | Command |
|---|---|
| Build | `cargo build --workspace` |
| Test | `cargo test --workspace` (one crate: `cargo test -p zerohead-server`) |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Format | `cargo fmt --all` (CI runs `cargo fmt --all --check`) |
| Regenerate TypeScript types | `cargo test -p zerohead-core`, then commit `web/src/api/generated/` |
| Run the server | `cargo run -p zerohead -- serve` (settings: `plan/05` §2) |
| Pair a device | `cargo run -p zerohead -- pair` |
| Is it running? | `cargo run -p zerohead -- status` |
| Web dev server | `pnpm --dir web dev` (proxies `/ws` and `/api` to the server) |
| Web check & test | `pnpm --dir web typecheck && pnpm --dir web test` |
| Web build | `pnpm --dir web build` (outputs `web/dist`) |

- The end-to-end gate is `crates/server/tests/e2e.rs`. Every change must keep it green.
- Tests never run a real agent CLI. They use `zerohead-fake-agent`
  (`crates/fake-agent`), found through `zerohead_fake_agent::binary_path()`.
- Changing a type in `crates/core` changes the generated TypeScript. CI fails if
  the committed files are stale.

## Rules

- **Clean room:** write zerohead's own code from the specs. Don't copy
  Paperclip source files. The specs describe behaviour, not code to paste.
- **Naming:** the product is `zerohead`. Don't use Paperclip names
  (`paperclip`, `X-Paperclip-*`, `PAPERCLIP_*`) in new code; use zerohead
  equivalents.
- **License:** MIT (`LICENSE`). The GitHub repo is private for now but is
  meant to be cloned and forked later, so don't commit secrets, personal data,
  or anything that can't be released under MIT.
- **Cross-platform from day one:** CI runs on Windows, macOS and Linux. Keep
  OS-specific code in the runner's platform module (see `plan/03`).
- **Git workflow:** every change, docs included, goes on its own branch with a
  pull request for the owner to review and merge. Never push to `main`.
- Never commit `.env` files or credentials.
