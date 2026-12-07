#!/usr/bin/env bash
# Builds a Linux x86_64 release of zerohead into a folder you name. It uploads nothing.
#
#   scripts/release-linux.sh <out folder>
#
# The folder is laid out as the download bucket is (`zerohead-downloads`, read at
# https://zerohead.app/download/<path>):
#
#   <out>/releases/<version>/zerohead-<version>-linux-x86_64.tar.gz         the program, LICENSE, README
#   <out>/releases/<version>/zerohead-<version>-linux-x86_64.tar.gz.sha256  its SHA-256
#   <out>/latest/linux-x86_64                                               version=, file=, sha256= lines
#
# `site/public/install.sh` reads `latest/linux-x86_64`. Upload the versioned files first and
# `latest/` last, so it never names a file that is not there yet (.github/workflows/release.yml).
#
# The program is static (musl), so it runs on any Linux x86_64, with the built web app inside
# it (the `embedded-web` feature). Needs: Node 24 and pnpm; `rustup target add
# x86_64-unknown-linux-musl`; and a C compiler for musl, for SQLite and ring: `musl-gcc` (Debian
# and Ubuntu: `musl-tools`), or name one in CC_x86_64_unknown_linux_musl (and AR_... if needed).
set -euo pipefail

out="${1:?usage: scripts/release-linux.sh <out folder>}"
cd "$(git rev-parse --show-toplevel)"
target=x86_64-unknown-linux-musl
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
name="zerohead-${version}-linux-x86_64"
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }

if [ -z "${CC_x86_64_unknown_linux_musl:-}" ]; then
  command -v musl-gcc >/dev/null || {
    echo "no C compiler for musl: install musl-tools, or set CC_x86_64_unknown_linux_musl" >&2
    exit 1
  }
  export CC_x86_64_unknown_linux_musl=musl-gcc
fi

echo "== the web app"
pnpm --dir web install --frozen-lockfile
pnpm --dir web build

# The release program updates itself (`updater`) and must be built the way a user gets it:
# `zerohead-update`'s `test-support` feature adds a way to give another public key and another
# download address, and only tests may have it (plan/10 §8). Look at the features this very
# command line builds, before building. `--edges normal,build` leaves out the dev-dependencies
# that turn `test-support` on for tests.
features="embedded-web,updater"
echo "== the features of the release program"
tree="$(cargo tree --locked -p zerohead --features "$features" --target "$target" \
  --edges normal,build --prefix none --format '{p} {f}')"
update_line="$(grep -m1 '^zerohead-update ' <<<"$tree" || true)"
cli_line="$(grep -m1 '^zerohead v' <<<"$tree" || true)"
[ -n "$update_line" ] || { echo "the release program does not depend on zerohead-update" >&2; exit 1; }
case ",${cli_line#* }," in
  *,updater,*) ;;
  *) echo "the release program is not built with the updater feature: $cli_line" >&2; exit 1 ;;
esac
case ",${update_line#* }," in
  *,test-support,*) echo "the release program would be built with zerohead-update's test-support: $update_line" >&2; exit 1 ;;
esac
echo "$cli_line"
echo "$update_line"

echo "== zerohead $version for $target, with the web app inside and the updater on"
CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols \
  cargo build --release --locked -p zerohead --features "$features" --target "$target"
bin="${CARGO_TARGET_DIR:-target}/$target/release/zerohead"

# It must be static, and it must run.
if readelf -d "$bin" | grep -q NEEDED; then
  echo "$bin links to shared libraries; it must be static" >&2
  exit 1
fi
[ "$("$bin" --version)" = "zerohead $version" ] || { echo "$bin --version is wrong" >&2; exit 1; }
# And it must serve the web app that was built into it, not the placeholder page.
scripts/serves-web-app.sh "$bin"
# And it must have the updater: a build from source refuses `update --mode`, which writes only to
# the temporary data folder given (and asks nothing of the network).
updater_home="$(mktemp -d)"
trap 'rm -rf "$updater_home"' EXIT
[ "$("$bin" --home "$updater_home" update --mode auto 2>&1)" = "Updates: automatic." ] \
  || { echo "$bin was not built with the updater" >&2; exit 1; }
rm -rf "$updater_home"
trap - EXIT

echo "== the archive"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
cp "$bin" "$stage/$name/zerohead"
cp LICENSE "$stage/$name/LICENSE"
cat >"$stage/$name/README" <<EOF
zerohead $version for Linux x86_64

zerohead runs a company of AI agents on your own computer.

The usual way to install it is:

  curl -fsSL https://zerohead.app/install.sh | sh

To install it from this archive instead, put the program in a folder on your PATH, such as
~/.local/bin, and run:

  zerohead service install

That starts zerohead in the background as your own service and prints a link to pair your
browser. Without a service manager, run \`zerohead serve\` in a terminal instead.

Docs: https://zerohead.app/docs
License: MIT (LICENSE)
EOF
releases="$out/releases/$version"
mkdir -p "$releases" "$out/latest"
# The same input gives the same archive: fixed order, owner and time, no name or time in gzip.
mtime="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$mtime" -C "$stage" -cf - "$name" \
  | gzip -9 -n >"$releases/$name.tar.gz"
sum="$(sha256sum "$releases/$name.tar.gz" | cut -d' ' -f1)"
echo "$sum  $name.tar.gz" >"$releases/$name.tar.gz.sha256"
printf 'version=%s\nfile=%s\nsha256=%s\n' "$version" "$name.tar.gz" "$sum" >"$out/latest/linux-x86_64"

echo "== done"
find "$out" -type f | sort
