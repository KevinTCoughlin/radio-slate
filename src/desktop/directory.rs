//! The starter dial works offline. Only an explicit name search contacts Radio Browser.
use anyhow::Result;
use radio_slate::{
    core::directory::{
        DEFAULT_GENRES, RADIO_BROWSER_MIRRORS, by_tag_url, parse_radio_browser_stations,
        search_url, top_clicks_url,
    },
    domain::Station,
};

use super::http::{BoundedFetch, FetchPolicy};

pub const MIRROR_COUNT: usize = RADIO_BROWSER_MIRRORS.len();
pub const GENRES: &[(&str, &str)] = DEFAULT_GENRES;

pub fn featured() -> Result<Vec<Station>> {
    [
        (
            "Radio Paradise",
            "Eclectic",
            "https://stream.radioparadise.com/mp3-192",
            "https://radioparadise.com/apple-touch-icon.png",
        ),
        (
            "NTS Radio 1",
            "Experimental",
            "https://stream-relay-geo.ntslive.net/stream",
            "https://www.nts.live/apple-touch-icon.png",
        ),
        (
            "Radio Swiss Jazz",
            "Jazz",
            "https://stream.srg-ssr.ch/m/rsj/mp3_128",
            "https://www.radioswissjazz.ch/apple-touch-icon.png",
        ),
        (
            "WQXR",
            "Classical",
            "https://stream.wqxr.org/wqxr",
            "https://www.wqxr.org/apple-touch-icon.png",
        ),
        (
            "WBEZ Chicago",
            "News & talk",
            "https://stream.wbez.org/wbez128.mp3",
            "https://www.wbez.org/apple-touch-icon.png",
        ),
        (
            "Paradise Mellow",
            "Downtempo",
            "https://stream.radioparadise.com/mellow-192",
            "https://radioparadise.com/apple-touch-icon.png",
        ),
        (
            "New Sounds",
            "Contemporary",
            "https://stream.wqxr.org/q2",
            "https://www.wqxr.org/apple-touch-icon.png",
        ),
        (
            "NTS Radio 2",
            "Underground",
            "https://stream-relay-geo.ntslive.net/stream2",
            "https://www.nts.live/apple-touch-icon.png",
        ),
    ]
    .into_iter()
    .map(|(name, genre, url, favicon)| {
        Station::new(name, url, genre)
            .map(|station| station.with_favicon(Some(favicon)))
            .map_err(anyhow::Error::msg)
    })
    .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StationMeta {
    pub(crate) country_code: Option<String>,
    pub(crate) bitrate_kbps: Option<u32>,
}

pub(crate) fn featured_meta() -> Vec<(String, StationMeta)> {
    [
        (
            "https://stream.radioparadise.com/mp3-192",
            Some("US"),
            Some(192),
        ),
        (
            "https://stream-relay-geo.ntslive.net/stream",
            Some("GB"),
            None,
        ),
        (
            "https://stream.srg-ssr.ch/m/rsj/mp3_128",
            Some("CH"),
            Some(128),
        ),
        ("https://stream.wqxr.org/wqxr", Some("US"), None),
        ("https://stream.wbez.org/wbez128.mp3", Some("US"), Some(128)),
        (
            "https://stream.radioparadise.com/mellow-192",
            Some("US"),
            Some(192),
        ),
        ("https://stream.wqxr.org/q2", Some("US"), None),
        (
            "https://stream-relay-geo.ntslive.net/stream2",
            Some("GB"),
            None,
        ),
    ]
    .into_iter()
    .map(|(url, country, bitrate)| {
        (
            url.to_owned(),
            StationMeta {
                country_code: country.map(str::to_owned),
                bitrate_kbps: bitrate,
            },
        )
    })
    .collect()
}

fn ends_with_ascii_ci(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text
            .as_bytes()
            .get(text.len() - suffix.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix.as_bytes()))
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

pub(crate) fn stream_codec_hint(raw_url: &str) -> Option<&'static str> {
    let trimmed = raw_url.trim();
    let without_suffix = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let after_scheme = radio_slate::core::directory::strip_http_scheme(without_suffix)?;
    let path_start = after_scheme.find(['/', '\\'])?;
    let path = &after_scheme[path_start..];
    if ends_with_ascii_ci(path, ".m3u8") {
        Some("HLS")
    } else if [".pls", ".m3u", ".xspf", ".asx", ".wax", ".wvx"]
        .iter()
        .any(|ext| ends_with_ascii_ci(path, ext))
    {
        Some("PLAYLIST")
    } else if ends_with_ascii_ci(path, ".flac")
        || path.split('/').any(|seg| contains_ascii_ci(seg, "flac"))
    {
        Some("FLAC")
    } else if ends_with_ascii_ci(path, ".opus")
        || path.split('/').any(|seg| contains_ascii_ci(seg, "opus"))
    {
        Some("OPUS")
    } else if ends_with_ascii_ci(path, ".ogg")
        || path.split('/').any(|seg| contains_ascii_ci(seg, "vorbis"))
    {
        Some("OGG")
    } else if ends_with_ascii_ci(path, ".aac")
        || path.split('/').any(|seg| contains_ascii_ci(seg, "aac"))
    {
        Some("AAC")
    } else if ends_with_ascii_ci(path, ".mp3")
        || path.split('/').any(|seg| contains_ascii_ci(seg, "mp3"))
    {
        Some("MP3")
    } else {
        None
    }
}

pub(super) type ParsedStations = (Vec<Station>, Vec<(String, StationMeta)>);

pub(super) fn parse_stations_with_meta(bytes: &[u8]) -> Result<ParsedStations> {
    let entries = parse_radio_browser_stations(bytes, 50)?;
    let mut stations = Vec::with_capacity(entries.len());
    let mut meta = Vec::with_capacity(entries.len());
    for item in entries {
        if let Ok(station) = Station::new(&item.name, &item.url, &item.genre)
            .map(|s| s.with_favicon(item.favicon.as_deref()))
        {
            if item.country_code.is_some() || item.bitrate.is_some() {
                meta.push((
                    station.url.clone(),
                    StationMeta {
                        country_code: item.country_code,
                        bitrate_kbps: item.bitrate,
                    },
                ));
            }
            stations.push(station);
        }
    }
    Ok((stations, meta))
}

#[cfg(test)]
pub(super) fn parse_stations(bytes: &[u8]) -> Result<Vec<Station>> {
    parse_stations_with_meta(bytes).map(|(stations, _)| stations)
}

/// Own the process, not just the task waiting for its result.
pub struct Search {
    fetch: BoundedFetch,
}

impl Search {
    pub fn start(name: &str, mirror_index: usize) -> Result<Self> {
        let endpoint = search_url(mirror_index, name, 50)
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        Self::fetch_url(endpoint.as_str())
    }

    pub fn by_genre(tag: &str, mirror_index: usize) -> Result<Self> {
        let endpoint = by_tag_url(mirror_index, tag, 50)
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        Self::fetch_url(endpoint.as_str())
    }

    pub fn top_stations(mirror_index: usize) -> Result<Self> {
        let endpoint = top_clicks_url(mirror_index, 50)
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        Self::fetch_url(endpoint.as_str())
    }

    fn fetch_url(endpoint: &str) -> Result<Self> {
        Ok(Self {
            fetch: BoundedFetch::start(endpoint, FetchPolicy::JSON_HTTPS)?,
        })
    }

    pub fn poll(&mut self) -> Result<Option<Vec<u8>>> {
        self.fetch.poll()
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Write, sync::mpsc::TryRecvError};

    use super::super::http::{FetchPolicy, read_bounded};
    use super::*;

    #[test]
    fn search_retains_partial_output_until_eof() -> Result<()> {
        let (stdout, mut writer) = std::io::pipe()?;
        let output = read_bounded(stdout, FetchPolicy::JSON_HTTPS.max_bytes)?;
        writer.write_all(br#"[{"name":"Offline fixture","#)?;
        assert!(matches!(output.try_recv(), Err(TryRecvError::Empty)));
        writer.write_all(br#""url":"https://example.com/play"}]"#)?;
        drop(writer);

        let bytes = output.recv_timeout(std::time::Duration::from_secs(5))??;
        let rows = parse_stations(&bytes)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Offline fixture");
        Ok(())
    }

    #[test]
    fn reader_rejects_oversized_output() -> Result<()> {
        use std::io::Read;
        let input = std::io::repeat(b'a').take((FetchPolicy::JSON_HTTPS.max_bytes + 1) as u64);
        assert!(
            read_bounded(input, FetchPolicy::JSON_HTTPS.max_bytes)?
                .recv_timeout(std::time::Duration::from_secs(5))?
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn directory_prefers_resolved_urls_and_skips_bad_and_duplicate_rows() -> Result<()> {
        let stations = parse_stations(br#"[
            {"name":" Local ","tags":" jazz,pop","url":"https://example.com","url_resolved":"https://example.com/play"},
            {"name":"Copy","url":"https://example.com/play"},
            {"name":"Bad","url":"file:///tmp/foo"},
            {"name":"Login","url":"https://secret@host.test/"},
            {"name":"Empty","url":null},
            {"name":" Local ","url_resolved":"","url":"https://example.com/two"}
        ]"#)?;
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].url, "https://example.com/play");
        assert_eq!(stations[0].genre, "jazz");
        assert_eq!(stations[1].genre, "Radio");
        Ok(())
    }

    #[test]
    fn parses_station_metadata_and_stream_hints() -> Result<()> {
        let (stations, meta) = parse_stations_with_meta(
            br#"[
                {"name":"Radio Swiss Jazz","tags":"jazz","url":"https://stream.srg-ssr.ch/m/rsj/mp3_128","countrycode":"ch","bitrate":128},
                {"name":"No Meta","tags":"rock","url":"https://example.test/live.aac"}
            ]"#,
        )?;
        assert_eq!(stations.len(), 2);
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].0, "https://stream.srg-ssr.ch/m/rsj/mp3_128");
        assert_eq!(meta[0].1.country_code.as_deref(), Some("CH"));
        assert_eq!(meta[0].1.bitrate_kbps, Some(128));

        assert_eq!(
            stream_codec_hint("https://example.test/live.m3u8"),
            Some("HLS")
        );
        assert_eq!(
            stream_codec_hint("https://example.test/listen.pls"),
            Some("PLAYLIST")
        );
        assert_eq!(
            stream_codec_hint("https://example.test/stream/flac"),
            Some("FLAC")
        );
        assert_eq!(
            stream_codec_hint("https://example.test/live.opus"),
            Some("OPUS")
        );
        assert_eq!(
            stream_codec_hint("https://example.test/live.ogg"),
            Some("OGG")
        );
        assert_eq!(
            stream_codec_hint("https://example.test/kexp160.aac"),
            Some("AAC")
        );
        assert_eq!(
            stream_codec_hint("https://stream.radioparadise.com/mp3-192"),
            Some("MP3")
        );
        assert_eq!(stream_codec_hint("https://example.test/stream"), None);
        Ok(())
    }
}
