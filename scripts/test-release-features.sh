#!/usr/bin/env bash
# Tests scripts/check-release-features.sh against what `cargo tree` really prints for the
# feature sets a release could be built with. It builds nothing and contacts nothing (`cargo
# tree` needs the crates already fetched, as the other checks do).
#
#   scripts/test-release-features.sh
set -u

cd "$(git rev-parse --show-toplevel)"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
check=scripts/check-release-features.sh
failures=0

expect() { # expect <ok|refused> <features> <words the refusal says>
  want="$1" features="$2" words="${3:-}"
  out="$("$check" "$features" 2>&1)"
  rc=$?
  if [ "$want" = ok ] && [ "$rc" -eq 0 ]; then
    echo "ok: $features passes"
  elif [ "$want" = refused ] && [ "$rc" -ne 0 ] && grep -q -- "$words" <<<"$out"; then
    echo "ok: $features is refused ($words)"
  else
    echo "FAIL: $features should be $want, exit $rc: $out" >&2
    failures=$((failures + 1))
  fi
}

# What the release builds.
expect ok "embedded-web,updater"
# Only the updater: whether it passes must not depend on the order the features print in.
expect ok "updater"
# `test-support` first, last and alone among the updater's features.
expect refused "embedded-web,updater,zerohead-update/test-support" "test-support"
expect refused "updater,zerohead-update/test-support" "test-support"
# The program built for the end-to-end run of updating (scripts/test-update.sh): its own feature,
# and the two it turns on in other crates, are each refused, however they are asked for.
expect refused "embedded-web,updater,test-update" "test-update"
expect refused "updater,test-update" "test-update"
expect refused "embedded-web,updater,zerohead-core/test-version" "test-version"
# Composio test override features must never enter a release.
expect refused "embedded-web,updater,test-composio" "test-composio"
expect refused "embedded-web,updater,zerohead-connectors/test-support" "test-support"
expect refused "embedded-web,updater,zerohead-server/test-composio" "test-composio"
# The OpenRouter test override (plan/15): refused on the program and on the server by name.
expect refused "embedded-web,updater,test-openrouter" "test-openrouter"
expect refused "embedded-web,updater,zerohead-server/test-openrouter" "test-openrouter"
# No updater, with and without `test-support`.
expect refused "embedded-web" "updater feature"
expect refused "embedded-web,zerohead-update/test-support" "updater feature"

[ "$failures" -eq 0 ] && echo "All release feature checks passed." || exit 1
