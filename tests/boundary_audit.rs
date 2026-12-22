#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "boundary audit tests assert invariants directly"
)]

use std::{fs, path::Path};

use radio_slate::core::{
    artwork::{
        AlbumArtCache, TrackKey, detect_image, extract_ico_png, is_web_page, parse_response,
        search_url,
    },
    audio_levels::AudioSpectrumAnalyzer,
    directory::{parse_radio_browser_stations, sanitize_http_url},
    metadata::{is_likely_song_title, parse_track},
    playback::{EqualizerPreset, SleepTimerMs, band_levels},
};
use radio_slate::domain::station::sanitize_favicon_url;
use radio_slate::domain::{Station, station_name_from_url};
use radio_slate::infrastructure::audio_player::observe_playback_output;
use radio_slate::infrastructure::import_export;
use radio_slate::infrastructure::playlist::parsers::{
    is_hls, parse, parse_asx, parse_m3u, parse_pls, parse_xspf, sniff_format,
};
use radio_slate::infrastructure::redact_url;

fn corpus_files(dir: &Path) -> Vec<Vec<u8>> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        if let Ok(bytes) = fs::read(entry.path()) {
            out.push(bytes);
        }
    }
    out
}

#[test]
fn replay_checked_in_fuzz_corpora_without_panics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus");
    assert!(root.exists(), "checked-in fuzz/corpus directory missing");

    for bytes in corpus_files(&root.join("icy_metadata")) {
        let raw = String::from_utf8_lossy(&bytes);
        let info = parse_track(&raw);
        let _ = is_likely_song_title(&info, "KEXP");
    }

    for bytes in corpus_files(&root.join("playlists")) {
        let text = String::from_utf8_lossy(&bytes);
        let fmt = sniff_format(&text);
        let _ = is_hls(&text);
        let _ = parse(&text, fmt);
        let _ = parse_pls(&text);
        let _ = parse_m3u(&text);
        let _ = parse_xspf(&text);
        let _ = parse_asx(&text);
        let _ = import_export::parse_pls(&text);
        let _ = import_export::parse_m3u(&text);
    }

    for bytes in corpus_files(&root.join("urls_and_redact")) {
        let text = String::from_utf8_lossy(&bytes);
        let once = redact_url(&text);
        assert_eq!(once, redact_url(&once));
        let _ = sanitize_favicon_url(&text);
        let _ = sanitize_http_url(&text);
        let _ = station_name_from_url(&text);
        if let Ok(station) = Station::new("Audit", &text, "rock") {
            assert!(station.validate().is_ok());
        }
    }

    for bytes in corpus_files(&root.join("artwork_guard")) {
        let _ = is_web_page(None, &bytes);
        let _ = detect_image(&bytes);
        let _ = extract_ico_png(&bytes);
        let _ = parse_response(&bytes);
    }

    for bytes in corpus_files(&root.join("mpv_observation")) {
        let _ = observe_playback_output("https://radio.example/live.mp3", true, &bytes);
        let _ = observe_playback_output("https://radio.example/live.mp3", false, &bytes);
    }

    for bytes in corpus_files(&root.join("directory_json")) {
        let parsed = parse_radio_browser_stations(&bytes, 50).unwrap();
        assert!(parsed.len() <= 50);
    }
}

#[test]
fn ico_parser_rejects_integer_overflows_and_truncated_headers() {
    // Malformed ICO claiming u16::MAX entries inside 6 bytes
    let huge_count = [0_u8, 0, 1, 0, 0xFF, 0xFF];
    assert!(extract_ico_png(&huge_count).is_none());
    assert!(detect_image(&huge_count).is_none());

    // Malformed ICO entry whose offset + size overflows u32 / usize
    let mut overflow = vec![0, 0, 1, 0, 1, 0];
    overflow.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
    overflow.extend_from_slice(&u32::MAX.to_le_bytes()); // size
    overflow.extend_from_slice(&u32::MAX.to_le_bytes()); // offset
    assert!(extract_ico_png(&overflow).is_none());

    // Non-PNG ICO payload (BMP/junk) must not be emitted as PNG
    let mut bmp_ico = vec![0, 0, 1, 0, 1, 0];
    bmp_ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
    bmp_ico.extend_from_slice(&4u32.to_le_bytes());
    bmp_ico.extend_from_slice(&22u32.to_le_bytes());
    bmp_ico.extend_from_slice(b"BM\x00\x00");
    assert!(extract_ico_png(&bmp_ico).is_none());
}

#[test]
fn nested_self_referential_icy_metadata_terminates_without_leaking() {
    let deep = r#"StreamTitle=' - StreamTitle=" - StreamTitle=\' - text="Spot Block End"\'"';"#;
    let info = parse_track(deep);
    assert!(info.title.is_none() || !is_likely_song_title(&info, "Station"));

    let cue = r#"text="Spot Block Start" amgTrackId="123" length="00:00:30""#;
    assert!(parse_track(cue).is_empty());

    let song = "StreamTitle='Joni Mitchell - Both Sides, Now';";
    let parsed = parse_track(song);
    assert_eq!(parsed.artist.as_deref(), Some("Joni Mitchell"));
    assert_eq!(parsed.title.as_deref(), Some("Both Sides, Now"));
    assert!(is_likely_song_title(&parsed, "Radio Paradise"));
}

#[test]
fn mpv_and_ffplay_observation_survive_overlong_and_ansi_lines() {
    let mut overlong = vec![b'a'; 10_000];
    overlong.push(b'\n');
    overlong.extend_from_slice(b"\r\x1b[K\x1b[Aradio-slate:title=Orbital - Halcyon\n");
    assert_eq!(
        observe_playback_output("https://radio.example/live.mp3", true, &overlong).as_deref(),
        Some("Orbital - Halcyon")
    );

    // Invalid UTF-8 bytes before a clean StreamTitle line must not wedge reader
    let mut mixed = vec![0xFF, 0xFE, b'\n'];
    mixed.extend_from_slice(b"  icy-title : Burial - Archangel\n");
    assert_eq!(
        observe_playback_output("https://radio.example/live.mp3", false, &mixed).as_deref(),
        Some("Burial - Archangel")
    );
}

#[test]
fn core_bounds_and_url_safety_invariants_hold() {
    assert!(search_url("Artist", "Song", Some("XX")).is_some());
    assert!(sanitize_http_url("https://user:pass@evil.example/live").is_none());
    assert!(sanitize_favicon_url("javascript:alert(1)").is_none());

    let mut cache = AlbumArtCache::new(1);
    let key = TrackKey::of(Some("Artist"), Some("Track")).unwrap();
    cache.insert(key.clone(), None);
    assert_eq!(cache.len(), 1);
    assert!(cache.contains(&key));

    let mut timer = SleepTimerMs::new();
    timer.arm(1_000, u64::MAX - 500);
    assert_eq!(timer.remaining_ms(u64::MAX), Some(0));
    assert!(timer.poll_expired(u64::MAX));

    for &preset in &EqualizerPreset::ALL {
        let gains = band_levels(preset, 10, -12.0, 12.0);
        assert_eq!(gains.len(), 10);
        assert!(
            gains
                .iter()
                .all(|g| g.is_finite() && (-12.0..=12.0).contains(g))
        );
    }

    let mut analyzer = AudioSpectrumAnalyzer::default();
    assert!(analyzer.levels_for_mono(&[f32::NAN; 1024], -1.0).is_none());
}
