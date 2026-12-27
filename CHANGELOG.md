# Changelog

Changes that people who use ShoutKit or Radio Slate will notice. Versions
follow [Semantic Versioning](https://semver.org/).

## 0.5.1 (2026-12-27)

### Changed

- Faster station library startup, bulk imports, directory searches, audio-level
  analysis, and station switching across the CLI, core library, and ShoutKit
  desktop app, with lower idle polling overhead and cleaner artwork memory
  handling when closing the window.
- Opening Settings loads audio backend checks and startup-item status in the
  background instead of pausing the window.

### Fixed

- Diagnostic logs now also redact credentials placed before a URL, URLs
  preceded by punctuation or prefixes, and JSON `Authorization` headers.
- Streams whose combined title field contains only repeated separators (such as
  `" - - "`) now fall back to separate track and artist tags.
- Station names containing numbers or status words no longer trigger misleading
  playback error hints, and switching stations cancels pending `mpv` IPC
  retries immediately.

## 0.5.0 (2026-12-27)

### Added

- A persistent left sidebar for switching views and tuning Saved, Recent or
  featured Picks stations from anywhere in ShoutKit, with a quick filter,
  one-click playlist import and a theme switcher.
- Copy Track and Apple Music links on Now Playing when a station announces a
  song, and country and bitrate details on stations where known.

### Changed

- Inverted the ShoutKit window: navigation and your station dial now sit in a
  left rail, Now Playing is a calm centered stage on the right, and a compact
  player bar docks at the bottom while browsing Discover, Library, Recent or
  Settings, using a warmer light and dark palette.
- Downloads are smaller, and so are the installed apps.
- The Linux downloads are now `.tar.xz` files, which are smaller still.
  ShoutKit 0.4.0 on Linux cannot install them itself, so get 0.5.0 from the
  release page.

### Fixed

- Streams that send a blank or separator-only combined title field now fall
  back to separate track and artist tags.
- Saving stations keeps distinct numeric suffixes in station IDs.

## 0.4.0 (2026-12-26)

### Added

- ShoutKit can install updates itself on macOS and Linux, from Settings > About.
  With Include Pre-releases / Nightly on, it also offers nightly builds. Copies
  that it cannot replace, like the Fedora RPM, link to the release instead.
  Version 0.3.0 cannot do this yet, so get 0.4.0 from the release page.

### Changed

- A station that has played keeps reconnecting for about 10 minutes when it
  cannot be reached, instead of giving up after about 15 seconds.
- Your `mpv.conf` still sets things like the sound device, but no longer
  decides when a stream starts or ends. Scripts in your mpv `scripts` folder
  are not loaded. See "Listening & Controls" in the README.

### Fixed

- When mpv crashes, cannot run or finds no sound device, you are told so at
  once. Before, playback stopped without a word or the station was blamed.
- A station that is offline fails without first running yt-dlp.
- Stations on older SHOUTcast servers are no longer taken for unreachable.
- Now Playing and the listening history no longer show the name of the stream's
  file as a track when the station sends no title.
- Track titles that contain quotes, or that come without an artist, are read
  correctly more often.
- The bitrate guessed from a station's address ignores its port and the part
  after `#`.

## 0.3.0 (2026-12-26)

### Added

- ShoutKit has a new design, with readable contrast in both themes, full
  keyboard control, mute, and undo when you remove a station.
- With mpv, volume, mute and equalizer changes apply without interrupting the
  station. Equalizer presets also work with ffplay.
- ShoutKit says at launch when no player is installed, and how to get one.
- `radio-slate --version`, and a description for every option in `--help`.
- A Windows download for x64 (Intel and AMD) computers, next to the ARM64 one.
- Every download includes the license notices of the software in it.

### Changed

- The CLI and tray start with the volume, equalizer and default station saved
  in `config.json`. Both warn when the saved volume is 0.
- On macOS, closing the window while a station is playing keeps it playing.

### Fixed

- A mistake in `config.json` no longer costs you your other settings.
- ShoutKit opens and says what happened when it cannot read your library,
  instead of closing without a word.
- Most ShoutKit menu items and shortcuts did nothing while its window was active.
- Stopping `radio-slate` or ShoutKit with a signal on macOS also stops mpv.
- `nohup radio-slate --play` keeps playing after you log out (Linux).
- `radio-slate --list | head` no longer ends in a crash message.
- The Windows app starts without the Visual C++ runtime installed.
- Many malformed playlists, station responses and track titles are handled.

## 0.2.0 (2026-12-22)

See the [release page](https://github.com/KevinTCoughlin/radio-slate/releases/tag/v0.2.0).
