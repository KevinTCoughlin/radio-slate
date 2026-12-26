#!/usr/bin/env bash
# Bundle an already-built executable with the launcher installer and notices.
set -euo pipefail
binary=${1:?provide a path to the shoutkit executable}
archive=${2:?provide an output archive path}
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root="$stage/shoutkit"
install -Dm755 "$binary" "$root/bin/shoutkit"
install -Dm755 scripts/install-shoutkit.sh "$root/scripts/install-shoutkit.sh"
install -Dm644 -t "$root/assets" assets/shoutkit.svg assets/LICENSE-{LUCIDE,APACHE} \
  assets/LICENSES-THIRD-PARTY.txt
install -m644 LICENSE README.md "$root/"
# The archive name picks the compression.
XZ_OPT=-9 tar -C "$stage" -caf "$archive" shoutkit
