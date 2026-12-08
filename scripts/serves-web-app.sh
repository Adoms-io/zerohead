#!/usr/bin/env bash
# Checks that a zerohead program serves the web app that was built into it, and not the
# placeholder page it shows when it has none.
#
#   scripts/serves-web-app.sh <program>
#
# It starts the program on a data folder and a free port of its own (never 4747), asks for the
# page and for one of the page's scripts, and stops the program. `scripts/release-linux.sh`,
# `release-macos.sh` and `release-windows.sh` (in Git Bash) run it on the release program before
# packing it, so a release without the web app is never made.
set -euo pipefail

bin="$(realpath "${1:?usage: scripts/serves-web-app.sh <program>}")"
work="$(mktemp -d)"
pid=""
cleanup() {
  if [ -n "$pid" ]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

# python3, or python where there is no python3 (a GitHub Windows runner).
free_port() {
  local code='import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
  python3 -c "$code" 2>/dev/null || python -c "$code"
}
port="$(free_port)"
while [ "$port" = 4747 ]; do port="$(free_port)"; done
url="http://127.0.0.1:$port"

# From an empty folder and with no web folder named, so only the app inside the program can be
# served: a `web/dist` beside the caller, or ZEROHEAD_WEB_DIR, would otherwise win.
cd "$work"
env -u ZEROHEAD_WEB_DIR "$bin" --home "$work/data" --bind 127.0.0.1 --port "$port" \
  serve --no-pairing-code >"$work/log" 2>&1 &
pid=$!

fail() {
  echo "$bin does not serve the web app: $1" >&2
  sed 's/^/  | /' "$work/log" >&2
  exit 1
}

# Up to 20 seconds for the server to answer; sooner if it has stopped.
for _ in $(seq 1 100); do
  curl -fs -o /dev/null "$url/api/health" && break
  kill -0 "$pid" 2>/dev/null || fail "it stopped before it answered"
  sleep 0.2
done
page="$(curl -fs "$url/")" || fail "no answer for the page"
if grep -q 'zerohead is running' <<<"$page"; then fail "it serves the placeholder page"; fi
grep -q '<link rel="manifest"' <<<"$page" || fail "the page is not the web app"
asset="$(grep -o '/assets/[^"]*\.js' <<<"$page" | head -n 1 || true)"
[ -n "$asset" ] || fail "the page names no script"
curl -fs -o /dev/null "$url$asset" || fail "the page's script $asset is not served"
echo "$bin serves the web app"
