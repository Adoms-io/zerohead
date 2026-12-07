# zerohead

zerohead is an open-source control plane for running a company of AI agents on your own computer.

Agents work as employees in an org tree. Each one has a role, a manager and instructions. They pick up tasks, work in short runs that always end, write what they learn into a shared company memory, and stay inside the budgets and approvals you set. You watch and steer from a web app, on your computer or from your phone.

> **Status: early.** The first build is merged and passes its tests on Linux, Windows and macOS. Most of it has so far run only against test agents on one machine. Read [What is and isn't verified](#what-is-and-isnt-verified) before you rely on it.

## What it does

- **Agents as employees.** A company has an org tree of agents. You give an agent a task; an agent can also create tasks for itself and for the agents that report to it.
- **Runs that always end.** The server starts an agent for one run at a time, shows its log live, and stops it at a time limit. Nothing retries by itself, and a finished run never wakes its own agent.
- **Company memory.** Markdown pages in a git repository for each company. Agents read and write them through tools. Every change is a commit you can undo, and the changes of an agent you trust less wait for your approval.
- **Budgets and approvals.** Monthly dollar budgets and subscription usage windows hold agents when they are reached. Agents ask for approval before risky steps, you decide in the app, and the app can notify your phone.
- **Connectors.** Agents can use the tools of outside MCP servers, such as GitHub, but only the ones you grant. A tool can need your approval for every call, and every call leaves a record.
- **Remote access.** zerohead Connect lets you reach your computer from a phone through a relay that cannot read your traffic. A device can pair with a short code your computer shows, with no account on that device. It runs at `https://connect.zerohead.app`, where anyone can sign up. It is early: see below.
- **Your computer, your data.** One Rust server with a web app. Everything lives in SQLite files and git repositories in your data folder.

## Agents it can drive

| Agent | How | Run with the real tool? |
|---|---|---|
| Claude Code | its command-line tool, with your sign-in | Two real runs |
| Codex | its command-line tool, with your sign-in | Not yet |
| OpenCode | its command-line tool | Not yet |
| Cursor | its command-line tool, with your sign-in | Not yet |
| Pi | its command-line tool, with API keys | Not yet |
| Any script or program | started as a process; the prompt arrives on its input | Test agent only |
| Any HTTP service | called at an address you give | Test server only |

## Install

On Linux with an x86_64 processor:

```sh
curl -fsSL https://zerohead.app/install.sh | sh
```

It installs the `zerohead` program for your user in `~/.local/bin`, starts it in the background as your own service (`systemd --user`), and prints the address, `http://localhost:4747`, and a link to pair your browser. Open the link, then create a company, add an agent, create a task and assign it to the agent. Run the command again to update, or let it update itself (below); add `-s -- --uninstall` after `sh` to remove it (your data is kept). macOS and Windows are coming.

**First release: 0.1.0, on 2026-12-01.** The release workflow built it and uploaded it, and the download was checked from outside: the checksum matches, and the program is static and serves the web app. The install script has run end to end in tests, on one machine (Ubuntu under WSL 2) and on GitHub's runner, against a local copy of the release. The command above, and its uninstall, have also run for real against the live site on that machine, in a temporary home with a test service. A clean machine, other distributions, ARM and machines without `systemd` are untried.

**Updating itself.** A zerohead built with the updater (every release after 0.1.4) asks `zerohead.app` once a day for a newer release, checks that it is signed by zerohead, and installs it between runs: no run is cut short, new runs wait, and the old version comes back if the new one does not start. The check is a plain GET of the release file (and of its signed statement when a newer version is listed) and sends nothing about you. `zerohead update --mode notify` makes it tell you instead and `--mode off` stops the daily check (also Settings → Updates); `zerohead update` updates now. 0.1.4 and older have no updater, so run the install command once more to get it; from then on it updates itself.

You also need git, which company memory uses, and at least one agent's command-line tool, installed and signed in. Claude Code is the best-tested. The docs: [Install](https://zerohead.app/docs/get-started/install).

## How it guards your money

Every run spends your subscription or your API budget, so these rules hold everywhere in the code:

- A bug must never make agents run in a loop. Nothing retries a failed run by itself.
- When a budget or usage check cannot be made, the run does not start.
- Reports, events and notifications never wake an agent. Only your decision on an approval does, once.
- Usage with an unknown price is never counted as free.
- Spend that cannot be recorded stops that company until you acknowledge it.

## What is and isn't verified

- **Tests:** the Rust tests run on Linux, Windows and macOS in a GitHub workflow started by hand (`tests.yml`); CI on each pull request checks formatting, lints, types and builds. The web app and the Connect service have their own tests. A browser test drives the app at phone and desktop sizes.
- **Real agents:** Claude Code has had two real runs, the second on 2026-12-01. Codex, OpenCode, Cursor and Pi have not yet finished a real task.
- **Connectors:** nothing has contacted GitHub or any other real outside service.
- **Connect:** deployed at `https://connect.zerohead.app` since 2026-12-01. It has not run on a real phone, and its encryption has not had a security review by a person.
- **Updating:** every part has run against stand-ins on one machine: the signed statement and its check, the daily check, the hold that keeps runs from being cut, the swap through a test `systemd --user` unit, the rollback of a broken release, and the app and the terminal's screens. 0.2.0, the first release with the updater, is published and signed (its signature verifies with the release key), but no real release has updated a real computer yet: that happens with the release after 0.2.0.
- **Install:** releases are published at `zerohead.app` since 0.1.0 (2026-12-01); the latest is 0.2.0 (2026-12-07). The installer has run end to end on one machine (Ubuntu under WSL 2), in tests against a local release and for real against the live site. It has not run on a clean machine, other distributions, ARM, or a machine without systemd.

The full account, with every decision made during the build and the questions still open, is in [`plan/06-build-log.md`](plan/06-build-log.md).

## What is in this repository

| Path | Contents |
|---|---|
| `crates/` | The Rust server: the API, the scheduler, the agent adapters, company memory, connectors, the Connect client, and the `zerohead` command |
| `web/` | The web app (React) |
| `design/` | The design tokens and fonts the web app and the website share |
| `site/` | The website and its docs (Nuxt, static files, and the Worker that serves downloads), at https://zerohead.app. See [`site/README.md`](site/README.md) |
| `connect/` | The hosted Connect service (TypeScript, for Cloudflare Workers) and the library a browser uses to reach a computer |
| `plan/` | How zerohead is designed and built. Start with [`plan/04-first-build.md`](plan/04-first-build.md) and [`plan/05-technical-design.md`](plan/05-technical-design.md) |
| `docs/` | Background specifications written before the build |
| `scripts/` | Developer scripts |

## Development

To work on zerohead itself, build it from source. You need [Rust](https://rustup.rs) (the toolchain version the project pins installs itself), Node 24 and [pnpm](https://pnpm.io), and git.

```sh
pnpm --dir web install
pnpm --dir web build
cargo run -p zerohead -- serve
```

The server prints its address and, on its first start, a pairing link. If an installed zerohead is running, give this one another `--port` and `--home`. `cargo run -p zerohead -- pair` prints a new pairing link. Settings are environment variables: `ZEROHEAD_HOME` (the data folder), `ZEROHEAD_BIND` and `ZEROHEAD_PORT`; the full list is in [`plan/05-technical-design.md`](plan/05-technical-design.md).

Run these from the repository root.

| Do | Command |
|---|---|
| Test the server | `cargo test --workspace` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Lint for macOS and Windows, from Linux | `scripts/cross-lint.sh` |
| Format | `cargo fmt --all` |
| Check and test the web app | `pnpm --dir web typecheck && pnpm --dir web test` |
| Web app with live reload | `pnpm --dir web dev` |
| Check and test the Connect service | `pnpm --dir connect install`, then `pnpm --dir connect typecheck && pnpm --dir connect test` |
| Run Connect end to end on one machine | `pnpm --dir connect interop` |
| Build a Linux release (uploads nothing) | `scripts/release-linux.sh <folder>` |
| Test the installer against that release | `scripts/test-install.sh <folder>` |

Tests never start a real agent. They use a test agent that ships in `crates/fake-agent`.

[`AGENTS.md`](AGENTS.md) has every command, the layout in detail, and the rules the code follows. Every change goes on its own branch with a pull request.

## License

MIT. See [`LICENSE`](LICENSE).
