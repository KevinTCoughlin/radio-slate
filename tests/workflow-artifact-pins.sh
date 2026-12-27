#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

# For a given release, artifact uploads should use the same immutable ref.
# This catches a mistyped pin without querying GitHub from CI.
awk '
  /uses:[[:space:]]+actions\/upload-artifact@/ {
    pin = $0
    sub(/^.*actions\/upload-artifact@/, "", pin)
    sub(/[[:space:]].*$/, "", pin)
    version = $0
    if (!sub(/^.*#[[:space:]]*v/, "v", version)) next
    sub(/[[:space:]].*$/, "", version)
    if (version in pins && pins[version] != pin) {
      printf "%s:%d: upload-artifact %s pin %s differs from %s in %s\n",
        FILENAME, FNR, version, pin, pins[version], files[version] > "/dev/stderr"
      failed = 1
    } else {
      pins[version] = pin
      files[version] = FILENAME
    }
  }
  END { exit failed }
' .github/workflows/*.yml
