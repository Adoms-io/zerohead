#!/usr/bin/env bash
# Checks that the live site serves the build in .output/public. Run from anywhere, after
# `pnpm generate` and a deploy (.github/workflows/deploy-site.yml runs it):
#
#   site/scripts/live.sh [https://zerohead.app]
#
# The Content-Security-Policy of a build holds hashes that only that build has, so the live header
# says which build answers. Right after a deploy the old and the new build answer side by side for
# some seconds: this waits until six requests in a row serve this build (LIVE_ROUNDS rounds, five
# seconds apart, 36 by default), then checks that /install.sh follows the installer switch.
set -euo pipefail

cd "$(dirname "$0")/.."
site="${1:-https://zerohead.app}"
rounds="${LIVE_ROUNDS:-36}"
expected="$(sed -n 's/^  Content-Security-Policy: //p' .output/public/_headers 2>/dev/null || true)"
[ -n "$expected" ] || { echo "no policy in site/.output/public/_headers: run pnpm --dir site generate first" >&2; exit 1; }

policy() {
  curl -fsS -o /dev/null -D - "$site/?live=$1" | tr -d '\r' | sed -n 's/^[Cc]ontent-[Ss]ecurity-[Pp]olicy: //p'
}

ok=no
for round in $(seq 1 "$rounds"); do
  same=0
  for n in 1 2 3 4 5 6; do
    if [ "$(policy "$round-$n" || true)" = "$expected" ]; then same=$((same + 1)); fi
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

if grep -q '^ready: true' content/installer.yml; then
  curl -fsS "$site/install.sh" | cmp -s - public/install.sh || {
    echo "$site/install.sh is not site/public/install.sh" >&2
    exit 1
  }
  echo "live: /install.sh is the file in the repository"
else
  code="$(curl -s -o /dev/null -w '%{http_code}' "$site/install.sh")"
  [ "$code" = 404 ] || {
    echo "$site/install.sh answers $code although the installer switch is off" >&2
    exit 1
  }
  echo "live: /install.sh is not served (the installer switch is off)"
fi
