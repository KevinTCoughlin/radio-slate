use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use super::station_entries::{SkippedEntry, favorite_from_json, quoted, station_from_json};
use crate::application::playlist::parsers::{lines as playlist_line_ranges, pls_lines};
use crate::domain::{Station, redact_url, station_name_from_url};

/// Playlist and JSON imports larger than this are rejected before parsing.
const MAX_IMPORT_BYTES: u64 = 1024 * 1024;

/// Schema version shared with ShoutKit Android (`FavoritesBackupCodec`) and
/// ShoutKit iOS (`FavoritesTransferDocument`).
const FAVORITES_SCHEMA_VERSION: u32 = 1;

#[derive(serde::Serialize)]
struct FavoritesDocumentOut<'a> {
    favorites: Vec<FavoriteOut<'a>>,
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
}

#[derive(serde::Serialize)]
struct FavoriteOut<'a> {
    #[serde(rename = "artworkURL", skip_serializing_if = "Option::is_none")]
    artwork_url: Option<&'a str>,
    genre: &'a str,
    id: &'a str,
    name: &'a str,
    #[serde(rename = "sortIndex")]
    sort_index: usize,
    #[serde(rename = "streamURL")]
    stream_url: &'a str,
}

// ── Public API ────────────────────────────────────────────────────────────────

/// The stations read from an import file, and the entries that were not
/// stations. One bad entry does not stop the others from importing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub stations: Vec<Station>,
    /// Entries skipped because they do not make a valid station, in file
    /// order. Blank lines, comments and unknown keys are not entries.
    pub skipped: Vec<SkippedEntry>,
}

/// Import stations from `path`, auto-detecting the format by file extension.
///
/// Supported extensions: `.pls`, `.m3u`, `.m3u8`, `.json`.
/// Files larger than 1 MiB are rejected. A playlist that is not valid UTF-8
/// is read as Windows-1252, the encoding older playlist writers used; JSON
/// must be UTF-8. Entries that are not valid stations are skipped and listed
/// in [`ImportReport::skipped`]; only an unreadable file, or JSON that is
/// neither a ShoutKit favorites backup nor an array, fails the import.
pub fn import_from_path(path: impl AsRef<Path>) -> anyhow::Result<ImportReport> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Each parser strips a leading byte order mark once.
    let bytes = read_capped_bytes(path)?;
    match ext.as_str() {
        "pls" => Ok(read_pls(&playlist_text(bytes))),
        "m3u" | "m3u8" => Ok(read_m3u(&playlist_text(bytes))),
        "json" => parse_json(&String::from_utf8(bytes)?),
        other => anyhow::bail!("unsupported import format '.{other}'; expected pls, m3u, or json"),
    }
}

/// Parse a PLS playlist and return the contained stations.
///
/// The genre of every imported station is set to `"imported"`.
/// Entries that fail validation are skipped; [`import_from_path`] reports
/// them.
pub fn parse_pls(content: &str) -> anyhow::Result<Vec<Station>> {
    Ok(read_pls(content).stations)
}

fn read_pls(content: &str) -> ImportReport {
    let mut files: HashMap<u32, (usize, &str)> = HashMap::new();
    let mut titles: HashMap<u32, String> = HashMap::new();

    for (start, end) in pls_lines(content) {
        let line = &content[start..end];
        // Keys are case-insensitive and may have spaces around '='.
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if let Some(idx) = pls_index(&key, "file") {
            if value.is_empty() {
                // Report a missing URL unless another line provides one.
                files.entry(idx).or_insert((start, value));
            } else {
                files.insert(idx, (start, value));
            }
        } else if let Some(idx) = pls_index(&key, "title")
            && !value.is_empty()
        {
            titles.insert(idx, value.to_string());
        }
    }

    let mut files: Vec<_> = files.into_iter().collect();
    files.sort_unstable_by_key(|&(idx, _)| idx);

    let mut report = ImportReport::default();
    let mut skipped = Vec::new();
    for (idx, (offset, url)) in files {
        let title = titles.get(&idx);
        let name = title.cloned().unwrap_or_else(|| station_name_from_url(url));
        match Station::new(&name, url, "imported") {
            Ok(station) => report.stations.push(station),
            Err(reason) => {
                let entry = match title {
                    Some(title) => format!("File{idx} {}", quoted(title)),
                    None => format!("File{idx}"),
                };
                skipped.push((offset, SkippedEntry::new(entry, reason)));
            }
        }
    }
    // Stations follow PLS indices; diagnostics follow the source file.
    skipped.sort_unstable_by_key(|&(offset, _)| offset);
    report.skipped = skipped.into_iter().map(|(_, entry)| entry).collect();
    report
}

/// Parse an M3U / M3U8 playlist and return the contained stations.
///
/// Extended M3U (`#EXTINF`, matched case-insensitively) metadata is used for
/// the station name when present. Plain M3U files are also supported; the
/// station name is derived from the stream URL in that case.
/// Entries that fail validation are skipped; [`import_from_path`] reports
/// them.
pub fn parse_m3u(content: &str) -> anyhow::Result<Vec<Station>> {
    Ok(read_m3u(content).stations)
}

fn read_m3u(content: &str) -> ImportReport {
    let mut report = ImportReport::default();
    let mut pending_name: Option<String> = None;

    for (index, (start, end)) in playlist_line_ranges(content).enumerate() {
        let line = content[start..end].trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            if let Some((tag, info)) = comment.split_once(':')
                && tag.eq_ignore_ascii_case("EXTINF")
            {
                // Each #EXTINF describes the next URL only, so an empty title
                // must not leave the previous entry's title pending.
                pending_name = extinf_title(info).map(str::to_string);
            }
        } else {
            let url = line.to_string();
            let name = pending_name
                .take()
                .unwrap_or_else(|| station_name_from_url(&url));
            match Station::new(&name, &url, "imported") {
                Ok(station) => report.stations.push(station),
                Err(reason) => report.skipped.push(SkippedEntry::new(
                    format!("line {} {}", index + 1, quoted(&redact_url(&url))),
                    reason,
                )),
            }
        }
    }
    report
}

/// Export `stations` as a pretty-printed ShoutKit favorites backup JSON
/// document (`schemaVersion: 1`), compatible with ShoutKit Android and iOS.
pub fn export_to_json(stations: &[Station]) -> anyhow::Result<String> {
    let document = FavoritesDocumentOut {
        favorites: stations
            .iter()
            .enumerate()
            .map(|(sort_index, station)| FavoriteOut {
                artwork_url: station.favicon.as_deref(),
                genre: &station.genre,
                id: station.id.as_ref(),
                name: &station.name,
                sort_index,
                stream_url: &station.url,
            })
            .collect(),
        schema_version: FAVORITES_SCHEMA_VERSION,
    };
    Ok(serde_json::to_string_pretty(&document)?)
}

/// Export `stations` as an Extended M3U playlist string.
pub fn export_to_m3u(stations: &[Station]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for s in stations {
        out.push_str(&format!("#EXTINF:-1,{}\n{}\n", s.name, s.url));
    }
    out
}

/// Write the station list to `path`, choosing the format by file extension.
///
/// Supported extensions: `.json`, `.m3u`, `.m3u8`.
pub fn export_to_path(stations: &[Station], path: impl AsRef<Path>) -> anyhow::Result<()> {
    let path = path.as_ref();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let content = match ext.as_str() {
        "json" => export_to_json(stations)?,
        "m3u" | "m3u8" => export_to_m3u(stations),
        other => anyhow::bail!("unsupported export format '.{other}'; expected json or m3u"),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

/// Read `path`, refusing anything above [`MAX_IMPORT_BYTES`].
fn read_capped_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX_IMPORT_BYTES {
        anyhow::bail!(
            "import file '{}' is {len} bytes, above the 1 MiB limit",
            path.display()
        );
    }
    let mut content = Vec::new();
    file.take(MAX_IMPORT_BYTES.saturating_add(1))
        .read_to_end(&mut content)?;
    if content.len() as u64 > MAX_IMPORT_BYTES {
        anyhow::bail!("import file '{}' is above the 1 MiB limit", path.display());
    }
    Ok(content)
}

/// Playlist text: UTF-8 when the bytes are valid UTF-8, otherwise
/// Windows-1252. Plain `.m3u` and `.pls` predate UTF-8 playlists, and
/// station titles such as "Café" are often saved in the Windows code page.
/// Failing the whole import on one such byte would lose every station.
pub(crate) fn playlist_text(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let bytes = error.as_bytes();
            // Drop the UTF-8 marker before it turns into Windows-1252 text.
            decode_windows_1252(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        }
    }
}

/// Decode Windows-1252. Bytes 0x80–0x9F are mostly printable there
/// (curly quotes, dashes, €), not the C1 controls Latin-1 would give, which
/// would fail station validation. The five unassigned bytes become U+FFFD.
fn decode_windows_1252(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '€', '\u{FFFD}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{FFFD}', 'Ž',
        '\u{FFFD}', '\u{FFFD}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ',
        '\u{FFFD}', 'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
            _ => char::from(byte),
        })
        .collect()
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Drop one leading UTF-8 byte order mark, as written by some editors.
fn strip_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

/// Parse the canonical 1-based entry number of a lowercased PLS key such as `file1`.
fn pls_index(key: &str, prefix: &str) -> Option<u32> {
    let digits = key.strip_prefix(prefix)?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Return the title of an `#EXTINF:<duration> <attributes>,<title>` line
/// (prefix already removed): the text after the first comma that is not
/// inside a double-quoted attribute value. `None` if there is no title.
fn extinf_title(info: &str) -> Option<&str> {
    let mut in_quotes = false;
    for (i, ch) in info.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                let title = info[i + 1..].trim();
                return (!title.is_empty()).then_some(title);
            }
            _ => {}
        }
    }
    None
}

/// Parse a ShoutKit favorites backup object (`schemaVersion: 1`) or a legacy
/// JSON array of stations. Any other JSON shape fails; individual entries that
/// are not valid stations are skipped and reported.
fn parse_json(content: &str) -> anyhow::Result<ImportReport> {
    let root: serde_json::Value = serde_json::from_str(strip_bom(content))?;
    match root {
        serde_json::Value::Array(entries) => Ok(parse_legacy_json_array(entries)),
        serde_json::Value::Object(map)
            if map.contains_key("schemaVersion") || map.contains_key("favorites") =>
        {
            parse_favorites_document(map)
        }
        _ => {
            anyhow::bail!("expected a ShoutKit favorites backup object or a JSON array of stations")
        }
    }
}

fn parse_legacy_json_array(entries: Vec<serde_json::Value>) -> ImportReport {
    let mut report = ImportReport::default();
    for (index, value) in entries.into_iter().enumerate() {
        match station_from_json(index, value) {
            Ok(station) => report.stations.push(station),
            Err(skipped) => report.skipped.push(skipped),
        }
    }
    report
}

fn parse_favorites_document(
    mut map: serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<ImportReport> {
    let Some(version) = map.get("schemaVersion").and_then(serde_json::Value::as_i64) else {
        anyhow::bail!("favorites backup is missing an integer schemaVersion");
    };
    if version != i64::from(FAVORITES_SCHEMA_VERSION) {
        anyhow::bail!("unsupported favorites backup format version: {version}");
    }
    let Some(serde_json::Value::Array(entries)) = map.remove("favorites") else {
        anyhow::bail!("favorites backup is missing a favorites array");
    };

    let mut report = ImportReport::default();
    let mut stations = Vec::new();
    for (file_index, value) in entries.into_iter().enumerate() {
        let sort_index = value
            .get("sortIndex")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        match favorite_from_json(file_index, value) {
            Ok(station) => stations.push((sort_index, station)),
            Err(skipped) => report.skipped.push(skipped),
        }
    }
    stations.sort_by_key(|(sort_index, _)| *sort_index);
    report.stations = stations.into_iter().map(|(_, station)| station).collect();
    Ok(report)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// Arbitrary playlist text must not panic. A parsed station list, written
    /// back in the format the parser accepts, must parse to the same stations.
    /// Genre does not round-trip: every import is stored as `"imported"`.
    mod properties {
        use super::super::{export_to_json, export_to_m3u, parse_json, parse_m3u, parse_pls};
        use crate::domain::Station;
        use proptest::prelude::*;
        use proptest::string::string_regex;

        fn playlist_config() -> ProptestConfig {
            // Passing cases are not interesting enough to write under src/.
            ProptestConfig {
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }

        fn regex(pattern: &str) -> impl Strategy<Value = String> + use<'_> {
            string_regex(pattern).unwrap_or_else(|error| panic!("bad regex {pattern}: {error}"))
        }

        /// Arbitrary Unicode, including controls, a BOM, and embedded NULs.
        fn hostile_text() -> impl Strategy<Value = String> {
            prop::collection::vec(any::<char>(), 0..400)
                .prop_map(|chars| chars.into_iter().collect())
        }

        /// Names the playlist writers can put on one line: no controls, no
        /// surrounding whitespace, and punctuation the parsers have to keep.
        fn station_name() -> impl Strategy<Value = String> {
            prop_oneof![
                regex(r"[A-Za-z0-9](?:[A-Za-z0-9 ._,='#?&/+-]{0,32}[A-Za-z0-9])?"),
                prop::collection::vec(proptest::char::range('\u{00C0}', '\u{00FF}'), 1..12)
                    .prop_map(|chars| chars.into_iter().collect()),
            ]
        }

        fn stream_url() -> impl Strategy<Value = String> {
            (
                prop_oneof![Just("http://"), Just("https://")],
                regex(r"[a-z0-9](?:[a-z0-9-]{0,20}[a-z0-9])?"),
                regex(r"[A-Za-z0-9._~-]{0,24}"),
            )
                .prop_map(|(scheme, host, path)| {
                    if path.is_empty() {
                        format!("{scheme}{host}.test/stream")
                    } else {
                        format!("{scheme}{host}.test/{path}")
                    }
                })
        }

        fn valid_station() -> impl Strategy<Value = Station> {
            (station_name(), stream_url()).prop_map(|(name, url)| {
                Station::new(&name, &url, "jazz")
                    .unwrap_or_else(|error| panic!("generated station should validate: {error}"))
            })
        }

        /// PLS has no production exporter. This is the subset `parse_pls` reads.
        fn stations_to_pls(stations: &[Station]) -> String {
            let mut out = String::from("[playlist]\n");
            for (index, station) in stations.iter().enumerate() {
                let n = index + 1;
                out.push_str(&format!(
                    "File{n}={}\nTitle{n}={}\n",
                    station.url, station.name
                ));
            }
            out
        }

        fn assert_imported(stations: &[Station]) -> Result<(), TestCaseError> {
            for station in stations {
                prop_assert!(station.validate().is_ok(), "{station:?}");
                prop_assert_eq!(station.genre.as_str(), "imported");
            }
            Ok(())
        }

        proptest! {
            #![proptest_config(playlist_config())]

            #[test]
            fn parse_pls_arbitrary_input_does_not_panic(input in hostile_text()) {
                // `Err` is a handled rejection, not a panic. These parsers
                // currently always return `Ok` and skip bad entries.
                let Ok(stations) = parse_pls(&input) else {
                    return Ok(());
                };
                assert_imported(&stations)?;
                let again = parse_pls(&stations_to_pls(&stations))
                    .expect("canonical pls should parse");
                prop_assert_eq!(again, stations);
            }

            #[test]
            fn parse_m3u_arbitrary_input_does_not_panic(input in hostile_text()) {
                let Ok(stations) = parse_m3u(&input) else {
                    return Ok(());
                };
                assert_imported(&stations)?;
                let again = parse_m3u(&export_to_m3u(&stations))
                    .expect("canonical m3u should parse");
                prop_assert_eq!(again, stations);
            }

            #[test]
            fn parse_json_arbitrary_input_does_not_panic(input in hostile_text()) {
                if let Ok(report) = parse_json(&input) {
                    for station in &report.stations {
                        prop_assert!(station.validate().is_ok(), "{station:?}");
                    }
                }
            }

            /// JSON is the one format that carries id and genre, so an export
            /// must import back identically, not just by name and URL.
            #[test]
            fn json_round_trip_preserves_every_field(
                stations in prop::collection::vec(valid_station(), 0..6)
            ) {
                let json = export_to_json(&stations).expect("stations should serialize");
                let report = parse_json(&json).expect("exported json should parse");
                prop_assert!(report.skipped.is_empty(), "{:?}", report.skipped);
                prop_assert_eq!(report.stations, stations);
            }

            #[test]
            fn pls_round_trip_preserves_name_and_url(
                stations in prop::collection::vec(valid_station(), 0..6)
            ) {
                let parsed = parse_pls(&stations_to_pls(&stations))
                    .expect("generated pls should parse");
                prop_assert_eq!(parsed.len(), stations.len());
                for (parsed, original) in parsed.iter().zip(stations.iter()) {
                    prop_assert_eq!(parsed.name.as_str(), original.name.as_str());
                    prop_assert_eq!(parsed.url.as_str(), original.url.as_str());
                    prop_assert_eq!(parsed.genre.as_str(), "imported");
                }
            }

            #[test]
            fn m3u_round_trip_preserves_name_and_url(
                stations in prop::collection::vec(valid_station(), 0..6)
            ) {
                let parsed = parse_m3u(&export_to_m3u(&stations))
                    .expect("generated m3u should parse");
                prop_assert_eq!(parsed.len(), stations.len());
                for (parsed, original) in parsed.iter().zip(stations.iter()) {
                    prop_assert_eq!(parsed.name.as_str(), original.name.as_str());
                    prop_assert_eq!(parsed.url.as_str(), original.url.as_str());
                    prop_assert_eq!(parsed.genre.as_str(), "imported");
                }
            }
        }
    }

    // ── PLS ──────────────────────────────────────────────────────────────────

    #[test]
    fn parse_pls_accepts_cr_only_line_endings() {
        let pls = "\u{feff}[playlist]\rFile1=http://a.test/live\rTitle1=First\rFile2=http://b.test/live\rTitle2=Second";
        let stations = parse_pls(pls).unwrap();
        let names: Vec<_> = stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["First", "Second"]);
    }

    #[test]
    fn parse_pls_extracts_stations() {
        let pls = "\
[playlist]
NumberOfEntries=2

File1=http://stream1.example.test/radio
Title1=Test Radio One

File2=https://stream2.example.test/live
Title2=Test Radio Two

Version=2
";
        let stations = parse_pls(pls).unwrap();
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].name, "Test Radio One");
        assert_eq!(stations[0].url, "http://stream1.example.test/radio");
        assert_eq!(stations[1].name, "Test Radio Two");
    }

    #[test]
    fn read_pls_ignores_files_and_titles_outside_the_playlist_section() {
        let report = read_pls(
            "\
File1=http://a.test/prelude
[playlist]
File2=http://a.test/live
Title2=Live Radio
[backup]
File2=http://a.test/backup
Title2=Backup Radio
File3=not-a-url",
        );
        assert_eq!(report.stations.len(), 1);
        assert_eq!(report.stations[0].name, "Live Radio");
        assert_eq!(report.stations[0].url, "http://a.test/live");
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn parse_pls_falls_back_to_url_derived_name() {
        let pls = "File1=http://stream.example.test/audio.mp3\n";
        let stations = parse_pls(pls).unwrap();
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "audio.mp3");
    }

    #[test]
    fn parse_pls_skips_entries_with_invalid_url() {
        let pls = "File1=not-a-url\nTitle1=Bad\n";
        let stations = parse_pls(pls).unwrap();
        assert!(stations.is_empty());
    }

    #[test]
    fn read_pls_reports_skipped_entries() {
        let pls = "[playlist]\nFile1=http://a.test/x\nTitle1=Good\nFile2=not-a-url\nTitle2=Bad\nFile3=http:// /x\n";
        let report = read_pls(pls);
        assert_eq!(report.stations.len(), 1);
        assert_eq!(report.stations[0].name, "Good");
        let skipped: Vec<String> = report.skipped.iter().map(ToString::to_string).collect();
        assert_eq!(
            skipped,
            [
                r#"File2 "Bad": station url must use http or https"#,
                "File3: station url host must not contain whitespace",
            ]
        );
    }

    #[test]
    fn read_pls_keeps_skips_in_file_order_and_stations_in_index_order() {
        let pls = "[playlist]\n\
            File4=not-a-url\n\
            File3=https://second.test/live\n\
            File2=\n\
            File1=https://first.test/live\n";
        let report = read_pls(pls);
        let urls: Vec<_> = report.stations.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://first.test/live", "https://second.test/live"]
        );
        let skipped: Vec<_> = report.skipped.iter().map(|s| s.entry.as_str()).collect();
        assert_eq!(skipped, ["File4", "File2"]);
    }

    #[test]
    fn read_pls_reports_blank_file_entries_without_erasing_valid_urls() {
        let pls = "[playlist]\nFile1=http://a.test/live\nFile1=\nTitle1=Good\nFile2=  \nTitle2=Missing Stream\nFile3=\nFile3=https://b.test/live\nTitle3=Also Good\n";
        let report = read_pls(pls);
        let names: Vec<_> = report.stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Good", "Also Good"]);
        let skipped: Vec<_> = report.skipped.iter().map(ToString::to_string).collect();
        assert_eq!(
            skipped,
            [r#"File2 "Missing Stream": station id, name, url, and genre must all be set"#]
        );
    }

    #[test]
    fn parse_pls_names_stations_from_host_when_path_is_empty() {
        let stations = parse_pls("File1=http://ice.example.test:8000/\n").unwrap();
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "ice.example.test");
    }

    #[test]
    fn parse_pls_ignores_leading_bom() {
        let stations = parse_pls("\u{feff}File1=http://a.test/one.mp3\n").unwrap();
        assert_eq!(stations.len(), 1);
    }

    #[test]
    fn parse_pls_keys_are_case_insensitive_and_space_tolerant() {
        let pls = "[playlist]\nfile1=http://a.test/x\ntitle1=Lower\nFile2 = http://b.test/y\nTITLE2 = Spaced\n";
        let stations = parse_pls(pls).unwrap();
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].name, "Lower");
        assert_eq!(stations[1].url, "http://b.test/y");
        assert_eq!(stations[1].name, "Spaced");
    }

    #[test]
    fn parse_pls_rejects_non_canonical_entry_indices() {
        let pls = "[playlist]\n\
            File1=http://good.test/live\n\
            Title1=Good\n\
            File+1=http://signed.test/live\n\
            Title+1=Signed\n\
            File01=http://padded.test/live\n\
            Title01=Padded\n\
            File 1=http://spaced.test/live\n\
            Title 1=Spaced\n\
            File0=http://zero.test/live\n\
            Title0=Zero\n\
            File+2=http://signed2.test/live\n\
            Title+2=Signed2\n";
        let report = read_pls(pls);
        assert_eq!(report.stations.len(), 1, "{:?}", report.stations);
        assert_eq!(report.stations[0].name, "Good");
        assert_eq!(report.stations[0].url, "http://good.test/live");
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    }

    // ── M3U ──────────────────────────────────────────────────────────────────

    #[test]
    fn read_m3u_counts_mixed_line_endings_once() {
        let m3u =
            "#EXTM3U\r#EXTINF:-1,First\rhttp://a.test/live\r\n\nnot-a-url\rhttp://b.test/second";
        let report = read_m3u(m3u);
        let names: Vec<_> = report.stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["First", "second"]);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].entry, r#"line 5 "not-a-url""#);
    }

    #[test]
    fn parse_m3u_names_stations_without_a_path() {
        let stations =
            parse_m3u("http://ice.example.test/\nhttp://h/?sid=1\nhttp://h.test/live?sid=1\n")
                .unwrap();
        let names: Vec<&str> = stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["ice.example.test", "h", "live"]);
    }

    #[test]
    fn parse_m3u_keeps_first_entry_after_bom() {
        let stations = parse_m3u("\u{feff}http://a.test/one.mp3\nhttp://b.test/two.mp3\n").unwrap();
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].name, "one.mp3");
    }

    #[test]
    fn parse_m3u_title_follows_quoted_attributes_with_commas() {
        let m3u = "#EXTINF:-1 tvg-name=\"Foo, Bar\" tvg-logo=\"x\",Real Name\nhttp://a.test/x\n";
        let stations = parse_m3u(m3u).unwrap();
        assert_eq!(stations[0].name, "Real Name");
    }

    #[test]
    fn parse_m3u_empty_title_does_not_reuse_previous_title() {
        let m3u = "#EXTINF:-1,First\n#EXTINF:-1,\nhttp://a.test/x\n";
        let stations = parse_m3u(m3u).unwrap();
        assert_eq!(stations[0].name, "x");
    }

    #[test]
    fn parse_m3u_accepts_mixed_case_extinf_tags() {
        let m3u = "#extm3u\n#ExtInf:-1,First Station\nhttp://a.test/one\n\
                   #EXTINF:-1,Stale Title\n#extinf:-1,\nhttp://b.test/two\n";
        let stations = parse_m3u(m3u).unwrap();
        let names: Vec<_> = stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["First Station", "two"]);
    }

    #[test]
    fn parse_m3u_extended_extracts_stations() {
        let m3u = "\
#EXTM3U
#EXTINF:-1,Echo Jazz
http://jazz.example.test/stream
#EXTINF:-1,World Beat FM
https://world.example.test/live
";
        let stations = parse_m3u(m3u).unwrap();
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].name, "Echo Jazz");
        assert_eq!(stations[1].url, "https://world.example.test/live");
    }

    #[test]
    fn parse_m3u_plain_derives_name_from_url() {
        let m3u = "#EXTM3U\nhttp://stream.example.test/plain.mp3\n";
        let stations = parse_m3u(m3u).unwrap();
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "plain.mp3");
    }

    #[test]
    fn parse_m3u_skips_entries_with_invalid_url() {
        let m3u = "#EXTM3U\n#EXTINF:-1,Bad\nnot-a-url\n";
        let stations = parse_m3u(m3u).unwrap();
        assert!(stations.is_empty());
    }

    #[test]
    fn read_m3u_reports_skipped_entries_by_line() {
        let m3u = "#EXTM3U\n#EXTINF:-1,Good\nhttp://a.test/x\n\n#EXTINF:-1,Bad\nnot-a-url\n# comment\nhttp:// /x\n";
        let report = read_m3u(m3u);
        assert_eq!(report.stations.len(), 1);
        let skipped: Vec<String> = report.skipped.iter().map(ToString::to_string).collect();
        assert_eq!(
            skipped,
            [
                r#"line 6 "not-a-url": station url must use http or https"#,
                r#"line 8 "http:// /x": station url host must not contain whitespace"#,
            ]
        );
    }

    #[test]
    fn import_from_path_reports_skipped_entries() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("list.m3u");
        fs::write(&path, "http://a.test/x\nftp://b.test/y\n").unwrap();
        let report = import_from_path(&path).unwrap();
        assert_eq!(report.stations.len(), 1);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].entry, r#"line 2 "ftp://b.test/y""#);
    }

    #[test]
    fn skipped_m3u_entries_are_named_without_their_secrets() {
        // The warning goes to stderr and into terminal scrollback; a login
        // or token in a rejected line stays in the file.
        let report = read_m3u(
            "rtsp://dj:s3cret@cam.example:554/live?token=TOPSECRET\n\
             ftp://files.example/a8f3k29dk3l0qp7z/x.mp3#k=TOPSECRET\n",
        );
        let skipped: Vec<String> = report.skipped.iter().map(ToString::to_string).collect();
        assert_eq!(
            skipped,
            [
                r#"line 1 "rtsp://cam.example:554/live": station url must use http or https"#,
                r#"line 2 "ftp://files.example/…/x.mp3": station url must use http or https"#,
            ]
        );
    }

    // ── JSON ─────────────────────────────────────────────────────────────────

    #[test]
    fn parse_json_round_trips_stations() {
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        let json = serde_json::to_string(&vec![station.clone()]).unwrap();
        let stations = parse_json(&json).unwrap().stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "Echo");
    }

    #[test]
    fn parse_json_skips_invalid_deserialized_station() {
        let json = r#"[{"id":"bad","name":"Bad","url":"file:///etc/passwd","genre":"test"}]"#;
        let report = parse_json(json).unwrap();
        assert!(report.stations.is_empty());
        assert_eq!(
            report.skipped,
            [SkippedEntry::new(
                r#"station 1 "Bad" (id "bad")"#,
                "station url must use http or https"
            )]
        );
    }

    #[test]
    fn parse_json_imports_good_entries_and_reports_bad_ones() {
        let json = r#"[
            {"id":"station-a","name":"A","url":"http://a.test/x","genre":"g"},
            {"id":"station-b","name":"B","url":"http:// /live","genre":"g"},
            {"id":"station-c","name":"C","url":"http://c.test/x"},
            42,
            {"id":"station-d","name":"D","url":"https://d.test/x","genre":"g"}
        ]"#;
        let report = parse_json(json).unwrap();
        let names: Vec<_> = report.stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["A", "D"]);
        let skipped: Vec<String> = report.skipped.iter().map(ToString::to_string).collect();
        assert_eq!(
            skipped,
            [
                r#"station 2 "B" (id "station-b"): station url host must not contain whitespace"#,
                r#"station 3 "C" (id "station-c"): missing field `genre`"#,
                "station 4: invalid type: integer `42`, expected struct Station",
            ]
        );

        // Text that is not a JSON array of entries is still an error.
        assert!(parse_json(r#"{"stations":[]}"#).is_err());
        assert!(parse_json("[").is_err());
    }

    #[test]
    fn parse_json_trims_padded_urls() {
        let json = r#"[{"id":"station-a","name":"A","url":" http://a.test/x ","genre":"g"}]"#;
        assert_eq!(parse_json(json).unwrap().stations[0].url, "http://a.test/x");
    }

    #[test]
    fn parse_json_imports_shoutkit_favorites_backup_and_sorts_stably() {
        let json = r#"{
            "schemaVersion": 1,
            "favorites": [
                {
                    "id": "uuid-second",
                    "name": "Second FM",
                    "streamURL": "https://second.example.test/live",
                    "genre": "",
                    "artworkURL": "javascript:alert(1)",
                    "sortIndex": 2
                },
                {
                    "id": "uuid-bad",
                    "name": "No Stream",
                    "genre": "jazz",
                    "sortIndex": 1
                },
                {
                    "id": "uuid-first",
                    "name": "First FM",
                    "streamURL": "https://first.example.test/live",
                    "genre": "jazz",
                    "artworkURL": "https://cdn.example.test/first.png",
                    "sortIndex": 0
                },
                {
                    "id": "uuid-tie",
                    "name": "Tie FM",
                    "streamURL": "https://tie.example.test/live",
                    "genre": "eclectic",
                    "sortIndex": 0
                }
            ]
        }"#;
        let report = parse_json(json).unwrap();
        let ids: Vec<_> = report.stations.iter().map(|s| s.id.as_ref()).collect();
        assert_eq!(ids, ["uuid-first", "uuid-tie", "uuid-second"]);
        assert_eq!(
            report.stations[0].favicon.as_deref(),
            Some("https://cdn.example.test/first.png")
        );
        assert_eq!(report.stations[2].genre, "imported");
        assert_eq!(report.stations[2].favicon, None);
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(
            report.skipped[0].entry,
            r#"station 2 "No Stream" (id "uuid-bad")"#
        );
    }

    #[test]
    fn parse_json_reports_skipped_favorites_in_file_order() {
        let json = r#"{
            "schemaVersion": 1,
            "favorites": [
                {"id":"first", "name":"First", "sortIndex":2},
                {"id":"valid", "name":"Valid", "streamURL":"https://a.test/live", "sortIndex":1},
                {"id":"last", "name":"Last", "sortIndex":0}
            ]
        }"#;
        let report = parse_json(json).unwrap();
        let skipped: Vec<_> = report
            .skipped
            .iter()
            .map(|entry| entry.entry.as_str())
            .collect();
        assert_eq!(
            skipped,
            [
                r#"station 1 "First" (id "first")"#,
                r#"station 3 "Last" (id "last")"#,
            ]
        );
    }

    #[test]
    fn parse_json_rejects_unsupported_favorites_schema_version() {
        let err = parse_json(r#"{"schemaVersion":2,"favorites":[]}"#).unwrap_err();
        assert!(
            err.to_string()
                .contains("unsupported favorites backup format version: 2"),
            "{err}"
        );
        assert!(parse_json(r#"{"favorites":[]}"#).is_err());
        assert!(parse_json(r#"{"schemaVersion":1,"favorites":"bad"}"#).is_err());
    }

    // ── Export ───────────────────────────────────────────────────────────────

    #[test]
    fn export_to_json_produces_shoutkit_favorites_backup() {
        let station = Station::new("Echo", "https://example.test/stream", "jazz")
            .unwrap()
            .with_favicon(Some("https://cdn.example.test/echo.png"));
        let json = export_to_json(std::slice::from_ref(&station)).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["schemaVersion"], 1);
        let favorites = parsed["favorites"].as_array().unwrap();
        assert_eq!(favorites.len(), 1);
        assert_eq!(favorites[0]["id"], station.id.as_ref());
        assert_eq!(favorites[0]["name"], "Echo");
        assert_eq!(favorites[0]["streamURL"], "https://example.test/stream");
        assert_eq!(favorites[0]["genre"], "jazz");
        assert_eq!(
            favorites[0]["artworkURL"],
            "https://cdn.example.test/echo.png"
        );
        assert_eq!(favorites[0]["sortIndex"], 0);

        let report = parse_json(&json).unwrap();
        assert!(report.skipped.is_empty());
        assert_eq!(report.stations, [station]);
    }

    #[test]
    fn export_to_m3u_includes_extinf_and_url() {
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        let m3u = export_to_m3u(&[station]);
        assert!(m3u.contains("#EXTM3U"));
        assert!(m3u.contains("#EXTINF:-1,Echo"));
        assert!(m3u.contains("https://example.test/stream"));
    }

    #[test]
    fn export_to_path_writes_json_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("export.json");
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        export_to_path(&[station], &path).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("Echo"));
    }

    #[test]
    fn export_to_path_writes_m3u_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("export.m3u");
        let station = Station::new("Echo", "https://example.test/stream", "jazz").unwrap();
        export_to_path(&[station], &path).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("#EXTM3U"));
    }

    #[test]
    fn export_to_path_rejects_unsupported_extension() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("export.csv");
        let result = export_to_path(&[], &path);
        assert!(result.is_err());
    }

    // ── Import from path ─────────────────────────────────────────────────────

    #[test]
    fn import_from_path_dispatches_by_extension() {
        let dir = TempDir::new().unwrap();
        let pls_path = dir.path().join("list.pls");
        fs::write(
            &pls_path,
            "File1=http://example.test/stream\nTitle1=Path Test\n",
        )
        .unwrap();
        let stations = import_from_path(&pls_path).unwrap().stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "Path Test");
    }

    #[test]
    fn import_from_path_ignores_leading_bom() {
        let dir = TempDir::new().unwrap();
        let json_path = dir.path().join("list.json");
        fs::write(
            &json_path,
            "\u{feff}[{\"id\":\"station-a\",\"name\":\"A\",\"url\":\"http://a.test/x\",\"genre\":\"g\"}]",
        )
        .unwrap();
        assert_eq!(import_from_path(&json_path).unwrap().stations.len(), 1);

        let m3u_path = dir.path().join("list.m3u");
        fs::write(
            &m3u_path,
            "\u{feff}#EXTM3U\n#EXTINF:-1,One\nhttp://a.test/1\n",
        )
        .unwrap();
        let stations = import_from_path(&m3u_path).unwrap().stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "One");
    }

    #[test]
    fn import_from_path_rejects_unknown_extension() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("list.txt");
        fs::write(&path, "some content").unwrap();
        let result = import_from_path(&path);
        assert!(result.is_err());
    }

    #[test]
    fn import_from_path_rejects_oversized_file() {
        let dir = TempDir::new().unwrap();
        let limit = super::MAX_IMPORT_BYTES as usize;

        let mut accepted = b"#EXTM3U\nhttp://a.test/stream\n".to_vec();
        accepted.resize(limit, b'\n');
        let ok_path = dir.path().join("ok.m3u");
        fs::write(&ok_path, &accepted).unwrap();
        let stations = import_from_path(&ok_path).unwrap().stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].url, "http://a.test/stream");

        let too_big = dir.path().join("big.m3u");
        fs::write(&too_big, vec![b'a'; limit + 1]).unwrap();
        let message = import_from_path(&too_big).unwrap_err().to_string();
        assert!(message.contains("1 MiB"), "{message}");
        assert!(
            message.contains(&(super::MAX_IMPORT_BYTES + 1).to_string()),
            "{message}"
        );
    }

    #[test]
    fn import_from_path_preserves_the_first_line_on_windows_1252_fallback() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mixed.m3u");
        // A leading UTF-8 BOM does not make the legacy title bytes UTF-8.
        fs::write(
            &path,
            b"\xef\xbb\xbf#EXTINF:-1,Caf\xe9\nhttps://a.test/live\n",
        )
        .unwrap();

        let report = import_from_path(&path).unwrap();
        assert!(report.skipped.is_empty());
        assert_eq!(report.stations.len(), 1);
        assert_eq!(report.stations[0].name, "Café");
    }

    #[test]
    fn import_from_path_reads_windows_1252_playlists() {
        let dir = TempDir::new().unwrap();

        // "Café – Jazz" and "“Nova” FM" as Windows-1252: 0xE9 is é, 0x96 is
        // an en dash, 0x93/0x94 are curly quotes. Not valid UTF-8.
        let m3u = dir.path().join("cp1252.m3u");
        fs::write(
            &m3u,
            b"#EXTM3U\n#EXTINF:-1,Caf\xe9 \x96 Jazz\nhttp://a.test/one\n#EXTINF:-1,\x93Nova\x94 FM\nhttp://b.test/two\n",
        )
        .unwrap();
        let stations = import_from_path(&m3u).unwrap().stations;
        let names: Vec<_> = stations.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Café – Jazz", "“Nova” FM"]);

        let pls = dir.path().join("cp1252.pls");
        fs::write(
            &pls,
            b"[playlist]\nFile1=http://a.test/one\nTitle1=Radio \x80uro \x81\n",
        )
        .unwrap();
        let stations = import_from_path(&pls).unwrap().stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "Radio €uro \u{FFFD}");

        // Valid UTF-8 is still read as UTF-8, not re-decoded.
        let utf8 = dir.path().join("utf8.m3u8");
        fs::write(&utf8, "#EXTINF:-1,Café\nhttp://a.test/one\n").unwrap();
        assert_eq!(import_from_path(&utf8).unwrap().stations[0].name, "Café");

        // JSON must be UTF-8.
        let json = dir.path().join("cp1252.json");
        fs::write(
            &json,
            b"[{\"id\":\"x\",\"name\":\"Caf\xe9\",\"url\":\"http://a.test/\",\"genre\":\"g\"}]",
        )
        .unwrap();
        assert!(import_from_path(&json).is_err());
    }
}
