#!/usr/bin/env bash
# Runs site/public/install.sh end to end against a release, served from this machine.
#
#   scripts/release-linux.sh <folder> && scripts/test-install.sh <folder>
#   scripts/test-install.sh --program target/debug/zerohead     (CI: packs that program itself)
#
# Without a service manager or a release build, it checks: an unsupported system, an empty bucket,
# a missing archive, a download cut off, a wrong SHA-256 (also over an existing install), no
# checksum tool, every prefix of the script piped to sh (a download cut short runs nothing), and
# leftovers of a service whose program is gone. Then it installs with its own port and data
# folder, updates to a second release (with wget and shasum) without giving them, checks they
# were kept and the data is still there, and uninstalls, which keeps the data and names it.
# With a user service manager it also checks the service: running, its own process answering,
# restarted by the update, and, with a release folder, the web app served from inside the program
# (a program given with --program need not carry it).
#
# It never touches your own install: before anything else HOME, XDG_CONFIG_HOME, XDG_DATA_HOME,
# XDG_STATE_HOME, XDG_CACHE_HOME, TMPDIR and ZEROHEAD_HOME point into a temporary folder, the
# server gets a free port (never 4747), and the service is a unit with its own name
# (zerohead-installtest-<pid>), installed in runtime mode: in $XDG_RUNTIME_DIR/systemd/user, gone
# at the next restart, not in your ~/.config. XDG_RUNTIME_DIR stays as it is, because the user
# service manager is reached through it. Whatever happens, the unit, the processes and the
# temporary folder are removed at the end, and the end checks that they are.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
script="$repo/site/public/install.sh"
case "${1:-}" in
  --program) program="$(cd "$(dirname "${2:?usage: --program <zerohead>}")" && pwd)/$(basename "$2")"; release="" ;;
  "") echo "usage: scripts/test-install.sh <release folder> | --program <zerohead>" >&2; exit 2 ;;
  *) release="$(cd "$1" && pwd)"; program="" ;;
esac
[ -z "$release" ] || [ -f "$release/latest/linux-x86_64" ] || { echo "$release has no latest/linux-x86_64" >&2; exit 2; }

# The temporary home comes first: the clean-up below only ever acts inside it.
tmp="$(mktemp -d)"
export HOME="$tmp/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export TMPDIR="$tmp/tmpdir"
unset ZEROHEAD_HOME ZEROHEAD_PORT ZEROHEAD_INSTALL_DIR ZEROHEAD_BIND ZEROHEAD_WEB_DIR ZEROHEAD_SERVICE_RUNTIME
unit="zerohead-installtest-$$"
export ZEROHEAD_SERVICE_NAME="$unit"
runtime_units="${XDG_RUNTIME_DIR:-}/systemd/user"
had_runtime_units=no
[ -d "$runtime_units" ] && had_runtime_units=yes
serve_pid=""
failures=0
mkdir -p "$HOME" "$TMPDIR"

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
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
port() { # a free port that is never 4747
  local p
  p="$(free_port)"
  while [ "$p" = 4747 ]; do p="$(free_port)"; done
  echo "$p"
}

manager=no
systemctl --user show-environment >/dev/null 2>&1 && manager=yes
if [ "$manager" = yes ]; then
  # Runtime mode needs the manager (and XDG_RUNTIME_DIR).
  export ZEROHEAD_SERVICE_RUNTIME=1
  unit_file="$runtime_units/$unit.service"
else
  unit_file="$XDG_CONFIG_HOME/systemd/user/$unit.service"
fi
bin="$HOME/.local/bin/zerohead"

# pack <program> <version> <folder>: a release laid out as the bucket holds it.
pack() {
  local name="zerohead-$2-linux-x86_64" stage="$tmp/stage-$2" sum
  mkdir -p "$stage/$name" "$3/releases/$2" "$3/latest"
  cp "$1" "$stage/$name/zerohead"
  cp "$repo/LICENSE" "$stage/$name/LICENSE"
  tar -C "$stage" -czf "$3/releases/$2/$name.tar.gz" "$name"
  sum="$(sha256sum "$3/releases/$2/$name.tar.gz" | cut -d' ' -f1)"
  echo "$sum  $name.tar.gz" >"$3/releases/$2/$name.tar.gz.sha256"
  printf 'version=%s\nfile=%s\nsha256=%s\n' "$2" "$name.tar.gz" "$sum" >"$3/latest/linux-x86_64"
}

# The downloads: the release (good), a second release of the same program under a later version
# (next), one with a damaged archive (bad), an empty bucket, one without the archive, and /cut/,
# which sends half of each archive and then hangs up.
served="$tmp/served"
mkdir -p "$served/empty" "$served/noarchive/latest"
if [ -n "$release" ]; then
  version="$(sed -n 's/^version=//p' "$release/latest/linux-x86_64")"
  cp -R "$release" "$served/good"
  mkdir -p "$tmp/unpacked"
  tar -xzf "$served/good/releases/$version/zerohead-$version-linux-x86_64.tar.gz" -C "$tmp/unpacked"
  program="$tmp/unpacked/zerohead-$version-linux-x86_64/zerohead"
else
  version="$("$program" --version | cut -d' ' -f2)"
  pack "$program" "$version" "$served/good"
fi
next="$version.1"
pack "$program" "$next" "$served/next"
cp -R "$served/good" "$served/bad"
printf 'x' >>"$served/bad/releases/$version/zerohead-$version-linux-x86_64.tar.gz"
cp "$served/good/latest/linux-x86_64" "$served/noarchive/latest/"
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
  curl -fs "http://127.0.0.1:$dport/good/latest/linux-x86_64" >/dev/null && break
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
base_tools=(sh dash uname id mktemp rm sed tar gzip mkdir cp chmod mv cut grep systemctl loginctl)

echo "user service manager: $manager; unit $unit; releases $version and $next"

nothing_installed() {
  [ ! -e "$HOME/.local" ] && [ ! -e "$unit_file" ] && [ -z "$(ls -A "$TMPDIR")" ]
}
refused() { # refused <name> <expected words> <output> <exit status>
  check "$1: refused" [ "$4" -ne 0 ]
  check "$1: says so" has "$2" "$3"
  check "$1: nothing installed, nothing left behind" nothing_installed
}

# 1. An unsupported system changes nothing.
mkdir -p "$tmp/fake"
for system in "Darwin arm64" "Linux aarch64"; do
  set -- $system
  printf '#!/bin/sh\ncase "$1" in -s) echo %s ;; -m) echo %s ;; *) echo %s ;; esac\n' "$1" "$2" "$1" >"$tmp/fake/uname"
  chmod +x "$tmp/fake/uname"
  out="$(PATH="$tmp/fake:$PATH" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh "$script" 2>&1)"
  refused "unsupported $system" "installs on Linux x86_64 today" "$out" $?
done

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

# 6. Uninstall with the program gone but its service file left.
mkdir -p "$XDG_CONFIG_HOME/systemd/user"
leftover="$XDG_CONFIG_HOME/systemd/user/$unit.service"
touch "$leftover"
out="$(sh "$script" --uninstall 2>&1)"
check "leftover service: says it is still installed" has "still installed" "$out"
check "leftover service: gives the commands" has "systemctl --user disable --now $unit.service" "$out"
rm -f "$leftover"
rm -r "${XDG_CONFIG_HOME:?}/systemd"

# 7. The piped install, with its own port and data folder.
port="$(port)"
data="$tmp/my-data"
out="$(ZEROHEAD_PORT="$port" ZEROHEAD_HOME="$data" ZEROHEAD_DOWNLOAD_URL="$(url good)" sh <"$script" 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "install: succeeds" [ "$rc" -eq 0 ]
check "install: the program is in ~/.local/bin" [ -x "$bin" ]
check "install: the program runs" [ "$("$bin" --version)" = "zerohead $version" ]
check "install: says how to add ~/.local/bin to PATH" has "is not on your PATH" "$out"
check "install: no temporary folder left" [ -z "$(ls -A "$TMPDIR")" ]
if [ "$manager" = yes ]; then
  check "install: the unit is in the runtime folder" [ -f "$unit_file" ]
  check "install: the service is active" [ "$(systemctl --user is-active "$unit.service")" = active ]
  check "install: the unit has the data folder and port" grep -q -- "\"--home\" \"$data\" \"--bind\" \"127.0.0.1\" \"--port\" \"$port\" \"serve\" \"--no-pairing-code\"" "$unit_file"
  check "install: prints the address" has "Address: http://localhost:$port" "$out"
  check "install: prints the pairing link" has "Open http://localhost:$port/pair#code=" "$out"
  check "install: no pairing code in the journal" bash -c "! journalctl --user -u '$unit.service' --no-pager 2>/dev/null | grep -q 'Pairing code'"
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
    pid_before="$(systemctl --user show -p MainPID --value "$unit.service")"
    inode_before="$(stat -c %i "$bin")"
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
    check "update: replaced the program" [ "$(stat -c %i "$bin")" != "$inode_before" ]
    pid_after="$(systemctl --user show -p MainPID --value "$unit.service")"
    check "update: restarted the service" test "$pid_after" != "$pid_before" -a "$pid_after" != 0
    check "update: the service is active" [ "$(systemctl --user is-active "$unit.service")" = active ]
    check "update: the unit still has the data folder and port" grep -q -- "\"--home\" \"$data\" \"--bind\" \"127.0.0.1\" \"--port\" \"$port\"" "$unit_file"
    check "update: the paired browser is still there" has "To pair another browser" "$out"
    check "update: the server answers on its port" curl -fs -o /dev/null "http://127.0.0.1:$port/api/health"
    # 9. `zerohead restart` restarts this test unit (ZEROHEAD_SERVICE_NAME names it).
    pid_before="$(systemctl --user show -p MainPID --value "$unit.service")"
    out="$("$bin" restart 2>&1)"
    rc=$?
    check "restart: succeeds" [ "$rc" -eq 0 ]
    check "restart: says so" has "Restarted $unit." "$out"
    pid_after="$(systemctl --user show -p MainPID --value "$unit.service")"
    check "restart: a new process" test "$pid_after" != "$pid_before" -a "$pid_after" != 0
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
  if command -v wget >/dev/null && command -v shasum >/dev/null; then
    tools "$tmp/wget" "${base_tools[@]}" wget shasum
    out="$(PATH="$tmp/wget" ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
  else
    out="$(ZEROHEAD_DOWNLOAD_URL="$(url next)" sh "$script" 2>&1)"
  fi
  check "update: succeeds" [ $? -eq 0 ]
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
if [ "$manager" = yes ]; then
  check "uninstall: names the data folder the service used" has "Your data is kept in $data." "$out"
  check "uninstall: the data is kept" [ -f "$data/instance.sqlite" ]
  check "uninstall: the service is not running" bash -c "! systemctl --user is-active --quiet '$unit.service'"
  out="$("$program" restart 2>&1)"
  check "restart after uninstall: refused" [ $? -ne 0 ]
  check "restart after uninstall: says none is installed" has "No user service called $unit is installed" "$out"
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
