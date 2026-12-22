#!/usr/bin/env bash
# Build (unless --prebuilt) and install ShoutKit GPUI.app on macOS alongside
# any existing TestFlight/App Store ShoutKit.app.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

if [[ ${1:-} != "--prebuilt" ]]; then
    cargo build --locked --release --features desktop --bin shoutkit
fi

binary="$repo_root/target/release/shoutkit"
if [[ ! -x $binary ]]; then
    echo "Missing release binary at $binary" >&2
    exit 1
fi

pkgid=$(cargo pkgid --locked -p radio-slate)
version=${pkgid##*#}
version=${version##*@}

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

bash "$repo_root/packaging/native/macos.sh" "$binary" "$version" "$stage/dist"
ditto -x -k "$stage/dist/shoutkit-v${version}-macos-arm64.zip" "$stage/out"

dest="/Applications/ShoutKit GPUI.app"
if pkill -x shoutkit 2>/dev/null; then
    sleep 0.5
fi
rm -rf "$dest"
ditto "$stage/out/ShoutKit/ShoutKit.app" "$dest"
plutil -replace CFBundleName -string "ShoutKit GPUI" "$dest/Contents/Info.plist"
plutil -replace CFBundleDisplayName -string "ShoutKit GPUI" "$dest/Contents/Info.plist"
plutil -lint "$dest/Contents/Info.plist" >/dev/null
codesign --force --deep --sign - "$dest" >/dev/null 2>&1 || true

open -n "$dest"
echo "Installed and launched $dest"
