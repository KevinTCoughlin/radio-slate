use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::{
    core::{metadata::AudioTrackInfo, playback::EqualizerPreset},
    domain::Station,
};

pub const DEFAULT_STATION_URL: &str = "https://kexp.streamguys1.com/kexp160.aac";
const APP_DIR: &str = "radio-slate";
const MAX_RECENT_STATIONS: usize = 25;
const MAX_HEARD_TRACKS: usize = 100;
const POPULAR_CACHE_TTL_SECS: u64 = 6 * 60 * 60;

fn default_fetch_album_artwork() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub volume_percent: u8,
    pub default_station_url: String,
    pub tray_autoplay: bool,
    pub tray_icon: String,
    #[serde(default = "default_fetch_album_artwork")]
    pub fetch_album_artwork: bool,
    #[serde(default)]
    pub equalizer_preset: EqualizerPreset,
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

    /// Record a recognized live track in listening history, skipping duplicate
    /// consecutive announcements and keeping at most 100 entries.
    pub fn record_heard_track(&mut self, track: &AudioTrackInfo, station_name: &str) -> bool {
        let Some(title) = track
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        let entry = HeardTrack {
            title: title.to_owned(),
            artist: track
                .artist
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            station_name: station_name.trim().to_owned(),
        };
        if self.heard_tracks.first() == Some(&entry) {
            return false;
        }
        self.heard_tracks.insert(0, entry);
        self.heard_tracks.truncate(MAX_HEARD_TRACKS);
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopularCache {
    pub fetched_unix_secs: u64,
    pub stations: Vec<Station>,
}

impl PopularCache {
    pub fn is_fresh(&self, now_unix_secs: u64) -> bool {
        now_unix_secs.saturating_sub(self.fetched_unix_secs) < POPULAR_CACHE_TTL_SECS
    }
}

#[derive(Debug, Clone)]
pub struct FileStore {
    config_path: PathBuf,
    state_path: PathBuf,
    popular_cache_path: PathBuf,
}

impl FileStore {
    pub fn from_env() -> Self {
        // An empty or relative XDG path is ignored, as the spec requires.
        let config_home = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));

        let state_home = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("state"))
            })
            .unwrap_or_else(|| PathBuf::from("."));

        Self {
            config_path: config_home.join(APP_DIR).join("config.json"),
            state_path: state_home.join(APP_DIR).join("state.json"),
            popular_cache_path: state_home.join(APP_DIR).join("popular-cache.json"),
        }
    }

    #[cfg(test)]
    fn with_paths(config_path: PathBuf, state_path: PathBuf) -> Self {
        let popular_cache_path = state_path.with_file_name("popular-cache.json");
        Self {
            config_path,
            state_path,
            popular_cache_path,
        }
    }

    pub fn load_popular_cache(&self) -> Option<PopularCache> {
        let raw = fs::read_to_string(&self.popular_cache_path).ok()?;
        let mut cache: PopularCache = serde_json::from_str(&raw).ok()?;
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
        self.load_config().unwrap_or_else(|_| AppConfig::default())
    }

    pub fn load_state_or_default(&self) -> AppState {
        self.load_state().unwrap_or_default()
    }

    pub fn save_config(&self, config: &AppConfig) -> anyhow::Result<()> {
        self.write_json(&self.config_path, config)
    }

    pub fn save_state(&self, state: &AppState) -> anyhow::Result<()> {
        self.write_json(&self.state_path, state)
    }

    fn load_config(&self) -> anyhow::Result<AppConfig> {
        if !self.config_path.exists() {
            return Ok(AppConfig::default());
        }

        let raw = fs::read_to_string(&self.config_path)
            .with_context(|| format!("failed reading {}", self.config_path.display()))?;
        let parsed = serde_json::from_str::<AppConfig>(&raw)
            .with_context(|| format!("failed parsing {}", self.config_path.display()))?;
        Ok(parsed.sanitized())
    }

    fn load_state(&self) -> anyhow::Result<AppState> {
        if !self.state_path.exists() {
            return Ok(AppState::default());
        }

        let raw = fs::read_to_string(&self.state_path)
            .with_context(|| format!("failed reading {}", self.state_path.display()))?;
        serde_json::from_str::<AppState>(&raw)
            .with_context(|| format!("failed parsing {}", self.state_path.display()))
    }

    fn write_json<T: Serialize>(&self, path: &Path, payload: &T) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed creating {}", parent.display()))?;
        }
        let body = serde_json::to_string_pretty(payload)?;
        fs::write(path, body).with_context(|| format!("failed writing {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, AppState, AudioTrackInfo, EqualizerPreset, FileStore, Station};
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
}
