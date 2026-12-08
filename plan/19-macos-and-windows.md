# 19: zerohead on macOS and Windows

zerohead installs on macOS and Windows the way it does on Linux: one command, a per-user background
service, and the same signed updates.

> **Status: Approved by the owner 2026-12-08; being built.** The owner's answers: unsigned script
> installs are published first so people can use zerohead on macOS and Windows now, and signed
> installers wait (§2); Apple Silicon only for now; the owner installs on the Mac after the release,
> and the Windows PC is tried from WSL (§7); agents on a Windows install run natively without a
> sandbox, and a WSL install is the Linux one (§6).
>
> **Milestones 4 and 5 built 2026-12-08 (release and install, build 108; the service is build 107):**
> `scripts/release-macos.sh` and `scripts/release-windows.sh` (Git Bash, Windows' own `tar.exe`
> for the `.zip`, `+crt-static` checked in the import table), a reusable `release-build.yml` that is
> also the dry run (Actions, "Release build": builds and checks all three, keeps them a week,
> publishes nothing), `release.yml` signing and uploading the three all or nothing (one `.signed`
> each; every `latest/<platform>` only after every archive), the download Worker's `.zip`,
> `install.sh`'s macOS branch (an Intel Mac under Rosetta gets the Apple Silicon program, a plain
> Intel Mac one sentence), `install.ps1` (no `param` block, so a download cut short runs nothing;
> `-Uninstall` read from the arguments; the exit code in `$LASTEXITCODE`, never `exit`, so `iex`
> never closes the window), `scripts/test-install.ps1` (run on the owner's PC with a stand-in
> program, 52 checks, `HKCU\Environment` proved unchanged), and the site's second switch
> `macos_windows` (off: the words and `/install.ps1` wait for the first release with all three
> archives). The release jobs and the macOS install test have not run on GitHub yet.
>
> **Fix round 2026-12-09 (build 108b, after review):** `install.ps1` says it is for Windows before
> it reads anything Windows has (also for `-Uninstall`), asks for TLS 1.2 only (PowerShell 7.0 has
> no TLS 1.3 setting and Windows 10 cannot make that connection), reads zerohead's output as UTF-8
> (a data folder named outside ASCII came out wrong), waits up to 10 seconds for a program still
> held after `service uninstall`, and removes `.zerohead.copy`. The import table is read with
> `llvm-objdump` (`scripts/check-windows-imports.sh`; the release job adds rustup's `llvm-tools`).
> Both install tests use runtime mode; `test-install.sh` waits for launchd's new process after a
> restart and gives the script `lsof`; `test-install.ps1` runs in a folder named with a space and
> a letter outside ASCII and no longer tells `service uninstall` the data folder.

## 1. What there is today

- The program builds on all three systems, and process trees are started and killed on each
  (`crates/runner/src/platform.rs`: process groups, a Job Object on Windows). The tests were green
  on Windows and macOS in CI through the first build; since 2026-12-01 they run there only by hand
  (`tests.yml`). Nothing has been run by hand on either system.
- Linux only: the service (`crates/runner/src/platform/service.rs`, every function behind
  `cfg(target_os = "linux")`), the update helper and swap (`systemd-run`, `systemctl`;
  `crates/cli/src/finish.rs`, `crates/server/src/update.rs`), `zerohead restart`, the release build
  (`scripts/release-linux.sh`, one Linux job in `release.yml`), the platform name in the updater
  (`crates/update/src/lib.rs`, `linux-x86_64`) and the install command (`site/public/install.sh`
  refuses anything but Linux x86_64).

## 2. How it is installed: scripts first, unsigned

- **macOS:** the same `curl -fsSL https://zerohead.app/install.sh | sh`, with a macOS branch. A file
  fetched by `curl` carries no quarantine attribute, so Gatekeeper does not stop it, and the Rust
  linker gives an Apple Silicon program the ad-hoc signature macOS needs. Program in `~/.local/bin`
  as on Linux.
- **Windows:** `irm https://zerohead.app/install.ps1 | iex` in PowerShell (5.1 is on every Windows
  10 and 11). A file fetched by PowerShell carries no Mark of the Web, so SmartScreen does not ask.
  Defender can still flag a new unsigned program; milestone 5 checks this on the owner's PC.
  Program in `%LOCALAPPDATA%\Programs\zerohead\zerohead.exe`, added to the user's `PATH`.
- Both are checked against the release's SHA-256 as on Linux, and the program then verifies its own
  updates with zerohead's Ed25519 statement as it does today.
- **Later, not in this plan:** a signed and notarized `.pkg` and Homebrew on macOS, a signed MSI and
  winget on Windows (`plan/03`, "Installers"). They need an Apple Developer membership and a Windows
  signing account (§8).

## 3. The service

The same commands on every system: `zerohead service install | uninstall | status` and
`zerohead restart`, with the same rules (the settings written in, an update never moves an install,
refuse when something else answers on the port, wait for health, print the pairing link).

- **macOS: a LaunchAgent**, `~/Library/LaunchAgents/app.zerohead.<name>.plist`, loaded with
  `launchctl bootstrap gui/<uid>`, `RunAtLoad` and `KeepAlive` on crash only, the installing
  terminal's `PATH` written in (as the systemd unit does), logs under the data folder. Restart is
  `launchctl kickstart -k gui/<uid>/<label>`, status `launchctl print`. It runs while the owner is
  logged in, which a Mac nearly always is.
- **Windows: a scheduled task at log-on**, `\zerohead\<name>`, for the current user, "run only when
  logged on", no admin rights (a real Windows service needs them). Created through the Task
  Scheduler's COM interface or `schtasks /Create /XML`, restarted on failure, no time limit, no
  console window (the server already writes its own log). Restart ends and runs the task.
- `Service::main_pid` and `listens_on` get a version for each system through `sysinfo` and the
  OS's own listing, so the "is this our process" check keeps working.
- Tests use the runtime-mode idea of `scripts/test-install.sh`: a test name, a temporary home, a
  free port, never `app.zerohead.zerohead` or `\zerohead\zerohead`, never port 4747.

## 4. Updates

`plan/10` §7 already chose the shape:

- **Platforms** `macos-aarch64` and `windows-x86_64` (`macos-x86_64` only if the owner wants Intel
  Macs). The archive is `.tar.gz` on macOS and `.zip` on Windows; the statement signs whatever file
  it names. `zerohead-update` learns to unpack a `.zip` (the `zip` crate, `deflate` only).
- **The swap** moves into the runner's platform module. Windows cannot overwrite a running program
  but can rename it: the running `zerohead.exe` becomes `.zerohead.previous.exe` and the new one
  takes its name.
- **The helper** outside the service: a one-off launchd job on macOS, a detached process
  (`DETACHED_PROCESS`, its own Job Object) on Windows. Same steps as `finish.rs`: stop, copy the
  databases, swap, start, wait for the new version, or go back and skip it.
- The hold, the trial and every spending rule are the engine's and do not change.

## 5. Releases

- `release.yml` gains a macOS job (`macos-latest`, Apple Silicon) and a Windows job
  (`windows-latest`, `x86_64-pc-windows-msvc`, static CRT). Both build with `embedded-web,updater`,
  check the features as Linux does, and run the program once to see it serve the web app. The
  repository is public, so these runners cost nothing.
- The `sign` and `publish` jobs take the extra archives: one `.signed` statement per platform, and
  `latest/<platform>` written last for each.
- `site/worker/download.js` serves the new platform names. `install.sh` picks `macos-aarch64` from
  `uname`; `install.ps1` is served like `install.sh`, behind the installer switch.

## 6. Agents on each system

- **A Windows install** runs agents natively, as the owner, with no sandbox: Claude Code has none on
  native Windows (`plan/03`, "Where agents run"). Codex keeps its own `sandbox` setting. The
  harness check finds `claude.exe`, `codex.cmd` and the rest on the Windows `PATH`; Claude Code on
  Windows also needs Git for Windows, which the harness check names when it is missing.
- **A WSL install** is the Linux install, unchanged.
- **Note for the owner:** zerohead does not turn on Claude Code's sandbox anywhere today, on Linux
  either; a Claude Code agent runs with whatever its own settings say. Turning it on by default
  where it works (Linux, WSL 2, macOS) would be a separate change with its own plan.
- **macOS** runs agents like Linux.
- The data folder: `~/Library/Application Support/zerohead` on macOS, `%LOCALAPPDATA%\zerohead` on
  Windows (`plan/06` decision 55). On Windows the files that hold keys get an ACL for the current
  user only, the Windows form of mode `0600`, which closes `plan/06` question 12.

## 7. Trying it for real

- **Windows:** the owner's PC is reachable from this WSL machine (`powershell.exe`). It has Git but
  no Rust or build tools, and 30 GB free, so nothing is built there: CI builds the program and the
  PC only installs and runs it, under a test task name, a temporary data folder and a free port,
  then uninstalls and checks that nothing is left (a PowerShell `test-install.ps1`, the twin of
  `scripts/test-install.sh`). Never the owner's real install once there is one.
- **macOS:** CI's macOS runner runs `scripts/test-install.sh` with a test LaunchAgent. The owner's
  Mac runs the published command once by hand, or over SSH if the owner sets that up.
- `tests.yml` (by hand) is run on all three systems before each milestone's pull request.

## 8. What the owner provides

- **Now:** nothing more. The free CI runners build both systems.
- **For a real check:** an hour on the Mac at milestone 4 (or SSH access), and the PC staying
  reachable from WSL at milestone 5.
- **Later, for signed installers:** an Apple Developer Program membership (99 USD a year) with a
  Developer ID Application certificate and an App Store Connect API key for notarizing; for Windows,
  an Azure Trusted Signing account (check that it takes individuals in Malaysia) or an OV
  code-signing certificate. Both go into the `release` environment as secrets.

## 9. Milestones

Each is its own branch and pull request.

1. **macOS service:** the LaunchAgent backend, `restart`, tests on CI's macOS runner.
2. **Windows service:** the scheduled task, `restart`, the user-only ACL on key files, tests on
   CI's Windows runner.
3. **Updates on both:** platform names, `.zip`, the swap and the helper per system,
   `scripts/test-update.sh`'s idea on each.
4. **macOS release and install:** the release job, the download Worker, `install.sh`'s macOS branch,
   the site's install words and docs. Tried on the owner's Mac. Merging publishes nothing until the
   next version change.
5. **Windows release and install:** the release job, `install.ps1`, `test-install.ps1`, the site.
   Tried on the owner's PC.

`AGENTS.md`, `plan/03` and `plan/06` change with each milestone that makes them wrong.
