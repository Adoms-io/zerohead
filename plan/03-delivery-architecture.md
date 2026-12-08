# 03 — Delivery Architecture

How zerohead is installed, run and reached on every desktop OS, on phones, and in the cloud.

> **Status (2026-11-28):** the decisions table below is agreed. Sections marked **Proposed** or **Open** still need a decision.
> Where this file and `plan/01` disagree (stack, packaging, layout), this file wins.

## Decisions

| Area | Decision |
|---|---|
| Server | One Rust binary, built natively for Windows, macOS and Linux. Headless: its only UI is the web app it serves. |
| How it runs | A per-user background service that starts at login. No admin rights, no reboot. |
| Database | SQLite everywhere: one file per company plus one for the install (`plan/04`). The cloud runs one server per customer, so there is one engine to build and test. |
| Clients | The web app, installable as a PWA. The server serves it on localhost; a hosted copy, served by the Connect service from its own address, is used for remote access. No desktop app for now. |
| Remote access | zerohead Connect: sign in with a zerohead account on the computer and on the phone, with nothing else to set up. Free tier: 1 computer and 1 other device per account. |
| Connect transport | Our own relay. Each computer keeps one outbound WebSocket to it, and all traffic is end-to-end encrypted between the phone and the computer. No Cloudflare Tunnels. |
| Connect hosting | Cloudflare Workers: D1 for the Better Auth accounts, Durable Objects for the relay. |
| Accounts | Better Auth, in the hosted Connect service. The cloud product uses the same accounts. |
| Without an account | LAN or Tailscale, with QR-code pairing, keeps working and doesn't depend on us. |
| Where agents run | Chosen per project: this PC, a WSL distro, an SSH machine, or a cloud sandbox. WSL is optional. |
| Notifications | Standard Web Push. |
| Cloud product | The same server binary on Linux, one instance per customer, with accounts and billing in the Connect service. |
| API types | Rust types are the source of truth. A build step generates the TypeScript types the web app uses (e.g. with ts-rs or specta). |
| Testing | CI on Windows, macOS and Linux from the first commit. |
| Licence | MIT for everything in this repo, the Connect service included. |

## Why the server does not live in WSL

We considered a Windows installer that hides a private WSL distro (the way Docker Desktop runs its engine) and rejected it for the long term:

- It needs admin rights, often a reboot, and virtualization enabled in the BIOS. Company policy often blocks WSL.
- It keeps a whole VM running in the background.
- Agents inside Linux cannot build Windows-native projects such as .NET or MSVC.
- Every bug involves two operating systems. T3 Code, which can run its backend in WSL, shows the pattern:
  - a backend start over `/mnt/c` that took about 80 s and overran a 60 s timeout ([#4535](https://github.com/pingdotgg/t3code/issues/4535));
  - "Connecting to WSL…" stuck forever when the backend kept crashing ([#14393](https://github.com/pingdotgg/t3code/issues/14393));
  - Windows and WSL disagreeing about which ports are free, so an old backend left running after an update blocked the new one;
  - WSL detection broken by group policy ([#42857](https://github.com/pingdotgg/t3code/pull/42857)) or by the bare `wsl.exe` stub ([#40918](https://github.com/pingdotgg/t3code/pull/40918)).

WSL stays useful as a place for agents to run (see below), not as the server's home.

## The server

- **One binary.** Subcommands are a proposal, e.g. `zerohead serve`, `zerohead pair`, `zerohead connect`, `zerohead status`, and later `zerohead runner` for remote machines.
- **Per-user service.** It starts at login for the current user on Windows, as a LaunchAgent on macOS, and as a `systemd --user` service on Linux. Agents run as that user, so they use the user's own git config, SSH keys and CLI logins. **Built for Linux (2026-11-30):** `zerohead service install | uninstall | status` (`crates/runner/src/platform/service.rs`, the CLI's `service.rs`). The unit (`~/.config/systemd/user/zerohead.service`) runs the program's `serve --no-pairing-code` with `--home`, `--bind` and `--port` written in, and the `PATH` of the terminal that installed it, so agents' CLIs are found as there. Each of the three is the one given on that command, else the one the installed unit has (read back from its `ExecStart=`), else the default, so an update never moves an install. Install rewrites, enables and restarts it, waits until the unit's own main process holds the listening socket and answers health, and prints the address and, while no device is paired, a pairing link; the service writes no code to the journal. It refuses when anything else answers on the port. A user service stops at the end of the user's last session unless lingering is on; install says so and never changes it. `Restart=on-failure`, at most 5 starts in 5 minutes. Without a user service manager it changes nothing and says how to run `zerohead serve` by hand. **Built for macOS and Windows (2026-12-08, `plan/19` milestones 1–3), the same commands:** on macOS a LaunchAgent (`~/Library/LaunchAgents/app.zerohead.<name>.plist`, loaded into `gui/<uid>` with `launchctl bootstrap`, `RunAtLoad`, `KeepAlive` only after a crash, the installing terminal's `PATH` written in, its output in `<data dir>/logs/<name>.log`; restart is `launchctl kickstart -k`); on Windows a scheduled task at log-on (`\zerohead\<name>`, this user only, run only while they are logged on, no administrator rights, restarted on failure five times a minute apart, no time limit), which runs `serve` with a hidden `--service-name` and writes its own log in the data folder. Nothing has been run on a real Mac yet; on Windows only the task's XML and `schtasks` were tried.
- **Listens on `127.0.0.1` by default.** Remote access goes through Connect, Tailscale or an explicit LAN bind, never by default.
- **Serves the web app** at `/`, so the local UI always matches the server version. A release build carries the built app inside the program (the `embedded-web` feature), so an install is one file.
- **Stores everything in SQLite** (WAL mode): one file per company plus one for the install, all owned by the one server process. Postgres-specific patterns in `plan/01` translate: transactions plus in-process locks instead of row locks and `SKIP LOCKED`, and money as integer units of $0.0000001 instead of `numeric(24,7)`.
- **Updates itself** with backup and rollback, like the reference system's managed installs (`docs/11`). **Built (2026-12-07, `plan/10`):** a release build (the `updater` feature) asks `https://zerohead.app/download/latest/linux-x86_64` once a day (10 minutes after start, then every 24 hours with up to an hour of random delay), verifies the release's Ed25519-signed statement against keys built into the program, downloads the archive, and, as the service's own main process, waits until no run is going (new runs are held, nothing is cut short), swaps the program through a helper outside the unit, and goes back to the old program and a copy of the databases if the new version does not answer in a minute. The owner's mode is off, notify or automatic (the default; `zerohead update --mode`, Settings → Updates in the app and the terminal). The check sends one plain GET and nothing about the owner (`PRODUCT.md`, principle 4). A computer on 0.1.4 or older updates once by running the install command, which brings the updater. A source build never updates itself. macOS (`macos-aarch64`) and Windows (`windows-x86_64`, a `.zip`) update the same way since 2026-12-08 (`plan/10` §7), with their own helper and swap; no release for them is published yet (`plan/19` milestones 4–5).

## Installers

| OS | Installer |
|---|---|
| Windows | First an unsigned `irm \| iex` script (`plan/19`, built). Later a signed per-user MSI (no admin) and `winget install zerohead`, which need a code-signing certificate. |
| macOS | First the same `curl \| sh` script, Apple Silicon only (`plan/19`, built). Later a signed and notarized package, plus Homebrew. |
| Linux | A `curl \| sh` script; distro packages later. **Published: version 0.1.0 on 2026-12-01.** |

Every installer ends the same way: it starts the server and sends the user to `http://localhost:<port>`, where setup finishes in the browser.

**Linux, as built.** `curl -fsSL https://zerohead.app/install.sh | sh` (`site/public/install.sh`, plain POSIX `sh`, no `sudo`). It reads `latest/linux-x86_64` from `https://zerohead.app/download` (version, file, SHA-256), downloads the archive, refuses on a checksum mismatch, puts the program in `~/.local/bin` (or `$ZEROHEAD_INSTALL_DIR`) by renaming a temporary file, and runs `zerohead service install`, which prints the address and the pairing link. It prints the link rather than opening a browser: on WSL, over SSH and in containers there is often no browser to open. Running it again updates and restarts the service (cutting any run going, which the program's own update never does; `plan/10`), keeping its data folder and port; `sh -s -- --uninstall` removes the program and the service and keeps the data, naming the folder the service used. The script is one block in braces, so a download cut short runs nothing; from an https address curl and wget use https only; the new program is checked to run beside the old one before it replaces it. Any other system or processor gets one sentence and no change. The program is static (musl, built by `scripts/release-linux.sh`), so it does not depend on the distribution's glibc. Releases go to the private R2 bucket `zerohead-downloads` (`releases/<version>/…`, then `latest/linux-x86_64`) from `.github/workflows/release.yml` on a version tag, and the website serves them at `/download/*` through a small Worker (`site/worker/download.js`). The website shows the command only once its installer switch (`site/content/installer.yml`) is on.

**macOS and Windows, as built (`plan/19` milestones 4–5).** The same `install.sh` has a macOS branch: Darwin on arm64, or an Intel shell under Rosetta on Apple Silicon, reads `latest/macos-aarch64`; a plain Intel Mac gets one sentence and nothing changes. It checks with `sha256sum` or `shasum`, uses no GNU-only flag, and the service is a LaunchAgent (`app.zerohead.<name>`). Windows uses `irm https://zerohead.app/install.ps1 | iex` (`site/public/install.ps1`, one block that runs in PowerShell 5.1 and 7; x64 only; TLS 1.2 or newer): it reads `latest/windows-x86_64`, checks the `.zip` with `Get-FileHash`, checks that the new program runs beside the old one, renames a running program to `.zerohead.previous.exe`, puts it in `%LOCALAPPDATA%\Programs\zerohead`, adds that folder to the user's `PATH` (`HKCU`, keeping the value's kind) and runs `zerohead service install` (a task `\zerohead\<name>`); `-Uninstall` removes the service, the program and the `PATH` entry and keeps the data. Neither program is code-signed: a file fetched by `curl` or PowerShell carries no quarantine attribute or Mark of the Web. The release builds all three on GitHub's free runners (`.github/workflows/release-build.yml`) and publishes them all or none. The website shows the macOS and Windows commands and serves `/install.ps1` only once its second switch, `macos_windows` in `site/content/installer.yml`, is on.

## Clients

- **Desktop:** the browser at `http://localhost:<port>`. Chrome and Edge can install the PWA with its own window, taskbar icon and notifications.
- **Phone:** the hosted app at the Connect service's own address (the service and the app share one address, because the service refuses browser requests from any other origin), or the server's own address over LAN or Tailscale. On iOS the user installs it with Share → Add to Home Screen; Android shows an install prompt.
- **Desktop app: deferred.** Revisit it (with Tauri) only for things a browser can't do: tray icon, auto-start, switching between servers, opening local editors.
- **Native mobile apps: deferred.** Their push notifications need APNs/FCM credentials that belong to us as the publisher, so they must go through a relay we run. Connect already runs one, so this only affects people who use Connect anyway. Tauri v2 targets iOS and Android, but we found no first-party remote-push support, only community plugins.

## Pairing and auth

- Every client authenticates, even on localhost, because other programs on the machine can reach the port.
- **Connect:** devices are linked through the zerohead account (see Remote access).
- **LAN and Tailscale:** the server shows a one-time code or QR code, and the client exchanges it for a device token that can be revoked.
- The relay is only transport. Reaching the server never grants access by itself.

## Notifications

When the user allows notifications, the browser gives the PWA a push subscription URL on its vendor's push service (Apple's on iOS, Google's for Chrome on Android). The sender later posts an encrypted message to that URL, signed with VAPID keys, and the phone shows the notification even when the PWA is closed. No Apple developer account or Firebase project is involved.

- **Connect:** the app runs on one origin (the Connect service's address), and a PWA on one origin holds one push subscription per device. So the relay sends the pushes. The computer encrypts each message with the device's subscription keys; the relay adds the VAPID signature and delivers it, without being able to read it.
- **LAN and Tailscale:** the server sends pushes itself, with VAPID keys it generates for itself.

Platform limits that shape the design:

- iOS 16.4 or later, and only after Add to Home Screen. The permission prompt must come from a tap.
- iOS notifications have no action buttons or images. An approval notification opens the decision screen; it can't approve in place. Android Chrome supports buttons.
- No silent pushes: every push shows a visible notification, so push can't drive background sync.
- Declarative Web Push (iOS 18.4+) shows notifications without a service worker. Send that format, with a service-worker fallback for other browsers.
- The installed PWA and its push subscriptions are tied to the origin, so the app's address must never change.

## Where agents run

Each project picks an execution environment. This builds on the environment-driver idea in `docs/06` and `plan/02`.

| Environment | Use for | Sandboxing |
|---|---|---|
| This PC | Trusted work, including Windows-native projects | Claude Code has no sandbox on native Windows |
| WSL distro | Linux toolchains on a Windows machine | Claude Code's sandbox works in WSL 2 |
| SSH machine | A home server or build box | That machine's own |
| Cloud sandbox | Low-trust tasks and the cloud product | The provider's isolation |

- **Policy:** low-trust tasks may only run in a sandboxed environment. "This PC" is for trusted work.
- **WSL driver:** runs commands with `wsl.exe -d <distro> --cd <path> -- <cmd>`, the way the SSH driver uses `ssh`. Keep repos on the distro's own disk, because working over `/mnt/c` is slow. A running command keeps the distro awake. Between runs WSL may stop it (`instanceIdleTimeout`, 15 s by default), which only costs a cold start. Don't change the user's global `.wslconfig`.
- Claude Code's docs draw the same line: native Windows for Windows-native projects, WSL 2 for Linux toolchains or sandboxing. Codex also appears to ship its own Windows sandbox; check its current state before relying on it.

## Cross-platform from day one

OS differences live in one platform module in the runner:

| Concern | Windows | macOS / Linux |
|---|---|---|
| Process trees | Job Objects | Process groups |
| Terminals | ConPTY | PTYs (the `portable-pty` crate covers both) |
| Shell | Git Bash if installed, otherwise PowerShell (Claude Code's rule) | bash / zsh |
| Deleting worktrees | Retry, because Windows won't delete open files | Plain delete |
| Paths | Never built as strings | Same |

CI runs on Windows, macOS and Linux from the first commit. "Linux now, Windows later" looks cheaper, but Unix assumptions spread through the code and become expensive to remove.

## Remote access: zerohead Connect

Modelled on T3 Code's T3 Connect (MIT; see Sources), with a smaller free tier, and with our own relay instead of a Cloudflare Tunnel per computer.

### What the user does

1. **On the computer:** Settings → Remote access → Sign in. A headless machine runs `zerohead connect`, which prints a link and a short code to approve on any device.
2. **On the phone:** open the Connect service's address, sign in to the same account, and tap the computer. Add it to the Home Screen once and allow notifications.

No names to pick, no QR codes, no VPN app, no domain.

### Pieces

| Piece | Job |
|---|---|
| Account service | Better Auth: sign-up and sign-in, device-code sign-in for headless machines, linking the account's computer and phone, enforcing the free-tier limit |
| Relay | Carries all traffic between the phone and the computer, forwards inbound webhooks, and sends push notifications |
| Hosted app | The same web app the server serves, built in hosted mode and served by the Connect service from its own address (one address for both) |
| On the computer | Signs in, keeps one outbound WebSocket to the relay, issues device logins |

### Sign-in and device login

- **Computer sign-in:** Better Auth's Device Authorization plugin (RFC 8628) gives headless machines the link-and-code flow. Combined with its JWT and OAuth Provider plugins, it issues audience-bound JWT access tokens. The Rust server verifies them locally against the account service's JWKS, with no call back to the service.
- **Token checks:** the server checks signature, issuer, audience, expiry, scopes and token type. Following Better Auth's guidance, disable the session-JWT paths (`/token` and the `set-auth-jwt` header) so a browser session JWT can't pass as an access token.
- **Phone login:** a signed-in phone asks for access to the computer. The computer issues a one-time pass bound to the phone's key, and the phone trades it with the computer, over the encrypted channel through the relay, for a session. The account service and relay never see that session. T3 Connect uses the same pattern.
- **Revoking:** unlinking the phone or the computer in the account revokes its access; the computer can also revoke sessions itself.

### How the relay works

- **One outbound connection per computer.** The computer opens one WebSocket to the relay and keeps it open, reconnecting when it drops. The phone connects to the same relay, which routes by computer ID and pipes messages both ways. Nothing on the computer accepts inbound connections.
- **One WebSocket protocol.** The app talks to the server over one WebSocket (requests and live events), whether it's on localhost or through the relay. Plain HTTP stays for file transfers.
- **End-to-end encryption.** The computer registers its public key with the account service when it signs in; the phone fetches and pins it when it links. Every message is then encrypted between the two, so the relay only sees ciphertext. Trust: the account service vouches for the computer's key, and the hosted app's code comes from us, so users still trust us for those two things.
- **Offline computers:** the phone shows the computer as offline. The relay doesn't queue app traffic.
- **Inbound webhooks** (routines, GitHub, Slack) arrive at a stable relay URL and are forwarded to the computer. Holding them while it's offline can be opt-in, as T3 does.
- **Previews** of dev servers running on the computer need HTTP forwarding through the relay. Build it when previews ship.
- **Hosting: Cloudflare Workers + Durable Objects.** One Durable Object per computer holds the computer's socket and the phone's socket. Pricing, read 2026-11-28: the free plan allows 100,000 requests a day; the paid plan includes 1 million a month, then $0.15 per million. Incoming WebSocket messages count 20:1, outgoing messages are free, and idle objects that can hibernate aren't billed for duration.
- Keep the transport behind one interface in the server, so another transport could be added later without changing the user experience.

### Why not a Cloudflare Tunnel per computer

T3 gives each computer its own Cloudflare Tunnel, and its relay only handles logins. We compared that with our own relay:

| | Cloudflare Tunnel per computer (T3) | Our own relay (chosen) |
|---|---|---|
| Path | Phone → Cloudflare → `cloudflared` on the computer | Phone → relay ← one outbound WebSocket from the computer |
| What we build | Tunnel lifecycle through Cloudflare's API (create, DNS record, delete when idle, reconcile); ship and supervise `cloudflared` on three OSes; CORS between the app's address and each computer's hostname | The relay pipe: authenticate both sides, route by computer ID, reconnect, backpressure |
| Traffic cost to us | None; Cloudflare carries it | Grows with traffic; small for chat, task updates, logs and diffs |
| Limits | 1,000 free tunnels per account (counting only online computers if idle tunnels are deleted), then $4.50 per tunnel per month. DNS: 200 records on a new free zone, 3,500 on Pro/Business | None of these |
| Who can read traffic | Cloudflare, because TLS ends at its edge | Only the phone and the computer |
| Any HTTP service on the computer | Works through the tunnel (previews, downloads) | Needs HTTP forwarding over the socket |

We chose the relay for fewer moving parts, no per-tunnel price, and end-to-end encryption. With 1 computer and 1 other device per free account, its traffic stays small. If HTTP forwarding for previews turns out to be too much work, tunnels can still be added later as a second transport for previews only.

### Free tier and limits

- **Free:** 1 computer and 1 other device of any kind (a phone, a tablet, or a browser on another computer) per account, enforced by the account service. Opening the app on the computer itself (localhost) doesn't count.
- **Paid:** more computers and devices. Prices and limits will be set once the free tier is in use.

### Version skew

The hosted app is always the latest version, but computers update on their own schedule. Version the API, keep the hosted app compatible with a range of server versions, and ask outdated servers to update. T3 removes the tunnel of an outdated host that has been offline for seven days and shows it a message asking for an update.

## Cloud product

- The same server binary on Linux, with one isolated instance per customer and its SQLite file on a persistent volume, backed up continuously to object storage (for example with Litestream).
- Accounts and billing live in the Connect service, with the same Better Auth accounts.
- Agents run in cloud sandboxes, or on the user's own machine through `zerohead runner`, which dials out to the cloud server, so no tunnel is needed.

## Repo layout (Proposed)

```text
crates/     Rust workspace that builds the single `zerohead` binary (server, runner, CLI)
web/        React PWA: served by the server, and deployed as the hosted app
connect/    Connect service: Better Auth accounts and the relay (TypeScript on Cloudflare Workers)
```

## Open questions

- **Paid tiers:** prices and limits, once the free tier is in use.
- **Domains:** the product domain is `zerohead.app` (bought on 2026-11-30, with `zerohead.dev`); the website is there. Still needed: the Connect service's address (the relay and the hosted app share it), so the docs still use `<domain>` placeholders for it.

## Sources

- WSL settings (`instanceIdleTimeout`, systemd): https://learn.microsoft.com/en-us/windows/wsl/wsl-config
- Claude Code on Windows: https://code.claude.com/docs/en/setup
- Declarative Web Push (WWDC25): https://developer.apple.com/videos/play/wwdc2025/235/
- PWA limits on iOS: https://www.mobiloud.com/blog/progressive-web-apps-ios/
- T3 Connect, user docs: https://github.com/pingdotgg/t3code/blob/3ce2145864f1e8b822cc8dff9c8cfdf39d9e450b/docs/user/remote-access.md
- T3 Connect, internals: https://github.com/pingdotgg/t3code/blob/3ce2145864f1e8b822cc8dff9c8cfdf39d9e450b/docs/internals/t3-connect.md
- T3 Code WSL backend mode: https://github.com/pingdotgg/t3code/issues/2346
- Better Auth device authorization: https://better-auth.com/docs/plugins/device-authorization
- Better Auth JWT and JWKS: https://better-auth.com/docs/plugins/jwt
- Better Auth on Cloudflare D1 (1.5 release notes): https://better-auth.com/blog/1-5
- Workers and Durable Objects pricing: https://developers.cloudflare.com/workers/platform/pricing/
- Cloudflare Tunnel limits (for the comparison): https://developers.cloudflare.com/cloudflare-one/account-limits/
- Tunnels for Platforms pricing (for the comparison): https://developers.cloudflare.com/tunnel/features/tunnels-for-platforms/
- DNS record quotas (for the comparison): https://developers.cloudflare.com/dns/manage-dns-records/
