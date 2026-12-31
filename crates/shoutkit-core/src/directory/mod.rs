//! Radio-Browser URL builders, mirror list, and response normalization shared
//! across desktop and mobile clients.

use std::{collections::HashSet, fmt};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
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
    parse_http_url(raw).map(|(trimmed, _)| trimmed.to_owned())
}

fn parse_http_url(raw: &str) -> Option<(&str, Url)> {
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
    Some((trimmed, parsed))
}

/// Return `url` without its `http://` or `https://` scheme prefix (case-insensitive).
pub fn strip_http_scheme(url: &str) -> Option<&str> {
    ["http://", "https://"].iter().find_map(|scheme| {
        url.get(..scheme.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
            .map(|_| &url[scheme.len()..])
    })
}

struct OptString(Option<String>);

impl<'de> Deserialize<'de> for OptString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptStringVisitor;

        impl<'de> Visitor<'de> for OptStringVisitor {
            type Value = OptString;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an optional string or ignored value")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(OptString(Some(v.to_owned())))
            }

            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(OptString(Some(v)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptString(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(OptString(None))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(OptString(None))
            }
        }

        deserializer.deserialize_any(OptStringVisitor)
    }
}

struct OptU32(Option<u32>);

impl<'de> Deserialize<'de> for OptU32 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptU32Visitor;

        impl<'de> Visitor<'de> for OptU32Visitor {
            type Value = OptU32;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an optional unsigned integer or ignored value")
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(OptU32(u32::try_from(v).ok().filter(|&b| b > 0)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(OptU32(u32::try_from(v).ok().filter(|&b| b > 0)))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OptU32(None))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(OptU32(None))
            }

            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(OptU32(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptU32(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptU32(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(OptU32(None))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(OptU32(None))
            }
        }

        deserializer.deserialize_any(OptU32Visitor)
    }
}

#[derive(Default)]
struct RawRadioBrowserStation {
    name: Option<String>,
    url: Option<String>,
    url_resolved: Option<String>,
    tags: Option<String>,
    favicon: Option<String>,
    stationuuid: Option<String>,
    countrycode: Option<String>,
    bitrate: Option<u32>,
}

struct ForgivingRawStation(Option<RawRadioBrowserStation>);

impl<'de> Deserialize<'de> for ForgivingRawStation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RawStationVisitor;

        impl<'de> Visitor<'de> for RawStationVisitor {
            type Value = ForgivingRawStation;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a station object or ignored value")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut raw = RawRadioBrowserStation::default();
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "name" => raw.name = map.next_value::<OptString>()?.0,
                        "url" => raw.url = map.next_value::<OptString>()?.0,
                        "url_resolved" => raw.url_resolved = map.next_value::<OptString>()?.0,
                        "tags" => raw.tags = map.next_value::<OptString>()?.0,
                        "favicon" => raw.favicon = map.next_value::<OptString>()?.0,
                        "stationuuid" => raw.stationuuid = map.next_value::<OptString>()?.0,
                        "countrycode" => raw.countrycode = map.next_value::<OptString>()?.0,
                        "bitrate" => raw.bitrate = map.next_value::<OptU32>()?.0,
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(ForgivingRawStation(Some(raw)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(ForgivingRawStation(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(ForgivingRawStation(None))
            }
        }

        deserializer.deserialize_any(RawStationVisitor)
    }
}

fn convert_raw_station(
    raw: &RawRadioBrowserStation,
    seen: &mut HashSet<Url>,
) -> Option<DirectoryStation> {
    let name = raw.name.as_deref()?.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    let (trimmed_url, parsed) = raw
        .url_resolved
        .as_deref()
        .and_then(parse_http_url)
        .or_else(|| raw.url.as_deref().and_then(parse_http_url))?;
    if !seen.insert(parsed) {
        return None;
    }
    let genre = raw
        .tags
        .as_deref()
        .and_then(|tags| {
            tags.split(',')
                .map(str::trim)
                .find(|tag| !tag.is_empty() && !tag.chars().any(char::is_control))
        })
        .unwrap_or("Radio")
        .to_owned();
    let favicon = raw.favicon.as_deref().and_then(sanitize_http_url);
    let station_uuid = raw
        .stationuuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let country_code = raw
        .countrycode
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .map(str::to_ascii_uppercase);
    Some(DirectoryStation {
        station_uuid,
        name: name.to_owned(),
        url: trimmed_url.to_owned(),
        genre,
        favicon,
        country_code,
        bitrate: raw.bitrate,
    })
}

pub fn parse_radio_browser_stations(
    bytes: &[u8],
    limit: usize,
) -> Result<Vec<DirectoryStation>, serde_json::Error> {
    struct StationListVisitor {
        limit: usize,
    }

    impl<'de> Visitor<'de> for StationListVisitor {
        type Value = Vec<DirectoryStation>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON array of Radio Browser stations")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let cap = self.limit.min(100);
            let mut results = Vec::with_capacity(cap);
            let mut seen = HashSet::with_capacity(cap);
            while results.len() < self.limit {
                let Some(ForgivingRawStation(maybe_raw)) = seq.next_element()? else {
                    return Ok(results);
                };
                if let Some(raw) = maybe_raw
                    && let Some(station) = convert_raw_station(&raw, &mut seen)
                {
                    results.push(station);
                }
            }
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(results)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    let stations = de.deserialize_seq(StationListVisitor { limit })?;
    de.end()?;
    Ok(stations)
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
    fn picks_the_first_usable_genre_tag() {
        let rows = parse_radio_browser_stations(
            br#"[
                {"name":"Jazz station","url":"https://radio.example.test/jazz","tags":" ,bad\u0000tag, jazz ,rock"},
                {"name":"No usable tags","url":"https://radio.example.test/live","tags":" ,bad\u0000tag, "}
            ]"#,
            50,
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].genre, "jazz");
        assert_eq!(rows[1].genre, "Radio");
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
