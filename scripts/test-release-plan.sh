#!/usr/bin/env bash
# Tests scripts/release-plan.sh against a throwaway repository with a throwaway remote. It touches
# nothing else: no tag is made in this repository.
#
#   scripts/test-release-plan.sh
set -uo pipefail

plan="$(cd "$(dirname "$0")" && pwd)/release-plan.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failures=0

git init -q --bare "$tmp/remote.git"
git init -q "$tmp/work"
cd "$tmp/work" || exit 2
git remote add origin "$tmp/remote.git"
git config user.name test
git config user.email test@example.invalid
mkdir scripts
cp "$plan" scripts/release-plan.sh
version() { printf '[workspace.package]\nversion = "%s"\n' "$1" >Cargo.toml; git add -A; git commit -q -m "version $1"; }
version 0.1.0
git branch -M main
git push -q origin main

# expect <name> <ref> <exit code> <text the output must hold>
expect() {
  local name="$1" ref="$2" code="$3" text="$4" out rc
  out="$(GITHUB_REF="$ref" GITHUB_SHA="$(git rev-parse HEAD)" GITHUB_OUTPUT="$tmp/out" scripts/release-plan.sh 2>&1)"
  rc=$?
  if [ "$rc" = "$code" ] && grep -q -- "$text" <<<"$out"; then
    echo "PASS $name"
  else
    echo "FAIL $name (exit $rc, wanted $code and '$text')"
    echo "$out" | sed 's/^/  | /'
    failures=$((failures + 1))
  fi
}
tagged() { [ "$(git ls-remote origin "refs/tags/$1^{}" | cut -f1)" = "$(git rev-parse HEAD)" ]; }

expect "main with a new version releases" refs/heads/main 0 "release=true"
if tagged v0.1.0; then echo "PASS and tags that commit on the remote"; else echo "FAIL the remote has no v0.1.0 at this commit"; failures=$((failures + 1)); fi
if grep -q '^tag=v0.1.0$' "$tmp/out" && grep -q '^version=0.1.0$' "$tmp/out"; then echo "PASS and writes the outputs"; else echo "FAIL outputs: $(tr '\n' ' ' <"$tmp/out")"; failures=$((failures + 1)); fi
expect "the same commit again is a re-run, and releases" refs/heads/main 0 "release=true"
git commit -q --allow-empty -m "other work"
expect "a later commit with the same version does nothing" refs/heads/main 0 "release=false"
if tagged v0.1.0; then echo "FAIL the tag moved to the later commit"; failures=$((failures + 1)); else echo "PASS and the tag stays where it was"; fi
version 0.1.1
expect "main after a bump releases the new version" refs/heads/main 0 "tag=v0.1.1"
expect "a pushed tag that is the version releases" refs/tags/v0.1.1 0 "release=true"
expect "a pushed tag that is not the version is refused" refs/tags/v9.9.9 1 "is not v0.1.1"
expect "another branch is refused" refs/heads/feature 1 "from main or from a version tag"
version "0.1.2; echo x"
expect "a version with other characters is refused" refs/heads/main 1 "must be three numbers"
version 0.2.0-rc.1
expect "a pre-release version is refused" refs/heads/main 1 "must be three numbers"
version 0.1.3
git remote set-url origin "$tmp/no-such-remote.git"
expect "a remote that cannot be asked is an error, not a release" refs/heads/main 1 "could not ask the remote"
git remote set-url origin "$tmp/remote.git"
if [ "$(git ls-remote --tags origin | grep -c -v '\^{}')" = 2 ]; then echo "PASS only the two released versions are tagged"; else echo "FAIL tags: $(git ls-remote --tags origin | cut -f2 | tr '\n' ' ')"; failures=$((failures + 1)); fi

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed."
  exit 1
fi
echo "All release-plan checks passed."
