//! Playing stations: the transport, sound, sleep timer, live track and system
//! media controls.

use std::time::{Duration, Instant};

use gpui::{ClipboardItem, Context, ScrollStrategy, Window};
#[cfg(target_os = "linux")]
use radio_slate::infrastructure::MprisCommand;
use radio_slate::{
    application::classify_playback_error,
    core::playback::{EqualizerPreset, SleepTimer},
    domain::{PlaybackError, PlaybackState, Station},
};

#[cfg(any(target_os = "macos", windows))]
use super::media_controls::MediaCommand;
use super::{Desktop, Tab};

/// How long the player gets to take a sound change while it plays. If it does
/// not, the stream restarts, once for a whole burst of changes.
pub(super) const SOUND_SETTLE_TIME: Duration = Duration::from_millis(400);

/// Where Unmute goes when the last volume is not known: nobody likes a shock.
pub(super) const QUIET_VOLUME: u8 = 30;

pub(super) fn slider_percent(value: f32) -> u8 {
    // In range and rounded, so the cast cannot truncate.
    value.round().clamp(0., 100.) as u8
}

impl Desktop {
    pub(crate) fn playback_state_label(&self) -> &'static str {
        match self.state {
            PlaybackState::Stopped => "Stopped",
            PlaybackState::Buffering(_) => "Connecting",
            PlaybackState::Playing(_) => "Playing",
        }
    }

    #[cfg(all(test, any(target_os = "macos", windows)))]
    #[allow(
        dead_code,
        reason = "only used by the separate native-desktop-smoke harness"
    )]
    pub(crate) fn playing(&self) -> bool {
        matches!(self.state, PlaybackState::Playing(_))
    }

    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_playing(!self.player.active(), cx);
    }

    pub(super) fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        self.sound_change_due = None;
        let result = if playing {
            let station = self.player.current.clone();
            let res = self.player.play(station.clone());
            if res.is_ok() {
                self.record_recent(&station, cx);
            }
            res
        } else {
            // A timer left running would cut off whatever plays next.
            self.set_sleep_timer_minutes(0, cx);
            self.last_track_revision = 0;
            self.last_raw_track = None;
            self.now_playing = None;
            self.artwork_manager.clear_album_art();
            self.player.stop()
        };
        if let Err(error) = result {
            self.record_playback_error(&error);
        } else {
            self.alert = None;
        }
        self.sync(cx);
    }

    /// Play a row of the list on screen, which Previous and Next then follow.
    pub(crate) fn tune(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(station) = self.rows.get(index).cloned() else {
            return;
        };
        self.play_queue.clone_from(&self.rows);
        self.play_station(&station, cx);
    }

    pub(super) fn play_station(&mut self, station: &Station, cx: &mut Context<Self>) {
        self.sound_change_due = None;
        self.last_track_revision = 0;
        self.last_raw_track = None;
        self.now_playing = None;
        self.artwork_manager.clear_album_art();
        if let Some(favicon) = &station.favicon {
            self.artwork_manager.request_station_favicon(favicon);
        }
        let result = self.player.play(station.clone());
        if result.is_ok() {
            self.record_recent(station, cx);
            self.alert = None;
        } else if let Err(error) = result {
            self.record_playback_error(&error);
        }
        if !self.showing_tracks()
            && let Some(row) = self.rows.iter().position(|s| s.url == station.url)
        {
            self.list_cursor = row;
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.sync(cx);
    }

    pub(super) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(i) = self.player.adjacent(&self.play_queue, forward) {
            let station = self.play_queue[i].clone();
            self.play_station(&station, cx);
        }
    }

    pub(super) fn record_recent(&mut self, station: &Station, cx: &mut Context<Self>) {
        self.app_state.record_recent_station(station.clone());
        if let Err(error) = self.store.save_state(&self.app_state) {
            self.set_storage_error("save recent stations", &error);
        }
        // Leave the visible order alone: moving the station to the top here
        // would make Next bounce between the two newest stations.
        if self.tab == Tab::Recent && !self.rows.iter().any(|s| s.url == station.url) {
            self.filter(cx);
        }
        if self.rail_scope == super::RailScope::Recent {
            self.refresh_rail_rows(cx);
        }
    }

    pub(super) fn record_playback_error(&mut self, error: &PlaybackError) {
        self.set_last_error(error.to_string());
        self.alert = Some(classify_playback_error(&self.player.current.name, error));
    }

    pub(super) fn restart_active_playback(&mut self) {
        if self.player.active() {
            let station = self.player.current.clone();
            if let Err(error) = self.player.play(station) {
                self.record_playback_error(&error);
            } else {
                self.alert = None;
            }
        }
    }

    pub(super) fn sync(&mut self, cx: &mut Context<Self>) {
        self.state = self.player.state();
        #[cfg(target_os = "linux")]
        if let Some(mpris) = &self.mpris {
            if self.player.active() {
                mpris.set_playing(&self.player.current.name, &self.player.current.url);
            } else {
                mpris.set_stopped();
            }
        }
        self.sync_media_controls();
        cx.notify();
    }

    pub(super) fn sync_track(&mut self, cx: &mut Context<Self>) {
        if !self.player.active() {
            if self.last_raw_track.is_none() && self.now_playing.is_none() {
                return;
            }
            self.last_track_revision = 0;
            self.last_raw_track = None;
            self.now_playing = None;
            self.artwork_manager.clear_album_art();
            self.sync_media_controls();
            cx.notify();
            return;
        }
        let revision = self.player.track_revision();
        if revision != 0 && revision == self.last_track_revision {
            return;
        }
        self.last_track_revision = revision;

        let raw = self.player.current_track_raw();
        if raw == self.last_raw_track {
            return;
        }
        self.last_raw_track = raw;
        let track = self.player.current_track();
        if track == self.now_playing {
            return;
        }
        self.now_playing = track;
        if let Some(track) = self.now_playing.clone() {
            if self
                .app_state
                .record_heard_track(&track, &self.player.current.name)
                && let Err(error) = self.store.save_state(&self.app_state)
            {
                self.set_storage_error("save listening history", &error);
            }
            if self.config.fetch_album_artwork {
                self.artwork_manager.request_album_art(&track);
            } else {
                self.artwork_manager.clear_album_art();
            }
        } else {
            self.artwork_manager.clear_album_art();
        }
        self.sync_media_controls();
        cx.notify();
    }

    pub(crate) fn copy_current_track(&mut self, cx: &mut Context<Self>) {
        let Some(label) = self.now_playing.as_ref().and_then(|track| {
            track
                .title
                .as_deref()
                .map(|title| format_track_label(track.artist.as_deref(), title))
        }) else {
            return;
        };
        self.copy_track_label(label, cx);
    }

    pub(super) fn copy_heard_track(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(label) = self
            .app_state
            .heard_tracks
            .get(index)
            .map(|track| format_track_label(track.artist.as_deref(), &track.title))
        else {
            return;
        };
        self.copy_track_label(label, cx);
    }

    fn copy_track_label(&mut self, label: String, cx: &mut Context<Self>) {
        self.set_notice(format!("Copied “{label}”."));
        cx.write_to_clipboard(ClipboardItem::new_string(label));
        cx.notify();
    }

    pub(super) fn sync_media_controls(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(controls) = &mut self.media_controls {
            let active = self.player.active();
            let artist = self
                .now_playing
                .as_ref()
                .and_then(|track| track.artist.as_deref());
            let title = self
                .now_playing
                .as_ref()
                .and_then(|track| track.title.as_deref());
            let cover =
                self.artwork_manager
                    .active_album_url()
                    .or(self.player.current.favicon.as_deref());
            controls.sync(active, &self.player.current.name, artist, title, cover);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn poll_media_controls(&mut self, cx: &mut Context<Self>) {
        let commands: Vec<MediaCommand> = self
            .media_controls
            .as_ref()
            .map_or_default(|controls| controls.try_recv().collect());
        let active = self.player.active();
        dispatch_media_commands(commands, active, |effect| match effect {
            MediaControlEffect::None => self.player.active(),
            MediaControlEffect::Toggle => {
                self.toggle(cx);
                self.player.active()
            }
            MediaControlEffect::Stop => {
                self.set_playing(false, cx);
                self.player.active()
            }
            MediaControlEffect::Step(forward) => {
                self.step(forward, cx);
                self.player.active()
            }
            MediaControlEffect::Quit => {
                self.shutdown();
                cx.quit();
                false
            }
        });
    }

    #[cfg(target_os = "linux")]
    pub(super) fn command(&mut self, command: MprisCommand, cx: &mut Context<Self>) {
        use MprisCommand::*;
        let active = self.player.active();
        match command {
            Quit => cx.quit(),
            Pause | Stop if !active => (),
            Play if active => (),
            Toggle | Play => self.toggle(cx),
            Pause | Stop => self.set_playing(false, cx),
        }
    }

    pub(super) fn toggle_mute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let volume = if self.config.volume_percent == 0 {
            self.audible_volume
        } else {
            0
        };
        self.volume.update(cx, |slider, cx| {
            slider.set_value(f32::from(volume), window, cx);
        });
        self.set_volume_percent(volume, cx);
    }

    pub(crate) fn set_volume_percent(&mut self, volume: u8, cx: &mut Context<Self>) {
        let clamped = volume.min(100);
        self.config.volume_percent = clamped;
        if clamped > 0 {
            self.audible_volume = clamped;
        }
        self.save_settings();
        self.player.set_volume_percent(clamped);
        self.restart_when_settled();
        cx.notify();
    }

    pub(super) fn cycle_equalizer(&mut self, cx: &mut Context<Self>) {
        let next = self.config.equalizer_preset.next();
        self.set_equalizer_preset(next, cx);
    }

    pub(crate) fn set_equalizer_preset(&mut self, preset: EqualizerPreset, cx: &mut Context<Self>) {
        if self.config.equalizer_preset == preset {
            return;
        }
        self.config.equalizer_preset = preset;
        self.save_settings();
        self.player.set_equalizer(preset);
        self.restart_when_settled();
        cx.notify();
    }

    /// Once a burst of volume or equalizer changes is over, restart if the
    /// player did not take them.
    pub(super) fn restart_when_settled(&mut self) {
        self.sound_change_due = self
            .player
            .active()
            .then(|| Instant::now() + SOUND_SETTLE_TIME);
    }

    pub(super) fn poll_sound_change(&mut self, cx: &mut Context<Self>) {
        if self
            .sound_change_due
            .is_some_and(|due| Instant::now() >= due)
        {
            self.sound_change_due = None;
            if self.player.needs_restart_for_sound() {
                self.restart_active_playback();
                self.sync(cx);
            }
        }
    }

    pub(super) fn poll_sleep_timer(&mut self, cx: &mut Context<Self>) {
        if !self.sleep_timer.is_armed() {
            return;
        }
        let now = Instant::now();
        if self.sleep_timer.poll_expired(now) {
            self.sleep_minutes = 0;
            self.sleep_remaining_secs = None;
            if self.player.active() {
                self.set_notice("The sleep timer stopped playback.");
                self.set_playing(false, cx);
            }
            cx.notify();
            return;
        }
        let remaining = self.sleep_timer.remaining(now).map(|d| d.as_secs());
        if remaining != self.sleep_remaining_secs {
            self.sleep_remaining_secs = remaining;
            if self.tab == Tab::NowPlaying
                || (self.tab == Tab::Settings
                    && self.settings_view == super::settings::SettingsView::Audio)
            {
                cx.notify();
            }
        }
    }

    pub(super) fn cycle_sleep_timer(&mut self, cx: &mut Context<Self>) {
        let next = SleepTimer::next_preset_minutes(self.sleep_minutes);
        self.set_sleep_timer_minutes(next, cx);
    }

    pub(crate) fn set_sleep_timer_minutes(&mut self, minutes: u64, cx: &mut Context<Self>) {
        self.sleep_minutes = minutes;
        if minutes == 0 {
            self.sleep_timer.cancel();
            self.sleep_remaining_secs = None;
        } else {
            let duration = Duration::from_secs(minutes * 60);
            self.sleep_timer.arm(duration, Instant::now());
            self.sleep_remaining_secs = Some(duration.as_secs());
        }
        cx.notify();
    }

    pub(super) fn toggle_album_artwork(&mut self, cx: &mut Context<Self>) {
        self.config.fetch_album_artwork = !self.config.fetch_album_artwork;
        self.save_settings();
        if self.config.fetch_album_artwork
            && let Some(track) = &self.now_playing
        {
            self.artwork_manager.request_album_art(track);
        } else {
            self.artwork_manager.clear_album_art();
        }
        self.sync_media_controls();
        cx.notify();
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaControlEffect {
    None,
    Toggle,
    Stop,
    Step(bool),
    Quit,
}

#[cfg(any(target_os = "macos", windows))]
fn dispatch_media_commands(
    commands: impl IntoIterator<Item = MediaCommand>,
    mut active: bool,
    mut apply: impl FnMut(MediaControlEffect) -> bool,
) {
    for command in commands {
        let effect = match command {
            MediaCommand::Quit => MediaControlEffect::Quit,
            MediaCommand::Pause | MediaCommand::Stop if !active => MediaControlEffect::None,
            MediaCommand::Play if active => MediaControlEffect::None,
            MediaCommand::Toggle | MediaCommand::Play => MediaControlEffect::Toggle,
            MediaCommand::Pause | MediaCommand::Stop => MediaControlEffect::Stop,
            MediaCommand::Next => MediaControlEffect::Step(true),
            MediaCommand::Previous => MediaControlEffect::Step(false),
        };
        if effect == MediaControlEffect::None {
            continue;
        }
        active = apply(effect);
        if effect == MediaControlEffect::Quit {
            return;
        }
    }
}

fn format_track_label(artist: Option<&str>, title: &str) -> String {
    match artist {
        Some(artist) => format!("{artist} - {title}"),
        None => title.to_owned(),
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::{MediaCommand, MediaControlEffect, dispatch_media_commands};

    fn run(initial_active: bool, commands: &[MediaCommand]) -> (bool, Vec<MediaControlEffect>) {
        let mut active = initial_active;
        let mut effects = Vec::new();
        dispatch_media_commands(commands.iter().copied(), active, |effect| {
            effects.push(effect);
            match effect {
                MediaControlEffect::None => {}
                MediaControlEffect::Toggle => active = !active,
                MediaControlEffect::Stop => active = false,
                MediaControlEffect::Step(_) => active = true,
                MediaControlEffect::Quit => active = false,
            }
            active
        });
        (active, effects)
    }

    #[test]
    fn media_control_batch_refreshes_active_state_between_commands() {
        let (active, effects) = run(false, &[MediaCommand::Play, MediaCommand::Pause]);
        assert!(!active);
        assert_eq!(
            effects,
            [MediaControlEffect::Toggle, MediaControlEffect::Stop]
        );

        let (active, effects) = run(true, &[MediaCommand::Pause, MediaCommand::Play]);
        assert!(active);
        assert_eq!(
            effects,
            [MediaControlEffect::Stop, MediaControlEffect::Toggle]
        );

        let (active, effects) = run(false, &[MediaCommand::Play, MediaCommand::Play]);
        assert!(active);
        assert_eq!(effects, [MediaControlEffect::Toggle]);

        let (active, effects) = run(false, &[MediaCommand::Next, MediaCommand::Pause]);
        assert!(!active);
        assert_eq!(
            effects,
            [MediaControlEffect::Step(true), MediaControlEffect::Stop]
        );
    }

    #[test]
    fn media_control_batch_stops_after_quit() {
        let (active, effects) = run(false, &[MediaCommand::Quit, MediaCommand::Play]);
        assert!(!active);
        assert_eq!(effects, [MediaControlEffect::Quit]);
    }
}
