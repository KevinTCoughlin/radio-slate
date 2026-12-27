#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests use unwrap/expect for setup and assertions"
)]

//! Soak, boot, and hot-path profiling regression suite.
//!
//! Fast regression tests run in standard `cargo test`. Run the full soak and
//! boot profiling suite with:
//! `cargo test --locked --profile release-fast --all-features --test soak_and_boot_profile -- --ignored --nocapture`

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use radio_slate::{
    application::{
        AudioPlayback, PlaybackService,
        playlist::{PlaylistResolver, PlaylistResponse, PlaylistSource},
    },
    core::{
        audio_levels::{
            AudioSpectrumAnalyzer, AutoGain, DEFAULT_BAND_COUNT, DEFAULT_FLOOR_DB,
            DEFAULT_FRAME_SIZE, DEFAULT_MAX_FREQ_HZ, DEFAULT_MIN_FREQ_HZ,
            DEFAULT_TILT_DB_PER_OCTAVE, smooth_levels_in_place,
        },
        directory::parse_radio_browser_stations,
        metadata::{is_likely_song_title, parse_track},
    },
    domain::{PlaybackError, PlaybackState, Station, StationRepository, sanitize_diagnostic_text},
    infrastructure::{InMemoryStationRepository, JsonStationRepository},
};
use url::Url;

fn unique_temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "radio-slate-soak-{label}-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        Self(unique_temp_dir(label))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_radio_browser_payload(count: usize, include_malformed: bool) -> String {
    let mut json = String::with_capacity(count * 768);
    json.push('[');
    let mut first = true;
    for i in 0..count {
        if !first {
            json.push(',');
        }
        first = false;
        if include_malformed && i % 7 == 0 {
            json.push_str(r#"{"name":"Bad Scheme","url_resolved":"javascript:alert(1)","url":"ftp://example.invalid/a","tags":"pop"}"#);
            continue;
        }
        if include_malformed && i % 11 == 0 {
            json.push_str("12345");
            continue;
        }
        let _ = write!(
            json,
            concat!(
                r#"{{"changeuuid":"chg-{i}","stationuuid":"uuid-{i}","serveruuid":"srv-{i}","#,
                r#""name":"Station {i} FM","url":"https://stream{i}.example.invalid/live.mp3","#,
                r#""url_resolved":"https://cdn{i}.example.invalid/stream.aac","#,
                r#""homepage":"https://home{i}.example.invalid/","#,
                r#""favicon":"https://cdn{i}.example.invalid/icon.png","#,
                r#""tags":"jazz,electronic,ambient","country":"United States","#,
                r#""countrycode":"US","iso_3166_2":"US-WA","state":"Washington","#,
                r#""language":"english","languagecodes":"en","votes":{votes},"#,
                r#""lastchangetime":"2026-12-27 12:00:00","lastchangetime_iso8601":"2026-12-27T12:00:00Z","#,
                r#""codec":"AAC","bitrate":{bitrate},"hls":0,"lastcheckok":1,"#,
                r#""lastchecktime":"2026-12-27 12:00:00","lastchecktime_iso8601":"2026-12-27T12:00:00Z","#,
                r#""lastcheckoktime":"2026-12-27 12:00:00","lastcheckoktime_iso8601":"2026-12-27T12:00:00Z","#,
                r#""lastlocalchecktime":"2026-12-27 12:00:00","lastlocalchecktime_iso8601":"2026-12-27T12:00:00Z","#,
                r#""clicktimestamp":"2026-12-27 12:00:00","clicktimestamp_iso8601":"2026-12-27T12:00:00Z","#,
                r#""clickcount":500,"clicktrend":12,"ssl_error":0,"geo_lat":47.6,"geo_long":-122.3,"#,
                r#""geo_distance":null,"has_extended_info":true}}"#
            ),
            i = i,
            votes = 100 + i,
            bitrate = 64 + (i % 5) * 64,
        );
    }
    json.push(']');
    json
}

#[derive(Default)]
struct CountingFakeState {
    active_url: Option<String>,
    starts: usize,
    stops: usize,
    revision: u64,
    title: Option<String>,
}

#[derive(Default)]
struct CountingFakePlayer {
    state: Mutex<CountingFakeState>,
}

impl AudioPlayback for CountingFakePlayer {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
        let mut s = self.state.lock().unwrap();
        s.starts += 1;
        s.active_url = Some(station.url.clone());
        s.revision += 1;
        s.title = Some(format!("Artist {} - Track {}", s.starts, station.name));
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        let mut s = self.state.lock().unwrap();
        if s.active_url.take().is_some() {
            s.stops += 1;
        }
        s.title = None;
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.state.lock().unwrap().active_url.is_some()
    }

    fn current_track_raw(&self) -> Option<String> {
        self.state.lock().unwrap().title.clone()
    }

    fn track_revision(&self) -> u64 {
        self.state.lock().unwrap().revision
    }
}

struct MapPlaylistSource {
    bodies: HashMap<String, String>,
}

impl PlaylistSource for MapPlaylistSource {
    fn fetch(&self, url: &Url, _timeout: Duration) -> PlaylistResponse {
        match self.bodies.get(url.as_str()) {
            Some(body) => PlaylistResponse::Body {
                text: body.clone(),
                final_url: url.clone(),
            },
            None => PlaylistResponse::Unreachable,
        }
    }
}

#[test]
fn bulk_colliding_station_add_many_preserves_distinct_ids_and_lookup() {
    let dir = TempDirGuard::new("bulk-add");
    let path = dir.path().join("stations.json");
    let mut repo = JsonStationRepository::open(&path).unwrap();

    let mut batch = Vec::with_capacity(210);
    for i in 0..200 {
        let url = format!("https://ice{i}.example.invalid/groovesalad.mp3");
        batch.push(Station::new("SomaFM Groove Salad", &url, "Ambient").unwrap());
    }
    // Include duplicates by URL that must be deduplicated cleanly.
    for i in 0..10 {
        let url = format!("https://ice{i}.example.invalid/groovesalad.mp3");
        batch.push(Station::new("SomaFM Groove Salad", &url, "Ambient").unwrap());
    }

    let added = repo.add_many(batch).unwrap();
    assert_eq!(added, 200);
    assert_eq!(repo.len(), 201); // 1 default station + 200 unique stations

    let ids: HashSet<_> = repo.list().into_iter().map(|s| s.id).collect();
    assert_eq!(
        ids.len(),
        201,
        "every station must have a distinct StationId"
    );
    assert!(repo.first().is_some());

    // Round-trip reopen from disk and verify fast-path decoding preserves every station.
    let reopened = JsonStationRepository::open(&path).unwrap();
    assert_eq!(reopened.len(), 201);
    for station in repo.list() {
        assert_eq!(reopened.get(&station.id).as_ref(), Some(&station));
    }
}

#[test]
fn radio_browser_streaming_parser_enforces_limit_and_skips_malformed_entries() {
    let payload = build_radio_browser_payload(120, true);
    let stations = parse_radio_browser_stations(payload.as_bytes(), 40).unwrap();
    assert_eq!(stations.len(), 40);
    assert!(
        stations
            .iter()
            .all(|s| s.url.starts_with("https://cdn") && s.country_code.as_deref() == Some("US"))
    );
    assert!(stations.iter().all(|s| s.bitrate.is_some()));
}

#[test]
fn playback_service_rapid_station_switching_and_playlist_failover() {
    let mut bodies = HashMap::new();
    bodies.insert(
        "https://lists.example.invalid/one.pls".to_owned(),
        "[playlist]\nFile1=https://stream-pls.example.invalid/live.mp3\nNumberOfEntries=1\n"
            .to_owned(),
    );
    bodies.insert(
        "https://lists.example.invalid/two.m3u".to_owned(),
        "#EXTM3U\n#EXTINF:-1,Stream Two\nhttps://stream-m3u.example.invalid/live.aac\n".to_owned(),
    );
    bodies.insert(
        "https://lists.example.invalid/three.xspf".to_owned(),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<playlist version="1"><trackList><track><location>https://stream-xspf.example.invalid/live.ogg</location></track></trackList></playlist>"#
            .to_owned(),
    );
    bodies.insert(
        "https://lists.example.invalid/four.asx".to_owned(),
        r#"<asx version="3.0"><entry><ref href="https://stream-asx.example.invalid/live.mp3"/></entry></asx>"#
            .to_owned(),
    );

    let stations = vec![
        Station::new(
            "Direct One",
            "https://direct1.example.invalid/live.mp3",
            "Jazz",
        )
        .unwrap(),
        Station::new(
            "PLS Station",
            "https://lists.example.invalid/one.pls",
            "Rock",
        )
        .unwrap(),
        Station::new(
            "M3U Station",
            "https://lists.example.invalid/two.m3u",
            "Pop",
        )
        .unwrap(),
        Station::new(
            "XSPF Station",
            "https://lists.example.invalid/three.xspf",
            "News",
        )
        .unwrap(),
        Station::new(
            "ASX Station",
            "https://lists.example.invalid/four.asx",
            "Talk",
        )
        .unwrap(),
    ];
    let repo = InMemoryStationRepository::with_seed_stations(stations);
    let resolver = Arc::new(PlaylistResolver::new(Arc::new(MapPlaylistSource {
        bodies,
    })));
    let mut service = PlaybackService::new(repo, CountingFakePlayer::default(), resolver);

    for _ in 0..40 {
        let _ = service.play_next().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(service.playback_state(), PlaybackState::Buffering(_))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(2));
            let _ = service.reconcile_playback();
        }
        assert!(
            matches!(service.playback_state(), PlaybackState::Playing(_)),
            "expected Playing after resolving, got {:?}",
            service.playback_state()
        );
    }

    service.stop().unwrap();
    assert_eq!(service.playback_state(), PlaybackState::Stopped);
}

#[test]
#[ignore = "profiling soak suite; run explicitly with --ignored --nocapture"]
fn soak_and_boot_profile_suite() {
    println!("=== ShoutKit / Radio Slate Soak & Boot Profile Suite ===");

    // 1. Boot & Store Scaling (1,000 stations + colliding add_many + reopen)
    {
        let dir = TempDirGuard::new("profile-store");
        let path = dir.path().join("stations.json");
        let mut repo = JsonStationRepository::open(&path).unwrap();

        let seed: Vec<Station> = (0..1_000)
            .map(|i| {
                let name = format!("Radio Station {i}");
                let url = format!("https://seed{i}.example.invalid/stream.aac");
                Station::new(&name, &url, if i % 2 == 0 { "Jazz" } else { "Electronic" }).unwrap()
            })
            .collect();
        let t_seed = Instant::now();
        let added_seed = repo.add_many(seed).unwrap();
        let seed_elapsed = t_seed.elapsed();
        assert_eq!(added_seed, 1_000);

        let t_open = Instant::now();
        let mut reopened = JsonStationRepository::open(&path).unwrap();
        let open_1k_elapsed = t_open.elapsed();
        assert_eq!(reopened.len(), 1_001);

        let colliding: Vec<Station> = (0..1_000)
            .map(|i| {
                let url = format!("https://collide{i}.example.invalid/live.mp3");
                Station::new("Colliding Radio Name", &url, "Ambient").unwrap()
            })
            .collect();
        let t_collide = Instant::now();
        let added_collide = reopened.add_many(colliding).unwrap();
        let collide_elapsed = t_collide.elapsed();
        assert_eq!(added_collide, 1_000);
        assert_eq!(reopened.len(), 2_001);

        let t_open_2k = Instant::now();
        let reopened_2k = JsonStationRepository::open(&path).unwrap();
        let open_2k_elapsed = t_open_2k.elapsed();
        assert_eq!(reopened_2k.len(), 2_001);

        println!(
            "[store] seed_1k={seed_elapsed:?} open_1k={open_1k_elapsed:?} add_many_1k_colliding={collide_elapsed:?} open_2k={open_2k_elapsed:?}"
        );
        if !cfg!(debug_assertions) {
            assert!(
                collide_elapsed < Duration::from_millis(500),
                "1,000-station colliding add_many exceeded 500ms budget: {collide_elapsed:?}"
            );
        }
    }

    // 2. Radio-Browser Streaming Deserialization Soak (100x 100-station payload)
    {
        let payload = build_radio_browser_payload(100, false);
        let t_dir = Instant::now();
        let mut total_parsed = 0usize;
        for _ in 0..100 {
            let parsed = parse_radio_browser_stations(payload.as_bytes(), 75).unwrap();
            total_parsed += parsed.len();
        }
        let dir_elapsed = t_dir.elapsed();
        assert_eq!(total_parsed, 7_500);
        println!(
            "[directory] 100x parse_radio_browser_stations(100 objs, limit=75, payload={} B) -> {dir_elapsed:?}",
            payload.len()
        );
    }

    // 3. Playback & Subprocess Lifecycle Soak (Unix child-driver isolation)
    #[cfg(unix)]
    {
        let t_proc = Instant::now();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "soak_subprocess_driver",
            ])
            .output()
            .unwrap();
        let proc_elapsed = t_proc.elapsed();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "soak_subprocess_driver failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        for line in stdout
            .lines()
            .filter(|l| l.starts_with("[subprocess]") || l.starts_with("[config]"))
        {
            println!("{line}");
        }
        println!("[subprocess_total] wall={proc_elapsed:?}");
    }

    // 4. Core DSP, Metadata & Diagnostic Redaction Soak
    {
        let mut analyzer = AudioSpectrumAnalyzer::new(
            DEFAULT_FRAME_SIZE,
            DEFAULT_BAND_COUNT,
            DEFAULT_MIN_FREQ_HZ,
            DEFAULT_MAX_FREQ_HZ,
            DEFAULT_FLOOR_DB,
            DEFAULT_TILT_DB_PER_OCTAVE,
        )
        .unwrap();
        let mut auto_gain = AutoGain::new();
        let mut smoothed = vec![0.0_f32; DEFAULT_BAND_COUNT];
        let mut frame: Vec<f32> = (0..DEFAULT_FRAME_SIZE)
            .map(|i| {
                let t = i as f32 / 44_100.0;
                0.5 * (std::f32::consts::TAU * 440.0 * t).sin()
                    + 0.25 * (std::f32::consts::TAU * 2_200.0 * t).sin()
            })
            .collect();

        let t_dsp = Instant::now();
        for step in 0..10_000_u64 {
            if step == 5_000 {
                frame[17] = f32::NAN;
                frame[42] = f32::INFINITY;
            } else if step == 5_001 {
                frame[17] = 0.0;
                frame[42] = 0.0;
            }
            let mut levels = analyzer.levels_for_mono(&frame, 44_100.0).unwrap();
            auto_gain.apply_in_place(&mut levels.bands, step * 23);
            smooth_levels_in_place(&mut smoothed, &levels.bands);
        }
        let dsp_elapsed = t_dsp.elapsed();
        assert!(
            smoothed
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        );
        println!("[dsp] 10,000x (FFT + AutoGain + Smooth, 1024 samples) -> {dsp_elapsed:?}");

        let sample_titles = [
            "StreamTitle='Miles Davis - So What';StreamUrl='https://jazz.example.invalid';",
            "title=\"Bicep - Glue\", artist=\"Bicep\", text=\"SPOT_TRITON\"",
            "Khruangbin - Time (You and I)",
            " - - ",
            "Now playing on KEXP 90.3 FM https://kexp.org",
            "Boards of Canada - Roygbiv",
        ];
        let t_meta = Instant::now();
        let mut accepted = 0usize;
        for i in 0..10_000 {
            let raw = sample_titles[i % sample_titles.len()];
            let track = parse_track(raw);
            if is_likely_song_title(&track, "KEXP 90.3 FM") {
                accepted += 1;
            }
        }
        let meta_elapsed = t_meta.elapsed();
        assert!(accepted > 0);
        println!("[metadata] 10,000x (parse_track + is_likely_song_title) -> {meta_elapsed:?}");

        let raw_log = concat!(
            "2026-12-27T12:00:00Z WARN opening ...https://alice:topsecret123@stream.example.invalid/live?token=abc999#frag\n",
            "2026-12-27T12:00:01Z WARN retry bob:hunter2secret@https://cdn.example.invalid/mount\n",
            "2026-12-27T12:00:02Z DEBUG headers {\"Authorization\": \"Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.secretpayload\"}\n",
            "2026-12-27T12:00:03Z INFO playback healthy on KEXP 90.3 FM\n"
        );
        let t_redact = Instant::now();
        let mut last = String::new();
        for _ in 0..500 {
            last = sanitize_diagnostic_text(raw_log);
        }
        let redact_elapsed = t_redact.elapsed();
        assert!(!last.contains("topsecret123"));
        assert!(!last.contains("hunter2secret"));
        assert!(!last.contains("abc999"));
        assert!(!last.contains("secretpayload"));
        println!("[redact] 500x multi-line sanitize_diagnostic_text -> {redact_elapsed:?}");
    }
}

#[cfg(unix)]
#[test]
#[ignore = "child process helper invoked by soak_and_boot_profile_suite"]
fn soak_subprocess_driver() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDirGuard::new("driver");
    let bin_dir = dir.path().join("bin");
    let cfg_dir = dir.path().join("cfg");
    let state_dir = dir.path().join("state");
    let sock_tmp_dir = dir.path().join("tmp");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&state_dir).unwrap();
    fs::create_dir_all(&sock_tmp_dir).unwrap();

    let fake_mpv = bin_dir.join("mpv");
    let script = r#"#!/bin/sh
case "$*" in
  *flood.mp3*)
    printf 'radio-slate:playback-started\nradio-slate:filename=flood.mp3\n'
    awk 'BEGIN { for (i = 0; i < 10000; i++) { printf "radio-slate:position=%d\nradio-slate:title=Artist %d - Song %d\n", i, i, i } }'
    exit 0
    ;;
esac
printf 'radio-slate:playback-started\nradio-slate:position=1\nradio-slate:title=Steady Artist - Steady Song\n'
exec /bin/sleep 30
"#;
    fs::write(&fake_mpv, script).unwrap();
    let mut perms = fs::metadata(&fake_mpv).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_mpv, perms).unwrap();

    let status_out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "soak_subprocess_inner",
        ])
        .env("PATH", format!("{}:/bin:/usr/bin", bin_dir.display()))
        .env("XDG_CONFIG_HOME", &cfg_dir)
        .env("XDG_STATE_HOME", &state_dir)
        .env("TMPDIR", &sock_tmp_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&status_out.stdout);
    let stderr = String::from_utf8_lossy(&status_out.stderr);
    assert!(
        status_out.status.success(),
        "soak_subprocess_inner failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let leftover_tmp: Vec<_> = fs::read_dir(&sock_tmp_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        leftover_tmp.is_empty(),
        "leaked temp socket directories after rapid HttpAudioPlayer switches: {leftover_tmp:?}"
    );
    print!("{stdout}");
}

#[cfg(unix)]
#[test]
#[ignore = "inner child process with isolated PATH and XDG directories"]
fn soak_subprocess_inner() {
    use radio_slate::{
        config::{AppConfig, AppState, FileStore},
        core::{metadata::AudioTrackInfo, playback::EqualizerPreset},
        infrastructure::HttpAudioPlayer,
    };

    // Config save/load + 500 heard track updates
    let store = FileStore::from_env();
    let cfg = AppConfig::default();
    let t_cfg = Instant::now();
    for _ in 0..100 {
        store.save_config(&cfg).unwrap();
    }
    let (loaded, warning) = store.load_config_with_warning();
    assert_eq!(loaded, cfg);
    assert!(warning.is_none());

    let mut state = AppState::default();
    for i in 0..500 {
        state.record_heard_track(
            &AudioTrackInfo {
                title: Some(format!("Song {i}")),
                artist: Some(format!("Artist {}", i % 17)),
            },
            "Soak FM",
        );
    }
    store.save_state(&state).unwrap();
    let cfg_elapsed = t_cfg.elapsed();
    println!("[config] 100x save_config + 500x record_heard_track + save_state -> {cfg_elapsed:?}");

    // Phase A: 20,000-line status + ICY flood through observe_playback_output.
    let player = HttpAudioPlayer::new();
    player.allow_live_sound();
    let flood_station =
        Station::new("Flood FM", "https://soak.example.invalid/flood.mp3", "Test").unwrap();
    let t_flood = Instant::now();
    player.play_station(&flood_station).unwrap();
    let flood_deadline = Instant::now() + Duration::from_secs(10);
    while player.is_active() && Instant::now() < flood_deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let flood_elapsed = t_flood.elapsed();
    let flood_rev = player.track_revision();
    assert!(
        flood_rev >= 10_000,
        "expected track_revision to advance across 10,000 unique ICY titles, got {flood_rev}"
    );
    println!(
        "[subprocess] 20,000-line mpv status+ICY flood -> {flood_elapsed:?} (track_rev={flood_rev})"
    );

    // Phase B: Rapid HttpAudioPlayer start/set_sound/stop lifecycle soak (100 switches).
    let stations: Vec<Station> = (0..10)
        .map(|i| {
            let name = format!("Soak Station {i}");
            let url = format!("https://soak{i}.example.invalid/live.mp3");
            Station::new(&name, &url, "Test").unwrap()
        })
        .collect();
    let presets = EqualizerPreset::ALL;

    let t_switch = Instant::now();
    let mut max_revision = flood_rev;
    for i in 0..100 {
        let station = &stations[i % stations.len()];
        player.play_station(station).unwrap();
        player.set_volume_percent(50 + (i % 40) as u8);
        player.set_equalizer_preset(presets[i % presets.len()]);
        let rev = player.track_revision();
        assert!(rev >= max_revision, "track_revision must be monotonic");
        max_revision = rev;
        let _ = player.current_track_raw();
    }
    player.stop_playback().unwrap();
    assert!(!player.is_active());
    let switch_elapsed = t_switch.elapsed();
    println!(
        "[subprocess] 100x HttpAudioPlayer rapid switches + live sound + clean stop -> {switch_elapsed:?} (max_track_rev={max_revision})"
    );
}
