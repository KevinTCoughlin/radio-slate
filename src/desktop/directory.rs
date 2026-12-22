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

pub(super) fn parse_stations(bytes: &[u8]) -> Result<Vec<Station>> {
    let entries = parse_radio_browser_stations(bytes, 50)?;
    Ok(entries
        .into_iter()
        .filter_map(|item| {
            Station::new(&item.name, &item.url, &item.genre)
                .ok()
                .map(|s| s.with_favicon(item.favicon.as_deref()))
        })
        .collect())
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
}
