#!/usr/bin/env bash
# Runs site/public/install.sh end to end against a release you built, served from this machine.
#
#   scripts/release-linux.sh <folder> && scripts/test-install.sh <folder>
#
# It checks that an unsupported system changes nothing, that a download with the wrong SHA-256
# is refused, that the piped install installs and starts zerohead, that a second run updates
# the program and restarts the service, and that uninstalling keeps the data.
#
# It never touches your own install: HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, XDG_STATE_HOME,
# XDG_CACHE_HOME and ZEROHEAD_HOME point into a temporary folder, the server gets a free port
# (never 4747), and the service is a unit with its own name (zerohead-installtest-<pid>),
# installed in runtime mode: in $XDG_RUNTIME_DIR/systemd/user, gone at the next restart, not in
# your ~/.config. XDG_RUNTIME_DIR stays as it is, because the user service manager is reached
# through it. Without a manager the unit would go under the temporary XDG_CONFIG_HOME, but none
# is written. Whatever happens, the unit, the processes and the temporary folder are removed at
# the end, and the end checks that they are. Without a user service manager (as in CI) the
# install takes its "start it yourself" path, and the test checks that path instead.
set -uo pipefail

release="$(cd "${1:?usage: scripts/test-install.sh <release folder>}" && pwd)"
repo="$(cd "$(dirname "$0")/.." && pwd)"
script="$repo/site/public/install.sh"
[ -f "$release/latest/linux-x86_64" ] || { echo "$release has no latest/linux-x86_64" >&2; exit 2; }

free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }

tmp="$(mktemp -d)"
unit="zerohead-installtest-$$"
runtime_units="${XDG_RUNTIME_DIR:-}/systemd/user"
had_runtime_units=no
[ -d "$runtime_units" ] && had_runtime_units=yes
serve_pid=""
failures=0

cleanup() {
  # The service, by the installed program if it is still there, then by hand.
  if [ -x "$HOME/.local/bin/zerohead" ]; then
    "$HOME/.local/bin/zerohead" service uninstall >/dev/null 2>&1
  fi
  if command -v systemctl >/dev/null 2>&1 && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    systemctl --user disable --runtime --now "$unit.service" >/dev/null 2>&1
    rm -f "${runtime_units:?}/${unit:?}.service"
    systemctl --user daemon-reload >/dev/null 2>&1
    systemctl --user reset-failed "$unit.service" >/dev/null 2>&1
    if [ "$had_runtime_units" = no ]; then
      rmdir "$runtime_units/default.target.wants" "$runtime_units" 2>/dev/null
    fi
  fi
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null && wait "$serve_pid" 2>/dev/null
  pkill -f "$tmp/" 2>/dev/null
  rm -rf "${tmp:?}"
}
trap cleanup EXIT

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

# The temporary home.
export HOME="$tmp/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export ZEROHEAD_HOME="$HOME/.local/share/zerohead"
export ZEROHEAD_SERVICE_NAME="$unit"
# Runtime mode needs the manager (and XDG_RUNTIME_DIR); without one, the service lands nowhere anyway.
manager=no
systemctl --user show-environment >/dev/null 2>&1 && manager=yes
if [ "$manager" = yes ]; then
  export ZEROHEAD_SERVICE_RUNTIME=1
  unit_file="$runtime_units/$unit.service"
else
  unset ZEROHEAD_SERVICE_RUNTIME
  unit_file="$XDG_CONFIG_HOME/systemd/user/$unit.service"
fi
port="$(free_port)"
[ "$port" != 4747 ] || port="$(free_port)"
export ZEROHEAD_PORT="$port"
unset ZEROHEAD_INSTALL_DIR ZEROHEAD_BIND ZEROHEAD_WEB_DIR
mkdir -p "$HOME"
bin="$HOME/.local/bin/zerohead"

# The downloads, as the bucket holds them, and a copy whose archive is damaged.
mkdir -p "$tmp/served/good" "$tmp/served/bad"
cp -R "$release/." "$tmp/served/good/"
cp -R "$release/." "$tmp/served/bad/"
archive="$(find "$tmp/served/bad/releases" -name '*.tar.gz')"
printf 'x' >>"$archive"
dport="$(free_port)"
python3 -m http.server "$dport" --bind 127.0.0.1 --directory "$tmp/served" >"$tmp/http.log" 2>&1 &
serve_pid=$!
for _ in $(seq 50); do
  curl -fs "http://127.0.0.1:$dport/good/latest/linux-x86_64" >/dev/null && break
  sleep 0.1
done

echo "user service manager: $manager; unit $unit; port $port"

nothing_installed() { [ ! -e "$HOME/.local/bin" ] && [ ! -e "$unit_file" ] && [ ! -e "$ZEROHEAD_HOME" ]; }

# 1. An unsupported system changes nothing.
mkdir -p "$tmp/fake"
for system in "Darwin arm64" "Linux aarch64"; do
  set -- $system
  printf '#!/bin/sh\ncase "$1" in -s) echo %s ;; -m) echo %s ;; *) echo %s ;; esac\n' "$1" "$2" "$1" >"$tmp/fake/uname"
  chmod +x "$tmp/fake/uname"
  out="$(PATH="$tmp/fake:$PATH" ZEROHEAD_DOWNLOAD_URL="http://127.0.0.1:$dport/good" sh "$script" 2>&1)"
  rc=$?
  check "unsupported $system: refused" [ "$rc" -ne 0 ]
  check "unsupported $system: says Linux x86_64 today" grep -q "installs on Linux x86_64 today" <<<"$out"
  check "unsupported $system: nothing installed" nothing_installed
done

# 2. A damaged download is refused.
out="$(ZEROHEAD_DOWNLOAD_URL="http://127.0.0.1:$dport/bad" sh "$script" 2>&1)"
rc=$?
check "wrong checksum: refused" [ "$rc" -ne 0 ]
check "wrong checksum: says so" grep -q "SHA-256 does not match" <<<"$out"
check "wrong checksum: nothing installed" nothing_installed

# 3. The piped install.
out="$(ZEROHEAD_DOWNLOAD_URL="http://127.0.0.1:$dport/good" sh <"$script" 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "install: succeeds" [ "$rc" -eq 0 ]
check "install: the program is in ~/.local/bin" [ -x "$bin" ]
version="$(sed -n 's/^version=//p' "$release/latest/linux-x86_64")"
check "install: the program runs" [ "$("$bin" --version)" = "zerohead $version" ]
check "install: says how to add ~/.local/bin to PATH" grep -q "is not on your PATH" <<<"$out"
if [ "$manager" = yes ]; then
  check "install: the unit is in the runtime folder" [ -f "$unit_file" ]
  check "install: the service is active" [ "$(systemctl --user is-active "$unit.service")" = active ]
  check "install: the unit pins the data folder and port" grep -q -- "\"--home\" \"$ZEROHEAD_HOME\" \"--bind\" \"127.0.0.1\" \"--port\" \"$port\"" "$unit_file"
  check "install: prints the address" grep -q "Address: http://localhost:$port" <<<"$out"
  check "install: prints the pairing link" grep -q "Open http://localhost:$port/pair#code=" <<<"$out"
  index="$(curl -fs "http://127.0.0.1:$port/")"
  check "install: serves the web app from inside the program" grep -q '<link rel="manifest"' <<<"$index"
  check "install: not the placeholder page" bash -c '! grep -q "zerohead is running" <<<"$1"' _ "$index"
  asset="$(grep -o '/assets/[^"]*\.js' <<<"$index" | head -n 1)"
  check "install: serves a hashed asset" curl -fs -o /dev/null "http://127.0.0.1:$port$asset"
  check "install: the data folder is the temporary one" [ -f "$ZEROHEAD_HOME/instance.sqlite" ]

  # Pair a browser, so the second run has a paired device.
  code="$(sed -n 's/^Pairing code: \([^ ]*\).*/\1/p' <<<"$out" | head -n 1)"
  curl -fs -o /dev/null -H 'content-type: application/json' \
    -d "{\"code\":\"$code\",\"device_name\":\"install test\"}" "http://127.0.0.1:$port/api/pair"
  check "install: the pairing code works" [ $? -eq 0 ]

  # 4. A second run updates the program and restarts the service.
  pid_before="$(systemctl --user show -p MainPID --value "$unit.service")"
  inode_before="$(stat -c %i "$bin")"
  out="$(ZEROHEAD_DOWNLOAD_URL="http://127.0.0.1:$dport/good" sh "$script" 2>&1)"
  rc=$?
  check "update: succeeds" [ "$rc" -eq 0 ]
  check "update: replaced the program" [ "$(stat -c %i "$bin")" != "$inode_before" ]
  pid_after="$(systemctl --user show -p MainPID --value "$unit.service")"
  check "update: restarted the service" test "$pid_after" != "$pid_before" -a "$pid_after" != 0
  check "update: the service is active" [ "$(systemctl --user is-active "$unit.service")" = active ]
  check "update: no new pairing code once a browser is paired" grep -q "To pair another browser" <<<"$out"
  check "update: the server answers" curl -fs -o /dev/null "http://127.0.0.1:$port/api/health"
else
  check "install: says to start it by hand" grep -q "cannot run as a background service here" <<<"$out"
  check "install: no unit" [ ! -e "$unit_file" ]
  out="$(ZEROHEAD_DOWNLOAD_URL="http://127.0.0.1:$dport/good" sh "$script" 2>&1)"
  check "update: succeeds" [ $? -eq 0 ]
  mkdir -p "$ZEROHEAD_HOME" && touch "$ZEROHEAD_HOME/instance.sqlite"
fi

# 5. Uninstall keeps the data.
out="$(sh -s -- --uninstall <"$script" 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "uninstall: succeeds" [ "$rc" -eq 0 ]
check "uninstall: the program is gone" [ ! -e "$bin" ]
check "uninstall: the unit is gone" [ ! -e "$unit_file" ]
check "uninstall: the data is kept" [ -f "$ZEROHEAD_HOME/instance.sqlite" ]
check "uninstall: says where the data is" grep -q "Your data is kept in $ZEROHEAD_HOME" <<<"$out"
if [ "$manager" = yes ]; then
  check "uninstall: the service is not running" bash -c "! systemctl --user is-active --quiet '$unit.service'"
  check "uninstall: the server stopped" bash -c "! curl -fs -o /dev/null 'http://127.0.0.1:$port/api/health'"
fi

# Nothing of the test is left: run the clean-up now and look.
cleanup
trap - EXIT
check "clean: no unit file" [ ! -e "$unit_file" ]
if [ "$manager" = yes ]; then
  check "clean: the manager does not know the unit" bash -c "[ -z \"\$(systemctl --user list-units --all --no-legend '$unit*')\" ]"
fi
no_process() { ! pgrep -f "$tmp/" >/dev/null; }
check "clean: no process from the test" no_process
check "clean: no temporary folder" [ ! -e "$tmp" ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All install checks passed."
