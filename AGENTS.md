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

## Status

**Phase 0: planning.** No code yet. The repo holds only specs and plans.
Next: Phase 1 control-plane MVP from `plan/01-clean-room-build-roadmap.md`.

## Repo layout

| Path | Contents |
|---|---|
| `README.md` | Architecture blueprint of the reference system and index of the docs |
| `docs/01`–`docs/11` | Feature-by-feature specs (architecture, data model, orchestration, runner, sandboxes, MCP, skills, security, API) |
| `plan/01-clean-room-build-roadmap.md` | 6-phase build roadmap with milestones and exit criteria |
| `plan/02-twist-and-differentiation-guide.md` | What to simplify or skip, and where zerohead can differ |
| `plan/03-delivery-architecture.md` | How zerohead is installed, run and reached; wins over `plan/01` on stack, packaging and layout |

## Planned stack (not yet built)

- **Server:** one Rust binary, built natively for Windows, macOS and Linux,
  running as a per-user background service. No WSL requirement.
- **Web UI:** React 19 + Vite + Tailwind v4, served by the server and
  installable as a PWA. No desktop app for now.
- **Connect service:** hosted accounts (Better Auth) and our own relay, in
  TypeScript. Each computer keeps one outbound WebSocket to the relay, and
  traffic is end-to-end encrypted. No Cloudflare Tunnels. Hosting is still open.
- **Still open:** database (embedded Postgres or SQLite) and how API types are
  shared with the web UI. See `plan/03` for these and the other open questions.

Replace this section with real commands once code lands.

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
- Never commit `.env` files or credentials.
