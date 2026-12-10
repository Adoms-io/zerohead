# 28. Composio without an API key: sign in through Composio's CLI

Planned 2026-12-10 at the owner's request, with the owner's answers in §8. Built 2026-12-10 (API level 29). Decisions in §9. Not tried against a real Composio account.

## 1. Why

Setting up Composio today means opening Composio's dashboard, finding Settings → Project Settings → API Keys, copying the `ak_…` project key and pasting it into Settings → Composio (`plan/11`; `plan/26` reads the accounts with it). That is how a developer sets up an SDK, not how an owner turns on an app. Most owners will not do it.

The owner asked for Composio through its CLI, installed with zerohead, so that turning it on is one button and a browser sign-in.

## 2. What Composio's CLI gives us

Read from Composio's docs and its CLI's source (`composiohq/composio`, `ts/packages/cli`, MIT) on 2026-12-10. Confirm each line again in milestone 0 against the version we install.

- **Install**: `curl -fsSL https://composio.dev/install | sh` on Linux and macOS; Windows is marked experimental. One program, `composio`, placed in `~/.local/bin`. The installer verifies the release and also offers plugins for coding agents, which we skip.
- **Sign-in without a terminal**: `composio login --no-wait` prints the sign-in address and a session key as JSON, then exits. `composio login --key <session key>` waits until the person has signed in in a browser, then stores the login. A pending sign-in expires after ten minutes. `-y` skips the organisation and project picker, and `--no-skill-install` skips its Claude Code skill.
- **What it stores**: a *user* API key (`uak_…`), with the organisation and project, in `~/.composio/user_data.json` (mode `0600`) or the system keyring. `composio whoami` says who is signed in, without the key.
- **What a user key reaches**: Composio's REST API takes it as `x-user-api-key`, which covers "sessions and consumer routes". The CLI uses those to run tools (`composio execute`), connect an app (`composio link`), list toolkits and tools, and list connected accounts. A user key is not a project key: sent as `x-api-key` it is refused. The CLI's own tool calls and links go to the person's *consumer* project, which may not be the developer project whose key they pasted before.

## 3. Choices

**A. Drive the CLI.** zerohead installs `composio`, signs in through it, and makes every Composio call by running it: `link` to connect an app, the account and tool listings, and `execute` for a tool call. Each call prints JSON, which zerohead reads. zerohead never holds a key. Its grants, approvals, call records and monthly counts stay in front of every call, as today.
- Good: no key at all, and it is what the owner asked for.
- Costs: a process per tool call (a fraction of a second), the CLI's JSON output as a contract that can change, and Windows marked experimental.

**B. Reuse the CLI's sign-in, call the API ourselves.** zerohead runs only `composio login` through the CLI, then reads the stored user key, with the owner's consent, and calls the consumer routes over HTTPS as it does now.
- Good: fast, and the existing client stays mostly the same.
- Costs: it reads another program's credential file, its keyring path differs per system, and the routes differ from the project routes the client uses today.

**C. Keep the key.** Make pasting easier with a direct link to the right dashboard page and a clearer explanation. This doesn't meet the request.

**Recommendation: A.** It is the owner's request taken literally, it keeps every secret inside Composio's own program, and zerohead's controls still apply to every call. Keep today's project key as **Use a project key instead** for owners who already have one, and for triggers (§5).

## 4. What the owner sees

Settings → Composio, and the first Composio app in New connector:

1. **Turn on Composio**. When `composio` is missing, zerohead shows the install command first and installs it on Install, exactly as for an agent tool. This is the same flow as Settings → Agent tools (`crates/server/src/harness.rs`; the CLI is found and checked the same way). Composio's CLI is a harness-like program here, not an agent: it runs no agents.
2. **Sign in to Composio**. zerohead runs `composio login --no-wait -y --no-skill-install` and shows the address as a button. On a phone through Connect, the button opens the address on the phone. zerohead then waits with `composio login --key …` for up to ten minutes, showing "Waiting for you to sign in…", and Cancel stops waiting.
3. **Signed in as <email>**, from `composio whoami`. Each app then connects with `composio link <toolkit>`, whose address opens the same way. The accounts and the apps list come from the CLI.

**zerohead's install command asks too** (the owner, 2026-12-10). At its end, `install.sh` asks "Also install Composio's CLI, to connect apps like Gmail and Slack? [y/N]". The default is no. It installs only on a yes, by running Composio's own installer (`curl -fsSL https://composio.dev/install | sh`), and prints that the sign-in happens in the app. Without a terminal (`curl … | sh` with no tty, or a scripted install), it asks nothing and installs nothing. `install.ps1` does not ask, because Composio's CLI is experimental on Windows (§5). `--uninstall` leaves Composio's CLI alone, since it is Composio's program. Either way, the app's **Turn on Composio** finds the CLI if it is already there and installs it otherwise, so the two paths meet. The site's install page says what the question is for.

## 5. Limits to settle in milestone 0

- **Which project?** A CLI login acts in the account's consumer project. Accounts connected earlier under a developer project's key would not show. Find out, and say so in the app if they differ.
- **Triggers** (`plan/11` §6) set a webhook on a project with the project key. Check whether the CLI (`composio listen`, `manage triggers`) or a user key can do the same. If not, triggers stay with **Use a project key instead**.
- **Windows**: the CLI is experimental there. Offer the CLI sign-in only on Linux and macOS until Composio calls Windows stable; Windows keeps the key.
- **The CLI's output**: pin the CLI version zerohead installs and checks (`composio --version`), test its JSON against captured fixtures as the runner does for agent CLIs (`crates/runner/tests/fixtures/`), and refuse a version it does not know, saying which one it needs.
- **No keys in logs or prompts**: the CLI's output is read apart from the run log. Agents never run `composio` themselves through zerohead, and the CLI's own Claude Code skill is not installed.

## 6. Spending safety and privacy

Nothing here wakes or starts a run. Tool calls still go through the grants, the per-call approvals and `outside_calls_need_approval`. The privacy page says that zerohead uses Composio's CLI on the owner's computer, signed in to the owner's Composio account, and that nothing goes through zerohead's services.

## 7. Milestones

0. **Spike**, a day: install the CLI in a temporary home. Sign in with `--no-wait` and `--key`, then run `whoami`, `link`, the account and tool listings, and `execute` with `--help` and real output. Capture the JSON as fixtures, and answer §5. This needs the owner's Composio account once, and only when the owner asks.
1. **Install and sign-in**: Composio's CLI in the harness machinery (find, check, install after showing the command, version pin), and `composio.cli_login` / `cli_status` / `cli_logout` with the waiting state. Tests run a stand-in `composio` program, as the fake agent stands in for agent CLIs. No test runs the real CLI or contacts Composio.
2. **Calls through the CLI**: a second Composio backend behind the same connector code (`crates/connectors/src/composio.rs`), chosen per install. Link, accounts, toolkits, tools and execute each go through it, under the same limits and error words ("Composio could not be reached. Try again later.").
3. **The app and the terminal UI**: Turn on Composio, Sign in, Signed in as, and **Use a project key instead**.
4. **The install question**: `install.sh` asks as §4 says, with `scripts/test-install.sh` covering no, yes (against a stand-in installer) and no tty.
5. **Docs**: the site's Composio and install pages, and the privacy page.

## 8. The owner's answers (2026-12-10)

1. **Both.** `install.sh` asks at its end (default no, only with a terminal, not on Windows), and the app's **Turn on Composio** installs the CLI with one press as planned (§4).
2. **The project key stays** as **Use a project key instead**, for triggers, Windows, and owners who already have one.

## 9. Decisions while building (2026-12-10)

Milestone 0 did not sign in to a real Composio account. The contract is Composio's CLI source on `next` at `@composio/cli@0.6.6` (released 2026-12-08), the install docs, and a stand-in program. Nothing in the tests runs the real CLI or opens a network connection to Composio.

1. **Which project.** `composio login` is a user session (`scope: 'user'`). `-y` skips the organisation picker and keeps the session's organisation and project. `composio link --no-wait` labels that project `project_type: CONSUMER`. A pasted project key (`ak_`) is a different project, so accounts connected with it do not appear after a CLI sign-in. When both are stored and calls go through the CLI, the app says: "Sign-in through Composio's CLI uses your consumer project. Apps you connected with a project key are not in this list. Use a project key instead to see those."
2. **Triggers stay on the project key.** CLI 0.6.6 can list and create triggers and can `dev listen` locally. zerohead's triggers register a project webhook, sealed through Connect (`plan/11`). That path was not shown to work with a user key, so triggers stay on **Use a project key instead**.
3. **Windows keeps the key.** The CLI is still marked experimental on Windows. `composio.cli_login` is refused there. `install.ps1` does not ask. `install.sh` asks only on a terminal.
4. **Version.** Pinned to `0.6.6`. The install command is `curl -fsSL https://composio.dev/install | COMPOSIO_INSTALL_VERSION=0.6.6 COMPOSIO_INSTALL_PLUGINS=0 sh`. Any other `composio --version` is refused: "Composio's CLI is <found>. zerohead needs 0.6.6."
5. **What the CLI prints, and what zerohead reads.** `login --no-wait` prints prose with the address in `?cliKey=`. Older JSON `{login_url, cli_key}` is still accepted. `whoami` prints `{account_type, email, current_org_name, enhanced_controls_enabled}` and no key. `link --no-wait` prints `{status, connected_account_id, redirect_url, toolkit, project_type}`. `toolkits list` and `tools list` and `connected-accounts list` print JSON items. `execute` prints `{successful, data, error}`; arguments go on stdin (`-d -`), not on the command line. The session key is an argument of `login --key` and is not stored, logged or put in an error. A `uak_` or `ak_` in CLI output is stripped before any text is shown.
6. **Which path calls use.** Saving a project key sets calls to the key, which is how an existing install keeps working. A finished CLI sign-in sets calls to the CLI and leaves the key in place for triggers. Connectors made through the CLI are marked with user id `composio-cli`, so a project import does not mark them expired. Agents never run `composio`. Nothing here wakes a run. `outside_calls_need_approval` is unchanged.
