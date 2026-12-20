//! The starter dial works offline. Only an explicit name search contacts Radio Browser.
use std::{collections::HashSet, process::Command};

use anyhow::{Result, ensure};
use radio_slate::domain::Station;
use url::Url;

pub fn featured() -> Result<Vec<Station>> {
    [
        (
            "Radio Paradise",
            "Eclectic",
            "https://stream.radioparadise.com/mp3-192",
        ),
        (
            "NTS Radio 1",
            "Experimental",
            "https://stream-relay-geo.ntslive.net/stream",
        ),
        (
            "Radio Swiss Jazz",
            "Jazz",
            "https://stream.srg-ssr.ch/m/rsj/mp3_128",
        ),
        ("WQXR", "Classical", "https://stream.wqxr.org/wqxr"),
        (
            "WBEZ Chicago",
            "News & talk",
            "https://stream.wbez.org/wbez128.mp3",
        ),
        (
            "Paradise Mellow",
            "Downtempo",
            "https://stream.radioparadise.com/mellow-192",
        ),
        ("New Sounds", "Contemporary", "https://stream.wqxr.org/q2"),
        (
            "NTS Radio 2",
            "Underground",
            "https://stream-relay-geo.ntslive.net/stream2",
        ),
    ]
    .into_iter()
    .map(|(name, genre, url)| Station::new(name, url, genre).map_err(anyhow::Error::msg))
    .collect()
}

fn parse_stations(bytes: &[u8]) -> Result<Vec<Station>> {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    let mut seen = HashSet::new();
    Ok(entries
        .into_iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.trim();
            let url = item["url_resolved"]
                .as_str()
                .filter(|url| !url.trim().is_empty())
                .or_else(|| item["url"].as_str())?
                .trim();
            let parsed = Url::parse(url).ok()?;
            if !parsed.has_host() || !parsed.username().is_empty() || parsed.password().is_some() {
                return None;
            }
            let genre = item["tags"]
                .as_str()
                .and_then(|tags| tags.split(',').map(str::trim).find(|s| !s.is_empty()))
                .unwrap_or("Radio");
            let station = Station::new(name, url, genre).ok()?;
            seen.insert(parsed).then_some(station)
        })
        .take(50)
        .collect())
}

pub fn search(name: &str) -> Result<Vec<Station>> {
    let mut endpoint = Url::parse("https://all.api.radio-browser.info/json/stations/search")?;
    endpoint.query_pairs_mut().extend_pairs([
        ("name", name),
        ("hidebroken", "true"),
        ("order", "clickcount"),
        ("reverse", "true"),
        ("limit", "50"),
    ]);
    let response = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--max-time",
            "8",
            "--max-filesize",
            "1048576",
            "--user-agent",
            concat!("ShoutKitDesktop/", env!("CARGO_PKG_VERSION")),
        ])
        .arg(endpoint.as_str())
        .output()?;
    ensure!(response.status.success(), "Radio Browser request failed");
    parse_stations(&response.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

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
