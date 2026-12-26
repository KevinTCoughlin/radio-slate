//! Radio-Browser URL builders, mirror list, and response normalization shared
//! across desktop and mobile clients.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use url::Url;

pub const RADIO_BROWSER_MIRRORS: &[&str] = &[
    "all.api.radio-browser.info",
    "de1.api.radio-browser.info",
    "fi1.api.radio-browser.info",
];

pub const DEFAULT_GENRES: &[(&str, &str)] = &[
    ("Jazz", "jazz"),
    ("Classical", "classical"),
    ("Electronic", "electronic"),
    ("Rock", "rock"),
    ("News", "news"),
    ("Ambient", "ambient"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectoryStation {
    pub station_uuid: Option<String>,
    pub name: String,
    pub url: String,
    pub genre: String,
    pub favicon: Option<String>,
    pub country_code: Option<String>,
    pub bitrate: Option<u32>,
}

pub fn search_url(mirror_index: usize, name: &str, limit: usize) -> Option<Url> {
    let host = RADIO_BROWSER_MIRRORS.get(mirror_index)?;
    let mut endpoint = Url::parse(&format!("https://{host}/json/stations/search")).ok()?;
    let limit_str = limit.clamp(1, 100).to_string();
    endpoint.query_pairs_mut().extend_pairs([
        ("name", name),
        ("hidebroken", "true"),
        ("order", "clickcount"),
        ("reverse", "true"),
        ("limit", limit_str.as_str()),
    ]);
    Some(endpoint)
}

pub fn by_tag_url(mirror_index: usize, tag: &str, limit: usize) -> Option<Url> {
    let host = RADIO_BROWSER_MIRRORS.get(mirror_index)?;
    let tag = tag.trim();
    if tag.is_empty() || matches!(tag, "." | "..") {
        return None;
    }
    let mut endpoint = Url::parse(&format!("https://{host}/json/stations/bytagexact")).ok()?;
    endpoint.path_segments_mut().ok()?.push(tag);
    let limit_str = limit.clamp(1, 100).to_string();
    endpoint.query_pairs_mut().extend_pairs([
        ("hidebroken", "true"),
        ("order", "clickcount"),
        ("reverse", "true"),
        ("limit", limit_str.as_str()),
    ]);
    Some(endpoint)
}

pub fn top_clicks_url(mirror_index: usize, limit: usize) -> Option<Url> {
    let host = RADIO_BROWSER_MIRRORS.get(mirror_index)?;
    let limit_num = limit.clamp(1, 100);
    Url::parse(&format!(
        "https://{host}/json/stations/topclick/{limit_num}?hidebroken=true"
    ))
    .ok()
}

/// Sanitize a station or favicon HTTP/HTTPS URL (no control characters,
/// whitespace, backslashes, or embedded credentials; must include `http://`
/// or `https://` and an explicit host).
pub fn sanitize_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let after_scheme = strip_http_scheme(trimmed)?;
    if after_scheme.is_empty() || after_scheme.starts_with('/') {
        return None;
    }
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    if authority.contains('@') {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn strip_http_scheme(url: &str) -> Option<&str> {
    ["http://", "https://"].iter().find_map(|scheme| {
        url.get(..scheme.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
            .map(|_| &url[scheme.len()..])
    })
}

pub fn parse_radio_browser_stations(
    bytes: &[u8],
    limit: usize,
) -> Result<Vec<DirectoryStation>, serde_json::Error> {
    let entries: Vec<serde_json::Value> = serde_json::from_slice(bytes)?;
    let mut seen = HashSet::new();
    Ok(entries
        .into_iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return None;
            }
            let url = item["url_resolved"]
                .as_str()
                .and_then(sanitize_http_url)
                .or_else(|| item["url"].as_str().and_then(sanitize_http_url))?;
            let parsed = Url::parse(&url).ok()?;
            if !seen.insert(parsed) {
                return None;
            }
            let genre = item["tags"]
                .as_str()
                .and_then(|tags| tags.split(',').map(str::trim).find(|s| !s.is_empty()))
                .filter(|s| !s.chars().any(char::is_control))
                .unwrap_or("Radio")
                .to_owned();
            let favicon = item["favicon"].as_str().and_then(sanitize_http_url);
            let station_uuid = item["stationuuid"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let country_code = item["countrycode"]
                .as_str()
                .map(str::trim)
                .filter(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()))
                .map(str::to_ascii_uppercase);
            let bitrate = item["bitrate"]
                .as_u64()
                .and_then(|b| u32::try_from(b).ok())
                .filter(|&b| b > 0);
            Some(DirectoryStation {
                station_uuid,
                name: name.to_owned(),
                url,
                genre,
                favicon,
                country_code,
                bitrate,
            })
        })
        .take(limit)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_mirror_urls() {
        let u = search_url(0, "kexp", 50).unwrap();
        assert_eq!(u.host_str(), Some("all.api.radio-browser.info"));
        assert!(by_tag_url(1, "jazz", 25).unwrap().as_str().contains("de1."));
        assert!(top_clicks_url(3, 50).is_none());
    }

    #[test]
    fn by_tag_url_encodes_tag_as_single_path_segment() {
        // Slash, query, fragment, percent, and traversal characters must stay
        // encoded inside the single path segment after `/json/stations/bytagexact/`.
        let slash = by_tag_url(0, "rock/pop", 25).unwrap();
        assert_eq!(slash.path(), "/json/stations/bytagexact/rock%2Fpop");
        assert_eq!(slash.fragment(), None);

        let query = by_tag_url(0, "jazz?limit=999", 25).unwrap();
        assert_eq!(query.path(), "/json/stations/bytagexact/jazz%3Flimit=999");
        let pairs: Vec<_> = query.query_pairs().collect();
        assert_eq!(pairs.len(), 4);
        assert!(pairs.iter().any(|(k, v)| k == "limit" && v == "25"));

        let fragment = by_tag_url(0, "r&b#1", 25).unwrap();
        assert_eq!(fragment.path(), "/json/stations/bytagexact/r&b%231");
        assert_eq!(fragment.fragment(), None);

        let traversal = by_tag_url(0, "../../topclick/100", 25).unwrap();
        assert!(
            traversal.path().starts_with("/json/stations/bytagexact/"),
            "path escaped bytagexact: {}",
            traversal.path()
        );
        assert_eq!(
            traversal.path_segments().unwrap().count(),
            4,
            "traversal tag split into extra segments: {}",
            traversal.path()
        );

        let percent = by_tag_url(0, "100% rock", 25).unwrap();
        assert_eq!(percent.path(), "/json/stations/bytagexact/100%25%20rock");

        let backslash = by_tag_url(0, r"rock\pop", 25).unwrap();
        assert_eq!(backslash.path(), "/json/stations/bytagexact/rock%5Cpop");

        assert!(by_tag_url(0, "", 25).is_none());
        assert!(by_tag_url(0, "   ", 25).is_none());
        assert!(by_tag_url(0, ".", 25).is_none());
        assert!(by_tag_url(0, "..", 25).is_none());
    }

    #[test]
    fn parses_stations_and_filters_unsafe_urls() {
        let rows = parse_radio_browser_stations(
            br#"[
                {"stationuuid":"uuid-1","name":" KEXP ","tags":"indie,rock","url":"https://kexp.org/old","url_resolved":"https://kexp.streamguys1.com/kexp160.aac","favicon":"https://kexp.org/logo.png","countrycode":"us","bitrate":160},
                {"name":"Copy","url":"https://kexp.streamguys1.com/kexp160.aac"},
                {"name":"Bad","url":"file:///tmp/x"},
                {"name":"Secret","url":"https://user:pass@host.test/live"}
            ]"#,
            50,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "KEXP");
        assert_eq!(rows[0].country_code.as_deref(), Some("US"));
        assert_eq!(rows[0].bitrate, Some(160));
    }

    #[test]
    fn falls_back_to_the_original_url_when_the_resolved_url_is_invalid() {
        let rows = parse_radio_browser_stations(
            br#"[
                {"name":"Fallback","url":"https://radio.example.test/live","url_resolved":"unavailable"},
                {"name":"Preferred","url":"https://radio.example.test/old","url_resolved":"https://radio.example.test/new"},
                {"name":"Neither","url":"unavailable","url_resolved":"unavailable"}
            ]"#,
            50,
        )
        .unwrap();
        let urls: Vec<_> = rows.iter().map(|row| row.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://radio.example.test/live",
                "https://radio.example.test/new"
            ]
        );
    }

    #[test]
    fn sanitize_http_url_rejects_malformed_authority_backslashes_and_whitespace() {
        for bad in [
            "https:///no-host",
            "http:///live",
            "https:example.test/live",
            r"https://example.test\@evil.test/100x100bb.jpg",
            "https://@example.test/live",
            "https://example.test/stream with spaces",
        ] {
            assert_eq!(
                sanitize_http_url(bad),
                None,
                "malformed URL must be rejected: {bad:?}"
            );
        }

        assert_eq!(
            sanitize_http_url(" HTTPS://KEXP.ORG/live ").as_deref(),
            Some("HTTPS://KEXP.ORG/live")
        );
        assert_eq!(
            sanitize_http_url("https://[2001:db8::1]:8000/live").as_deref(),
            Some("https://[2001:db8::1]:8000/live")
        );
    }
}
