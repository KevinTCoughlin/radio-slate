#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
upstream="$scratch/upstream"
checkout="$scratch/checkout"

git init --quiet --initial-branch=main "$upstream"
commit() {
  git -C "$1" -c user.name='Release test' -c user.email='release@example.invalid' \
    -c commit.gpgSign=false -c core.hooksPath=/dev/null \
    commit --quiet --allow-empty -m "$2"
}
commit "$upstream" 'Release commit'
git clone --quiet --no-local "$upstream" "$checkout"
git -C "$checkout" switch --quiet --detach

guard() (
  cd -- "$checkout"
  VERIFIED_ARTIFACT_ID="$1" bash "$root/scripts/verify-release-ancestry.sh"
)

# Simulate main advancing after the release checkout but before its publish check.
commit "$upstream" 'New main commit'
commit "$upstream" 'New main tip'
if ! guard 123; then
  echo 'A verified release commit still on main must pass after main advances' >&2
  exit 1
fi
if guard ''; then
  echo 'A missing verified artifact ID must fail' >&2
  exit 1
fi

# A commit made on a divergent release checkout must not pass.
commit "$checkout" 'Not merged into main'
if guard 123; then
  echo 'A release commit outside main must fail' >&2
  exit 1
fi
