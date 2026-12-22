#!/usr/bin/env bash
# Build ShoutKitCore.xcframework + Swift UniFFI Package.swift for shoutkit (iOS/macOS).
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

out_dir=${1:-"$repo_root/target/apple-core"}
rm -rf "$out_dir"
mkdir -p "$out_dir/headers" "$out_dir/Sources/ShoutKitCore"

targets=(
    "aarch64-apple-darwin"
    "aarch64-apple-ios"
    "aarch64-apple-ios-sim"
)

installed=$(rustup target list --installed)
built_libs=()
host_dylib=""

for target in "${targets[@]}"; do
    if ! grep -qx "$target" <<< "$installed"; then
        echo "Skipping uninstalled target $target (install with: rustup target add $target)" >&2
        continue
    fi
    cargo build --locked --release -p shoutkit-core-ffi --lib --target "$target"
    lib_path="$repo_root/target/$target/release/libshoutkit_core_ffi.a"
    built_libs+=("-library" "$lib_path" "-headers" "$out_dir/headers")
    if [[ $target == "aarch64-apple-darwin" ]]; then
        host_dylib="$repo_root/target/$target/release/libshoutkit_core_ffi.dylib"
    fi
done

if (( ${#built_libs[@]} == 0 )); then
    echo "No Apple Rust targets installed; install at least aarch64-apple-darwin" >&2
    exit 1
fi

if [[ -z $host_dylib ]]; then
    cargo build --locked --release -p shoutkit-core-ffi --lib
    host_dylib="$repo_root/target/release/libshoutkit_core_ffi.dylib"
fi

cargo run --locked -p shoutkit-core-ffi --features cli --bin uniffi-bindgen -- \
    generate --library "$host_dylib" --language swift --out-dir "$out_dir/swift-gen"

cp "$out_dir/swift-gen/shoutkit_core_ffi.swift" "$out_dir/Sources/ShoutKitCore/ShoutKitCore.swift"
cp "$out_dir/swift-gen/shoutkit_core_ffiFFI.h" "$out_dir/headers/"
cp "$out_dir/swift-gen/shoutkit_core_ffiFFI.modulemap" "$out_dir/headers/module.modulemap"

xcodebuild -create-xcframework "${built_libs[@]}" -output "$out_dir/ShoutKitCoreFFI.xcframework"
rm -rf "$out_dir/headers" "$out_dir/swift-gen"

cat > "$out_dir/Package.swift" <<'EOF'
// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ShoutKitCore",
    platforms: [
        .iOS(.v17),
        .macOS(.v15),
    ],
    products: [
        .library(name: "ShoutKitCore", targets: ["ShoutKitCore"]),
    ],
    targets: [
        .binaryTarget(
            name: "ShoutKitCoreFFI",
            path: "ShoutKitCoreFFI.xcframework"
        ),
        .target(
            name: "ShoutKitCore",
            dependencies: ["ShoutKitCoreFFI"]
        ),
    ]
)
EOF

echo "Built Apple Swift package at $out_dir"
