#!/usr/bin/env bash
# Uploads a release folder (made by scripts/release-linux.sh, release-macos.sh and
# release-windows.sh, and signed by release-sign.sh) to the download bucket `zerohead-downloads`.
# Only `.github/workflows/release.yml` runs it, with the bucket's keys.
#
#   scripts/release-upload.sh <release folder> <version> [<platform>...]
#
# The platforms are linux-x86_64, macos-aarch64 and windows-x86_64; with none named, all three
# must be in the folder. Needs R2_ACCOUNT_ID, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY and `aws`.
#
#   releases/<version>/zerohead-<version>-<platform>.tar.gz(.sha256, .signed)   never replaced
#                      (.zip instead of .tar.gz for windows-x86_64)
#   latest/<platform>                                                          written last
#
# Its rules:
#   - Every platform is checked before anything is uploaded: a folder missing one, or with no
#     signed statement for one, or one that names another platform, version or checksum, uploads
#     nothing at all. A release is all its platforms or none.
#   - A published file is never replaced.
#   - latest/<platform> is never moved back: when any platform's names a later version, nothing is
#     uploaded.
#   - For each platform the checksum goes up first, then the signed statement (scripts/release-sign.sh,
#     plan/10 §3), then the archive; every latest/<platform> is written only after every platform's
#     files are up, so the install commands never name a file that is not there, and never one
#     platform's new release while another's is missing.
#   - A version whose archive is in the bucket keeps what is published: a release made before
#     signing existed gets no .signed file now.
#   - A question the bucket did not answer is an error. It is never read as "not there".
#   - Run again for a version that is fully published, it uploads nothing and succeeds; for one
#     whose upload stopped halfway, it uploads what is missing, platform by platform, and writes
#     latest/ from the published checksums.
#
# It prints sha256_<platform, with _ for ->=<checksum of the published archive> for each platform,
# and appends those lines to $GITHUB_OUTPUT when set.
set -euo pipefail

dist="${1:?usage: scripts/release-upload.sh <release folder> <version> [<platform>...]}"
version="${2:?usage: scripts/release-upload.sh <release folder> <version> [<platform>...]}"
shift 2
platforms=("$@")
[ ${#platforms[@]} -gt 0 ] || platforms=(linux-x86_64 macos-aarch64 windows-x86_64)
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

# The folder, every platform, before anything is asked of the bucket.
declare -A file sum type
for p in "${platforms[@]}"; do
  case "$p" in
    linux-x86_64 | macos-aarch64) ext=tar.gz type[$p]=application/gzip ;;
    windows-x86_64) ext=zip type[$p]=application/zip ;;
    *) fail "zerohead has no release for '$p'; nothing uploaded" ;;
  esac
  latest_file="$dist/latest/$p"
  [ -f "$latest_file" ] || fail "$dist has no latest/$p; nothing uploaded"
  [ "$(sed -n 's/^version=//p' "$latest_file")" = "$version" ] || fail "the $p build in $dist is not version $version"
  file[$p]="$(sed -n 's/^file=//p' "$latest_file")"
  sum[$p]="$(sed -n 's/^sha256=//p' "$latest_file")"
  [ "${file[$p]}" = "zerohead-$version-$p.$ext" ] || fail "latest/$p in $dist names '${file[$p]}', not the archive of $version"
  archive="$dist/releases/$version/${file[$p]}"
  [ -f "$archive" ] && [ -f "$archive.sha256" ] || fail "$dist has no $p archive with its checksum for $version"
  [ -f "$archive.signed" ] || fail "$dist has no signed statement for $p $version (scripts/release-sign.sh); nothing uploaded"
  [ "$(sed -n 's/^platform=//p' "$archive.signed")" = "$p" ] && [ "$(sed -n 's/^version=//p' "$archive.signed")" = "$version" ] &&
    [ "$(sed -n 's/^file=//p' "$archive.signed")" = "${file[$p]}" ] && [ "$(sed -n 's/^sha256=//p' "$archive.signed")" = "${sum[$p]}" ] ||
    fail "the signed statement in $dist does not name $p, ${file[$p]} and checksum ${sum[$p]}; nothing uploaded"
done

notes_file="$dist/releases/$version/notes.json"
notes_signed="$dist/releases/$version/notes.json.signed"
has_notes=0
if [ -f "$notes_file" ] || [ -f "$notes_signed" ]; then
  [ -f "$notes_file" ] || fail "$dist has notes.json.signed without notes.json; nothing uploaded"
  [ -f "$notes_signed" ] || fail "$dist has notes.json without notes.json.signed (scripts/release-sign.sh); nothing uploaded"
  [ "$(wc -c <"$notes_file")" -le 65536 ] || fail "$notes_file exceeds 64 KiB; nothing uploaded"
  notes_sum="$(sha256sum "$notes_file" | cut -d' ' -f1)"
  [ "$(sed -n '1p' "$notes_signed")" = "zerohead release notes" ] &&
    [ "$(sed -n 's/^version=//p' "$notes_signed")" = "$version" ] &&
    [ "$(sed -n 's/^file=//p' "$notes_signed")" = "notes.json" ] &&
    [ "$(sed -n 's/^sha256=//p' "$notes_signed")" = "$notes_sum" ] ||
    fail "the signed notes statement in $dist does not name version $version and checksum $notes_sum; nothing uploaded"
  has_notes=1
fi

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
later() { # whether version $1 is later than version $2
  [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1)" = "$1" ]
}
immutable() { # immutable <local file> <key> <content type>
  s3 cp "$1" "s3://$bucket/$2" --cache-control "public, max-age=31536000, immutable" --content-type "$3"
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
wait_all() {
  local pid failed=0
  for pid in "$@"; do
    wait "$pid" || failed=1
  done
  [ "$failed" -eq 0 ] || exit 1
}

# What each install command reads today. None yet means this is that platform's first release.
# Any platform already past this version stops the whole release.
pids=()
for p in "${platforms[@]}"; do
  (
    cur=""
    if there "latest/$p"; then
      cur="$(s3 cp "s3://$bucket/latest/$p" - | sed -n 's/^version=//p')"
      [ -n "$cur" ] || fail "latest/$p in the bucket names no version"
    fi
    if [ -n "$cur" ] && later "$cur" "$version"; then
      fail "latest/$p names $cur, later than $version; nothing uploaded"
    fi
    printf '%s' "$cur" >"$work/current-$p"
  ) &
  pids+=("$!")
done
wait_all "${pids[@]}"
declare -A current
for p in "${platforms[@]}"; do
  current[$p]="$(cat "$work/current-$p")"
done

# Each platform's files: the checksum first, then the signed statement, then the archive, uploaded
# in parallel across platforms (and notes alongside them). A platform whose archive is up already
# keeps what is published, and its published checksum is the one latest/ will name.
pids=()
for p in "${platforms[@]}"; do
  (
    key="releases/$version/${file[$p]}"
    archive="$dist/$key"
    if there "$key"; then
      was="$(s3 cp "s3://$bucket/$key.sha256" - | cut -d' ' -f1)"
      case "$was" in
        "" | *[!0-9a-f]*) fail "$key in the bucket has no readable checksum" ;;
      esac
      printf '%s' "$was" >"$work/published-$p"
      echo "$key was uploaded before; it is kept."
      exit 0
    fi
    immutable "$archive.sha256" "$key.sha256" "text/plain; charset=utf-8"
    immutable "$archive.signed" "$key.signed" "text/plain; charset=utf-8"
    immutable "$archive" "$key" "${type[$p]}"
    printf '%s' "${sum[$p]}" >"$work/published-$p"
  ) &
  pids+=("$!")
done

if [ "$has_notes" -eq 1 ]; then
  (
    notes_key="releases/$version/notes.json"
    notes_signed_key="$notes_key.signed"
    if there "$notes_key"; then
      echo "$notes_key was uploaded before; it is kept."
    else
      immutable "$notes_signed" "$notes_signed_key" "text/plain; charset=utf-8"
      immutable "$notes_file" "$notes_key" "application/json; charset=utf-8"
    fi
  ) &
  pids+=("$!")
fi
wait_all "${pids[@]}"

declare -A published
for p in "${platforms[@]}"; do
  published[$p]="$(cat "$work/published-$p")"
done

# Then latest/, for every platform, from what is published.
pids=()
for p in "${platforms[@]}"; do
  if [ "${current[$p]}" = "$version" ]; then
    echo "latest/$p names $version already."
  else
    (
      printf 'version=%s\nfile=%s\nsha256=%s\n' "$version" "${file[$p]}" "${published[$p]}" >"$work/latest-$p"
      s3 cp "$work/latest-$p" "s3://$bucket/latest/$p" \
        --cache-control "public, max-age=300" --content-type "text/plain; charset=utf-8"
    ) &
    pids+=("$!")
  fi
done
[ ${#pids[@]} -eq 0 ] || wait_all "${pids[@]}"
for p in "${platforms[@]}"; do
  printf 'sha256_%s=%s\n' "${p//-/_}" "${published[$p]}" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
done
