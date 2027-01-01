use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::application::playlist::entries::{self, StreamUrlKind};
use crate::application::playlist::{PlaylistFailure, PlaylistResolution, StreamResolver};
use crate::application::{
    AudioPlayback, PlaybackSnapshot, PlayerExit, PlayerFault, StreamCandidates,
};
use crate::domain::{
    PlaybackError, PlaybackState, Station, StationId, StationRepository, StationSelection,
};

const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// How often a station is reconnected after its stream fails, per play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Reconnects before playback stops. A pass through every entry of a
    /// playlist that played nothing costs one.
    pub max_reconnects: u32,
    /// Wait before the first reconnect, doubled for each one after it.
    pub base_delay: Duration,
    /// The longest wait between reconnects.
    pub max_delay: Duration,
    /// How long a station that has played is reconnected while it cannot be
    /// reached, whatever `max_reconnects` says: long enough for a router to
    /// restart or a computer to find its network after sleep. Those
    /// reconnects are not held against it once it plays again.
    pub outage_limit: Duration,
    /// A stream that played this long before it dropped gets the whole
    /// budget back. Players without a start signal use process lifetime.
    pub stable_after: Duration,
    /// How long a stream may take to start once the player has it, when
    /// the player can tell (see [`AudioPlayback::playback_started`]).
    pub start_timeout: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_reconnects: 3,
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(30),
            outage_limit: Duration::from_secs(10 * 60),
            stable_after: Duration::from_secs(30),
            start_timeout: Duration::from_secs(30),
        }
    }
}

/// One play request: the station, the streams it resolved to, and where in
/// the open, fall-over and reconnect cycle it is.
struct Session {
    selection: StationSelection,
    station: Station,
    candidates: StreamCandidates,
    phase: Phase,
    reconnects_used: u32,
    /// When the station last dropped after it had played.
    dropped_at: Option<Instant>,
    /// Reconnects since then that could not reach the station.
    outage_reconnects: u32,
    /// Whether the station's unnamed URL has been read as a playlist once.
    checked: bool,
    handed_off: Option<Instant>,
    /// First poll that observed playback start on this attempt.
    playing_since: Option<Instant>,
}

enum Phase {
    /// Reading the playlist on a worker thread. `check` is the one-time
    /// read of an unnamed URL the player could not play.
    Resolving {
        receiver: mpsc::Receiver<PlaylistResolution>,
        cancel: Arc<AtomicBool>,
        check: bool,
    },
    /// The player was given [`StreamCandidates::current`].
    Running,
    /// Waiting to reconnect; `reread` reads the playlist again first.
    Waiting { until: Instant, reread: bool },
}

impl Session {
    fn cancel(&self) {
        if let Phase::Resolving { cancel, .. } = &self.phase {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Whether a failure of the station's own URL, before anything played,
    /// should read it as a playlist: once per play, and only for a URL whose
    /// name says neither playlist, HLS nor audio.
    fn should_check(&self) -> bool {
        !self.checked
            && !self.candidates.is_from_playlist()
            && !self.candidates.is_provisional()
            && !self.candidates.has_played()
            && self.candidates.urls().len() == 1
            && entries::may_be_unnamed_playlist(&self.station.url)
    }
}

fn spawn_resolve(resolver: &Arc<dyn StreamResolver>, url: &str, check: bool) -> Phase {
    let (sender, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let resolver = Arc::clone(resolver);
    let worker_cancel = Arc::clone(&cancel);
    let url = url.to_string();
    // If the thread cannot start, the sender is dropped with the closure and
    // the session reads that as an unreachable playlist.
    let _ = std::thread::Builder::new()
        .name("playlist-resolve".to_string())
        .spawn(move || {
            let _ = sender.send(resolver.resolve(&url, &worker_cancel));
        });
    Phase::Resolving {
        receiver,
        cancel,
        check,
    }
}

pub struct PlaybackService<R: StationRepository, P: AudioPlayback> {
    repository: R,
    player: P,
    selected_station: Option<StationSelection>,
    playback_state: PlaybackState,
    resolver: Arc<dyn StreamResolver>,
    reconnect: ReconnectPolicy,
    session: Option<Session>,
    last_error: Option<PlaybackError>,
}

impl<R: StationRepository, P: AudioPlayback> PlaybackService<R, P> {
    /// `resolver` reads the station URLs that are playlists.
    pub fn new(repository: R, player: P, resolver: Arc<dyn StreamResolver>) -> Self {
        Self {
            repository,
            player,
            selected_station: None,
            playback_state: PlaybackState::Stopped,
            resolver,
            reconnect: ReconnectPolicy::default(),
            session: None,
            last_error: None,
        }
    }

    /// Reconnect by `policy` instead of [`ReconnectPolicy::default`].
    pub fn with_reconnect_policy(mut self, policy: ReconnectPolicy) -> Self {
        self.reconnect = policy;
        self
    }

    /// The streams the current play request tries, in order, once known.
    pub fn stream_candidates(&self) -> Option<&StreamCandidates> {
        self.session
            .as_ref()
            .filter(|session| !matches!(session.phase, Phase::Resolving { check: false, .. }))
            .map(|session| &session.candidates)
    }

    /// The error that stopped playback in the background, such as a player
    /// that could not be started once a playlist was read. Taken once.
    pub fn take_playback_error(&mut self) -> Option<PlaybackError> {
        self.last_error.take()
    }

    pub fn list_stations(&self) -> Vec<Station> {
        self.repository.list()
    }

    pub fn preview_station(&self, id: &StationId) -> Option<Station> {
        self.repository.get(id)
    }

    pub fn select_station(&mut self, id: &StationId) -> Result<StationSelection, PlaybackError> {
        if self.repository.get(id).is_none() {
            return Err(PlaybackError::StationNotFound(id.clone()));
        }

        let selection = StationSelection::new(id.clone());
        self.selected_station = Some(selection.clone());
        Ok(selection)
    }

    pub fn repository_mut(&mut self) -> &mut R {
        &mut self.repository
    }

    pub fn select_default_station(&mut self) -> Result<StationSelection, PlaybackError> {
        let station = self
            .repository
            .first()
            .ok_or(PlaybackError::NoStationsConfigured)?;
        self.select_station(&station.id)
    }

    pub fn selected_station(&self) -> Option<StationSelection> {
        self.selected_station.clone()
    }

    pub fn playback_state(&self) -> PlaybackState {
        self.playback_state.clone()
    }

    pub fn playback_state_ref(&self) -> &PlaybackState {
        &self.playback_state
    }

    /// For live indicators, distinguish a running mpv process from audible playback.
    /// Players without a start signal retain the normal process-based status.
    pub fn presentation_state(&self) -> PlaybackState {
        match &self.playback_state {
            PlaybackState::Playing(selection) if self.player.playback_started() == Some(false) => {
                PlaybackState::Buffering(selection.clone())
            }
            state => state.clone(),
        }
    }

    pub fn status_label(&self) -> &'static str {
        self.playback_state.status_label()
    }

    /// Raw live track string reported by the active player, before parsing.
    pub fn current_track_raw(&self) -> Option<String> {
        self.session.as_ref()?;
        self.player.current_track_raw()
    }

    /// Monotonic revision of live track metadata for the active session,
    /// returning `0` when no session is active.
    pub fn current_track_revision(&self) -> u64 {
        if self.session.is_none() {
            return 0;
        }
        self.player.track_revision()
    }

    /// Parsed and filtered live track metadata for the currently playing
    /// station, when the active player reports ICY/stream titles.
    pub fn current_track(&self) -> Option<crate::core::metadata::AudioTrackInfo> {
        let station = self.session.as_ref().map(|s| &s.station)?;
        let raw = self.player.current_track_raw()?;
        let info = crate::core::metadata::parse_track(&raw);
        crate::core::metadata::is_likely_song_title(&info, &station.name).then_some(info)
    }

    pub fn set_equalizer_preset(&self, preset: crate::core::playback::EqualizerPreset) {
        self.player.set_equalizer_preset(preset);
    }

    pub fn set_volume_percent(&self, volume_percent: u8) {
        self.player.set_volume_percent(volume_percent);
    }

    /// See [`AudioPlayback::allow_live_sound`].
    pub fn allow_live_sound(&self) {
        self.player.allow_live_sound();
    }

    /// See [`AudioPlayback::sound_is_current`].
    pub fn sound_is_current(&self) -> bool {
        self.player.sound_is_current()
    }

    /// Play the selected station.
    ///
    /// A station whose URL names a playlist (`.pls`, `.m3u`, `.xspf`,
    /// `.asx`) is read on a worker thread first: the state is
    /// [`PlaybackState::Buffering`] until [`PlaybackService::reconcile_playback`]
    /// sees the result and gives the player the first entry. Any other URL is
    /// given to the player at once, as before.
    pub fn play_selected(&mut self) -> Result<PlaybackState, PlaybackError> {
        let selection = self
            .selected_station
            .clone()
            .ok_or(PlaybackError::NoStationsConfigured)?;
        let station = self
            .repository
            .get(selection.station_id())
            .ok_or_else(|| PlaybackError::StationNotFound(selection.station_id().clone()))?;

        self.end_session();
        self.last_error = None;
        self.playback_state = PlaybackState::Buffering(selection.clone());
        let playlist = entries::kind_of(&station.url) == StreamUrlKind::Playlist;
        let mut session = Session {
            candidates: StreamCandidates::of(&station.url),
            phase: Phase::Running,
            selection,
            station,
            reconnects_used: 0,
            dropped_at: None,
            outage_reconnects: 0,
            checked: false,
            handed_off: None,
            playing_since: None,
        };
        if playlist {
            if let Err(error) = self.player.stop_playback() {
                self.playback_state = PlaybackState::Stopped;
                tracing::warn!(%error, "failed to stop playback before playlist resolution");
                return Err(error);
            }
            tracing::debug!(station = %session.station.name, "resolving station playlist");
            session.phase = spawn_resolve(&self.resolver, &session.station.url, false);
            self.session = Some(session);
            return Ok(self.playback_state.clone());
        }
        tracing::info!(station = %session.station.name, "starting playback session");
        self.session = Some(session);
        if let Err(error) = self.start_current(Instant::now()) {
            self.session = None;
            self.playback_state = PlaybackState::Stopped;
            tracing::warn!(%error, "failed to start stream playback");
            return Err(error);
        }
        Ok(self.playback_state.clone())
    }

    pub fn stop(&mut self) -> Result<PlaybackState, PlaybackError> {
        tracing::info!("stopping playback session");
        self.end_session();
        self.player.stop_playback()?;
        self.playback_state = PlaybackState::Stopped;
        Ok(self.playback_state.clone())
    }

    pub fn toggle_selected(&mut self) -> Result<PlaybackState, PlaybackError> {
        match self.playback_state {
            PlaybackState::Stopped => self.play_selected(),
            PlaybackState::Buffering(_) | PlaybackState::Playing(_) => self.stop(),
        }
    }

    /// Select the station after the current one, wrapping to the first, and play it.
    pub fn play_next(&mut self) -> Result<PlaybackState, PlaybackError> {
        let stations = self.list_stations();
        if stations.is_empty() {
            return Err(PlaybackError::NoStationsConfigured);
        }

        let current = self.selected_station.as_ref().and_then(|selection| {
            stations
                .iter()
                .position(|station| &station.id == selection.station_id())
        });
        let next_index = current.map_or(0, |index| (index + 1) % stations.len());
        self.select_station(&stations[next_index].id)?;
        self.play_selected()
    }

    /// Move playback along: reap an exited player, fall over to the next
    /// stream, reconnect, or pick up a playlist read on the worker thread.
    /// Callers poll it (the tray every 100 ms, `--play` every 200 ms).
    ///
    /// The rules are shared with the other ShoutKit clients: before anything
    /// has played, a failed stream falls over to the playlist's next entry
    /// without spending the reconnect budget; after the last entry, one
    /// reconnect tries the list again; once an entry has played, a drop
    /// reconnects to that entry only. A URL whose name says nothing about
    /// its type is read as a playlist once, after the player could not play
    /// it. A station that played and then cannot be reached is tried for
    /// [`ReconnectPolicy::outage_limit`]. When the budget is spent playback
    /// stops with [`PlaybackError::StreamFailed`]; when someone else stopped
    /// the player it stops with no error. A player that cannot work here
    /// ([`PlayerExit::Unusable`]) stops playback at once, because the station
    /// is not at fault.
    ///
    /// A stream that has not started [`ReconnectPolicy::start_timeout`] after
    /// it was handed to the player counts as one the player could not open,
    /// when the player can tell. The ceiling starts at each hand-off, so a
    /// slow playlist read does not eat into it.
    pub fn reconcile_playback(&mut self) -> PlaybackState {
        self.reconcile_playback_at(Instant::now())
    }

    fn reconcile_playback_at(&mut self, now: Instant) -> PlaybackState {
        if matches!(self.playback_state, PlaybackState::Stopped) {
            return self.playback_state.clone();
        }
        let Some(session) = self.session.as_mut() else {
            if !self.player.is_active() {
                self.playback_state = PlaybackState::Stopped;
            }
            return self.playback_state.clone();
        };
        match &session.phase {
            Phase::Resolving {
                receiver, check, ..
            } => {
                let check = *check;
                match receiver.try_recv() {
                    Ok(resolution) => self.on_resolved(&resolution, check, now),
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => self.on_resolved(
                        &PlaylistResolution::Failed(PlaylistFailure::Unreachable),
                        check,
                        now,
                    ),
                }
            }
            Phase::Running => {
                if !self.player.is_active() {
                    let exit = self.player.last_exit();
                    self.on_exit(exit, now, self.player.last_playback_progress());
                } else {
                    let started = self.player.playback_started();
                    if started == Some(true) {
                        session.playing_since.get_or_insert(now);
                        if let Some(progress) = self.player.last_playback_progress()
                            && now.saturating_duration_since(progress) >= STALL_TIMEOUT
                        {
                            match self.player.stop_playback() {
                                Ok(()) => {
                                    self.on_exit(Some(PlayerExit::Played), now, Some(progress));
                                }
                                Err(error) => self.finish(Some(error)),
                            }
                        }
                    } else if started == Some(false)
                        && session.handed_off.is_some_and(|at| {
                            now.saturating_duration_since(at) >= self.reconnect.start_timeout
                        })
                    {
                        // Give up as on a stream the player could not open.
                        match self.player.stop_playback() {
                            Ok(()) => self.on_exit(Some(PlayerExit::Failed), now, None),
                            Err(error) => self.finish(Some(error)),
                        }
                    }
                }
            }
            Phase::Waiting { until, reread } => {
                if now >= *until {
                    if *reread {
                        let url = session.station.url.clone();
                        session.phase = spawn_resolve(&self.resolver, &url, false);
                    } else {
                        self.start_or_stop(now);
                    }
                }
            }
        }
        self.playback_state.clone()
    }

    /// A playlist read finished.
    fn on_resolved(&mut self, resolution: &PlaylistResolution, check: bool, now: Instant) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if check && !matches!(resolution, PlaylistResolution::Streams(_)) {
            // Not a playlist after all: the player's failure spends the
            // reconnect budget as usual.
            session.phase = Phase::Running;
            self.schedule_reconnect(now, false, None);
            return;
        }
        session.candidates = StreamCandidates::from_resolution(&session.station.url, resolution);
        self.start_or_stop(now);
    }

    /// Handle a player exit or an attempt that reached a timeout.
    fn on_exit(&mut self, exit: Option<PlayerExit>, now: Instant, last_progress: Option<Instant>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match exit {
            None | Some(PlayerExit::Interrupted) => self.finish(None),
            Some(PlayerExit::Played) => {
                session.candidates.mark_played();
                // Connection time is not playback time. If a start-capable
                // player exited before we saw it play, do not refill the budget.
                let since = if last_progress.is_some() || self.player.playback_started().is_some() {
                    session.playing_since
                } else {
                    session.handed_off
                };
                // Position reports keep time spent stalled out of the retry budget.
                let played_until = last_progress.unwrap_or(now);
                let stable = since.is_some_and(|at| {
                    played_until.saturating_duration_since(at) >= self.reconnect.stable_after
                });
                if stable {
                    session.reconnects_used = 0;
                }
                session.dropped_at = Some(now);
                session.outage_reconnects = 0;
                self.schedule_reconnect(now, false, None);
            }
            // It worked earlier in this session, so this may pass: the sound
            // device may still be waking up, or mpv may be mid-update.
            Some(PlayerExit::Unusable(_)) if session.dropped_at.is_some() => {
                let dropped_at = session.dropped_at;
                self.schedule_reconnect(now, false, dropped_at);
            }
            Some(PlayerExit::Unusable(fault)) => {
                let error = match fault {
                    PlayerFault::CouldNotRun => {
                        PlaybackError::PlayerBroken(self.player.fault_details())
                    }
                    PlayerFault::NoSoundDevice => PlaybackError::NoSoundDevice,
                };
                self.finish(Some(error));
            }
            Some(PlayerExit::Failed) => {
                if session.candidates.fall_over().is_some() {
                    // Fall over without spending the reconnect budget.
                    self.start_or_stop(now);
                } else if session.should_check() {
                    session.checked = true;
                    let url = session.station.url.clone();
                    session.phase = spawn_resolve(&self.resolver, &url, true);
                    self.playback_state = PlaybackState::Buffering(session.selection.clone());
                } else {
                    let reread = session.candidates.is_provisional();
                    let dropped_at = session.dropped_at;
                    self.schedule_reconnect(now, reread, dropped_at);
                }
            }
        }
    }

    /// Spend one reconnect, or stop when none are left. A station that played
    /// until `unreachable_since` and cannot be reached now is also tried until
    /// [`ReconnectPolicy::outage_limit`] has passed.
    fn schedule_reconnect(
        &mut self,
        now: Instant,
        reread: bool,
        unreachable_since: Option<Instant>,
    ) {
        let policy = self.reconnect;
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let spent = session.reconnects_used + session.outage_reconnects;
        let ride_out = unreachable_since
            .is_some_and(|since| now.saturating_duration_since(since) < policy.outage_limit);
        if spent >= policy.max_reconnects && !ride_out {
            let name = &session.station.name;
            let message = if unreachable_since.is_some() {
                format!("{name} stopped: the station could not be reached again")
            } else if session.dropped_at.is_some() {
                format!("{name} stopped: the stream kept dropping")
            } else {
                format!("could not play {name}: no stream started")
            };
            self.finish(Some(PlaybackError::StreamFailed(message)));
            return;
        }
        let delay = policy
            .base_delay
            .saturating_mul(1u32 << spent.min(16))
            .min(policy.max_delay);
        if unreachable_since.is_some() {
            session.outage_reconnects += 1;
        } else {
            session.reconnects_used += 1;
        }
        session.phase = Phase::Waiting {
            until: now + delay,
            reread,
        };
        self.playback_state = PlaybackState::Buffering(session.selection.clone());
    }

    /// Give the player the current stream; stop if it cannot be started.
    fn start_or_stop(&mut self, now: Instant) {
        if let Err(error) = self.start_current(now) {
            self.finish(Some(error));
        }
    }

    fn start_current(&mut self, now: Instant) -> Result<(), PlaybackError> {
        let Some(session) = self.session.as_mut() else {
            return Err(PlaybackError::NoStationsConfigured);
        };
        let url = session.candidates.current().to_string();
        self.player.play_stream(&session.station, &url)?;
        session.phase = Phase::Running;
        session.handed_off = Some(now);
        session.playing_since = None;
        self.playback_state = PlaybackState::Playing(session.selection.clone());
        Ok(())
    }

    fn finish(&mut self, error: Option<PlaybackError>) {
        if let Some(err) = &error {
            tracing::warn!(error = %err, "playback session finished with error");
        } else {
            tracing::debug!("playback session finished");
        }
        self.end_session();
        self.playback_state = PlaybackState::Stopped;
        self.last_error = error;
    }

    fn end_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.cancel();
        }
    }

    /// A [`PlaybackSnapshot`] of the given `state`.
    #[must_use]
    pub fn snapshot(&self, state: &PlaybackState, station: Option<Station>) -> PlaybackSnapshot {
        PlaybackSnapshot {
            state: state.status_label().to_string(),
            station,
            stations_available: self.repository.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReconnectPolicy;
    use crate::application::playlist::{PlaylistResolution, StreamResolver};
    use crate::application::{AudioPlayback, PlayerExit};
    use crate::domain::{
        PlaybackError, PlaybackState, Station, StationId, StationRepository, StationSelection,
    };
    use std::cell::Cell;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    /// These tests play plain streams, so nothing should be read as a playlist.
    struct NoPlaylists;

    impl StreamResolver for NoPlaylists {
        fn resolve(&self, _: &str, _: &AtomicBool) -> PlaylistResolution {
            PlaylistResolution::NotPlaylist
        }
    }

    fn service_with<P: AudioPlayback>(
        repository: StubRepo,
        player: P,
    ) -> super::PlaybackService<StubRepo, P> {
        super::PlaybackService::new(repository, player, Arc::new(NoPlaylists))
    }

    #[derive(Default)]
    struct StubRepo {
        stations: Vec<Station>,
    }

    impl StationRepository for StubRepo {
        fn list(&self) -> Vec<Station> {
            self.stations.clone()
        }

        fn get(&self, id: &StationId) -> Option<Station> {
            self.stations
                .iter()
                .find(|station| station.id == *id)
                .cloned()
        }
    }

    #[derive(Default)]
    struct StubPlayer {
        plays: Mutex<usize>,
        stops: Mutex<usize>,
        fail_play: bool,
    }

    impl AudioPlayback for StubPlayer {
        fn play_station(&self, _station: &Station) -> Result<(), PlaybackError> {
            *self.plays.lock().unwrap() += 1;
            if self.fail_play {
                Err(PlaybackError::PlayerUnavailable(
                    "player failed".to_string(),
                ))
            } else {
                Ok(())
            }
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            *self.stops.lock().unwrap() += 1;
            Ok(())
        }
    }

    struct ExitedPlayer;

    impl AudioPlayback for ExitedPlayer {
        fn play_station(&self, _station: &Station) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            Ok(())
        }

        fn is_active(&self) -> bool {
            false
        }
    }

    #[test]
    fn playback_service_lists_available_stations() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let service = service_with(repo, StubPlayer::default());

        assert_eq!(service.list_stations().len(), 1);
        assert_eq!(service.preview_station(&station.id), Some(station));
    }

    #[test]
    fn playback_service_tracks_selection_and_state() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let mut service = service_with(repo, StubPlayer::default());

        let selection = service.select_station(&station.id).unwrap();
        let state = service.play_selected().unwrap();

        assert_eq!(selection.station_id(), &station.id);
        assert_eq!(state, PlaybackState::Playing(selection));
        assert_eq!(service.status_label(), "playing");
    }

    #[test]
    fn playback_service_toggle_stops_playback() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let mut service = service_with(repo, StubPlayer::default());

        service.select_station(&station.id).unwrap();
        service.play_selected().unwrap();
        let state = service.toggle_selected().unwrap();

        assert_eq!(state, PlaybackState::Stopped);
    }

    #[test]
    fn playback_service_reports_missing_station_errors() {
        let mut service = service_with(StubRepo::default(), StubPlayer::default());
        let err = service.select_default_station().unwrap_err();

        assert_eq!(err, PlaybackError::NoStationsConfigured);
    }

    #[test]
    fn playback_service_returns_to_stopped_when_player_fails() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let player = StubPlayer {
            fail_play: true,
            ..StubPlayer::default()
        };
        let mut service = service_with(repo, player);

        service.select_station(&station.id).unwrap();
        assert!(service.play_selected().is_err());
        assert_eq!(service.playback_state(), PlaybackState::Stopped);
    }

    #[test]
    fn play_next_cycles_stations_and_starts_playback() {
        let first = Station::new("Alpha", "https://a.test/stream", "rock").unwrap();
        let second = Station::new("Beta", "https://b.test/stream", "jazz").unwrap();
        let repo = StubRepo {
            stations: vec![first.clone(), second.clone()],
        };
        let mut service = service_with(repo, StubPlayer::default());

        service.select_station(&first.id).unwrap();
        service.play_selected().unwrap();

        let state = service.play_next().unwrap();
        assert!(matches!(state, PlaybackState::Playing(_)));
        assert_eq!(service.selected_station().unwrap().station_id(), &second.id);

        let state = service.play_next().unwrap();
        assert!(matches!(state, PlaybackState::Playing(_)));
        assert_eq!(service.selected_station().unwrap().station_id(), &first.id);
    }

    #[test]
    fn play_next_errors_when_no_stations_are_configured() {
        let mut service = service_with(StubRepo::default(), StubPlayer::default());
        assert_eq!(
            service.play_next().unwrap_err(),
            PlaybackError::NoStationsConfigured
        );
    }

    #[test]
    fn reconcile_playback_stops_when_player_process_has_exited() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let mut service = service_with(repo, ExitedPlayer);
        service.select_station(&station.id).unwrap();
        service.play_selected().unwrap();

        assert_eq!(service.reconcile_playback(), PlaybackState::Stopped);
    }

    #[test]
    fn reconcile_playback_keeps_playing_when_player_is_active() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let mut service = service_with(repo, StubPlayer::default());
        service.select_station(&station.id).unwrap();
        let playing = service.play_selected().unwrap();

        assert_eq!(service.reconcile_playback(), playing);
    }

    #[derive(Default)]
    struct ObservedPlayer {
        reports_start: bool,
        started: Cell<bool>,
        exited: Cell<bool>,
        stopped: Cell<bool>,
        progress: Cell<Option<Instant>>,
    }

    impl AudioPlayback for ObservedPlayer {
        fn play_station(&self, _: &Station) -> Result<(), PlaybackError> {
            self.started.set(false);
            self.exited.set(false);
            self.stopped.set(false);
            self.progress.set(None);
            Ok(())
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            self.exited.set(true);
            self.stopped.set(true);
            self.progress.set(None);
            Ok(())
        }

        fn is_active(&self) -> bool {
            !self.exited.get()
        }

        fn playback_started(&self) -> Option<bool> {
            (self.reports_start && !self.stopped.get()).then(|| self.started.get())
        }

        fn last_playback_progress(&self) -> Option<Instant> {
            self.progress.get()
        }

        fn last_exit(&self) -> Option<PlayerExit> {
            Some(PlayerExit::Played)
        }
    }

    #[test]
    fn stalled_stream_rejoins_and_short_attempts_exhaust_the_budget() {
        let station = Station::new("Echo", "https://example.test/stream.mp3", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let player = ObservedPlayer {
            reports_start: true,
            ..ObservedPlayer::default()
        };
        let mut service = service_with(repo, player).with_reconnect_policy(ReconnectPolicy {
            max_reconnects: 1,
            base_delay: Duration::ZERO,
            ..ReconnectPolicy::default()
        });
        let selection = service.select_station(&station.id).unwrap();
        let playing = PlaybackState::Playing(selection.clone());
        service.play_selected().unwrap();

        for retry in [true, false] {
            let handed_off = service.session.as_ref().unwrap().handed_off.unwrap();
            let start = handed_off + Duration::from_secs(29);
            service.player.started.set(true);
            service.player.progress.set(Some(start));
            assert_eq!(service.reconcile_playback_at(start), playing);
            let progress = start + Duration::from_secs(4);
            service.player.progress.set(Some(progress));
            let stalled = progress + super::STALL_TIMEOUT;
            assert_eq!(
                service.reconcile_playback_at(stalled - Duration::from_secs(1)),
                playing
            );
            let state = service.reconcile_playback_at(stalled);
            assert!(service.player.exited.get());
            if retry {
                assert_eq!(state, PlaybackState::Buffering(selection.clone()));
                assert_eq!(service.reconcile_playback_at(stalled), playing);
            } else {
                assert_eq!(state, PlaybackState::Stopped);
                assert!(matches!(
                    service.take_playback_error(),
                    Some(PlaybackError::StreamFailed(_))
                ));
            }
        }
    }

    #[test]
    fn reconnects_are_earned_by_playback_not_connection_time() {
        for (reports_start, seconds_playing, earns_retry) in
            [(true, 6, false), (true, 30, true), (false, 6, true)]
        {
            let station = Station::new("Echo", "https://example.test/stream.mp3", "news").unwrap();
            let repo = StubRepo {
                stations: vec![station.clone()],
            };
            let player = ObservedPlayer {
                reports_start,
                ..ObservedPlayer::default()
            };
            let mut service = service_with(repo, player).with_reconnect_policy(ReconnectPolicy {
                max_reconnects: 1,
                base_delay: Duration::ZERO,
                ..ReconnectPolicy::default()
            });
            let selection = service.select_station(&station.id).unwrap();
            let playing = PlaybackState::Playing(selection.clone());
            let buffering = PlaybackState::Buffering(selection);
            service.play_selected().unwrap();
            let first_handoff = service.session.as_ref().unwrap().handed_off.unwrap();
            service.player.started.set(true);
            assert_eq!(service.reconcile_playback_at(first_handoff), playing);
            service.player.exited.set(true);
            // First attempt drops promptly, spending the only retry.
            assert_eq!(service.reconcile_playback_at(first_handoff), buffering);
            assert_eq!(service.reconcile_playback(), playing);

            let handed_off = service.session.as_ref().unwrap().handed_off.unwrap();
            let connected = handed_off + Duration::from_secs(25);
            assert_eq!(service.reconcile_playback_at(connected), playing);
            service.player.started.set(true);
            assert_eq!(service.reconcile_playback_at(connected), playing);
            let dropped = connected + Duration::from_secs(seconds_playing);
            assert_eq!(
                service.reconcile_playback_at(dropped - Duration::from_secs(1)),
                playing
            );
            service.player.exited.set(true);
            let state = service.reconcile_playback_at(dropped);
            if earns_retry {
                assert_eq!(state, buffering);
                assert_eq!(service.take_playback_error(), None);
            } else {
                assert_eq!(state, PlaybackState::Stopped);
                assert!(matches!(
                    service.take_playback_error(),
                    Some(PlaybackError::StreamFailed(_))
                ));
            }
        }
    }

    /// A player that records every stream URL it was given.
    struct RecordingPlayer {
        played: Arc<Mutex<Vec<String>>>,
    }

    impl AudioPlayback for RecordingPlayer {
        fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
            self.played.lock().unwrap().push(station.url.clone());
            Ok(())
        }

        fn stop_playback(&self) -> Result<(), PlaybackError> {
            Ok(())
        }
    }

    /// A resolver that signals it entered `resolve`, then answers only once
    /// the test releases it, so a read can be in flight when the station is
    /// switched. The handshake keeps the race deterministic: the switch is
    /// proven to happen while the read is parked, and `done` proves the
    /// abandoned worker finished before the assertions run.
    struct GatedResolver {
        entered: mpsc::Sender<()>,
        gate: Mutex<Option<mpsc::Receiver<PlaylistResolution>>>,
        done: mpsc::Sender<()>,
    }

    impl StreamResolver for GatedResolver {
        fn resolve(&self, _: &str, _: &AtomicBool) -> PlaylistResolution {
            let _ = self.entered.send(());
            // Take the receiver so a second concurrent read fails loudly
            // instead of deadlocking on the mutex while the first parks.
            let receiver = self
                .gate
                .lock()
                .unwrap()
                .take()
                .expect("the gate is read exactly once per test");
            let resolution = receiver.recv().expect("the test must release the gate");
            let _ = self.done.send(());
            resolution
        }
    }

    /// A station switch while the previous one's playlist read is still in
    /// flight must leave the new session exactly as it was chosen: a late
    /// completion of the old read has only the abandoned receiver, so it can
    /// never rewrite the new session's candidates or player handoff.
    #[test]
    fn station_switch_discards_a_late_playlist_read() {
        let first = Station::new("Alpha", "https://a.test/stream.pls", "rock").unwrap();
        let second = Station::new("Beta", "https://b.test/stream", "jazz").unwrap();
        let repo = StubRepo {
            stations: vec![first.clone(), second.clone()],
        };
        let (entered_sender, entered) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (done_sender, done) = mpsc::channel();
        let played = Arc::new(Mutex::new(Vec::new()));
        let player = RecordingPlayer {
            played: Arc::clone(&played),
        };
        let mut service = super::PlaybackService::new(
            repo,
            player,
            Arc::new(GatedResolver {
                entered: entered_sender,
                gate: Mutex::new(Some(gate)),
                done: done_sender,
            }),
        );

        // Start Alpha and wait until its read is parked in the resolver. The
        // timeout turns a missing spawn into a failure instead of a hang.
        service.select_station(&first.id).unwrap();
        let buffering = service.play_selected().unwrap();
        assert_eq!(
            buffering,
            PlaybackState::Buffering(StationSelection::new(first.id.clone()))
        );
        entered
            .recv_timeout(Duration::from_secs(30))
            .expect("the resolver worker must start");

        // Switch to Beta while Alpha's read is still parked: the old session
        // is cancelled and its receiver dropped with it.
        service.select_station(&second.id).unwrap();
        let state = service.play_selected().unwrap();
        assert_eq!(
            state,
            PlaybackState::Playing(StationSelection::new(second.id.clone()))
        );

        // The abandoned read completes late. Its receiver was dropped with
        // the cancelled session, so the result has nothing to reach; wait
        // for the worker to finish, then keep polling: any late completion
        // would land in one of these reconciles.
        release
            .send(PlaylistResolution::Streams(vec![
                "https://late.test/stream".to_string(),
            ]))
            .unwrap();
        done.recv_timeout(Duration::from_secs(30))
            .expect("the abandoned worker must finish");
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            assert_eq!(service.reconcile_playback(), state);
        }
        let session = service.session.as_ref().unwrap();
        assert_eq!(session.candidates.current(), second.url.as_str());
        assert!(!session.candidates.is_from_playlist());
        assert_eq!(service.selected_station().unwrap().station_id(), &second.id);
        assert_eq!(played.lock().unwrap().as_slice(), [second.url.as_str()]);
    }

    /// A station that played past `stable_after` and then drops must recover
    /// through the rebuffer path with its budget refilled, not be treated as
    /// a startup failure: two such drops, each earning the single retry back,
    /// both recover where an unrefilled budget would stop at the second.
    #[test]
    fn play_then_rebuffer_recovers_and_refills_the_budget() {
        let station = Station::new("Echo", "https://example.test/stream.mp3", "news").unwrap();
        let repo = StubRepo {
            stations: vec![station.clone()],
        };
        let player = ObservedPlayer {
            reports_start: true,
            ..ObservedPlayer::default()
        };
        // The negative control lives in
        // `stalled_stream_rejoins_and_short_attempts_exhaust_the_budget`:
        // an unrefilled budget is finite and stops at the terminal failure.
        let policy = ReconnectPolicy {
            max_reconnects: 1,
            base_delay: Duration::ZERO,
            ..ReconnectPolicy::default()
        };
        let stable_after = policy.stable_after;
        let mut service = service_with(repo, player).with_reconnect_policy(policy);
        let selection = service.select_station(&station.id).unwrap();
        let playing = PlaybackState::Playing(selection.clone());
        let buffering = PlaybackState::Buffering(selection);
        assert_eq!(service.play_selected().unwrap(), playing);

        for _ in 0..2 {
            let handed_off = service.session.as_ref().unwrap().handed_off.unwrap();
            service.player.started.set(true);
            assert_eq!(service.reconcile_playback_at(handed_off), playing);
            // Play past stable_after, then drop. One second past the policy
            // so the drop is unambiguously a stable one, whatever the
            // default stable_after turns out to be.
            let dropped = handed_off + stable_after + Duration::from_secs(1);
            service.player.progress.set(Some(dropped));
            service.player.exited.set(true);
            // The stable drop reconnects without spending the budget.
            assert_eq!(service.reconcile_playback_at(dropped), buffering);
            assert_eq!(service.take_playback_error(), None);
            // The reconnect hands the stream to the player again, with no
            // stale error left over from the drop.
            assert_eq!(service.reconcile_playback_at(dropped), playing);
            assert_eq!(service.take_playback_error(), None);
        }
        // Two stable drops, each earning the single retry back: the budget
        // was refilled, not spent down to the terminal StreamFailed stop.
    }

    #[test]
    fn snapshot_has_the_state_and_station_count() {
        let stations = vec![
            Station::new("A", "https://a.test/stream", "rock").unwrap(),
            Station::new("B", "https://b.test/stream", "jazz").unwrap(),
        ];
        let repo = StubRepo {
            stations: stations.clone(),
        };
        let service = service_with(repo, StubPlayer::default());

        let playing = PlaybackState::Playing(StationSelection::new(stations[0].id.clone()));
        let snapshot = service.snapshot(&playing, None);

        assert_eq!(snapshot.stations_available, 2);
        assert_eq!(snapshot.state, "playing");
        assert_eq!(snapshot.station, None);
    }
}
