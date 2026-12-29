use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::{
    core::{metadata::AudioTrackInfo, playback::EqualizerPreset},
    domain::{Station, station::validate_stream_url},
    infrastructure::{
        recover_lock,
        storage::{APP_DIR, atomic_write, config_root, move_aside, state_root},
    },
};

pub const DEFAULT_STATION_URL: &str = "https://kexp.streamguys1.com/kexp160.aac";
const MAX_RECENT_STATIONS: usize = 25;
const MAX_HEARD_TRACKS: usize = 100;
const POPULAR_CACHE_TTL_SECS: u64 = 6 * 60 * 60;

fn default_fetch_album_artwork() -> bool {
    true
}

fn default_window_glass() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Keep the standard window controls until someone asks for a bare window.
fn default_hide_titlebar() -> bool {
    false
}

/// Preferred color appearance for the desktop UI.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// The user's settings. A key missing from the file has its default value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub volume_percent: u8,
    pub default_station_url: String,
    pub tray_autoplay: bool,
    pub tray_icon: String,
    pub fetch_album_artwork: bool,
    pub equalizer_preset: EqualizerPreset,
    pub window_glass: bool,
    pub hide_titlebar: bool,
    pub appearance: AppearanceMode,
    pub include_prereleases: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            volume_percent: 70,
            default_station_url: DEFAULT_STATION_URL.to_string(),
            tray_autoplay: false,
            tray_icon: "audio-x-generic".to_string(),
            fetch_album_artwork: default_fetch_album_artwork(),
            equalizer_preset: EqualizerPreset::default(),
            window_glass: default_window_glass(),
            hide_titlebar: default_hide_titlebar(),
            appearance: AppearanceMode::default(),
            include_prereleases: false,
        }
    }
}

impl AppConfig {
    fn sanitized(mut self) -> Self {
        self.volume_percent = self.volume_percent.min(100);
        if self.default_station_url.trim().is_empty() {
            self.default_station_url = DEFAULT_STATION_URL.to_string();
        }
        if self.tray_icon.trim().is_empty() {
            self.tray_icon = "audio-x-generic".to_string();
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeardTrack {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    pub station_name: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    pub last_station_url: Option<String>,
    #[serde(default)]
    pub recent_stations: Vec<Station>,
    #[serde(default)]
    pub heard_tracks: Vec<HeardTrack>,
}

impl AppState {
    /// Record `station` as the most recently played station, deduplicating by
    /// URL and keeping at most 25 entries.
    pub fn record_recent_station(&mut self, station: Station) {
        self.last_station_url = Some(station.url.clone());
        self.recent_stations.retain(|s| s.url != station.url);
        self.recent_stations.insert(0, station);
        self.recent_stations.truncate(MAX_RECENT_STATIONS);
    }

    /// Record a recognized live track in listening history, skipping recent
    /// duplicate announcements (within the last 3 entries) and keeping at most
    /// 100 entries.
    pub fn record_heard_track(&mut self, track: &AudioTrackInfo, station_name: &str) -> bool {
        let Some(title) = track
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        let artist = track
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let station_name = station_name.trim();
        if self.heard_tracks.iter().take(3).any(|recent| {
            recent.title == title
                && recent.artist.as_deref() == artist
                && recent.station_name == station_name
        }) {
            return false;
        }
        let entry = HeardTrack {
            title: title.to_owned(),
            artist: artist.map(str::to_owned),
            station_name: station_name.to_owned(),
        };
        self.heard_tracks.insert(0, entry);
        self.heard_tracks.truncate(MAX_HEARD_TRACKS);
        true
    }

    fn sanitized(mut self) -> Self {
        self.last_station_url = self.last_station_url.and_then(|url| {
            let trimmed = url.trim();
            validate_stream_url(trimmed)
                .is_ok()
                .then(|| trimmed.to_owned())
        });

        let mut seen_urls = HashSet::new();
        let mut recent = Vec::with_capacity(self.recent_stations.len().min(MAX_RECENT_STATIONS));
        for mut station in self.recent_stations {
            station.normalize();
            if station.validate().is_ok() && !seen_urls.contains(&station.url) {
                seen_urls.insert(station.url.clone());
                recent.push(station);
                if recent.len() >= MAX_RECENT_STATIONS {
                    break;
                }
            }
        }
        self.recent_stations = recent;

        let mut heard = Vec::with_capacity(self.heard_tracks.len().min(MAX_HEARD_TRACKS));
        for entry in self.heard_tracks {
            let title = entry.title.trim();
            if title.is_empty() {
                continue;
            }
            heard.push(HeardTrack {
                title: title.to_owned(),
                artist: entry
                    .artist
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                station_name: entry.station_name.trim().to_owned(),
            });
            if heard.len() >= MAX_HEARD_TRACKS {
                break;
            }
        }
        self.heard_tracks = heard;

        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopularCache {
    pub fetched_unix_secs: u64,
    pub stations: Vec<Station>,
}

impl PopularCache {
    pub fn is_fresh(&self, now_unix_secs: u64) -> bool {
        now_unix_secs
            .checked_sub(self.fetched_unix_secs)
            .is_some_and(|age| age < POPULAR_CACHE_TTL_SECS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
}

fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    let meta = fs::metadata(path).ok()?;
    Some(FileFingerprint {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

#[derive(Debug, Clone)]
pub struct FileStore {
    config_path: PathBuf,
    state_path: PathBuf,
    popular_cache_path: PathBuf,
    last_clean_config: Arc<Mutex<Option<FileFingerprint>>>,
}

impl FileStore {
    pub fn from_env() -> Self {
        let config_dir = config_root().unwrap_or_else(|_| PathBuf::from("."));
        let state_dir = state_root().unwrap_or_else(|_| PathBuf::from("."));

        Self {
            config_path: config_dir.join(APP_DIR).join("config.json"),
            state_path: state_dir.join(APP_DIR).join("state.json"),
            popular_cache_path: state_dir.join(APP_DIR).join("popular-cache.json"),
            last_clean_config: Arc::new(Mutex::new(None)),
        }
    }

    pub fn config_dir(&self) -> Option<&Path> {
        self.config_path.parent()
    }

    #[cfg(test)]
    fn with_paths(config_path: PathBuf, state_path: PathBuf) -> Self {
        let popular_cache_path = state_path.with_file_name("popular-cache.json");
        Self {
            config_path,
            state_path,
            popular_cache_path,
            last_clean_config: Arc::new(Mutex::new(None)),
        }
    }

    pub fn load_popular_cache(&self) -> Option<PopularCache> {
        let raw = fs::read_to_string(&self.popular_cache_path).ok()?;
        let mut cache: PopularCache = serde_json::from_str(strip_bom(&raw)).ok()?;
        for station in &mut cache.stations {
            station.normalize();
        }
        cache.stations.retain(|s| s.validate().is_ok());
        (!cache.stations.is_empty()).then_some(cache)
    }

    pub fn save_popular_cache(&self, cache: &PopularCache) -> anyhow::Result<()> {
        self.write_json(&self.popular_cache_path, cache)
    }

    pub fn load_config_or_default(&self) -> AppConfig {
        self.load_config().unwrap_or_default()
    }

    /// The settings, or the defaults and the reason the file could not be used.
    /// Callers show the reason, so settings never reset without a word.
    pub fn load_config_with_warning(&self) -> (AppConfig, Option<String>) {
        match self.load_config() {
            Ok(config) => (config, None),
            Err(error) => (AppConfig::default(), Some(format!("{error:#}"))),
        }
    }

    pub fn load_state_or_default(&self) -> AppState {
        self.load_state().unwrap_or_default()
    }

    /// Save the settings. A file that could not be loaded, such as one with a
    /// typo from a hand edit, is first renamed to `config.json.bak` (or a
    /// timestamped `.bak`), so it is never overwritten.
    pub fn save_config(&self, config: &AppConfig) -> anyhow::Result<()> {
        let current_fp = file_fingerprint(&self.config_path);
        let unchanged_clean =
            current_fp.is_some() && *recover_lock(&self.last_clean_config) == current_fp;
        if current_fp.is_some()
            && !unchanged_clean
            && let Err(error) = self.load_config()
        {
            let backup = move_aside(&self.config_path).with_context(|| {
                format!(
                    "failed backing up unreadable {}",
                    self.config_path.display()
                )
            })?;
            tracing::warn!(
                error = format!("{error:#}"),
                backup = %backup.display(),
                "kept a copy of settings that could not be read"
            );
        }
        self.write_json(&self.config_path, config)?;
        *recover_lock(&self.last_clean_config) = file_fingerprint(&self.config_path);
        Ok(())
    }

    pub fn save_state(&self, state: &AppState) -> anyhow::Result<()> {
        self.write_json(&self.state_path, state)
    }

    fn load_config(&self) -> anyhow::Result<AppConfig> {
        let raw = match fs::read_to_string(&self.config_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                *recover_lock(&self.last_clean_config) = None;
                return Ok(AppConfig::default());
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed reading {}", self.config_path.display()));
            }
        };
        let parsed = serde_json::from_str::<AppConfig>(strip_bom(&raw))
            .with_context(|| format!("failed parsing {}", self.config_path.display()))?;
        *recover_lock(&self.last_clean_config) = file_fingerprint(&self.config_path);
        Ok(parsed.sanitized())
    }

    fn load_state(&self) -> anyhow::Result<AppState> {
        let raw = match fs::read_to_string(&self.state_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(AppState::default());
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed reading {}", self.state_path.display()));
            }
        };
        let parsed = serde_json::from_str::<AppState>(strip_bom(&raw))
            .with_context(|| format!("failed parsing {}", self.state_path.display()))?;
        Ok(parsed.sanitized())
    }

    fn write_json<T: Serialize>(&self, path: &Path, payload: &T) -> anyhow::Result<()> {
        let body = serde_json::to_string_pretty(payload)?;
        atomic_write(path, body.as_bytes())
            .with_context(|| format!("failed writing {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppConfig, AppState, AppearanceMode, AudioTrackInfo, EqualizerPreset, FileStore, Station,
    };
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn unique_path(suffix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("radio-slate-tests-{suffix}-{nanos}"))
    }

    #[test]
    fn config_store_round_trips_config_and_state() {
        let root = unique_path("roundtrip");
        let store = FileStore::with_paths(root.join("config.json"), root.join("state.json"));

        let config = AppConfig {
            volume_percent: 42,
            default_station_url: "https://example.test/live".to_string(),
            tray_autoplay: true,
            tray_icon: "media-playback-start".to_string(),
            fetch_album_artwork: false,
            equalizer_preset: EqualizerPreset::BassBoost,
            window_glass: true,
            hide_titlebar: false,
            appearance: AppearanceMode::Dark,
            include_prereleases: true,
        };
        let mut state = AppState {
            last_station_url: Some("https://example.test/last".to_string()),
            ..AppState::default()
        };
        let station = Station::new(
            "KEXP",
            "https://kexp.streamguys1.com/kexp160.aac",
            "eclectic",
        )
        .unwrap();
        state.record_recent_station(station.clone());
        state.record_recent_station(station);
        assert_eq!(state.recent_stations.len(), 1);
        let track = AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()));
        assert!(state.record_heard_track(&track, "KEXP"));
        assert!(!state.record_heard_track(&track, "KEXP"));
        assert_eq!(state.heard_tracks.len(), 1);

        store.save_config(&config).unwrap();
        store.save_state(&state).unwrap();

        assert_eq!(store.load_config().unwrap(), config);
        assert_eq!(store.load_state().unwrap(), state);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn config_store_uses_defaults_when_files_are_missing() {
        let root = unique_path("defaults");
        let store = FileStore::with_paths(root.join("config.json"), root.join("state.json"));

        let config = store.load_config_or_default();
        let state = store.load_state_or_default();

        assert_eq!(config, AppConfig::default());
        assert_eq!(state, AppState::default());
    }

    #[test]
    fn partial_config_keeps_its_values_and_defaults_the_rest() {
        let root = unique_path("partial");
        fs::create_dir_all(&root).unwrap();
        let store = FileStore::with_paths(root.join("config.json"), root.join("state.json"));
        fs::write(
            root.join("config.json"),
            "\u{feff}{\"appearance\":\"dark\"}",
        )
        .unwrap();

        let (config, warning) = store.load_config_with_warning();

        assert_eq!(warning, None);
        assert_eq!(
            config,
            AppConfig {
                appearance: AppearanceMode::Dark,
                ..AppConfig::default()
            }
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn saving_over_an_unreadable_config_backs_it_up() {
        let root = unique_path("unreadable");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("config.json");
        let backup = root.join("config.json.bak");
        let store = FileStore::with_paths(path.clone(), root.join("state.json"));
        let typo = r#"{"volume_percent":42,"appearance":"drak"}"#;
        fs::write(&path, typo).unwrap();

        let (config, warning) = store.load_config_with_warning();
        assert_eq!(config, AppConfig::default());
        assert!(warning.unwrap().contains("drak"));
        // Loading leaves the file where the user can fix it.
        assert_eq!(fs::read_to_string(&path).unwrap(), typo);
        assert!(!backup.exists());

        store.save_config(&config).unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), typo);
        assert_eq!(store.load_config().unwrap(), config);

        // A second bad file does not replace the first backup.
        fs::write(&path, "{").unwrap();
        store.save_config(&config).unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), typo);
        let backups = fs::read_dir(&root)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".bak")
            })
            .count();
        assert_eq!(backups, 2);

        // Saving over a good file makes no backup.
        store.save_config(&config).unwrap();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_config_defaults_appearance_and_prereleases() {
        let legacy_json = r#"{
            "volume_percent": 55,
            "default_station_url": "https://example.test/radio",
            "tray_autoplay": false,
            "tray_icon": "audio-x-generic"
        }"#;
        let parsed: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.volume_percent, 55);
        assert_eq!(parsed.appearance, AppearanceMode::System);
        assert!(!parsed.include_prereleases);
    }

    #[test]
    fn appearance_mode_round_trips_lowercase_serde() {
        for (mode, expected_json, expected_label) in [
            (AppearanceMode::System, "\"system\"", "System"),
            (AppearanceMode::Light, "\"light\"", "Light"),
            (AppearanceMode::Dark, "\"dark\"", "Dark"),
        ] {
            assert!(AppearanceMode::ALL.contains(&mode));
            assert_eq!(mode.label(), expected_label);
            let encoded = serde_json::to_string(&mode).unwrap();
            assert_eq!(encoded, expected_json);
            let decoded: AppearanceMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, mode);
        }
    }

    #[test]
    fn load_state_sanitizes_recent_stations_and_caps_history() {
        let root = unique_path("sanitize-state");
        fs::create_dir_all(&root).unwrap();
        let state_path = root.join("state.json");
        let store = FileStore::with_paths(root.join("config.json"), state_path.clone());

        let mut recent = vec![
            serde_json::json!({
                "id": "station-valid",
                "name": " KEXP ",
                "url": " https://kexp.streamguys1.com/kexp160.aac ",
                "genre": " eclectic ",
                "favicon": "https://user:secret@kexp.org/logo.png"
            }),
            serde_json::json!({
                "id": "station-valid-dup",
                "name": "KEXP Duplicate",
                "url": "https://kexp.streamguys1.com/kexp160.aac",
                "genre": "eclectic"
            }),
            serde_json::json!({
                "id": "station-file",
                "name": "Local File",
                "url": "file:///etc/passwd",
                "genre": "bad"
            }),
            serde_json::json!({
                "id": "station-flag",
                "name": "Flag Injection",
                "url": "--script=/tmp/evil.lua",
                "genre": "bad"
            }),
            serde_json::json!({
                "id": "station-ctrl",
                "name": "Bad\nName",
                "url": "https://example.test/ctrl",
                "genre": "bad"
            }),
        ];
        for i in 0..30 {
            recent.push(serde_json::json!({
                "id": format!("station-extra-{i}"),
                "name": format!("Extra {i}"),
                "url": format!("https://extra{i}.example.test/live"),
                "genre": "jazz",
                "favicon": format!("https://extra{i}.example.test/icon.png")
            }));
        }

        let mut heard = vec![
            serde_json::json!({
                "title": "   ",
                "artist": "Nobody",
                "station_name": "KEXP"
            }),
            serde_json::json!({
                "title": " Weird Fishes ",
                "artist": " Radiohead ",
                "station_name": " KEXP "
            }),
        ];
        for i in 0..105 {
            heard.push(serde_json::json!({
                "title": format!("Song {i}"),
                "artist": null,
                "station_name": "KEXP"
            }));
        }

        let payload = serde_json::json!({
            "last_station_url": "file:///etc/passwd",
            "recent_stations": recent,
            "heard_tracks": heard
        });
        fs::write(&state_path, serde_json::to_string_pretty(&payload).unwrap()).unwrap();

        let loaded = store.load_state().unwrap();
        assert_eq!(loaded.last_station_url, None);
        assert_eq!(loaded.recent_stations.len(), super::MAX_RECENT_STATIONS);
        assert_eq!(loaded.recent_stations[0].name, "KEXP");
        assert_eq!(
            loaded.recent_stations[0].url,
            "https://kexp.streamguys1.com/kexp160.aac"
        );
        assert_eq!(loaded.recent_stations[0].genre, "eclectic");
        assert_eq!(loaded.recent_stations[0].favicon, None);
        assert!(loaded.recent_stations.iter().all(|s| s.validate().is_ok()));
        assert!(
            loaded
                .recent_stations
                .iter()
                .all(|s| s.name != "KEXP Duplicate")
        );
        assert_eq!(loaded.heard_tracks.len(), super::MAX_HEARD_TRACKS);
        assert_eq!(loaded.heard_tracks[0].title, "Weird Fishes");
        assert_eq!(loaded.heard_tracks[0].artist.as_deref(), Some("Radiohead"));
        assert_eq!(loaded.heard_tracks[0].station_name, "KEXP");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn popular_cache_rejects_expired_and_future_timestamps() {
        let cache = super::PopularCache {
            fetched_unix_secs: 10_000,
            stations: Vec::new(),
        };
        assert!(cache.is_fresh(10_000));
        assert!(cache.is_fresh(10_000 + super::POPULAR_CACHE_TTL_SECS - 1));
        assert!(!cache.is_fresh(10_000 + super::POPULAR_CACHE_TTL_SECS));
        assert!(!cache.is_fresh(9_999));

        let future = super::PopularCache {
            fetched_unix_secs: u64::MAX,
            stations: Vec::new(),
        };
        assert!(!future.is_fresh(10_000));
    }
}
