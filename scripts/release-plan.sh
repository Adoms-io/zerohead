#!/usr/bin/env bash
# Decides whether the release workflow has a version to publish, and tags it when it does.
# `.github/workflows/release.yml` runs it first; nothing else needs to.
#
#   scripts/release-plan.sh
#
# It reads the version in Cargo.toml and what started the run (GITHUB_REF, GITHUB_SHA):
#
#   a push to main      The version has no tag yet: it tags this commit `v<version>` and says
#                       release=true. The tag is on this very commit: a re-run of a release, so
#                       release=true again. The tag is on another commit: release=false, nothing
#                       happens (the version did not change).
#   a pushed tag `v…`   The tag must be the version in Cargo.toml: release=true.
#   anything else       An error. Releases come from main or from a version tag.
#
# So a release is made by merging a change of `version` in Cargo.toml into main. A version is
# three numbers (0.1.1): the installer has no notion of a pre-release. It prints version=, tag=
# and release= lines, and appends them to $GITHUB_OUTPUT when that is set.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "::error::the version in Cargo.toml must be three numbers such as 0.1.1, not '$version'" >&2
  exit 1
fi
tag="v$version"
ref="${GITHUB_REF:?GITHUB_REF is not set}"

case "$ref" in
  refs/tags/*)
    if [ "$ref" != "refs/tags/$tag" ]; then
      echo "::error::the tag ${ref#refs/tags/} is not $tag, the version in Cargo.toml" >&2
      exit 1
    fi
    release=true
    ;;
  refs/heads/main)
    sha="${GITHUB_SHA:?GITHUB_SHA is not set}"
    # Ask the remote, not the local clone: a shallow checkout has no tags. Exit code 2 means
    # "no such tag"; anything else is a failed question, which must not look like a missing tag.
    found=0
    git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 || found=$?
    case "$found" in
      0)
        # The commit the tag is on: the peeled line of an annotated tag, else the tag's own line.
        target="$(git ls-remote --tags origin "refs/tags/$tag^{}" | cut -f1)"
        [ -n "$target" ] || target="$(git ls-remote --tags origin "refs/tags/$tag" | cut -f1)"
        if [ "$target" = "$sha" ]; then
          echo "This commit is $tag already: the release is run again."
          release=true
        else
          echo "Version $version is tagged already, on another commit. Nothing to release."
          release=false
        fi
        ;;
      2)
        git -c user.name="zerohead release" -c user.email="release@zerohead.invalid" \
          tag -a "$tag" -m "zerohead $version" "$sha"
        git push origin "refs/tags/$tag"
        echo "Tagged $sha as $tag."
        release=true
        ;;
      *)
        echo "::error::could not ask the remote whether $tag exists (git ls-remote exit $found)" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "::error::a release comes from main or from a version tag, not from $ref" >&2
    exit 1
    ;;
esac

printf 'version=%s\ntag=%s\nrelease=%s\n' "$version" "$tag" "$release" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
