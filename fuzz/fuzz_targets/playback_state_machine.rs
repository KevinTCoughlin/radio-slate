#![no_main]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use radio_slate::application::{PlaybackService, ReconnectPolicy};
use radio_slate::domain::{PlaybackError, PlaybackState, Station};
use radio_slate::infrastructure::playlist::{PlaylistFailure, PlaylistResolution, StreamResolver};
use radio_slate::infrastructure::{AudioPlayback, InMemoryStationRepository, PlayerExit};

#[derive(Arbitrary, Debug)]
enum Op {
    Select(u8),
    PlaySelected,
    PlayNext,
    Stop,
    ToggleSelected,
    Reconcile,
    SetPlayerActive(bool),
    SetPlayerStarted(Option<bool>),
    SetExit(bool),
    EmitSnapshot,
}

#[derive(Arbitrary, Debug)]
struct Scenario {
    resolver_returns_streams: bool,
    fail_play: bool,
    ops: Vec<Op>,
}

#[derive(Default)]
struct FuzzPlayer {
    active: Mutex<bool>,
    started: Mutex<Option<bool>>,
    last_exit: Mutex<Option<PlayerExit>>,
    fail_play: AtomicBool,
}

impl AudioPlayback for FuzzPlayer {
    fn play_station(&self, _station: &Station) -> Result<(), PlaybackError> {
        if self.fail_play.load(Ordering::Relaxed) {
            return Err(PlaybackError::PlayerUnavailable("fuzz failure".into()));
        }
        *self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        *self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        *self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn playback_started(&self) -> Option<bool> {
        *self.started.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        *self.last_exit.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

struct StubResolver(bool);

impl StreamResolver for StubResolver {
    fn resolve(&self, _url: &str, _cancel: &AtomicBool) -> PlaylistResolution {
        if self.0 {
            PlaylistResolution::Streams(vec![
                "https://primary.test/stream.mp3".to_owned(),
                "https://backup.test/stream.mp3".to_owned(),
            ])
        } else {
            PlaylistResolution::Failed(PlaylistFailure::Unreachable)
        }
    }
}

fuzz_target!(|scenario: Scenario| {
    let Ok(s1) = Station::new("One", "https://one.test/live.pls", "rock") else {
        return;
    };
    let Ok(s2) = Station::new("Two", "https://two.test/stream.mp3", "jazz") else {
        return;
    };
    let stations = vec![s1, s2];
    let player = Arc::new(FuzzPlayer::default());
    player.fail_play.store(scenario.fail_play, Ordering::Relaxed);

    struct SharedPlayer(Arc<FuzzPlayer>);
    impl AudioPlayback for SharedPlayer {
        fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
            self.0.play_station(station)
        }
        fn stop_playback(&self) -> Result<(), PlaybackError> {
            self.0.stop_playback()
        }
        fn is_active(&self) -> bool {
            self.0.is_active()
        }
        fn playback_started(&self) -> Option<bool> {
            self.0.playback_started()
        }
        fn last_exit(&self) -> Option<PlayerExit> {
            self.0.last_exit()
        }
    }

    let repo = InMemoryStationRepository::with_seed_stations(stations.clone());
    let policy = ReconnectPolicy {
        max_reconnects: 2,
        base_delay: Duration::ZERO,
        stable_after: Duration::from_secs(1),
        start_timeout: Duration::from_secs(1),
    };
    let mut service = PlaybackService::new(repo, SharedPlayer(Arc::clone(&player)))
        .with_resolver(Arc::new(StubResolver(scenario.resolver_returns_streams)))
        .with_reconnect_policy(policy);

    for op in scenario.ops.into_iter().take(64) {
        match op {
            Op::Select(idx) => {
                let id = &stations[usize::from(idx) % stations.len()].id;
                let _ = service.select_station(id);
            }
            Op::PlaySelected => {
                let _ = service.play_selected();
            }
            Op::PlayNext => {
                let _ = service.play_next();
            }
            Op::Stop => {
                let _ = service.stop();
            }
            Op::ToggleSelected => {
                let _ = service.toggle_selected();
            }
            Op::Reconcile => {
                let _ = service.reconcile_playback();
            }
            Op::SetPlayerActive(active) => {
                *player.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = active;
            }
            Op::SetPlayerStarted(started) => {
                *player.started.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = started;
            }
            Op::SetExit(failed) => {
                *player.last_exit.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(if failed {
                        PlayerExit::Failed
                    } else {
                        PlayerExit::Interrupted
                    });
            }
            Op::EmitSnapshot => {
                let mut sink = radio_slate::infrastructure::BufferedSink::new();
                let state = service.playback_state();
                let _ = service.emit_snapshot(&state, None, &mut sink);
            }
        }
        let state = service.presentation_state();
        if let PlaybackState::Playing(sel) | PlaybackState::Buffering(sel) = &state {
            assert!(stations.iter().any(|s| &s.id == sel.station_id()));
        }
    }
});
