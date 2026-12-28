#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "golden vector test fixture must deserialize cleanly"
)]

use serde::Deserialize;
use shoutkit_core::metadata::{AudioTrackInfo, is_likely_song_title, parse_track};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataGoldenFile {
    schema_version: u32,
    parse_track: Vec<ParseTrackCase>,
    song_title_filter: Vec<SongTitleFilterCase>,
}

#[derive(Deserialize)]
struct ParseTrackCase {
    name: String,
    raw: String,
    artist: Option<String>,
    title: Option<String>,
}

#[derive(Deserialize)]
struct SongTitleFilterCase {
    name: String,
    title: Option<String>,
    artist: Option<String>,
    station: String,
    expected: bool,
}

#[test]
fn matches_shared_metadata_golden_vectors() {
    let raw = include_str!("fixtures/metadata-golden-vectors.json");
    let golden: MetadataGoldenFile = serde_json::from_str(raw).unwrap();

    assert_eq!(golden.schema_version, 1);
    assert!(!golden.parse_track.is_empty());
    assert!(!golden.song_title_filter.is_empty());

    for case in &golden.parse_track {
        let got = parse_track(&case.raw);
        let expected = AudioTrackInfo::new(case.title.clone(), case.artist.clone());
        assert_eq!(got, expected, "parseTrack vector '{}'", case.name);
    }

    for case in &golden.song_title_filter {
        let info = AudioTrackInfo::new(case.title.clone(), case.artist.clone());
        let got = is_likely_song_title(&info, &case.station);
        assert_eq!(got, case.expected, "songTitleFilter vector '{}'", case.name);
    }
}
