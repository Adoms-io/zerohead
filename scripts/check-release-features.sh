#!/usr/bin/env bash
# Checks the features of the release program before it is built (plan/10 §8):
#
#   scripts/check-release-features.sh <features> [<target>]
#
# The release program must have `zerohead`'s `updater` feature, and must not have
# `zerohead-update`'s `test-support` feature, which adds a way to give another public key and
# another download address and is only for tests, nor `zerohead-core`'s `test-version` (a program
# that says another version), nor `zerohead`'s own `test-update` (which turns both on, for
# scripts/test-update.sh), nor the Composio and OpenRouter test overrides. `cargo tree` prints the features of this very
# command line; `--edges normal,build` leaves out the dev-dependencies that turn `test-support`
# on for tests. Used by scripts/release-linux.sh, tested by scripts/test-release-features.sh.
set -euo pipefail

features="${1:?usage: scripts/check-release-features.sh <features> [<target>]}"
target="${2:-x86_64-unknown-linux-musl}"
# `{p}` has spaces in it (`zerohead v0.1.4 (/path)`), so the package and its features are
# told apart by a `|`, and only the features are matched, between commas.
tree="$(cargo tree --locked -p zerohead --features "$features" --target "$target" \
  --edges normal,build --prefix none --format '{p}|{f}')"
update_line="$(grep -m1 '^zerohead-update v' <<<"$tree" || true)"
core_line="$(grep -m1 '^zerohead-core v' <<<"$tree" || true)"
cli_line="$(grep -m1 '^zerohead v' <<<"$tree" || true)"
connectors_line="$(grep -m1 '^zerohead-connectors v' <<<"$tree" || true)"
server_line="$(grep -m1 '^zerohead-server v' <<<"$tree" || true)"
[ -n "$update_line" ] || { echo "the release program does not depend on zerohead-update" >&2; exit 1; }
case ",${cli_line##*|}," in
  *,updater,*) ;;
  *) echo "the release program is not built with the updater feature: $cli_line" >&2; exit 1 ;;
esac
case ",${cli_line##*|}," in
  *,test-update,*) echo "the release program would be built with its test-update feature: $cli_line" >&2; exit 1 ;;
esac
case ",${cli_line##*|}," in
  *,test-composio,*) echo "the release program would be built with its test-composio feature: $cli_line" >&2; exit 1 ;;
esac
case ",${cli_line##*|}," in
  *,test-openrouter,*) echo "the release program would be built with its test-openrouter feature: $cli_line" >&2; exit 1 ;;
esac
case ",${update_line##*|}," in
  *,test-support,*) echo "the release program would be built with zerohead-update's test-support: $update_line" >&2; exit 1 ;;
esac
[ -n "$core_line" ] || { echo "the release program does not depend on zerohead-core" >&2; exit 1; }
case ",${core_line##*|}," in
  *,test-version,*) echo "the release program would be built with zerohead-core's test-version: $core_line" >&2; exit 1 ;;
esac
[ -n "$server_line" ] || { echo "the release program does not depend on zerohead-server" >&2; exit 1; }
case ",${server_line##*|}," in
  *,test-composio,*) echo "the release program would be built with zerohead-server's test-composio: $server_line" >&2; exit 1 ;;
esac
case ",${server_line##*|}," in
  *,test-openrouter,*) echo "the release program would be built with zerohead-server's test-openrouter: $server_line" >&2; exit 1 ;;
esac
case ",${server_line##*|}," in
  *,test-chat,*) echo "the release program would be built with zerohead-server's test-chat: $server_line" >&2; exit 1 ;;
esac
[ -n "$connectors_line" ] || { echo "the release program does not depend on zerohead-connectors" >&2; exit 1; }
case ",${connectors_line##*|}," in
  *,test-support,*) echo "the release program would be built with zerohead-connectors's test-support: $connectors_line" >&2; exit 1 ;;
esac
echo "$cli_line"
echo "$update_line"
echo "$connectors_line"
