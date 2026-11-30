#!/bin/sh
# Stand-in archiver for scripts/cross-lint.sh. It creates the output file that an
# MSVC-style `lib -out:<path>` call names, so build scripts that compile C code finish.
# Nothing built this way can be linked. It is only good for `cargo clippy` and `cargo check`.
for a in "$@"; do
  case "$a" in
    -out:*|/out:*|-OUT:*|/OUT:*) : > "${a#*:}" ;;
  esac
done
exit 0
