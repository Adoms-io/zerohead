# 10: Auto update

How an installed zerohead keeps itself up to date: how it finds a release, how it knows the release is really zerohead's, how it replaces itself without cutting a run short, and what the owner controls.

> **Status (2026-12-07): approved, being built.** The owner asked for it on 2026-12-06 and took every recommendation of §10 on 2026-12-07 ("Go with recommendations"). Milestones in §9 are built in order. Where it changes a rule in `plan/03` or `plan/05`, the change is named here and moves into those files when it is built.

## 1. What exists today

- **Releases.** A change of `version` in `Cargo.toml` that reaches `main` publishes a release (`.github/workflows/release.yml`). `scripts/release-plan.sh` tags the commit `v<version>`; a version is always three numbers. `scripts/release-linux.sh` builds one static Linux x86_64 program with the web app inside, and `scripts/release-upload.sh` puts it in the R2 bucket `zerohead-downloads`:

  ```text
  releases/<version>/zerohead-<version>-linux-x86_64.tar.gz          the program, LICENSE, README
  releases/<version>/zerohead-<version>-linux-x86_64.tar.gz.sha256   its SHA-256
  latest/linux-x86_64                                                version=, file=, sha256= lines
  ```

  Nothing published is replaced. The checksum goes up before the archive and `latest/` last, and `latest/` never moves back to an older version. The build job holds no secret; only the upload job holds the bucket's keys, and it runs no build or dependency code.
- **Downloads.** `site/worker/download.js` serves the bucket at `https://zerohead.app/download/<key>`: GET and HEAD only, `latest/` cached for 5 minutes, `releases/` for a year.
- **Installing.** `curl -fsSL https://zerohead.app/install.sh | sh` reads `latest/linux-x86_64`, downloads the archive, refuses it on a checksum mismatch, checks that the new program runs beside the old one (`~/.local/bin/.zerohead.new`), renames it over `~/.local/bin/zerohead` (or `$ZEROHEAD_INSTALL_DIR`), and runs `zerohead service install`.
- **The service.** `zerohead service install` writes `~/.config/systemd/user/zerohead.service`, which runs `serve --no-pairing-code` with the `--home`, `--bind` and `--port` the unit had already (read back from its `ExecStart=`), and the `PATH` of the terminal that ran it. It restarts the unit and waits until the unit's own main process listens on the port and answers `/api/health`. `Restart=on-failure`, `RestartSec=10`, at most 5 starts in 300 seconds, `TimeoutStopSec=60`. Stopping the server cancels the runs that are going (`Engine::shutdown`), as Ctrl-C does.
- **What the program knows about itself.** `/api/health` answers `{ok, version}`. `auth.login` and `connect.status` answer `server: {version, api_level, min_app_level}`; `API_LEVEL` is 7 (remembered computers, `plan/08`). The web app judges a computer by `api_level` (`web/src/api/serverInfo.ts`). The app already has one update notice, "A new version of zerohead is ready.", which is the PWA's own: it appears when the browser has a newer copy of the web app and offers Reload.

**What an update means today:** the owner runs the install command again. `zerohead service install` prints "Update: `curl -fsSL https://zerohead.app/install.sh | sh`" among its commands. Restarting the service in the middle of that update cancels any run that is going: nothing waits for runs to end. No program checks for a release by itself.

## 2. Finding an update

**Where.** The server asks `GET <update address>/latest/linux-x86_64`. The update address is `https://zerohead.app/download` by default, the same place `install.sh` reads. It is fixed in a release build (milestones 2 to 4 decided it): there is no `ZEROHEAD_UPDATE_URL`, no flag and no setting, because an environment variable that moves the address would let whoever can set it point every update at a server of their own (the signature would still refuse an unsigned release, but the program would ask where it was not meant to). Tests give the server an `Updater` built with `crates/update`'s `test-support` feature (`Updater::for_test`: a loopback address and a key made at run time). A release never needs a new address: the site keeps serving `/download/*`.

**How often.** Once, 10 minutes after the server starts (so a crash loop never hammers the site), then every 24 hours, with up to an hour of random delay so computers do not all ask at the same minute. The owner can also ask at any time (§6). In the mode "off" nothing is asked unless the owner asks by hand.

**What it sends.** One plain GET, with `User-Agent: zerohead`: no version, no install ID, no cookie, no query string, nothing about the owner, the computer or its companies. The site's host (Cloudflare) sees the computer's IP address and the time, as it does for any download; nothing can avoid that short of not asking. When `latest/` names a later version, the check also fetches that release's signed statement (§3, a few hundred bytes), so a version is only ever shown as available once its signature is good. The archive is fetched only when the program is about to update.

**Reading the answer.** `latest/` is only a pointer; nothing is trusted until the signed statement (§3) agrees with it. The program accepts the answer only when:

- `version` is three numbers (`release-plan.sh` allows nothing else), and `file` is exactly `zerohead-<version>-linux-x86_64.tar.gz`;
- the version is later than the running one (`semver`, already in `Cargo.lock`). Equal or older is "up to date". **The updater never moves to an older version**, whatever the answer says.

Anything else is "could not read the list of releases". A refused connection, a timeout (10 seconds to connect, 30 in all), a status other than 200, or a body over 4 KB is "could not reach zerohead.app". Neither is an error the owner must act on. The program writes the result and the time on the update state (§6) and tries again at the next check. Settings shows "Last checked 3 days ago: could not reach zerohead.app" only after a week without a good answer; before that the failure is in the log and in `zerohead update --check`.

## 3. Trust

**The gap today.** The `.sha256` file sits in the same bucket as the archive, and `latest/` names the same checksum. Whoever can write to the bucket, or serve `zerohead.app`, can publish an archive with a matching checksum. The checksum proves the download arrived whole. It does not prove zerohead made it. An updater that installs whatever the site names, by itself, on every computer, would turn one stolen bucket key into code running on every install. So the updater installs nothing that is not signed.

**What is signed.** One statement per release, made in the release workflow with an Ed25519 key that never leaves GitHub's secrets:

```text
releases/<version>/zerohead-<version>-linux-x86_64.tar.gz.signed

zerohead release
key=<first 16 hex characters of the SHA-256 of the public key>
platform=linux-x86_64
version=0.2.0
file=zerohead-0.2.0-linux-x86_64.tar.gz
sha256=<the archive's SHA-256>
signature=<base64 of the Ed25519 signature of every line above, newlines included>
```

The version, the platform, the file name and the checksum are signed together, so an older signed release cannot be passed off under a newer version, nor a Linux one under another platform. The program builds its decision only from the statement: the version it compares (§2) is the signed one, and it must equal what `latest/` named, or the answer is odd and nothing happens.

**How the program checks it.** The public keys are built into the program (a list of at most two, for rotation; below). Verifying uses Ed25519 from `ring`, already in the tree through `rustls`, so no new crypto dependency. The order is:

1. Fetch `latest/linux-x86_64`; stop if it is not a later version.
2. Fetch the `.signed` statement; check the key is one of the built-in ones and the signature is good; check platform, version and file equal what was asked for. A check (§2) stops here and records the version as available.
3. When updating: download the archive (at most 200 MB, to a temporary file beside the program, §4); its SHA-256 must equal the signed one.
4. Unpack only `zerohead-<version>-linux-x86_64/zerohead` from it, and check that the new program runs and says `zerohead <version>`.

**On a mismatch** (unknown key, bad signature, a field that disagrees, a checksum that differs): the download is deleted, nothing is changed, and the state says "The download of 0.2.0 is not signed by zerohead, so nothing was changed." That version is not tried again until a later one appears, so a bad release never makes the program download in a loop. It is shown in Settings → Updates and by `zerohead update --check`, in plain text, not amber: there is nothing for the owner to decide, and the running version is untouched.

**In the release workflow.** A new job, `sign`, between `linux` and `publish`:

- It is the only job that holds the signing key (secret `RELEASE_SIGNING_KEY`, an Ed25519 private key in PEM). The build job runs dependency code and holds no secret; the upload job holds the bucket's keys and never the signing key. Stealing one secret is not enough to put a release on computers.
- It runs only `scripts/release-sign.sh`: it reads the built folder's `latest/linux-x86_64`, writes the statement, and signs it with `openssl pkeyutl -sign -rawin` (OpenSSL 3, on GitHub's runner already). Nothing is installed and no dependency runs.
- It hands the `.signed` file to `publish` as an artifact.

`scripts/release-upload.sh` then uploads, in this order: the `.sha256`, the `.signed`, the archive, `latest/`. The `.signed` file follows the same rules as the others: never replaced, and a re-run that finds it published keeps the published one. A re-run for a version whose archive is up but whose `.signed` is missing (a release published before signing existed) uploads nothing new for it. `scripts/test-release-upload.sh` covers the new file with its stand-in bucket.

**Releases before signing.** 0.1.0 to 0.1.4 have no statement and no updater. A computer on one of them updates once by the install command, which brings the updater; from then on every release is signed. The updater never installs an unsigned release.

**`install.sh`.** It keeps checking only the checksum. It is served from the same site as the files, so a signature check inside it proves little against someone who controls the site. It could check the signature when `openssl` is present (§10, question 5).

**Rotating the key.** The program accepts a list of up to two keys. To rotate: ship a release that carries the old and the new key, sign later releases with the new one, and drop the old key from the list a few releases on. A computer that skipped every release carrying the new key is told "not signed by zerohead" and updates once by the install command. If the private key is stolen, a release cannot revoke it from computers that never update; the owner rotates at once and says so on the site. That limit is accepted.

**What the owner sets up**, once, before the signing milestone:

1. On the owner's own computer: `openssl genpkey -algorithm ed25519 -out zerohead-release.pem`, then `openssl pkey -in zerohead-release.pem -pubout`.
2. GitHub: Settings → Environments → New environment `release`, limited to the `main` branch and `v*` tags; in it, the secret `RELEASE_SIGNING_KEY` with the whole PEM file. The `sign` job uses that environment, so no other workflow can read the key.
3. Keep a copy of the PEM file offline (a password manager or an encrypted disk), then delete the working copy. An agent never sees the private key.
4. Give the public key (the `-pubout` text) to the builder; it is committed in `crates/update/src/keys.rs` and is public.

## 4. Applying an update

All of this is proposed for Linux with the `systemd --user` service. §7 says what changes on macOS and Windows.

**Which programs update themselves.** Only a release build. A new cargo feature `updater` is turned on by `scripts/release-linux.sh` only, next to `embedded-web`. A build from source (`cargo run`, `cargo build`) has no updater: `zerohead update` says "This zerohead was built from source. Update it with git pull and cargo build." and the server never checks. A release program also needs to be able to replace itself: it finds its own file (`std::env::current_exe()`, which on Linux is the real file behind any symlink), and that file and its folder must be this user's and writable. Otherwise, for example a copy an administrator put in `/usr/local/bin`, it checks and tells, and says "zerohead is in a folder this user cannot change. Update it the way it was installed." It never asks for `sudo`.

**Download and check.** Into the program's own folder, so the final rename is on the same file system: `.zerohead.download` while it downloads, then `.zerohead.new` once §3's steps 2 to 4 pass. Unpacking needs `flate2` and `tar` (both MIT or Apache-2.0); they are the only new dependencies, and they keep one archive per release, the same one `install.sh` uses. A failed or cut download deletes its file; a `.zerohead.download` left by a crash is deleted at the next try.

**Which unit.** The server updates itself only when it really is the service's main process. The unit's name is the existing setting `ZEROHEAD_SERVICE_NAME` (default `zerohead`), which `zerohead service install` now also writes into the unit (`Environment=ZEROHEAD_SERVICE_NAME=<name>`), so a test unit's server knows its own name. The variable alone proves nothing (a terminal can export it), so the server also asks systemd for that unit's `MainPID` and checks that it is its own process, as `listens_on` already does. Anything else is "not run by the service" (below).

**The server's part.** With the hold on and no run going (§5), the server hard-links `zerohead` to `.zerohead.previous` (replacing an older one) and starts a helper outside its own unit. It does not touch `zerohead` itself. The server cannot restart itself and watch the result: stopping the unit kills every process in the unit's control group, a child included. So:

```text
systemd-run --user --collect --unit=<service name>-update --setenv=PATH=<the server's PATH> \
  <program folder>/.zerohead.previous update --finish --service <service name> --to <version> --home <data dir>
```

The helper is the **old** program (`.zerohead.previous`), the one known to work, so a broken new release cannot break its own rollback. If the helper has not stopped the server within 5 minutes, the server deletes `.zerohead.new`, lifts the hold and records that the update did not finish. The program file never changed, so the next start, whenever it comes, is the old version.

**The helper's part**, in this order:

1. `systemctl --user stop <unit>`. No run is going, so nothing is cancelled.
2. **Copy the data.** `crates/store` refuses a database "written by a newer zerohead", so once the new version has started and migrated, the old program can no longer open the data. With the unit stopped and nothing writing, the helper copies `instance.sqlite` and each `companies/<id>/company.sqlite` with SQLite's backup API into `<data dir>/updates/<old version>/`. Memory repositories, run logs and `memory-index.sqlite` are not copied: no migration touches them today, and a release that changes them must say how it goes back. Only the last copy is kept; the next successful update deletes it.
3. Write the update state `trial: <version>` in `instance.sqlite`.
4. Rename `.zerohead.new` over `zerohead` (atomic: at every moment `zerohead` is a whole program).
5. Run `<program folder>/zerohead service install` (the new program at its usual path, never `.zerohead.previous`, so the unit always names `zerohead`), without the pairing link (a new hidden flag, so no code reaches the journal). It rewrites the unit with the settings it already has (the data folder, the address, the port and the `PATH`, which is why `--setenv` passes it), starts it, and waits until the unit's own main process listens on the port. The helper then waits, up to 60 seconds in all, for `/api/health` to answer the new version, and writes `done`.

- **Started on trial.** A server that starts and finds itself on trial starts no run until the helper writes `done` (§5). If the helper is gone, the server ends its trial by itself after 3 minutes: it answers health, so it works.
- **Rollback.** When the new version does not answer in time, the helper stops the unit, runs `systemctl --user reset-failed <unit>` (so the start limit, 5 in 300 seconds, does not block the old one), puts back the copied databases (deleting their `-wal` and `-shm` files), renames `.zerohead.previous` over `zerohead`, runs `<program folder>/zerohead service install` again, and records "0.2.0 did not start, so zerohead went back to 0.1.4." That version is then skipped until a later one is published (§3). What can be lost: only what the owner changed through the new version during its trial, at most a minute.
- **If the helper itself dies** between stopping and starting the unit (a few seconds), the service stays stopped until the owner's next login or `systemctl --user start`. Whichever program is in place is whole; if it is the new one, it starts on trial and ends it by itself. No run is lost, because none was going.
- A transient unit's output goes to the journal (`journalctl --user -u <service name>-update`); the helper writes no secret and no code there.

**When the program is not run by the service.**

- **`zerohead serve` in a terminal**, or a unit written before this change: the server checks and tells, whatever the mode, and never replaces itself while it runs. `zerohead update` from another terminal downloads, checks and swaps the file (with `.zerohead.previous`), and says "Updated the program to 0.2.0. Restart zerohead serve to use it." The owner restarts it; stopping it cancels runs, as Ctrl-C does today, and that is the owner's own act.
- **No service manager at all** (a container, WSL without systemd): the same as above.
- **Not running at all:** `zerohead update` swaps the file. With the service installed but stopped, it also says "Start it with `systemctl --user start <name>`"; it does not start it.

**Uninstall.** `install.sh --uninstall` also removes `.zerohead.previous`, `.zerohead.new` and `.zerohead.download` beside the program, and leaves `<data dir>/updates/` with the rest of the data.

## 5. Spending safety

An update must never cut a run short, never make an agent run again, and never wake one. A cancelled run loses its work, and one that reported no usage yet is charged an estimate (`plan/05` §7), so cancelling to update is never allowed.

**The hold, in the engine.** "No run is going" is only true at one moment if nothing can start a run after it is read. So the hold is part of the engine, under the same lock the scheduler takes when it claims a wakeup, not a check made from outside:

1. `Engine::hold_for_update()` sets the hold. From the next tick, the scheduler claims nothing: wakeups stay pending, exactly as for a paused agent. No wakeup is created, dropped or changed. `agents.run_now` answers `conflict`, "zerohead is updating; this run starts when it is done", and creates no wakeup either (the owner presses it again after).
2. It answers how many runs are going, and also counts an agent tool install that is going (`harness.install`), since a restart would cut it too.
3. The server waits until that count is zero. Runs always end: each has a time limit (`ZEROHEAD_RUN_TIMEOUT_S`, 30 minutes by default). Then it starts the helper (§4), which stops the server, copies the data and swaps. The hold stays on until the process stops.
4. If the helper has not stopped the server within 5 minutes, `.zerohead.new` is deleted, the hold is lifted and the state says "The update to 0.2.0 did not finish". That version is not tried again by itself (§3); the owner can press Update. (The server first stops the helper's own unit, `<unit>-update`, so a slow helper cannot cut a run after the hold is lifted, and the helper looks for `.zerohead.new` again right before it stops the service.)

**After the restart.** The new server starts on trial: no run starts until the helper writes `done` (§4), so a rollback never cuts a run. Then the scheduler works as after any start. Restart recovery finds no orphaned run, because none was going. Pending wakeups run in their usual order; they were pending before the update and would have run anyway. Heartbeats are due from the last run's end, which is in the database, so a restart does not make one due. Nothing in the update path creates a wakeup, and its events (`update.changed`, below) are install events, which wake nobody, like every report.

**When it waits.** In automatic mode the server first waits up to 1 hour for a moment when no run is going, checking each tick, and holds only when it finds one, so the owner's agents are not delayed when a gap comes on its own. After an hour it holds anyway, so busy agents delay the update by at most one run's time limit. While held, Home says it in a sentence: "Holding new runs to update zerohead. 1 run is still going." The agents' state is unchanged; their wakeups simply wait.

**Budgets and usage windows** are not touched. The hold reserves nothing and charges nothing.

## 6. The owner's control

**Three modes**, kept in `instance.sqlite` (a new install-wide table, `update_state`, with the mode, the last check, its result, the version available, a version to skip, and the phase of an update going on):

| Mode | Checks | Downloads | Applies |
|---|---|---|---|
| Off | Only when the owner asks | Only when the owner asks | Only when the owner asks |
| Notify | Every day | Only when the owner presses Update | Only when the owner presses Update |
| Automatic | Every day | When a later signed release appears | By itself, as in §5 |

**Proposed default: automatic** (§10, question 1). An unset mode reads as the default, so the owner who installed with the command and never opened Settings is kept up to date.

**Where it shows.**

- **The app: Settings → Updates.** One line of state and one control. "zerohead 0.1.4. Up to date, checked 2 hours ago." / "0.2.0 is available. [Update now]" / "Updating to 0.2.0: waiting for 1 run to end." / "Restarting to finish the update." / "Updated to 0.2.0 on 6 Dec." / "0.2.0 did not start, so zerohead went back to 0.1.4." Below it the three modes, and [Check now]. Plain text, no amber: an update is not something that needs the owner now (`DESIGN.md`: amber is only for what needs the owner).
- **The app: a notice**, in notify mode only, when a version is available: one calm line at the top, "zerohead 0.2.0 is available. [Update] [×]", dismissed per version, in the same quiet style as the reconnect line. It is a different notice from the PWA's "A new version of zerohead is ready. Reload", which still appears by itself after the server updated and serves the new web app. No push notification for updates.
- **The command line.**
  - `zerohead update --check`: asks the site now (in every mode), prints the running version, the latest, and what would happen ("0.2.0 is available. Run zerohead update to install it." or "Up to date."), and the last error if any. Changes nothing.
  - `zerohead update`: checks and updates now. When the service is running it asks the server to do it, by writing a request in `instance.sqlite` (the same way `zerohead pair` writes a pairing code), then follows the state and prints each step until the new version answers. Ctrl-C stops the waiting, not the update. Without the service, it does §4's "not run by the service".
  - `zerohead update --mode off|notify|auto`: sets the mode (works without the server, like `zerohead harness`).
  - `zerohead update --finish …` is the helper's (hidden).
  - `zerohead status` gains a line: "Updates: automatic. 0.2.0 is available."
  - `zerohead service install` prints "Update: `zerohead update`" instead of the install command, and "zerohead updates itself; `zerohead update --mode notify` to choose yourself."
- **The terminal UI** (`crates/tui`, `plan/09`): Settings gains Updates with the same state line, the mode and Update now, with the same rule for remote devices below. Update now and a change of mode are under the `keys.rs` rule (a held Enter never sends) and in the sweep test; Update now is behind a confirmation (milestone M6b).

**The protocol** (`plan/05` §3; API level 8):

- `update.status` → `{mode, running, available?, phase, checked_at?, last_error?, can_update, why_not?}`. `can_update` is false for a build from source, a folder the user cannot change, or a server not run by the service, with `why_not` in words.
- `update.check` asks the site now and answers the status. `update.apply` starts §5 for the available version. `update.set_mode {mode}`.
- `update.changed {status}`: an install event with no `company_id`, shaped like `connect.changed`.
- `API_LEVEL` becomes 8 (7 is remembered computers, `plan/08`). The app gets `UPDATE_API_LEVEL = 8` in `serverInfo.ts` and shows Settings → Updates only on a computer of that level; an older computer shows nothing about updates.

**Remote devices.** A session that came through the Connect relay (`Session::remote`) may call `update.status`, see the notice and the state, but `update.check`, `update.apply` and `update.set_mode` answer "Do this on the computer itself.", as pairing does today. A local socket bound to a remembered computer with `auth.login {remote_id}` (`plan/08`) is carried to that computer, which sees a remote session and refuses the same way; the app and the terminal show that computer's refusal in its words. The update state shown is always that of the computer the socket reaches. In automatic mode the computer updates anyway; the remote app sees "Restarting to finish the update", then its usual reconnecting line (`1000 server_stopping`) and the new version. The owner may decide otherwise (§10, question 4).

## 7. macOS and Windows

Neither is built. The design leaves room for them:

- **The platform name** is already in the bucket's layout (`latest/<platform>`) and in the signed statement (`platform=`). macOS would be `macos-aarch64` and `macos-x86_64`, Windows `windows-x86_64`. The archive format can differ per platform (a `.zip` on Windows); the statement signs whatever file it names.
- **Replacing the program** goes into the runner's platform module (`crates/runner/src/platform/`), next to the service: Windows cannot overwrite a running program, but it can rename it, so there the running file is renamed to `.zerohead.previous` and the new one put in its place.
- **Restarting** is the service's job: `launchctl kickstart -k gui/<uid>/<label>` for a LaunchAgent, and whatever the Windows per-user service becomes. The helper outside the service is a one-off launchd job on macOS and a detached process on Windows.
- **Code signing.** macOS and Windows releases will also be signed and notarized by their platforms' own rules (`plan/03`, "Installers"). zerohead's own statement is still checked: it is what ties a download to zerohead's release, whoever hosts it.
- **Package managers** (Homebrew, winget, later Linux packages) update the program their own way. A program installed by one says so at build time (`updater` off, or a "managed by" note), and `zerohead update` says "Update zerohead with Homebrew."

## 8. Tests

Every test runs on this machine, against things it makes itself:

- **A stand-in download server** on loopback, serving a folder laid out like the bucket (`latest/linux-x86_64`, `releases/<version>/…`), with `ZEROHEAD_UPDATE_URL=http://127.0.0.1:<port>`. It can answer slowly, cut a body short, answer 500, or serve a body that is too large.
- **A made-up signing key built at run time.** The test makes an Ed25519 key pair when it starts, signs its statements with it, and gives the public key to the program under test. Release builds have no way to accept another key: the override is a feature, `test-support`, that only tests turn on (like the runner's `test-guard`), and `scripts/release-linux.sh` checks that the release program ignores the test variable. No key is committed for tests.
- **A program in a temporary folder.** The program that updates is a copy of the test build in a temporary folder; the "new release" is another copy that reports a later version (under `test-support` a version can be made up at run time), or a broken one that exits at once, to test rollback.
- **The service in runtime mode**, with a test name, a temporary `HOME` and data folder and a free port, as `scripts/test-install.sh` does (`ZEROHEAD_SERVICE_RUNTIME=1`). The helper's transient unit is named after the test service, never `zerohead-update`.
- **Never** the real `zerohead.app` or the bucket, the real `~/.local/bin` or `~/.config/systemd`, the owner's own `zerohead` service, or port 4747.

What they check:

- Finding: later, equal and older versions; an odd `latest/`; a failure to connect; offline for a week.
- Trust: a good statement; an unknown key; a bad signature; a statement whose version, platform or file differs from `latest/`; an archive whose checksum differs. In each bad case nothing is changed and the version is not tried again.
- Applying: the swap leaves a whole `zerohead` at every step; `.zerohead.previous` is kept; a build from source and an unwritable folder refuse in words.
- Spending safety, in the engine with the fake agent: a run going (`hang`, cut by its own time limit) keeps the update waiting and is not cancelled; no run starts while held; wakeups made before and during the hold are still pending after it and run once; nothing in the update creates a wakeup; `agents.run_now` while held creates none; a new server on trial starts no run.
- Rollback: a broken new release brings the old version back, with its copied databases, and the version is skipped.
- Remote: a relay session gets "Do this on the computer itself." from `update.apply`, `update.check` and `update.set_mode`.
- The end-to-end gate (`crates/server/tests/e2e.rs`) stays green.

## 9. Milestones

Each is one builder's work, on its own branch with a pull request. The order matters: M1 must be in a release before any program with the updater can trust one.

| | What | Checked by |
|---|---|---|
| M1 | **Signing (built 2026-12-07, not yet used by a real release: the owner has to set up the key first).** `scripts/release-sign.sh`, the `sign` job in its `release` environment, `.signed` in `release-upload.sh`'s order and rules, the statement's format written in `plan/05` §2. The owner sets up the key first (§3). | `scripts/test-release-upload.sh` with the new file; a test of `release-sign.sh` with a key made at run time, verified with `openssl`; actionlint. The first real release after it has a `.signed` file that verifies. The statement's format, the bytes signed and the `key=` rule are in `plan/05` §2. |
| M2 (built 2026-12-07) | **`crates/update`**: read `latest/`, compare versions, verify the statement, download with its limits, check the checksum, unpack the program, check it runs. No CLI, no server. | Unit tests with the stand-in server and a key made at run time; every case of §8's "Finding" and "Trust". |
| M3 (built 2026-12-07) | **`zerohead update` without the service**: the `updater` feature, `--check`, `--mode`, the swap with `.zerohead.previous`, the refusals for a source build and an unwritable folder, `update_state` in `instance.sqlite`. `install.sh --uninstall` removes the leftovers. | Tests with a program in a temporary folder; `scripts/test-install.sh` for the uninstall. |
| M4 (built 2026-12-07) | **The hold in the engine and the server's side**: `Engine::hold_for_update`, the counts, the daily check, the `update.*` methods and event, `API_LEVEL` 8, the remote refusal, the request written by `zerohead update`, the trial at start. Applying stops before the swap (it waits, then reports ready). | Engine tests with the fake agent (§8, "Spending safety"); server tests of the methods and the remote refusal; e2e gate. |
| M5 (built 2026-12-07) | **Swap, restart and rollback through the service**: the data copy, the helper by `systemd-run`, `ZEROHEAD_SERVICE_NAME` in the unit and the `MainPID` check, `service install` without the pairing link, health at the new version, rollback, skipping a failed version. | `scripts/test-update.sh` (runtime mode, a test unit): a good update, a broken one rolled back, an update while a run is going; tests with a fake service manager for each helper step and the rollback; `scripts/cross-lint.sh`. |
| M6 | **The app**: Settings → Updates, the notice in notify mode, Home's line while held, `UPDATE_API_LEVEL`. | Web unit tests; a browser test with the stand-in server and the fake agent; both themes and 360 px. |
| M6b | **The terminal UI**: Settings → Updates in `crates/tui`, the state line, the mode, Update now behind a confirmation, all under the `keys.rs` rule. | TUI snapshots at 80×24 and 120×40; the sweep test covers the new actions; a remote session's refusal in the app's words. |
| M7 | **Words**: the site's install docs ("Updates"), `README.md`, `AGENTS.md`, `plan/03` and `plan/05`, `PRODUCT.md` (principle 4 names the one exception the owner approved: the daily update check, which carries nothing about the owner and can be turned off), the commands `service install` prints. | `pnpm --dir site check`; the site's link check. |

**M2 as built (`crates/update`, 2026-12-07).** Decisions made while building it: the API is blocking (the server runs it on a blocking thread); `check` and `download` are separate, and `download` takes only a `Release` that `check` verified; a `.signed` that is missing (404), malformed or disagrees with `latest/` (including its `sha256=`) is "not signed by zerohead" and that version is skipped, while a statement that cannot be fetched (connection, 5xx, over 4 KB) is "could not reach" and is tried again; a body over 200 MB, an archive with no program at the signed path, and a program that does not run or says another version are also skipped (`Failure::skip_version`); a body cut short, a timeout or a 5xx on the archive is tried again; redirects are not followed; the unpacked program is capped at 400 MB; `<program> --version` must print `zerohead <version>` and exit 0 within 10 seconds, or it is killed. The built-in key list ships empty until the owner's public key is added; `scripts/release-linux.sh` is to check, when M3 turns the `updater` feature on, that the release program was built without `test-support`.

**M3 as built (`crates/cli/src/update.rs`, `crates/store/src/update.rs`, 2026-12-07).** Decisions made while building it: the update code is always compiled (so clippy and the tests cover it) and the `updater` feature only says whether this program may use it, so `zerohead-update` is a normal dependency of the `zerohead` package and its `test-support` feature is a dev-dependency only; `scripts/release-linux.sh` checks the feature list with `cargo tree --edges normal,build` before it builds, and afterwards runs `update --mode auto` in a temporary data folder (a build without the updater refuses it); every form of `zerohead update` refuses in a source build before it opens any database; `zerohead update` checks first and then refuses in its words (service active, folder not the user's), so it still says what it found; a version in `skip` (an archive that did not match the signed checksum, a bad release, a statement that was not signed) is reported as skipped by `--check` and is not downloaded again until a later one appears; the writable test is the owner's user id (from `/proc/self`) and the owner's write bit of the file and its folder, not `access(2)`, so it needs no `libc`; "a `zerohead serve` answers" means something answers `/api/health` at the `--bind`/`--port` address, which the program cannot tie to one data directory; a service manager that cannot be asked refuses the swap ("Could not tell whether the zerohead service is running"); `--check` exits 0 even when the site cannot be reached (it prints "Last error: …"), `zerohead update` exits 1 when it did not update; a build from source's `zerohead status` line says it does not update itself; `update_state.phase` has no CHECK, so the server's phases need no table rebuild. **Fix round (review of M3):** the release check reads `cargo tree --format '{p}|{f}'` and matches only the features field (`scripts/check-release-features.sh`, tested by `scripts/test-release-features.sh` on real `cargo tree` output; the first version split on a space inside `{p}` and never rejected `test-support`); `zerohead status`, `connect status` and `harness status` open the install database read-only through `Store::open_read_only` (nothing migrated or made, a schema that differs is said in words), because 0007 is the first migration after the shipped 0.1.4 and a migrated database is refused by it; only `inactive` and `failed` are a stopped service, `active`, `activating`, `reloading` and `deactivating` a running one, and any other word (`unknown`, empty) means the service cannot be asked; `--check` no longer needs the program's file or the user id (they are resolved lazily, only an update reports them missing); the program's file is `canonicalize(current_exe())` so a symlinked install is updated behind its link; a failed swap says whether the older `.zerohead.previous` was removed.

**M4 as built (`crates/engine/src/update.rs`, `crates/server/src/update.rs`, `crates/cli/src/update.rs`, 2026-12-07).** Decisions made while building it: the hold is a guard (`UpdateHold`) taken under `Inner::tick_lock` and a gate that a scheduler pass reads first, so a pass in the middle of claiming a wakeup finishes before the hold returns, and `agents.run_now` holds the gate while it makes its wakeup; the engine counts runs and the server adds the agent tool installs (`Harnesses::installs_running`), since only the server knows installs; a hold waiting for runs does not cancel them and ends at ready, and a shutdown during the wait just lifts it; `zerohead serve` passes the server an `UpdateOptions` (the updater, the program's own file and, when it cannot replace itself, why) built in `crates/cli/src/update.rs`, and a build from source passes none, so it never asks and says `SOURCE_BUILD`; the server checks that the program's folder is writable but the "run by the service" check (`MainPID`, `ZEROHEAD_SERVICE_NAME` in the unit) is milestone 5's, so in this milestone `can_update` does not yet say "not run by the service"; `update_state.phase` holds `idle`, `checking`, `downloading: <v>`, `waiting: <v>`, `ready: <v>`, `trial: <v>` and `done: <v>`, and a server that starts finds anything it was in the middle of (`checking`, `downloading`, `waiting`, `ready`) over and writes `idle`; the request from `zerohead update` is a column `requested_at` (migration 0008) whose take moves the phase to `checking` in the same write, so the command never sees the request gone with the phase still idle, and it gives up after 30 seconds without being taken and then removes the request, so a server started later does not act on it; `update.check` is refused while an update is going; a failed check is quiet (`last_error` empty) until a week after the last good answer, or after the server started if there was never one; a version that was downloaded but whose archive did not verify, or whose program did not run, is skipped as in milestone 3 and not offered again; the CLI's recording of a check and of a failed download is the server's (`zerohead_server::update::record_outcome`, `record_failure`), so the command and the daily check write the same state. What was not built (milestone 5): the swap, the helper, the data copy, the restart, the rollback and the `MainPID` check. **Fix round (review of M4, 2026-12-07):** an update asked for during the trial is refused in words and the trial ends only on `done` or the cap, so no run starts before then; a held scheduler pass still stores pending spend faults; `harness.install` is refused while the hold is on, checked under the lock the count is read under (`Harnesses::hold_installs`); the count includes a run until its end is recorded (`Engine` `ending`); `waiting` is said only once the hold is taken (the phase stays `downloading` while automatic mode looks for a gap); `.zerohead.new` is deleted before `ready` is said; the daily check runs on its own task; a request older than 30 seconds at start is dropped; a refused request leaves an update going alone; a release program that could not set up its updater says why instead of "built from source". **Automatic mode stops after the check until milestone 5** (`UpdateOptions::auto_applies`, false): it records the version as available and downloads nothing, since with no swap it would download, hold and delete the release every day for nothing. Milestone 5 turns it on, and the owner's `update.apply` goes to `ready` as before.

**M5 as built (`crates/cli/src/finish.rs`, `crates/server/src/update.rs`, `scripts/test-update.sh`, 2026-12-07).** The steps are in `plan/05` §7 ("Swap, restart and rollback"). Decisions made while building it: a unit is proven to be the service by its own environment (`ZEROHEAD_SERVICE_NAME`, written by `service install`) and by `MainPID` being the server's own process id, not by a name alone, so a terminal's `zerohead serve` and a look-alike unit never swap; the engine's hold is kept until the helper stops the server and is never lifted for it (no run, wakeup or install can start between the stop and the restart); the helper is `.zerohead.previous`, a hard link made just before it starts, so a broken new release cannot break its own rollback, and `service install` is run with the new program at its usual path so the unit names it; the data copy uses SQLite's backup API (feature `backup`, one consistent copy of each database even with a `-wal`), and a restore deletes the `-wal` and `-shm` of the database it replaces; a server never opens a database the helper writes: the helper writes `update_state` by column; automatic mode applies by itself again (`UpdateOptions::auto_applies` true), but only a server that is the service's main process, and a version that failed is skipped until a later one is published; a new phase `restarting: <v>` says the helper has the server (`update.status` and `UpdatePhase::is_in_progress`); `zerohead harness install` also refuses while `instance.sqlite` says `waiting` or `restarting` and a server answers (a phase left by a server that is not running holds nothing); the server's own answer to `harness.install` stays the one that decides while it runs. **The test-only feature `test-update`** (`zerohead`, which turns on `zerohead-core`'s `test-version` and `zerohead-update`'s `test-support`) lets one build be the "old" and the "new" release: `scripts/test-update.sh` appends a trailer (version, download address, the public key made at run time, and `broken=1` for a release whose `serve` stops at once) to copies of the program. No release has it: `scripts/check-release-features.sh` refuses all three features and `scripts/test-release-features.sh` tests that. **What the end-to-end script found** that the fake-machine tests could not: the helper put `--name` after `install` (it belongs to `service`), and `zerohead update` looked for the server at the default port instead of the installed service's own. **Fix round (review of M5, 2026-12-07):** the new version has the 60 seconds in all (`service install` fails after its own 30 seconds and the helper keeps polling health for the rest; the smaller change, and one a fake `Machine` can test); the server stops `<name>-update` before it deletes `.zerohead.new` and lifts the hold when it gives up (`Unit::stop_helper`; a manager that cannot be asked is logged and the give-up goes on, since the helper's own check for `.zerohead.new`, right before its stop, covers what is left), and the helper's `Recheck` step stops nothing when the program is gone; a version that did not finish is skipped with a `+unfinished` mark, which only the owner's Update (`update.apply`, `zerohead update`) forgets, while a rolled-back or unusable one stays skipped; a rollback whose stop failed restores no database and says so, and its words name where the old program really is; one refusal text (`NOT_RUN_BY_SERVICE`) in the code and `plan/05` (a test keeps them equal) that tells a unit written before M5 to run `zerohead service install`; the one `zerohead update` that swaps with the service stopped says, and does not run, `zerohead service install` (starting a stopped service is the owner's decision, and the command also leaves a unit that can update itself); `unit_why_not` runs on a blocking thread.

## 10. The owner's answers

On 2026-12-07 the owner took every recommendation below ("Go with recommendations"). In short: automatic by default; check 10 minutes after start, then daily with up to an hour of random delay; the owner makes the Ed25519 key and keeps it in the GitHub environment `release`; a remote device only sees the state; `install.sh` keeps checking only the checksum; computers on 0.1.0–0.1.4 update once by the install command; automatic updates wait up to an hour for no run going, then hold new runs until the ones going end; no push notification; no rollback command in the first build; no release notes shown. The text below is kept as it was asked.

### The questions as asked

1. **The default mode.** `PRODUCT.md` says nothing leaves the owner's computer unless the owner turns it on, and a daily check is a request to `zerohead.app`, even one that carries nothing about the owner. **Recommendation: automatic by default**, because the owner asked for zerohead to keep itself up to date, the request carries nothing but a fixed `User-Agent`, and `service install` says so once with the command to change it. The alternative is notify by default, which still makes the same daily request.
2. **How often to check.** **Recommendation: 10 minutes after start, then once a day** (with up to an hour of random delay). `latest/` is cached for 5 minutes, so checking more often finds nothing sooner.
3. **The signing key.** **Recommendation:** the owner makes it with `openssl` on their own computer, keeps one offline copy, and stores it as `RELEASE_SIGNING_KEY` in a GitHub environment `release` limited to `main` and `v*` tags, with no required reviewer, since a release is already a pull request the owner merged. Add a required reviewer if the owner wants to approve each signature by hand.
4. **What a remote device may do.** **Recommendation: only see** the state and that an update exists; checking, updating and changing the mode are done on the computer itself, like pairing. In automatic mode this changes nothing in practice. The alternative is to let a remote device press Update.
5. **Should `install.sh` check the signature too?** **Recommendation: not now.** The script comes from the same site as the files, so it adds little, and it would need `openssl` on every computer. Reconsider when the script is also published somewhere the site cannot change.
6. **Computers on 0.1.x.** They have no updater and their releases are not signed. **Recommendation:** they update once by the install command, and the release notes of the first version with the updater say so. Nothing signs the old releases after the fact.
7. **When automatic mode applies.** **Recommendation:** wait up to an hour for a moment with no run going, then hold new runs until the ones going end (at most one run's time limit, 30 minutes by default). The alternatives are to hold at once, or to add quiet hours set by the owner (more to build; not proposed).
8. **Telling the owner.** **Recommendation:** no push notification for updates, whether available, done or rolled back; Settings, the notify-mode notice and `zerohead update --check` are enough. A push for a rollback only is the alternative.
9. **A manual way back.** With `.zerohead.previous` kept, `zerohead update --rollback` could put the previous program back by the owner's choice (it fails safely when the old version cannot read data the new one migrated). **Recommendation: not in the first build**; add it if an update ever misbehaves after it started well.
10. **What changed in a release.** The repository is private, so there is no public list of changes to link to. **Recommendation: show none for now**; the version and the date are enough. Add a short `notes` line to the signed statement later if the owner wants it shown in Settings.
