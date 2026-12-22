#!/usr/bin/env bash
# Run from the fully fetched release checkout before downloading release assets.
set -euo pipefail

test -n "${VERIFIED_ARTIFACT_ID:-}"
# Keep the parent links needed when main moves while the artifacts build.
git fetch --no-tags origin refs/heads/main
git merge-base --is-ancestor HEAD FETCH_HEAD
