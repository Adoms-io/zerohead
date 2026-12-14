#!/usr/bin/env bash
# Builds a macOS release of zerohead for Apple Silicon into a folder you name, on a Mac. It uploads
# nothing. The twin of scripts/release-linux.sh.
#
#   scripts/release-macos.sh <out folder>
#
# The folder is laid out as the download bucket is (`zerohead-downloads`, read at
# https://zerohead.app/download/<path>):
#
#   <out>/releases/<version>/zerohead-<version>-macos-aarch64.tar.gz         the program, LICENSE, README
#   <out>/releases/<version>/zerohead-<version>-macos-aarch64.tar.gz.sha256  its SHA-256
#   <out>/latest/macos-aarch64                                               version=, file=, sha256= lines
#
# `site/public/install.sh` reads `latest/macos-aarch64` on a Mac. The program links only to the
# system's own libraries, so it runs on any Mac with Apple Silicon, with the built web app inside it
# (the `embedded-web` feature). The Rust linker gives it the ad-hoc signature macOS asks of an
# Apple Silicon program; it is not signed with a Developer ID (plan/19 §2). Needs: macOS on Apple
# Silicon, Node 24 and pnpm, Rust with `aarch64-apple-darwin`, python3 and curl (for the check that
# it serves the web app).
set -euo pipefail

out="${1:?usage: scripts/release-macos.sh <out folder>}"
cd "$(git rev-parse --show-toplevel)"
target=aarch64-apple-darwin
platform=macos-aarch64
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
name="zerohead-${version}-${platform}"
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
[ "$(uname -s) $(uname -m)" = "Darwin arm64" ] || { echo "build the macOS release on a Mac with Apple Silicon" >&2; exit 1; }

if [ -n "${ZEROHEAD_EMBED_WEB_DIR:-}" ]; then
  [ -f "$ZEROHEAD_EMBED_WEB_DIR/index.html" ] || {
    echo "ZEROHEAD_EMBED_WEB_DIR ($ZEROHEAD_EMBED_WEB_DIR) has no index.html" >&2
    exit 1
  }
  echo "== using prebuilt web app from $ZEROHEAD_EMBED_WEB_DIR"
else
  echo "== the web app"
  pnpm --dir web install --frozen-lockfile
  pnpm --dir web build
fi

# The same features as the Linux release, checked the same way before building
# (scripts/check-release-features.sh, plan/10 §8).
features="embedded-web,updater"
echo "== the features of the release program"
scripts/check-release-features.sh "$features" "$target"

echo "== zerohead $version for $target, with the web app inside and the updater on"
CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols \
  cargo build --release --locked -p zerohead --features "$features" --target "$target"
bin="${CARGO_TARGET_DIR:-target}/$target/release/zerohead"

# It must link only to the system's libraries (a Homebrew library would be missing on the
# owner's Mac), be for Apple Silicon, and run.
others="$(otool -L "$bin" | tail -n +2 | awk '{print $1}' | grep -v -e '^/usr/lib/' -e '^/System/Library/' || true)"
[ -z "$others" ] || { echo "$bin links to libraries outside the system: $others" >&2; exit 1; }
file "$bin" | grep -q 'arm64' || { echo "$bin is not an Apple Silicon program" >&2; exit 1; }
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
zerohead $version for macOS on Apple Silicon

zerohead runs a company of AI agents on your own computer.

The usual way to install it is:

  curl -fsSL https://zerohead.app/install.sh | sh

To install it from this archive instead, put the program in a folder on your PATH, such as
~/.local/bin, and run:

  zerohead service install

That starts zerohead in the background as your own LaunchAgent and prints a link to pair your
browser. The program is not signed with an Apple Developer ID yet. A file downloaded by a browser
is marked by macOS, which then refuses to open it; the install command above downloads with curl,
which leaves no mark.

Docs: https://zerohead.app/docs
License: MIT (LICENSE)
EOF
releases="$out/releases/$version"
mkdir -p "$releases" "$out/latest"
# The same layout as the Linux archive: one folder, owned by 0, the files' times the commit's, and
# no name or time in gzip. macOS's tar is bsdtar: COPYFILE_DISABLE keeps out the ._ files it would
# add for extended attributes.
mtime="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
stamp="$(date -r "$mtime" +%Y%m%d%H%M.%S)"
find "$stage/$name" -exec touch -h -t "$stamp" {} +
(cd "$stage" && COPYFILE_DISABLE=1 tar --uid 0 --gid 0 --numeric-owner --no-xattrs -cf - "$name") \
  | gzip -9 -n >"$releases/$name.tar.gz"
# The archive must hold the folder and the program under exactly these names.
listed="$(tar -tzf "$releases/$name.tar.gz" | sort | tr '\n' ' ')"
[ "$listed" = "$name/ $name/LICENSE $name/README $name/zerohead " ] || { echo "the archive holds: $listed" >&2; exit 1; }
sum="$(shasum -a 256 "$releases/$name.tar.gz" | cut -d' ' -f1)"
echo "$sum  $name.tar.gz" >"$releases/$name.tar.gz.sha256"
printf 'version=%s\nfile=%s\nsha256=%s\n' "$version" "$name.tar.gz" "$sum" >"$out/latest/$platform"

echo "== done"
find "$out" -type f | sort
