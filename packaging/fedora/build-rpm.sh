#!/usr/bin/env bash
# Run on Fedora with the spec's BuildRequires installed. No host install.
set -euo pipefail
output=${1:?provide an output directory for the RPM}
mkdir -p "$output"
output=$(cd "$output" && pwd)
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
spec=packaging/fedora/shoutkit.spec
source_dir=$(rpmspec -q --srpm --qf '%{NAME}-%{VERSION}' "$spec")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/SOURCES"
git archive --prefix="$source_dir/" -o "$work/SOURCES/$source_dir.tar.gz" HEAD
rpmbuild -bb --define "_topdir $work" "$spec"
install -m644 "$work"/RPMS/x86_64/shoutkit-*.rpm "$output/"
