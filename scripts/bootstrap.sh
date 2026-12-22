#!/usr/bin/env bash
# Idempotent contributor enlistment script for Radio Slate & ShoutKit.
# Checks Rust toolchain, audio players, curl, and platform build dependencies.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo_root"

need() {
    command -v "$1" >/dev/null
}

echo "=== Radio Slate / ShoutKit Bootstrap ==="
uname_s=$(uname -s)

if ! need rustup; then
    echo "Install rustup first: https://rustup.rs" >&2
    exit 1
fi

rustup show active-toolchain >/dev/null 2>&1 || rustup toolchain install 1.100.1 --profile minimal --component rustfmt,clippy

case "$uname_s" in
    Darwin)
        echo "Platform: macOS ($(uname -m))"
        xcode-select -p >/dev/null 2>&1 || {
            echo "Install Xcode Command Line Tools: xcode-select --install" >&2
            exit 1
        }
        if need brew; then
            for pkg in mpv actionlint shellcheck; do
                if ! need "$pkg"; then
                    echo "Installing $pkg via Homebrew..."
                    brew install "$pkg"
                fi
            done
        else
            echo "Homebrew not found; ensure mpv (or ffplay), actionlint, and shellcheck are on PATH."
        fi
        ;;
    Linux)
        if [[ -r /etc/os-release ]]; then
            # shellcheck source=/dev/null
            . /etc/os-release
            echo "Platform: Linux ($ID)"
            case "${ID:-}" in
                fedora)
                    echo "Install Fedora deps if missing:"
                    echo "  sudo dnf install -y git gcc pkgconf-pkg-config gtk3-devel libappindicator-gtk3-devel libxkbcommon-x11-devel fontconfig-devel curl mpv shellcheck"
                    ;;
                ubuntu|debian)
                    echo "Install Debian/Ubuntu deps if missing:"
                    echo "  sudo apt-get update && sudo apt-get install -y build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev libxkbcommon-x11-dev libfontconfig-dev curl mpv shellcheck"
                    ;;
            esac
        fi
        ;;
    *)
        echo "Platform: $uname_s"
        ;;
esac

if ! need mpv && ! need ffplay; then
    echo "Warning: neither mpv nor ffplay found; live audio playback will not start." >&2
fi

if ! need cargo-deny; then
    echo "Tip: install cargo-deny for license/advisory checks: cargo install --locked cargo-deny"
fi

echo "Running quick workspace check..."
cargo check --workspace --locked --all-targets --all-features
echo "Bootstrap complete! Run 'just desktop' or 'just install-macos' (macOS) to launch ShoutKit."
