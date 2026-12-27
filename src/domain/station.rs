use std::{fmt, sync::Arc};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Visitor};

use crate::core::directory::strip_http_scheme;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub id: StationId,
    pub name: String,
    pub url: String,
    pub genre: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum StationError {
    #[error("station id, name, url, and genre must all be set")]
    MissingFields,
    #[error("station fields must not contain control characters")]
    ControlCharacters,
    #[error("station url must use http or https")]
    InvalidScheme,
    #[error("station url must include a host")]
    MissingHost,
    #[error("station url host must not contain whitespace")]
    HostContainsWhitespace,
}

impl From<StationError> for String {
    fn from(value: StationError) -> Self {
        value.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StationId(Arc<str>);

impl Serialize for StationId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for StationId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StationIdVisitor;

        impl Visitor<'_> for StationIdVisitor {
            type Value = StationId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a station ID string")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StationId(Arc::from(v)))
            }

            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(StationId(Arc::from(v)))
            }
        }

        deserializer.deserialize_str(StationIdVisitor)
    }
}

impl StationId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Arc::from(value.into()))
    }

    /// The id [`Station::new`] gives a station named `name` (trimmed).
    pub fn for_name(name: &str) -> Self {
        let trimmed = name.trim();
        let mut id = String::with_capacity("station-".len() + trimmed.len());
        id.push_str("station-");
        for ch in trimmed.chars() {
            if ch == ' ' {
                id.push('-');
            } else {
                id.push(ch.to_ascii_lowercase());
            }
        }
        Self(Arc::from(id))
    }
}

impl AsRef<str> for StationId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for StationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StationSelection {
    station_id: StationId,
}

impl StationSelection {
    pub fn new(station_id: StationId) -> Self {
        Self { station_id }
    }

    pub fn station_id(&self) -> &StationId {
        &self.station_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Buffering(StationSelection),
    Playing(StationSelection),
}

impl PlaybackState {
    pub fn status_label(&self) -> &'static str {
        match self {
            PlaybackState::Stopped => "stopped",
            PlaybackState::Playing(_) => "playing",
            PlaybackState::Buffering(_) => "buffering",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlaybackError {
    #[error("no stations configured")]
    NoStationsConfigured,
    #[error("station not found: {}", .0.as_ref())]
    StationNotFound(StationId),
    /// Neither mpv nor ffplay could be started.
    #[error("{0}")]
    PlayerUnavailable(String),
    /// A player was found, but it crashed or gave up before playing.
    #[error("the audio player could not run{}", .0.as_ref().map_or_default(|said| format!(": {said}")))]
    PlayerBroken(Option<String>),
    /// The player found nothing to play sound on.
    #[error("no sound device is available")]
    NoSoundDevice,
    /// Reconnects ran out: nothing started, the stream kept
    /// dropping, or the station could not be reached again.
    /// The message names the station, never its URL.
    #[error("{0}")]
    StreamFailed(String),
}

pub trait StationRepository {
    fn list(&self) -> Vec<Station>;
    fn get(&self, id: &StationId) -> Option<Station>;

    fn len(&self) -> usize {
        self.list().len()
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn first(&self) -> Option<Station> {
        self.list().into_iter().next()
    }
}

/// Validate raw HTTP/HTTPS stream URL rules shared by [`Station::validate`]
/// and stored state sanitization without allocating a [`Station`].
pub fn validate_stream_url(url: &str) -> Result<(), StationError> {
    if url.trim().is_empty() {
        return Err(StationError::MissingFields);
    }
    if url.chars().any(char::is_control) {
        return Err(StationError::ControlCharacters);
    }
    let Some(rest) = strip_http_scheme(url) else {
        return Err(StationError::InvalidScheme);
    };
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or(rest);
    // `http:// /live` would otherwise pass with the host " ".
    if authority.chars().any(char::is_whitespace) {
        return Err(StationError::HostContainsWhitespace);
    }
    if url_host(rest).is_empty() {
        return Err(StationError::MissingHost);
    }
    Ok(())
}

fn validate_fields(id: &str, name: &str, url: &str, genre: &str) -> Result<(), StationError> {
    if id.trim().is_empty()
        || name.trim().is_empty()
        || url.trim().is_empty()
        || genre.trim().is_empty()
    {
        return Err(StationError::MissingFields);
    }

    if id.chars().any(char::is_control)
        || name.chars().any(char::is_control)
        || url.chars().any(char::is_control)
        || genre.chars().any(char::is_control)
    {
        return Err(StationError::ControlCharacters);
    }

    validate_stream_url(url)
}

impl Station {
    pub fn new(name: &str, url: &str, genre: &str) -> Result<Self, StationError> {
        let name = name.trim();
        let url = url.trim();
        let genre = genre.trim();
        validate_fields("station", name, url, genre)?;

        Ok(Self {
            id: StationId::for_name(name),
            name: name.to_owned(),
            url: url.to_owned(),
            genre: genre.to_owned(),
            favicon: None,
        })
    }

    /// Attach a validated HTTP/HTTPS station artwork URL (`favicon`), ignoring
    /// blank or invalid values so station construction never fails on bad art.
    #[must_use]
    pub fn with_favicon(mut self, favicon: Option<&str>) -> Self {
        self.favicon = favicon.and_then(sanitize_favicon_url);
        self
    }

    pub fn validate(&self) -> Result<(), StationError> {
        validate_fields(self.id.as_ref(), &self.name, &self.url, &self.genre)
    }

    /// Trim surrounding whitespace from the name, URL, genre, and optional
    /// favicon, as [`Station::new`] does. Use it on stations deserialized from
    /// disk; an invalid favicon is cleared rather than rejecting the station.
    pub fn normalize(&mut self) {
        for field in [&mut self.name, &mut self.url, &mut self.genre] {
            let trimmed = field.trim();
            if trimmed.len() != field.len() {
                *field = trimmed.to_string();
            }
        }
        self.favicon = self.favicon.as_deref().and_then(sanitize_favicon_url);
    }
}

/// Validate a station favicon URL: HTTP or HTTPS with a valid host, no
/// control characters, whitespace, backslashes, or embedded credentials.
pub fn sanitize_favicon_url(raw: &str) -> Option<String> {
    crate::core::directory::sanitize_http_url(raw)
}

/// Derive a station name from a stream URL: the last non-empty path segment
/// (without query or fragment), else the host, else the whole URL.
pub fn station_name_from_url(url: &str) -> String {
    let url = url.trim();
    let without_suffix = url.split(['?', '#']).next().unwrap_or(url);
    let after_scheme = without_suffix
        .split_once("://")
        .map_or(without_suffix, |(_, rest)| rest);
    let (authority, path) = after_scheme
        .split_once(['/', '\\'])
        .unwrap_or((after_scheme, ""));

    if let Some(segment) = path.split(['/', '\\']).rev().find(|s| !s.trim().is_empty()) {
        return segment.trim().to_string();
    }
    let host = url_host(authority);
    if !host.is_empty() {
        return host.to_string();
    }
    url.to_string()
}

/// The host of a URL with its scheme already removed: the authority without
/// userinfo or port. IPv6 literals keep their brackets and must be well-formed.
fn url_host(after_scheme: &str) -> &str {
    let authority = after_scheme
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.starts_with('[') {
        let Some(end) = host_port.find(']') else {
            return "";
        };
        if end <= 1 {
            return "";
        }
        let trailing = &host_port[end + 1..];
        let valid_trailing = trailing.is_empty()
            || trailing
                .strip_prefix(':')
                .is_some_and(|port| port.bytes().all(|b| b.is_ascii_digit()));
        return if valid_trailing {
            &host_port[..=end]
        } else {
            ""
        };
    }
    host_port.split(':').next().unwrap_or(host_port)
}

#[cfg(test)]
mod tests {
    use super::{
        PlaybackState, Station, StationError, StationId, StationSelection, station_name_from_url,
    };

    #[test]
    fn station_rejects_invalid_input() {
        assert!(Station::new("", "https://example.test/stream", "music").is_err());
    }

    #[test]
    fn station_accepts_valid_http_stream() {
        let station = Station::new("Echo", "https://example.test/stream", "news").unwrap();
        assert_eq!(station.genre, "news");
        assert_eq!(station.url, "https://example.test/stream");
    }

    #[test]
    fn station_id_display_matches_inner_value() {
        let id = StationId::new("station-echo");
        assert_eq!(id.to_string(), "station-echo");
    }

    #[test]
    fn station_id_derived_from_name() {
        let station = Station::new("My Jazz", "https://example.test/stream", "jazz").unwrap();
        assert_eq!(station.id.to_string(), "station-my-jazz");
    }

    #[test]
    fn station_rejects_non_http_url() {
        assert!(Station::new("Bad", "ftp://example.test/stream", "rock").is_err());
    }

    #[test]
    fn station_rejects_control_characters() {
        assert!(Station::new("Bad\nName", "https://example.test/stream", "rock").is_err());
    }

    #[test]
    fn station_accepts_uppercase_scheme() {
        assert!(Station::new("Loud", "HTTP://example.test/stream", "rock").is_ok());
        assert!(Station::new("Loud", "Https://example.test/stream", "rock").is_ok());
    }

    #[test]
    fn station_rejects_url_without_host() {
        assert!(Station::new("Empty", "http://", "rock").is_err());
        assert!(Station::new("Empty", "https:///stream", "rock").is_err());
        assert!(Station::new("Empty", "http://user@:8000/stream", "rock").is_err());
        assert!(Station::new("Empty", "http://[]/live", "rock").is_err());
        assert!(Station::new("Empty", "http://[2001:db8::1/live", "rock").is_err());
        assert!(Station::new("Empty", "http://[::1]junk/live", "rock").is_err());
        assert!(Station::new("Empty", "http://[::1]:bad/live", "rock").is_err());
        assert!(Station::new("Empty", r"http://\/live", "rock").is_err());
        assert!(Station::new("Valid IPv6", "http://[::1]:8000/live", "rock").is_ok());
    }

    #[test]
    fn station_rejects_whitespace_in_url_host() {
        // Found by fuzzing: the host " " passed, and the name derived from
        // the URL was then blank.
        for url in [
            "http:// #EXTINF:97K",
            "http:// /live",
            "http:// radio.example/live",
            "http://radio .example/live",
            "http://u:p@ \u{3000}:8000/live",
            "http://[::1] /live",
        ] {
            assert_eq!(
                Station::new("Echo", url, "rock"),
                Err(StationError::HostContainsWhitespace),
                "{url:?}"
            );
        }
        // Whitespace outside the host is still the player's business.
        assert!(Station::new("Echo", "http://radio.example/my live.mp3", "rock").is_ok());
    }

    #[test]
    fn normalize_trims_deserialized_fields() {
        let mut station: Station = serde_json::from_str(
            r#"{"id":"station-a","name":" A ","url":" http://a.test/x ","genre":"g "}"#,
        )
        .unwrap();
        station.normalize();
        assert_eq!(station.name, "A");
        assert_eq!(station.url, "http://a.test/x");
        assert_eq!(station.genre, "g");
    }

    #[test]
    fn sanitize_favicon_url_rejects_backslashes_spaces_and_malformed_authorities() {
        for bad in [
            r"https://example.test\evil.test/icon.png",
            "https://example.test/icon with spaces.png",
            "https://[]/icon.png",
            "https://example.test:notaport/icon.png",
            "https://@example.test/icon.png",
            "https://user:pass@example.test/icon.png",
            "https:///no-host/icon.png",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                super::sanitize_favicon_url(bad),
                None,
                "malformed favicon URL must be rejected: {bad:?}"
            );
        }

        assert_eq!(
            super::sanitize_favicon_url(" https://example.test/icon.png ").as_deref(),
            Some("https://example.test/icon.png")
        );
        assert_eq!(
            super::sanitize_favicon_url("http://[2001:db8::1]:8000/icon.png").as_deref(),
            Some("http://[2001:db8::1]:8000/icon.png")
        );
    }

    #[test]
    fn name_from_url_uses_last_non_empty_path_segment() {
        assert_eq!(
            station_name_from_url("http://h.test/a/live.mp3"),
            "live.mp3"
        );
        assert_eq!(station_name_from_url("http://h.test/a/live/"), "live");
        assert_eq!(station_name_from_url("http://h.test/live?sid=1"), "live");
        assert_eq!(station_name_from_url("http://h.test/live#top"), "live");
    }

    #[test]
    fn name_from_url_falls_back_to_host_then_url() {
        assert_eq!(
            station_name_from_url("http://ice.example.test:8000/"),
            "ice.example.test"
        );
        assert_eq!(station_name_from_url("http://h/?sid=1"), "h");
        assert_eq!(station_name_from_url("http://u:p@[::1]:8000"), "[::1]");
        assert_eq!(station_name_from_url("http://"), "http://");
    }

    #[test]
    fn playback_state_label_matches_variant() {
        let selection = StationSelection::new(StationId::new("station-echo"));
        assert_eq!(PlaybackState::Stopped.status_label(), "stopped");
        assert_eq!(
            PlaybackState::Buffering(selection.clone()).status_label(),
            "buffering"
        );
        assert_eq!(PlaybackState::Playing(selection).status_label(), "playing");
    }

    mod properties {
        use super::super::{Station, StationId, station_name_from_url};
        use proptest::prelude::*;
        use proptest::string::string_regex;

        fn config() -> ProptestConfig {
            ProptestConfig {
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }

        fn regex(pattern: &str) -> impl Strategy<Value = String> + use<'_> {
            string_regex(pattern).unwrap_or_else(|error| panic!("bad regex {pattern}: {error}"))
        }

        /// Stream URLs as people paste them: odd scheme case, userinfo,
        /// ports, IPv6, empty and space-only segments, queries, fragments,
        /// percent escapes, non-ASCII, and surrounding whitespace.
        fn messy_url() -> impl Strategy<Value = String> {
            (
                regex(r"[ \t]{0,2}"),
                prop_oneof![
                    Just("http://"),
                    Just("HTTPS://"),
                    Just("hTtP://"),
                    Just("ftp://"),
                    Just("")
                ],
                regex(r"([a-z0-9]{1,6}(:[a-z0-9]{0,6})?@)?"),
                prop_oneof![
                    regex(r"[a-z0-9-]{0,12}(\.[a-z]{2,6})?"),
                    regex(r"\[[0-9a-f:]{2,12}\]?"),
                    regex(r"[0-9]{1,3}(\.[0-9]{1,3}){3}"),
                    regex(r"[\u{00e0}-\u{00ff}]{1,6}\.example"),
                    regex(r"[ a-z\u{00a0}\u{3000}]{1,4}"),
                ],
                regex(r"(:[0-9]{0,5})?"),
                regex(r"(/([A-Za-z0-9._~%-]|[ \u{00e9}]){0,10}){0,4}/?"),
                regex(r"(\?[a-z]{0,4}(=[a-z0-9/]{0,6})?)?(#[a-z/]{0,6})?"),
                regex(r"[ \t]{0,2}"),
            )
                .prop_map(|(lead, scheme, user, host, port, path, suffix, trail)| {
                    format!("{lead}{scheme}{user}{host}{port}{path}{suffix}{trail}")
                })
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn validate_does_not_panic(
                id in any::<String>(),
                name in any::<String>(),
                url in prop_oneof![any::<String>(), messy_url()],
                genre in any::<String>(),
            ) {
                let station = Station {
                    id: StationId::new(id),
                    name,
                    url,
                    genre,
                    favicon: None,
                };
                let _ = station.validate();
                let _ = station_name_from_url(&station.url);
            }

            /// `Station::new` output is trimmed, validated, and keyed by name.
            #[test]
            fn new_station_is_trimmed_and_valid(
                name in prop_oneof![any::<String>(), regex(r" ?[A-Za-z0-9 \u{00c0}-\u{00ff}-]{1,16} ?")],
                url in messy_url(),
                genre in prop_oneof![Just("jazz".to_string()), any::<String>()],
            ) {
                let Ok(station) = Station::new(&name, &url, &genre) else {
                    return Ok(());
                };
                prop_assert!(station.validate().is_ok());
                prop_assert_eq!(station.name.as_str(), name.trim());
                prop_assert_eq!(station.url.as_str(), url.trim());
                prop_assert_eq!(station.genre.as_str(), genre.trim());
                let id = station.id.as_ref();
                prop_assert!(id.starts_with("station-"));
                prop_assert!(!id.contains(' '));

                let mut renormalized = station.clone();
                renormalized.normalize();
                prop_assert_eq!(renormalized, station);
            }

            /// The CLI and playlist imports name a station after its URL
            /// when no name is given; that name must always be accepted.
            #[test]
            fn a_valid_url_always_yields_a_usable_name(url in messy_url()) {
                if Station::new("probe", &url, "imported").is_err() {
                    return Ok(());
                }
                let name = station_name_from_url(&url);
                prop_assert!(!name.is_empty());
                prop_assert!(!name.contains(['/', '?', '#']), "{name:?} from {url:?}");
                let station = Station::new(&name, &url, "imported");
                prop_assert!(station.is_ok(), "{name:?} from {url:?}: {station:?}");
            }
        }
    }
}
