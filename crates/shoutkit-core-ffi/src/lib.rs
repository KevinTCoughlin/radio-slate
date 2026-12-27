//! UniFFI bindings exposing `shoutkit-core` to Swift (iOS/iPadOS/macOS/watchOS/tvOS)
//! and Kotlin (Android/Wear OS/Android TV).

#![allow(
    clippy::needless_pass_by_value,
    reason = "UniFFI #[uniffi::export] requires owned String/Option<String>/Vec across the FFI ABI"
)]

use std::sync::{Mutex, MutexGuard};

use shoutkit_core::{
    artwork::{self, AlbumArt as CoreAlbumArt, AlbumArtCache as CoreAlbumArtCache, TrackKey},
    audio_levels::{
        AudioSpectrumAnalyzer as CoreSpectrumAnalyzer, AutoGain as CoreAutoGain,
        smooth_levels_in_place,
    },
    directory::{self, DirectoryStation as CoreDirectoryStation},
    metadata::{self, AudioTrackInfo as CoreAudioTrackInfo},
    playback::{EqualizerPreset as CoreEqualizerPreset, SleepTimerMs, band_levels},
};

uniffi::setup_scaffolding!();

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AudioTrackInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
}

impl From<CoreAudioTrackInfo> for AudioTrackInfo {
    fn from(value: CoreAudioTrackInfo) -> Self {
        Self {
            title: value.title,
            artist: value.artist,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumArt {
    pub artwork_url: String,
    pub track_view_url: Option<String>,
}

impl From<CoreAlbumArt> for AlbumArt {
    fn from(value: CoreAlbumArt) -> Self {
        Self {
            artwork_url: value.artwork_url,
            track_view_url: value.track_view_url,
        }
    }
}

impl From<AlbumArt> for CoreAlbumArt {
    fn from(value: AlbumArt) -> Self {
        Self {
            artwork_url: value.artwork_url,
            track_view_url: value.track_view_url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirectoryStation {
    pub station_uuid: Option<String>,
    pub name: String,
    pub url: String,
    pub genre: String,
    pub favicon: Option<String>,
    pub country_code: Option<String>,
    pub bitrate: Option<u32>,
}

impl From<CoreDirectoryStation> for DirectoryStation {
    fn from(value: CoreDirectoryStation) -> Self {
        Self {
            station_uuid: value.station_uuid,
            name: value.name,
            url: value.url,
            genre: value.genre,
            favicon: value.favicon,
            country_code: value.country_code,
            bitrate: value.bitrate,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EqualizerPreset {
    Normal,
    BassBoost,
    Vocal,
    Treble,
}

impl From<EqualizerPreset> for CoreEqualizerPreset {
    fn from(value: EqualizerPreset) -> Self {
        match value {
            EqualizerPreset::Normal => Self::Normal,
            EqualizerPreset::BassBoost => Self::BassBoost,
            EqualizerPreset::Vocal => Self::Vocal,
            EqualizerPreset::Treble => Self::Treble,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CacheLookupResult {
    NotCached,
    CachedMiss,
    CachedHit { art: AlbumArt },
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreFfiError {
    #[error("invalid JSON payload: {message}")]
    InvalidJson { message: String },
}

#[inline]
fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[inline]
fn u32_to_usize(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

#[uniffi::export]
pub fn parse_icy_track(raw_metadata: &str) -> AudioTrackInfo {
    metadata::parse_track(raw_metadata).into()
}

#[uniffi::export]
pub fn is_likely_song_title(info: AudioTrackInfo, station_name: &str) -> bool {
    let core = CoreAudioTrackInfo::new(info.title, info.artist);
    metadata::is_likely_song_title(&core, station_name)
}

#[uniffi::export]
pub fn itunes_storefront(country: Option<String>) -> String {
    artwork::storefront(country.as_deref())
}

#[uniffi::export]
pub fn itunes_search_url(artist: &str, title: &str, country: Option<String>) -> Option<String> {
    artwork::search_url(artist, title, country.as_deref()).map(Into::into)
}

#[uniffi::export]
pub fn parse_itunes_response(bytes: &[u8]) -> Result<Option<AlbumArt>, CoreFfiError> {
    artwork::parse_response(bytes)
        .map(|opt| opt.map(Into::into))
        .map_err(|err| CoreFfiError::InvalidJson {
            message: err.to_string(),
        })
}

#[uniffi::export]
pub fn is_web_page_artwork(mime_type: Option<String>, head: &[u8]) -> bool {
    artwork::is_web_page(mime_type.as_deref(), head)
}

#[uniffi::export]
pub fn radio_browser_mirrors() -> Vec<String> {
    directory::RADIO_BROWSER_MIRRORS
        .iter()
        .map(|&s| s.to_owned())
        .collect()
}

#[uniffi::export]
pub fn radio_browser_search_url(mirror_index: u32, name: &str, limit: u32) -> Option<String> {
    directory::search_url(u32_to_usize(mirror_index), name, u32_to_usize(limit)).map(Into::into)
}

#[uniffi::export]
pub fn radio_browser_by_tag_url(mirror_index: u32, tag: &str, limit: u32) -> Option<String> {
    directory::by_tag_url(u32_to_usize(mirror_index), tag, u32_to_usize(limit)).map(Into::into)
}

#[uniffi::export]
pub fn radio_browser_top_clicks_url(mirror_index: u32, limit: u32) -> Option<String> {
    directory::top_clicks_url(u32_to_usize(mirror_index), u32_to_usize(limit)).map(Into::into)
}

#[uniffi::export]
pub fn parse_radio_browser_stations(
    bytes: &[u8],
    limit: u32,
) -> Result<Vec<DirectoryStation>, CoreFfiError> {
    directory::parse_radio_browser_stations(bytes, u32_to_usize(limit))
        .map(|list| list.into_iter().map(Into::into).collect())
        .map_err(|err| CoreFfiError::InvalidJson {
            message: err.to_string(),
        })
}

#[uniffi::export]
pub fn equalizer_band_levels(
    preset: EqualizerPreset,
    band_count: u32,
    min_gain: f32,
    max_gain: f32,
) -> Vec<f32> {
    band_levels(preset.into(), u32_to_usize(band_count), min_gain, max_gain)
}

#[uniffi::export]
pub fn smooth_audio_levels(mut prev: Vec<f32>, raw: Vec<f32>) -> Vec<f32> {
    smooth_levels_in_place(&mut prev, &raw);
    prev
}

#[derive(uniffi::Object)]
pub struct AlbumArtCacheHandle {
    inner: Mutex<CoreAlbumArtCache>,
}

#[uniffi::export]
impl AlbumArtCacheHandle {
    #[uniffi::constructor]
    pub fn new(capacity: u32) -> Self {
        Self {
            inner: Mutex::new(CoreAlbumArtCache::new(u32_to_usize(capacity))),
        }
    }

    pub fn lookup(&self, artist: Option<String>, title: Option<String>) -> CacheLookupResult {
        let Some(key) = TrackKey::of(artist.as_deref(), title.as_deref()) else {
            return CacheLookupResult::NotCached;
        };
        let mut guard = lock_unpoisoned(&self.inner);
        match guard.get(&key) {
            None => CacheLookupResult::NotCached,
            Some(None) => CacheLookupResult::CachedMiss,
            Some(Some(art)) => CacheLookupResult::CachedHit { art: art.into() },
        }
    }

    pub fn insert(&self, artist: Option<String>, title: Option<String>, art: Option<AlbumArt>) {
        let Some(key) = TrackKey::of(artist.as_deref(), title.as_deref()) else {
            return;
        };
        lock_unpoisoned(&self.inner).insert(key, art.map(Into::into));
    }
}

#[derive(uniffi::Object)]
pub struct SleepTimerHandle {
    inner: Mutex<SleepTimerMs>,
}

#[uniffi::export]
impl SleepTimerHandle {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SleepTimerMs::new()),
        }
    }

    pub fn arm(&self, duration_ms: u64, now_ms: u64) {
        lock_unpoisoned(&self.inner).arm(duration_ms, now_ms);
    }

    pub fn cancel(&self) {
        lock_unpoisoned(&self.inner).cancel();
    }

    pub fn is_armed(&self) -> bool {
        lock_unpoisoned(&self.inner).is_armed()
    }

    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        lock_unpoisoned(&self.inner).remaining_ms(now_ms)
    }

    pub fn poll_expired(&self, now_ms: u64) -> bool {
        lock_unpoisoned(&self.inner).poll_expired(now_ms)
    }
}

impl Default for SleepTimerHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(uniffi::Object)]
pub struct SpectrumAnalyzerHandle {
    analyzer: Mutex<CoreSpectrumAnalyzer>,
    auto_gain: Mutex<CoreAutoGain>,
}

#[uniffi::export]
impl SpectrumAnalyzerHandle {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            analyzer: Mutex::new(CoreSpectrumAnalyzer::default()),
            auto_gain: Mutex::new(CoreAutoGain::new()),
        }
    }

    pub fn levels_for_mono(&self, samples: Vec<f32>, sample_rate: f32) -> Option<Vec<f32>> {
        let mut analyzer = lock_unpoisoned(&self.analyzer);
        analyzer
            .levels_for_mono(&samples, sample_rate)
            .map(|l| l.bands)
    }

    pub fn apply_auto_gain(&self, mut bands: Vec<f32>, now_ms: u64) -> Vec<f32> {
        let mut ag = lock_unpoisoned(&self.auto_gain);
        ag.apply_in_place(&mut bands, now_ms);
        bands
    }
}

impl Default for SpectrumAnalyzerHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_wrappers_roundtrip_core_behavior() {
        let track = parse_icy_track("StreamTitle='Radiohead - Weird Fishes';");
        assert_eq!(track.artist.as_deref(), Some("Radiohead"));
        assert_eq!(track.title.as_deref(), Some("Weird Fishes"));
        assert!(is_likely_song_title(track, "KEXP"));

        let timer = SleepTimerHandle::new();
        timer.arm(60_000, 1_000);
        assert_eq!(timer.remaining_ms(11_000), Some(50_000));
        assert!(timer.poll_expired(61_000));

        let analyzer = SpectrumAnalyzerHandle::new();
        let silence = analyzer.levels_for_mono(vec![0.0; 1024], 44_100.0).unwrap();
        assert_eq!(silence.len(), 24);
        assert!(silence.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn ffi_cache_is_thread_safe_under_concurrent_access() {
        use std::sync::Arc;

        let cache = Arc::new(AlbumArtCacheHandle::new(8));
        std::thread::scope(|scope| {
            for worker in 0..4_u32 {
                let cache = Arc::clone(&cache);
                scope.spawn(move || {
                    for item in 0..32_u32 {
                        let artist = format!("Artist {worker}");
                        let title = format!("Track {item}");
                        cache.insert(
                            Some(artist.clone()),
                            Some(title.clone()),
                            Some(AlbumArt {
                                artwork_url: format!("https://cdn.example/{worker}/{item}.jpg"),
                                track_view_url: None,
                            }),
                        );
                        let _ = cache.lookup(Some(artist), Some(title));
                    }
                });
            }
        });
        assert!(matches!(
            cache.lookup(None, Some("Missing".into())),
            CacheLookupResult::NotCached
        ));
    }

    #[test]
    fn ffi_equalizer_and_auto_gain_handle_adversarial_floats() {
        let inverted = equalizer_band_levels(EqualizerPreset::BassBoost, 5, 12.0, -12.0);
        assert_eq!(inverted.len(), 5);
        assert!(
            inverted
                .iter()
                .all(|g| g.is_finite() && (-12.0..=12.0).contains(g))
        );

        let nan_bounds = equalizer_band_levels(EqualizerPreset::Vocal, 5, f32::NAN, 12.0);
        assert_eq!(nan_bounds, vec![0.0; 5]);

        let analyzer = SpectrumAnalyzerHandle::new();
        let bad = analyzer.apply_auto_gain(vec![f32::INFINITY, f32::NAN, 0.15], 0);
        assert!(bad.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        let next = analyzer.apply_auto_gain(vec![0.15], 100);
        assert!((next[0] - 0.5).abs() < 1e-5);

        let smoothed = smooth_audio_levels(vec![f32::NAN, 0.5], vec![0.5, f32::INFINITY]);
        assert!(
            smoothed
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
            "FFI smooth_audio_levels must stay finite in 0..=1: {smoothed:?}"
        );
    }
}
