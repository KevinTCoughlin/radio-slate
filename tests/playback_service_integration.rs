#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::dbg_macro,
    clippy::todo,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use radio_slate::application::playlist::{PlaylistResolution, StreamResolver};
use radio_slate::application::{AudioPlayback, PlaybackService, PlayerExit, ReconnectPolicy};
use radio_slate::domain::{PlaybackError, PlaybackState, Station};
use radio_slate::infrastructure::{InMemoryStationRepository, curl_resolver};

#[derive(Default)]
struct RecordingPlayer {
    played_urls: Mutex<Vec<String>>,
    stopped: Mutex<usize>,
    active: Mutex<bool>,
    started: Mutex<Option<bool>>,
    progress: Mutex<Option<Instant>>,
    last_exit: Mutex<Option<PlayerExit>>,
}

impl AudioPlayback for RecordingPlayer {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
        self.played_urls.lock().unwrap().push(station.url.clone());
        *self.active.lock().unwrap() = true;
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        *self.stopped.lock().unwrap() += 1;
        *self.active.lock().unwrap() = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        *self.active.lock().unwrap()
    }

    fn playback_started(&self) -> Option<bool> {
        *self.started.lock().unwrap()
    }

    fn last_playback_progress(&self) -> Option<Instant> {
        *self.progress.lock().unwrap()
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        *self.last_exit.lock().unwrap()
    }
}

struct BlockingResolver {
    entered: mpsc::Sender<()>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
    saw_cancel: Arc<AtomicBool>,
}

impl StreamResolver for BlockingResolver {
    fn resolve(&self, _url: &str, cancel: &AtomicBool) -> PlaylistResolution {
        let _ = self.entered.send(());
        if let Some(rx) = self.release.lock().unwrap().take() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
        self.saw_cancel
            .store(cancel.load(Ordering::Relaxed), Ordering::Relaxed);
        PlaylistResolution::Streams(vec!["https://a.test/late-entry.mp3".to_owned()])
    }
}

#[test]
fn playback_service_transitions_through_play_and_stop() {
    let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
    let repository = InMemoryStationRepository::with_seed_stations(vec![station.clone()]);
    let player = RecordingPlayer::default();
    let mut service = PlaybackService::new(repository, player, curl_resolver());

    service.select_station(&station.id).unwrap();
    let playing = service.play_selected().unwrap();
    let stopped = service.stop().unwrap();

    assert!(matches!(playing, PlaybackState::Playing(_)));
    assert_eq!(stopped, PlaybackState::Stopped);
}

#[test]
fn switch_during_slow_playlist_resolution_does_not_overwrite_new_station() {
    let station_a = Station::new("Alpha", "https://a.test/listen.pls", "rock").unwrap();
    let station_b = Station::new("Beta", "https://b.test/live.mp3", "jazz").unwrap();
    let repository =
        InMemoryStationRepository::with_seed_stations(vec![station_a.clone(), station_b.clone()]);

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let resolver = Arc::new(BlockingResolver {
        entered: entered_tx,
        release: Mutex::new(Some(release_rx)),
        saw_cancel: Arc::clone(&saw_cancel),
    });

    let mut service = PlaybackService::new(repository, RecordingPlayer::default(), resolver);

    service.select_station(&station_a.id).unwrap();
    let buffering = service.play_selected().unwrap();
    assert!(matches!(buffering, PlaybackState::Buffering(_)));
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    // Switching to Station B cancels A's in-flight playlist resolution.
    service.select_station(&station_b.id).unwrap();
    let playing_b = service.play_selected().unwrap();
    assert_eq!(
        playing_b,
        PlaybackState::Playing(service.selected_station().unwrap())
    );

    // Unblock Station A late and verify B remains unaffected.
    let _ = release_tx.send(());
    std::thread::sleep(Duration::from_millis(50));
    let after = service.reconcile_playback();

    assert_eq!(
        after,
        PlaybackState::Playing(service.selected_station().unwrap())
    );
    assert_eq!(
        service.selected_station().unwrap().station_id(),
        &station_b.id
    );
    assert_eq!(
        service
            .stream_candidates()
            .map(radio_slate::application::StreamCandidates::current),
        Some("https://b.test/live.mp3")
    );
    assert!(saw_cancel.load(Ordering::Relaxed));
}

#[test]
fn play_then_drop_recovers_with_reconnect_without_losing_station() {
    let station = Station::new("Recovery", "https://rec.test/stream.mp3", "news").unwrap();
    let repository = InMemoryStationRepository::with_seed_stations(vec![station.clone()]);
    let player = Arc::new(RecordingPlayer::default());

    struct SharedPlayer(Arc<RecordingPlayer>);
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
        fn last_playback_progress(&self) -> Option<Instant> {
            self.0.last_playback_progress()
        }
        fn last_exit(&self) -> Option<PlayerExit> {
            self.0.last_exit()
        }
    }

    let policy = ReconnectPolicy {
        max_reconnects: 2,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        outage_limit: Duration::ZERO,
        stable_after: Duration::from_secs(10),
        start_timeout: Duration::from_secs(5),
    };
    let mut service = PlaybackService::new(
        repository,
        SharedPlayer(Arc::clone(&player)),
        curl_resolver(),
    )
    .with_reconnect_policy(policy);
    service.select_station(&station.id).unwrap();
    service.play_selected().unwrap();

    // Mark stream active & started, then simulate a transient player exit.
    *player.started.lock().unwrap() = Some(true);
    *player.progress.lock().unwrap() = Some(Instant::now());
    service.reconcile_playback();

    *player.active.lock().unwrap() = false;
    *player.last_exit.lock().unwrap() = Some(PlayerExit::Failed);
    let waiting = service.reconcile_playback();
    assert!(matches!(waiting, PlaybackState::Buffering(_)));

    let reconnected = service.reconcile_playback();
    assert!(matches!(reconnected, PlaybackState::Playing(_)));
    assert_eq!(player.played_urls.lock().unwrap().len(), 2);
}
