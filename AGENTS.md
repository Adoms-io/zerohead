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
stay inside budgets and human approval gates. It was designed after studying an
existing open-source system of the same kind, called "the reference system" in
this repository and described in `docs/`.

First user: a solo technical founder. It's a general platform (any role) from
day one, and its main edge is living company memory (see `plan/02` §4).

## Status

**Phase 1: the first build (`plan/04`) is merged into `main`. The core loop, company memory (server and web), seven agent adapters, connectors (GitHub-style outside MCP servers) and zerohead Connect are in place:**
the Rust workspace (including `memory` wired into prompts, `/mcp` tools, automatic
handoffs and `/ws` API), the Claude Code, Codex, OpenCode, Pi, HTTP and process
adapters, and the web app (including the memory screens). The server also has cost records, monthly dollar
budgets, subscription usage windows, approvals and Web Push (`plan/05` §3, §7); the web
app has their screens too (approvals, spending, usage, held agents, notifications).
Connectors (`crates/connectors`, wired into the server and the app) let agents use outside MCP
servers under the owner's grants and approvals; nothing has been run against a real service.
zerohead Connect exists on the computer's side: the service (`connect/`), the computer's
client (`crates/link`) and the device library (`connect/device/`), with `zerohead connect`
/ `disconnect` linking the install and `zerohead serve` serving verified device sessions
through the relay with the `/ws` code (`plan/05` §9). The hosted web app uses it: the same `web/`
app built in hosted mode (sign in, register this browser, pick the computer, then the same screens
through the encrypted relay), served by the Connect worker under a strict Content-Security-Policy,
plus a Remote access screen in Settings, and both sides agree on versions, the reason of a refusal and batches (`connect/PROTOCOL.md`, `plan/05` §9). It is deployed at `https://connect.zerohead.app` (2026-12-01, Cloudflare Workers, D1 database `zerohead-connect`), and the owner's computer is linked to it. Sign-up is open to anyone, by the owner's decision. Its encryption has not had a security review by a person. A device can also be paired by a code with no account on it:
Settings → Pair a device on the computer signs in (or up) at the service and links the computer, shows a code, and another
device types it at the service's address and is in; the computer says "Paired: <name>" when it connects (`connect/PROTOCOL.md`
§10, `plan/05` §9; run on one machine in two real browsers; the deploy applies `connect/migrations/0003_pairing.sql` before the Worker).
The redesign in `plan/07` is under way: step 1, the shared `design/` package (tokens, fonts, checks) with the
web app switched to it in both themes, and the theme choice in Settings; step 2, the app shell (sidebar with the
agents and the running line, More, the phone's strip and bottom bar), the agents' state with its page tint, and
the new Home (the default screen); and step 6, the website with its docs (`site/`, Nuxt), built as static files
and deployed at `https://zerohead.app` with the words for a private source (2026-11-30). zerohead installs on Linux:
version 0.1.0 was published on 2026-12-01 by the release workflow, a static release build with the web app inside, in
the R2 bucket behind the site's `/download/*` Worker. The site offers the install command (`site/public/install.sh`;
`site/content/installer.yml` says `ready: true`), which installs the program and makes it a `systemd --user` unit
(`zerohead service install`). The published command has run for real against the live site on one machine, in a
temporary home with a test service; a clean machine is untried.
Users install; build steps are for contributors (the site's Contributing group). Step 3 is in (2026-12-01): the Tasks
list and one task's page, redrawn, with "What happened" said in plain sentences from each run's events
(`web/src/lib/whatHappened.ts`), the cost of each task from one call (`costs.by_task`, API level 3), and the parsers'
`summary` now holding the key argument of a tool call. Agent harnesses are installed and connected on purpose (2026-12-01): only a connected harness (Claude Code, Codex, Cursor, OpenCode, Pi) runs agents, with Install, Connect and Disconnect in Settings → Agent tools and as `zerohead harness`; after the update nothing is connected (`plan/05` §5, "Harnesses"). Creating an agent uses a full-screen step-by-step flow (`NewAgentDialog.tsx`, API level 6, with **More settings** opening the full `AgentForm` sheet and a "Meet <name>" screen after Create): `agents.create {introduce: true}` creates an introduction task and wakes the new agent once so it can read company memory and write its own instructions with `set_my_instructions`, applied at once and shown with "Written by <name> on <date>" until the owner edits them (`plan/05` §5). Step 4 is in: Team, one agent, Memory and one memory page, redrawn (web only; `plan/07` §3 and §7). Next: step 5 (the other screens under More), and everything not
yet verified live (`plan/06-build-log.md`).

## Repo layout

| Path | Contents |
|---|---|
| `README.md` | What zerohead is, how to run it, what is and isn't verified, and where things are. It describes zerohead only and does not name the reference system |
| `docs/README.md` | Architecture blueprint of the reference system and index of the specs in `docs/` |
| `docs/01`–`docs/11` | Feature-by-feature specs (architecture, data model, orchestration, runner, sandboxes, MCP, skills, security, API) |
| `plan/01-clean-room-build-roadmap.md` | 6-phase build roadmap with milestones and exit criteria; `plan/02` §4, `plan/03` and `plan/04` win where they conflict |
| `plan/02-twist-and-differentiation-guide.md` | What to simplify or skip, where zerohead can differ, and zerohead's worksheet answers (§4) |
| `plan/03-delivery-architecture.md` | How zerohead is installed, run and reached; wins over `plan/01` on stack, packaging and layout |
| `plan/04-first-build.md` | Scope and order of the first build, per-company storage, company memory, budgets, and how each agent is driven |
| `plan/05-technical-design.md` | The contract code is built against: layout, conventions, client protocol, schema, adapter interface, engine rules |
| `plan/06-build-log.md` | Status of each layer, decisions made during the build, and what isn't verified live |
| `plan/07-design-system-app-and-site.md` | The redesign: the agents' state, app structure and screens, the shared `design/` package, the website and its docs (Nuxt, Nuxt Studio), and the order of work. `plan/07-mockups/` holds the approved pictures |
| `plan/10-auto-update.md` | Approved 2026-12-07, being built: how an installed zerohead updates itself (finding a release, signed releases, swap and rollback through the service, holding runs so none is cut short, the owner's modes) and the owner's answers (§10) |
| `plan/09-terminal-ui.md` | Terminal UI design (`zerohead tui`, `ratatui` + `crossterm`), local `/ws` auto-pairing, screen map, terminal colour mapping, small-terminal layouts and milestones |
| `plan/08-host-and-client.md` | One zerohead install acting as both host and client to other computers (pairing code only, single configured `ZEROHEAD_CONNECT_URL`, `connect-remotes.json` `0o600`, no push over proxy, local `/ws` proxy) |
| `PRODUCT.md` | What zerohead is, who it is for, its voice and principles. Read it before any design or copy work |
| `DESIGN.md` | The look (stone, water and light): tokens in the frontmatter, rules in the body. Read it before touching how anything looks |
| `Cargo.toml`, `crates/` | The Rust workspace: `core`, `store`, `runner`, `memory`, `connectors`, `engine`, `server`, `link` (the Connect client), `update` (finding and checking a signed release), `tui` (terminal UI), `cli` (the `zerohead` binary) and `fake-agent` (test only). `plan/05` §1 says what each owns |
| `crates/tui/` | The terminal UI (`zerohead tui`, `plan/09-terminal-ui.md`): `ratatui` (`crossterm` only) + `crossterm`, `jiff` for the device's local offset, local auto-pairing via `instance.sqlite` + `/api/pair` (`<data dir>/tui-device.json`, mode `0600`; a failed tighten on load refuses the credential), `/ws` live event client (`r` reconnects a closed socket), shell navigation, `First company` screen, Home with interactive actions (`Approve` and `Acknowledge spend fault` confirmations, `Raise budget` and `Create task` forms), Tasks (filters, one `costs.by_task` at API level 3, one task with the app's "What happened" sentences, a comment box that warns before it wakes, a Details editor that saves once and keeps the assignee, project and parent by id, skipping that task and its descendants as a parent), Runs (local filters, a live log merged by sequence and capped at 2,000 that follows the tail until the owner scrolls up, a Cancel confirmation that starts on Go back and only for a running run), Approvals (the existing two-step dialog, the once-only warning, a decided list stored apart from Home's pending list, and deciding on that page leaves it), Team (org tree with agent state lines, Agent detail with role, instructions author/date, adapter settings showing `[set]` for secrets, budget and recent runs, step-by-step New agent with `introduce: true` at API level 6 or full form, edit settings/instructions, Pause/Resume and Run now confirmations with unconnected-tool blocking, and create task for agent) Projects (list, create, edit) and Memory (`memory.rs`, `memory_ui.rs`: pages, readable Markdown, create/edit with an inline editor and conflict handling, delete, search, the change feed with diff and Undo, proposals with Approve and Reject, every write confirmed and sent once per press; no `$EDITOR`), Spending (`spending.rs`, `spending_ui.rs`: Budgets, Costs and Usage on `b`/`o`/`u`, budget set and delete, the spend-fault banner, incidents, costs by agent and day in UTC periods, usage windows and Clear; unpriced usage is never `$0.00`), Connectors (`connectors.rs`, `connectors_ui.rs`: presets, list, add with a masked credential that is gone once sent, Test, per-tool approval, require approval for every tool, switch on and off, replace the credential, grants with no agent chosen at first, call log, remove) and Activity (`activity.rs`: the audit log with load-more); `confirm.rs` is the shared two-button confirmation, and the key that sent a call from a form or question stays held on Connectors and Spending after it closes; one best-effort `connectors.list` per snapshot, and a failure leaves the names empty and the company complete; `runs.mark_seen` when that task or that failed run is opened, with a failed run kept as unseen only at API level 2 or newer; `keys.rs` holds the key rules every form shares, above all that Enter never moves the focus onto a button that writes or wakes (Tab does), so a held Enter cannot send; Settings and Agent tools (`settings.rs`, `settings_ui.rs`: an overview with Paired devices + Revoke, Remote access + Refuse/Allow/Remove, Pair a device (sign in, the code shown only while the computer says it waits), Other computers, Agent tools: check, install after the vendor's command is shown, connect, connect from a path, disconnect; every writing action confirmed or a form, secrets in a buffer that prints as nothing) and switching computers (`computers.rs`, `problems.rs`: at API level 7 the sidebar names the computer and `C` opens a menu; a switch closes the old socket, replaces the answer channels and builds a fresh state; a remembered computer's socket is a second `/ws` bound with `auth.login {remote_id}` and its refusals are said in the app's words; the first socket stays as the control socket for `remotes.*` and `remotes.changed`); milestones 1–8, the terminal UI is complete |
| `crates/update/` | `zerohead-update` (`plan/10` §2–§3, milestone 2; a library with no database or server; `zerohead update` in `cli` is its first user, milestone 3): `Updater::check` reads `latest/<platform>` from a base address (`https://zerohead.app/download`), compares versions and verifies the release's signed `.signed` statement (Ed25519 through `ring`; `src/keys.rs` holds the built-in keys, at most two, **empty until the owner's public key is added**, and with none every statement is "not signed by zerohead"); `Updater::download` fetches the archive (200 MB, timeouts), checks its SHA-256 against the signed one, unpacks only `zerohead-<version>-<platform>/zerohead` into `.zerohead.new` in a folder the caller names and checks that it prints `zerohead <version>`. Results are typed (`Outcome`, `Failure`) with the plain words and `skip_version()`. **The test override:** the feature `test-support` (off by default, on only for tests through the crate's own dev-dependency) adds `Updater::for_test(current, base, keys)`; without it the crate reads no environment variable and has no setter (`tests/no_override.rs`). Its tests use a stand-in server on loopback and keys made at run time; the OpenSSL test skips with a printed reason when `openssl` 3 is missing |
| `crates/link/` | The Rust Connect client: computer side (device-code sign-in, password sign-in and sign-up, computer side of pairing codes, relay socket, HPKE sessions, access-pass checks, push) and code-paired device side (`DeviceKeys`, `DeviceChannel`, `DeviceCrypto`, `DevicePacer`, `redeem_pairing_code`, `fetch_access_pass`, `delete_paired_device_self`). Feature `test-support` has a stand-in service (including the device relay bridge) and a test device for other crates' tests. `crates/link/README.md` |
| `crates/server/src/connect/` | Connect inside the server (`pairing.rs`: linking from the app and the pairing code, `connect.account` / `pair_start` / `pair_cancel` / `remove_device`; `remotes.rs` and `remotes_store.rs`: remembered computers in `connect-remotes.json`, mode `0o600`, and `remotes.list` / `add_by_code` / `rename` / `remove`; `proxy.rs`: one local `/ws` carried to one remembered computer, Connect batches unpacked to one envelope per frame): the private link file (`connect-link.json`), the supervisor that keeps the link in step with it, remote sessions (served by `ws::serve`), refusals, status, pushes through the service |
| `connect/` | The hosted Connect service (TypeScript, Cloudflare Workers): accounts, relay, access passes, push relay, pairing by code (`src/db/pairing.ts`, `migrations/0003_pairing.sql`). `connect/PROTOCOL.md` is the wire contract; `connect/README.md` |
| `connect/device/` | The device library a browser uses to reach a computer through the relay. `connect/device/README.md` |
| `design/` | `@zerohead/design`: `DESIGN.md` as CSS, no build step. `tokens.css` (colours of both themes and the four agents' states, fonts, corners, spacing, motion `--motion-fast` / `--motion-base`; also the names the app used before), `fonts.css` with `fonts/` (Newsreader, Figtree, IBM Plex Mono as `woff2`, licences in `fonts/LICENSES/`), `tailwind.css` (an `@theme inline` map), `scripts/check.mjs` (values against `DESIGN.md`, what the app's old names point at, and contrast on every surface of every state, plain and under the current-item fill). `web/` links it (`link:../design`) |
| `site/` | The public website and its docs: Nuxt 4 with Nuxt UI and Nuxt Content, generated as static files (`site/.output/public`), plus `site/worker/download.js`, the only Worker code, which serves `/download/*` from the R2 bucket `zerohead-downloads`. `site/public/install.sh` is the Linux install command (served only with the installer switch on); `site/content/installer.yml` is that switch, `site/content/install/` its two sets of words. `site/content/home.yml` holds the home page's shared words and `site/content/source/` the words that depend on whether the source is public (`private.yml` or `public.yml`, only one loaded per build), `site/content/docs/` the docs (each folder a group, titled in `.navigation.yml`). Links `design/` (`link:../design`). `site/wrangler.jsonc` is its Cloudflare Workers static-assets deployment. `site/scripts/csp.mjs` writes the Content-Security-Policy (`_headers`) after each build. `site/README.md` |
| `web/` | The React app. `web/src/api/generated/` is generated from `crates/core` and is never edited by hand. `web/public/push-sw.js` is the Web Push and notification-tap code, imported by the generated service worker (`importScripts` in `web/vite.config.ts`) |
| `web/src/components/AppShell.tsx`, `web/src/pages/HomePage.tsx` | The shell (sidebar, running line, agent faces, More menu, setup steps, phone strip and bottom bar) and Home. Their CSS is `web/src/styles/shell.css`, plain classes after `plan/07-mockups/app.html`, tokens only |
| `web/src/lib/whatHappened.ts` | Events into sentences (`plan/07` §3): `describeRun` (one run's log), `whatHappened` (a task's whole history: the request, comments, each run, approvals, the live step) and `latestStep` (Home's one line; it moved here from `RunLogView.tsx`). Pure; the tool table and the words are there, the evidence per adapter in `plan/07`. Its tests read `web/src/lib/fixtures/events/*.json`, which a Rust test in each parser keeps equal to what the parser says of its fixtures (`ZEROHEAD_UPDATE_FIXTURES=1 cargo test -p zerohead-runner` rewrites them) |
| `web/src/lib/tasks.ts`, `web/src/pages/TasksPage.tsx`, `TaskDetailPage.tsx`, `web/src/styles/tasks.css` | The Tasks list and one task (`plan/07` §3): the filters in the address and the "Waiting on you" rule, a task's state in words, the cost words, the title sentence; the pages draw them. Home, Tasks and one task are the screens the shell does not wrap in `page-wrap` (`drawn` in `AppShell.tsx`): they fill the working area and dock their box with `.home`, `.home-body` and `.home-dock`. `web/src/components/ApproveSheet.tsx` is the one confirmation for Approve (Home and the task page) |
| `web/src/lib/team.ts`, `web/src/lib/useAgentRows.ts`, `web/src/pages/AgentsPage.tsx`, `AgentDetailPage.tsx`, `web/src/pages/MemoryPagesPage.tsx`, `MemoryPageViewPage.tsx`, `web/src/components/memory/PageHistory.tsx`, `web/src/styles/team.css` | Team, one agent, Memory and one memory page (`plan/07` §3, step 4): the outline and its title sentence, spend against a budget, a run's state in words (`team.ts`; the title sentence, pages by recency and a change in words are in `web/src/lib/memory.ts`); `useAgentRows` is the agents' lines (the sidebar's words, shared with Team); the pages draw them. These screens, and Home and Tasks, fill the working area (`drawn` in `AppShell.tsx`: `/agents`, `/agents/:id`, `/memory`, `/memory/page/*`); the other memory screens (Changes, Waiting for review, new page) keep their tab bar until step 5. Depth in the outline is a `data-depth` attribute (no inline style). Nothing here starts a run except Run now, once per press; Undo and Approve each wait for their confirmation. The browser test is `web/e2e/team.spec.ts` |
| `web/src/lib/agentsState.ts`, `web/src/lib/useAgentsState.ts` | The agents' state (`plan/07` §2): pure rules (state, what needs the owner in order, Home's sentence, each agent's line, setup steps) and the hook that feeds them from the app's queries and sets `data-agents-state` on `<html>` |
| `web/src/components/PairDeviceCard.tsx` | Settings → Pair a device, in the app the computer serves only: sign in or up, the code, who paired (`plan/05` §9) |
| `web/src/components/ComputerSwitcher.tsx`, `AddComputerSheet.tsx`, `OtherComputersCard.tsx`, `RemoteProblemView.tsx`, `web/src/lib/routes.ts` | Switching between this computer and remembered remote computers in the same window (`plan/08` §6.3): quiet sidebar switcher (and phone More menu), hidden at 0 remotes or local `api_level < 7` (`REMOTES_API_LEVEL`); pairing-code-only `AddComputerSheet`; Settings → Other computers (list, switch, rename, confirm-remove on the local control client); `RemoteProblemView` with "Switch back to This computer"; remote guards on `PairDeviceCard`, `NotificationsCard` (no `push.*`), and `/api/health` |
| `web/src/components/NewAgentDialog.tsx`, `web/src/components/agent/toolIcons.tsx`, `web/src/styles/dialog.css` | The full-screen step-by-step New agent flow (role, connected tool as square icon cards using Simple Icons CC0 marks with Lucide fallback, manager, then the "Meet `<name>`" screen; **More settings** opens the full `AgentForm` sheet), with CSS-only micro-animations gated on `prefers-reduced-motion` and gated on `ONBOARD_API_LEVEL` (6); sends `introduce: true` (`plan/05` §5) |
| `web/src/hosted/` | Only the hosted build (`--mode hosted`, flag `__ZEROHEAD_HOSTED__`): the relay socket and its framing, "Enter your pairing code" (a device paired with a code has no account), sign in, this device, computers, the connection-problem screen, the account calls. `web/src/api/problems.ts` maps every close code to a state. The one API client (`web/src/api/ws.ts`) connects either way. Output: `web/dist-hosted` |
| `connect/src/hosted-app.ts` | How the Connect worker serves `web/dist-hosted`: the headers and the policy of every response that carries the app (`plan/05` §9, "The hosted app") |
| `crates/runner/src/harness.rs`, `crates/server/src/harness.rs`, `crates/engine/src/harness.rs`, `crates/cli/src/harness.rs`, `web/src/pages/AgentToolsPage.tsx`, `web/src/lib/harness.ts` | Agent harnesses: finding, checking, installing and connecting the vendors' CLIs, the rule that only a connected one runs agents (the engine leaves the wake-up pending; `agents.run_now` says "Connect Claude Code first"), the `harness.*` methods, `zerohead harness`, and the Agent tools screen (`/settings/agent-tools`), Home's "is not connected" card and the notice on Run now and the agent form. Connect adds an entry to a harness's own settings only for Cursor (`plan/05` §5) |
| `crates/connectors/DESIGN.md` | Connectors: the design, the decisions made wiring them in, and every limit. `src/presets.json` is GitHub, Slack and Google Workspace as data. `tests/standin` is the stand-in MCP server the server's tests and the browser test use (`cargo run -p zerohead-connectors --example standin`) |
| `crates/runner/ADAPTER-NOTES.md` | Real CLI flags, documented formats, and adapter command lines (`claude_code`, `codex`, `opencode`, `cursor`, `pi`, `http`, `process`), and what a tool call's `summary` holds (the key argument the app says in words; it is also what the raw log shows for a known tool) |
| `crates/runner/tests/fixtures/` | Captured CLI output the stream parsers are tested against |
| `.cargo/config.toml` | Where and how the TypeScript types are generated |
| `.github/workflows/ci.yml` | CI on pull requests and `main`: fast checks only, on Linux, no tests: format, the lockfile, clippy (also with `embedded-web`), generated types, a lint of every workflow file (actionlint), the web app's typecheck and both builds, the design package's check, the Connect service's typecheck. Tests run locally before a pull request (the gate below) and on GitHub only by hand (`tests.yml`). Changes that only touch Markdown files or `site/` don't run it, except `DESIGN.md` |
| `.github/workflows/site.yml` | CI for the website: install, typecheck, static build (which also writes the Content-Security-Policy), link check and `sh -n` of `install.sh`. Runs for changes under `site/` (Markdown included), `design/` and the file itself |
| `.github/workflows/release.yml` | Publishes a release when a change of `version` in `Cargo.toml` reaches `main`: it tags that commit `v<version>` itself (`scripts/release-plan.sh`; a version tag pushed by hand does the same; never a pull request), builds the Linux release in one job (with the few-second check that the program runs and serves its web app; no tests), signs it in a `sign` job (environment `release`, the only job that holds the secret `RELEASE_SIGNING_KEY`, an Ed25519 private key in PEM; it runs only `scripts/release-sign.sh` and hands the `.signed` statement on as an artifact; `publish` needs it, so with no key nothing is published) and uploads it from another, the only one that holds the bucket's keys and one that runs no build or dependency code (`scripts/release-upload.sh`: nothing published is replaced, the installer is never moved back to an older version, and running a release again is safe), and writes the GitHub release with its notes. It does not deploy the website. Actions pinned to commits. Needs the secrets `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` and, in the `release` environment, `RELEASE_SIGNING_KEY` (top of the file; `plan/10` §3 says how the owner sets the key up). Not yet used by a real release |
| `.github/workflows/deploy-site.yml` | Deploys the website by itself on every push to `main` that changes `site/` or `design/`, and only then, and by its "Run workflow" button. Builds the site in a job with no secret, deploys it from another job (the only one with the Cloudflare token; it installs Wrangler alone, without install scripts), and checks that the live site serves that build (`site/scripts/live.sh`). Needs the secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` (set); the repository variable `SITE_REPO_URL` is the source's address once it is public. Actions pinned to commits |
| `.github/workflows/deploy-connect.yml` | Deploys Connect by itself on every push to `main` that changes `connect/`, `web/` or `design/`, and by its "Run workflow" button: builds the hosted app in a job with no secret, then applies new D1 migrations and deploys from another. Uses `CLOUDFLARE_API_TOKEN` (which also needs Account, D1, Edit) and `CLOUDFLARE_ACCOUNT_ID`. Actions pinned to commits |
| `.github/workflows/tests.yml` | Every test, only by hand (Actions, "Tests", "Run workflow"): `cargo test` on Windows, macOS and Linux, the web, Connect and website tests, the release scripts' tests and `install.sh` end to end. Nothing runs it by itself |
| `scripts/` | Developer scripts. `cross-lint.sh` lints the workspace for macOS and Windows from Linux; `release-linux.sh` builds the Linux release into a folder; `serves-web-app.sh` checks that a program serves the web app built into it, and the release script runs it before packing; `check-release-features.sh` checks the release program's features before it is built (`test-release-features.sh` tests it against real `cargo tree` output for the feature sets a release could have); `test-install.sh` runs `install.sh` against the release (and its `--uninstall`, which also removes `.zerohead.previous`, `.zerohead.new` and `.zerohead.download` beside the program and keeps `<data dir>/updates/`); `release-plan.sh` tells the release workflow whether the version in `Cargo.toml` is new, and tags it (`test-release-plan.sh` tests it against a throwaway repository); `release-sign.sh` writes a release's `.signed` statement with the key in `RELEASE_SIGNING_KEY`, the statement's format being in `plan/05` §2 (`test-release-sign.sh` makes a key when it runs and verifies the result with `openssl`); `release-upload.sh` uploads a release to the bucket by its rules, `.sha256`, `.signed`, the archive, `latest/` in that order (`test-release-upload.sh` tests them against a stand-in bucket in a folder) |

## Stack

Built so far: the Rust server (`crates/`, including company memory, connectors and the
`claude_code`, `codex`, `opencode`, `cursor`, `pi`, `http`, and `process` adapters), the
web app (`web/`, including the company memory, approvals, spending, notification and connector
screens), Connect's service, client and device library, wired into the server and CLI, and the
website with its docs (`site/`).

- **Server:** one Rust binary, built natively for Windows, macOS and Linux,
  running as a per-user background service. No WSL requirement. On Linux, `zerohead service install` makes it a
  `systemd --user` unit (`crates/runner/src/platform/service.rs`); macOS and Windows are not built yet. Release
  builds turn on the `embedded-web` feature, which puts `web/dist` inside the program; without it the server serves
  a folder as before. The Linux release is static (`x86_64-unknown-linux-musl`).
- **Web UI:** React 19 + Vite + Tailwind v4, served by the server and
  installable as a PWA. No desktop app for now. Colours and fonts come from `design/`
  (`DESIGN.md`): a dark theme (default) and a light one, picked in Settings (System, Dark,
  Light; kept in `localStorage` as `zerohead.theme` and applied as `data-theme` on `<html>`,
  before the first paint by `web/public/theme-boot.js`, a plain script file, and on a change
  by `web/src/lib/theme.ts`; a unit test keeps the two in step). The page tint follows
  `data-agents-state` on `<html>`, set by the shell from `useAgentsState` (quiet, working, needs,
  stopped; removed while no company is selected or before the first answers). Self-hosted font
  files: Figtree for text, IBM Plex Mono for code, Newsreader for Home's title (other screens'
  titles move to it as each is redrawn; Tasks, Team and Memory have). The shell, Home, Tasks, Team and Memory use `design/`'s radii and sizes through
  `shell.css` and `tasks.css`; the other screens (and a task's Details section) still use Tailwind's (`rounded-lg`, …) until they are redrawn.
  Home is the index route (`/`); pairing and unknown paths land there. Tasks (`/tasks`, one task at
  `/tasks/:id`) are drawn after the mockup too, with Newsreader titles; Team is the Agents screen
  (route `/agents`). Runs, Projects, Spending, Connectors, Activity, Approvals and Settings are
  under More.
- **Terminal UI:** `crates/tui` (`ratatui` 0.30 with `default-features = false, features = ["crossterm"]` + `crossterm` 0.29, MIT; `jiff` for the local offset only), launched with `zerohead tui`. Signs in to the local `/ws` by saving a paired device credential in `<data dir>/tui-device.json` (mode `0600` on Unix; a failed tighten on load refuses the credential; auto-paired through `instance.sqlite` + `POST /api/pair`). Uses `DESIGN.md`'s dark stone/water/light palette in true colour and 256-colour, with a plain `NO_COLOR` fallback. Milestones 1–8 ship the shell navigation, `First company` screen (no sidebar until a company exists), Home with explicit confirmation modals (`Approve`, `Acknowledge spend fault`) and forms (`Raise budget`, `Create task`), Tasks: filters, one `costs.by_task` when the computer is API level 3 or newer, one task with the same "What happened" sentences as the app, a comment box that names the agent it will wake, and a Details editor that sends one `tasks.update` on Save and keeps the assignee, project and parent by id, Runs: filters on the loaded newest 100, a live log merged by sequence and capped at 2,000 that follows the tail until the owner scrolls up, a raw-log toggle, and a Cancel confirmation that starts on Go back and only cancels a running run, Approvals: the existing two-step dialog with the once-only warning, and a decided list stored apart from Home's pending list (deciding on that page leaves it), Team: org tree with agent state lines, Agent detail (instructions with author/date, adapter settings showing `[set]` for `env`/`headers`, budget, recent runs), step-by-step New agent with `introduce: true` at API level ≥ 6 (or full form), edit settings/instructions (omitting unchanged settings and sending `{"set": true}` for kept secrets), Pause/Resume and Run now confirmations (blocked with the app's notice when the tool is not connected), and create task for agent, Projects: list, create and edit, and Memory: pages, Markdown view, inline editor (conflict choices Load new version / Keep editing / Save anyway), delete, search, changes with diff and Undo, and proposals with Approve and Reject, each destructive change confirmed and sent once per press, and an event only marks the open page stale (`r` reloads). Spending: Budgets, Costs and Usage (`b`/`o`/`u`), set and delete a budget (delete confirmed), the spend-fault banner with Acknowledge (confirmed), incidents, costs by agent and day for a UTC period, usage windows with Clear (confirmed), unpriced usage shown as tokens and never as `$0.00`. Connectors: presets, list, add (a preset or any MCP server, the credential typed into a masked field and gone once sent), Test, per-tool approval (turning it off is confirmed), grants and revoke (confirmed), the call log and remove (confirmed). Activity: the audit log, newest first, `L` loads more up to 500. One `connectors.list` per snapshot; a failure leaves the names empty and the company complete. `runs.mark_seen` runs when the owner opens that task or that failed run, and a failed run is unseen only at API level 2 or newer. Settings and Agent tools (M8): Paired devices (Revoke, confirmed), Remote access (refuse, allow, remove), Pair a device (account form; the code is drawn only while `connect.status` says that code waits, and dropped on leaving), Other computers (add by pairing code read apart and gone once sent, switch, rename, remove confirmed; hidden below API level 7 and at 0 remembered computers), Agent tools (`c` check once per tool found, `i` install after the command is shown, `o` connect, `p` path form, `d` disconnect confirmed; Home's "not connected" card opens it). A switch of computer closes the old socket, replaces the channels and builds a fresh `AppState` (`session.rs` holds that state and the steps, with tests); `Esc` on a computer with no company opens the switcher. A failed confirm ignores further Enter or Space until another key. Finished today and pause clocks use the device's local offset. `r` reconnects a closed socket (`plan/09-terminal-ui.md`).
- **Website:** Nuxt 4 + Nuxt UI + Nuxt Content in `site/`, generated as static files and hosted on
  Cloudflare Workers static assets. Colours, fonts and corners only from `design/`, bridged to Nuxt UI's
  `--ui-*` variables in `site/app/assets/css/main.css`; dark by default, light when the system asks (no
  switch). Icons from the installed Lucide set (`@iconify-json/lucide`), never the Iconify service. The built
  page loads nothing from another address, and `pnpm --dir site check` proves it. Every page, the 404 page
  included, is served with a Content-Security-Policy (`default-src 'self'`, no `'unsafe-inline'`, no
  `'unsafe-eval'`, no wildcard): `pnpm --dir site generate` runs `site/scripts/csp.mjs` after `nuxt generate`,
  which hashes every inline script and style element of the generated pages and writes the header into
  `.output/public/_headers` (a page with an inline event handler, `javascript:` address or style attribute
  fails the build). The one script from another address on the live site is Cloudflare's analytics beacon
  (`static.cloudflareinsights.com/beacon.min.js`), which the owner's zone setting adds and the owner decided
  on 2026-12-01 to keep; the policy allows that script and `connect-src 'self'` for its reports, and nothing
  else (`site/README.md`, "The Content-Security-Policy"). `nuxt dev` and `STUDIO=1` builds are not served
  with the header. The editor is Nuxt Studio, loaded only by `pnpm --dir site dev` (or a
  build with `STUDIO=1`); online editing is not set up (`site/README.md`). Two build-time settings:
  `NUXT_PUBLIC_SITE_URL` (default `https://zerohead.app`) and `NUXT_PUBLIC_REPO_URL` (empty, the default: the
  "not public yet" words of `site/content/source/private.yml`, a notice on every docs page, no GitHub links and
  no "Edit this page"; set: the public words, the links and a `git clone` line).
- **Connect service:** hosted accounts (Better Auth) and our own relay, in
  TypeScript, and pairing by code (a code a computer shows, entered on another device with no account;
  the device gets a credential for that one computer, `connect/PROTOCOL.md` §10). Each computer keeps one outbound WebSocket to the relay, and
  traffic is end-to-end encrypted. No Cloudflare Tunnels. Runs on Cloudflare
  Workers (D1 for accounts, Durable Objects for the relay).
- **Database:** SQLite everywhere: one file per company plus one for the
  install. The cloud runs one server per customer.
- **Company memory:** Markdown pages in a git repo per company.
- **Push notifications:** Web Push straight from the server (VAPID, `sad-web-push`, a
  maintained pure-Rust fork of `web-push`); the sender is a trait, so tests inject a fake and
  no test contacts a push service.
- **Agents:** Claude Code, Codex, OpenCode, Cursor (`cursor-agent`), Pi (CLIs), HTTP and process
  adapters. Cursor is driven through its own command-line agent, which the owner installs and
  signs in to; nothing of Cursor's is shipped, and there is no SDK sidecar. Its adapter adds one
  static `zerohead` entry (no secret) to the owner's `~/.cursor/mcp.json` and approves only that
  server before each run with `cursor-agent mcp enable zerohead` (never `--approve-mcps`); it
  refuses a run when a project's `.cursor/mcp.json` (the run's folder or above) defines a
  `zerohead` server or mentions `ZEROHEAD_` (`plan/05` §5, `crates/runner/ADAPTER-NOTES.md`). The
  runner's `test-guard` feature (on only when tests are built) refuses the real home's `.cursor`
  unless `ZEROHEAD_REAL_AGENTS=1`; a test that starts it with an endpoint still gives the run a
  temporary `HOME` and `USERPROFILE`. A CLI result line with no usage reports no usage, so the
  engine charges its estimate (never a made-up zero).
- **Connectors:** a generic MCP gateway (Streamable HTTP, static credentials sealed in the company database under `<data dir>/connector.key`) with GitHub, Slack and Google Workspace as presets. Slack and Google wait on OAuth sign-in, which does not exist yet. Agents see a connector's tools as `x_<slug>_<tool>`, only where the owner granted them; a tool can need the owner's approval per call (`external_action` approvals, one call each; the agent runs an approved call by its ID with the tool `approval_run`, since every run starts a fresh session).
- **API types:** Rust types are the source of truth; the web app's TypeScript
  types are generated from them with ts-rs.
- **Domain:** `zerohead.app` is the website (the owner also holds `zerohead.dev`, which serves nothing yet).
- **Still open:** paid tiers, and the Connect service's address. See `plan/03`.

## Commands

Needs stable Rust 1.89 or newer. Run from the repo root.

| Do | Command |
|---|---|
| Build | `cargo build --workspace` |
| Test | `cargo test --workspace` (one crate: `cargo test -p zerohead-server`) |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Lint for macOS and Windows, from Linux | `scripts/cross-lint.sh` (once: `rustup target add aarch64-apple-darwin x86_64-pc-windows-msvc`). Run it before pushing; it catches code that is only used on one system |
| Format | `cargo fmt --all` (CI runs `cargo fmt --all --check`) |
| Regenerate TypeScript types | `cargo test -p zerohead-core`, then commit `web/src/api/generated/` |
| Run the server | `cargo run -p zerohead -- serve` (settings: `plan/05` §2). If an installed zerohead runs, add `--port` and `--home` |
| Pair a device | `cargo run -p zerohead -- pair` (writes a pairing code to the data directory: if an installed zerohead has data, add `--home <temporary folder>`) |
| Terminal UI | `cargo run -p zerohead -- tui` (connects to the local server at `--bind`/`--port` using `--home`; auto-pairs into `<data dir>/tui-device.json`) |
| Is it running? | `cargo run -p zerohead -- status --home <folder>` (and `--port`; without `--home` it looks at the owner's real data directory). `status`, `connect status` and `harness status` only look: they open `instance.sqlite` read-only (`Store::open_read_only`), never migrate or make anything (SQLite may leave its own empty `-shm` and `-wal` beside a database in WAL mode), and say in words when its schema is older or newer than this program's. **Every other command that opens a data directory migrates it** (`Store::open`: `serve`, `pair`, `tui`, `connect refuse/allow`, `harness install/connect/disconnect`, `service install`, `update --mode/--check/update`), and a migrated database is refused by an older installed zerohead ("written by a newer zerohead"), so give a source build `--home <temporary folder>` |
| Update the program | `cargo run -p zerohead -- update --check`, `update`, `update --mode off\|notify\|auto` (`plan/10`, milestone 3): work on the data directory and the program's own file, no server. Every form needs the `updater` feature (`--features updater`), which only `scripts/release-linux.sh` turns on; a build from source says "This zerohead was built from source. Update it with git pull and cargo build." and changes nothing. **Never run a real `zerohead update` outside a temporary folder** (the owner's own program is `~/.local/bin/zerohead`): its tests run on a copy of a stand-in program in a temporary folder, with a stand-in download server and a key made at run time (`crates/cli/src/update.rs`, reusing `crates/update/tests/common`), and answer the service's state themselves instead of running `systemctl`. The code is always compiled; the `updater` feature only lets the program use it, and `zerohead-update`'s `test-support` is a dev-dependency only (`scripts/release-linux.sh` checks, through `scripts/check-release-features.sh`, that the release program has no `test-support`, and that it has the updater; `scripts/test-release-features.sh` tests that check against real `cargo tree` output). `update_state` in `instance.sqlite` holds the mode and the last check |
| Agent tools | `cargo run -p zerohead -- harness status --home <folder>` (also `install <name>`, `connect <name> [--path <file>]`, `disconnect <name>`): works on the data directory, no server needed. Tests and e2e connect the stand-in program this way; no test may run a real harness or installer or find one on the real `PATH` (`HarnessOptions::search`, the e2e server's own `PATH`) |
| Link to Connect | `cargo run -p zerohead -- connect --home <folder>` (zerohead Connect by default; `--url <https service>` or `ZEROHEAD_CONNECT_URL` for another, such as a local one; `--relink` to replace a link); `connect status`, `connect refuse <id>`, `connect allow <id>`, `disconnect`. Plain http only for a loopback address |
| Connect service check & test | `pnpm --dir connect install --frozen-lockfile`, then `pnpm --dir connect typecheck && pnpm --dir connect test` |
| Connect end-to-end run | `pnpm --dir connect interop` (local only, ~10 minutes): the real service in local workerd, the link example, the device library, a stage that drives the real `zerohead serve`, and a browser stage (`connect/scripts/interop-browser.ts`) in which Playwright's Chromium drives the hosted app at 360×740 and 1280×800, and a pairing stage (`connect/scripts/interop-pairing.ts`: Pair a device on the computer, a code, a second browser that enters it with no sign-in, the computer saying it is paired; also `pnpm --dir connect exec tsx scripts/interop-pairing.ts` alone). Needs `pnpm --dir web install` and Playwright's Chromium (`pnpm --dir web exec playwright install chromium`); builds the hosted app itself. Screenshots go to `connect/interop-screenshots/` (and `ZEROHEAD_E2E_SCREENSHOT_COPY_DIR` if set). Not part of CI. Deploys nothing |
| Run the hosted app locally | `pnpm --dir web build:hosted`, then `pnpm --dir connect db:migrate:local` and `pnpm --dir connect dev` (needs `connect/.dev.vars`, see `connect/README.md`): the service and the app at `http://127.0.0.1:8787`. Link a computer with `cargo run -p zerohead -- connect --url http://127.0.0.1:8787`. The app is only served from the service's own address |
| Web dev server | `pnpm --dir web dev` (proxies `/ws` and `/api` to the server) |
| Web check & test | `pnpm --dir web typecheck && pnpm --dir web test` |
| Design check | `pnpm --dir design check` (no install needed): every colour, corner and spacing value of `DESIGN.md` against `design/tokens.css`, the old names' targets, and contrast in both themes and all four agents' states; it prints the lowest ratios (`DESIGN.md`'s "Measured contrast"). Change both files together |
| Web build | `pnpm --dir web build` (outputs `web/dist`); `pnpm --dir web build:hosted` builds the hosted app (outputs `web/dist-hosted`, which the Connect worker serves) |
| Website: develop | `pnpm --dir site install --frozen-lockfile`, then `pnpm --dir site dev` (http://localhost:3000; Nuxt Studio's **Edit this page** writes to `site/content/`) |
| Website: check | `pnpm --dir site typecheck`, then `pnpm --dir site generate` (also writes `_headers`, the Content-Security-Policy) `&& pnpm --dir site links` (every internal link of the build) |
| Website: preview | `pnpm --dir site preview` after `generate` (wrangler dev, local only; serves the headers too) |
| Website: browser checks | `pnpm --dir site check [screenshot folder]` after `generate` (Playwright's Chromium, against the build served by `wrangler dev --local` with its headers): no request to another address, no console error, no Content-Security-Policy violation, the header on every page, tokens only, keyboard, search, 404, 360 px. Not part of CI |
| Linux release (uploads nothing) | `scripts/release-linux.sh <folder>`: the web app, a check of the features (`scripts/check-release-features.sh`, on `cargo tree --edges normal,build`: `updater` on, `zerohead-update`'s `test-support` off), then `cargo build --release -p zerohead --features embedded-web,updater --target x86_64-unknown-linux-musl`, checked (static, runs, serves the web app: `scripts/serves-web-app.sh <program>`), and packed as in the bucket. Needs `rustup target add x86_64-unknown-linux-musl` and `musl-gcc` (`musl-tools`) or `CC_x86_64_unknown_linux_musl` |
| Make a release | Only when the owner asks. In a pull request of its own: change `version` in `Cargo.toml`, run `cargo update --workspace` (it brings `Cargo.lock` in step; CI fails without it), commit both. Merging it publishes: the release workflow tags, builds, uploads and writes the GitHub release; if the pull request also changed `site/`, the website deploys by itself |
| Install test | `scripts/test-install.sh <folder>`, or `--program target/debug/zerohead` (packs that program itself): `install.sh` end to end in a temporary home, a free port and a test unit in runtime mode; cleans up and checks it did. About a minute. Never point it at your own install |
| Website: unit tests | `pnpm --dir site test` (no browser; `check` runs it too): the download Worker and the Content-Security-Policy script |
| Web browser test | `pnpm --dir web e2e` (Playwright). Not part of CI. Build first: `pnpm --dir web build` and `cargo build -p zerohead -p zerohead-fake-agent` (the specs only build the binaries when they are missing, so a stale server would be used). `connectors.spec.ts` starts the stand-in MCP server (builds the `standin` example); `home.spec.ts` walks Home through its four states with the fake agent and saves the screenshots; `tasks.spec.ts` seeds a company through the protocol (`rpc` in `e2e/helpers.ts`: four agents, each the fake agent in a different scenario set by the agent's own `env`) and walks Tasks and one task (running, waiting on an approval, finished, failed) in both themes. Open screens with `openSection` (`e2e/helpers.ts`): Home, Tasks, Team and Memory are links, the rest are under More |
| Real-agent smoke | `ZEROHEAD_REAL_AGENTS=1 cargo test -p zerohead-server --test real_agents -- --ignored --nocapture real_claude` (and `real_codex`, `real_cursor`; the last adds the `zerohead` entry to the real `~/.cursor/mcp.json`). Ignored unless that variable is set. Each run spends the subscription. Never run these in CI, and never run them unless the owner asks |

- The end-to-end gate is `crates/server/tests/e2e.rs`. Every change must keep it green.
- Connect tests in Rust use `zerohead_link::testing` (feature `test-support`): a stand-in service on
  loopback that issues real access passes. Nothing contacts a real service.
- **Deploying:** the **Connect service** (`connect/` and the hosted app from `web/`) deploys by itself when a change
  under `connect/`, `web/` or `design/` reaches `main` (`.github/workflows/deploy-connect.yml`, which also applies new
  D1 migrations), and by that workflow's button; its keys are Cloudflare secrets, kept across deploys. The **website** (`site/` only)
  deploys by itself when a change under `site/` or `design/` reaches `main` (`.github/workflows/deploy-site.yml`,
  the owner's decision of 2026-12-01: deploy only what changed), and by that workflow's button. A merged site
  change therefore goes live at once. An agent may also deploy it from its session when the owner asks for that
  deploy. The agent uses the access the owner has set up and never runs `wrangler login`. Deploy with
  `NUXT_PUBLIC_REPO_URL` set only when that repository is public. `site/wrangler.jsonc` may name the site's own
  domain once the owner has named it; it never holds an account id or a secret. The agent changes nothing else
  in the owner's Cloudflare account.
- **Tests run locally, not in CI** (the owner's decision of 2026-12-01: CI took up to 15 minutes a pull request).
  Before opening a pull request, run the tests that cover the change (`cargo test --workspace`, `pnpm --dir web
  test`, the browser tests for screens, `scripts/cross-lint.sh` for code used on one system only). CI checks only
  that everything formats, lints, type-checks and builds. `tests.yml` runs every test on GitHub when asked.
- **Releases:** only `.github/workflows/release.yml` uploads to the R2 bucket `zerohead-downloads`. **A change of
  `version` in `Cargo.toml` that reaches `main` publishes a release**, so change it only in a release pull request
  the owner asked for, and never as part of other work. An agent never writes to the bucket (`wrangler r2 object
  put` only with `--local`) and never pushes a version tag unless the owner asks.
- Agents never create, change, start or stop the owner's own `zerohead` service, never write to the real
  `~/.local/bin` or `~/.config/systemd`, and never use port 4747 in tests: `scripts/test-install.sh` shows how.
- Colours in `site/` come only from the tokens, as in `web/`; `pnpm --dir site check` fails on any other
  colour on screen. Words on the site say only what the code backs (`PRODUCT.md`, "Evidence on Hand").
- Tests use `zerohead-fake-agent` (`crates/fake-agent`), found through
  `zerohead_fake_agent::binary_path()`. The real-agent smokes above are the only
  exception, and only when the owner asks.
- The hosted app runs under a Content-Security-Policy with no inline script or style, no `eval`, no `data:` image and nothing from another address (`connect/src/hosted-app.ts`). Keep every change to `web/` inside it: styles in the stylesheet, no `<style>` injected at run time, no font or script from a CDN. `pnpm --dir connect interop` fails on a violation. In the hosted build, nothing about the computer may be asked over plain HTTP (`/api/health`, `/api/pair`): it all goes through the channel.
- **Pairing codes and passwords:** the owner's password reaches the server in one request (`connect.account`), is read apart from the other fields, sent once to the one service the server is set to offer (`ZEROHEAD_CONNECT_URL`, default `https://connect.zerohead.app`) and never stored, logged or returned. A pairing code is in the answer of `connect.pair_start` and nowhere else (not in `connect.status`, the events, the database or a log). The code passed to `remotes.add_by_code` is read apart from the other fields and is never stored, logged, or returned. A device credential (`zhd_...`) is for one device of one computer; it must never be accepted by an account route or a computer route, and the service never returns it in a body to a browser (an `HttpOnly` cookie carries it). Remembered computers live in `<data dir>/connect-remotes.json` (mode `0o600`). That file holds each remote's device credential and key. A client sees only `RemoteComputer`. Tests that touch these build their made-up values at run time.
- Agent names and task titles also appear in the sidebar (and the phone's strip): in tests, look for a screen's own links and lists inside `main`. A failed run is marked seen (`runs.mark_seen`) only when the owner opens it or its task (the app's `useMarkFailedRunsSeen`, and the terminal when that task or that run is opened); nothing else may call it. The server's `API_LEVEL` is 7 (2: the seen mark and `runs.list {unseen_failed}`; 3: `costs.by_task`; 4: `harness.*`; 5: pairing by code from the app, `connect.account` / `pair_start` / `pair_cancel` / `remove_device`, `pairing` in `connect.status`; 6: agent onboarding with `introduce` on `agents.create`, `instructions_author`/`instructions_updated_at` on `Agent`, and `set_my_instructions`; 7: remembered computers, `remotes.list` / `add_by_code` / `rename` / `remove`, `remotes.changed`, and `remote_id` on `auth.login`, which binds that `/ws` to the remembered computer and proxies it); the app counts failed runs as "needs you", and marks them seen, only on a computer of level 2 or more (`SEEN_MARK_API_LEVEL` in `web/src/api/serverInfo.ts`), shows a task's cost only at level 3 or more (`TASK_COSTS_API_LEVEL`), the Agent tools screen and "not connected" notices only at level 4 (`HARNESS_API_LEVEL`), Pair a device and Remove only at level 5 (`PAIR_API_LEVEL`), the step-by-step New agent dialog only at level 6 (`ONBOARD_API_LEVEL`; an older computer keeps the sheet), and calls `remotes.*` or sends `remote_id` only at level 7 (`REMOTES_API_LEVEL`; `ComputerSwitcher` and Settings → Other computers are hidden below level 7, and the switcher is also hidden at 0 remembered computers); the list asks `costs.by_task` once, never per row. Raise `API_LEVEL` with anything new an app may rely on.
- Colours in `web/src` come only from the tokens (`var(--…)`), never a hex value or a Tailwind colour such as `text-white`. Amber (`--warning`, `--light`) is only for what needs the owner (pending approvals, proposals to review, holds, a spend fault); water (`--water`) only for what is running, never as text; failures and successes are plain text with an icon or word.
- Changing a type in `crates/core` changes the generated TypeScript. CI fails if
  the committed files are stale.

## Rules

- **Clean room:** write zerohead's own code from the specs. Don't copy the
  reference system's source files. The specs describe behaviour, not code to paste.
- **Naming:** the product is `zerohead`. The reference system's name appears
  nowhere in this repository: not in code, identifiers, headers or environment
  variables, and not in documents. Use zerohead equivalents in code, and write
  "the reference system" in documents.
- **License:** MIT (`LICENSE`). The GitHub repo is private for now but is
  meant to be cloned and forked later, so don't commit secrets, personal data,
  or anything that can't be released under MIT.
- **Spending safety:** a bug must never make agents run in a loop, because each run
  spends the owner's subscription. When a budget or usage check cannot be made, the
  run does not start. Nothing that only reports (incidents, events, pushes, decision
  pages) may wake an agent; only an approval decision does, once. Unpriced usage
  (`cost_e7` null) is never $0 and never counts toward a dollar budget. Runs still
  going keep their reservation, a run that ends with no usage report is charged an
  estimate, and spend that cannot be recorded stops that company until the owner
  acknowledges it (`plan/05` §7).
- **Secrets stay on the server:** an agent's `env` and `headers` values are never sent to any client (answers, events, activity log, errors, run log); a client sees `{"set": true}` and sends it back to keep a value. Rules are in `plan/05` §5 ("Agent settings and secrets"); the settings of each adapter are listed in `engine::agent_config` and mirrored in `web/src/lib/agentSettings.ts`. Keep both in step with the adapters in `crates/runner`.
- **Cross-platform from day one:** CI runs on Windows, macOS and Linux. Keep
  OS-specific code in the runner's platform module (see `plan/03`).
- **Git workflow:** every change, docs included, goes on its own branch with a
  pull request for the owner to review and merge. Never push to `main`.
- Never commit `.env` files or credentials.
