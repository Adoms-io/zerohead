#!/usr/bin/env bash
# Builds a Windows x64 release of zerohead into a folder you name, on Windows, in Git Bash (the
# `bash` of a GitHub Windows runner). It uploads nothing. The twin of scripts/release-linux.sh.
#
#   scripts/release-windows.sh <out folder>
#
# The folder is laid out as the download bucket is (`zerohead-downloads`, read at
# https://zerohead.app/download/<path>):
#
#   <out>/releases/<version>/zerohead-<version>-windows-x86_64.zip         zerohead.exe, LICENSE, README
#   <out>/releases/<version>/zerohead-<version>-windows-x86_64.zip.sha256  its SHA-256
#   <out>/latest/windows-x86_64                                            version=, file=, sha256= lines
#
# `site/public/install.ps1` reads `latest/windows-x86_64`. The program carries the C runtime
# inside it (a static CRT), so it runs on any 64-bit x86 Windows 10 or 11 without the Visual C++
# runtime, with the built web app inside it (the `embedded-web` feature). It is not signed with a
# code-signing certificate (plan/19 §2). Needs: Windows with Git Bash, the MSVC build tools, Node 24
# and pnpm, Rust with `x86_64-pc-windows-msvc` and the `llvm-tools` component (or another
# llvm-objdump, for scripts/check-windows-imports.sh), curl, and python or python3 (for the check that it
# serves the web app). The archive is made by Windows' own tar.exe, which writes a plain deflate
# .zip with forward slashes, as zerohead's updater reads it.
set -euo pipefail

out="${1:?usage: scripts/release-windows.sh <out folder>}"
cd "$(git rev-parse --show-toplevel)"
target=x86_64-pc-windows-msvc
platform=windows-x86_64
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
name="zerohead-${version}-${platform}"
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
case "$(uname -s)" in
  MINGW* | MSYS*) ;;
  *) echo "build the Windows release on Windows, in Git Bash" >&2; exit 1 ;;
esac
wintar="$(cygpath -u "${SYSTEMROOT:-C:\\Windows}")/System32/tar.exe"
[ -x "$wintar" ] || { echo "Windows' own tar.exe is missing ($wintar)" >&2; exit 1; }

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

echo "== zerohead $version for $target, with the web app and the C runtime inside and the updater on"
# The static C runtime for the program only (with --target, build scripts are not given these flags).
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static" \
  CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols \
  cargo build --release --locked -p zerohead --features "$features" --target "$target"
bin="${CARGO_TARGET_DIR:-target}/$target/release/zerohead.exe"

# It must not need the Visual C++ runtime (its DLLs would be named in the import table), and it
# must run.
scripts/check-windows-imports.sh "$bin"
[ "$("$bin" --version | tr -d '\r')" = "zerohead $version" ] || { echo "$bin --version is wrong" >&2; exit 1; }
# And it must serve the web app that was built into it, not the placeholder page.
scripts/serves-web-app.sh "$bin"
# And it must have the updater: a build from source refuses `update --mode`, which writes only to
# the temporary data folder given (and asks nothing of the network).
updater_home="$(mktemp -d)"
trap 'rm -rf "$updater_home"' EXIT
[ "$("$bin" --home "$(cygpath -w "$updater_home")" update --mode auto 2>&1 | tr -d '\r')" = "Updates: automatic." ] \
  || { echo "$bin was not built with the updater" >&2; exit 1; }
rm -rf "$updater_home"
trap - EXIT

echo "== the archive"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$name"
cp "$bin" "$stage/$name/zerohead.exe"
cp LICENSE "$stage/$name/LICENSE"
cat >"$stage/$name/README" <<EOF
zerohead $version for Windows x64

zerohead runs a company of AI agents on your own computer.

The usual way to install it is, in PowerShell:

  irm https://zerohead.app/install.ps1 | iex

To install it from this archive instead, put zerohead.exe in a folder on your PATH and run:

  zerohead service install

That starts zerohead in the background, at log-on, as a scheduled task of your own, and prints a
link to pair your browser. The program is not signed with a code-signing certificate yet, so
Windows may warn about a file downloaded by a browser; the install command above does not leave
that mark.

Docs: https://zerohead.app/docs
License: MIT (LICENSE)
EOF
releases="$out/releases/$version"
mkdir -p "$releases" "$out/latest"
# The same layout as the Linux archive: one folder, the files' times the commit's.
mtime="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
find "$stage/$name" -exec touch -d "@$mtime" {} +
zip="$(cd "$releases" && pwd)/$name.zip"
(cd "$stage" && "$wintar" --format zip -cf "$(cygpath -w "$zip")" "$name")
# The archive must hold the folder and the program under exactly these names, with forward slashes.
listed="$("$wintar" -tf "$(cygpath -w "$zip")" | tr -d '\r' | sort | tr '\n' ' ')"
[ "$listed" = "$name/ $name/LICENSE $name/README $name/zerohead.exe " ] || { echo "the archive holds: $listed" >&2; exit 1; }
sum="$(sha256sum "$zip" | cut -d' ' -f1)"
echo "$sum  $name.zip" >"$releases/$name.zip.sha256"
printf 'version=%s\nfile=%s\nsha256=%s\n' "$version" "$name.zip" "$sum" >"$out/latest/$platform"

echo "== done"
find "$out" -type f | sort
