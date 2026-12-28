#!/usr/bin/env bash
# Exercise the packaged launcher in a private X display with no audio or network.
set -euo pipefail
input=${1:?provide a ShoutKit archive or --installed for an installed RPM}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config"
export XDG_STATE_HOME="$work/state" XDG_CACHE_HOME="$work/cache" XDG_RUNTIME_DIR="$work/run"
# Avoid a background shader-cache writer racing the cleanup of the private cache.
export MESA_SHADER_CACHE_DISABLE=true
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
mkdir -m700 "$HOME" "$XDG_RUNTIME_DIR" "$work/fakes"
export PATH="$work/fakes:$PATH"
cat > "$work/fakes/mpv" <<'PLAYER'
#!/usr/bin/env bash
echo $$ > "$HOME/child"
echo radio-slate:playback-started
exec sleep 60
PLAYER
cat > "$work/fakes/curl" <<'DIRECTORY'
#!/usr/bin/env bash
url=
while (($#)); do
  if [[ "$1" == --url ]]; then url=$2; fi
  shift
done
case "$url" in
  */json/stations/search*)
    echo $$ > "$HOME/search-child"
    exec sleep 60
    ;;
  */json/stations/topclick*)
    echo '[]'
    exit 0
    ;;
  *)
    exit 22
    ;;
esac
DIRECTORY
chmod +x "$work/fakes/mpv" "$work/fakes/curl"
if [[ "$input" == --installed ]]; then
  binary=/usr/bin/shoutkit
  data=/usr/share
  grep -Fx "Exec=$binary" "$data/applications/shoutkit.desktop"
else
  tar -xf "$input" -C "$work"
  bash "$work/shoutkit/scripts/install-shoutkit.sh" --prebuilt
  binary="$HOME/.local/bin/shoutkit"
  data="$XDG_DATA_HOME"
  cmp "$binary" "$work/shoutkit/bin/shoutkit"
  test -s "$data/doc/shoutkit/LICENSES-THIRD-PARTY.txt"
fi
desktop-file-validate "$data/applications/shoutkit.desktop"
test -s "$data/icons/hicolor/scalable/apps/shoutkit.svg"
timeout 45s xvfb-run -a dbus-run-session -- bash -eu -s -- "$binary" <<'SESSION'
"$1" &
app=$!
cleanup() {
  kill "$app" 2>/dev/null || true
  if test -s "$HOME/search-child"; then
    kill "$(cat "$HOME/search-child")" 2>/dev/null || true
  fi
}
trap cleanup EXIT
wait_for_search() {
  until test -s "$HOME/search-child"; do kill -0 "$app"; sleep 0.1; done
  search_child=$(cat "$HOME/search-child")
  kill -0 "$search_child"
}
window=$(xdotool search --sync --onlyvisible --name '^ShoutKit$' | head -1)
xdotool windowfocus "$window"
test ! -e "$HOME/child"
xdotool key space
until test -s "$HOME/child"; do kill -0 "$app"; sleep 0.1; done
child=$(cat "$HOME/child")
kill -0 "$child"

# ShoutKit starts on Now Playing, where Ctrl+F filters the left rail.
# Switch to Discover (Ctrl+2) so Ctrl+F focuses the directory search input.
xdotool key ctrl+2
xdotool key ctrl+f
xdotool type jazz
xdotool key Return
wait_for_search
xdotool key ctrl+f
xdotool type fm
for _ in {1..30}; do
  if ! kill -0 "$search_child" 2>/dev/null; then break; fi
  sleep 0.1
done
if kill -0 "$search_child" 2>/dev/null; then
  echo "Directory request outlived its query" >&2
  exit 1
fi

rm "$HOME/search-child"
xdotool key Return
wait_for_search
xdotool key ctrl+q
wait "$app"
if kill -0 "$search_child" 2>/dev/null; then
  echo "Directory request outlived the window" >&2
  exit 1
fi
trap - EXIT
if kill -0 "$child" 2>/dev/null; then
  kill "$child"
  echo "Player outlived the window" >&2
  exit 1
fi
SESSION
