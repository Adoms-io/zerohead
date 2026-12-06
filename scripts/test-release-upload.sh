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

# A release folder for a version, as scripts/release-linux.sh lays it out. $2 marks the contents.
build() {
  local v="$1" d="$tmp/dist-$1${2:+-$2}" name="zerohead-$1-linux-x86_64.tar.gz" sum
  mkdir -p "$d/releases/$v" "$d/latest"
  echo "archive of $v ${2:-}" >"$d/releases/$v/$name"
  sum="$(sha256sum "$d/releases/$v/$name" | cut -d' ' -f1)"
  echo "$sum  $name" >"$d/releases/$v/$name.sha256"
  printf 'version=%s\nfile=%s\nsha256=%s\n' "$v" "$name" "$sum" >"$d/latest/linux-x86_64"
  # A stand-in for what scripts/release-sign.sh writes: the upload only reads its version and checksum.
  printf 'zerohead release\nkey=0123456789abcdef\nplatform=linux-x86_64\nversion=%s\nfile=%s\nsha256=%s\nsignature=%s\n' \
    "$v" "$name" "$sum" "${2:-first}" >"$d/releases/$v/$name.signed"
  echo "$d"
}
run() { # run <release folder> <version>; sets out and rc
  : >"$tmp/writes"
  out="$(PATH="$tmp/bin:$PATH" BUCKET_DIR="$bucket" R2_ACCOUNT_ID=test AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test \
    GITHUB_OUTPUT="$tmp/out" AWS_FAIL="${AWS_FAIL:-}" "$upload" "$1" "$2" 2>&1)"
  rc=$?
}
check() { # check <name> <command...>
  local name="$1"
  shift
  if "$@"; then echo "PASS $name"; else echo "FAIL $name"; echo "$out" | sed 's/^/  | /'; failures=$((failures + 1)); fi
}
latest() { sed -n 's/^version=//p' "$bucket/latest/linux-x86_64" 2>/dev/null; }
wrote() { grep -c . "$tmp/writes"; }
archive() { echo "$bucket/releases/$1/zerohead-$1-linux-x86_64.tar.gz"; }

one="$(build 0.1.0)"
run "$one" 0.1.0
check "a first release uploads the checksum, the signed statement, the archive and latest, in that order" \
  [ "$rc" = 0 -a "$(sed 's|.*/||' "$tmp/writes" | tr '\n' ' ')" = "zerohead-0.1.0-linux-x86_64.tar.gz.sha256 zerohead-0.1.0-linux-x86_64.tar.gz.signed zerohead-0.1.0-linux-x86_64.tar.gz linux-x86_64 " ]
check "and says the checksum" grep -q "^sha256=$(sed -n 's/^sha256=//p' "$one/latest/linux-x86_64")$" "$tmp/out"

run "$(build 0.1.0 rebuilt)" 0.1.0
check "the same version again uploads nothing and succeeds" [ "$rc" = 0 -a "$(wrote)" = 0 ]
check "and the published archive is the first one" grep -q '^archive of 0.1.0 $' "$(archive 0.1.0)"
check "and so is the published signed statement" grep -q '^signature=first$' "$(archive 0.1.0).signed"

two="$(build 0.1.1)"
run "$two" 0.1.1
check "the next version is uploaded and becomes latest" [ "$rc" = 0 -a "$(latest)" = 0.1.1 -a -f "$(archive 0.1.1)" ]

run "$(build 0.1.0 old)" 0.1.0
check "an older version never moves latest back" [ "$rc" = 1 -a "$(latest)" = 0.1.1 -a "$(wrote)" = 0 ]

# A version whose upload stopped after the archive: 0.1.2 is in the bucket, latest still says 0.1.1.
# It was published before releases were signed, so it has no .signed file.
three="$(build 0.1.2)"
mkdir -p "$bucket/releases/0.1.2"
cp "$three/releases/0.1.2/"*.tar.gz "$three/releases/0.1.2/"*.sha256 "$bucket/releases/0.1.2/"
run "$(build 0.1.2 rebuilt)" 0.1.2
check "an interrupted upload is finished from the published checksum" \
  [ "$rc" = 0 -a "$(latest)" = 0.1.2 -a "$(wrote)" = 1 -a "$(sed -n 's/^sha256=//p' "$bucket/latest/linux-x86_64")" = "$(sed -n 's/^sha256=//p' "$three/latest/linux-x86_64")" ]
check "a version published without a signed statement gets none now" [ ! -e "$(archive 0.1.2).signed" ]

# Only the checksum and the statement went up before a stop: the archive is not there, so the
# upload is made whole.
four="$(build 0.1.3)"
mkdir -p "$bucket/releases/0.1.3"
echo "half" >"$bucket/releases/0.1.3/zerohead-0.1.3-linux-x86_64.tar.gz.sha256"
echo "half" >"$bucket/releases/0.1.3/zerohead-0.1.3-linux-x86_64.tar.gz.signed"
run "$four" 0.1.3
check "a version with only its checksum and statement in the bucket is uploaded whole" \
  [ "$rc" = 0 -a "$(latest)" = 0.1.3 -a -f "$(archive 0.1.3)" -a "$(cut -d' ' -f1 "$(archive 0.1.3).sha256")" = "$(sed -n 's/^sha256=//p' "$four/latest/linux-x86_64")" ]
check "and its statement is the real one" grep -q '^signature=first$' "$(archive 0.1.3).signed"

five="$(build 0.1.4)"
AWS_FAIL=1 run "$five" 0.1.4
check "a question the bucket does not answer uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.4)" ]

run "$five" 0.1.5
check "a release folder of another version is refused" [ "$rc" = 1 -a "$(wrote)" = 0 ]

unsigned="$(build 0.1.4 unsigned)"
rm "$unsigned/releases/0.1.4/zerohead-0.1.4-linux-x86_64.tar.gz.signed"
run "$unsigned" 0.1.4
check "a release folder with no signed statement uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.4)" ]

wrongsigned="$(build 0.1.4 wrong)"
sed -i 's/^sha256=.*/sha256=0000/' "$wrongsigned/releases/0.1.4/zerohead-0.1.4-linux-x86_64.tar.gz.signed"
run "$wrongsigned" 0.1.4
check "a signed statement that names another checksum uploads nothing" [ "$rc" = 1 -a "$(wrote)" = 0 -a ! -e "$(archive 0.1.4)" ]

out="$(PATH="$tmp/bin:$PATH" BUCKET_DIR="$bucket" "$upload" "$five" 0.1.4 2>&1)"
rc=$?
check "without the keys nothing is uploaded" [ "$rc" = 1 -a ! -e "$(archive 0.1.4)" ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-upload checks passed."
