# Playback parity with ShoutKit mobile

Reuse the playback rules, not the mobile frameworks. The [iOS README][ios] puts
playback policy behind a fakeable engine. Its decisions document [intent-scoped
observations][intent], [separate startup and rebuffer windows][stall], and [a
retry budget that refills only after stable playback][budget]. [Android's
architecture][android] keeps recovery in one policy layer above Media3, with
permanent failures distinguished from retryable ones. Its [verification
pattern][android-verify] runs the policy tests and platform checks together.

## Linux ownership and recovery

- The [playback service](../src/application/playback_service.rs) owns one play
  request: playlist resolution, candidate selection, startup deadline and retry.
  GPUI [keeps the playing station independent of the visible list][desktop] and
  polls presentation state (including mpv's start signal); the [tray][tray] and
  [CLI `--play`][cli] poll the same service's process/retry state, each with its
  own player instance. The desktop and tray expose MPRIS.
- Stop or station switch discards the old request and cancels any playlist read;
  a late result has only the abandoned receiver. The [player adapter][player]
  kills and reaps the old child and gives each mpv process its own start flag, so
  a late marker cannot update its replacement. Quit paths stop the child, and
  the adapter also reaps it on drop.
- mpv's 30-second startup deadline begins at handoff, not at playlist fetch.
  Entries that never play can fall over without spending a retry. After an
  entry is classified as having played, reconnects target it. There are three retries (2, 4,
  8 seconds); for a player with a start signal, the 30-second refill window
  begins when the service observes playback start on that attempt, not at
  handoff. ffplay has no start signal and keeps the process-lifetime heuristic.
  Once a station has played, reconnects that cannot reach it do not count
  against the three: they go on, up to 30 seconds apart, for 10 minutes.
- **Not yet at parity:** the mpv marker is one-shot; a child that stays alive
  after rebuffering is not detected, and that time still counts toward stability.
  Process exit heuristics can mistake a brief audible drop for a startup failure,
  and do not reliably distinguish permanent HTTP failures or a finished broadcast
  from a transient drop. A rebuffer watchdog needs an
  attempt-scoped observation of actual rebuffering, not another startup timer.

## Offline verification

- `cargo test --locked reconnects_are_earned_by_playback_not_connection_time`
  uses a fake player and explicit poll times. A retry that connects slowly and
  then drops shortly after playing exhausts the budget; 30 seconds after start
  earns it back. The test also preserves behavior without a start signal.
- `cargo test --locked --test playlist_resolution --test playback_service_integration --test tray_lifecycle_integration --test quit_signals_integration`
  covers startup stalls, fall-over, playlist cancellation, bounded retries and
  teardown using fake players or loopback fixtures. `cargo fmt --all --check`
  and `cargo clippy --locked --all-targets --all-features -- -D warnings` check
  the Rust code; see [CONTRIBUTING](../CONTRIBUTING.md#test-the-desktop-without-speakers)
  for the packaged GPUI smoke (temporary home and private display/bus, fake mpv).
- The [tray/CLI soak in #50][soak] used synthetic local ICY/MP3, a private bus
  and null audio; it included 100 rapid station switches and checked for
  lingering children. `cargo test --locked station_switch_discards_a_late_playlist_read`
  now asserts the switch race directly: a late playlist read cannot change the
  new station's session. `cargo test --locked play_then_rebuffer_recovers_and_refills_the_budget`
  covers the play-then-rebuffer recovery: a stable drop reconnects with the
  budget refilled rather than exhausting it as a startup failure. The soak
  remains historical evidence for the 100-switch loop itself.

[ios]: https://github.com/cascadiacollections/shoutkit/blob/f8abcbbe0f1844186be4ed775d83dd76067852a5/README.md#architecture
[intent]: https://github.com/cascadiacollections/shoutkit/blob/f8abcbbe0f1844186be4ed775d83dd76067852a5/DECISIONS.md#L2361-L2398
[stall]: https://github.com/cascadiacollections/shoutkit/blob/f8abcbbe0f1844186be4ed775d83dd76067852a5/DECISIONS.md#L177-L181
[budget]: https://github.com/cascadiacollections/shoutkit/blob/f8abcbbe0f1844186be4ed775d83dd76067852a5/DECISIONS.md#L211-L215
[android]: https://github.com/cascadiacollections/shoutkit-android/blob/b2addf701bd5cce405384def67e58b75d59a0bc2/docs/architecture.md#L257-L278
[android-verify]: https://github.com/cascadiacollections/shoutkit-android/blob/b2addf701bd5cce405384def67e58b75d59a0bc2/docs/architecture.md#verification
[desktop]: ../src/desktop/player.rs
[tray]: ../src/ui/tray.rs
[cli]: ../src/ui/cli.rs
[player]: ../src/infrastructure/audio_player.rs
[soak]: https://github.com/KevinTCoughlin/radio-slate/pull/50
