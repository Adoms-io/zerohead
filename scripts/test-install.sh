#!/usr/bin/env bash
# Runs site/public/install.sh end to end against a release, served from this machine, on Linux
# x86_64 or on a Mac with Apple Silicon.
#
#   scripts/release-linux.sh <folder> && scripts/test-install.sh <folder>    (release-macos.sh on a Mac)
#   scripts/test-install.sh --program target/debug/zerohead     (CI: packs that program itself)
#
# Without a service manager or a release build, it checks: an unsupported system, an empty bucket,
# a missing archive, a download cut off, a wrong SHA-256 (also over an existing install), no
# checksum tool, every prefix of the script piped to sh (a download cut short runs nothing),
# leftovers of a service whose program is gone, and the macOS branch with `uname` and `sysctl`
# stood in for and a stand-in program (on any system). Then it installs with its own port and data
# folder, updates to a second release (with wget and shasum) without giving them, checks they
# were kept and the data is still there, and uninstalls, which keeps the data and names it.
# With a user service manager (systemd on Linux, launchd on macOS) it also checks the service:
# running, its own process answering,
# restarted by the update, and, with a release folder, the web app served from inside the program
# (a program given with --program need not carry it).
#
# It never touches your own install: before anything else HOME, XDG_CONFIG_HOME, XDG_DATA_HOME,
# XDG_STATE_HOME, XDG_CACHE_HOME, TMPDIR and ZEROHEAD_HOME point into a temporary folder, the
# server gets a free port (never 4747), and the service is a unit with its own name
# (zerohead-installtest-<pid>), installed in runtime mode (ZEROHEAD_SERVICE_RUNTIME=1). On Linux
# that puts it in $XDG_RUNTIME_DIR/systemd/user, gone at the next restart, not in your ~/.config.
# XDG_RUNTIME_DIR stays as it is, because the user service manager is reached through it. On macOS
# it is the LaunchAgent app.zerohead.zerohead-installtest-<pid>, whose plist is in the temporary
# HOME and names that HOME.
# Whatever happens, the unit, the processes and the temporary folder are removed at the end (the
# processes by their PIDs), and the end checks that they are.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
script="$repo/site/public/install.sh"
case "${1:-}" in
  --program) program="$(cd "$(dirname "${2:?usage: --program <zerohead>}")" && pwd)/$(basename "$2")"; release="" ;;
  "") echo "usage: scripts/test-install.sh <release folder> | --program <zerohead>" >&2; exit 2 ;;
  *) release="$(cd "$1" && pwd)"; program="" ;;
esac
case "$(uname -s) $(uname -m)" in
  "Linux x86_64") system=linux platform=linux-x86_64 ;;
  "Darwin arm64") system=macos platform=macos-aarch64 ;;
  *) echo "the install test runs on Linux x86_64 or macOS on Apple Silicon" >&2; exit 2 ;;
esac
[ -z "$release" ] || [ -f "$release/latest/$platform" ] || { echo "$release has no latest/$platform" >&2; exit 2; }

# The temporary home comes first: the clean-up below only ever acts inside it.
tmp="$(mktemp -d)"
export HOME="$tmp/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export TMPDIR="$tmp/tmpdir"
unset ZEROHEAD_HOME ZEROHEAD_PORT ZEROHEAD_INSTALL_DIR ZEROHEAD_BIND ZEROHEAD_WEB_DIR ZEROHEAD_SERVICE_RUNTIME
unit="zerohead-installtest-$$"
export ZEROHEAD_SERVICE_NAME="$unit"
label="app.zerohead.$unit"
uid="$(id -u)"
runtime_units="${XDG_RUNTIME_DIR:-}/systemd/user"
had_runtime_units=no
[ -d "$runtime_units" ] && had_runtime_units=yes
serve_pid=""
failures=0
mkdir -p "$HOME" "$TMPDIR"

# The PIDs of every process started from inside the temporary folder.
ours() { pgrep -f "$tmp/" 2>/dev/null; }
cleanup() {
  # The service, by the installed program if it is still there, then by hand.
  if [ -x "$HOME/.local/bin/zerohead" ]; then
    "$HOME/.local/bin/zerohead" service uninstall >/dev/null 2>&1
  fi
  if [ "$system" = macos ]; then
    # Only this test's own label.
    launchctl bootout "gui/$uid/$label" >/dev/null 2>&1
  elif command -v systemctl >/dev/null 2>&1 && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    systemctl --user disable --runtime --now "$unit.service" >/dev/null 2>&1
    rm -f "${runtime_units:?}/${unit:?}.service"
    systemctl --user daemon-reload >/dev/null 2>&1
    systemctl --user reset-failed "$unit.service" >/dev/null 2>&1
    if [ "$had_runtime_units" = no ]; then
      rmdir "$runtime_units/default.target.wants" "$runtime_units" 2>/dev/null
    fi
  fi
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null && wait "$serve_pid" 2>/dev/null
  local pids
  pids="$(ours)"
  # shellcheck disable=SC2086 # one PID per word
  [ -z "$pids" ] || kill $pids 2>/dev/null
  rm -rf "${tmp:?}"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

pass() { echo "PASS $1"; }
failed() {
  echo "FAIL $1"
  failures=$((failures + 1))
}
check() { # check <name> <command...>
  local name="$1"
  shift
  if "$@"; then pass "$name"; else failed "$name"; fi
}
has() { grep -q -- "$1" <<<"$2"; }
sum256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
inode() { ls -i "$1" | awk '{print $1}'; }
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
port() { # a free port that is never 4747
  local p
  p="$(free_port)"
  while [ "$p" = 4747 ]; do p="$(free_port)"; done
  echo "$p"
}

# manager: systemd, launchd or no. The service is tested only with one.
manager=no
if [ "$system" = macos ]; then
  unit_file="$HOME/Library/LaunchAgents/$label.plist"
  launchctl print "gui/$uid" >/dev/null 2>&1 && manager=launchd
  # Runtime mode: the plist gives the server this test's HOME.
  export ZEROHEAD_SERVICE_RUNTIME=1
elif systemctl --user show-environment >/dev/null 2>&1; then
  manager=systemd
  # Runtime mode needs the manager (and XDG_RUNTIME_DIR).
  export ZEROHEAD_SERVICE_RUNTIME=1
  unit_file="$runtime_units/$unit.service"
else
  unit_file="$XDG_CONFIG_HOME/systemd/user/$unit.service"
fi
# The service's main process: 0 when it has none. In `launchctl print`, only the job's own line
# (one tab in) counts, not a `pid = ` of a block nested in it.
service_pid() {
  local pid
  if [ "$manager" = launchd ]; then
    pid="$(launchctl print "gui/$uid/$label" 2>/dev/null | awk '/^\tpid = / {print $3; exit}')"
    echo "${pid:-0}"
  else
    systemctl --user show -p MainPID --value "$unit.service"
  fi
}
# Whether the service runs a process other than the one given. launchd restarts a job after
# `launchctl kickstart -k` returns, so the new process is waited for (30 seconds at most).
new_pid() { # new_pid <old pid>
  local pid
  for _ in $(seq 300); do
    pid="$(service_pid)"
    [ "$pid" != 0 ] && [ "$pid" != "$1" ] && return 0
    sleep 0.1
  done
  return 1
}
service_active() {
  if [ "$manager" = launchd ]; then
    [ "$(service_pid)" != 0 ]
  else
    [ "$(systemctl --user is-active "$unit.service")" = active ]
  fi
}
service_stopped() { ! service_active; }
# Whether the installed service names this data folder and port.
unit_has() { # unit_has <data folder> <port>
  if [ "$manager" = launchd ]; then
    grep -q "<string>$1</string>" "$unit_file" && grep -q "<string>$2</string>" "$unit_file"
  else
    grep -q -- "\"--home\" \"$1\" \"--bind\" \"127.0.0.1\" \"--port\" \"$2\"" "$unit_file"
  fi
}
bin="$HOME/.local/bin/zerohead"

# pack <program> <version> <folder> [<platform>]: a release laid out as the bucket holds it.
pack() {
  local p="${4:-$platform}" name stage sum
  name="zerohead-$2-$p"
  stage="$tmp/stage-$2-$p"
  mkdir -p "$stage/$name" "$3/releases/$2" "$3/latest"
  cp "$1" "$stage/$name/zerohead"
  cp "$repo/LICENSE" "$stage/$name/LICENSE"
  tar -C "$stage" -czf "$3/releases/$2/$name.tar.gz" "$name"
  sum="$(sum256 "$3/releases/$2/$name.tar.gz")"
  echo "$sum  $name.tar.gz" >"$3/releases/$2/$name.tar.gz.sha256"
  printf 'version=%s\nfile=%s\nsha256=%s\n' "$2" "$name.tar.gz" "$sum" >"$3/latest/$p"
}

# The downloads: the release (good), a second release of the same program under a later version
# (next), one with a damaged archive (bad), an empty bucket, one without the archive, and /cut/,
# which sends half of each archive and then hangs up.
served="$tmp/served"
mkdir -p "$served/empty" "$served/noarchive/latest"
if [ -n "$release" ]; then
  version="$(sed -n 's/^version=//p' "$release/latest/$platform")"
  cp -R "$release" "$served/good"
  mkdir -p "$tmp/unpacked"
  tar -xzf "$served/good/releases/$version/zerohead-$version-$platform.tar.gz" -C "$tmp/unpacked"
  program="$tmp/unpacked/zerohead-$version-$platform/zerohead"
else
  version="$("$program" --version | cut -d' ' -f2)"
  pack "$program" "$version" "$served/good"
fi
next="$version.1"
pack "$program" "$next" "$served/next"
cp -R "$served/good" "$served/bad"
printf 'x' >>"$served/bad/releases/$version/zerohead-$version-$platform.tar.gz"
cp "$served/good/latest/$platform" "$served/noarchive/latest/"
cat >"$tmp/serve.py" <<'EOF'
import http.server, os, sys
root = sys.argv[2]
class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=root, **kwargs)
    def log_message(self, *args):
        pass
    def do_GET(self):
        if self.path.startswith('/cut/'):
            rest = self.path[len('/cut/'):]
            path = os.path.join(root, 'good', rest)
            if path.endswith('.tar.gz') and os.path.isfile(path):
                data = open(path, 'rb').read()
                self.send_response(200)
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data[: len(data) // 2])
                self.close_connection = True
                return
            self.path = '/good/' + rest
        super().do_GET()
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), Handler).serve_forever()
EOF
dport="$(port)"
python3 -I "$tmp/serve.py" "$dport" "$served" >"$tmp/http.log" 2>&1 &
serve_pid=$!
for _ in $(seq 50); do
  curl -fs "http://127.0.0.1:$dport/good/latest/$platform" >/dev/null && break
  sleep 0.1
done
url() { echo "http://127.0.0.1:$dport/$1"; }

# tools <dir> <command...>: a folder holding only these commands, to run the script with.
tools() {
  local dir="$1" name
  shift
  mkdir -p "$dir"
  for name in "$@"; do
    command -v "$name" >/dev/null 2>&1 && ln -sf "$(command -v "$name")" "$dir/$name"
  done
}
# lsof: zerohead asks it on macOS whether the LaunchAgent's process holds the port.
base_tools=(sh dash uname id mktemp rm sed tar gzip mkdir cp chmod mv cut grep systemctl loginctl launchctl sysctl lsof)

echo "system: $system; user service manager: $manager; unit $unit; releases $version and $next"

nothing_installed() {
  [ ! -e "$HOME/.local" ] && [ ! -e "$unit_file" ] && [ -z "$(ls -A "$TMPDIR")" ]
}
refused() { # refused <name> <expected words> <output> <exit status>
  check "$1: refused" [ "$4" -ne 0 ]
  check "$1: says so" has "$2" "$3"
  check "$1: nothing installed, nothing left behind" nothing_installed
}

# fake_system <os> <arch> [<proc_translated>]: a `uname` (and a `sysctl`) in $tmp/fake that say so.
mkdir -p "$tmp/fake"
fake_system() {
  printf '#!/bin/sh\ncase "$1" in -s) echo %s ;; -m) echo %s ;; *) echo %s ;; esac\n' "$1" "$2" "$1" >"$tmp/fake/uname"
  printf '#!/bin/sh\n[ "$*" = "-in sysctl.proc_translated" ] && echo %s\n' "${3:-}" >"$tmp/fake/sysctl"
  chmod +x "$tmp/fake/uname" "$tmp/fake/sysctl"
}

# 1. An unsupported system changes nothing, and says what to do.
for case_ in "Linux aarch64:installs zerohead on Linux x86_64 and on Macs with Apple Silicon" \
  "Darwin x86_64:this Mac has an Intel processor" \
  "MINGW64_NT-10.0-26100 x86_64:zerohead installs from PowerShell, not from this script"; do
  name_="${case_%%:*}"
  fake_system "${name_% *}" "${name_#* }" 0
  out="$(PATH="$tmp/fake:$PATH" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh "$script" 2>&1)"
  refused "unsupported $name_" "${case_#*:}" "$out" $?
done

# 1b. install.ps1 under PowerShell 7 on this system (when it has pwsh) says it is for Windows and
# changes nothing, both to install and to uninstall. pwsh gets a HOME and a TMPDIR of its own for
# its caches and pipes (so the checks that TMPDIR is empty hold), and sends no telemetry.
ps1="$repo/site/public/install.ps1"
if command -v pwsh >/dev/null 2>&1; then
  mkdir -p "$tmp/pwsh-home" "$tmp/pwsh-tmp"
  pwsh() { HOME="$tmp/pwsh-home" TMPDIR="$tmp/pwsh-tmp" POWERSHELL_TELEMETRY_OPTOUT=1 command pwsh "$@"; }
  out="$(ZEROHEAD_DOWNLOAD_URL="$(url good)" pwsh -NoProfile -NonInteractive -Command "Get-Content -Raw -LiteralPath '$ps1' | Invoke-Expression; exit \$LASTEXITCODE" 2>&1)"
  refused "install.ps1 in pwsh" "install.ps1 is for Windows" "$out" $?
  out="$(pwsh -NoProfile -NonInteractive -Command "& ([scriptblock]::Create((Get-Content -Raw -LiteralPath '$ps1'))) -Uninstall; exit \$LASTEXITCODE" 2>&1)"
  refused "install.ps1 -Uninstall in pwsh" "install.ps1 is for Windows" "$out" $?
else
  echo "SKIP install.ps1 on this system (no pwsh here)"
fi

# 2. Downloads that fail: an empty bucket, no archive, a download cut off, a wrong SHA-256.
out="$(ZEROHEAD_DOWNLOAD_URL="$(url empty)" sh "$script" 2>&1)"
refused "empty bucket" "Could not download" "$out" $?
out="$(ZEROHEAD_DOWNLOAD_URL="$(url noarchive)" sh "$script" 2>&1)"
refused "no archive" "Could not download" "$out" $?
out="$(ZEROHEAD_DOWNLOAD_URL="$(url cut)" sh "$script" 2>&1)"
refused "download cut off" "Could not download" "$out" $?
out="$(ZEROHEAD_DOWNLOAD_URL="$(url bad)" sh "$script" 2>&1)"
refused "wrong checksum" "SHA-256 does not match" "$out" $?

# 3. No checksum tool.
tools "$tmp/nosum" "${base_tools[@]}" curl
out="$(PATH="$tmp/nosum" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh "$script" 2>&1)"
refused "no checksum tool" "needs sha256sum or shasum" "$out" $?

# 4. A wrong SHA-256 over an existing install leaves it exactly as it was.
mkdir -p "$HOME/.local/bin"
printf '#!/bin/sh\necho old zerohead\n' >"$bin"
chmod 755 "$bin"
cp "$bin" "$tmp/old-zerohead"
out="$(ZEROHEAD_DOWNLOAD_URL="$(url bad)" sh "$script" 2>&1)"
check "mismatch over an install: refused" [ $? -ne 0 ]
check "mismatch over an install: the old program is untouched" cmp -s "$bin" "$tmp/old-zerohead"
check "mismatch over an install: no .zerohead.new" [ ! -e "$HOME/.local/bin/.zerohead.new" ]
check "mismatch over an install: no temporary folder" [ -z "$(ls -A "$TMPDIR")" ]
rm -r "${HOME:?}/.local"

# 5. A download cut short anywhere runs nothing, with or without arguments.
cat >"$tmp/fake/uname" <<EOF
#!/bin/sh
touch "$tmp/ran"
echo Darwin
EOF
size="$(wc -c <"$script")"
# Every prefix that ends before the closing brace (the script ends in "}" and a line break).
[ "$(tail -c 2 "$script")" = "}" ] || failed "the script ends in a closing brace and a line break"
ran_at=""
for n in $(seq 0 $((size - 2))); do
  out="$(head -c "$n" "$script" | PATH="$tmp/fake:$PATH" sh 2>/dev/null)"
  out2="$(head -c "$n" "$script" | PATH="$tmp/fake:$PATH" sh -s -- --uninstall 2>/dev/null)"
  if [ -e "$tmp/ran" ] || [ -n "$out$out2" ]; then
    ran_at="$ran_at $n"
    rm -f "$tmp/ran"
  fi
done
check "every prefix of the script that lacks its closing brace ($((size - 1)) of them) runs nothing" [ -z "$ran_at" ]
[ -z "$ran_at" ] || echo "  ran at:$ran_at"
out="$(PATH="$tmp/fake:$PATH" sh <"$script" 2>&1)"
check "the whole script does run" [ -e "$tmp/ran" ]
rm -f "$tmp/ran"
check "the prefix test left nothing" nothing_installed

# 6. Uninstall with the program gone but its service file left: a systemd unit on Linux and a
# LaunchAgent on macOS (with `uname` stood in for, on any system).
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
leftover="$XDG_CONFIG_HOME/systemd/user/$unit.service"
touch "$leftover"
fake_system Linux x86_64
out="$(PATH="$tmp/fake:$PATH" sh "$script" --uninstall 2>&1)"
check "leftover service: says it is still installed" has "still installed" "$out"
check "leftover service: gives the commands" has "systemctl --user disable --now $unit.service" "$out"
rm -f "$leftover"
rm -r "${XDG_CONFIG_HOME:?}/systemd"
mkdir -p "$HOME/Library/LaunchAgents"
leftover="$HOME/Library/LaunchAgents/$label.plist"
touch "$leftover"
fake_system Darwin arm64
out="$(PATH="$tmp/fake:$PATH" sh "$script" --uninstall 2>&1)"
check "leftover LaunchAgent: says it is still installed" has "still installed ($leftover)" "$out"
check "leftover LaunchAgent: gives the commands" has "launchctl bootout gui/$uid/$label" "$out"
rm -r "${HOME:?}/Library"

# 6b. The macOS branch, with `uname` and `sysctl` stood in for and a stand-in program, so it runs
# on any system and reaches no service manager: it reads latest/macos-aarch64, installs the
# program and runs `zerohead service install`, also from a terminal under Rosetta, and uninstalls.
stand_in="$tmp/stand-in/zerohead"
mkdir -p "$(dirname "$stand_in")"
cat >"$stand_in" <<STANDIN
#!/bin/sh
case "\$*" in
  --version) echo "zerohead 9.8.7" ;;
  "service install") echo "stand-in service install" >>"$tmp/stand-in.log"; echo "Address: http://localhost:1" ;;
  "service uninstall") echo "stand-in service uninstall" >>"$tmp/stand-in.log"; echo "Your data is kept in $tmp/mac-data." ;;
  *) exit 2 ;;
esac
STANDIN
chmod 755 "$stand_in"
pack "$stand_in" 9.8.7 "$served/mac" macos-aarch64
for rosetta in no yes; do
  if [ "$rosetta" = yes ]; then fake_system Darwin x86_64 1; else fake_system Darwin arm64; fi
  : >"$tmp/stand-in.log"
  out="$(PATH="$tmp/fake:$PATH" ZEROHEAD_DOWNLOAD_URL="$(url mac)" sh "$script" 2>&1)"
  rc=$?
  check "macOS (Rosetta: $rosetta): installs" [ "$rc" -eq 0 ]
  check "macOS (Rosetta: $rosetta): the macOS program is in ~/.local/bin" [ "$("$bin" --version 2>&1)" = "zerohead 9.8.7" ]
  check "macOS (Rosetta: $rosetta): says so" has "Installed zerohead 9.8.7 as $bin." "$out"
  check "macOS (Rosetta: $rosetta): starts the service" grep -q "stand-in service install" "$tmp/stand-in.log"
  check "macOS (Rosetta: $rosetta): no temporary folder left" [ -z "$(ls -A "$TMPDIR")" ]
done
out="$(PATH="$tmp/fake:$PATH" sh "$script" --uninstall 2>&1)"
rc=$?
check "macOS uninstall: succeeds" [ "$rc" -eq 0 ]
check "macOS uninstall: removes the service first" grep -q "stand-in service uninstall" "$tmp/stand-in.log"
check "macOS uninstall: the program is gone" [ ! -e "$bin" ]
check "macOS uninstall: names the data folder" has "Your data is kept in $tmp/mac-data." "$out"
if [ "$platform" != macos-aarch64 ]; then
  out="$(PATH="$tmp/fake:$PATH" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh "$script" 2>&1)"
  check "macOS: a bucket with no macOS release installs nothing" [ $? -ne 0 -a ! -e "$bin" ]
  check "macOS: and says it could not download latest/macos-aarch64" has "latest/macos-aarch64" "$out"
fi
rm -rf "${HOME:?}/.local"
check "the macOS branch left nothing" nothing_installed

# 7. The piped install, with its own port and data folder.
port="$(port)"
data="$tmp/my-data"
out="$(ZEROHEAD_PORT="$port" ZEROHEAD_HOME="$data" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh <"$script" 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "install: succeeds" [ "$rc" -eq 0 ]
check "install: a piped run does not ask about Composio" bash -c '! grep -q "Also install Composio" <<<"$1"' _ "$out"
check "install: the program is in ~/.local/bin" [ -x "$bin" ]
check "install: the program runs" [ "$("$bin" --version)" = "zerohead $version" ]
check "install: says how to add ~/.local/bin to PATH" has "is not on your PATH" "$out"
check "install: no temporary folder left" [ -z "$(ls -A "$TMPDIR")" ]
if [ "$manager" != no ]; then
  check "install: the service file is where it belongs ($unit_file)" [ -f "$unit_file" ]
  check "install: the service is active" service_active
  check "install: the service has the data folder and port" unit_has "$data" "$port"
  check "install: prints the address" has "Address: http://localhost:$port" "$out"
  check "install: prints the pairing link" has "Open http://localhost:$port/pair#code=" "$out"
  if [ "$manager" = systemd ]; then
    check "install: the unit runs serve --no-pairing-code" grep -q -- "\"serve\" \"--no-pairing-code\"" "$unit_file"
    check "install: no pairing code in the journal" bash -c "! journalctl --user -u '$unit.service' --no-pager 2>/dev/null | grep -q 'Pairing code'"
  else
    check "install: the LaunchAgent runs serve --no-pairing-code" grep -q "<string>--no-pairing-code</string>" "$unit_file"
    check "install: the LaunchAgent is loaded" launchctl print "gui/$uid/$label"
  fi
  if [ -n "$release" ]; then
    index="$(curl -fs "http://127.0.0.1:$port/")"
    check "install: serves the web app from inside the program" has '<link rel="manifest"' "$index"
    check "install: not the placeholder page" bash -c '! grep -q "zerohead is running" <<<"$1"' _ "$index"
    asset="$(grep -o '/assets/[^"]*\.js' <<<"$index" | head -n 1)"
    check "install: serves a hashed asset" curl -fs -o /dev/null "http://127.0.0.1:$port$asset"
  else
    # Only a release build carries the web app; a program given with --program need not.
    echo "SKIP install: the web app inside the program (checked with a release folder)"
  fi
  check "install: the data folder is the one given" [ -f "$data/instance.sqlite" ]

  code="$(sed -n 's/^Pairing code: \([^ ]*\).*/\1/p' <<<"$out" | head -n 1)"
  curl -fs -o /dev/null -H 'content-type: application/json' \
    -d "{\"code\":\"$code\",\"device_name\":\"install test\"}" "http://127.0.0.1:$port/api/pair"
  check "install: the pairing code works" [ $? -eq 0 ]

  # Before an update without settings, the installed service must read back as this port and
  # folder; otherwise the update is skipped, so a fault can never start a server on 4747.
  status="$("$bin" service status 2>&1)"
  if has "Address: http://127.0.0.1:$port" "$status" && has "Data folder: $data" "$status"; then
    pass "status: reads back the port and data folder"
    # 8. An update to the next release, with wget and shasum, giving no settings.
    pid_before="$(service_pid)"
    inode_before="$(inode "$bin")"
    if command -v wget >/dev/null && command -v shasum >/dev/null; then
      tools "$tmp/wget" "${base_tools[@]}" wget shasum
      via="wget and shasum"
      out="$(PATH="$tmp/wget" ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
    else
      via="curl (no wget or shasum here)"
      out="$(ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
    fi
    rc=$?
    echo "$out" | sed 's/^/  | /'
    check "update ($via): succeeds" [ "$rc" -eq 0 ]
    check "update: installed the next release" has "Installed zerohead $next" "$out"
    check "update: says it keeps the data folder and port" has "Keeping what the installed service has: data folder $data, port $port." "$out"
    check "update: replaced the program" [ "$(inode "$bin")" != "$inode_before" ]
    check "update: restarted the service" new_pid "$pid_before"
    check "update: the service is active" service_active
    check "update: the service still has the data folder and port" unit_has "$data" "$port"
    check "update: the paired browser is still there" has "To pair another browser" "$out"
    check "update: the server answers on its port" curl -fs -o /dev/null "http://127.0.0.1:$port/api/health"
    # 9. `zerohead restart` restarts this test unit (ZEROHEAD_SERVICE_NAME names it).
    pid_before="$(service_pid)"
    out="$("$bin" restart 2>&1)"
    rc=$?
    check "restart: succeeds" [ "$rc" -eq 0 ]
    check "restart: says so" has "Restarted $unit." "$out"
    check "restart: a new process" new_pid "$pid_before"
    for _ in $(seq 100); do
      curl -fs -o /dev/null "http://127.0.0.1:$port/api/health" && break
      sleep 0.1
    done
    check "restart: the server answers on its port" curl -fs -o /dev/null "http://127.0.0.1:$port/api/health"
  else
    failed "status: reads back the port and data folder (update skipped)"
    echo "$status" | sed 's/^/  | /'
  fi
else
  check "install: says to start it by hand" has "cannot run as a background service here" "$out"
  check "install: no unit" [ ! -e "$unit_file" ]
  # With no service to read them back from, the port and data folder are given again, so the
  # update never looks at port 4747.
  if command -v wget >/dev/null && command -v shasum >/dev/null; then
    tools "$tmp/wget" "${base_tools[@]}" wget shasum
    out="$(PATH="$tmp/wget" ZEROHEAD_PORT="$port" ZEROHEAD_HOME="$data" ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
  else
    out="$(ZEROHEAD_PORT="$port" ZEROHEAD_HOME="$data" ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
  fi
  rc=$?
  echo "$out" | sed 's/^/  | /'
  check "update: succeeds" [ "$rc" -eq 0 ]
  check "update: installed the next release" has "Installed zerohead $next" "$out"
fi

# 9. Uninstall keeps the data and names the folder the service used. It also removes what an
# update leaves beside the program, and keeps the copies of the data an update made.
bin_dir="$(dirname "$bin")"
for name in .zerohead.previous .zerohead.new .zerohead.download; do
  echo leftover >"$bin_dir/$name"
done
mkdir -p "$data/updates/0.0.1"
echo copy >"$data/updates/0.0.1/instance.sqlite"
out="$(sh -s -- --uninstall <"$script" 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "uninstall: succeeds" [ "$rc" -eq 0 ]
check "uninstall: the program is gone" [ ! -e "$bin" ]
check "uninstall: the unit is gone" [ ! -e "$unit_file" ]
for name in .zerohead.previous .zerohead.new .zerohead.download; do
  check "uninstall: $name is gone" [ ! -e "$bin_dir/$name" ]
done
check "uninstall: the copies of the data an update made are kept" [ -f "$data/updates/0.0.1/instance.sqlite" ]
check "uninstall: says the data is kept" has "Your data is kept in" "$out"
if [ "$manager" != no ]; then
  check "uninstall: names the data folder the service used" has "Your data is kept in $data." "$out"
  check "uninstall: the data is kept" [ -f "$data/instance.sqlite" ]
  check "uninstall: the service is not running" service_stopped
  out="$("$program" restart 2>&1)"
  check "restart after uninstall: refused" [ $? -ne 0 ]
  check "restart after uninstall: says none is installed" has "No user service called $unit is installed" "$out"
  check "uninstall: the server stopped" bash -c "! curl -fs -o /dev/null 'http://127.0.0.1:$port/api/health'"
fi

# Nothing of the test is left: run the clean-up now and look.
cleanup
trap - EXIT
check "clean: no unit file" [ ! -e "$unit_file" ]
if [ "$manager" = systemd ]; then
  check "clean: the manager does not know the unit" bash -c "[ -z \"\$(systemctl --user list-units --all --no-legend '$unit*')\" ]"
elif [ "$manager" = launchd ]; then
  check "clean: launchd does not know the LaunchAgent" bash -c "! launchctl print 'gui/$uid/$label' >/dev/null 2>&1"
fi
no_process() { [ -z "$(ours)" ]; }
check "clean: no process from the test" no_process
check "clean: no temporary folder" [ ! -e "$tmp" ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All install checks passed."
