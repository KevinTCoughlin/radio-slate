default:
    just --list

fmt:
    cargo fmt --all

check:
    cargo check

clippy:
    cargo clippy --all-targets --all-features -- -D warnings

test:
    cargo test

package:
    cargo package -p shoutkit-core --locked

bootstrap:
    bash scripts/bootstrap.sh

build-apple-core:
    bash scripts/build-apple-xcframework.sh

build-android-core:
    bash scripts/build-android-bindings.sh

verify-release:
    rm -rf target/verify-release
    cargo install --path . --locked --root target/verify-release
    target/verify-release/bin/radio-slate --list --format json

run:
    cargo run -- --play

desktop:
    cargo run --locked --features desktop --bin shoutkit

install-desktop:
    bash scripts/install-shoutkit.sh

install-macos:
    bash scripts/install-macos.sh

list:
    cargo run -- --list --format json

install:
    cargo install --path . --locked

install-fedora:
    bash scripts/install-fedora.sh

install-ubuntu:
    bash scripts/install-ubuntu.sh

install-steamos:
    bash scripts/install-steamos.sh

container-build:
    podman build -t radio-slate .

container-run:
    podman run --rm -it localhost/radio-slate --list --format json

clean:
    cargo clean

# Match CI, including the optional desktop binary.
verify:
    cargo fmt --all --check
    shellcheck scripts/*.sh
    cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
    cargo test -p shoutkit-core --locked
    cargo test --workspace --locked --all-features

lint-ci:
    actionlint

# Run without a desktop session, an audio device or a live station.
smoke-desktop:
    cargo build --locked --features desktop --bin shoutkit --target-dir target
    bash scripts/package-shoutkit.sh target/debug/shoutkit target/shoutkit-smoke.tar.gz
    bash scripts/smoke-desktop.sh target/shoutkit-smoke.tar.gz
