use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub id: StationId,
    pub name: String,
    pub url: String,
    pub genre: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StationId(String);

impl StationId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackError {
    NoStationsConfigured,
    StationNotFound(StationId),
    PlayerUnavailable(String),
}

impl std::fmt::Display for PlaybackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlaybackError::NoStationsConfigured => write!(f, "no stations configured"),
            PlaybackError::StationNotFound(id) => {
                write!(f, "station not found: {}", id.as_ref())
            }
            PlaybackError::PlayerUnavailable(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PlaybackError {}

impl From<std::io::Error> for PlaybackError {
    fn from(value: std::io::Error) -> Self {
        Self::PlayerUnavailable(format!("{value}"))
    }
}

pub trait StationRepository {
    fn list(&self) -> Vec<Station>;
    fn get(&self, id: &StationId) -> Option<Station>;
}

impl Station {
    pub fn new(name: &str, url: &str, genre: &str) -> Result<Self, String> {
        let name = name.trim().to_string();
        let url = url.trim().to_string();
        let genre = genre.trim().to_string();

        let station = Self {
            id: StationId::new(format!(
                "station-{}",
                name.to_ascii_lowercase().replace(' ', "-")
            )),
            name,
            url,
            genre,
        };
        station.validate()?;
        Ok(station)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.id.as_ref().trim().is_empty()
            || self.name.trim().is_empty()
            || self.url.trim().is_empty()
            || self.genre.trim().is_empty()
        {
            return Err("station id, name, url, and genre must all be set".to_string());
        }

        if self.id.as_ref().chars().any(char::is_control)
            || self.name.chars().any(char::is_control)
            || self.url.chars().any(char::is_control)
            || self.genre.chars().any(char::is_control)
        {
            return Err("station fields must not contain control characters".to_string());
        }

        let Some(rest) = strip_http_scheme(&self.url) else {
            return Err("station url must use http or https".to_string());
        };
        if url_host(rest).is_empty() {
            return Err("station url must include a host".to_string());
        }

        Ok(())
    }

    /// Trim surrounding whitespace from the name, URL, and genre, as
    /// [`Station::new`] does. Use it on stations deserialized from disk.
    pub fn normalize(&mut self) {
        for field in [&mut self.name, &mut self.url, &mut self.genre] {
            let trimmed = field.trim();
            if trimmed.len() != field.len() {
                *field = trimmed.to_string();
            }
        }
    }
}

/// Derive a station name from a stream URL: the last non-empty path segment
/// (without query or fragment), else the host, else the whole URL.
pub fn station_name_from_url(url: &str) -> String {
    let url = url.trim();
    let without_suffix = url.split(['?', '#']).next().unwrap_or(url);
    let after_scheme = without_suffix
        .split_once("://")
        .map_or(without_suffix, |(_, rest)| rest);
    let (authority, path) = after_scheme.split_once('/').unwrap_or((after_scheme, ""));

    if let Some(segment) = path.split('/').rev().find(|s| !s.trim().is_empty()) {
        return segment.trim().to_string();
    }
    let host = url_host(authority);
    if !host.is_empty() {
        return host.to_string();
    }
    url.to_string()
}

/// Return the URL without its `http://` or `https://` scheme (any case).
fn strip_http_scheme(url: &str) -> Option<&str> {
    ["http://", "https://"].iter().find_map(|scheme| {
        url.get(..scheme.len())
            .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
            .map(|_| &url[scheme.len()..])
    })
}

/// The host of a URL with its scheme already removed: the authority without
/// userinfo or port. IPv6 literals keep their brackets.
fn url_host(after_scheme: &str) -> &str {
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.starts_with('[') {
        return host_port
            .find(']')
            .map_or(host_port, |end| &host_port[..=end]);
    }
    host_port.split(':').next().unwrap_or(host_port)
}

#[cfg(test)]
mod tests {
    use super::{PlaybackState, Station, StationId, StationSelection, station_name_from_url};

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
}
