#!/usr/bin/env bash
# Updates a real service end to end, in a temporary home (plan/10 §4 and §9, milestone 5):
#
#   scripts/test-update.sh                      (builds target/debug with `updater,test-update`)
#   scripts/test-update.sh <program> [<fake agent>]
#
# One installed program is updated three times through the service the way the owner's is:
#
#   1. a good release: the new version answers, the phase ends `done`, the data was copied;
#   2. a broken release (it says its version and installs its service, but `serve` stops at once):
#      the helper goes back, the old version answers again, the data is back, and the version is
#      skipped;
#   3. an update asked while a run is going: the run is not cut short, the update waits and then
#      goes on when the owner ends the run.
#
# The "old" and the "new" releases are copies of one build with a trailer that sets the version, the
# download address and the public key to trust (`crates/cli/src/test_update.rs`, feature
# `test-update`, which no release has: `scripts/check-release-features.sh` refuses it). The key is
# made when the script runs and signs with `scripts/release-sign.sh`; the downloads are a server on
# loopback. Nothing reaches zerohead.app or the bucket.
#
# It never touches your own install: HOME, the XDG folders, TMPDIR and ZEROHEAD_HOME point into a
# temporary folder, the server gets a free port (never 4747), and the service is a unit named
# zerohead-updatetest-<pid> (its helper is zerohead-updatetest-<pid>-update), installed in runtime
# mode in $XDG_RUNTIME_DIR/systemd/user. Every systemctl call names one of those two units. Whatever
# happens, they, the processes this script started and the temporary folder are removed at the end,
# and the end checks that they are. Without a user service manager it says why and skips.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"

if ! systemctl --user show-environment >/dev/null 2>&1 || [ -z "${XDG_RUNTIME_DIR:-}" ]; then
  echo "SKIP test-update: there is no user service manager here (systemctl --user and XDG_RUNTIME_DIR), and updating goes through one."
  exit 0
fi
for tool in openssl python3 curl sha256sum tar; do
  command -v "$tool" >/dev/null 2>&1 || { echo "SKIP test-update: $tool is needed"; exit 0; }
done

if [ -n "${1:-}" ]; then
  base="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
  fake="$(cd "$(dirname "${2:?usage: scripts/test-update.sh <program> <fake agent>}")" && pwd)/$(basename "$2")"
else
  (cd "$repo" && cargo build -p zerohead --features updater,test-update -p zerohead-fake-agent) || exit 2
  base="$repo/target/debug/zerohead"
  fake="$repo/target/debug/zerohead-fake-agent"
fi

# The temporary home comes first: the clean-up below only ever acts inside it.
tmp="$(mktemp -d)"
export HOME="$tmp/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state" XDG_CACHE_HOME="$HOME/.cache"
export TMPDIR="$tmp/tmpdir"
unset ZEROHEAD_HOME ZEROHEAD_PORT ZEROHEAD_INSTALL_DIR ZEROHEAD_BIND ZEROHEAD_WEB_DIR RELEASE_SIGNING_KEY
unit="zerohead-updatetest-$$"
helper_unit="$unit-update"
export ZEROHEAD_SERVICE_NAME="$unit" ZEROHEAD_SERVICE_RUNTIME=1
runtime_units="$XDG_RUNTIME_DIR/systemd/user"
had_runtime_units=no
[ -d "$runtime_units" ] && had_runtime_units=yes
serve_pid=""
failures=0
mkdir -p "$HOME/.local/bin" "$TMPDIR"
bin="$HOME/.local/bin/zerohead"
data="$tmp/data"

cleanup() {
  # Only these two units, by their exact names.
  for name in "$helper_unit" "$unit"; do
    systemctl --user stop "$name.service" >/dev/null 2>&1
    systemctl --user disable --runtime "$name.service" >/dev/null 2>&1
  done
  rm -f "${runtime_units:?}/${unit:?}.service"
  systemctl --user daemon-reload >/dev/null 2>&1
  for name in "$helper_unit" "$unit"; do
    systemctl --user reset-failed "$name.service" >/dev/null 2>&1
  done
  if [ "$had_runtime_units" = no ]; then
    rmdir "$runtime_units/default.target.wants" "$runtime_units" 2>/dev/null
  fi
  [ -n "$serve_pid" ] && kill "$serve_pid" 2>/dev/null && wait "$serve_pid" 2>/dev/null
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

# The key: made now, trusted by the trailer, signing with scripts/release-sign.sh.
openssl genpkey -algorithm ed25519 -out "$tmp/key.pem" 2>/dev/null || { echo "openssl 3 is needed to make a key"; exit 2; }
pub_hex="$(openssl pkey -in "$tmp/key.pem" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')"
signing_key="$(cat "$tmp/key.pem")"

dport="$(port)"
served="$tmp/served"
mkdir -p "$served"

# program <version> <out> [broken]: a copy of the build that says <version> and trusts the key.
program() {
  cp "$base" "$2"
  chmod 755 "$2"
  printf '\nzerohead-test-update\nversion=%s\nurl=http://127.0.0.1:%s\nkey=%s\n' "$1" "$dport" "$pub_hex" >>"$2"
  [ -z "${3:-}" ] || printf 'broken=1\n' >>"$2"
}
# release <version> [broken]: puts the release in the bucket the way it is laid out, and signs it.
release() {
  local name="zerohead-$1-linux-x86_64" stage="$tmp/stage-$1" sum
  mkdir -p "$stage/$name" "$served/releases/$1" "$served/latest"
  program "$1" "$stage/$name/zerohead" "${2:-}"
  cp "$repo/LICENSE" "$stage/$name/LICENSE"
  tar -C "$stage" -czf "$served/releases/$1/$name.tar.gz" "$name"
  sum="$(sha256sum "$served/releases/$1/$name.tar.gz" | cut -d' ' -f1)"
  echo "$sum  $name.tar.gz" >"$served/releases/$1/$name.tar.gz.sha256"
  printf 'version=%s\nfile=%s\nsha256=%s\n' "$1" "$name.tar.gz" "$sum" >"$served/latest/linux-x86_64"
  RELEASE_SIGNING_KEY="$signing_key" sh "$repo/scripts/release-sign.sh" "$served" >/dev/null
}

cat >"$tmp/serve.py" <<'EOF'
import http.server, sys
root = sys.argv[2]
class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=root, **kwargs)
    def log_message(self, *args):
        pass
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), Handler).serve_forever()
EOF
# A call of the server's protocol over its socket: rpc.py <port> <token> <method> [<json params>].
cat >"$tmp/rpc.py" <<'EOF'
import base64, json, os, socket, struct, sys
port, token, method = int(sys.argv[1]), sys.argv[2], sys.argv[3]
params = json.loads(sys.argv[4]) if len(sys.argv) > 4 else {}
sock = socket.create_connection(("127.0.0.1", port), timeout=20)
f = sock.makefile("rb")
key = base64.b64encode(os.urandom(16)).decode()
sock.sendall(("GET /ws HTTP/1.1\r\nHost: 127.0.0.1:%d\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
              "Sec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n" % (port, key)).encode())
head = f.readline()
assert b" 101 " in head, head
while f.readline() not in (b"\r\n", b""):
    pass
def send(obj):
    data = json.dumps(obj).encode()
    mask = os.urandom(4)
    n = len(data)
    frame = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n))
    sock.sendall(frame + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
def recv():
    while True:
        b0, b1 = f.read(2)
        n = b1 & 0x7F
        if n == 126:
            n = struct.unpack(">H", f.read(2))[0]
        elif n == 127:
            n = struct.unpack(">Q", f.read(8))[0]
        data = f.read(n)
        if b0 & 0x0F == 1:
            return json.loads(data)
        if b0 & 0x0F == 8:
            raise SystemExit("the socket closed")
def call(id, method, params):
    send({"id": id, "method": method, "params": params})
    while True:
        frame = recv()
        if frame.get("id") == id:
            if not frame.get("ok"):
                raise SystemExit("%s: %s" % (method, frame.get("error")))
            return frame.get("result")
call("login", "auth.login", {"token": token})
print(json.dumps(call("call", method, params)))
EOF
python3 -I "$tmp/serve.py" "$dport" "$served" >"$tmp/http.log" 2>&1 &
serve_pid=$!

old=0.9.0
good=0.9.1
bad=0.9.2
last=0.9.3
release "$good"
for _ in $(seq 50); do
  curl -fs "http://127.0.0.1:$dport/latest/linux-x86_64" >/dev/null && break
  sleep 0.1
done

version_at() { curl -fs "http://127.0.0.1:$sport/api/health" | sed -n 's/.*"version":"\([^"]*\)".*/\1/p'; }
wait_version() { # wait_version <version> <seconds>
  local _
  for _ in $(seq $(($2 * 4))); do
    [ "$(version_at)" = "$1" ] && return 0
    sleep 0.25
  done
  return 1
}
state() { python3 -I -c '
import sqlite3, sys
db = sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True, timeout=10)
print(db.execute("select " + sys.argv[2] + " from update_state where id = 1").fetchone()[0])' "$data/instance.sqlite" "$1" 2>/dev/null; }
# soon <seconds> <command...>: the command succeeds within the time (the helper writes `done` and
# tidies up a moment after the new version first answers).
soon() {
  local _ seconds="$1"
  shift
  for _ in $(seq $((seconds * 4))); do
    "$@" && return 0
    sleep 0.25
  done
  return 1
}
only_the_last_copy() { [ "$(ls "$data/updates" | wc -l)" = 1 ] && [ -d "$data/updates/$good" ]; }
# The phase is stored with its version ("done: 0.9.1"); phase_is done tests the word.
phase_is() { case "$(state phase)" in "$1" | "$1:"*) return 0 ;; *) return 1 ;; esac; }
main_pid() { systemctl --user show -p MainPID --value "$unit.service"; }
rpc() { python3 -I "$tmp/rpc.py" "$sport" "$token" "$@"; }

echo "unit $unit (helper $helper_unit); releases $old, $good, $bad (broken) and $last"

# The installed program and its service, as the install command leaves them.
program "$old" "$bin"
sport="$(port)"
out="$("$bin" --home "$data" --port "$sport" service install --no-pairing-link 2>&1)"
check "install: the old program is installed and answers" [ "$(version_at)" = "$old" ]
check "install: the unit says its own name" grep -q "ZEROHEAD_SERVICE_NAME=$unit" "$runtime_units/$unit.service"
[ "$(version_at)" = "$old" ] || { echo "$out"; exit 1; }

# A device, a company and an agent run by the fake agent, and a marker in the data.
"$bin" --home "$data" harness connect claude_code --path "$fake" >/dev/null 2>&1
code="$("$bin" --home "$data" pair 2>&1 | sed -n 's/^Pairing code: \([^ ]*\).*/\1/p' | head -n 1)"
token="$(curl -fs -H 'content-type: application/json' -d "{\"code\":\"$code\",\"device_name\":\"update test\"}" "http://127.0.0.1:$sport/api/pair" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')"
company="$(rpc companies.create '{"name":"Acme"}' | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["company"]["id"])')"
python3 -I -c '
import sqlite3, sys
db = sqlite3.connect(sys.argv[1], timeout=10)
db.execute("create table update_test_marker (note text)")
db.execute("insert into update_test_marker values (?)", ("before the update",))
db.commit()' "$data/instance.sqlite"
marker() { python3 -I -c '
import sqlite3, sys
print(sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True, timeout=10).execute("select note from update_test_marker").fetchone()[0])' "$data/instance.sqlite" 2>/dev/null; }
check "data: a company was made" [ -n "$company" ]
check "data: the marker is there" [ "$(marker)" = "before the update" ]

# 1. A good release.
pid_before="$(main_pid)"
out="$("$bin" --home "$data" update 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "good update: the command succeeds" [ "$rc" -eq 0 ]
check "good update: the new version answers" wait_version "$good" 30
check "good update: the service is a new process of the same unit" bash -c "[ \"\$(systemctl --user show -p MainPID --value '$unit.service')\" != '$pid_before' ] && systemctl --user is-active --quiet '$unit.service'"
check "good update: the program on disk is the new one" [ "$("$bin" --version)" = "zerohead $good" ]
check "good update: the phase ends done" soon 10 phase_is done
check "good update: the data was copied before the swap" [ -f "$data/updates/$old/instance.sqlite" ]
check "good update: the copy has the marker" python3 -I -c '
import sqlite3, sys
sys.exit(0 if sqlite3.connect("file:%s?mode=ro" % sys.argv[1], uri=True).execute("select note from update_test_marker").fetchone()[0] == "before the update" else 1)' "$data/updates/$old/instance.sqlite"
check "good update: the data is the same" [ "$(marker)" = "before the update" ]
check "good update: nothing is left beside the program" bash -c "[ ! -e '$HOME/.local/bin/.zerohead.new' ]"
check "good update: the helper is gone" bash -c "! systemctl --user is-active --quiet '$helper_unit.service'"
check "good update: no pairing code in the journal" bash -c "! journalctl --user -u '$unit.service' -u '$helper_unit.service' --no-pager 2>/dev/null | grep -q 'Pairing code'"

# 2. A broken release: the helper goes back.
release "$bad" broken
out="$("$bin" --home "$data" update 2>&1)"
rc=$?
echo "$out" | sed 's/^/  | /'
check "broken update: the command does not say it worked" [ "$rc" -ne 0 ]
check "broken update: the old version answers again" wait_version "$good" 90
check "broken update: the program on disk is the old one" [ "$("$bin" --version)" = "zerohead $good" ]
check "broken update: the words say it went back" has "$bad did not start, so zerohead went back to $good" "$out"
check "broken update: the data is back" [ "$(marker)" = "before the update" ]
check "broken update: that version is skipped" [ "$(state skip)" = "$bad" ]
check "broken update: the unit is not left failed" bash -c "[ \"\$(systemctl --user is-failed '$unit.service')\" != failed ]"
# It is not tried again by itself.
out="$("$bin" --home "$data" update --check 2>&1)"
check "broken update: a check does not offer it again" bash -c "! grep -q 'to $bad' <<<\"\$1\"" _ "$out"

# 3. An update asked while a run is going.
release "$last"
rpc agents.create "{\"company_id\":\"$company\",\"name\":\"Ada\",\"title\":\"Engineer\",\"adapter\":\"claude_code\",\"adapter_config\":{\"command\":\"$fake\",\"env\":{\"ZEROHEAD_FAKE_SCENARIO\":\"hang\"}}}" >"$tmp/agent.json"
agent="$(python3 -I -c 'import json,sys; print(json.load(sys.stdin)["agent"]["id"])' <"$tmp/agent.json")"
rpc tasks.create "{\"company_id\":\"$company\",\"title\":\"Never ends\",\"assignee_agent_id\":\"$agent\"}" >/dev/null
run=""
for _ in $(seq 100); do
  run="$(rpc runs.list "{\"company_id\":\"$company\"}" | python3 -I -c 'import json,sys; r = json.load(sys.stdin)["runs"]; print(r[0]["id"] if r else "")')"
  [ -n "$run" ] && break
  sleep 0.2
done
check "run: it started" [ -n "$run" ]
"$bin" --home "$data" update >"$tmp/update-3.out" 2>&1 &
update_pid=$!
waiting=no
for _ in $(seq 100); do
  phase_is waiting && { waiting=yes; break; }
  sleep 0.2
done
check "run: the update waits for it" [ "$waiting" = yes ]
sleep 2
check "run: it was not cut short, and nothing was swapped" bash -c "[ \"\$(curl -fs http://127.0.0.1:$sport/api/health | sed -n 's/.*\"version\":\"\\([^\"]*\\)\".*/\\1/p')\" = '$good' ] && kill -0 $update_pid"
check "run: the run is still going" bash -c "python3 -I '$tmp/rpc.py' '$sport' '$token' runs.list '{\"company_id\":\"$company\"}' | python3 -I -c 'import json,sys; r = json.load(sys.stdin)[\"runs\"]; sys.exit(0 if r and r[0][\"status\"] == \"running\" else 1)'"
rpc runs.cancel "{\"company_id\":\"$company\",\"run_id\":\"$run\"}" >/dev/null
wait "$update_pid"
rc=$?
echo "$(cat "$tmp/update-3.out")" | sed 's/^/  | /'
check "run: the update goes on once the run ends" [ "$rc" -eq 0 ]
check "run: the new version answers" wait_version "$last" 30
check "run: the phase ends done" soon 10 phase_is done
check "run: only the last copy of the data is kept" soon 10 only_the_last_copy

# Nothing of the test is left: run the clean-up now and look.
cleanup
trap - EXIT
check "clean: no unit file" [ ! -e "$runtime_units/$unit.service" ]
check "clean: the manager knows neither unit" bash -c "[ -z \"\$(systemctl --user list-units --all --no-legend 'zerohead-updatetest-$$*')\" ]"
no_process() { ! pgrep -f "$tmp/" >/dev/null; }
check "clean: no process from the test" no_process
check "clean: no temporary folder" [ ! -e "$tmp" ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All update checks passed."
