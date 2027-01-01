#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::dbg_macro,
    clippy::todo,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! The play-time playlist parsers, ported case for case from the browser
//! extension's `test/playlist.test.mjs` and `test/playlist-scan.test.mjs`
//! (shoutkit-browser-extension#287, #289) and shoutkit-android#383's
//! `StreamPlaylistsTest`, so every client reads the same files the same way.
//! The fixtures under `tests/fixtures/playlists` are the extension's, byte
//! for byte (CRLF and BOM included; see the `.gitattributes` beside them).

use std::time::{Duration, Instant};

use proptest::prelude::*;
use radio_slate::application::playlist::entries::{
    self, MAX_BYTES, MAX_ENTRY_LENGTH, MAX_PARSED_ENTRIES, PlaylistEntries, entry_url,
    format_of_content_type, format_of_url, is_html_content_type, is_media_content_type,
    is_playable_stream_url,
};
use radio_slate::application::playlist::parsers::{
    PlaylistFormat, SNIFF_LENGTH, decode_xml_text, is_hls, parse_asx, parse_m3u, parse_pls,
    parse_xspf, sniff_format,
};
use url::Url;

const BASE: &str = "https://radio.example/playlists/live.m3u";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/playlists/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    String::from_utf8(std::fs::read(&path).expect("fixture")).expect("fixtures are UTF-8")
}

fn base(url: &str) -> Url {
    Url::parse(url).unwrap()
}

fn entry(raw: &str) -> Option<String> {
    entry_url(raw, Some(&base(BASE)))
}

fn playlist_entries(text: &str, url: &str) -> PlaylistEntries {
    entries::entries(text, Some(&base(url)))
}

// ── detection ─────────────────────────────────────────────────────────────────

#[test]
fn names_playlists_by_extension_ignoring_query_and_case() {
    assert_eq!(
        format_of_url("http://a.example/listen.pls"),
        Some(PlaylistFormat::Pls)
    );
    assert_eq!(
        format_of_url("http://a.example/LIVE.M3U?x=1"),
        Some(PlaylistFormat::M3u)
    );
    assert_eq!(
        format_of_url("http://a.example/s.xspf#x"),
        Some(PlaylistFormat::Xspf)
    );
    for asx in ["s.asx", "s.wax", "s.wvx"] {
        assert_eq!(
            format_of_url(&format!("http://a.example/{asx}")),
            Some(PlaylistFormat::Asx)
        );
    }
    assert_eq!(format_of_url("http://a.example/s.mp3"), None);
    assert_eq!(format_of_url("http://a.example/pls"), None);
    assert_eq!(format_of_url("http://a.example/x?f=a.pls"), None);
    // HLS is not a list here: mpv and ffplay open it themselves.
    assert_eq!(format_of_url("http://a.example/live.m3u8"), None);
}

#[test]
fn names_playlists_by_content_type() {
    assert_eq!(
        format_of_content_type(Some("audio/x-scpls")),
        Some(PlaylistFormat::Pls)
    );
    assert_eq!(
        format_of_content_type(Some("Audio/X-MpegURL; charset=utf-8")),
        Some(PlaylistFormat::M3u)
    );
    assert_eq!(
        format_of_content_type(Some("application/xspf+xml")),
        Some(PlaylistFormat::Xspf)
    );
    assert_eq!(
        format_of_content_type(Some("video/x-ms-asf")),
        Some(PlaylistFormat::Asx)
    );
    assert_eq!(format_of_content_type(Some("audio/mpeg")), None);
    assert_eq!(format_of_content_type(None), None);
}

#[test]
fn tells_media_types_from_playlist_and_page_types() {
    assert!(is_media_content_type(Some("audio/mpeg")));
    assert!(is_media_content_type(Some("application/ogg")));
    assert!(!is_media_content_type(Some("audio/x-mpegurl")));
    assert!(!is_media_content_type(Some("video/x-ms-asf")));
    assert!(!is_media_content_type(Some("text/plain")));
    assert!(!is_media_content_type(None));
    assert!(is_html_content_type(Some("Text/HTML; charset=utf-8")));
}

#[test]
fn sends_audio_files_straight_to_the_player() {
    assert!(!entries::may_be_unnamed_playlist(
        "https://a.example/live.mp3"
    ));
    assert!(!entries::may_be_unnamed_playlist(
        "https://a.example/live.AAC?x=1"
    ));
    assert!(entries::may_be_unnamed_playlist("https://a.example/stream"));
    assert_eq!(
        entries::kind_of("https://a.example/listen.pls"),
        entries::StreamUrlKind::Playlist
    );
}

#[test]
fn reads_the_format_from_the_body_not_the_name() {
    assert_eq!(sniff_format("[playlist]\nFile1=x"), PlaylistFormat::Pls);
    assert_eq!(sniff_format("\u{feff}  #EXTM3U\n"), PlaylistFormat::M3u);
    assert_eq!(sniff_format("<asx version=\"3.0\">"), PlaylistFormat::Asx);
    assert_eq!(sniff_format("<?xml?><playlist>"), PlaylistFormat::Xspf);
    assert_eq!(sniff_format("File1=http://x"), PlaylistFormat::Pls);
    assert_eq!(sniff_format("http://x"), PlaylistFormat::M3u);
}

#[test]
fn detects_pls_after_leading_semicolon_comments() {
    let text = "\u{feff}  ; Use the separate <asx> playlist for legacy players.\r\n\
                \r\n [PLAYLIST] \r\nFile1=https://radio.example/live";
    assert_eq!(sniff_format(text), PlaylistFormat::Pls);
    assert_eq!(
        playlist_entries(text, BASE).urls,
        ["https://radio.example/live"]
    );
}

#[test]
fn keeps_m3u_entries_after_a_line_that_only_starts_with_the_pls_header() {
    let text = "[playlist]live.mp3\nlive.mp3";
    let padded = format!("{}{text}", " ".repeat(SNIFF_LENGTH - "[playlist]".len()));
    for text in [text, &padded] {
        assert_eq!(sniff_format(text), PlaylistFormat::M3u);
        assert_eq!(
            playlist_entries(text, BASE).urls,
            ["https://radio.example/playlists/live.mp3"]
        );
    }
}

#[test]
fn ignores_commented_out_tags_when_detecting_xml_playlists() {
    let xspf = "<?xml version='1.0'?>\n<!-- Example: <asx> -->\n\
                <playlist><trackList><track><location>https://radio.example/live</location>\
                </track></trackList></playlist>";
    let expected = ["https://radio.example/live"];
    assert_eq!(sniff_format(xspf), PlaylistFormat::Xspf);
    assert_eq!(playlist_entries(xspf, BASE).urls, expected);

    let fragment = "<!-- <ref href='https://old.example/live'/> -->\n\
                    <location>https://radio.example/live</location>";
    assert_eq!(sniff_format(fragment), PlaylistFormat::Xspf);
    assert_eq!(playlist_entries(fragment, BASE).urls, expected);
}

// ── PLS ───────────────────────────────────────────────────────────────────────

#[test]
fn reads_a_somafm_playlist_in_order() {
    assert_eq!(
        parse_pls(&fixture("somafm-groovesalad.pls")),
        [
            "https://ice1.somafm.com/groovesalad-128-mp3",
            "https://ice2.somafm.com/groovesalad-128-mp3",
            "https://ice4.somafm.com/groovesalad-128-mp3",
            "https://ice5.somafm.com/groovesalad-128-mp3",
            "https://ice6.somafm.com/groovesalad-128-mp3",
        ]
    );
}

#[test]
fn reads_mixed_case_keys_crlf_and_out_of_order_numbers() {
    assert_eq!(
        parse_pls(&fixture("shoutcast-tunein.pls")),
        [
            "http://203.0.113.10:8000/;stream.nsv",
            "http://203.0.113.20:8010/stream",
            "http://203.0.113.30:8000/",
        ]
    );
}

#[test]
fn ignores_titles_lengths_and_blank_entries() {
    assert_eq!(
        parse_pls("[playlist]\nTitle1=http://not.example/\nFile1=\nFile2= x "),
        ["x"]
    );
}

#[test]
fn ignores_noncanonical_pls_indices_when_parsing() {
    let text = "[playlist]\nFile0=zero\nFile01=padded\nFILE2=two\nFile1=one";
    assert_eq!(parse_pls(text), ["one", "two"]);
}

#[test]
fn ignores_noncanonical_pls_indices_when_sniffing() {
    assert_eq!(sniff_format("File0=x\nFile01=y"), PlaylistFormat::M3u);
    assert_eq!(sniff_format("File0=x\nFile1=y"), PlaylistFormat::Pls);
}

#[test]
fn reads_pls_entries_only_from_the_playlist_section_when_sections_exist() {
    let text = "\u{feff}File1=prelude\r\n[other]\r\nFile2=other\r\n \
                [PLAYLIST] \r\nFile4=four\r\nFile3=three\r\n[backup]\r\nFile5=backup";
    assert_eq!(parse_pls(text), ["three", "four"]);
    assert!(parse_pls("[other]\nFile1=other").is_empty());
    assert_eq!(parse_pls("File2=two\nFile1=one"), ["one", "two"]);
}

// ── M3U ───────────────────────────────────────────────────────────────────────

#[test]
fn reads_a_one_line_playlist() {
    assert_eq!(
        parse_m3u(&fixture("radiofeeds.m3u")),
        ["http://stream.live.vc.bbcmedia.co.uk/bbc_radio_fourfm"]
    );
}

#[test]
fn reads_extended_m3u_with_a_bom_crlf_and_comments() {
    assert_eq!(
        parse_m3u(&fixture("extended.m3u")),
        [
            "https://stream.radio.example.net/examplefm.aac",
            "http://backup.radio.example.net:8000/examplefm",
            "mms://legacy.radio.example.net/examplefm",
        ]
    );
}

#[test]
fn tells_real_hls_from_a_plain_m3u_saved_as_m3u8() {
    assert!(is_hls(&fixture("bbc-hls-master.m3u8")));
    assert!(!is_hls(&fixture("icecast-mount.m3u8")));
    assert!(!is_hls(&fixture("extended.m3u")));
    assert!(is_hls("#EXTM3U\r\n  #ext-x-version:3\r\n"));
}

// ── XSPF ──────────────────────────────────────────────────────────────────────

#[test]
fn reads_an_icecast_mounts_tracks_not_the_playlists_own_location() {
    assert_eq!(
        parse_xspf(&fixture("icecast-mount.xspf")),
        [
            "http://icecast.example.org:8000/jazz-cafe.ogg?type=live&quality=high",
            "https://cdn.example.org/jazz-cafe.mp3?a=1&b=2",
        ]
    );
}

#[test]
fn expands_no_dtd_entity() {
    assert_eq!(
        parse_xspf(&fixture("xxe.xspf")),
        [
            "&xxe;",
            "&lol2;",
            "file:///etc/passwd",
            "https://safe.example.org/live.mp3",
        ]
    );
    assert_eq!(
        playlist_entries(&fixture("xxe.xspf"), "https://pl.example/x.xspf").urls,
        ["https://safe.example.org/live.mp3"]
    );
}

#[test]
fn decodes_only_predefined_and_numeric_entities() {
    assert_eq!(
        decode_xml_text("a&amp;b&#233;&#x41;&lt;&nbsp;&#0;&#xD800;"),
        "a&béA<&nbsp;&#0;&#xD800;"
    );
    assert_eq!(decode_xml_text("&#x1F4FB;&#99999999;"), "📻&#99999999;");
}

#[test]
fn skips_self_closing_xspf_locations_before_a_playable_track() {
    for empty in [
        "<location/>",
        "<location />",
        "<location xml:base=\"feeds/\"/>",
    ] {
        let playlist = format!(
            "<playlist><trackList><track>{empty}</track>\
             <track><location>https://radio.example/live</location></track></trackList></playlist>"
        );
        assert_eq!(
            parse_xspf(&playlist),
            ["https://radio.example/live"],
            "{empty}"
        );
    }
}

#[test]
fn self_closing_tracklist_does_not_leak_playlist_location() {
    for empty_tracklist in ["<trackList/>", "<trackList />", "<trackList></trackList>"] {
        let playlist = format!(
            "<playlist><location>https://radio.example/playlist.xspf</location>\
             {empty_tracklist}</playlist>"
        );
        assert!(
            parse_xspf(&playlist).is_empty(),
            "{empty_tracklist} should not fall back to the playlist-level <location>"
        );
        assert!(
            playlist_entries(&playlist, "https://radio.example/other.xspf")
                .urls
                .is_empty(),
            "{empty_tracklist} should yield no playable entries"
        );
    }
}

#[test]
fn ignores_playlist_location_after_tracklist_end_or_self_closing_tracklist() {
    let trailing_after_closed = "<playlist><trackList>\
        <track><location>https://radio.example/live.mp3</location></track>\
        </trackList><location>https://radio.example/playlist.xspf</location></playlist>";
    assert_eq!(
        parse_xspf(trailing_after_closed),
        ["https://radio.example/live.mp3"]
    );
    assert_eq!(
        playlist_entries(trailing_after_closed, "https://radio.example/other.xspf").urls,
        ["https://radio.example/live.mp3"]
    );

    let trailing_after_spaced_close = "<playlist><trackList>\
        <track><location>https://radio.example/live.mp3</location></track>\
        </TRACKLIST \n><location>https://radio.example/playlist.xspf</location></playlist>";
    assert_eq!(
        parse_xspf(trailing_after_spaced_close),
        ["https://radio.example/live.mp3"]
    );

    for empty_tracklist in [
        "<trackList/>",
        "<trackList />",
        "<trackList xml:base=\"feeds/\"/>",
        "<trackList></trackList>",
    ] {
        let playlist = format!(
            "<playlist>{empty_tracklist}\
             <location>https://radio.example/playlist.xspf</location></playlist>"
        );
        assert!(
            parse_xspf(&playlist).is_empty(),
            "{empty_tracklist} should not scan past the empty trackList into playlist <location>"
        );
        assert!(
            playlist_entries(&playlist, "https://radio.example/other.xspf")
                .urls
                .is_empty(),
            "{empty_tracklist} should yield no playable entries"
        );
    }

    // An unclosed <location> inside <trackList> must not swallow </trackList>
    // and match a trailing playlist-level </location>.
    assert!(
        parse_xspf(
            "<playlist><trackList><track><location>https://radio.example/a</track>\
         </trackList><location>https://radio.example/playlist.xspf</location></playlist>"
        )
        .is_empty()
    );

    // An unclosed <trackList ... open tag has no track list body.
    assert!(
        parse_xspf(
            "<playlist><location>https://radio.example/playlist.xspf</location><trackList attr=\"x\""
        )
        .is_empty()
    );
}

#[test]
fn playlist_without_tracklist_does_not_leak_playlist_location() {
    for playlist in [
        "<playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">\
         <title>Empty Station</title>\
         <location>https://radio.example/playlist.xspf</location>\
         </playlist>",
        "<playlist>\
         <location>https://radio.example/playlist.xspf</location>\
         <!-- <trackList><track><location>https://radio.example/live.mp3</location></track></trackList> -->\
         </playlist>",
        "<PLAYLIST>\
         <location>https://radio.example/other.xspf</location>\
         </PLAYLIST>",
    ] {
        assert!(
            parse_xspf(playlist).is_empty(),
            "playlist without <trackList> must not return playlist-level <location>: {playlist}"
        );
        assert!(
            playlist_entries(playlist, "https://radio.example/source.xspf")
                .urls
                .is_empty(),
            "playlist without <trackList> must yield no playable entries: {playlist}"
        );
    }
}

#[test]
fn trims_xspf_cdata_and_entity_whitespace_and_skips_blank_locations() {
    let playlist = "<playlist><trackList>\
        <track><location><![CDATA[   ]]></location></track>\
        <track><location>&#x20;&#9;</location></track>\
        <track><location><![CDATA[  https://radio.example/live?a=1&b=2  ]]></location></track>\
        <track><location>&#x20;https://radio.example/backup?a=1&amp;b=2&#x20;</location></track>\
        </trackList></playlist>";
    assert_eq!(
        parse_xspf(playlist),
        [
            "https://radio.example/live?a=1&b=2",
            "https://radio.example/backup?a=1&b=2",
        ]
    );
}

#[test]
fn stops_at_an_unclosed_location() {
    assert_eq!(
        parse_xspf("<trackList><location>http://a.example/1</location><location>x"),
        ["http://a.example/1"]
    );
}

#[test]
fn ends_an_xspf_location_tag_at_the_first_gt_at_most_200_bytes_on() {
    let tag = |length: usize| format!("<location {}>u</location>", "a".repeat(length));
    assert_eq!(parse_xspf(&tag(199)), ["u"]);
    assert_eq!(parse_xspf(&tag(200)), ["u"]);
    assert!(parse_xspf(&tag(201)).is_empty());
    assert_eq!(
        parse_xspf("<locationx>u</location><location>v</location>"),
        ["v"]
    );
}

// ── ASX ───────────────────────────────────────────────────────────────────────

#[test]
fn reads_ref_and_entryref_in_any_case_skipping_comments() {
    assert_eq!(
        parse_asx(&fixture("windows-media.asx")),
        [
            "mms://wm.example.com/classical",
            "http://wm.example.com/classical?MSWMExt=.asf&id=7",
            "http://wm2.example.com/classical",
            "http://wm.example.com/more.asx",
        ]
    );
}

#[test]
fn reads_asx_tags_as_the_extensions_expression_does() {
    // A tag start inside a matched tag is not a tag; a tag whose attributes
    // run past 2000 characters is skipped, and the next one is still read.
    let nested =
        "<ref href=\"https://outer.example/y\" title=\"<ref href=https://inner.example/x\">";
    assert_eq!(parse_asx(nested), ["https://outer.example/y"]);
    let long = format!(
        "<ref href=\"https://a.example/1\" {}><REF HREF=https://b.example/2>",
        "x".repeat(2100)
    );
    assert_eq!(parse_asx(&long), ["https://b.example/2"]);
    assert!(parse_asx("<ref href=\"https://a.example/unclosed\"").is_empty());
}

#[test]
fn ends_an_asx_tag_at_the_first_gt_at_most_2000_bytes_on() {
    // The attributes, from after `<ref ` up to `>`, are `length` long.
    let tag = |length: usize| format!("<ref href=u {}>", "a".repeat(length - 7));
    assert_eq!(parse_asx(&tag(1999)), ["u"]);
    assert_eq!(parse_asx(&tag(2000)), ["u"]);
    assert!(parse_asx(&tag(2001)).is_empty());
    assert!(parse_asx(&tag(2002)).is_empty());
}

#[test]
fn skips_a_tag_start_inside_a_matched_asx_tag() {
    assert_eq!(
        parse_asx("<ref href=a <ref href=b><entryref href=next>"),
        ["a", "next"]
    );
}

#[test]
fn moves_past_an_asx_tag_start_whose_gt_is_too_far_away() {
    // Up to 1986 filler bytes both starts fall in one tag of at most 2000
    // bytes, whose href is `late`; past that the first start is skipped and
    // the second one is read. Either way `late` comes out once.
    for (run, expected) in [
        (1985, vec!["late"]),
        (1986, vec!["late"]),
        (1987, vec!["late"]),
        (1990, vec!["late"]),
        (2001, vec!["late"]),
    ] {
        let text = format!("<ref {}<ref href=late>", "a".repeat(run));
        assert_eq!(parse_asx(&text), expected, "{run}");
    }
    assert!(parse_asx("<ref href=x").is_empty());
}

#[test]
fn keeps_only_http_entries() {
    assert_eq!(
        playlist_entries(&fixture("windows-media.asx"), "http://wm.example.com/x.asx").urls,
        [
            "http://wm.example.com/classical?MSWMExt=.asf&id=7",
            "http://wm2.example.com/classical",
            "http://wm.example.com/more.asx",
        ]
    );
}

// ── entries ───────────────────────────────────────────────────────────────────

#[test]
fn applies_the_stream_url_rules() {
    assert_eq!(
        entry("https://a.example/s").as_deref(),
        Some("https://a.example/s")
    );
    for refused in [
        "file:///etc/passwd",
        "data:audio/mpeg;base64,AAAA",
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "http://user:pw@a.example/s",
        "mms://a.example/s",
        "rtsp://a.example/s",
        "content://media/s",
        "http://",
    ] {
        assert_eq!(entry(refused), None, "{refused}");
    }
}

#[test]
fn resolves_relative_paths_against_the_playlist_only_when_they_look_like_paths() {
    assert_eq!(
        entry("stream.mp3").as_deref(),
        Some("https://radio.example/playlists/stream.mp3")
    );
    assert_eq!(
        entry("/live").as_deref(),
        Some("https://radio.example/live")
    );
    assert_eq!(entry("../up").as_deref(), Some("https://radio.example/up"));
    assert_eq!(
        entry("//cdn.example/live").as_deref(),
        Some("https://cdn.example/live")
    );
    for refused in [
        "&xxe;",
        "File1=http://a.example/",
        "<html>",
        "two words",
        "?q=1",
        "a b",
    ] {
        assert_eq!(entry(refused), None, "{refused}");
    }
}

#[test]
fn refuses_overlong_entries() {
    let long = format!("https://a.example/{}", "a".repeat(MAX_ENTRY_LENGTH));
    assert_eq!(entry(&long), None);
}

#[test]
fn drops_duplicates_and_refuses_hls_bodies() {
    assert_eq!(
        playlist_entries(
            "http://a.example/1\nhttp://a.example/1\nhttp://a.example/2",
            BASE
        ),
        PlaylistEntries {
            is_hls: false,
            urls: vec!["http://a.example/1".into(), "http://a.example/2".into()],
        }
    );
    assert_eq!(
        playlist_entries(&fixture("bbc-hls-master.m3u8"), BASE),
        PlaylistEntries {
            is_hls: true,
            urls: Vec::new(),
        }
    );
}

#[test]
fn keeps_at_most_a_hundred_entries_from_one_body() {
    let body: Vec<String> = (1..=500)
        .map(|n| format!("https://a.example/{n}"))
        .collect();
    assert_eq!(
        playlist_entries(&body.join("\n"), BASE).urls.len(),
        MAX_PARSED_ENTRIES
    );
}

#[test]
fn an_html_error_page_yields_nothing() {
    assert!(
        playlist_entries("<html><body>404 Not Found</body></html>", BASE)
            .urls
            .is_empty()
    );
    assert!(
        playlist_entries("<html>\n<body>\nForbidden\n</body>\n</html>", BASE)
            .urls
            .is_empty()
    );
}

#[test]
fn reads_a_plain_m3u_named_m3u8_as_a_list() {
    assert_eq!(
        playlist_entries(
            &fixture("icecast-mount.m3u8"),
            "https://ice.example/live.m3u8"
        ),
        PlaylistEntries {
            is_hls: false,
            urls: vec!["http://icecast.example.org:8000/jazz-cafe.ogg".into()],
        }
    );
}

// ── linear time ───────────────────────────────────────────────────────────────

/// `pattern` repeated to exactly `bytes` bytes (the patterns are ASCII).
fn repeat_to(pattern: &str, bytes: usize) -> String {
    let mut text = pattern.repeat(bytes.div_ceil(pattern.len()));
    text.truncate(bytes);
    text
}

const HOSTILE_PATTERNS: [&str; 16] = [
    "<ref ",
    "<REF\t",
    "<entryref ",
    "<location>",
    "<location ",
    "</location",
    "<!--",
    "<trackList",
    "File1=",
    " file1 ",
    "&#x1;",
    "&amp",
    "#EXT-X-",
    "href=\"",
    "\r",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
];

/// Every parser, the format sniffer and the entry rules on `text`; the
/// slowest of them.
fn slowest_parse(text: &str) -> Duration {
    let base = base(BASE);
    let runs: [&dyn Fn(); 6] = [
        &|| {
            std::hint::black_box(parse_pls(text));
        },
        &|| {
            std::hint::black_box(parse_m3u(text));
        },
        &|| {
            std::hint::black_box(parse_xspf(text));
        },
        &|| {
            std::hint::black_box(parse_asx(text));
        },
        &|| {
            std::hint::black_box(sniff_format(text));
        },
        &|| {
            std::hint::black_box(entries::entries(text, Some(&base)));
        },
    ];
    runs.iter()
        .map(|run| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .max()
        .unwrap_or_default()
}

#[test]
fn parse_a_capped_body_of_adversarial_repeats_in_bounded_time() {
    // Generous for an unoptimized build on a slow runner; the regexes the
    // extension first shipped took seconds on some of these.
    for pattern in HOSTILE_PATTERNS {
        let elapsed = slowest_parse(&repeat_to(pattern, MAX_BYTES));
        assert!(
            elapsed < Duration::from_millis(500),
            "{pattern:?} on 64 KiB took {elapsed:?}"
        );
    }
}

#[test]
fn parse_a_mebibyte_of_adversarial_repeats_in_linear_time() {
    // Sixteen times the body cap. A quadratic scan, or one that rescans up to
    // 2000 bytes from every tag start, takes far longer than this.
    for pattern in HOSTILE_PATTERNS {
        let elapsed = slowest_parse(&repeat_to(pattern, 1024 * 1024));
        assert!(
            elapsed < Duration::from_secs(4),
            "{pattern:?} on 1 MiB took {elapsed:?}"
        );
    }
    // Tag starts that all share one far `>`, and starts that never close.
    for text in [
        format!("{}>", "<ref a".repeat(1024 * 1024 / 6)),
        format!("{}>", "<location a".repeat(1024 * 1024 / 11)),
        format!("<ref href=\"{}", "\"".repeat(1024 * 1024)),
        format!(
            "<trackList><location>{}",
            "</location ".repeat(1024 * 1024 / 11)
        ),
        format!("<trackList>{}", "</trackList ".repeat(1024 * 1024 / 12)),
    ] {
        let elapsed = slowest_parse(&text);
        assert!(
            elapsed < Duration::from_secs(4),
            "{} took {elapsed:?}",
            &text[..20]
        );
    }
}

// ── properties ────────────────────────────────────────────────────────────────

fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Pieces of every format, plus things a hostile server might send, so
/// generated bodies hit the parsers' branches rather than plain text.
fn token() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "[playlist]",
        "[Playlist]\r\n",
        "File1=",
        "FILE2=",
        "file10=",
        "Title1=",
        "#EXTM3U\n",
        "#EXTINF:-1,",
        "#EXT-X-STREAM-INF:",
        "<asx>",
        "<ref href=\"",
        "<REF HREF=",
        "<entryref href='",
        "<playlist>",
        "<trackList>",
        "<location>",
        "</location>",
        "<![CDATA[",
        "]]>",
        "<!--",
        "-->",
        "&amp;",
        "&#x",
        "&#",
        "&xxe;",
        "\"",
        "'",
        ">",
        "/>",
        "\n",
        "\r\n",
        "\r",
        " ",
        "\u{0}",
        "\u{feff}",
        "é",
        "😀",
        "http://a.example/s",
        "https://b.example/live.mp3",
        "https://c.example/next.pls",
        "http://user:pw@d.example/",
        "file:///etc/passwd",
        "data:audio/mpeg;base64,AA",
        "javascript:alert(1)",
        "mms://e.example/",
        "//f.example/x",
        "../up",
        "?q=1",
        "stream.mp3",
    ])
    .prop_map(str::to_string)
}

fn body() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::collection::vec(any::<char>(), 0..400).prop_map(|chars| chars.into_iter().collect()),
        prop::collection::vec(
            prop_oneof![
                3 => token(),
                1 => prop::collection::vec(any::<char>(), 0..8)
                    .prop_map(|chars| chars.into_iter().collect::<String>()),
            ],
            0..120
        )
        .prop_map(|parts| parts.concat()),
    ]
}

fn web_url() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec!["http", "https"]),
        "[a-z][a-z0-9-]{0,12}(\\.[a-z]{2,6}){1,2}",
        prop::option::of(1u16..65535),
        prop::collection::vec("[A-Za-z0-9._~%!$&'()*+,;=:@-]{0,10}", 0..4),
        prop::option::of("[A-Za-z0-9=&._~-]{0,16}"),
    )
        .prop_map(|(scheme, host, port, segments, query)| {
            let mut url = format!("{scheme}://{host}");
            if let Some(port) = port {
                url.push_str(&format!(":{port}"));
            }
            url.push('/');
            url.push_str(&segments.join("/"));
            if let Some(query) = query {
                url.push('?');
                url.push_str(&query);
            }
            url
        })
}

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn parsers_never_panic_and_return_trimmed_non_empty_strings(text in body()) {
        for parse in [parse_pls, parse_m3u, parse_xspf, parse_asx] {
            for entry in parse(&text) {
                prop_assert!(!entry.is_empty());
                prop_assert_eq!(entry.trim(), entry.as_str());
            }
        }
        let _ = sniff_format(&text);
        let _ = is_hls(&text);
        let _ = decode_xml_text(&text);
    }

    #[test]
    fn only_playable_credential_free_http_urls_come_out(text in body()) {
        let found = playlist_entries(&text, "https://pl.example/dir/list.m3u");
        if found.is_hls {
            prop_assert!(found.urls.is_empty());
        }
        prop_assert!(found.urls.len() <= MAX_PARSED_ENTRIES);
        let unique: std::collections::HashSet<_> = found.urls.iter().collect();
        prop_assert_eq!(unique.len(), found.urls.len());
        for url in &found.urls {
            prop_assert!(is_playable_stream_url(url), "{url}");
            let parsed = Url::parse(url).unwrap();
            prop_assert!(matches!(parsed.scheme(), "http" | "https"));
            prop_assert!(parsed.username().is_empty() && parsed.password().is_none());
            prop_assert!(url.len() <= MAX_ENTRY_LENGTH);
            // What comes out reads back as itself.
            prop_assert_eq!(parsed.as_str(), url.as_str());
        }
    }

    #[test]
    fn round_trips_generated_playlists_in_every_format(
        urls in prop::collection::vec(web_url(), 1..8)
    ) {
        let mut pls = vec!["[playlist]".to_string(), format!("NumberOfEntries={}", urls.len())];
        pls.extend(urls.iter().enumerate().map(|(index, url)| format!("File{}={url}", index + 1)));
        let pls = pls.join("\r\n");
        let m3u = std::iter::once("#EXTM3U".to_string())
            .chain(urls.iter().flat_map(|url| ["#EXTINF:-1,x".to_string(), url.clone()]))
            .collect::<Vec<_>>()
            .join("\n");
        let xspf = format!(
            "<playlist><trackList>{}</trackList></playlist>",
            urls.iter()
                .map(|url| format!("<track><location>{}</location></track>", xml(url)))
                .collect::<String>()
        );
        let asx = format!(
            "<asx>{}</asx>",
            urls.iter()
                .map(|url| format!("<entry><ref href=\"{}\"/></entry>", xml(url)))
                .collect::<String>()
        );
        prop_assert_eq!(&parse_pls(&pls), &urls);
        prop_assert_eq!(&parse_m3u(&m3u), &urls);
        prop_assert_eq!(&parse_xspf(&xspf), &urls);
        prop_assert_eq!(&parse_asx(&asx), &urls);
        for (text, format) in [
            (&pls, PlaylistFormat::Pls),
            (&m3u, PlaylistFormat::M3u),
            (&xspf, PlaylistFormat::Xspf),
            (&asx, PlaylistFormat::Asx),
        ] {
            prop_assert_eq!(sniff_format(text), format);
        }
    }

    /// The body format does not change which streams a playlist yields.
    #[test]
    fn every_format_yields_the_same_entries(urls in prop::collection::vec(web_url(), 1..8)) {
        let m3u = urls.join("\n");
        let xspf = format!(
            "<playlist><trackList>{}</trackList></playlist>",
            urls.iter()
                .map(|url| format!("<track><location>{}</location></track>", xml(url)))
                .collect::<String>()
        );
        let expected = playlist_entries(&m3u, BASE);
        prop_assert!(!expected.is_hls);
        prop_assert_eq!(&playlist_entries(&xspf, BASE), &expected);
    }
}
