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
- **Remote access.** zerohead Connect lets you reach your computer from a phone through a relay that cannot read your traffic. It is built and tested on one machine, and not deployed anywhere yet.
- **Your computer, your data.** One Rust server with a web app. Everything lives in SQLite files and git repositories in your data folder.

## Agents it can drive

| Agent | How | Run with the real tool? |
|---|---|---|
| Claude Code | its command-line tool, with your sign-in | One real run |
| Codex | its command-line tool, with your sign-in | Not yet |
| OpenCode | its command-line tool | Not yet |
| Pi | its command-line tool, with API keys | Not yet |
| Any script or program | started as a process; the prompt arrives on its input | Test agent only |
| Any HTTP service | called at an address you give | Test server only |

## Quick start

You need:

- [Rust](https://rustup.rs). The toolchain version the project pins installs itself.
- Node 24 and [pnpm](https://pnpm.io), to build the web app.
- git, which company memory uses.
- At least one agent's command-line tool, installed and signed in. Claude Code is the best-tested.

```sh
pnpm --dir web install
pnpm --dir web build
cargo run -p zerohead -- serve
```

The server prints its address, `http://127.0.0.1:4747` by default. On its first start it also prints a pairing link. Open that link in your browser to pair it. Then create a company, add an agent, create a task and assign it to the agent.

To pair another browser later:

```sh
cargo run -p zerohead -- pair
```

Settings are environment variables: `ZEROHEAD_HOME` (the data folder), `ZEROHEAD_BIND` and `ZEROHEAD_PORT`. The full list is in [`plan/05-technical-design.md`](plan/05-technical-design.md).

## How it guards your money

Every run spends your subscription or your API budget, so these rules hold everywhere in the code:

- A bug must never make agents run in a loop. Nothing retries a failed run by itself.
- When a budget or usage check cannot be made, the run does not start.
- Reports, events and notifications never wake an agent. Only your decision on an approval does, once.
- Usage with an unknown price is never counted as free.
- Spend that cannot be recorded stops that company until you acknowledge it.

## What is and isn't verified

- **Tests:** the Rust tests run on Linux, Windows and macOS in CI. The web app and the Connect service have their own tests. A browser test drives the app at phone and desktop sizes.
- **Real agents:** Claude Code has had one real run. Codex, OpenCode and Pi have not yet run for real.
- **Connectors:** nothing has contacted GitHub or any other real outside service.
- **Connect:** nothing is deployed. It has not run on a real phone, and its encryption has not had a security review by a person. Do not rely on it before it has one.
- **No installer yet.** You build from source.

The full account, with every decision made during the build and the questions still open, is in [`plan/06-build-log.md`](plan/06-build-log.md).

## What is in this repository

| Path | Contents |
|---|---|
| `crates/` | The Rust server: the API, the scheduler, the agent adapters, company memory, connectors, the Connect client, and the `zerohead` command |
| `web/` | The web app (React) |
| `design/` | The design tokens and fonts the web app and the website share |
| `site/` | The website and its docs (Nuxt, static files; not deployed yet). See [`site/README.md`](site/README.md) |
| `connect/` | The hosted Connect service (TypeScript, for Cloudflare Workers) and the library a browser uses to reach a computer |
| `plan/` | How zerohead is designed and built. Start with [`plan/04-first-build.md`](plan/04-first-build.md) and [`plan/05-technical-design.md`](plan/05-technical-design.md) |
| `docs/` | Background specifications written before the build |
| `scripts/` | Developer scripts |

## Development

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

Tests never start a real agent. They use a test agent that ships in `crates/fake-agent`.

[`AGENTS.md`](AGENTS.md) has every command, the layout in detail, and the rules the code follows. Every change goes on its own branch with a pull request.

## License

MIT. See [`LICENSE`](LICENSE).
