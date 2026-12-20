#!/usr/bin/env bash
# Exercise the packaged launcher in a private X display with no audio or network.
set -euo pipefail
archive=${1:?provide a ShoutKit archive built by package-shoutkit.sh}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config"
export XDG_STATE_HOME="$work/state" XDG_CACHE_HOME="$work/cache" XDG_RUNTIME_DIR="$work/run"
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
mkdir -m700 "$HOME" "$XDG_RUNTIME_DIR" "$work/fakes"
export PATH="$work/fakes:$PATH"
cat > "$work/fakes/mpv" <<'PLAYER'
#!/usr/bin/env bash
echo $$ > "$HOME/child"
echo radio-slate:playback-started
exec sleep 60
PLAYER
chmod +x "$work/fakes/mpv"
tar -xzf "$archive" -C "$work"
bash "$work/shoutkit/scripts/install-shoutkit.sh" --prebuilt
desktop-file-validate "$XDG_DATA_HOME/applications/shoutkit.desktop"
test -s "$XDG_DATA_HOME/icons/hicolor/scalable/apps/shoutkit.svg"
cmp "$HOME/.local/bin/shoutkit" "$work/shoutkit/bin/shoutkit"
timeout 45s xvfb-run -a dbus-run-session -- bash -eu <<'SESSION'
"$HOME/.local/bin/shoutkit" &
app=$!
trap 'kill "$app" 2>/dev/null || true' EXIT
window=$(xdotool search --sync --onlyvisible --name '^ShoutKit$' | head -1)
xdotool windowfocus "$window"
test ! -e "$HOME/child"
xdotool key space
until test -s "$HOME/child"; do kill -0 "$app"; sleep 0.1; done
child=$(cat "$HOME/child")
kill -0 "$child"
xdotool key ctrl+q
wait "$app"
trap - EXIT
if kill -0 "$child" 2>/dev/null; then
  kill "$child"
  echo "Player outlived the window" >&2
  exit 1
fi
SESSION
