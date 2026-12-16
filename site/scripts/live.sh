#!/usr/bin/env bash
# Checks that the live site serves the build in .output/public. Run from anywhere, after
# `pnpm generate` and a deploy (.github/workflows/deploy-site.yml runs it):
#
#   site/scripts/live.sh [https://zerohead.app]
#
# Check both X-Zerohead-Build and Content-Security-Policy. Right after a deploy successive requests
# can reach different builds. Wait until six requests in a row serve the staged build and policy
# (LIVE_ROUNDS rounds, five seconds apart, 36 by default), then check a docs page, a nested 404,
# the installer scripts, and both Worker endpoints.
set -euo pipefail

cd "$(dirname "$0")/.."
site="${1:-https://zerohead.app}"
rounds="${LIVE_ROUNDS:-36}"
probe="$(date +%s)-$$"

read_headers() {
  tr -d '\r' | awk '
    /^HTTP\// { policy = build = ""; policies = builds = 0 }
    tolower($0) ~ /^[[:blank:]]*content-security-policy:[[:blank:]]*/ {
      sub(/^[^:]+:[[:blank:]]*/, "")
      policy = $0
      policies++
    }
    tolower($0) ~ /^[[:blank:]]*x-zerohead-build:[[:blank:]]*/ {
      sub(/^[^:]+:[[:blank:]]*/, "")
      build = $0
      builds++
    }
    END {
      if (policies != 1 || builds != 1 || policy == "" || build !~ /^[a-zA-Z0-9_-]+$/) exit 1
      print policy "\n" build
    }
  '
}

expected="$(read_headers < .output/public/_headers)" || {
  echo "missing or invalid CSP or build ID in .output/public/_headers" >&2
  exit 1
}

ok=no
for round in $(seq 1 "$rounds"); do
  same=0
  for n in 1 2 3 4 5 6; do
    if actual="$(curl -fsS --max-time 20 -o /dev/null -D - "$site/?live=$probe-$round-$n" | read_headers)" &&
      [ "$actual" = "$expected" ]; then same=$((same + 1)); fi
  done
  if [ "$same" = 6 ]; then
    ok=yes
    break
  fi
  [ "$round" = "$rounds" ] || sleep 5
done
if [ "$ok" != yes ]; then
  echo "$site does not serve the staged build ID and policy after $rounds rounds" >&2
  exit 1
fi
echo "live: staged build ID and policy on six requests in a row"

# The checks after it are asked up to four times: one bad answer must not fail a good deploy.
ask() { curl -sS --max-time 20 --retry 3 --retry-all-errors -H 'x-zerohead-check: 1' "$@"; }

doc=/docs/get-started/install
if ! doc_headers="$(ask -f -o /dev/null -D - "$site$doc?live=$probe" | read_headers)" ||
  [ "$doc_headers" != "$expected" ]; then
  echo "wrong build ID or policy on $doc" >&2
  exit 1
fi
missing="$(ask -o /dev/null -D - -w '%{http_code}' "$site/missing/live-probe?live=$probe")"
[ "$(tail -n 1 <<< "$missing")" = 404 ] || { echo "unknown URL did not return 404" >&2; exit 1; }
if ! missing_headers="$(read_headers <<< "$missing")" || [ "$missing_headers" != "$expected" ]; then
  echo "wrong build ID or policy on nested 404" >&2
  exit 1
fi
echo "live: docs and nested 404 serve the staged build ID and policy"

for script in install.sh install.ps1; do
  if [ -f ".output/public/$script" ]; then
    ask -f "$site/$script" | cmp -s - ".output/public/$script" || {
      echo "$site/$script differs from the staged artifact" >&2
      exit 1
    }
    echo "live: /$script matches the staged artifact"
  else
    code="$(ask -o /dev/null -w '%{http_code}' "$site/$script")"
    [ "$code" = 404 ] || { echo "$site/$script answers $code without a staged file" >&2; exit 1; }
    echo "live: /$script is absent"
  fi
done

# The download Worker is part of the same deploy: it answers with the latest release, or with 404
# while the bucket is empty. Anything else means the Worker or its bucket binding is broken.
code="$(ask -o /dev/null -w '%{http_code}' "$site/download/latest/linux-x86_64")"
case "$code" in
  200 | 404) echo "live: /download answers ($code)" ;;
  *)
    echo "$site/download/latest/linux-x86_64 answers $code" >&2
    exit 1
    ;;
esac

code="$(ask -o /dev/null -w '%{http_code}' "$site/api/stats")"
[ "$code" = 200 ] || {
  echo "$site/api/stats answers $code" >&2
  exit 1
}
echo "live: /api/stats answers (200)"
