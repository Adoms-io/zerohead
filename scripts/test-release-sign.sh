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

# The archive's extension: .zip on Windows, .tar.gz elsewhere.
ext() { case "$1" in windows-*) echo zip ;; *) echo tar.gz ;; esac; }
# add <folder> <platform> [version]: one platform's archive, checksum and latest/<platform>, as the
# release scripts lay them out (version 0.2.0 unless given).
add() {
  v="${3:-0.2.0}"
  n="zerohead-$v-$2.$(ext "$2")"
  mkdir -p "$1/releases/$v" "$1/latest"
  echo "archive $2 of $1" >"$1/releases/$v/$n"
  sum="$(sha256sum "$1/releases/$v/$n" | cut -d' ' -f1)"
  echo "$sum  $n" >"$1/releases/$v/$n.sha256"
  printf 'version=%s\nfile=%s\nsha256=%s\n' "$v" "$n" "$sum" >"$1/latest/$2"
}
# build <variant> [platform...]: a release folder with those platforms (linux-x86_64 when none).
build() {
  d="$tmp/dist-$1"
  shift
  [ $# -gt 0 ] || set -- linux-x86_64
  for p in "$@"; do add "$d" "$p"; done
  echo "$d"
}
signed() { p="${2:-linux-x86_64}"; echo "$1/releases/0.2.0/zerohead-0.2.0-$p.$(ext "$p").signed"; }
# run <folder> <key> [platform...]; sets out and rc. TMPDIR is ours, so a left-behind key shows.
# Linux alone unless platforms are named (the script's own default is all three).
run() {
  f="$1"
  k="$2"
  shift 2
  [ $# -gt 0 ] || set -- linux-x86_64
  out="$(TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$k" "$sign" "$f" "$@" 2>&1)"
  rc=$?
}
not() { ! "$@" >/dev/null 2>&1; }
check() { # check <name> <command...>
  name="$1"
  shift
  if "$@"; then echo "PASS $name"; else echo "FAIL $name"; echo "$out" | sed 's/^/  | /'; failures=$((failures + 1)); fi
}
refused() { [ "$rc" -ne 0 ] && [ -z "$(find "$1" -name '*.signed')" ] && [ -z "$(ls -A "$tmp/tmpdir")" ]; }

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
out="$(TMPDIR="$tmp/tmpdir" env -u RELEASE_SIGNING_KEY "$sign" "$d" linux-x86_64 2>&1)"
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

# Every platform of a release: one statement each, over its own archive, and all or none.
all="linux-x86_64 macos-aarch64 windows-x86_64"
d="$(build three $all)"
out="$(TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$ed" "$sign" "$d" 2>&1)"
rc=$?
check "with no platform named, every platform in latest/ is signed" \
  [ "$rc" = 0 -a -f "$(signed "$d" linux-x86_64)" -a -f "$(signed "$d" macos-aarch64)" -a -f "$(signed "$d" windows-x86_64)" ]
for p in $all; do
  s="$(signed "$d" "$p")"
  head -n 6 "$s" >"$tmp/stmt-$p"
  sed -n '7s/^signature=//p' "$s" | openssl base64 -d -A >"$tmp/sig-$p"
  check "$p: openssl verifies its statement" \
    openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/keys/ed.pub" -in "$tmp/stmt-$p" -sigfile "$tmp/sig-$p" >/dev/null
  printf 'zerohead release\nkey=%s\nplatform=%s\nversion=0.2.0\nfile=zerohead-0.2.0-%s.%s\nsha256=%s\n' "$want_key" "$p" "$p" "$(ext "$p")" \
    "$(sha256sum "$d/releases/0.2.0/zerohead-0.2.0-$p.$(ext "$p")" | cut -d' ' -f1)" >"$tmp/want-$p"
  check "$p: the statement names its platform, its archive and its checksum" cmp -s "$tmp/want-$p" "$tmp/stmt-$p"
done
check "no key file is left behind by three platforms" [ -z "$(ls -A "$tmp/tmpdir")" ]

d="$(build missing linux-x86_64 macos-aarch64)"
run "$d" "$ed" $all
check "a platform of the release missing from the folder writes nothing" refused "$d"
says() { printf '%s\n' "$out" | grep -q -- "$1"; }
check "and says which" says 'latest/windows-x86_64'

d="$(build onebad $all)"
echo more >>"$d/releases/0.2.0/zerohead-0.2.0-windows-x86_64.zip"
run "$d" "$ed" $all
check "one platform whose archive changed writes nothing for any" refused "$d"

d="$(build twoversions linux-x86_64 macos-aarch64)"
add "$d" windows-x86_64 0.2.1
run "$d" "$ed" $all
check "platforms of two versions write nothing" refused "$d"

d="$(build wrongext windows-x86_64)"
mv "$d/releases/0.2.0/zerohead-0.2.0-windows-x86_64.zip" "$d/releases/0.2.0/zerohead-0.2.0-windows-x86_64.tar.gz"
sed -i 's/\.zip$/.tar.gz/' "$d/latest/windows-x86_64" "$d/releases/0.2.0/zerohead-0.2.0-windows-x86_64.zip.sha256"
run "$d" "$ed" windows-x86_64
check "a Windows release that is not a .zip writes nothing" refused "$d"

d="$(build unknown linux-x86_64)"
add "$d" linux-aarch64
run "$d" "$ed" linux-x86_64 linux-aarch64
check "a platform the release does not have writes nothing" refused "$d"

# The folder alone, as scripts/test-update.sh and crates/update/tests/openssl.rs call it with a
# Linux release only.
d="$(build linuxonly linux-x86_64)"
out="$(TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$ed" "$sign" "$d" 2>&1)"
rc=$?
check "with no platform named, a Linux-only folder signs Linux" [ "$rc" = 0 -a -f "$(signed "$d" linux-x86_64)" ]
d="$(build empty linux-x86_64)"
rm "$d/latest/linux-x86_64"
out="$(TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$ed" "$sign" "$d" 2>&1)"
rc=$?
check "with no platform named and an empty latest/, nothing is written" refused "$d"

d="$(build some linux-x86_64 macos-aarch64)"
run "$d" "$ed" linux-x86_64 macos-aarch64
check "with platforms named, only those are needed" [ "$rc" = 0 -a -f "$(signed "$d" macos-aarch64)" -a -f "$(signed "$d" linux-x86_64)" ]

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
out="$(PATH="$tmp/wrap:$PATH" TMPDIR="$tmp/tmpdir" RELEASE_SIGNING_KEY="$ed" "$sign" "$d" linux-x86_64 2>&1)"
check "the key file is mode 600 while it exists" [ "$(cat "$tmp/keymode" 2>/dev/null)" = 600 ]

# Release notes signing (`plan/37`).
d="$(build notes)"
printf '[{"version":"0.2.0","date":"2026-12-11","notes":"### Added\\n- Notes."}]\n' >"$d/releases/0.2.0/notes.json"
run "$d" "$ed"
ns="$d/releases/0.2.0/notes.json.signed"
check "notes.json.signed is written alongside archive .signed when notes.json exists" [ "$rc" = 0 -a -f "$ns" ]
notes_sum="$(sha256sum "$d/releases/0.2.0/notes.json" | cut -d' ' -f1)"
printf 'zerohead release notes\nkey=%s\nversion=0.2.0\nfile=notes.json\nsha256=%s\n' \
  "$want_key" "$notes_sum" >"$tmp/want-notes"
head -n 5 "$ns" >"$tmp/got-notes"
check "the notes statement has the exact 5 header lines" cmp -s "$tmp/want-notes" "$tmp/got-notes"
check "the notes statement has 6 lines ending with signature=" [ "$(wc -l <"$ns")" = 6 -a "$(sed -n 6p "$ns" | cut -c1-10)" = "signature=" ]
sed -n '6s/^signature=//p' "$ns" | openssl base64 -d -A >"$tmp/notes-sig"
check "openssl verifies notes.json.signed over the first five lines" \
  openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/keys/ed.pub" -in "$tmp/got-notes" -sigfile "$tmp/notes-sig" >/dev/null

d="$(build bignotes)"
python3 -c "print('x' * 70000)" >"$d/releases/0.2.0/notes.json"
run "$d" "$ed"
check "an oversized notes.json (> 64 KiB) writes no .signed file" refused "$d"

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-sign checks passed."
