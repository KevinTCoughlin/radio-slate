//! Reading a station list one entry at a time, so that one bad entry in the
//! library file or in an import does not lose every other station.

use serde::Deserialize;
use serde_json::Value;

use crate::domain::{Station, StationId};

/// Longest name or id quoted in a [`SkippedEntry`] label, in characters.
const MAX_LABEL_CHARS: usize = 60;

/// An entry of a station list that was not loaded, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedEntry {
    /// Where the entry is and what it is called, for example
    /// `station 2 "Bad FM" (id "station-bad-fm")`, `line 4 "Jazz"` or `File3`.
    pub entry: String,
    /// Why it was not loaded, for example
    /// `station url host must not contain whitespace`.
    pub reason: String,
}

impl SkippedEntry {
    pub(crate) fn new(entry: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            entry: entry.into(),
            reason: reason.into(),
        }
    }
}

impl std::fmt::Display for SkippedEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.entry, self.reason)
    }
}

/// One indented line per entry, each starting with a newline, to follow a
/// warning's first line.
pub fn skipped_lines<'a>(entries: impl IntoIterator<Item = &'a SkippedEntry>) -> String {
    entries
        .into_iter()
        .map(|entry| format!("\n  {entry}"))
        .collect()
}

/// Entry `index` (0-based) of a JSON station list as a station: deserialized,
/// trimmed with [`Station::normalize`] and validated.
pub(crate) fn station_from_json(index: usize, value: Value) -> Result<Station, SkippedEntry> {
    let entry = json_entry_label(index, &value);
    // `from_value` errors carry no line and column, which would point into
    // the single entry rather than the file.
    let mut station: Station = serde_json::from_value(value)
        .map_err(|error| SkippedEntry::new(entry.clone(), error.to_string()))?;
    station.normalize();
    station
        .validate()
        .map_err(|reason| SkippedEntry::new(entry, reason))?;
    Ok(station)
}

#[derive(Deserialize)]
struct FavoriteEntry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "streamURL", default)]
    stream_url: Option<String>,
    #[serde(default)]
    genre: String,
    #[serde(rename = "artworkURL", default)]
    artwork_url: Option<String>,
}

/// Entry `index` (0-based) of a ShoutKit `favorites` backup document
/// (`schemaVersion: 1`) as a station: deserialized from the shared mobile and
/// desktop schema, trimmed with [`Station::normalize`] and validated.
pub(crate) fn favorite_from_json(index: usize, value: Value) -> Result<Station, SkippedEntry> {
    let entry = json_entry_label(index, &value);
    let favorite: FavoriteEntry = serde_json::from_value(value)
        .map_err(|error| SkippedEntry::new(entry.clone(), error.to_string()))?;
    let genre = if favorite.genre.trim().is_empty() {
        "imported".to_owned()
    } else {
        favorite.genre
    };
    let mut station = Station {
        id: StationId::new(favorite.id.trim()),
        name: favorite.name,
        url: favorite.stream_url.unwrap_or_default(),
        genre,
        favicon: favorite.artwork_url,
    };
    station.normalize();
    station
        .validate()
        .map_err(|reason| SkippedEntry::new(entry, reason))?;
    Ok(station)
}

/// `station <n>`, plus the entry's name and id when it has them.
pub(crate) fn json_entry_label(index: usize, value: &Value) -> String {
    let field = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let mut label = format!("station {}", index.saturating_add(1));
    if let Some(name) = field("name") {
        label.push(' ');
        label.push_str(&quoted(name));
    }
    if let Some(id) = field("id") {
        label.push_str(&format!(" (id {})", quoted(id)));
    }
    label
}

/// `text` in double quotes with control characters escaped, shortened to
/// [`MAX_LABEL_CHARS`] so one huge field cannot flood the terminal.
pub(crate) fn quoted(text: &str) -> String {
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(MAX_LABEL_CHARS).collect();
    if chars.next().is_some() {
        format!("{short:?}…")
    } else {
        format!("{short:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_from_json_names_the_entry_and_the_reason() {
        let value: Value = serde_json::from_str(
            r#"{"id":"station-bad","name":"Bad FM","url":"http:// /live","genre":"g"}"#,
        )
        .unwrap();
        let skipped = station_from_json(1, value).unwrap_err();
        assert_eq!(skipped.entry, r#"station 2 "Bad FM" (id "station-bad")"#);
        assert_eq!(
            skipped.reason,
            "station url host must not contain whitespace"
        );
        assert_eq!(
            skipped.to_string(),
            r#"station 2 "Bad FM" (id "station-bad"): station url host must not contain whitespace"#
        );
    }

    #[test]
    fn station_from_json_reports_shape_errors_without_a_position() {
        let missing: Value =
            serde_json::from_str(r#"{"id":"a","name":"A","url":"http://a.test/"}"#).unwrap();
        let skipped = station_from_json(0, missing).unwrap_err();
        assert_eq!(skipped.entry, r#"station 1 "A" (id "a")"#);
        assert_eq!(skipped.reason, "missing field `genre`");

        let skipped = station_from_json(4, Value::from(7)).unwrap_err();
        assert_eq!(skipped.entry, "station 5");
        assert!(
            skipped.reason.contains("expected struct Station"),
            "{skipped}"
        );
        assert!(!skipped.reason.contains("line"), "{skipped}");
    }

    #[test]
    fn station_from_json_trims_and_accepts_valid_entries() {
        let value: Value = serde_json::from_str(
            r#"{"id":"station-a","name":" A ","url":" http://a.test/x ","genre":"g"}"#,
        )
        .unwrap();
        let station = station_from_json(0, value).unwrap();
        assert_eq!(station.name, "A");
        assert_eq!(station.url, "http://a.test/x");
    }

    #[test]
    fn labels_escape_controls_and_cap_long_text() {
        assert_eq!(quoted("a\nb"), r#""a\nb""#);
        let long = "x".repeat(MAX_LABEL_CHARS + 5);
        let label = quoted(&long);
        assert!(label.ends_with('…'), "{label}");
        assert_eq!(label.chars().filter(|&c| c == 'x').count(), MAX_LABEL_CHARS);
    }
}
