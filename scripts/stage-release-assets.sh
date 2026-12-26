#!/usr/bin/env bash
# Verify each downloaded artifact group before staging only the release files.
set -euo pipefail
cargo_version=${1:?provide the Cargo package version}
incoming=$(realpath "${2:?provide the downloaded artifact directory}")
dest=${3:?provide a new staging directory}
release_version=${4:-${RELEASE_VERSION:-$cargo_version}}

if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "nightly" && ${GITHUB_REF_NAME:-} != "v$release_version" ]]; then
    echo "Release tag must match release version v$release_version (got ${GITHUB_REF_NAME:-})" >&2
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
    radio-slate-linux-x86_64.tar.xz shoutkit-linux-x86_64.tar.gz shoutkit-linux-x86_64.tar.xz \
    "shoutkit-core-$cargo_version.crate"

for platform in macos-arm64 windows-arm64 windows-x64; do
    archive="shoutkit-v$release_version-$platform.zip"
    verify_and_stage "$platform" "$archive.sha256" "$archive"
done

shopt -s nullglob
rpms=("$incoming"/fedora/*.rpm)
if (( ${#rpms[@]} != 1 )) || [[ ${rpms[0]##*/} != shoutkit-"$cargo_version"-?*.fc44.x86_64.rpm ]]; then
    echo "Expected exactly one ShoutKit $cargo_version Fedora 44 x86_64 RPM" >&2
    exit 1
fi
rpm=${rpms[0]##*/}
verify_and_stage fedora "$rpm.sha256" "$rpm"

(
    cd "$dest"
    sha256sum -- \
        radio-slate-linux-x86_64.tar.xz \
        shoutkit-linux-x86_64.tar.gz \
        shoutkit-linux-x86_64.tar.xz \
        "shoutkit-core-$cargo_version.crate" \
        "shoutkit-v$release_version-macos-arm64.zip" \
        "shoutkit-v$release_version-windows-arm64.zip" \
        "shoutkit-v$release_version-windows-x64.zip" \
        "$rpm" > SHA256SUMS
    sha256sum --check SHA256SUMS
)
