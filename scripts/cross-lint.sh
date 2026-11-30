#!/usr/bin/env bash
# Lint the whole workspace for macOS and Windows from a Linux machine.
#
# CI treats warnings as errors on all three systems, so code that is only used on one of
# them (a /proc parser, a Windows-only helper) fails there even when Linux is clean.
# This catches that before a push. Nothing is linked and the C compiler is stubbed out,
# so it proves the code compiles and lints, not that it runs.
#
# One-time setup: rustup target add aarch64-apple-darwin x86_64-pc-windows-msvc
set -u
cd "$(git rev-parse --show-toplevel)" || exit 2
here="$(pwd)/scripts"
rc=0
for target in aarch64-apple-darwin x86_64-pc-windows-msvc; do
  env_name="${target//-/_}"
  log="$(mktemp)"
  if env "CC_${env_name}=/bin/true" "AR_${env_name}=${here}/fake-ar.sh" \
      cargo clippy --workspace --all-targets --target "$target" -- -D warnings >"$log" 2>&1; then
    echo "PASS clippy $target"
  else
    echo "FAIL clippy $target"
    rc=1
    grep -v '^warning: libsqlite3-sys' "$log" | grep -E -A6 '^error' | head -n 60
  fi
  rm -f "$log"
done
exit $rc
