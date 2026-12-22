#!/usr/bin/env bash
# Build (unless --prebuilt) and install ShoutKit GPUI.app on macOS alongside
# any existing TestFlight/App Store ShoutKit.app.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

prebuilt=0
portable=0
profile=${SHOUTKIT_BUILD_PROFILE:-release}
for arg in "$@"; do
    case "$arg" in
        --prebuilt) prebuilt=1 ;;
        --portable) portable=1 ;;
        --fast) profile=release-fast ;;
        *)
            echo "Usage: $0 [--prebuilt] [--portable] [--fast]" >&2
            exit 1
            ;;
    esac
done

if [[ $prebuilt -eq 0 ]]; then
    export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}"
    if [[ $portable -eq 0 && -z ${RUSTFLAGS:-} && $(uname -m) == arm64 ]]; then
        # Tune for this Apple Silicon host and dead-strip unreferenced native symbols.
        export RUSTFLAGS="-C target-cpu=native -C link-arg=-Wl,-dead_strip"
    elif [[ -z ${RUSTFLAGS:-} ]]; then
        export RUSTFLAGS="-C link-arg=-Wl,-dead_strip"
    fi
    cargo build --locked --profile "$profile" --features desktop --bin shoutkit
fi

target_dir=$profile
if [[ $target_dir == "dev" ]]; then
    target_dir="debug"
fi
binary="$repo_root/target/$target_dir/shoutkit"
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
plutil -replace CFBundleIdentifier -string "io.github.kevintcoughlin.shoutkit.gpui" "$dest/Contents/Info.plist"
plutil -lint "$dest/Contents/Info.plist" >/dev/null
xattr -cr "$dest" 2>/dev/null || true

resolve_codesign_identity() {
    if [[ -n ${SHOUTKIT_CODESIGN_IDENTITY:-} ]]; then
        printf '%s\n' "$SHOUTKIT_CODESIGN_IDENTITY"
        return 0
    fi
    local identities hash
    identities=$(security find-identity -v -p codesigning 2>/dev/null || true)
    for pattern in '"Developer ID Application:' '"Apple Development:'; do
        hash=$(awk -v pat="$pattern" 'index($0, pat) && $2 ~ /^[0-9A-F]{40}$/ { print $2; exit }' <<< "$identities")
        if [[ -n $hash ]]; then
            printf '%s\n' "$hash"
            return 0
        fi
    done
    printf '%s\n' "-"
}

sign_id=$(resolve_codesign_identity)
if [[ $sign_id != "-" ]]; then
    if ! codesign --force --deep --options runtime --timestamp=none --entitlements "$repo_root/packaging/native/macos.entitlements" --sign "$sign_id" "$dest"; then
        echo "Warning: failed signing with $sign_id, falling back to ad-hoc signature" >&2
        sign_id="-"
        codesign --force --deep --sign - "$dest"
    fi
else
    codesign --force --deep --sign - "$dest"
fi
codesign --verify --deep --strict "$dest"

open -n "$dest"
echo "Installed and launched $dest (signed with $sign_id)"
