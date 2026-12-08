# 19: zerohead on macOS and Windows

zerohead installs on macOS and Windows the way it does on Linux: one command, a per-user background
service, and the same signed updates.

> **Status: Approved by the owner 2026-12-08; milestones 1–3 built (build 107, 2026-12-08); 4–5 built
> (build 108, 2026-12-08). Released in 0.7.0 (2026-12-09); the site's `macos_windows` switch is on.** The owner's answers: unsigned script installs are published first so people can use
> zerohead on macOS and Windows now, and signed installers wait (§2); Apple Silicon only for now;
> the owner installs on the Mac after the release, and the Windows PC is tried from WSL (§7); agents
> on a Windows install run natively without a sandbox, and a WSL install is the Linux one (§6).
> Milestones 1–3 have not run on a real Mac or a real Windows install: they are linted for both
> from Linux (`scripts/cross-lint.sh`), and on the owner's PC only the task's XML, `schtasks`
> commands and the key files' Win32 calls (from PowerShell) were tried, under `zerohead-test-`
> names that were deleted after. A fix round after review (2026-12-09) keeps the running program in
> place on Windows, sets key files' access lists without ever widening them, gives tasks plain
> paths, deletes the helper's task, and more. §10 has what was decided while building.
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
>
> **Fix round 2026-12-09 (19c, after the first GitHub "Tests" run):** `install.ps1` reads the
> processor from the system (`HKLM\...\Session Manager\Environment`) when the environment names
> none, and says it could not be read rather than naming an empty processor. `test-install.ps1`
> removes a variable for `$null` instead of handing `$null` to `SetEnvironmentVariable` (which
> PowerShell passes as `''`): an empty `PROCESSOR_ARCHITEW6432` empties `PROCESSOR_ARCHITECTURE` in
> every 64-bit program started after it, the likely reason every PowerShell 7 run was refused. On
> Windows a harness found under the home folder is the file found (`pi.exe`), not the bare name.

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
- **The helper** outside the service: a one-off launchd job on macOS, and on Windows a scheduled
  task of its own (`\zerohead\<name>-update`; first planned as a detached process, which a task's
  job does not let go, §10). Same steps as `finish.rs`: stop, copy the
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

## 10. Milestones 1–3 as built (build 107, 2026-12-08)

The code is in `crates/runner/src/platform/` (`service.rs` with `service/launchd.rs` and
`service/task.rs`, `program.rs`, `private.rs`), `crates/update/src/lib.rs`, `crates/server/src/update.rs`
and `crates/cli/src/`. Decisions made while building it:

- **Windows task by `schtasks /Create /XML`, not COM.** The workspace has no COM bindings and the XML
  is a plain text the tests can read. It is written as UTF-16 with a byte-order mark and accepted
  from a shell without administrator rights; the `\zerohead\` folder is made by the first task
  and removed at uninstall when it is empty.
- **The task names the service by arguments.** A task has no environment of its own, so the task
  runs `serve … --service-name <name>` (and `--service-runtime` for a test task), hidden arguments.
  On Linux and macOS `serve` reads `ZEROHEAD_SERVICE_NAME` and `ZEROHEAD_SERVICE_RUNTIME` instead,
  as before. Only a name on the command line makes `serve` write its own log and let go of the
  console, so a terminal that kept the variable from a test is left alone (fix round). `service
  install` reads the task back without them, so its settings are kept as on Linux.
- **The task is read back with PowerShell's `Export-ScheduledTask`**, as UTF-8 written in hex:
  `schtasks /Query /XML` writes the console's code page and loses a name like `Zoë` in a path.
- **A second `%` in the arguments is refused,** in one argument or across them once joined: the
  Task Scheduler expands `%NAME%` in a task's arguments (tried on the owner's PC). A program path with `%`, `"` or a control character is
  refused too. Arguments are quoted the way `CommandLineToArgvW` reads them.
- **Windows' update helper is a task of its own** (`\zerohead\<name>-update`), not a detached
  process: a task's processes are in a job that forbids breakaway, and `/End` ends every process in
  it (both tried). `/End` on a task that is not running succeeds, so stopping the helper needs no
  other check. The helper deletes its own task last, whatever happened (a task's process outlives
  the deletion of its task, tried); a server that gives up on it ends and deletes it; a task that
  would not start is deleted. `service uninstall` on macOS also unloads the helper's ended job.
- **The task's settings:** at log-on (none for a test task), `InteractiveToken`, `LeastPrivilege`,
  a second start ignored while one runs, batteries allowed, no time limit, priority 5 (normal; the
  default 7 is below normal), restarted on failure every minute up to five times. Windows uses the
  user's own `PATH`, so no `PATH` is written into the task.
- **No console window on Windows:** `serve` and the helper, when started by a task, send their
  output to the log (moved to `.log.old` past 10 MB) and let go of the console (`FreeConsole`), one
  `unsafe` function kept to those two calls. On macOS launchd writes the log.
  Log lines carry no colour codes when the output is not a terminal.
- **macOS:** `stop` is `launchctl bootout` (waiting up to 90 seconds until `print` no longer knows
  the job), because a `KeepAlive` job that is only killed comes back; install writes the plist
  atomically, boots out the old job and bootstraps the new one. A test LaunchAgent's plist carries the
  `HOME` it was installed under, and so does its update helper's. Install and status ask `launchctl
  print gui/<uid>` first: without a desktop session (signed in over SSH only) nothing is written and
  the owner is told to start `zerohead serve` themselves. `main_pid` and the running state come from `launchctl print`,
  reading only the job's own lines; `listens_on` asks `lsof` for that one process.
- **Windows' process checks** use `sysinfo` (the process whose program is `zerohead.exe` and whose
  command line is this service's `serve`, the earliest if there are two) and `netstat -ano`, matched
  only on numbers and addresses, never on words a language could change. Whether the Task Scheduler
  runs is `sc.exe query Schedule`'s state number 4: install says there is no service manager, and
  status says it did not answer, instead of "not installed". Stopping the task always asks `/End`
  and checks its answer.
- **Systemd's words for the state on every system:** `active` while the server's process runs,
  `inactive` when not, so the update command and `ours()` read one vocabulary.
- **Keys on Windows** (fix round; `icacls /reset` first widened a file back to its folder's list):
  the security API through `windows-sys` (`platform::private`). The wanted list is the SDDL
  `D:P(A;;FA;;;<SID>)` (`OICI` for a folder): protected, this user alone, full control. A new key
  file is created with it (`CreateFileW` with that descriptor, `create_private`), so it is never
  open to others, not even empty, and keeps it when renamed into place. A file that is read again
  (`connector.key`, `connect-remotes.json`, `tui-device.json`, and `connect-link.json` on each of
  the server's half-second reads: two system calls, no process) is compared with the wanted list as
  Windows writes it back, and only when it differs replaced in one `SetNamedSecurityInfoW` call,
  which never widens it first, then checked again. The agents' MCP folder is made private while
  empty. A failure refuses the file, as a failed `chmod` does on Unix. Tried on the owner's PC with
  the same calls from PowerShell (no Rust there): a file that inherited eight entries came out with
  this user alone.
- **The swap on Windows** is two renames for `zerohead update`, and for the helper a copy of the
  program renamed to `.zerohead.previous.exe`, while the running server keeps its file (fix round:
  renaming the running file aside locked `.zerohead.previous.exe` to it when the helper did not
  start; `plan/10` §7). The names beside the program carry `.exe` on Windows. A path that goes into
  a task or a printed command is in its plain form, never `\\?\C:\...`, which `canonicalize` gives
  (a task with the plain form of such a path ran on the owner's PC).
- **`zip` with `deflate-flate2` only**, not `deflate`, which would also bring zopfli for writing.
- **The words zerohead prints** name each system's own commands (`launchctl`, `schtasks`,
  `Get-Content -Wait -LiteralPath`, the log file instead of `journalctl`), with the log's path quoted
  for the shell it is typed in. On Windows "Remove" says
  `zerohead service uninstall` and deleting the program's folder, since `install.ps1` is milestone 5's
  and its options are not fixed yet.
- **`scripts/test-install-macos.sh <program>`** checks the service commands with a test LaunchAgent
  (install, status, a second install, restart, a crash, uninstall, nothing left) in a temporary
  home on a free port. It skips, saying why, off macOS or without a GUI session. It has not run yet:
  it needs a Mac (CI's macOS runner, by hand through `tests.yml`, or the owner's).
