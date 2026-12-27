# Radio Slate & ShoutKit — Agent Instructions

## Workspace Overview

Cargo workspace (Rust `1.100.1`, edition `2024`, pinned in `rust-toolchain.toml`):

- Root crate (`radio-slate`): CLI (`radio-slate`), Linux tray, and optional GPUI desktop app (`shoutkit`, enabled with `--features desktop`).
- `crates/shoutkit-core`: Platform-neutral core (ICY metadata, artwork lookup, station directory, equalizer, sleep timer). Must not touch files, processes, or the network.
- `crates/shoutkit-core-ffi`: UniFFI bindings (`publish = false`) for Apple/Android targets.

## Architecture & Invariants

Read `docs/architecture.md` before adding modules or moving code across layers. `tests/architecture.rs` enforces strict top-down dependencies:

`crates/shoutkit-core` -> `src/domain` -> `src/application` -> `src/infrastructure` & `src/config.rs` -> `src/ui` & `src/desktop`

Key rules to preserve:

- **Zero unsafe code**: `unsafe_code = "forbid"` at the workspace level.
- **Strict Clippy lints**: No `unwrap()`, `expect()`, `dbg!()`, `todo!()`, or `unimplemented!()` in production code (tests allow `unwrap`/`expect`/`dbg!` via `clippy.toml`).
- **One owner per child process**: `HttpAudioPlayer` owns the player process; `BoundedFetch`/`CurlPlaylistSource` owns `curl`. Kill and reap children on drop/finish. Do not call `std::process::exit` before stopping the player.
- **No async runtime for app logic**: Slow work runs on named threads over channels; `reconcile_playback` mutates state on a single thread. Tokio is used only for Linux D-Bus.
- **Networking**: Route HTTP requests through `CurlRequest` (ignores `~/.curlrc`, bounds redirects, schemes, and timeouts).
- **Errors**: Use typed enums (`PlaybackError`, `StationError`) for errors callers branch on; use `anyhow` with context otherwise. Never match on error message text.
- **Platform code**: Keep platform-specific logic inside shared functions with internal `cfg` gates where possible.
- **Desktop modules**: `src/desktop/main.rs` holds `Desktop` state; put feature behavior in its dedicated `impl Desktop` file (`playback`, `library`, `discover`, `updates`, `appearance`, `support`, `window`, `view`, `settings`).

## Build, Test & Verification

- **Full CI check**: `just verify` (runs `cargo fmt --all --check`, `shellcheck scripts/*.sh`, `cargo clippy --workspace --locked --all-targets --all-features -- -D warnings`, `cargo test -p shoutkit-core --locked`, and `cargo test --workspace --locked --all-features`).
- **Default features & dependency policy**: Also run `cargo test --locked` and `cargo deny --all-features check` when touching feature gates or dependencies.
- **Dependency changes**: Run `just licenses` and commit updated `assets/LICENSES-THIRD-PARTY.txt`.
- **Workflow changes**: Validate `.github/workflows/*.yml` with `actionlint`.
- **Safe local runs**: Prefix manual CLI/desktop runs with `XDG_CONFIG_HOME="$(mktemp -d)"` so you do not mutate the user's shared station library.
