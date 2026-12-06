#!/usr/bin/env bash
# Uploads a release folder (made by scripts/release-linux.sh) to the download bucket
# `zerohead-downloads`. Only `.github/workflows/release.yml` runs it, with the bucket's keys.
#
#   scripts/release-upload.sh <release folder> <version>
#
# Needs R2_ACCOUNT_ID, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY and the `aws` command.
#
#   releases/<version>/zerohead-<version>-linux-x86_64.tar.gz(.sha256, .signed)   never replaced
#   latest/linux-x86_64                                                           written last
#
# Its rules:
#   - A published file is never replaced.
#   - latest/linux-x86_64 is never moved back: when it names a later version, nothing is uploaded.
#   - The checksum goes up first, then the signed statement (scripts/release-sign.sh, plan/10 §3),
#     then the archive, so an archive in the bucket always has its checksum and, from the first
#     signed release on, its statement.
#   - A folder with no signed statement, or one that names another version or checksum, uploads
#     nothing.
#   - A version whose archive is in the bucket keeps what is published: a release made before
#     signing existed gets no .signed file now.
#   - A question the bucket did not answer is an error. It is never read as "not there".
#   - Run again for a version that is fully published, it uploads nothing and succeeds; for one
#     whose upload stopped before latest/, it writes latest/ from the published checksum.
#
# It prints sha256=<checksum of the published archive>, and appends it to $GITHUB_OUTPUT when set.
set -euo pipefail

dist="${1:?usage: scripts/release-upload.sh <release folder> <version>}"
version="${2:?usage: scripts/release-upload.sh <release folder> <version>}"
if [ -z "${R2_ACCOUNT_ID:-}" ] || [ -z "${AWS_ACCESS_KEY_ID:-}" ] || [ -z "${AWS_SECRET_ACCESS_KEY:-}" ]; then
  echo "::error::the R2 secrets are not set (see the top of .github/workflows/release.yml)" >&2
  exit 1
fi
export AWS_DEFAULT_REGION="${AWS_DEFAULT_REGION:-auto}"
# R2 does not need the checksums newer AWS CLIs add to every request.
export AWS_REQUEST_CHECKSUM_CALCULATION=when_required AWS_RESPONSE_CHECKSUM_VALIDATION=when_required

endpoint="https://$R2_ACCOUNT_ID.r2.cloudflarestorage.com"
bucket=zerohead-downloads
fail() {
  echo "::error::$1" >&2
  exit 1
}

latest_file="$dist/latest/linux-x86_64"
[ -f "$latest_file" ] || fail "$dist has no latest/linux-x86_64"
[ "$(sed -n 's/^version=//p' "$latest_file")" = "$version" ] || fail "the build in $dist is not version $version"
file="$(sed -n 's/^file=//p' "$latest_file")"
sum="$(sed -n 's/^sha256=//p' "$latest_file")"
archive="$dist/releases/$version/$file"
[ -n "$file" ] && [ -f "$archive" ] && [ -f "$archive.sha256" ] || fail "$dist has no archive with its checksum for $version"
[ -f "$archive.signed" ] || fail "$dist has no signed statement for $version (scripts/release-sign.sh); nothing uploaded"
[ "$(sed -n 's/^version=//p' "$archive.signed")" = "$version" ] && [ "$(sed -n 's/^file=//p' "$archive.signed")" = "$file" ] &&
  [ "$(sed -n 's/^sha256=//p' "$archive.signed")" = "$sum" ] || fail "the signed statement in $dist does not name $file with checksum $sum; nothing uploaded"

s3() { aws s3 --endpoint-url "$endpoint" "$@"; }
# Whether an object is in the bucket: 0 when it is, 1 when it is not. Any other answer ends the
# upload, so that a failed question never looks like "not there".
there() {
  local out
  if out="$(aws s3api head-object --endpoint-url "$endpoint" --bucket "$bucket" --key "$1" 2>&1)"; then
    return 0
  fi
  case "$out" in
    *"(404)"* | *"Not Found"* | *NoSuchKey*) return 1 ;;
  esac
  fail "could not ask the bucket about $1: $out"
}
published() {
  printf 'sha256=%s\n' "$1" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
}
later() { # whether version $1 is later than version $2
  [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1)" = "$1" ]
}
put_latest() {
  s3 cp "$1" "s3://$bucket/latest/linux-x86_64" \
    --cache-control "public, max-age=300" --content-type "text/plain; charset=utf-8"
}

# What the install command reads today. None yet means this is the first release.
current=""
if there latest/linux-x86_64; then
  current="$(s3 cp "s3://$bucket/latest/linux-x86_64" - | sed -n 's/^version=//p')"
  [ -n "$current" ] || fail "latest/linux-x86_64 in the bucket names no version"
fi
if [ -n "$current" ] && later "$current" "$version"; then
  fail "latest/linux-x86_64 names $current, later than $version; nothing uploaded"
fi

if there "releases/$version/$file"; then
  # Published before, in full or up to latest/. Never replace it.
  was="$(s3 cp "s3://$bucket/releases/$version/$file.sha256" - | cut -d' ' -f1)"
  case "$was" in
    "" | *[!0-9a-f]*) fail "releases/$version in the bucket has no readable checksum" ;;
  esac
  if [ "$current" = "$version" ]; then
    echo "$version is published already. Nothing uploaded."
  else
    printf 'version=%s\nfile=%s\nsha256=%s\n' "$version" "$file" "$was" >"$dist/latest-from-bucket"
    put_latest "$dist/latest-from-bucket"
    echo "releases/$version was uploaded before; latest/linux-x86_64 now names it."
  fi
  published "$was"
  exit 0
fi

# The checksum first, then the signed statement, then the archive, then latest/: nothing ever names
# a file that is not there.
s3 cp "$archive.sha256" "s3://$bucket/releases/$version/$file.sha256" \
  --cache-control "public, max-age=31536000, immutable" --content-type "text/plain; charset=utf-8"
s3 cp "$archive.signed" "s3://$bucket/releases/$version/$file.signed" \
  --cache-control "public, max-age=31536000, immutable" --content-type "text/plain; charset=utf-8"
s3 cp "$archive" "s3://$bucket/releases/$version/$file" \
  --cache-control "public, max-age=31536000, immutable" --content-type "application/gzip"
put_latest "$latest_file"
published "$sum"
