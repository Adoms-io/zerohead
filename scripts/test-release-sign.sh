#!/bin/sh
# Tests scripts/release-sign.sh. It makes an Ed25519 key with openssl when it runs (nothing is
# committed), signs a stand-in release folder, and checks the statement with openssl itself.
# It contacts nothing.
#
#   scripts/test-release-sign.sh
set -u

sign="$(cd "$(dirname "$0")" && pwd)/release-sign.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failures=0
mkdir "$tmp/tmpdir" "$tmp/keys"

openssl genpkey -algorithm ed25519 -out "$tmp/keys/ed.pem" 2>/dev/null
openssl pkey -in "$tmp/keys/ed.pem" -pubout -out "$tmp/keys/ed.pub" 2>/dev/null
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$tmp/keys/rsa.pem" 2>/dev/null
openssl pkey -in "$tmp/keys/ed.pem" -pubout -outform DER 2>/dev/null | tail -c 32 >"$tmp/keys/raw"
want_key="$(sha256sum "$tmp/keys/raw" | cut -c1-16)"

# A release folder as scripts/release-linux.sh lays it out. $2 names a variant of the contents.
build() {
  d="$tmp/dist-$1"
  mkdir -p "$d/releases/0.2.0" "$d/latest"
  name=zerohead-0.2.0-linux-x86_64.tar.gz
  echo "archive $1" >"$d/releases/0.2.0/$name"
  sum="$(sha256sum "$d/releases/0.2.0/$name" | cut -d' ' -f1)"
  echo "$sum  $name" >"$d/releases/0.2.0/$name.sha256"
  printf 'version=0.2.0\nfile=%s\nsha256=%s\n' "$name" "$sum" >"$d/latest/linux-x86_64"
  echo "$d"
}
signed() { echo "$1/releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz.signed"; }
run() { # run <folder> <key>; sets out and rc. TMPDIR is ours, so a left-behind key shows.
  out="$(TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$2" "$sign" "$1" 2>&1)"
  rc=$?
}
not() { ! "$@" >/dev/null 2>&1; }
check() { # check <name> <command...>
  name="$1"
  shift
  if "$@"; then echo "PASS $name"; else echo "FAIL $name"; echo "$out" | sed 's/^/  | /'; failures=$((failures + 1)); fi
}
refused() { [ "$rc" -ne 0 ] && [ ! -e "$(signed "$1")" ] && [ -z "$(ls -A "$tmp/tmpdir")" ]; }

ed="$(cat "$tmp/keys/ed.pem")"
d="$(build good)"
run "$d" "$ed"
s="$(signed "$d")"
check "a good release is signed" [ "$rc" = 0 -a -f "$s" ]
sum="$(sed -n 's/^sha256=//p' "$d/latest/linux-x86_64")"
printf 'zerohead release\nkey=%s\nplatform=linux-x86_64\nversion=0.2.0\nfile=zerohead-0.2.0-linux-x86_64.tar.gz\nsha256=%s\n' \
  "$want_key" "$sum" >"$tmp/want"
head -n 6 "$s" >"$tmp/got"
check "the statement is the exact lines, key= from the public key" cmp -s "$tmp/want" "$tmp/got"
check "seven lines, the last one signature=" [ "$(wc -l <"$s")" = 7 -a "$(sed -n 7p "$s" | cut -c1-10)" = "signature=" ]
check "no trailing space and no carriage return" [ "$(grep -c "$(printf '[ \t\r]$')" "$s")" = 0 ]
sed -n '7s/^signature=//p' "$s" | openssl base64 -d -A >"$tmp/sig"
check "the signature is 64 bytes of standard base64 with padding" [ "$(wc -c <"$tmp/sig")" = 64 -a -z "$(sed -n '7s/^signature=//p' "$s" | tr -d 'A-Za-z0-9+/=')" ]
check "openssl verifies it over the first six lines" \
  openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/keys/ed.pub" -in "$tmp/got" -sigfile "$tmp/sig" >/dev/null
sed 's/^version=0.2.0/version=0.1.0/' "$tmp/got" >"$tmp/changed"
check "a changed field no longer verifies" not openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/keys/ed.pub" -in "$tmp/changed" -sigfile "$tmp/sig"
check "no key file is left behind" [ -z "$(ls -A "$tmp/tmpdir")" ]

d="$(build nokey)"
run "$d" ""
check "an empty key writes nothing" refused "$d"
d="$(build unset)"
out="$(TMPDIR="$tmp/tmpdir" env -u RELEASE_SIGNING_KEY "$sign" "$d" 2>&1)"
rc=$?
check "an unset key writes nothing" refused "$d"
d="$(build rsa)"
run "$d" "$(cat "$tmp/keys/rsa.pem")"
check "an RSA key writes nothing" refused "$d"
d="$(build junk)"
run "$d" "not a key"
check "text that is not a key writes nothing" refused "$d"

d="$(build wrongfile)"
sed -i 's/^file=.*/file=zerohead-0.2.0-linux-aarch64.tar.gz/' "$d/latest/linux-x86_64"
run "$d" "$ed"
check "a file name that is not this version's archive writes nothing" refused "$d"
d="$(build wrongsum)"
sed -i 's/^sha256=.*/sha256=0000000000000000000000000000000000000000000000000000000000000000/' "$d/latest/linux-x86_64"
run "$d" "$ed"
check "a checksum that is not the archive's writes nothing" refused "$d"
d="$(build changed)"
echo more >>"$d/releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz"
run "$d" "$ed"
check "an archive that is not the one latest/ describes writes nothing" refused "$d"
d="$(build badversion)"
sed -i 's/^version=.*/version=0.2.0-rc1/' "$d/latest/linux-x86_64"
run "$d" "$ed"
check "a version that is not three numbers writes nothing" refused "$d"
d="$(build nolatest)"
rm "$d/latest/linux-x86_64"
run "$d" "$ed"
check "a folder with no latest/ writes nothing" refused "$d"

# The key file is readable by no one else while it exists: an openssl in front of the real one
# records the mode of the first file it is given with -in (the key).
mkdir -p "$tmp/wrap"
real_openssl="$(command -v openssl)"
cat >"$tmp/wrap/openssl" <<WRAP
#!/bin/sh
prev=
for a in "\$@"; do
  if [ "\$prev" = -in ] && [ ! -e "$tmp/keymode" ]; then stat -c %a "\$a" >"$tmp/keymode"; fi
  prev="\$a"
done
exec "$real_openssl" "\$@"
WRAP
chmod +x "$tmp/wrap/openssl"
d="$(build mode)"
out="$(PATH="$tmp/wrap:$PATH" TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$ed" "$sign" "$d" 2>&1)"
check "the key file is mode 600 while it exists" [ "$(cat "$tmp/keymode" 2>/dev/null)" = 600 ]

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-sign checks passed."
