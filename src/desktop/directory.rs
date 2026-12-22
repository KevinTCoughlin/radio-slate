//! The starter dial works offline. Only an explicit name search contacts Radio Browser.
use std::{
    collections::HashSet,
    io::Read,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use anyhow::{Result, ensure};
use radio_slate::{domain::Station, infrastructure::process::curl_command};
use url::Url;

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
            let favicon = item["favicon"].as_str();
            let station = Station::new(name, url, genre).ok()?.with_favicon(favicon);
            seen.insert(parsed).then_some(station)
        })
        .take(50)
        .collect())
}

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub const MIRROR_COUNT: usize = RADIO_BROWSER_MIRRORS.len();

const RADIO_BROWSER_MIRRORS: &[&str] = &[
    "all.api.radio-browser.info",
    "de1.api.radio-browser.info",
    "fi1.api.radio-browser.info",
];

pub const GENRES: &[(&str, &str)] = &[
    ("Jazz", "jazz"),
    ("Classical", "classical"),
    ("Electronic", "electronic"),
    ("Rock", "rock"),
    ("News", "news"),
    ("Ambient", "ambient"),
];

/// Own the process, not just the task waiting for its result.
pub struct Search {
    child: Child,
    output: Receiver<Result<Vec<u8>>>,
    bytes: Option<Vec<u8>>,
}

impl Search {
    pub fn start(name: &str, mirror_index: usize) -> Result<Self> {
        let host = RADIO_BROWSER_MIRRORS
            .get(mirror_index)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        let mut endpoint = Url::parse(&format!("https://{host}/json/stations/search"))?;
        endpoint.query_pairs_mut().extend_pairs([
            ("name", name),
            ("hidebroken", "true"),
            ("order", "clickcount"),
            ("reverse", "true"),
            ("limit", "50"),
        ]);
        Self::fetch_url(endpoint.as_str())
    }

    pub fn by_genre(tag: &str, mirror_index: usize) -> Result<Self> {
        let host = RADIO_BROWSER_MIRRORS
            .get(mirror_index)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        let mut endpoint = Url::parse(&format!("https://{host}/json/stations/bytagexact/{tag}"))?;
        endpoint.query_pairs_mut().extend_pairs([
            ("hidebroken", "true"),
            ("order", "clickcount"),
            ("reverse", "true"),
            ("limit", "50"),
        ]);
        Self::fetch_url(endpoint.as_str())
    }

    pub fn top_stations(mirror_index: usize) -> Result<Self> {
        let host = RADIO_BROWSER_MIRRORS
            .get(mirror_index)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("exhausted Radio Browser mirrors"))?;
        Self::fetch_url(&format!(
            "https://{host}/json/stations/topclick/50?hidebroken=true"
        ))
    }

    fn fetch_url(endpoint: &str) -> Result<Self> {
        let mut command = curl_command()?;
        command
            .args([
                "--disable",
                "--silent",
                "--fail",
                "--globoff",
                "--proto",
                "=https",
                "--max-time",
                "8",
                "--max-filesize",
            ])
            .arg(MAX_RESPONSE_BYTES.to_string())
            .args([
                "--user-agent",
                concat!("ShoutKitDesktop/", env!("CARGO_PKG_VERSION")),
            ])
            .arg(endpoint);
        Self::spawn(command)
    }

    fn spawn(mut command: Command) -> Result<Self> {
        let (stdout, writer) = std::io::pipe()?;
        let output = read_output(stdout)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            output,
            bytes: None,
        })
    }

    pub fn poll(&mut self) -> Result<Option<Vec<u8>>> {
        if self.bytes.is_none() {
            match self.output.try_recv() {
                Ok(result) => self.bytes = Some(result?),
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => anyhow::bail!("Radio Browser reader stopped"),
            }
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        ensure!(status.success(), "Radio Browser request failed");
        Ok(self.bytes.take())
    }
}

/// Blocking pipe reads stay off the UI thread, and killing curl closes its
/// writer. Read one extra byte to detect overflow without buffering the rest.
fn read_output(stdout: impl Read + Send + 'static) -> std::io::Result<Receiver<Result<Vec<u8>>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("directory-curl-output".into())
        .spawn(move || {
            let result = (|| {
                let mut bytes = Vec::new();
                stdout
                    .take((MAX_RESPONSE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)?;
                ensure!(
                    bytes.len() <= MAX_RESPONSE_BYTES,
                    "Radio Browser response too large"
                );
                Ok(bytes)
            })();
            let _ = tx.send(result);
        })?;
    Ok(rx)
}

impl Drop for Search {
    fn drop(&mut self) {
        // Child::drop neither terminates nor reaps the process. This also runs
        // when an edit, tab switch or window close discards the search.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn search_retains_partial_output_until_eof() -> Result<()> {
        let (stdout, mut writer) = std::io::pipe()?;
        let output = read_output(stdout)?;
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
        let input = std::io::repeat(b'a').take((MAX_RESPONSE_BYTES + 1) as u64);
        assert!(
            read_output(input)?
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
