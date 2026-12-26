# Changelog

Changes that people who use ShoutKit or Radio Slate will notice. Versions
follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Added

- ShoutKit can install updates itself on macOS and Linux, from Settings > About.
  With Include Pre-releases / Nightly on, it also offers nightly builds.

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
