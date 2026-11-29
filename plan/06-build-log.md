# 06 — Build Log

Status of the first build, the decisions made while building it, and what has and hasn't been verified. Updated at every layer boundary. Last updated 2026-11-30, with connectors.

## Status by layer

Each layer is a branch with its own pull request, stacked on the one above it in this table. Review and merge them from the top of the table down. Nothing is merged; every pull request waits for the owner.

| Layer | Branch | Pull request | State | How it was checked |
|---|---|---|---|---|
| Plans | `docs/first-build-plan` | #2 | Open | Docs only |
| Foundation | `build/01-foundation` | #3 | Open. CI green on Linux, Windows and macOS | Two independent reviews, a fix round, and a re-review that approved it |
| Core loop | `build/02-core-loop` | #4 | Open. CI green on Linux, Windows and macOS | Adapters and web app each reviewed twice, with two fix rounds each. One real Claude Code run. The web app driven in a real headless browser at phone and desktop sizes |
| Company memory | `build/03-memory` | #5 | Open. CI green on Linux, Windows and macOS | Storage reviewed and fixed over three rounds. Server wiring reviewed and fixed. Screens reviewed and fixed over two rounds. Then a final review of the whole layer and one last fix round. Screens driven in a real headless browser at phone and desktop sizes |
| Budgets and approvals | `build/04-budgets-approvals` | #6 | Open. CI green on Linux, Windows and macOS | Server reviewed, fixed and re-checked. Screens reviewed and fixed. One round then finished both sides together, followed by a last re-check. Screens driven in a real headless browser at phone and desktop sizes |
| More agents | `build/05-agents` | #7 | Open. CI green on Linux, Windows and macOS. Script, HTTP, OpenCode and Pi adapters, and settings for every kind of agent in the app | Adapters reviewed and fixed over two rounds. Agent settings reviewed, fixed and re-checked. Screens driven in a real headless browser at phone and desktop sizes. The Cursor sidecar is reviewed and approved, but stays on its own branch until question 3 is answered |
| Connectors | `build/06-connectors` | #8 | Open. The gateway to outside MCP servers (`crates/connectors`), wired into the server, the agents' tools, the approval flow and the app. GitHub works as a preset; Slack and Google Workspace are defined and wait for OAuth sign-in | Gateway reviewed, fixed and approved. Wiring reviewed, fixed and re-checked. Screens driven in a real headless browser at phone and desktop sizes. Nothing contacted a real service |
| zerohead Connect | `build/07-connect` | — | Built, not integrated: the hosted service (`connect/`), the computer's client (`crates/link`), the device library (`connect/device/`) and the server's side (`zerohead connect`, sessions through the relay). A one-command run of all of them on one machine passes. The hosted app is being built | Each part reviewed. The end-to-end run reviewed, fixed and approved. The server's side reviewed and fixed; the fixes are being re-checked. Never deployed |

How the work was done: each piece was written by one AI model and reviewed by a different one (Claude, GPT, Grok and Gemini were used; the later layers were built and reviewed by different Claude models), with the findings sent back for fixing and then re-checked. A piece got at most two fix rounds; after that the orchestrating agent checked the result itself instead of ordering a third review.

## What works in the core loop

Run `cargo run -p zerohead -- serve`, pair a browser with `cargo run -p zerohead -- pair`, and then in the web app: create a company, add an agent (Claude Code or Codex), create a task and assign it. The server starts the agent, shows its run log live, and the agent comments on the task and closes it through zerohead's tools. Commands are in `AGENTS.md`.

## Decisions made during the build

Made by the orchestrating agent while the owner was away (from the night of 2026-11-28 on). Each can be reversed; the cost of reversing is noted where it isn't trivial.

| # | Decision | Why | Cost to reverse |
|---|---|---|---|
| 1 | Nothing is merged and `main` is untouched. All work is a stack of pull requests on top of #2. | `AGENTS.md` says the owner reviews and merges. | None |
| 2 | Agents reach zerohead through an MCP tool endpoint (`/mcp`) with a per-run token. | Claude Code, Codex, OpenCode and Pi all speak MCP, so one interface serves every agent. | Medium: the tools would need another transport |
| 3 | SQLite through `rusqlite` with SQLite compiled in. | Nothing to install on any OS, and full-text search is built in. | Low |
| 4 | Company memory calls the `git` command instead of linking a git library. | zerohead already needs git for coding work, and it avoids a C library on Windows. | Low |
| 5 | Runaway protection defaults: no automatic retry of failed runs, at most 12 runs per agent per hour, runs killed after 30 minutes, a finished run never wakes its own agent. | A scheduling bug must never burn a subscription overnight. | None: they are settings |
| 6 | Tests never run a real agent CLI. They use a fake agent that speaks the Claude Code and Codex output formats. | Same reason, and tests must work offline. | None |
| 7 | Connect's end-to-end encryption uses HPKE (RFC 9180) with P-256, HKDF-SHA256 and AES-256-GCM, in its authenticated mode: the device's registered key is the sender key, so a session also proves which device is talking. | A standard construction with libraries in both Rust and the browser, instead of a hand-written handshake. | Medium. **Not security reviewed.** |
| 8 | Default port 4747, loopback only; data in the platform data directory or `ZEROHEAD_HOME`. | Needed a default. | None |
| 9 | Each layer is pushed once, when it is integrated. | CI runs on Windows, macOS and Linux, and hosted Windows and macOS minutes are billed at a multiple on private repos. | None |
| 10 | An agent that reaches its hourly run limit waits for the hour to pass. It is not paused. | A paused agent would stay stopped until the owner noticed. | None |
| 11 | A comment on a finished or cancelled task wakes nobody. | Otherwise two agents thanking each other could keep each other running. | Low |
| 12 | A heartbeat interval is counted from when it is switched on, so switching it on never starts a run at once. | Turning a setting on should not spend money immediately. | Low |
| 13 | The server answers only requests whose `Host` and `Origin` it expects (loopback by default, more through `ZEROHEAD_ALLOWED_HOSTS`). | Without it, a web page open in the owner's browser could reach the local server. | None: it is a setting |
| 14 | Agent processes left behind by a server crash are killed at the next start, matched by process id and start time. | A leftover agent keeps spending. The start time stops zerohead killing an unrelated process that reused the id. | Low |
| 15 | Local agents run without permission prompts: Claude Code with `bypassPermissions`, Codex with its `workspace-write` sandbox. | An unattended agent cannot answer a prompt; it would hang until the timeout. | Low: it is a per-agent setting. See question 1 |
| 16 | Claude Code agents load only the project's and the folder's settings, not the owner's personal ones. An agent can opt in with `inherit_user_settings`. | In the real run, the owner's personal plugins and hooks loaded into the agent's session: more cost per run, and behaviour that differs from machine to machine. | Low. See question 2 |
| 17 | Agent settings have no free-form list of extra command-line arguments. | A list of forbidden flags can never be complete, and one wrong flag removes the sandbox. Specific settings are added as they are needed. | Low |
| 18 | The per-run token is handed to the agent in a private temporary file, never on the command line, and is removed from stored run logs. | Command lines are visible to other processes on the machine. | Low |
| 19 | Captured CLI output used as test data was scrubbed of the owner's plugin names and hook output before it was committed. | The repository is meant to become public. | None |
| 20 | The Rust toolchain is pinned to 1.98.1 in `rust-toolchain.toml` and in CI. | A newer stable release deprecated a function, and because warnings are errors, CI went red on all three systems. | None: bump it deliberately |
| 21 | The browser test (`pnpm --dir web e2e`) is local only, and its Chromium lives in the user-level Playwright cache, not in the repository. | It needs a 150 MB browser download and several minutes; too slow and costly for every CI run. | None |
| 22 | The Cursor sidecar uses `@cursor/sdk` from npm and copies none of its code into this repository. It stays out of the server's build until the owner has read the SDK's terms. | `@cursor/sdk` is published under Cursor's own terms, not an open-source licence. See question 3 | Low |
| 23 | Connect's access passes are signed tokens valid for 60 seconds, checked offline by the computer, and each can be used once (the computer remembers the ones it has seen). | The relay must not be able to replay a pass, and the computer must not need the service to be reachable for every request. | Medium |
| 24 | Agents have a trust level. A trusted agent (the default) writes to company memory directly; a low-trust agent's changes wait for the owner. No agent can delete pages, undo changes, or write the handoff pages zerohead writes itself. | Matches `plan/04`: agents write, the owner can undo, and low-trust writes become proposals. | Low |
| 25 | Everything from company memory enters an agent's prompt quoted, labelled as information, and after zerohead's own instructions. | Pages and handoffs are written by agents. A page must not be able to pose as zerohead's instructions to the next agent. | Low |
| 26 | A low-trust agent gets no automatic handoff page. Its result stays on the run record. | Its text must not reach another agent's prompt without the owner's approval, and one proposal per run would flood the owner. | Low |
| 27 | `scripts/cross-lint.sh` lints the workspace for macOS and Windows from Linux. It needs two extra Rust targets, installed with `rustup target add`. | CI failed on code that is only used on one system, and each failed run is a full three-system round. | None |
| 28 | A save from the app says which version of the page it was based on, and is refused if the page changed in between. Agents' own writes through their tools are not checked this way. | The owner's edit must never silently replace a newer version. An agent's write is always in the change feed and can be undone. | Low |
| 29 | Approving a proposal is refused when the page changed after the proposal was made. The owner rejects it and the agent proposes again. | An old proposal must not replace the owner's newer page. | Low |
| 30 | The HTTP agent adapter always connects directly. It never uses a proxy from the environment. | The request carries the run's token, and a proxy is not the agent the token was made for. An owner who can only reach a remote agent through a proxy cannot use this adapter yet. | Low |
| 31 | The Pi adapter never reads or copies the owner's Pi sign-in. Pi agents sign in through API keys in their settings, and Pi runs do not resume. | Copying the sign-in file into a per-run folder could sign the owner out of Pi when a token is refreshed. | Low. See question 8 |
| 32 | Connectors are built as one gateway to outside MCP servers, with GitHub, Slack and Google Workspace as presets on it. No OAuth sign-in flows and no chat channels in the first version. | One mechanism to secure (credentials never reach an agent, nothing is visible until granted, any tool can need approval) instead of four. OAuth needs app registrations that do not exist yet. | Medium. See question 9 |
| 33 | A run that is still going keeps its reservation against the budget until its cost is recorded. | Otherwise two runs can start together and overshoot a hard stop. | Low |
| 34 | A run that ends without reporting any usage is charged its reservation as an estimate. Estimates count toward budgets and are reported separately from real costs. Usage reported without a price still never counts. | An agent whose runs time out or crash would otherwise never be held by its budget. | Low |
| 35 | When spend cannot be recorded, that company's runs stop until the owner acknowledges it. The state survives a restart, shows on each agent, and sends one notification. | Unknown spend must stop runs, and the owner must be able to see why. | Low |
| 36 | A hold from a subscription usage window lasts at most 8 days, and the owner can clear one. | A wrong reset time from an agent CLI must not hold every agent for months. | None |
| 37 | The pages that record approval decisions are written only by the server. Agents cannot write or replace them. | The record of what the owner approved must not be editable by the agent that asked. | Low |
| 38 | A budget with "stop at the limit" switched off never holds a run; it only warns. | It is what the setting says. See question 10 | Low |
| 39 | Web Push is sent with `sad-web-push`, pinned to one exact version. | The established alternatives need OpenSSL or bring a second, older set of cryptography libraries. It is a new fork from a new publisher. See question 11 | Low |
| 40 | Agent processes are started with this computer's own addresses added to `NO_PROXY`. | An agent behind a proxy must still reach zerohead's tools directly, and the per-run token must not pass through the proxy. | Low |
| 41 | The values of an agent's environment variables and headers never leave the server once saved. The app sees only that a value is set, and sends that marker back to keep it. | They are API keys and tokens. A paired device, the activity log or an error message must not be a way to read them. | Low |
| 42 | An HTTP agent's address with a user name or password in it is refused. Credentials go in headers. | The address is shown on every paired device, so it must not carry a secret. A key in the address's query is not detected; the form says the address is not secret. | Low |
| 43 | A saved secret shorter than 8 characters is not removed from what an agent prints. The form warns when one is typed. | Removing short strings would blank out ordinary words in every log. See question 13 | Low |
| 44 | An agent of a kind that has no adapter yet (Cursor) cannot be saved, and the form does not offer that kind. | A saved agent that can never run only fails later. | None |
| 45 | The fix for a scheduler fault from the core loop is in this layer (#7), not in #4. An agent created while the scheduler was in the middle of a pass could lose its wakeup, and then not run until something woke it again. | The fault was found during this layer, when a test failed in about 7% of runs on a heavily loaded machine. Putting the fix into #4 would re-run CI on four pull requests. | None: merging the stack up to #7 brings the fix |
| 46 | Connectors come before Connect in the stack (#8, then Connect). | Connectors were reviewed and approved first. Connect still had fixes and the hosted app to come. | None |
| 47 | An approved outside call is run by its approval number, with the arguments zerohead stored when the agent asked (the `approval_run` tool). The agent is not asked to repeat the call from memory. | Every run starts a fresh session, so an agent cannot reproduce its earlier arguments exactly. This way, what the owner approved is exactly what runs. | Low |
| 48 | An approval for an outside call is good for one call, and for 24 hours after the decision. | An approval should not stay usable for ever. The 24 hours are a default. See question 14 | Low |
| 49 | An agent cannot itself raise an approval of the kind used for outside calls (`external_action`). Only the server does, when a call needs approval. | Otherwise an agent could make a request that looks like an outside call the server is holding. | Low |
| 50 | A connector's credential is stored encrypted, with a key kept in a file beside the database (`connector.key`). It is never sent back to any client or agent. | A copy of a company's database alone must not reveal the credential. A process running as the owner can still read both files. See question 12 | Medium |
| 51 | Connectors reach outside servers over HTTPS only. They do not start local programs (`stdio` servers), and there is no OAuth sign-in. | Starting programs belongs in the runner, and would put the credential in a process's environment. OAuth needs an app registration for each service. See question 9 | Medium |
| 52 | Listing an agent's tools waits at most 5 seconds for its connectors. A connector that has not answered by then is left out of that listing. | One slow outside server must not keep an agent from zerohead's own tools. | None |

## Not verified live

Things built against mocks, captured output or documentation only, because they need accounts, keys or machines that weren't available.

- **Claude Code agent.** One real run passed (the agent received the task, called zerohead's tools, closed the task, and ran exactly once). Two details of how the agent is started changed after that run and have not been re-run for real: decision 16 and decision 18. The installed CLI does accept the flag decision 16 uses. To check, run the Claude smoke test in `AGENTS.md`; it takes about 15 seconds and spends a few cents of the subscription.
- **Codex agent.** The real run reached zerohead's tools, but Codex refused to call them without an approval nobody was there to give. A setting that pre-approves zerohead's own tools was added. It has never been tried: the Codex CLI's usage limit was reached first. Treat the Codex adapter as unproven until its smoke test passes.
- **Windows and macOS.** The foundation and the core loop are green in CI on both, including the tests that start, time out and kill agent processes. Nothing has been run by hand on either, and no installer exists yet.
- **The web app** has been driven in headless Chromium at 360×740 and 1280×800 against the real server and the fake agent. It has not been opened on a real phone, installed as an app, or tried in Safari or Firefox.
- **Push notifications.** No push message has ever been sent to a real push service or received on a real device. The encryption is checked in tests by decrypting with an independent implementation.
- **zerohead Connect.** The service, the computer's client and the device library now run against each other on one machine, over loopback, in one command. Nothing has been deployed, sign-in has never been used with a real account, and no push message has gone through a real push service. The device library has run only in Node, never in a browser. The encryption has not had a security review by a person.
- **Cursor sidecar.** Written against the SDK's published types. Never run against a Cursor account.
- **OpenCode and Pi.** The adapters are written from documentation and captured help text. Neither CLI has ever been run. OpenCode's output format in particular is assumed, not observed.
- **Script and HTTP agents.** Both have run only against the test agent and a test server on this machine.
- **Connectors.** Nothing has contacted GitHub, Slack, Google or any real outside server. Every test uses a stand-in server on this machine. Only the test agent has called a connector's tool or run an approved call.

## Questions for the owner

None of these block the build; each has a default in place.

1. **Permission mode for local agents** (decision 15). Is running without permission prompts the right default, or should new agents start in a stricter mode and be loosened by hand?
2. **Claude Code settings** (decision 16). Should agents see your personal Claude Code plugins, hooks and skills by default, or stay isolated as they are now?
3. **Cursor SDK terms** (decision 22). `@cursor/sdk` is not open source ("use is subject to Cursor's Terms of Service"). Is depending on it from npm acceptable, or should Cursor support wait?
4. **Licences of build tools.** Three dependencies are not MIT, Apache or BSD: `lightningcss` (MPL-2.0) and `caniuse-lite` (CC-BY-4.0), both pulled in by Tailwind and Vite at build time, and `unicode-ident` (Unicode-3.0) in Rust. None of their code is copied into this repository. Acceptable?
5. **CI cost.** Every push to a pull request runs the tests on three systems, and GitHub bills Windows and macOS minutes at a multiple on private repositories. Keep all three on every push, or run Windows and macOS only before merging?
6. **Connect needs a security review** before anyone relies on it. Who does it?
7. Still open from `plan/03`: paid tiers and domain names.
8. **Pi sign-in** (decision 31). Is signing Pi agents in with API keys only acceptable, or do you need zerohead to use a `pi auth login` sign-in?
9. **Connectors scope** (decision 32). Is a gateway with presets the right first version, or do you want Slack as a way to talk to agents, OAuth sign-in, or local (`stdio`) servers sooner (decision 51)?
10. **Budgets that only warn** (decision 38). With "stop at the limit" off, a budget never holds a run. Is that what you want, or should it still hold a run that would overshoot by a wide margin?
11. **Push library** (decision 39). Keep `sad-web-push`, a new fork, or switch to `web-push-native`, which has been around since 2022 and brings a second set of cryptography libraries?
12. **Secrets at rest.** The install's secrets, including the push signing key, are stored unencrypted in its database. Any process running as your user can read that file, including an agent with a shell. The key that encrypts connector credentials is a file beside the database, with the same limit. Should they move to the operating system's credential store?
13. **Short secrets** (decision 43). A secret shorter than 8 characters can appear in run logs, comments and memory if the agent prints it. Keep the warning, or refuse values that short?
14. **Approvals for outside calls** (decision 48). An approval can be used for one call and lasts 24 hours after you decide. Is 24 hours right?
