#!/usr/bin/env bash
# Tests scripts/release-upload.sh with a stand-in `aws` command that keeps the "bucket" in a
# folder. It contacts nothing and needs no keys.
#
#   scripts/test-release-upload.sh
set -uo pipefail

upload="$(cd "$(dirname "$0")" && pwd)/release-upload.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failures=0
bucket="$tmp/bucket"
mkdir -p "$bucket" "$tmp/bin"

# The stand-in: `aws s3api head-object … --key K` and `aws s3 … cp SRC DST`, where an
# s3://zerohead-downloads/ path is a file under $BUCKET_DIR. AWS_FAIL makes head-object answer
# with an error that is not "not found".
cat >"$tmp/bin/aws" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
local_path() { case "$1" in s3://zerohead-downloads/*) echo "$BUCKET_DIR/${1#s3://zerohead-downloads/}" ;; *) echo "$1" ;; esac; }
if [ "$1" = s3api ]; then
  key=""
  while [ $# -gt 0 ]; do [ "$1" = --key ] && key="$2"; shift; done
  if [ -n "${AWS_FAIL:-}" ]; then echo "An error occurred (503) when calling the HeadObject operation: Slow Down" >&2; exit 254; fi
  [ -f "$BUCKET_DIR/$key" ] && exit 0
  echo "An error occurred (404) when calling the HeadObject operation: Not Found" >&2
  exit 254
fi
[ "$1" = s3 ] || { echo "unexpected: $*" >&2; exit 2; }
shift
[ "$1" = --endpoint-url ] && shift 2
[ "$1" = cp ] || { echo "unexpected: $*" >&2; exit 2; }
src="$(local_path "$2")"; dst="$3"
if [ "$dst" = - ]; then cat "$src"; exit 0; fi
dst="$(local_path "$dst")"
mkdir -p "$(dirname "$dst")"
echo "$dst" >>"$BUCKET_DIR/../writes"
cp "$src" "$dst"
EOF
chmod +x "$tmp/bin/aws"

all=(linux-x86_64 macos-aarch64 windows-x86_64)
ext() { case "$1" in windows-*) echo zip ;; *) echo tar.gz ;; esac; }
name() { echo "zerohead-$1-$2.$(ext "$2")"; } # name <version> <platform>

# build <version> [<mark>] [<platform>...]: a release folder as the release scripts lay it out,
# with all three platforms unless some are named. <mark> marks the contents.
build() {
  local v="$1" mark="${2:-}" d p n sum
  shift
  [ $# -gt 0 ] && shift
  [ $# -gt 0 ] || set -- "${all[@]}"
  d="$tmp/dist-$v${mark:+-$mark}"
  mkdir -p "$d/releases/$v" "$d/latest"
  for p in "$@"; do
    n="$(name "$v" "$p")"
    echo "archive of $v $p $mark" >"$d/releases/$v/$n"
    sum="$(sha256sum "$d/releases/$v/$n" | cut -d' ' -f1)"
    echo "$sum  $n" >"$d/releases/$v/$n.sha256"
    printf 'version=%s\nfile=%s\nsha256=%s\n' "$v" "$n" "$sum" >"$d/latest/$p"
    # A stand-in for what scripts/release-sign.sh writes: the upload only reads its fields.
    printf 'zerohead release\nkey=0123456789abcdef\nplatform=%s\nversion=%s\nfile=%s\nsha256=%s\nsignature=%s\n' \
      "$p" "$v" "$n" "$sum" "${mark:-first}" >"$d/releases/$v/$n.signed"
  done
  echo "$d"
}
run() { # run <release folder> <version> [<platform>...]; sets out and rc
  : >"$tmp/writes"
  : >"$tmp/out"
  out="$(PATH="$tmp/bin:$PATH" BUCKET_DIR="$bucket" R2_ACCOUNT_ID=test AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test \
    GITHUB_OUTPUT="$tmp/out" AWS_FAIL="${AWS_FAIL:-}" "$upload" "$@" 2>&1)"
  rc=$?
}
check() { # check <name> <command...>
  local name="$1"
  shift
  if "$@"; then echo "PASS $name"; else echo "FAIL $name"; echo "$out" | sed 's/^/  | /'; failures=$((failures + 1)); fi
}
latest() { sed -n 's/^version=//p' "$bucket/latest/${1:-linux-x86_64}" 2>/dev/null; }
latests() { echo "$(latest linux-x86_64) $(latest macos-aarch64) $(latest windows-x86_64)"; }
wrote() { grep -c . "$tmp/writes"; }
archive() { echo "$bucket/releases/$1/$(name "$1" "${2:-linux-x86_64}")"; }
order() { sed "s|^$bucket/||" "$tmp/writes" | tr '\n' ' '; }
sum_of() { sed -n 's/^sha256=//p' "$1/latest/$2"; }

one="$(build 0.1.0)"
run "$one" 0.1.0
line_of() { grep -n "^$bucket/$1$" "$tmp/writes" | head -n 1 | cut -d: -f1; }
order_ok() {
  local p n l_sum l_sig l_arc l_lat min_lat=""
  [ "$(wrote)" -eq 12 ] || return 1
  for p in "${all[@]}"; do
    l_lat="$(line_of "latest/$p")"
    [ -n "$l_lat" ] || return 1
    if [ -z "$min_lat" ] || [ "$l_lat" -lt "$min_lat" ]; then min_lat="$l_lat"; fi
  done
  for p in "${all[@]}"; do
    n="$(name 0.1.0 "$p")"
    l_sum="$(line_of "releases/0.1.0/$n.sha256")"
    l_sig="$(line_of "releases/0.1.0/$n.signed")"
    l_arc="$(line_of "releases/0.1.0/$n")"
    [ -n "$l_sum" ] && [ -n "$l_sig" ] && [ -n "$l_arc" ] || return 1
    [ "$l_sum" -lt "$l_sig" ] && [ "$l_sig" -lt "$l_arc" ] && [ "$l_arc" -lt "$min_lat" ] || return 1
  done
}
check "a first release uploads each platform's checksum, statement and archive, then every latest/" \
  eval '[ "$rc" = 0 ] && order_ok'
check "the Windows archive is the .zip" [ -f "$(archive 0.1.0 windows-x86_64)" ]
for p in "${all[@]}"; do
  check "and says the checksum of $p" grep -q "^sha256_${p//-/_}=$(sum_of "$one" "$p")$" "$tmp/out"
done

run "$(build 0.1.0 rebuilt)" 0.1.0
check "the same version again uploads nothing and succeeds" [ "$rc" = 0 -a "$(wrote)" = 0 ]
check "and the published archive is the first one" grep -q '^archive of 0.1.0 linux-x86_64 $' "$(archive 0.1.0)"
check "and so is the published signed statement" grep -q '^signature=first$' "$(archive 0.1.0 windows-x86_64).signed"
check "and it still says the published checksums" grep -q "^sha256_windows_x86_64=$(sum_of "$one" windows-x86_64)$" "$tmp/out"

two="$(build 0.1.1)"
run "$two" 0.1.1
check "the next version is uploaded and becomes latest everywhere" [ "$rc" = 0 -a "$(latests)" = "0.1.1 0.1.1 0.1.1" -a -f "$(archive 0.1.1 macos-aarch64)" ]

run "$(build 0.1.0 old)" 0.1.0
check "an older version never moves latest back" [ "$rc" = 1 -a "$(latests)" = "0.1.1 0.1.1 0.1.1" -a "$(wrote)" = 0 ]

# A version whose upload stopped after the archive: 0.1.2 is in the bucket, latest still says 0.1.1.
# It was published before releases were signed, so it has no .signed file.
three="$(build 0.1.2 "" linux-x86_64)"
mkdir -p "$bucket/releases/0.1.2"
cp "$three/releases/0.1.2/"*.tar.gz "$three/releases/0.1.2/"*.sha256 "$bucket/releases/0.1.2/"
run "$(build 0.1.2 rebuilt linux-x86_64)" 0.1.2 linux-x86_64
check "an interrupted upload is finished from the published checksum" \
  [ "$rc" = 0 -a "$(latest)" = 0.1.2 -a "$(wrote)" = 1 -a "$(sed -n 's/^sha256=//p' "$bucket/latest/linux-x86_64")" = "$(sum_of "$three" linux-x86_64)" ]
check "a version published without a signed statement gets none now" [ ! -e "$(archive 0.1.2).signed" ]

# Only the checksum and the statement went up before a stop: the archive is not there, so the
# upload is made whole.
four="$(build 0.1.3)"
mkdir -p "$bucket/releases/0.1.3"
echo "half" >"$bucket/releases/0.1.3/$(name 0.1.3 linux-x86_64).sha256"
echo "half" >"$bucket/releases/0.1.3/$(name 0.1.3 linux-x86_64).signed"
run "$four" 0.1.3
check "a version with only its checksum and statement in the bucket is uploaded whole" \
  [ "$rc" = 0 -a "$(latest)" = 0.1.3 -a -f "$(archive 0.1.3)" -a "$(cut -d' ' -f1 "$(archive 0.1.3).sha256")" = "$(sum_of "$four" linux-x86_64)" ]
check "and its statement is the real one" grep -q '^signature=first$' "$(archive 0.1.3).signed"

# A release that stopped after Linux went up whole: the run again uploads macOS and Windows and
# then every latest/, and replaces nothing of Linux.
five="$(build 0.1.4)"
mkdir -p "$bucket/releases/0.1.4"
for f in "" .sha256 .signed; do cp "$five/releases/0.1.4/$(name 0.1.4 linux-x86_64)$f" "$bucket/releases/0.1.4/"; done
run "$(build 0.1.4 rebuilt)" 0.1.4
check "a release stopped after one platform is finished for the others" \
  [ "$rc" = 0 -a "$(latests)" = "0.1.4 0.1.4 0.1.4" -a -f "$(archive 0.1.4 macos-aarch64)" -a -f "$(archive 0.1.4 windows-x86_64)" ]
check "and the platform that was up is not replaced" [ "$(grep -c "$(name 0.1.4 linux-x86_64)" "$tmp/writes")" = 0 ]
check "and latest/ names the published Linux checksum" [ "$(sed -n 's/^sha256=//p' "$bucket/latest/linux-x86_64")" = "$(sum_of "$five" linux-x86_64)" ]

six="$(build 0.1.5)"
AWS_FAIL=1 run "$six" 0.1.5
check "a question the bucket does not answer uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]

run "$six" 0.1.6
check "a release folder of another version is refused" [ "$rc" = 1 -a "$(wrote)" = 0 ]

missing="$(build 0.1.5 missing linux-x86_64 macos-aarch64)"
run "$missing" 0.1.5
check "a release folder without one of the three platforms uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]
check "and says which" grep -q 'windows-x86_64' <<<"$out"

run "$(build 0.1.5 unknown linux-x86_64)" 0.1.5 linux-x86_64 linux-aarch64
check "a platform zerohead does not release is refused" [ "$rc" = 1 -a "$(wrote)" = 0 ]

unsigned="$(build 0.1.5 unsigned)"
rm "$unsigned/releases/0.1.5/$(name 0.1.5 windows-x86_64).signed"
run "$unsigned" 0.1.5
check "a release folder with one signed statement missing uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]

wrongsigned="$(build 0.1.5 wrong)"
sed -i 's/^sha256=.*/sha256=0000/' "$wrongsigned/releases/0.1.5/$(name 0.1.5 macos-aarch64).signed"
run "$wrongsigned" 0.1.5
check "a signed statement that names another checksum uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]

wrongplatform="$(build 0.1.5 platform)"
sed -i 's/^platform=.*/platform=linux-x86_64/' "$wrongplatform/releases/0.1.5/$(name 0.1.5 windows-x86_64).signed"
run "$wrongplatform" 0.1.5
check "a signed statement for another platform uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]

# One platform's latest/ is already later (a newer release for it alone): nothing of this release
# goes up, for any platform.
mkdir -p "$bucket/latest"
printf 'version=0.2.0\nfile=%s\nsha256=00\n' "$(name 0.2.0 macos-aarch64)" >"$bucket/latest/macos-aarch64"
run "$six" 0.1.5
check "a later latest/ on one platform uploads nothing for any" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.5)" ]
rm "$bucket/latest/macos-aarch64"

out="$(PATH="$tmp/bin:$PATH" BUCKET_DIR="$bucket" "$upload" "$six" 0.1.5 2>&1)"
rc=$?
check "without the keys nothing is uploaded" [ "$rc" = 1 -a ! -e "$(archive 0.1.5)" ]

# Release notes upload (`plan/37`).
with_notes="$(build 0.1.7)"
printf '[{"version":"0.1.7","date":"2026-12-11","notes":"### Added\\n- Notes."}]\n' >"$with_notes/releases/0.1.7/notes.json"
notes_sum="$(sha256sum "$with_notes/releases/0.1.7/notes.json" | cut -d' ' -f1)"
printf 'zerohead release notes\nkey=0123456789abcdef\nversion=0.1.7\nfile=notes.json\nsha256=%s\nsignature=notesig\n' \
  "$notes_sum" >"$with_notes/releases/0.1.7/notes.json.signed"
run "$with_notes" 0.1.7
check "a release with notes.json uploads notes.json.signed and notes.json before latest/" \
  [ "$rc" = 0 -a -f "$bucket/releases/0.1.7/notes.json" -a -f "$bucket/releases/0.1.7/notes.json.signed" ]
check "notes.json is uploaded before latest/" \
  [ "$(grep -n 'notes.json$' "$tmp/writes" | cut -d: -f1)" -lt "$(grep -n 'latest/linux-x86_64$' "$tmp/writes" | cut -d: -f1)" ]

run "$(build 0.1.7 rebuilt-notes)" 0.1.7
check "re-running 0.1.7 keeps the already-uploaded notes.json" \
  [ "$rc" = 0 -a "$(wrote)" = 0 ]

unsigned_notes="$(build 0.1.8)"
printf '[]\n' >"$unsigned_notes/releases/0.1.8/notes.json"
run "$unsigned_notes" 0.1.8
check "notes.json without notes.json.signed uploads nothing" \
  [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.8)" ]

bad_notes_sum="$(build 0.1.9)"
printf '[]\n' >"$bad_notes_sum/releases/0.1.9/notes.json"
printf 'zerohead release notes\nkey=0123456789abcdef\nversion=0.1.9\nfile=notes.json\nsha256=%s\nsignature=notesig\n' \
  "0000000000000000000000000000000000000000000000000000000000000000" >"$bad_notes_sum/releases/0.1.9/notes.json.signed"
run "$bad_notes_sum" 0.1.9
check "notes.json.signed with a mismatched sha256 uploads nothing" \
  [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.9)" ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-upload checks passed."
