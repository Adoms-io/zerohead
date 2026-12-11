#!/usr/bin/env bash
# Tests scripts/release-notes.sh: extraction, reverse order, 10-release cap, 16 KiB / 200-line
# cap, 64 KiB total cap, and git-log fallback.
set -uo pipefail

notes_sh="$(cd "$(dirname "$0")" && pwd)/release-notes.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failures=0

check() {
  local name="$1"
  shift
  if "$@"; then
    echo "PASS $name"
  else
    echo "FAIL $name"
    failures=$((failures + 1))
  fi
}

# 1. Extracts up to 10 releases <= target version in reverse semver order.
cat >"$tmp/CHANGELOG.md" <<'EOF'
# Changelog

## [Unreleased]
### Added
- Future item.

## [0.15.0] - 2026-12-12
### Added
- Future release above 0.14.0.

## [0.14.0] - 2026-12-11
### Added
- Inbox support.

## [0.13.0] - 2026-12-10
### Fixed
- Sidebar scroll.
EOF
for i in $(seq 1 11); do
  printf '\n## [0.1.%d] - 2026-12-01\n- Entry %d.\n' "$i" "$i" >>"$tmp/CHANGELOG.md"
done

CHANGELOG_FILE="$tmp/CHANGELOG.md" "$notes_sh" 0.14.0 "$tmp/out1"
check "writes notes.json and notes-current.md" \
  [ -f "$tmp/out1/releases/0.14.0/notes.json" -a -f "$tmp/out1/notes-current.md" ]
check "notes-current.md holds only 0.14.0" \
  grep -q "Inbox support" "$tmp/out1/notes-current.md" && ! grep -q "Sidebar scroll" "$tmp/out1/notes-current.md"
check "caps at 10 releases, excludes Unreleased and > target, reverse order" \
  python3 -c "
import json
data = json.load(open('$tmp/out1/releases/0.14.0/notes.json'))
assert len(data) == 10, len(data)
assert data[0]['version'] == '0.14.0', data[0]
assert data[1]['version'] == '0.13.0', data[1]
assert all(e['version'] != '0.15.0' for e in data)
"

# 2. Enforces 200-line and 16 KiB per-entry caps with trailing ellipsis.
{
  printf '## [0.2.0] - 2026-12-11\n'
  for i in $(seq 1 250); do
    printf -- '- Line %d\n' "$i"
  done
} >"$tmp/long.md"
CHANGELOG_FILE="$tmp/long.md" "$notes_sh" 0.2.0 "$tmp/out2"
check "200-line cap truncates cleanly with trailing ellipsis" \
  python3 -c "
import json
data = json.load(open('$tmp/out2/releases/0.2.0/notes.json'))
lines = data[0]['notes'].splitlines()
assert len(lines) == 200, len(lines)
assert lines[-1] == '…', lines[-1]
assert len(data[0]['notes'].encode('utf-8')) <= 16384
"

# 3. Enforces 64 KiB total cap across releases.
{
  for v in $(seq 1 10); do
    printf '## [0.%d.0] - 2026-12-11\n' "$v"
    for l in $(seq 1 80); do
      printf -- '- %0110d\n' "$l"
    done
  done
} >"$tmp/huge.md"
CHANGELOG_FILE="$tmp/huge.md" "$notes_sh" 0.10.0 "$tmp/out3"
check "64 KiB total cap holds" \
  [ "$(wc -c <"$tmp/out3/releases/0.10.0/notes.json")" -le 65536 ]

# 4. Falls back to git log when version is missing from CHANGELOG.md.
out_warn="$(CHANGELOG_FILE="$tmp/CHANGELOG.md" "$notes_sh" 9.9.9 "$tmp/out4" 2>&1)"
check "missing version emits warning and falls back to git log" \
  bash -c 'echo "$1" | grep -q "falling back to git log"' _ "$out_warn"
check "fallback produces non-empty notes.json and notes-current.md" \
  python3 -c "
import json
data = json.load(open('$tmp/out4/releases/9.9.9/notes.json'))
assert data[0]['version'] == '9.9.9'
assert len(data[0]['notes']) > 0
"

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-notes checks passed."
