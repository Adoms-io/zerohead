#!/usr/bin/env bash
# Checks that the live site serves the build in .output/public. Run from anywhere, after
# `pnpm generate` and a deploy (.github/workflows/deploy-site.yml runs it):
#
#   site/scripts/live.sh [https://zerohead.app]
#
# The Content-Security-Policy of a build holds hashes that only that build has, so the live header
# says which build answers. Right after a deploy the old and the new build answer side by side for
# some seconds: this waits until six requests in a row serve this build (LIVE_ROUNDS rounds, five
# seconds apart, 36 by default), then checks a docs page, a nested 404, the installer scripts,
# and both Worker endpoints.
set -euo pipefail

cd "$(dirname "$0")/.."
site="${1:-https://zerohead.app}"
rounds="${LIVE_ROUNDS:-36}"
probe="$(date +%s)-$$"

block() {
  awk -v route="$1" '
    /^[^[:space:]]/ { active = ($0 == route) }
    active && /^  Content-Security-Policy: / {
      sub(/^  Content-Security-Policy: /, "")
      print
    }
  ' .output/public/_headers
}

expected="$(block '/*')"
doc=/docs/get-started/install
expected_doc="$(block "$doc")"
[ -n "$expected" ] && [ -n "$expected_doc" ] || {
  echo "missing fallback or $doc policy in .output/public/_headers" >&2
  exit 1
}

read_policy() {
  tr -d '\r' | awk '
    /^HTTP\// { policy = "" }
    tolower($0) ~ /^content-security-policy: / {
      sub(/^[^:]+: /, "")
      policy = policy ? policy "\n" $0 : $0
    }
    END { print policy }
  '
}

policy() {
  curl -fsS --max-time 20 -o /dev/null -D - "$site$1" | read_policy
}

ok=no
for round in $(seq 1 "$rounds"); do
  same=0
  for n in 1 2 3 4 5 6; do
    if [ "$(policy "/?live=$probe-$round-$n" || true)" = "$expected" ]; then same=$((same + 1)); fi
  done
  if [ "$same" = 6 ]; then
    ok=yes
    break
  fi
  [ "$round" = "$rounds" ] || sleep 5
done
if [ "$ok" != yes ]; then
  echo "$site does not serve this build: its policy header differs after $rounds rounds" >&2
  exit 1
fi
echo "live: this build's policy on six requests in a row"

# The checks after it are asked up to four times: one bad answer must not fail a good deploy.
ask() { curl -sS --max-time 20 --retry 3 --retry-all-errors -H 'x-zerohead-check: 1' "$@"; }

doc_policy="$(ask -f -o /dev/null -D - "$site$doc?live=$probe" | read_policy)"
[ "$doc_policy" = "$expected_doc" ] || { echo "wrong policy on $doc" >&2; exit 1; }
missing="$(ask -o /dev/null -D - -w '%{http_code}' "$site/missing/live-probe?live=$probe")"
[ "$(tail -n 1 <<< "$missing")" = 404 ] || { echo "unknown URL did not return 404" >&2; exit 1; }
[ "$(read_policy <<< "$missing")" = "$expected" ] || { echo "wrong policy on nested 404" >&2; exit 1; }
echo "live: docs and nested 404 serve their expected policies"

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
