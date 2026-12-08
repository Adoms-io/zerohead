#!/usr/bin/env bash
# Runs zerohead's service commands end to end on a Mac, with a test LaunchAgent.
#
#   scripts/test-install-macos.sh target/debug/zerohead
#
# It copies the program into a temporary home's ~/.local/bin, then: `service install` (the
# LaunchAgent written and loaded, its own process answering on its own port, a pairing link),
# `service status`, an install again on the same port (it keeps the port and data folder and
# restarts), `restart` (a new process), a crash (launchd starts it again), `service uninstall`
# (gone from launchd, the plist removed, the data kept), and that nothing is left.
#
# It never touches your own install: HOME, TMPDIR and ZEROHEAD_HOME point into a temporary folder,
# the server gets a free port (never 4747), and the LaunchAgent is a test one,
# app.zerohead.zerohead-installtest-<pid>, written under the temporary home and loaded in runtime
# mode (its plist carries that home). Processes are stopped only by the PID launchd gives for that
# label. Whatever happens, the job, its process and the temporary folder are removed at the end,
# and the end checks that they are. Skips, saying why, off macOS or with no GUI session to load a
# LaunchAgent into.
set -uo pipefail

[ "$(uname -s)" = Darwin ] || { echo "SKIP this is not macOS"; exit 0; }
source="${1:?usage: scripts/test-install-macos.sh <zerohead program>}"
source="$(cd "$(dirname "$source")" && pwd)/$(basename "$source")"
[ -x "$source" ] || { echo "$source is not a program" >&2; exit 2; }
command -v python3 >/dev/null || { echo "SKIP python3 is needed to find a free port"; exit 0; }
domain="gui/$(id -u)"
launchctl print "$domain" >/dev/null 2>&1 || { echo "SKIP no GUI session ($domain) to load a LaunchAgent into"; exit 0; }

# The temporary home comes first: the clean-up below only ever acts inside it.
tmp="$(mktemp -d)"
export HOME="$tmp/home" TMPDIR="$tmp/tmpdir"
unset ZEROHEAD_HOME ZEROHEAD_PORT ZEROHEAD_BIND ZEROHEAD_WEB_DIR
name="zerohead-installtest-$$"
label="app.zerohead.$name"
export ZEROHEAD_SERVICE_NAME="$name" ZEROHEAD_SERVICE_RUNTIME=1
plist="$HOME/Library/LaunchAgents/$label.plist"
bin="$HOME/.local/bin/zerohead"
data="$tmp/data"
failures=0
mkdir -p "$HOME/.local/bin" "$TMPDIR"
cp "$source" "$bin"

job_pid() { launchctl print "$domain/$label" 2>/dev/null | awk -F' = ' '/^\tpid = /{print $2; exit}'; }

cleanup() {
  local pid
  pid="$(job_pid)"
  [ -x "$bin" ] && "$bin" service uninstall >/dev/null 2>&1
  launchctl bootout "$domain/$label" >/dev/null 2>&1
  launchctl bootout "$domain/$label.update" >/dev/null 2>&1
  [ -n "$pid" ] && kill "$pid" 2>/dev/null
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
  local what="$1"
  shift
  if "$@"; then pass "$what"; else failed "$what"; fi
}
has() { grep -q -- "$1" <<<"$2"; }
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
port="$(free_port)"
while [ "$port" = 4747 ]; do port="$(free_port)"; done
health() { curl -fs "http://127.0.0.1:$port/api/health" >/dev/null; }
wait_for() { # wait_for <seconds> <command...>
  local until=$((SECONDS + $1))
  shift
  until "$@"; do
    [ "$SECONDS" -ge "$until" ] && return 1
    sleep 0.5
  done
}
new_pid() { local pid; pid="$(job_pid)"; [ -n "$pid" ] && [ "$pid" != "$1" ]; }

# 1. Install.
out="$("$bin" --home "$data" --port "$port" service install 2>&1)"
echo "$out"
check "install says it runs in the background" has "running in the background" "$out"
check "install prints a pairing link" has "/pair#code=" "$out"
# The printed command is meant to be pasted, so it says `gui/$(id -u)` literally, not the number.
check "install names launchctl, not systemctl" bash -c '! grep -q systemctl <<<"$1" && grep -qF "$2" <<<"$1"' _ "$out" "launchctl bootout gui/\$(id -u)/$label"
check "the plist is written under the temporary home" test -f "$plist"
check "the plist carries the service's name and its home" bash -c 'grep -q "<string>'"$name"'</string>" "$1" && grep -q "<string>'"$HOME"'</string>" "$1"' _ "$plist"
check "launchd has the job" launchctl print "$domain/$label"
check "the server answers on its own port" health
check "the log is in the data folder" test -f "$data/logs/$name.log"
first="$(job_pid)"
check "the job has a process" test -n "$first"

# 2. Status.
out="$("$bin" service status 2>&1)"
echo "$out"
check "status says active" has "(active," "$out"
check "status names the data folder and the port" bash -c 'grep -q "'"$data"'" <<<"$1" && grep -q ":'"$port"'" <<<"$1"' _ "$out"

# 3. Install again: the settings kept, the process new.
out="$("$bin" service install 2>&1)"
echo "$out"
check "a second install keeps the port and data folder" bash -c 'grep -q "Address: http://localhost:'"$port"'" <<<"$1" && grep -q "Data folder: '"$data"'" <<<"$1"' _ "$out"
check "a second install restarts the server" wait_for 10 new_pid "$first"

# 4. Restart.
before="$(job_pid)"
out="$("$bin" restart 2>&1)"
echo "$out"
check "restart says so" has "Restarted $name." "$out"
check "restart starts a new process" wait_for 30 new_pid "$before"
check "the server answers after the restart" wait_for 30 health

# 5. A crash: launchd starts it again (KeepAlive, SuccessfulExit false).
before="$(job_pid)"
kill -9 "$before"
check "launchd starts the server again after a crash" wait_for 40 new_pid "$before"
check "the server answers after the crash" wait_for 30 health

# 6. Uninstall.
out="$("$bin" service uninstall 2>&1)"
echo "$out"
check "uninstall says it removed the service" has "Stopped and removed the user service $name" "$out"
check "uninstall keeps the data and says where" has "$data" "$out"
check "launchd no longer has the job" bash -c '! launchctl print "$1" >/dev/null 2>&1' _ "$domain/$label"
check "the plist is gone" test ! -e "$plist"
check "nothing answers on the port" wait_for 10 bash -c '! curl -fs "http://127.0.0.1:$1/api/health" >/dev/null' _ "$port"
check "the data is still there" test -f "$data/instance.sqlite"

# 7. The end: nothing left of the test service.
cleanup
trap - EXIT
check "no job is left" bash -c '! launchctl print "$1" >/dev/null 2>&1' _ "$domain/$label"
check "the temporary folder is gone" test ! -e "$tmp"

if [ "$failures" -gt 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "All checks passed"
