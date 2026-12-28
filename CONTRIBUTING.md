# Developing Radio Slate and ShoutKit

## Start a checkout

Follow the [Linux prerequisites](README.md#build-from-source) and install Rust
1.101.0 with rustfmt and Clippy. CI uses that version. Open the repository
root in Antigravity IDE, VS Code, or Zed. Both `.vscode/settings.json` and
`.zed/settings.json` enable all Cargo features and Clippy on save, and
`AGENTS.md` documents the workspace rules for coding agents. The dev container
uses the Dockerfile's `development` stage, including Rust, GTK, X11, Mesa and
the virtual display tools. The final image runs only the CLI.

```sh
cargo run --locked -- --list --format json
cargo run --locked --features desktop --bin shoutkit
```

For a throwaway library, prefix the command with `XDG_CONFIG_HOME="$(mktemp -d)"`.
The default library is shared with the tray and CLI. Avoid concurrent edits
from different processes. Add a custom station before launch with
`cargo run --locked -- --add-station URL --name NAME`.

Read [Architecture](docs/architecture.md) before adding a module or moving code
between layers.

## Verify changes

Run `just verify` for formatting, shell lint, Clippy and the full feature suite.
See [Playback parity](docs/playback-parity.md) for playback ownership, recovery
rules and focused offline checks. Use the following commands to cover the
default feature set and dependency policy too.

```sh
cargo fmt --all --check
shellcheck scripts/*.sh
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
cargo test --locked --all-features
cargo deny --all-features check
```

For smaller local builds, set `CARGO_PROFILE_DEV_DEBUG=0`. Run
`actionlint` after editing a workflow. Keep the release and CI system
dependencies in sync with the installer helpers and the dev container.

### Test the desktop without speakers

On Ubuntu, install `desktop-file-utils dbus-daemon mesa-vulkan-drivers
fonts-dejavu-core xauth xdotool xvfb`. On Fedora use `desktop-file-utils
dbus-daemon mesa-vulkan-drivers xorg-x11-xauth xdotool xorg-x11-server-Xvfb`.
Run `just smoke-desktop` or the following from the repository root.

```sh
cargo build --locked --features desktop --bin shoutkit --target-dir target
bash scripts/package-shoutkit.sh target/debug/shoutkit target/shoutkit-smoke.tar.xz
bash scripts/smoke-desktop.sh target/shoutkit-smoke.tar.xz
```

The smoke test extracts a locally built archive, installs into a temporary
home, validates the launcher, then runs under Xvfb and a private session bus.
A fake mpv records its PID and emits the start marker. The test checks that
Space starts the child and quitting reaps it. It makes no station requests.

Also test on a Linux desktop before shipping. Play a featured stream,
switch during connection, save a search result and reopen the app. Confirm
the bookmark survived, playback stayed stopped at launch, and closing during
playback stopped audio. Check media keys with the tray closed.

## Audio format tests

The [Audio formats workflow](.github/workflows/audio-formats.yml) plays MP3,
AAC, HE-AAC v1 and v2, Vorbis, Opus, FLAC and HLS through a real `mpv` on
Fedora, Ubuntu, macOS and Windows, and checks the sound that comes out. A
decoder without HE-AAC plays such a station dull or in mono with no error, so
starting to play is not enough. It also runs weekly, because the packaged
builds of mpv change on their own.

To run it with your own `mpv`:

```sh
cargo test --locked --test audio_formats -- --ignored --nocapture
```

The recordings and how they were made are in
[tests/fixtures/audio](tests/fixtures/audio/README.md).

## Native macOS and Windows validation

The [Native ARM64 workflow](.github/workflows/native-arm64.yml) uses Apple
silicon, Windows 11 ARM64 and Windows x64 runners. It runs release-profile tests, opens a
GPUI window with a fake `mpv`, and checks that closing the window stops the
child. This does not test speakers or live stations. The audio format tests
below cover real decoding.

Release and nightly builds use the full release profile from `Cargo.toml`.
Pull request checks, and the tests themselves, use quicker settings, because
whole-program optimization adds several minutes to each build of the app.

To repeat the offline window test in a native graphical session, set
`SHOUTKIT_NATIVE_SMOKE=1` and run
`cargo test --locked --release --features desktop --test native-desktop-smoke`.
The fixture uses a temporary directory and does not edit your library.

The resulting workflow artifacts contain the versioned ZIPs and individual
`.sha256` files; they are not published releases. Release publication requires
both native jobs, the Linux build, and the Fedora RPM build and smoke test to
pass for a tag on `main` history. Use a `v<version>` tag matching `Cargo.toml`
only after review and merge.

## Troubleshooting and removal

- If linking fails on `xkbcommon-x11`, install the X11 development package
  listed in the README. The base xkbcommon package alone is insufficient.
- For a blank window, run `~/.local/bin/shoutkit` in a terminal in the same
  graphical session. Check the graphics driver. With XWayland available,
  try `env -u WAYLAND_DISPLAY ~/.local/bin/shoutkit` to isolate Wayland issues.
- If a station stays on Connecting, try another featured station and check
  `mpv --version`. Search and playlist resolution require curl. The terminal
  and the desktop launcher may inherit different PATH values.
- To uninstall, remove `~/.local/bin/shoutkit` and the three installed entries
  `applications/shoutkit.desktop`, `icons/hicolor/scalable/apps/shoutkit.svg`
  and `doc/shoutkit/` under `XDG_DATA_HOME` (default `~/.local/share`).
  Keep the shared station library if you still use Radio Slate. To remove your
  data too, delete the folders listed under
  [Settings & Files](README.md#settings--files).

## Delivery

Pull requests run CI. Changes under `docs/` deploy to GitHub Pages after merge.

After changing dependencies, run `just licenses` and commit
`assets/LICENSES-THIRD-PARTY.txt`. Every download includes it, and the Release
workflow does not publish while it is out of date.

Use the Release workflow's manual dispatch on a branch to rehearse packaging
and verify checksums without creating a release. Download the
`radio-slate-verified-release-assets-<attempt>` artifact. In that directory,
run `sha256sum --check SHA256SUMS` for the Linux CLI and desktop archives and
Cargo source package, and `sha256sum --check -- *.sha256` for the macOS and Windows ZIPs
and the Fedora RPM. A push of a matching `v*` tag publishes the same verified
set of files to GitHub Releases.

### Sign and notarize the macOS app

Release and nightly builds are signed with Developer ID and notarized once
these [repository secrets](https://docs.github.com/actions/security-guides/using-secrets-in-github-actions)
exist. Until then the app is signed ad hoc, and macOS refuses to open a
downloaded copy unless the user allows it in Privacy & Security settings. Pull
requests never use the secrets.

| Secret | Value |
|---|---|
| `MACOS_CERTIFICATE_P12` | A Developer ID Application certificate with its private key, exported from Keychain Access as `.p12`, then `base64 -i certificate.p12` |
| `MACOS_CERTIFICATE_PASSWORD` | The password chosen for that export |
| `MACOS_NOTARY_KEY` | The text of an App Store Connect team API key (`.p8`) |
| `MACOS_NOTARY_KEY_ID`, `MACOS_NOTARY_ISSUER` | The key ID and issuer ID shown beside that key |

Rehearse with the Release workflow's manual dispatch before pushing a tag.

### Fedora RPM validation

The [Fedora RPM workflow](.github/workflows/fedora-rpm.yml), also called by the
Release workflow, builds ShoutKit from source on Fedora 44 x86-64 and installs
it with DNF in a fresh container. It verifies the installed files and runs the
offline Xvfb smoke test as a regular user, using fake `mpv` and `curl`
processes. This covers the window, playback child lifecycle, and search
cancellation; it is not a real audio, hardware graphics, or Wayland test.

To reproduce the build in a disposable Fedora 44 x86-64 container with a Git
checkout, install the tools and Rust 1.101.0 as in the workflow. Fedora 44's
own cargo package is older than that pin. Then run
`bash packaging/fedora/build-rpm.sh dist` from the checkout.
It builds the checked-out commit in a temporary directory and downloads locked
Cargo dependencies. The RPM is an upstream package, not a submission to the
Fedora repositories.

The RPM owns `/usr/bin/shoutkit`, the system launcher and icon, and the
license notices. It leaves the CLI, tray, and shared user library alone.
A previous per-user tarball installation may still shadow the system launcher
or executable, so use a fresh container for validation.
