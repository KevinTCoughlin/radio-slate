#!/usr/bin/env bash
# Build Android JNI .so libraries and Kotlin UniFFI bindings for shoutkit-android.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

out_dir=${1:-"$repo_root/target/android-core"}
jni_dir="$out_dir/src/main/jniLibs"
kotlin_dir="$out_dir/src/main/kotlin"

command -v cargo-ndk >/dev/null || {
    echo "Install cargo-ndk (cargo install cargo-ndk) and Android NDK targets" >&2
    exit 1
}

rm -rf "$out_dir"
mkdir -p "$jni_dir" "$kotlin_dir"

cargo ndk \
    -t arm64-v8a \
    -t armeabi-v7a \
    -t x86_64 \
    -o "$jni_dir" \
    build --locked --release -p shoutkit-core-ffi --lib

cargo build --locked --release -p shoutkit-core-ffi --lib
host_lib=""
for candidate in \
    "$repo_root/target/release/libshoutkit_core_ffi.dylib" \
    "$repo_root/target/release/libshoutkit_core_ffi.so"; do
    if [[ -f $candidate ]]; then
        host_lib="$candidate"
        break
    fi
done

if [[ -z $host_lib ]]; then
    echo "Missing host libshoutkit_core_ffi shared library" >&2
    exit 1
fi

cargo run --locked -p shoutkit-core-ffi --features cli --bin uniffi-bindgen -- \
    generate --library "$host_lib" --language kotlin --no-format --out-dir "$kotlin_dir"

echo "Built Android JNI + Kotlin bindings at $out_dir"
