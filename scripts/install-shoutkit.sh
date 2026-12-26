#!/usr/bin/env bash
# Install the GPUI player for this user, alongside the existing CLI and tray.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if ! command -v mpv >/dev/null && ! command -v ffplay >/dev/null; then
  echo "Install mpv or ffplay for playback." >&2
  exit 1
fi
command -v curl >/dev/null || { echo "Install curl for station search and playlists." >&2; exit 1; }

case "$#:${1:-}" in
  0:)
    # rustup's PATH change only reaches new terminals.
    command -v cargo >/dev/null || PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
    target=${CARGO_TARGET_DIR:-target}
    # Avoid a memory-intensive whole-program LTO pass over the GPU stack.
    CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
      CARGO_PROFILE_RELEASE_OPT_LEVEL=2 cargo build --locked --release \
      --features desktop --bin shoutkit --target-dir "$target"
    source_bin="$target/release/shoutkit"
    ;;
  1:--prebuilt) source_bin=bin/shoutkit ;;
  *) echo "Usage: $0 [--prebuilt]" >&2; exit 2 ;;
esac
[[ -x "$source_bin" ]] || { echo "Missing executable: $source_bin" >&2; exit 1; }

bin="$HOME/.local/bin/shoutkit"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
launcher="$data/applications/shoutkit.desktop"
# Stage next to the destination so an update never truncates a running player.
mkdir -p "$(dirname "$bin")"
stage=$(mktemp "$bin.XXXXXX")
trap 'rm -f "$stage"' EXIT
install -m755 "$source_bin" "$stage"
mv -fT "$stage" "$bin"
install -Dm644 -t "$data/doc/shoutkit" LICENSE assets/LICENSE-{LUCIDE,APACHE} \
  assets/LICENSES-THIRD-PARTY.txt
install -Dm644 assets/shoutkit.svg "$data/icons/hicolor/scalable/apps/shoutkit.svg"
mkdir -p "$data/applications"
cat > "$launcher" <<DESKTOP
[Desktop Entry]
Type=Application
Name=ShoutKit
GenericName=Internet Radio
Comment=Discover, save and play internet radio stations
Exec="$bin"
Icon=shoutkit
Terminal=false
Categories=AudioVideo;Audio;Player;
Keywords=Radio;Stream;Music;Radio Slate;
StartupWMClass=shoutkit
DESKTOP
if command -v update-desktop-database >/dev/null; then
  update-desktop-database "$data/applications"
fi
printf 'Installed %s and %s\n' "$bin" "$launcher"
