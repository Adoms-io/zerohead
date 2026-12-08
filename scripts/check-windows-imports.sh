#!/usr/bin/env bash
# Checks that a Windows program does not need the Visual C++ runtime, from the DLLs its PE import
# table names: none may be vcruntime*, msvcp*, ucrtbase or api-ms-win-crt-* (a program built with a
# static CRT names none of them). scripts/release-windows.sh runs it on the release program.
#
#   scripts/check-windows-imports.sh <program.exe>
#
# The table is read with llvm-objdump (on PATH, or rustup's llvm-tools component, which the release
# workflow installs) or GNU objdump. With neither, it says so and searches the program's bytes for
# those names instead, which can be wrong both ways.
set -euo pipefail

bin="${1:?usage: scripts/check-windows-imports.sh <program.exe>}"
runtime='^(vcruntime|msvcp)[0-9]|^ucrtbase|^api-ms-win-crt-'
sysroot="$(rustc --print sysroot 2>/dev/null || true)"
# In Git Bash, a C:\ path as a glob would not match: give it as /c/.
if [ -n "$sysroot" ] && command -v cygpath >/dev/null 2>&1; then sysroot="$(cygpath -u "$sysroot")"; fi
tool=""
for candidate in llvm-objdump "$sysroot"/lib/rustlib/*/bin/llvm-objdump.exe "$sysroot"/lib/rustlib/*/bin/llvm-objdump objdump; do
  if command -v "$candidate" >/dev/null 2>&1; then
    tool="$candidate"
    break
  fi
done

if [ -z "$tool" ]; then
  echo "No llvm-objdump or objdump here, so the bytes of $bin are searched instead of its import table." >&2
  if grep -qaiE 'vcruntime140|msvcp140|ucrtbase|api-ms-win-crt-' "$bin"; then
    echo "$bin needs the Visual C++ runtime; it must carry it (crt-static)" >&2
    exit 1
  fi
  exit 0
fi

dlls="$("$tool" -p "$bin" | sed -n 's/^[[:space:]]*DLL Name:[[:space:]]*//p' | tr -d '\r')"
# Every Windows program imports some DLL: with none listed, the table was not read.
[ -n "$dlls" ] || {
  echo "the import table of $bin could not be read with $tool" >&2
  exit 1
}
if needs="$(grep -iE "$runtime" <<<"$dlls")"; then
  echo "$bin needs the Visual C++ runtime ($(tr '\n' ' ' <<<"$needs")); it must carry it (crt-static)" >&2
  exit 1
fi
echo "$bin imports only: $(tr '\n' ' ' <<<"$dlls")"
