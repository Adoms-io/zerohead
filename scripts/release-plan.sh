#!/usr/bin/env bash
# Decides whether the release workflow has a version to publish, and tags it when it does.
# `.github/workflows/release.yml` runs it first; nothing else needs to.
#
#   scripts/release-plan.sh
#
# It reads the version in Cargo.toml and what started the run (GITHUB_REF, GITHUB_SHA):
#
#   a push to main      the version has no tag yet: it tags this commit `v<version>` and says
#                       release=true. The version is tagged already: release=false, nothing happens.
#   a pushed tag `v…`   the tag must be the version in Cargo.toml: release=true.
#   anything else       an error. Releases come from main or from a version tag.
#
# So a release is made by merging a change of `version` in Cargo.toml into main. It prints
# version=, tag= and release= lines, and appends them to $GITHUB_OUTPUT when that is set.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
case "$version" in
  "" | *[!0-9A-Za-z.+-]*) echo "::error::no usable version in Cargo.toml: '$version'" >&2; exit 1 ;;
esac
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
    # Ask the remote, not the local clone: a shallow checkout has no tags. Exit code 2 means
    # "no such tag"; anything else is a failed question, which must not look like a missing tag.
    found=0
    git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 || found=$?
    case "$found" in
      0)
        echo "Version $version is tagged already. Nothing to release."
        release=false
        ;;
      2)
        sha="${GITHUB_SHA:?GITHUB_SHA is not set}"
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
