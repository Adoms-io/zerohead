# 06 — Build Log

Status of the first build, the decisions made while building it, and what has and hasn't been verified. Updated at every layer boundary. Last updated 2026-11-30, when the first steps of the redesign, the Linux install and the Cursor agent were merged.

## Status by layer

Each layer was a branch with its own pull request, stacked on the one above it in this table. The owner had all of them merged into `main` on 2026-11-30.

| Layer | Branch | Pull request | State | How it was checked |
|---|---|---|---|---|
| Plans | `docs/first-build-plan` | #2 | Merged | Docs only |
| Foundation | `build/01-foundation` | #3 | Merged. CI green on Linux, Windows and macOS | Two independent reviews, a fix round, and a re-review that approved it |
| Core loop | `build/02-core-loop` | #4 | Merged. CI green on Linux, Windows and macOS | Adapters and web app each reviewed twice, with two fix rounds each. One real Claude Code run. The web app driven in a real headless browser at phone and desktop sizes |
| Company memory | `build/03-memory` | #5 | Merged. CI green on Linux, Windows and macOS | Storage reviewed and fixed over three rounds. Server wiring reviewed and fixed. Screens reviewed and fixed over two rounds. Then a final review of the whole layer and one last fix round. Screens driven in a real headless browser at phone and desktop sizes |
| Budgets and approvals | `build/04-budgets-approvals` | #6 | Merged. CI green on Linux, Windows and macOS | Server reviewed, fixed and re-checked. Screens reviewed and fixed. One round then finished both sides together, followed by a last re-check. Screens driven in a real headless browser at phone and desktop sizes |
| More agents | `build/05-agents` | #7 | Merged. CI green on Linux, Windows and macOS. Script, HTTP, OpenCode and Pi adapters, and settings for every kind of agent in the app | Adapters reviewed and fixed over two rounds. Agent settings reviewed, fixed and re-checked. Screens driven in a real headless browser at phone and desktop sizes. The Cursor sidecar is reviewed and approved, but stays on its own branch until question 3 is answered |
| Connectors | `build/06-connectors` | #8 | Merged. CI green on Linux, Windows and macOS. The gateway to outside MCP servers (`crates/connectors`), wired into the server, the agents' tools, the approval flow and the app. GitHub works as a preset; Slack and Google Workspace are defined and wait for OAuth sign-in | Gateway reviewed, fixed and approved. Wiring reviewed, fixed and re-checked. Screens driven in a real headless browser at phone and desktop sizes. Nothing contacted a real service |
| zerohead Connect | `build/07-connect` | #9 | Merged. CI green on Linux, Windows and macOS. The hosted service (`connect/`), the computer's client (`crates/link`), the device library (`connect/device/`), the server's side (`zerohead connect`, sessions through the relay), and the hosted app with a Remote access screen. A one-command run of all of them on one machine passes, with a real browser driving the hosted app | Each part reviewed by a different model. The end-to-end run, the server's side and the hosted app were each reviewed, fixed and re-checked, and a last re-check of both sides together approved them. Never deployed |
| Cursor agent | `feat/cursor-cli-adapter` | #12 | Merged. CI green on Linux, Windows and macOS. A seventh adapter, which drives Cursor's own command-line agent | Reviewed against Cursor's documentation by a different model, fixed over two rounds and re-checked. Never run against a real Cursor |

How the work was done: each piece was written by one AI model and reviewed by a different one (Claude, GPT, Grok and Gemini were used; the later layers were built and reviewed by different Claude models), with the findings sent back for fixing and then re-checked. A piece got at most two fix rounds; after that the orchestrating agent checked the result itself instead of ordering a third review.

## What works in the core loop

Run `cargo run -p zerohead -- serve`, pair a browser with `cargo run -p zerohead -- pair`, and then in the web app: create a company, add an agent (Claude Code or Codex), create a task and assign it. The server starts the agent, shows its run log live, and the agent comments on the task and closes it through zerohead's tools. Commands are in `AGENTS.md`.

## Decisions made during the build

Made by the orchestrating agent while the owner was away (from the night of 2026-11-28 on). Each can be reversed; the cost of reversing is noted where it isn't trivial.

| # | Decision | Why | Cost to reverse |
|---|---|---|---|
| 1 | Nothing was merged during the build. All work was a stack of pull requests on top of #2, which the owner had merged on 2026-11-30. | `AGENTS.md` says the owner reviews and merges. | None |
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
| 22 | The Cursor sidecar uses `@cursor/sdk` from npm and copies none of its code into this repository. It stays out of the server's build until the owner has read the SDK's terms. Superseded by decision 70: the sidecar was never merged. | `@cursor/sdk` is published under Cursor's own terms, not an open-source licence. See question 3 | Low |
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
| 53 | The hosted app is served by the Connect service itself, from one address, under a strict Content-Security-Policy. | The service only accepts account requests from its own address. The app's code is what the owner trusts, so it is locked down: no inline script, nothing loaded from another address, and no showing it inside another page. | Medium: a second address would mean reopening the rules about where requests may come from |
| 54 | In this version a computer is linked from the command line (`zerohead connect`). The Remote access screen shows the command; it cannot start the sign-in itself. | The first user is technical, and it kept the server's side small. See question 15 | Low |
| 55 | On Windows the data folder is the local profile folder, not the roaming one. `zerohead connect` warns when the folder is outside the user's profile or under the roaming folder. No Windows permission code was written. | The folder holds this computer's Connect key. Permission code for Windows could not be run or tested during the build. See question 12 | Low. Nothing is released, so no existing install has to move |
| 56 | The server reports its version and two compatibility levels, and the app compares them with its own. | The hosted app updates by itself and a computer does not, so a mismatch is the normal case after any release. | Low |
| 57 | A device that is refused or revoked on the computer is closed with its own reason. Any other rejected connection is retried twice with a fresh pass, and then the app stops and points at a restart or the computer's clock. | Both cases used the same code, so a computer with a wrong clock showed "this device was refused" on every try. | Low |
| 58 | Through the relay, the computer sends a device its answers and events in batches: at most one message every 50 milliseconds for each session. | The relay limits how many messages a computer may send. Without batches, a phone watching a busy run fell behind and was disconnected again and again. Measured on one machine, before the last change to batching: about 10,000 events in about 450 messages, with the session never closed. A test now holds a steady stream of 100 events a second to less than a second of delay. | Low |
| 59 | The computer paces what it sends over a 16-second window: about 31 messages a second for all its devices together. | With messages held back for up to 5 seconds and released at once, an 11-second window reached nearly twice the relay's limit in the real relay code. Not measured against a deployed relay. | None |
| 60 | Signing out of the hosted app removes that browser's notifications. The service never gives the account's session token to a browser. | A signed-out browser should show nothing from the computer. A script on the app's address must not be able to copy a credential that works from anywhere. See question 16 | Low |
| 61 | Revoking a Connect device in the device list also refuses it, and only Allow on the Remote access screen brings it back. That screen lists the devices of the current link and every refused device. | A revoked device could otherwise come straight back through the relay. Refused devices must stay visible so the owner can allow them again. | Low |
| 62 | The fix for a test helper fault from the core loop is in this layer (#9). The helper read a waiting event and dropped it, so a test that drained events could hang. | Found here, when one Connect test failed in about one full run in three. The connectors tests (#8) use the same pattern and can fail the same way until the stack is merged up to #9. | None |
| 63 | A release build carries the web app inside the program (cargo feature `embedded-web`, a build script that writes `include_bytes!` for each file), and `Config::web_dir` became `Option<PathBuf>`: a folder given with `--web-dir` wins, `None` is the app inside. | The owner wants users to install, not build: one file to download. A feature keeps `cargo test` and `cargo run` free of a built app. A build script avoids a dependency. | None |
| 64 | The Linux service is a `systemd --user` unit written by `zerohead service install`, with `--home`, `--bind`, `--port` and the installing terminal's `PATH` in it. Tests install it in runtime mode (`$XDG_RUNTIME_DIR/systemd/user`, `enable --runtime`) under their own name. | The manager runs with its own `HOME` and a bare `PATH`, so without them the service would use another data folder and not find the agents' CLIs. Runtime mode lets a test use the real manager without writing to the owner's `~/.config`. | Low: a tool installed later in a new folder needs the install run again |
| 65 | The Linux program is static (musl). | A program built against this machine's glibc (2.43) would refuse to start on most distributions. Only SQLite and ring are C, and both build for musl. | None |
| 66 | The website offers the install command only behind a switch (`site/content/installer.yml`, off), and does not serve `/install.sh` while it is off. | The command must not be shown as working before a release is in the bucket. | None |
| 67 | `zerohead service install` keeps the data folder, bind address and port of the installed unit unless this command gives one (a flag or its variable, from clap's value source), reading them back from the unit's `ExecStart=`. It counts only an answer from the unit's own main process: that process must hold the listening socket on the port (`/proc/<MainPID>/fd` against `/proc/<pid>/net/tcp`). | An update ran a bare `service install` and moved an install back to port 4747 and the default data folder, and could report another server as started. Reading the process's sockets needs no new answer from the server, so nothing about the install is told to anyone who asks. | Low |
| 68 | The unit runs `serve --no-pairing-code`: the service writes no pairing code to the journal; `service install` prints the one link. `serve` in a terminal prints the code as before. | The journal is readable by the user and by admin groups, and every start made a new live code. Tests and scripts that read the code from `serve` are unchanged. | None |
| 69 | The install test runs on pull requests that touch the installer (`install-test.yml`, a debug build packed by the test itself), not only on a release tag. | The script is published by a site deploy, so a change to it must be tested before. A debug build and the Rust cache keep it to a few minutes. | None |
| 70 | Cursor is driven through its own command-line agent (`cursor-agent`), which the owner installs and signs in to. The SDK sidecar is dropped. | Cursor's SDK is proprietary, and shipping a sidecar would mean shipping it. The command-line agent needs nothing of Cursor's in zerohead, and it works like the Claude Code and Codex adapters. | Low |
| 71 | To give a Cursor run zerohead's tools, the adapter adds one entry named `zerohead` to the owner's `~/.cursor/mcp.json`. The entry holds no secret: it names environment variables that each run supplies. Before each run the adapter approves that one server, and it refuses to start when a project's own Cursor settings define a server of that name, mention zerohead's variables, or are not strict JSON. | Cursor's CLI has no flag for a per-run settings file. Approving every server would start the project's servers too, and one of them could read the run's token. | Low |
| 72 | Cursor agents run without permission prompts and with Cursor's sandbox off (`--force`), like the other local agents (decision 15). Tool servers the owner already approved in Cursor stay available to the agent. | An unattended agent cannot answer a prompt. See question 17 | Low |
| 73 | A run whose result carries no usage is charged the estimate, for Cursor, Codex and Claude Code alike. Before, such a result was recorded as zero usage, which switched the estimate off. | Cursor's output never reports usage, so every successful Cursor run would have counted as $0 against a budget. This completes decision 34. | None |

## What is left to do

Written on 2026-11-30, after pull requests #12 to #19 were merged into `main` and the website was deployed with the install wording. Merged that day besides the Cursor agent: the design documents (#13), the seen mark for failed runs (#14), the kill retry (#15), the design package (#16), the website (#17), the app shell and Home (#18) and the Linux install (#19). `main` as merged passed the whole set of checks on one machine: format, lint, tests, the lint for macOS and Windows, the web app's tests and both builds, the browser tests, the site's checks and the Connect end-to-end run. Nothing below is started.

**To publish the first Linux release**

1. Done on 2026-12-01: a check that the released program serves the web app. `scripts/serves-web-app.sh` starts a program on a data folder and a free port of its own, asks for the page and one of its scripts, and fails on the placeholder page. `scripts/release-linux.sh` runs it before packing, so the release workflow cannot upload a program without the web app. Before, `scripts/test-install.sh` checked this only where a user service manager exists, and the runner has none.
2. The owner adds three repository secrets: `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID` and `R2_SECRET_ACCESS_KEY` (top of `.github/workflows/release.yml`).
3. Push the tag `v0.1.0` from `main`. The release workflow builds, tests and uploads to the bucket.
4. Check `https://zerohead.app/download/latest/linux-x86_64` and the archive it names, and how the real bucket answers a range past the end (`curl -i -H 'Range: bytes=999999999-' https://zerohead.app/download/latest/linux-x86_64`).
5. Set `ready: true` in `site/content/installer.yml` on its own branch, merge, and deploy the site (the owner asks for each deploy). Then run `curl -fsSL https://zerohead.app/install.sh | sh` on a clean Linux machine.
6. Still untried: other distributions, ARM, a machine without systemd, and a real logout with lingering off ("Not verified live").

**The redesign (`plan/07`)**

7. Step 3: Tasks and one task, with "What happened" written from the run's structured events.
8. Step 4: Team and Memory. The drawings of Team, one agent, Memory and one page wait for the owner's approval. After it they go into `plan/07-mockups/` and the Claude Design canvas, and are built.
9. Step 5: the other screens (Runs, Projects, Spending, Connectors, Activity, Settings), the phone layout and search.
10. Later, noted only: the Assistants section (`plan/07` §10).

**The website**

11. The website is deployed with the installer switch off: it says "The installer for Linux is coming", shows no command, and `/download/*` answers from the empty bucket. `www.zerohead.app` and `zerohead.dev` serve nothing; a redirect needs a rule in the owner's Cloudflare account or a small Worker.
12. Cloudflare adds its analytics script to the live pages. Only the owner can turn that zone setting off; the site's own rule is to load nothing from another address.
13. Publishing the source. The old git history names the system zerohead was designed after, so a fresh public repository made from the current files is the clean way. Then build with `NUXT_PUBLIC_REPO_URL` set and deploy.
14. Editing online with Nuxt Studio needs a GitHub OAuth app that only the owner can create.
15. The docs have no page for the Cursor agent, and they still name the Team screen "Agents" (two pages).
16. A Content-Security-Policy for the site.

**Agents, systems and Connect**

17. The Cursor agent has never run against a real Cursor (question 18). One run of the `real_cursor` test settles four assumptions. It spends the subscription, so only when the owner asks.
18. macOS and Windows: the background service, the installers and code signing (the owner deferred signing and said Linux first).
19. Connect is not deployed, its address is not chosen, and it needs a security review before anyone relies on it (questions 6 and 7).
20. The Slack and Google Workspace connectors wait for OAuth sign-in.

## Not verified live

Things built against mocks, captured output or documentation only, because they need accounts, keys or machines that weren't available.

- **Claude Code agent.** One real run passed (the agent received the task, called zerohead's tools, closed the task, and ran exactly once). Two details of how the agent is started changed after that run and have not been re-run for real: decision 16 and decision 18. The installed CLI does accept the flag decision 16 uses. To check, run the Claude smoke test in `AGENTS.md`; it takes about 15 seconds and spends a few cents of the subscription.
- **Codex agent.** The real run reached zerohead's tools, but Codex refused to call them without an approval nobody was there to give. A setting that pre-approves zerohead's own tools was added. It has never been tried: the Codex CLI's usage limit was reached first. Treat the Codex adapter as unproven until its smoke test passes.
- **Windows and macOS.** The foundation and the core loop are green in CI on both, including the tests that start, time out and kill agent processes. Nothing has been run by hand on either, and neither has an installer (Linux has one).
- **The web app** has been driven in headless Chromium at 360×740 and 1280×800 against the real server and the fake agent. It has not been opened on a real phone, installed as an app, or tried in Safari or Firefox.
- **Push notifications.** No push message has ever been sent to a real push service or received on a real device. The encryption is checked in tests by decrypting with an independent implementation.
- **zerohead Connect.** The service, the computer's side, the device library and the hosted app run against each other on one machine, over loopback, in one command, with a real Chromium driving the hosted app at phone and desktop sizes. Nothing has been deployed: no real Cloudflare, no real account or email, and no push message through a real push service. The hosted app has run only in Chromium, never on a real phone, in Safari or in Firefox. Its notifications were tested with a stand-in for the browser's push subscription, because a headless browser cannot subscribe. Two states are covered by unit tests only: a computer that keeps rejecting the connection, and an app that is too old. The Windows-specific code (the data folder and the warnings) has run only in CI's tests. The encryption has not had a security review by a person.
- **The Linux installer.** `scripts/release-linux.sh` and `scripts/test-install.sh` passed on one machine (Ubuntu under WSL 2, with `systemd --user`), the service under a test name in runtime mode, and again with a stand-in `systemctl` that fails (with and without `XDG_RUNTIME_DIR`). The test covers download faults, every prefix of the script, wget and shasum, an update between two releases (the same program under two version numbers) that keeps a non-default port and data folder. No release is in the bucket, the download Worker has run only in `wrangler dev --local` with a stand-in bucket, and neither the release workflow nor the install-test workflow has run on GitHub. Not tried on other distributions, on ARM, on a real machine without systemd, or across a real login and logout.
- **Cursor agent.** Written from Cursor's documentation and its help text. It has never run against a real Cursor. Unobserved: that the CLI reads the prompt from standard input, that it fills in variables in its settings file, that approving one server leaves the others unstarted, and the format of its output. One run of the `real_cursor` test would settle them (question 18).
- **OpenCode and Pi.** The adapters are written from documentation and captured help text. Neither CLI has ever been run. OpenCode's output format in particular is assumed, not observed.
- **Script and HTTP agents.** Both have run only against the test agent and a test server on this machine.
- **Connectors.** Nothing has contacted GitHub, Slack, Google or any real outside server. Every test uses a stand-in server on this machine. Only the test agent has called a connector's tool or run an approved call.

## What the secret scanner flags

GitGuardian reports findings on #7, #8 and #9: 40 places, 21 distinct lines. Each line was read, and none is a real credential.

- **Made-up values in tests** that check that secrets do not leak: `crates/runner/tests/http_adapter.rs`, `crates/server/tests/agent_settings.rs`, `crates/server/tests/connectors.rs`, `web/src/pages/Connectors.test.tsx` and `web/e2e/connectors.spec.ts`.
- **The Connect protocol's test vectors** (`connect/protocol/vectors/` and `connect/scripts/generate-vectors.ts`): two private keys derived from fixed input bytes that are written in the same files, and example access passes signed with a key that exists only in the vectors. These keys appear nowhere else in the code and protect nothing.

The findings are closed in GitGuardian's dashboard, not in the code: mark these incidents as test credentials, and add `connect/protocol/vectors/` to its excluded paths.

## Known limits

- **A program that prints without pause.** The server keeps the last 1,024 events for each connection. A script agent that prints thousands of lines with no pause outruns that, and whoever is watching is disconnected, in a local browser as much as on a phone. The app reconnects and reloads, and the run's log is stored, so nothing is lost. Claude Code and Codex do not print like that.
- **Two devices watching one steady stream** through the relay need more messages than the computer may send (decision 59), so after about 16 seconds their events arrive late. The free plan allows one device besides the computer.

## Questions for the owner

None of these block the build; each has a default in place.

1. **Permission mode for local agents** (decision 15). Is running without permission prompts the right default, or should new agents start in a stricter mode and be loosened by hand?
2. **Claude Code settings** (decision 16). Should agents see your personal Claude Code plugins, hooks and skills by default, or stay isolated as they are now?
3. **Cursor SDK terms** (decision 22). Settled by decision 70: zerohead no longer uses Cursor's SDK.
4. **Licences of build tools.** Three dependencies are not MIT, Apache or BSD: `lightningcss` (MPL-2.0) and `caniuse-lite` (CC-BY-4.0), both pulled in by Tailwind and Vite at build time, and `unicode-ident` (Unicode-3.0) in Rust. None of their code is copied into this repository. Acceptable?
5. **CI cost.** Every push to a pull request runs the tests on three systems, and GitHub bills Windows and macOS minutes at a multiple on private repositories. Keep all three on every push, or run Windows and macOS only before merging?
6. **Connect needs a security review** before anyone relies on it. Who does it?
7. Still open from `plan/03`: paid tiers and domain names. The hosted app is tied to its address once it is installed on a phone (decision 53), so the address has to be chosen before the first user.
8. **Pi sign-in** (decision 31). Is signing Pi agents in with API keys only acceptable, or do you need zerohead to use a `pi auth login` sign-in?
9. **Connectors scope** (decision 32). Is a gateway with presets the right first version, or do you want Slack as a way to talk to agents, OAuth sign-in, or local (`stdio`) servers sooner (decision 51)?
10. **Budgets that only warn** (decision 38). With "stop at the limit" off, a budget never holds a run. Is that what you want, or should it still hold a run that would overshoot by a wide margin?
11. **Push library** (decision 39). Keep `sad-web-push`, a new fork, or switch to `web-push-native`, which has been around since 2022 and brings a second set of cryptography libraries?
12. **Secrets at rest.** The install's secrets, including the push signing key, are stored unencrypted in its database. Any process running as your user can read that file, including an agent with a shell. The key that encrypts connector credentials is a file beside the database, with the same limit. Should they move to the operating system's credential store?
13. **Short secrets** (decision 43). A secret shorter than 8 characters can appear in run logs, comments and memory if the agent prints it. Keep the warning, or refuse values that short?
14. **Approvals for outside calls** (decision 48). An approval can be used for one call and lasts 24 hours after you decide. Is 24 hours right?
15. **Linking from the app** (decision 54). Should Settings → Remote access start the sign-in itself, as `plan/03` describes, or is the command line enough for now?
16. **Approving a computer's code.** A script that got onto the hosted app's address could approve a code and so hand an account session to someone else. Asking for the password again at approval would close that. Do you want it?
17. **Cursor's sandbox** (decision 72). Cursor agents run with its sandbox off. A sandboxed mode is possible: it needs a second entry in your Cursor settings, an allow rule for zerohead's tools, and it rejects commands the sandbox cannot run. Do you want it?
18. **One real Cursor run.** Nothing about the Cursor agent has been observed for real (see "Not verified live"). One run of the `real_cursor` test would confirm or refute four assumptions, and it spends a little of your Cursor usage. May it be run?
