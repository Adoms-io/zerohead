#!/bin/sh
# Signs a release folder (made by scripts/release-linux.sh). Only `.github/workflows/release.yml`
# runs it, in the `sign` job, which is the one job that holds the signing key (plan/10 §3).
#
#   scripts/release-sign.sh <release folder>
#
# Needs the environment variable RELEASE_SIGNING_KEY (an Ed25519 private key in PEM) and OpenSSL 3.
# It reads <folder>/latest/linux-x86_64 and writes
#
#   releases/<version>/zerohead-<version>-linux-x86_64.tar.gz.signed
#
# in this form (plan/05 §2, "Release and install"):
#
#   zerohead release
#   key=<first 16 lowercase hex characters of the SHA-256 of the raw 32-byte public key>
#   platform=linux-x86_64
#   version=<version>
#   file=zerohead-<version>-linux-x86_64.tar.gz
#   sha256=<the archive's SHA-256>
#   signature=<standard base64, with padding, of the 64-byte Ed25519 signature>
#
# What is signed is the statement from its first byte up to and including the newline that ends the
# sha256= line (UTF-8, \n line ends, no trailing spaces).
#
# It fails closed: with no key, an empty key, a key that is not Ed25519, or a folder whose
# latest/ disagrees with its archive, it says why, exits non-zero and writes no .signed file. The
# key is written to a private temporary file that is removed however the script ends.
set -eu

fail() {
  echo "::error::$1" >&2
  exit 1
}

dist="${1:?usage: scripts/release-sign.sh <release folder>}"
[ -n "${RELEASE_SIGNING_KEY:-}" ] || fail "RELEASE_SIGNING_KEY is not set or is empty; nothing was signed"

# Everything this script writes is for its own user only: the key file above all.
umask 077
work="$(mktemp -d)"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

# The folder first: every field is checked against latest/ and the archive.
latest="$dist/latest/linux-x86_64"
[ -f "$latest" ] || fail "$dist has no latest/linux-x86_64"
version="$(sed -n 's/^version=//p' "$latest")"
file="$(sed -n 's/^file=//p' "$latest")"
sum="$(sed -n 's/^sha256=//p' "$latest")"
case "$version" in
  "" | *[!0-9.]* | .* | *. | *..*) fail "the version in latest/linux-x86_64 is not three numbers: '$version'" ;;
esac
[ "$(printf '%s' "$version" | tr -cd . | wc -c)" -eq 2 ] || fail "the version in latest/linux-x86_64 is not three numbers: '$version'"
[ "$file" = "zerohead-$version-linux-x86_64.tar.gz" ] || fail "latest/linux-x86_64 names '$file', not the archive of $version"
case "$sum" in
  *[!0-9a-f]*) fail "the checksum in latest/linux-x86_64 is not 64 lowercase hex characters" ;;
esac
[ "${#sum}" -eq 64 ] || fail "the checksum in latest/linux-x86_64 is not 64 lowercase hex characters"
archive="$dist/releases/$version/$file"
[ -f "$archive" ] || fail "$archive is missing"
[ "$(sha256sum "$archive" | cut -d' ' -f1)" = "$sum" ] || fail "the archive's checksum is not the one latest/linux-x86_64 names"
[ "$(cut -d' ' -f1 "$archive.sha256" 2>/dev/null)" = "$sum" ] || fail "$file.sha256 is missing or is not the checksum latest/linux-x86_64 names"

# The key. Ed25519 only: its public half in DER is a fixed 12-byte prefix and 32 bytes.
printf '%s\n' "$RELEASE_SIGNING_KEY" >"$work/key.pem"
openssl pkey -in "$work/key.pem" -pubout -outform DER >"$work/pub.der" 2>/dev/null || fail "RELEASE_SIGNING_KEY is not a private key; nothing was signed"
[ "$(wc -c <"$work/pub.der")" -eq 44 ] && [ "$(head -c 12 "$work/pub.der" | od -An -v -tx1 | tr -d ' \n')" = 302a300506032b6570032100 ] ||
  fail "RELEASE_SIGNING_KEY is not an Ed25519 key; nothing was signed"
tail -c 32 "$work/pub.der" >"$work/pub.raw"
key="$(sha256sum "$work/pub.raw" | cut -c1-16)"
openssl pkey -in "$work/key.pem" -pubout -out "$work/pub.pem" 2>/dev/null

printf 'zerohead release\nkey=%s\nplatform=linux-x86_64\nversion=%s\nfile=%s\nsha256=%s\n' "$key" "$version" "$file" "$sum" >"$work/statement"
openssl pkeyutl -sign -rawin -inkey "$work/key.pem" -in "$work/statement" -out "$work/signature" 2>/dev/null || fail "signing failed; nothing was signed"
# What was just made must verify against the public key, or it is not published.
openssl pkeyutl -verify -rawin -pubin -inkey "$work/pub.pem" -in "$work/statement" -sigfile "$work/signature" >/dev/null 2>&1 ||
  fail "the signature does not verify; nothing was signed"

{
  cat "$work/statement"
  printf 'signature=%s\n' "$(openssl base64 -A -in "$work/signature")"
} >"$work/signed"
mv "$work/signed" "$archive.signed"
echo "Signed $file with key $key: $archive.signed"
