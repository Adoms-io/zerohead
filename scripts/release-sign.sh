#!/bin/sh
# Signs a release folder (made by scripts/release-linux.sh, release-macos.sh and
# release-windows.sh). Only `.github/workflows/release.yml` runs it, in the `sign` job, which is
# the one job that holds the signing key (plan/10 §3).
#
#   scripts/release-sign.sh <release folder> [<platform>...]
#
# The platforms are linux-x86_64, macos-aarch64 and windows-x86_64; with none named, every one
# the folder's latest/ has (release.yml names all three, so a release lacking one signs nothing). Needs the environment variable RELEASE_SIGNING_KEY (an Ed25519 private key in PEM)
# and OpenSSL 3. For each platform it reads <folder>/latest/<platform> and writes
#
#   releases/<version>/zerohead-<version>-<platform>.<tar.gz, or zip on Windows>.signed
#
# in this form (plan/05 §2, "Release and install"):
#
#   zerohead release
#   key=<first 16 lowercase hex characters of the SHA-256 of the raw 32-byte public key>
#   platform=<platform>
#   version=<version>
#   file=zerohead-<version>-<platform>.tar.gz    (.zip for windows-x86_64)
#   sha256=<the archive's SHA-256>
#   signature=<standard base64, with padding, of the 64-byte Ed25519 signature>
#
# What is signed is the statement from its first byte up to and including the newline that ends the
# sha256= line (UTF-8, \n line ends, no trailing spaces).
#
# It fails closed, and for all platforms at once: with no key, an empty key, a key that is not
# Ed25519, a platform missing, platforms of different versions, or a folder whose latest/ disagrees
# with its archive, it says why, exits non-zero and writes no .signed file at all. The key is
# written to a private temporary file that is removed however the script ends.
set -eu

fail() {
  echo "::error::$1" >&2
  exit 1
}

[ -n "${1:-}" ] || fail "usage: scripts/release-sign.sh <release folder> [<platform>...]"
[ -n "${RELEASE_SIGNING_KEY:-}" ] || fail "RELEASE_SIGNING_KEY is not set or is empty; nothing was signed"

# Everything this script writes is for its own user only: the key file above all.
umask 077
work="$(mktemp -d)"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

dist="$1"
shift
if [ $# -eq 0 ]; then
  for f in "$dist"/latest/*; do
    [ -f "$f" ] && set -- "$@" "${f##*/}"
  done
  [ $# -gt 0 ] || fail "$dist has no latest/ file; nothing was signed"
fi

# The folder first, every platform before anything is signed: every field is checked against
# latest/ and the archive, and all platforms must be of one version.
release=""
for platform in "$@"; do
  case "$platform" in
    linux-x86_64 | macos-aarch64) ext=tar.gz ;;
    windows-x86_64) ext=zip ;;
    *) fail "zerohead has no release for '$platform'" ;;
  esac
  latest="$dist/latest/$platform"
  [ -f "$latest" ] || fail "$dist has no latest/$platform"
  version="$(sed -n 's/^version=//p' "$latest")"
  file="$(sed -n 's/^file=//p' "$latest")"
  sum="$(sed -n 's/^sha256=//p' "$latest")"
  case "$version" in
    "" | *[!0-9.]* | .* | *. | *..*) fail "the version in latest/$platform is not three numbers: '$version'" ;;
  esac
  [ "$(printf '%s' "$version" | tr -cd . | wc -c)" -eq 2 ] || fail "the version in latest/$platform is not three numbers: '$version'"
  [ -z "$release" ] || [ "$version" = "$release" ] || fail "latest/$platform is $version, but another platform is $release"
  release="$version"
  [ "$file" = "zerohead-$version-$platform.$ext" ] || fail "latest/$platform names '$file', not the archive of $version"
  case "$sum" in
    *[!0-9a-f]*) fail "the checksum in latest/$platform is not 64 lowercase hex characters" ;;
  esac
  [ "${#sum}" -eq 64 ] || fail "the checksum in latest/$platform is not 64 lowercase hex characters"
  archive="$dist/releases/$version/$file"
  [ -f "$archive" ] || fail "$archive is missing"
  [ "$(sha256sum "$archive" | cut -d' ' -f1)" = "$sum" ] || fail "the archive's checksum is not the one latest/$platform names"
  [ "$(cut -d' ' -f1 "$archive.sha256" 2>/dev/null)" = "$sum" ] || fail "$file.sha256 is missing or is not the checksum latest/$platform names"
done

notes="$dist/releases/$release/notes.json"
has_notes=0
if [ -f "$notes" ]; then
  [ "$(wc -c <"$notes")" -le 65536 ] || fail "$notes exceeds 64 KiB; nothing was signed"
  notes_sum="$(sha256sum "$notes" | cut -d' ' -f1)"
  case "$notes_sum" in
    *[!0-9a-f]*) fail "could not compute checksum for $notes" ;;
  esac
  [ "${#notes_sum}" -eq 64 ] || fail "could not compute checksum for $notes"
  has_notes=1
fi

# The key. Ed25519 only: its public half in DER is a fixed 12-byte prefix and 32 bytes.
printf '%s\n' "$RELEASE_SIGNING_KEY" >"$work/key.pem"
openssl pkey -in "$work/key.pem" -pubout -outform DER >"$work/pub.der" 2>/dev/null || fail "RELEASE_SIGNING_KEY is not a private key; nothing was signed"
[ "$(wc -c <"$work/pub.der")" -eq 44 ] && [ "$(head -c 12 "$work/pub.der" | od -An -v -tx1 | tr -d ' \n')" = 302a300506032b6570032100 ] ||
  fail "RELEASE_SIGNING_KEY is not an Ed25519 key; nothing was signed"
tail -c 32 "$work/pub.der" >"$work/pub.raw"
key="$(sha256sum "$work/pub.raw" | cut -c1-16)"
openssl pkey -in "$work/key.pem" -pubout -out "$work/pub.pem" 2>/dev/null

# Each statement is made and checked in the private folder; only when all of them are does any
# reach the release folder.
for platform in "$@"; do
  latest="$dist/latest/$platform"
  file="$(sed -n 's/^file=//p' "$latest")"
  sum="$(sed -n 's/^sha256=//p' "$latest")"
  printf 'zerohead release\nkey=%s\nplatform=%s\nversion=%s\nfile=%s\nsha256=%s\n' "$key" "$platform" "$release" "$file" "$sum" >"$work/statement"
  openssl pkeyutl -sign -rawin -inkey "$work/key.pem" -in "$work/statement" -out "$work/signature" 2>/dev/null || fail "signing failed; nothing was signed"
  # What was just made must verify against the public key, or it is not published.
  openssl pkeyutl -verify -rawin -pubin -inkey "$work/pub.pem" -in "$work/statement" -sigfile "$work/signature" >/dev/null 2>&1 ||
    fail "the signature does not verify; nothing was signed"
  {
    cat "$work/statement"
    printf 'signature=%s\n' "$(openssl base64 -A -in "$work/signature")"
  } >"$work/$platform.signed"
done
if [ "$has_notes" -eq 1 ]; then
  printf 'zerohead release notes\nkey=%s\nversion=%s\nfile=notes.json\nsha256=%s\n' "$key" "$release" "$notes_sum" >"$work/notes.statement"
  openssl pkeyutl -sign -rawin -inkey "$work/key.pem" -in "$work/notes.statement" -out "$work/notes.signature" 2>/dev/null || fail "signing notes failed; nothing was signed"
  openssl pkeyutl -verify -rawin -pubin -inkey "$work/pub.pem" -in "$work/notes.statement" -sigfile "$work/notes.signature" >/dev/null 2>&1 ||
    fail "the notes signature does not verify; nothing was signed"
  {
    cat "$work/notes.statement"
    printf 'signature=%s\n' "$(openssl base64 -A -in "$work/notes.signature")"
  } >"$work/notes.json.signed"
fi
for platform in "$@"; do
  file="$(sed -n 's/^file=//p' "$dist/latest/$platform")"
  mv "$work/$platform.signed" "$dist/releases/$release/$file.signed"
  echo "Signed $file with key $key: $dist/releases/$release/$file.signed"
done
if [ "$has_notes" -eq 1 ]; then
  mv "$work/notes.json.signed" "$dist/releases/$release/notes.json.signed"
  echo "Signed notes.json with key $key: $dist/releases/$release/notes.json.signed"
fi
