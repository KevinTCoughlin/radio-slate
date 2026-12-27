//! What the playback service needs from whatever plays the audio.

use std::time::Instant;

use crate::core::playback::EqualizerPreset;
use crate::domain::{PlaybackError, Station};

/// How a player process that was not stopped by radio-slate ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerExit {
    /// The stream played, then ended or dropped: a reconnect may bring it
    /// back.
    Played,
    /// Nothing played: the stream could not be opened or decoded. A
    /// playlist moves on to its next entry.
    Failed,
    /// Someone else stopped the player (a signal, or mpv's own quit).
    /// Playback stops, as it did before reconnects existed.
    Interrupted,
    /// The player itself does not work here, so another try, or another
    /// station, would end the same way.
    Unusable(PlayerFault),
}

/// Why a player that was found cannot play anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerFault {
    /// It crashed or gave up before it opened the stream, as when a library
    /// it needs is missing.
    CouldNotRun,
    /// It opened the stream and found no sound device to play it on.
    NoSoundDevice,
}

pub trait AudioPlayback {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError>;
    fn stop_playback(&self) -> Result<(), PlaybackError>;

    /// Start `station` from `stream_url`: the station's own URL, or one
    /// entry of the playlist it points to. The default plays a copy of the
    /// station with that URL.
    fn play_stream(&self, station: &Station, stream_url: &str) -> Result<(), PlaybackError> {
        if stream_url == station.url {
            return self.play_station(station);
        }
        let mut entry = station.clone();
        entry.url = stream_url.to_string();
        self.play_station(&entry)
    }

    /// How the last player process ended, once [`AudioPlayback::is_active`]
    /// has returned `false` for it. `None` when it is unknown, which the
    /// playback service reads as a stop, the behaviour before reconnects.
    fn last_exit(&self) -> Option<PlayerExit> {
        None
    }

    /// What the last player process said about a [`PlayerFault`], without
    /// credentials. `None` when it said nothing.
    fn fault_details(&self) -> Option<String> {
        None
    }

    /// Whether the latest stream started playing. Retain that observation
    /// across a natural exit so recovery can distinguish playback time from
    /// process lifetime. `None` when the player cannot tell.
    fn playback_started(&self) -> Option<bool> {
        None
    }

    /// When the player last reported a change in its playback position.
    /// `None` until a position was reported, or when the player cannot report it.
    fn last_playback_progress(&self) -> Option<Instant> {
        None
    }

    /// The latest raw track title reported by the player (e.g. mpv `media-title`
    /// from ICY metadata). `None` when not available or unsupported.
    fn current_track_raw(&self) -> Option<String> {
        None
    }

    /// Monotonic revision bumped whenever [`AudioPlayback::current_track_raw`]
    /// may have changed. Callers can compare this integer before allocating a
    /// cloned title string on steady-state poll ticks.
    fn track_revision(&self) -> u64 {
        0
    }

    /// Configure the active equalizer preset for subsequent stream launches,
    /// and for the running one when [`AudioPlayback::allow_live_sound`] works.
    fn set_equalizer_preset(&self, _preset: EqualizerPreset) {}

    /// Configure the playback volume percentage (`0..=100`), like
    /// [`AudioPlayback::set_equalizer_preset`].
    fn set_volume_percent(&self, _volume_percent: u8) {}

    /// Open a way to change the sound of players started from now on while
    /// they run. Off by default: only an app with sound controls needs it.
    fn allow_live_sound(&self) {}

    /// Whether the running player, if there is one, has the configured
    /// equalizer and volume. Changes reach it in the background, so give them
    /// a moment; if this is still `false`, only a restart applies them.
    fn sound_is_current(&self) -> bool {
        false
    }

    /// Whether a player process is still running.
    ///
    /// Process-backed players reap an exited child with `try_wait` and return
    /// `false`. The default is `true` so fakes with no child leave the
    /// service's playback state unchanged.
    fn is_active(&self) -> bool {
        true
    }
}
