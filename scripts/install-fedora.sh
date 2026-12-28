#!/usr/bin/env bash
set -euo pipefail

if ! command -v sudo >/dev/null 2>&1; then
  echo "sudo is required to install Fedora dependencies." >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ ! -f "$REPO_ROOT/Cargo.toml" ]]; then
  echo "Error: This script must be run from a cloned radio-slate repository." >&2
  exit 1
fi

sudo dnf install -y \
  cargo \
  clang \
  curl \
  fontconfig-devel \
  libxkbcommon-x11-devel \
  gcc \
  gtk3-devel \
  libappindicator-gtk3-devel \
  mpv \
  pkgconf-pkg-config \
  rustup

rustc_version=$(rustc --version 2>/dev/null | awk '{print $2}' || true)
if [[ -z "$rustc_version" || "$(printf '%s\n' "$rustc_version" "1.101.0" | sort -V | head -n1)" != "1.101.0" ]]; then
  rustup-init -y --profile minimal --default-toolchain 1.101.0
  # shellcheck disable=SC1090,SC1091
  source "${CARGO_HOME:-$HOME/.cargo}/env"
fi

cargo install --path "$REPO_ROOT" --locked --force

cat <<'EOF'
Installation complete.

To add ShoutKit Desktop, run bash scripts/install-shoutkit.sh from the checkout.

Try:
  ~/.cargo/bin/radio-slate --list --format json
  ~/.cargo/bin/radio-slate --play
EOF
