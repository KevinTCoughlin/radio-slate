# Architecture

Three programs share one library: the `radio-slate` command line, its Linux
tray, and the ShoutKit desktop app. Rules that every program must follow live
in the library, so a program only decides how to show them.

## Layers

Each layer may use the ones above it in this table, never the ones below.
[`tests/architecture.rs`](../tests/architecture.rs) fails when one does.

| Layer | What belongs there |
|---|---|
| `crates/shoutkit-core` | Rules shared with the mobile apps: track titles, artwork, the station directory, equalizer, sleep timer. No files, processes or network. |
| `src/domain` | Stations, playback states and errors, and hiding secrets in text. |
| `src/application` | What the app does: playing, reconnecting, reading playlists, choosing an alert. It names what it needs from outside as a trait. |
| `src/infrastructure`, `src/config.rs` | mpv and ffplay, `curl`, files, D-Bus, notifications, logs. Implements those traits. |
| `src/ui`, `src/desktop` | The command line, the tray and the desktop app. They connect the parts and draw. |

The traits are `AudioPlayback` (a player), `StreamResolver` and
`PlaylistSource` (reading playlists) and `StationRepository` (the library).
Each has a fake in the tests. Add a trait when a second implementation or a
fake needs it, not before.

## Rules

- **One owner per process.** `HttpAudioPlayer` owns the player and
  `BoundedFetch` or `CurlPlaylistSource` owns a `curl`. Each kills and reaps
  its child when dropped or finished. Return from `main`; `std::process::exit`
  skips that, so call it only after stopping the player.
- **No async runtime for app logic.** Slow work runs on a named thread and
  reports over a channel. Each program polls `reconcile_playback`, so playback
  changes state on one thread only. Tokio is there for D-Bus alone.
- **Requests go through `CurlRequest`**, which ignores `~/.curlrc` and limits
  redirects, schemes and time.
- **A player problem is not a station problem.** A player that cannot work here
  ends with `PlayerExit::Unusable`, which stops playback at once with an error
  about the player. Everything else is the stream's, and is retried.
- **The app decides when mpv ends**, through `OWN_OPTIONS`. The user's
  `mpv.conf` applies to the rest. mpv does not start with an option it does not
  know, so add only options that the oldest supported mpv has.
- **Errors callers act on are enums** (`PlaybackError`, `StationError`).
  Everything else is `anyhow` with context. Never decide by matching on the
  text of a message.
- **Platform code sits behind a function** that exists on every platform where
  it can, with `cfg` inside it.

## The desktop app

`src/desktop/main.rs` holds the `Desktop` state and what every page shares.
Each feature is an `impl Desktop` block in its own file: `playback`, `library`,
`discover`, `updates`, `appearance` and `support`. `window` starts the app, and
`view` and `settings` draw it. Put new behavior in the file for its feature.

## Considered and left alone

- **More crates.** The desktop dependencies are already behind the `desktop`
  feature, and the layer test costs less than versioning more packages.
- **Another player backend.** mpv decodes the formats radio uses, which
  `tests/audio_formats.rs` checks with each system's usual build, and runs in
  its own process, so a crash in it cannot take the app down. Symphonia 0.6.1 has no HE-AAC, Opus or
  HLS, and plays HE-AAC at half its sample rate without an error.
- **An older minimum Rust version.** `rust-version` follows the pinned
  toolchain, the only version CI tests. These are apps, built with that one.
