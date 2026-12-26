#!/usr/bin/env bash
# Package a previously built ARM64 ShoutKit release executable on macOS.
#
# SHOUTKIT_CODESIGN_IDENTITY signs with that identity instead of ad hoc.
# SHOUTKIT_NOTARY_KEY (a .p8 file), SHOUTKIT_NOTARY_KEY_ID and
# SHOUTKIT_NOTARY_ISSUER also have Apple notarize the app; that takes a
# Developer ID Application identity.
set -euo pipefail
binary=${1:?provide a path to the shoutkit executable}
version=${2:?provide the Cargo package version}
dest=${3:?provide the destination directory}

# This version is used in both filenames and XML. Use the numeric core in the plist.
version_pattern='^[0-9]+[.][0-9]+[.][0-9]+(-[0-9A-Za-z.-]+)?([+][0-9A-Za-z.-]+)?$'
if [[ $version == *[!0-9A-Za-z.+-]* ]] || ! grep -Eq "$version_pattern" <<< "$version"; then
    echo "Expected a Cargo package version" >&2
    exit 1
fi
core=${version%%[+-]*}
if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "nightly" && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Release tag must match Cargo/release version v$version (got ${GITHUB_REF_NAME:-})" >&2
    exit 1
fi
if [[ $(lipo -archs "$binary") != arm64 ]]; then
    echo "Expected an ARM64 Mach-O executable" >&2
    exit 1
fi

script_dir=$(cd "$(dirname "$0")" && pwd)
entitlements="$script_dir/macos.entitlements"
test -f "$entitlements"

mkdir -p "$dest"
dest=$(cd "$dest" && pwd)
archive="shoutkit-v${version}-macos-arm64.zip"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/ShoutKit/ShoutKit.app"
bundle="$app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
install -m755 "$binary" "$bundle/MacOS/shoutkit"
cmp "$binary" "$bundle/MacOS/shoutkit"
install -m644 assets/ShoutKit.icns "$bundle/Resources/ShoutKit.icns"
install -m644 LICENSE assets/LICENSE-{LUCIDE,APACHE} assets/LICENSES-THIRD-PARTY.txt "$stage/ShoutKit/"
install -m644 packaging/native/macos.txt "$stage/ShoutKit/START-HERE.txt"
cat > "$bundle/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleName</key><string>ShoutKit</string>
  <key>CFBundleDisplayName</key><string>ShoutKit</string>
  <key>CFBundleExecutable</key><string>shoutkit</string>
  <key>CFBundleIconFile</key><string>ShoutKit</string>
  <key>CFBundleIdentifier</key><string>io.github.kevintcoughlin.shoutkit</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$core</string>
  <key>CFBundleVersion</key><string>$core</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Copyright (c) 2026 Kevin Coughlin. MIT License.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSSupportsSuddenTermination</key><false/>
</dict>
</plist>
EOF

plutil -lint "$bundle/Info.plist"
if [[ -n ${SHOUTKIT_CODESIGN_IDENTITY:-} && $SHOUTKIT_CODESIGN_IDENTITY != "-" ]]; then
    # The notary service requires a timestamp, which takes a request to Apple.
    timestamp=--timestamp=none
    [[ -z ${SHOUTKIT_NOTARY_KEY:-} ]] || timestamp=--timestamp
    codesign --force --deep --options runtime "$timestamp" --entitlements "$entitlements" --sign "$SHOUTKIT_CODESIGN_IDENTITY" "$app"
else
    codesign --force --deep --sign - "$app"
fi
codesign --verify --deep --strict "$app"

if [[ -n ${SHOUTKIT_NOTARY_KEY:-} ]]; then
    ditto -c -k --keepParent "$app" "$stage/notarize.zip"
    xcrun notarytool submit "$stage/notarize.zip" --wait --timeout 30m \
        --key "$SHOUTKIT_NOTARY_KEY" \
        --key-id "${SHOUTKIT_NOTARY_KEY_ID:?}" \
        --issuer "${SHOUTKIT_NOTARY_ISSUER:?}"
    # Fails if the app was not accepted, because then there is no ticket.
    xcrun stapler staple "$app"
    spctl --assess --type execute --verbose=2 "$app"
fi

# ditto preserves the app layout, signature, and executable mode. Read back the delivered archive.
ditto -c -k --keepParent "$stage/ShoutKit" "$dest/$archive"
ditto -x -k "$dest/$archive" "$stage/check"
extracted="$stage/check/ShoutKit"
plutil -lint "$extracted/ShoutKit.app/Contents/Info.plist"
test -x "$extracted/ShoutKit.app/Contents/MacOS/shoutkit"
test -s "$extracted/ShoutKit.app/Contents/Resources/ShoutKit.icns"
cmp "$bundle/MacOS/shoutkit" "$extracted/ShoutKit.app/Contents/MacOS/shoutkit"
codesign --verify --deep --strict "$extracted/ShoutKit.app"
for notice in LICENSE LICENSE-LUCIDE LICENSE-APACHE LICENSES-THIRD-PARTY.txt START-HERE.txt; do
    test -s "$extracted/$notice"
done
(
    cd "$dest"
    shasum -a 256 "$archive" > "$archive.sha256"
    shasum -a 256 -c "$archive.sha256"
)
