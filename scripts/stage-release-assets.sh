#!/usr/bin/env bash
# Verify each downloaded artifact group before staging only the release files.
set -euo pipefail
version=${1:?provide the Cargo package version}
incoming=$(realpath "${2:?provide the downloaded artifact directory}")
dest=${3:?provide a new staging directory}

if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Release tag must match Cargo version v$version" >&2
    exit 1
fi

mkdir -- "$dest"
dest=$(realpath "$dest")

verify_and_stage() (
    cd "$incoming/$1"
    manifest=$2
    shift 2
    # Recompute for the exact expected files, not for names taken from the manifest.
    sha256sum -- "$@" | diff - "$manifest"
    cp -- "$@" "$manifest" "$dest/"
)

verify_and_stage linux SHA256SUMS \
    radio-slate-linux-x86_64.tar.gz shoutkit-linux-x86_64.tar.gz "shoutkit-core-$version.crate"

for platform in macos windows; do
    archive="shoutkit-v$version-$platform-arm64.zip"
    verify_and_stage "$platform" "$archive.sha256" "$archive"
done

shopt -s nullglob
rpms=("$incoming"/fedora/*.rpm)
if (( ${#rpms[@]} != 1 )) || [[ ${rpms[0]##*/} != shoutkit-"$version"-?*.fc44.x86_64.rpm ]]; then
    echo "Expected exactly one ShoutKit $version Fedora 44 x86_64 RPM" >&2
    exit 1
fi
rpm=${rpms[0]##*/}
verify_and_stage fedora "$rpm.sha256" "$rpm"
