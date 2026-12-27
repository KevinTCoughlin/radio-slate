# ShoutKit · radio-slate

[![CI](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/ci.yml/badge.svg)](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/ci.yml)
[![Release](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/release.yml/badge.svg)](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/release.yml)
[![Nightly](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/nightly.yml/badge.svg)](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/nightly.yml)
[![Coverage](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/coverage.yml/badge.svg)](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/coverage.yml)
[![Fuzz](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/fuzz.yml/badge.svg)](https://github.com/KevinTCoughlin/radio-slate/actions/workflows/fuzz.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**A free internet radio player for macOS, Linux and Windows, with a command line player and a Linux tray. No account, no ads, no analytics.**

[Project Website](https://kevintcoughlin.com/radio-slate/) · [Releases](https://github.com/KevinTCoughlin/radio-slate/releases) · [Nightly Builds](https://github.com/KevinTCoughlin/radio-slate/releases/tag/nightly) · [Playback Parity](docs/playback-parity.md) · [Contributor Guide](CONTRIBUTING.md)

![ShoutKit in the dark theme with the station rail on the left and Radio Swiss Jazz playing Waltz for Debby by Bill Evans Trio on Now Playing](docs/assets/shoutkit-macos.png)

## Highlights

- **ShoutKit Desktop (`shoutkit`)**: GPU-accelerated [Zed GPUI](https://www.gpui.rs/) player for **macOS 15+ (Apple Silicon)**, **Linux (Wayland/X11)**, and **Windows 11 (x64 and ARM64)**, with a persistent left station rail (`Saved`, `Recent`, `Picks`), calm centered `Now Playing` stage, docked compact player bar on secondary views, warm light and dark themes, optional translucent window, full keyboard control, native menus on macOS, and built-in updates on macOS and Linux (`Settings → About`, with opt-in pre-release and nightly builds).
- **Listening Tools**: equalizer presets (`Flat`, `Bass`, `Vocal`, `Treble`), sleep timer (15, 30, 60 or 90 minutes), recent stations and heard tracks, one-click **Copy Track** and **Apple Music** links on `Now Playing` when a station announces a song, station country/bitrate/format details where known, and album artwork from iTunes Search that you can turn off.
- **Native OS Media & File Dialogs**: Control Center / Now Playing on macOS and SMTC on Windows (`souvlaki`), MPRIS D-Bus + desktop notifications on Linux, plus native Open/Save dialogs (`rfd`) for importing `.pls`/`.m3u`/`.m3u8`/`.json` playlists and exporting backups.
- **Shared Core (`crates/shoutkit-core` & `crates/shoutkit-core-ffi`)**: MIT-licensed platform-neutral core with UniFFI Swift and Kotlin bindings powering playlist parsing, ICY track filtering, artwork validation, equalizer presets, Radio Browser search, and timers.
- **Radio Slate CLI & Tray (`radio-slate`)**: Headless CLI playback (`--play`, `--list`, `--status`, `--add-station`, `--import`, `--export`, `--verbose` tracing) and Linux GTK/AppIndicator tray (`--tray`) sharing the same `stations.json` library.

![ShoutKit in the light theme browsing Discover with saved stations in the left rail and the compact player bar docked below](docs/assets/shoutkit-macos-light.png)

## Quick Start

Install **mpv** (0.32 or newer, recommended) or **ffplay** first, then install from source or verify a release artifact.

### macOS (Apple Silicon)

Requires Rust 1.100.1+ (`aarch64-apple-darwin`) and Xcode Command Line Tools.

```sh
brew install mpv
git clone https://github.com/KevinTCoughlin/radio-slate.git
cd radio-slate
bash scripts/install-macos.sh
```

`install-macos.sh` sets `MACOSX_DEPLOYMENT_TARGET=15.0`, tunes locally for your Apple Silicon CPU (`-C target-cpu=native -C link-arg=-Wl,-dead_strip`), signs with your Keychain Developer identity when present (fallback to ad-hoc), and installs `/Applications/ShoutKit GPUI.app` with its own bundle identifier (`io.github.kevintcoughlin.shoutkit.gpui`). Flags: `--fast` (thin LTO), `--portable` (skip `-C target-cpu=native`), `--prebuilt`.

### Linux (Fedora & Ubuntu / WSL2)

Use Rust 1.100.1+ and a Wayland or X11 desktop with a Vulkan driver.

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

Convenience helpers are also included for [Fedora](scripts/install-fedora.sh) (`bash scripts/install-fedora.sh`), [Ubuntu / WSL2](scripts/install-ubuntu.sh) (`bash scripts/install-ubuntu.sh`), and [Steam Deck / SteamOS Desktop Mode](scripts/install-steamos.sh) (`bash scripts/install-steamos.sh [--enable-autostart]`). For a temporary run without installing, use `cargo run --locked --features desktop --bin shoutkit`.

### Windows 11 (Source)

Requires Rust 1.100.1+ (`x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc`), the matching Visual Studio C++ build tools, and the Windows SDK (`fxc.exe`) with Direct3D 11. Place an `mpv.exe` or `ffplay.exe` build directory on your user `PATH` and restart ShoutKit after editing `PATH`:

```sh
cargo run --locked --features desktop --bin shoutkit
```

Search and playlist resolution use OS-provided `curl` on macOS and Windows 11. Do not disable system trust or firewall protections to run ShoutKit or its dependencies.

## Releases & Verification

Three release tracks publish from `.github/workflows/`:

| Channel | Trigger | Artifacts |
|---|---|---|
| **Stable** (`vX.Y.Z`) | Tag matching `Cargo.toml` on `main` | Linux x86-64 CLI & desktop tarballs, Fedora 44 RPM, macOS ARM64 ZIP, Windows x64 and ARM64 ZIPs, `shoutkit-core` `.crate`, `SHA256SUMS` |
| **Alpha** (`vX.Y.Z-alpha.N`) | Prerelease tag on `main` (or manual `workflow_dispatch`) | Same verified matrix, marked GitHub prerelease |
| **Nightly** (`nightly`) | Daily at `06:17 UTC` (when `main` advances) or manual dispatch | Rolling prerelease attached to tag `nightly` |

### Install a Linux release bundle

The Linux downloads need glibc 2.39 or newer, as in Ubuntu 24.04, Debian 13 and Fedora 40. Build from source on older systems.

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xf shoutkit-linux-x86_64.tar.*
bash shoutkit/scripts/install-shoutkit.sh --prebuilt
```

Version 0.4.0 and older come as a `.tar.gz` instead.

### Install the Fedora RPM

Download `shoutkit-<version>-1.fc44.x86_64.rpm` and its `.rpm.sha256` file, verify, then install with DNF (for example, `0.5.1`):

```sh
sha256sum --check shoutkit-0.5.1-1.fc44.x86_64.rpm.sha256
sudo dnf install ./shoutkit-0.5.1-1.fc44.x86_64.rpm
```

The upstream RPM is unsigned and installs only ShoutKit (not the CLI or tray).

ShoutKit does not install updates over the RPM. When Settings > About shows a newer version, choose **Open Release**, download its RPM and install it the same way.

### Install a macOS or Windows release bundle

Download the ZIP and matching `.sha256` file for release `vX.Y.Z`:

- **macOS 15+ Apple Silicon**: verify with `shasum -a 256 -c shoutkit-vX.Y.Z-macos-arm64.zip.sha256`, extract, and open `ShoutKit.app`. The release notes say whether the app is signed and notarized. macOS does not open an unsigned download by itself; the source install above avoids that.
- **Windows 11**: use `windows-x64` on Intel and AMD, `windows-arm64` on ARM. Verify `(Get-FileHash .\shoutkit-vX.Y.Z-windows-x64.zip -Algorithm SHA256).Hash` against `.sha256`, extract, and launch `ShoutKit\shoutkit.exe` (unsigned).

## Listening & Controls

- **Station Rail**: Persistent left sidebar for switching views, filtering and tuning `Saved`, `Recent`, or featured `Picks` stations from anywhere, importing playlists (`+`), and cycling the color theme.
- **Now Playing**: Calm centered stage showing live ICY track info, album cover or station artwork, country and bitrate details, transport controls, volume, equalizer, sleep timer, bookmark toggle, and one-click **Copy Track** and **Apple Music** buttons when a song is announced. A compact player bar docks at the bottom while browsing other views.
- **Discover**: Starts silent with featured and popular stations showing country, bitrate, and stream format details where known. Pick a genre, type to filter the list, or press Enter to search Radio Browser.
- **Saved Library**: Bookmarks live in `radio-slate/stations.json` under `$XDG_CONFIG_HOME` / `~/.config` (Linux), `~/Library/Application Support` (macOS), or `%APPDATA%` (Windows), with one-click playlist import, backup export, and undo when removing a station. Shared across ShoutKit, CLI, and tray.
- **Recent & Tracks**: Switch between recently played stations and heard tracks (select a track to copy its artist and title).
- **Settings**: General (open at login, artwork lookup, listening history, import and backup), Audio (equalizer and sleep timer), Appearance (theme, translucent window, title bar on macOS), Diagnostics, and About (updates and licenses).
- **Shortcuts** (use `Ctrl` for `⌘` on Linux and Windows): `Space` play/stop, `←` / `→` previous/next station, `↑` / `↓` and `Enter` choose from the list, `⌘F` search or filter, `Esc` leave search, `⌘D` save or remove the station, `⌘1` (or `⌘0`) / `⌘2` / `⌘3` / `⌘4` Now Playing, Discover, Saved Library and Recent & Tracks, `⌘,` Settings, `⌘W` close the window, `⌘Q` quit.
- On macOS, closing the window while a station is playing keeps it playing. Click the Dock icon to bring the window back, or quit to stop.
- With `mpv`, volume, mute and equalizer changes apply while the station plays, over a private IPC socket (a named pipe on Windows). With `ffplay`, or if `mpv` does not answer, the station reconnects once to apply them.
- With `mpv`, a stream whose playback position stalls for 30 seconds reconnects using the same backoff budget (3 retries at 2s, 4s, 8s; reset after 30s of stable playback).
- A station that has played and then cannot be reached is tried for about 10 minutes, at most 30 seconds apart, so a router restart does not end playback.
- Your `mpv.conf` still applies, so it is the place to choose a sound device (`audio-device=...`, from `mpv --audio-device=help`). ShoutKit overrides only what decides whether a stream starts or ends: `idle`, `keep-open`, `loop-file`, `loop-playlist`, `pause`, `mute`, `force-window` and `ytdl`, plus `input-media-keys` on macOS and Windows. It does not load your `scripts` folder; to run a script anyway, name it in `mpv.conf` with `script=/path/to/script.lua`.

## Settings & Files

ShoutKit saves what you change in its Settings to `config.json`, a plain JSON file you can also edit by hand. The CLI and tray read it when they start. Quit ShoutKit before editing, because it writes the whole file whenever a setting changes.

| Files | Linux | macOS | Windows |
|---|---|---|---|
| `config.json`, `stations.json` | `~/.config/radio-slate/` | `~/Library/Application Support/radio-slate/` | `%APPDATA%\radio-slate\` |
| `state.json` (history), `popular-cache.json`, `logs/shoutkit.log` | `~/.local/state/radio-slate/` | same folder | same folder |

An absolute `XDG_CONFIG_HOME` or `XDG_STATE_HOME` replaces the first or second location on every platform. **Settings → Diagnostics** shows the folders in use.

| Key | Default | Used by | Meaning |
|---|---|---|---|
| `volume_percent` | `70` | all | Volume from 0 to 100. The CLI and tray have no volume control, so 0 plays silently there |
| `equalizer_preset` | `"normal"` | all | `"normal"` (Flat), `"bass_boost"`, `"vocal"` or `"treble"` |
| `default_station_url` | KEXP | CLI, tray | Stream URL of the saved station to start with. The built-in KEXP URL means the first station in your library |
| `tray_autoplay` | `false` | tray | Start playing when the tray starts |
| `tray_icon` | `"audio-x-generic"` | tray | Icon theme name for the tray |
| `fetch_album_artwork` | `true` | ShoutKit | Look up artwork with iTunes Search |
| `appearance` | `"system"` | ShoutKit | `"system"`, `"light"` or `"dark"` |
| `window_glass` | `true` on macOS and Windows, `false` on Linux | ShoutKit | Translucent window |
| `hide_titlebar` | `false` | ShoutKit | Hide the title bar (macOS) |
| `include_prereleases` | `false` | ShoutKit | Include prereleases and nightly builds when checking for updates |

Keys you leave out use their defaults. If the file cannot be read, the apps say so and use the defaults. ShoutKit then keeps your version as `config.json.bak` before saving a new one. Set `RUST_LOG` (for example `RUST_LOG=radio_slate=debug`) for more detailed logs.

## CLI & Linux Tray

```sh
cargo install --path . --locked
radio-slate --play
radio-slate --list --format json
radio-slate --add-station https://stream.radioparadise.com/mp3-192 --name "Radio Paradise" --genre Eclectic
radio-slate --import stations.m3u
radio-slate --export backup.json
radio-slate --play --verbose
radio-slate --version
radio-slate --tray   # Linux GTK/AppIndicator tray
```

### Linux Desktop Integration & SteamOS

- **MPRIS / media keys**: Tray mode registers `org.mpris.MediaPlayer2.radio-slate` (`playerctl --player radio-slate play-pause`), plus `notify-send` alerts and `SIGTERM`/`SIGINT`/`SIGHUP` graceful cleanup (status `128 + signal`). Run one desktop or tray instance at a time for MPRIS ownership.
- **Steam Deck / SteamOS**: Supported in Desktop Mode via `bash scripts/install-steamos.sh [--enable-autostart]`.
- **WSL notes**: CLI playback works in WSL2 shells; tray mode requires WSLg.

## Shared Core & Bindings

- `crates/shoutkit-core`: `#[forbid(unsafe_code)]`, MIT-licensed core library covering ICY metadata filtering, HTTP URL & HTML-body artwork guards, iTunes Search URL/cache helpers, FFT audio levels, equalizer gain tables, sleep timers, and Radio Browser parsing.
- `crates/shoutkit-core-ffi`: [UniFFI](https://mozilla.github.io/uniffi-rs/) bindings with `scripts/build-apple-xcframework.sh` (macOS/iOS/tvOS/watchOS XCFramework) and `scripts/build-android-bindings.sh` (Android `.so` + Kotlin bindings).

## Workspace Layout & Quality Gates

- `crates/shoutkit-core`: shared platform-neutral library
- `crates/shoutkit-core-ffi`: UniFFI C/Swift/Kotlin bindings
- `src/domain`, `src/application`, `src/infrastructure`, `src/ui`, `src/desktop`: workspace application, adapters, CLI/tray, and ShoutKit GPUI app
- `fuzz/`: 7 `libFuzzer` harnesses including `arbitrary`-driven `PlaybackService` state-machine fuzzing

```sh
just fmt
just check
just test
just verify        # fmt, shellcheck, clippy -D warnings, core + workspace tests
just lint-ci       # actionlint across .github/workflows
just fuzz-check    # offline compile check for all fuzz targets
just smoke-desktop # offline Xvfb + fake mpv lifecycle test (Linux)
```

For full contributor setup, dev container usage, Fedora RPM reproduction, and uninstallation steps, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Playlist & mpv Compatibility

Supports `.pls`, `.m3u`, `.xspf`, and `.asx`/`.wax`/`.wvx` playlists (nested up to 2 levels, max 5 entries, 64 KiB cap, 10s budget, credential redaction; HLS `.m3u8` / `#EXT-X-` streams pass directly to the player). Requires **mpv 0.32 or newer** (tested from Ubuntu 20.04 `mpv 0.32.0` through Arch `0.42.0`). See [README release history and CONTRIBUTING.md](CONTRIBUTING.md) for troubleshooting.

## Container & Sponsor

```sh
podman build -t radio-slate .
podman run --rm -it localhost/radio-slate --list --format json
```

Support ongoing open-source development via [GitHub Sponsors](https://github.com/sponsors/kevintcoughlin). MIT License — see [LICENSE](LICENSE).
