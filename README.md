# radio-slate

Radio Slate is an internet radio player with a CLI, the ShoutKit desktop app, and a GTK tray menu on Linux.

![ShoutKit playing Radio Paradise on Fedora](https://raw.githubusercontent.com/KevinTCoughlin/radio-slate/main/docs/assets/shoutkit.png)

## ShoutKit desktop

ShoutKit uses Zed’s GPUI and shares the Radio Slate player and station library.
The default Cargo commands still target the CLI.

### Build from source on Linux

Use Rust 1.100.1 or later and a Wayland or X11 desktop with a Vulkan driver. Install
the dependencies for your distribution, then run the installer as your
regular user.

**Fedora**

```sh
sudo dnf install git gcc pkgconf-pkg-config gtk3-devel libappindicator-gtk3-devel \
  libxkbcommon-x11-devel fontconfig-devel curl mpv
```

**Ubuntu 24.04**

```sh
sudo apt-get update
sudo apt-get install git build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev \
  libxkbcommon-x11-dev libfontconfig-dev curl mpv
```

**Install and launch**

```sh
git clone https://github.com/KevinTCoughlin/radio-slate.git
cd radio-slate
bash scripts/install-shoutkit.sh
~/.local/bin/shoutkit
```

Choose **ShoutKit** in the applications menu on subsequent launches. The
installer leaves the CLI and tray launcher in place. For a temporary run
use `cargo run --locked --features desktop --bin shoutkit`.

### Build from source on Apple silicon or Windows ARM64

Use a native Rust 1.100.1 toolchain (`aarch64-apple-darwin` or
`aarch64-pc-windows-msvc`). macOS needs Xcode command-line tools and Metal;
Windows needs the Visual Studio ARM64 C++ build tools, Windows SDK (including
`fxc.exe`), and Direct3D 11. GTK and D-Bus are not required.

```sh
cargo run --locked --features desktop --bin shoutkit
```

ShoutKit does not download or bundle playback executables. Install **mpv**
(0.32 or newer, recommended) or **ffplay** from a trusted source:

- On Apple silicon, Homebrew’s `mpv` formula installs the executable in
  `/opt/homebrew/bin`, which ShoutKit also checks when launched from Finder.
- On Windows, choose an ARM64 build from a trusted distributor. For example,
  the [mpv installation page](https://mpv.io/installation/) lists shinchiro’s
  Windows builds, which offer `mpv-aarch64-*` archives (not `mpv-dev-*`). Verify
  the download with your distributor or package manager. Put the absolute path
  to the directory containing `mpv.exe` or `ffplay.exe` on your user `PATH`,
  with any DLLs supplied by that distributor beside the player. ShoutKit launches
  the `.exe` directly, not `mpv.com` or a script. Restart ShoutKit after changing
  `PATH`.

Search and playlist resolution use the OS-provided `curl` on macOS and
Windows 11. Do not disable system trust or download protections to run ShoutKit
or its dependencies. The tray, `notify-send` notifications, MPRIS/media keys,
and Unix signal cleanup hooks are Linux-only; on macOS and Windows, stop
playback by closing ShoutKit normally rather than force-quitting the process.

### Install a Linux release bundle

For [releases](https://github.com/KevinTCoughlin/radio-slate/releases) with
a Linux x86-64 ShoutKit bundle, download the archive and `SHA256SUMS` to an
empty directory. The bundle is built on Ubuntu 24.04. It needs a graphics
driver, GLib, XCB, xkbcommon with X11 support, curl and mpv or ffplay.
No Rust toolchain is needed.

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf shoutkit-linux-x86_64.tar.gz
bash shoutkit/scripts/install-shoutkit.sh --prebuilt
```

### Install the Fedora RPM

For a [release](https://github.com/KevinTCoughlin/radio-slate/releases) with a
Fedora 44 x86-64 RPM, download the `.rpm` and its matching `.rpm.sha256` file.
From that directory, verify both filenames match the release version before
installing. For example, for `v0.1.0` with RPM revision `1`:

```sh
sha256sum --check shoutkit-0.1.0-1.fc44.x86_64.rpm.sha256
```

After verification, install the local RPM with `dnf install ./<filename>.rpm`
as an administrator. DNF resolves the runtime dependencies. The upstream RPM
is unsigned and installs only ShoutKit, not the Radio Slate CLI or tray.
If local policy rejects an unsigned RPM, use the source build instead.

### Install a native ARM64 release bundle

When a [release](https://github.com/KevinTCoughlin/radio-slate/releases) includes
native bundles, download the ZIP and its matching `.sha256` file. For a given
release `vX.Y.Z`:

- **macOS 15+ on Apple silicon:** `shoutkit-vX.Y.Z-macos-arm64.zip`. Verify it
  with `shasum -a 256 -c shoutkit-vX.Y.Z-macos-arm64.zip.sha256`, extract, and
  open `ShoutKit.app`. The bundle is not Developer ID signed or notarized.
- **Windows 11 ARM64:** `shoutkit-vX.Y.Z-windows-arm64.zip`. Compare
  `(Get-FileHash .\shoutkit-vX.Y.Z-windows-arm64.zip -Algorithm SHA256).Hash`
  with the first field in the `.sha256` file, extract the ZIP, and open
  `ShoutKit\shoutkit.exe`. The executable is not Authenticode signed.

These are portable archives, not installers. Neither includes mpv or ffplay;
see the [runtime setup above](#build-from-source-on-apple-silicon-or-windows-arm64).
Keep OS security protections enabled. If the system or local policy rejects
an unsigned build, use the source build instead.

### Listen

- **Discover** starts silent with eight featured stations. Click a station to
  listen. Type to filter locally by name or genre. Enter or Search sends the
  station name to Radio Browser and returns up to 50 matches. Clear the field
  to return to the featured list.
- **Library** shows saved stations. Click a bookmark to add or remove a
  station in the same `radio-slate/stations.json` used by the CLI. The file
  lives under an absolute `$XDG_CONFIG_HOME` if set, otherwise under `~/.config`
  (Linux), `~/Library/Application Support` (macOS), or `%APPDATA%` (Windows).
  Library filtering stays local.
- **Controls** include Space for play or stop, Left and Right for the
  previous and next visible stations, Ctrl+F for search, Escape to leave
  the field and Ctrl+Q to quit (use Command instead of Ctrl on macOS). Use
  the system mixer for volume.
- With mpv, a stream whose playback position stops advancing for 30 seconds
  rejoins using the same reconnect budget as a dropped stream.
- On Linux, desktop and tray share the same MPRIS name. Run one at a time for media
  keys. Closing the desktop stops playback.

For troubleshooting, the dev container, CI, releases and removal, see the
[contributor guide](https://github.com/KevinTCoughlin/radio-slate/blob/main/CONTRIBUTING.md).

## Project layout

- domain: station models and playback rules
- application: playback orchestration and service behavior
- infrastructure: repository, playback adapters, MPRIS D-Bus service, desktop notifications
- ui: CLI and tray entry points
- desktop: ShoutKit GPUI window and station discovery

## Development workflow

```sh
just fmt
just check
just test
just desktop
just verify
just list
```

## Tray mode

```sh
cargo run -- --tray
# or after install
~/.cargo/bin/radio-slate --tray
```

The tray path uses the local AppIndicator/GTK menu for toggling playback and quitting the app.
It also supports lightweight local desktop notifications (`notify-send` when available),
shows station metadata with safe fallback labels, and accepts keyboard/media shortcuts:
- play/pause: `Space`, `P`, `K`, `XF86AudioPlay`, `XF86AudioPause`
- next station: `N`, `XF86AudioNext`

On Linux, `SIGTERM`, `SIGINT` and `SIGHUP` stop playback before ShoutKit, the
tray or `radio-slate --play` exits. The exit status is 128 plus the signal
number (143 for `SIGTERM`). Forced termination is not a clean shutdown.

### MPRIS / media keys

When tray mode starts, radio-slate registers itself on the session D-Bus as
`org.mpris.MediaPlayer2.radio-slate`.  This means:

- **GNOME Shell** displays a "Now Playing" widget in the top bar and on the lock
  screen, showing the station name and play/stop controls.
- **Hardware media keys** (⏯ Play/Pause, ⏹ Stop) are automatically routed
  through the MPRIS interface — no extra key-binding configuration needed.
- **`playerctl`** and other MPRIS clients can control playback:
  ```sh
  playerctl --player radio-slate play-pause
  playerctl --player radio-slate stop
  playerctl --player radio-slate status
  ```

The MPRIS service starts gracefully and falls back to tray-only mode when no
session D-Bus is available (SSH sessions, headless CI, etc.).

### Steam Deck / SteamOS Desktop Mode

Steam Deck support currently targets **Desktop Mode**.

- The existing MPRIS service is the primary integration surface on SteamOS, so
  KDE media controls, `playerctl`, and other MPRIS-aware clients can control
  playback once tray mode is running.
- Game Mode is not yet a first-class UI target because it does not reliably
  expose the GTK/AppIndicator tray surface used by the current app.
- The CLI snapshot/output path can serve as a future machine-readable interface
  for a Decky Loader plugin or other Steam Deck-specific frontend.

Install for Desktop Mode with:

```sh
bash scripts/install-steamos.sh
```

This expects Cargo plus either `mpv` or `ffplay` to already be available in
Desktop Mode. It installs the binary with Cargo and writes a desktop launcher
to:

- `~/.local/share/applications/radio-slate.desktop`

To also start the tray automatically on login:

```sh
bash scripts/install-steamos.sh --enable-autostart
```

That additionally writes:

- `~/.config/autostart/radio-slate.desktop`

### Desktop notifications

A brief `libnotify`-style desktop notification is sent whenever playback starts
or stops.  Notifications are silently suppressed when no notification daemon is
running.

Notifications are sent with `notify-send`, one at a time, on a thread of their
own. A slow or stuck notification daemon never holds up the tray, the media
keys or MPRIS. While one notification waits, at most four more are kept and the
rest are dropped.

### PipeWire / PulseAudio

Audio output is handled by `mpv` (preferred) with an automatic fallback to
`ffplay`. Playlist station URLs are read with `curl` first (see
[Playlist stations](#playlist-stations)).  Both players use the system audio stack transparently, so
PipeWire and PulseAudio environments are supported out of the box.

### mpv versions

radio-slate needs **mpv 0.32 or newer**, the oldest version tested. The
[30-second start limit](#playlist-stations) waits for a line that mpv prints
once playback starts (`--term-playing-msg` at the `term-msg` log level).

These versions were tested on 2026-12-16 with each distribution's own mpv
package, run in a container. Each test used radio-slate's exact mpv arguments
plus `--ao=null --vo=null`, against a local HTTP stream in MP3 and in Ogg.
Every version accepted all the arguments. Each printed the start line within
0.25 s of launch, and printed nothing for a stream that never sent
audio or a connection that was refused.

Since then radio-slate also passes `--demuxer-max-back-bytes=0`, so mpv does
not keep audio it has already played. On an endless stream that buffer only
grows. The option is in mpv 0.32's manual, but the versions below were not
tested with it again.

| Distribution | mpv |
|---|---|
| Ubuntu 20.04 | 0.32.0 |
| Ubuntu 22.04 | 0.34.1 |
| Debian 12 | 0.35.1 |
| Ubuntu 24.04 | 0.37.0 |
| Fedora 45 | 0.41.0 |
| Arch Linux (SteamOS proxy) | 0.42.0 |

SteamOS's package repositories carry mpv 0.35.1 (3.5), 0.37.0 (3.6),
0.39.0 (3.7), 0.40.0 (3.8) and 0.41.0 (3.9, 3.10), all within the tested
range.

## Playlist stations

A station URL may point to a playlist rather than a stream: `.pls`, `.m3u`,
`.xspf` or `.asx` (also `.wax` and `.wvx`). Before playing such a station,
radio-slate reads the playlist and gives the player its entries in order,
with the same rules as the other ShoutKit apps:

- Before anything has played, a stream that fails moves on to the next entry
  without spending a reconnect. After the last entry, one reconnect tries the
  list again. Once an entry has played, a dropped stream reconnects to that
  entry only. There are 3 reconnects per play, 2, 4 and 8 seconds apart.
  With mpv, the 30-second window to earn them back starts when radio-slate
  sees playback begin, not when it hands off the stream. With ffplay it
  uses the process lifetime. When retries run out, playback stops with an
  error naming the station (the CLI exits 1; the tray shows a notification).
- A stream that has not started 30 seconds after mpv was given it counts as
  one mpv could not open. The 30 seconds start at each hand-off to mpv, not
  when the playlist read began. (ffplay cannot say when it starts, so it gets
  no such limit.)
- Stopping, or switching stations, while a playlist is being read closes that
  request at once.
- Logins, tokens and key-like path segments in station URLs are left out of
  what other programs see (MPRIS `xesam:url`) and out of warnings.
- Nested playlists are followed two levels deep. At most 5 entries are tried,
  a body may be at most 64 KiB, and the whole read must finish within 10 s.
- Only `http` and `https` entries with a host and no credentials are played.
  Relative entries resolve against the playlist's URL after redirects.
- HLS (`.m3u8`, or a body with `#EXT-X-` tags) is never read as a plain list:
  mpv and ffplay play it themselves.
- A URL whose name says nothing about its type (`/listen`) is played as it is.
  It is read as a playlist once, only if the player could not play it.

Playlists are fetched with `curl` (HTTPS, redirects and proxies with the
system's certificates). Without `curl`, or when a playlist cannot be read, the
station's own URL goes to the player, as before; mpv can read PLS and M3U
itself.

## Local install

```sh
cargo install --path . --locked
~/.cargo/bin/radio-slate --play
~/.cargo/bin/radio-slate --list --format json
```

## Sponsor

If you want to support ongoing Linux desktop tooling and open-source maintenance, sponsor the project via GitHub Sponsors:

- https://github.com/sponsors/kevintcoughlin

## Fedora install helper

Clone the repository, then run the Fedora helper:

```sh
git clone https://github.com/KevinTCoughlin/radio-slate.git
cd radio-slate
bash scripts/install-fedora.sh
```

The script installs the Fedora build/runtime prerequisites (`cargo`, `mpv`, `curl`, GTK/AppIndicator and GPUI development headers), then installs the binary into `~/.cargo/bin`.

## Ubuntu / WSL install helper

For Ubuntu (including WSL2 Ubuntu), first clone the repository, then run:

```sh
git clone https://github.com/KevinTCoughlin/radio-slate.git
cd radio-slate
bash scripts/install-ubuntu.sh
```

The helper installs apt prerequisites (`build-essential`, `clang`, `ffmpeg`,
GTK/AppIndicator development headers, `mpv`) and bootstraps Rust via `rustup`
if `cargo` is missing.

### WSL notes

- **CLI playback** works in standard WSL2 shells.
- **Tray mode** (`--tray`) needs a Linux GUI session. On Windows 11, that
  means WSLg enabled; otherwise use CLI mode.
- **MPRIS/media keys** depend on a desktop session D-Bus and may be unavailable
  in headless WSL terminals.

## GitHub Pages site

The [project site](https://kevintcoughlin.github.io/radio-slate/) is deployed from `docs/` by `.github/workflows/pages.yml`.

## Containerized build

```sh
podman build -t radio-slate .
podman run --rm -it localhost/radio-slate --list --format json
```

The final container runs the CLI. The development container targets the earlier toolchain stage. Run interactive GPUI or GTK sessions on the host.

## Default station

The CLI and tray seed a new library with KEXP. ShoutKit opens Discover on Radio Paradise.

```text
https://kexp.streamguys1.com/kexp160.aac
```

## Editor support

- Zed: `.zed/settings.json` includes rust-analyzer and format-on-save defaults.
- Rust toolchain: the project uses Rust 2024 and pins Rust 1.100.1 via `rust-version`.
