//! Pure iTunes Search API album-art lookup and bounded LRU memoization.
//!
//! Ported from ShoutKit Android's `ITunesSearch.kt` and `AlbumArtLookup.kt`.

use std::{collections::VecDeque, num::NonZeroUsize};

use serde::{Deserialize, Serialize};
use url::Url;

const ITUNES_SEARCH_BASE: &str = "https://itunes.apple.com/search";

/// Storefront used when the caller's region is not a 2-letter ASCII country code.
pub const DEFAULT_COUNTRY: &str = "US";

/// Edge length of the upscaled artwork rendition, in pixels.
pub const ARTWORK_SIZE: u32 = 600;

/// Default maximum number of cached track answers (hits + definitive misses).
pub const DEFAULT_CACHE_SIZE: usize = 128;

const THUMBNAIL_TOKEN: &str = "100x100bb";
const ARTWORK_TOKEN: &str = "600x600bb";

/// Resolved album artwork URL (upscaled to 600×600) and optional Apple Music link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumArt {
    pub artwork_url: String,
    pub track_view_url: Option<String>,
}

/// Normalized `(artist, title)` cache key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackKey {
    artist: String,
    title: String,
}

impl TrackKey {
    /// Build a key when both `artist` and `title` are non-blank.
    pub fn of(artist: Option<&str>, title: Option<&str>) -> Option<Self> {
        let artist = artist?.trim();
        let title = title?.trim();
        if artist.is_empty() || title.is_empty() {
            return None;
        }
        Some(Self {
            artist: artist.to_lowercase(),
            title: title.to_lowercase(),
        })
    }
}

/// Normalize a country/region string into a two-letter uppercase storefront code.
pub fn storefront(country: Option<&str>) -> String {
    let code = country.map_or("", str::trim);
    if code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()) {
        code.to_ascii_uppercase()
    } else {
        DEFAULT_COUNTRY.to_owned()
    }
}

/// Build the iTunes Search URL for `(artist, title)` in `country`'s storefront.
pub fn search_url(artist: &str, title: &str, country: Option<&str>) -> Option<Url> {
    let mut url = Url::parse(ITUNES_SEARCH_BASE).ok()?;
    let term = format!("{} {}", artist.trim(), title.trim());
    let country_code = storefront(country);
    url.query_pairs_mut().extend_pairs([
        ("term", term.as_str()),
        ("media", "music"),
        ("entity", "song"),
        ("limit", "1"),
        ("country", country_code.as_str()),
    ]);
    Some(url)
}

/// Rewrite a `…/100x100bb.jpg` thumbnail URL to its 600×600 rendition.
pub fn upscale(artwork_url_100: &str) -> String {
    artwork_url_100.replace(THUMBNAIL_TOKEN, ARTWORK_TOKEN)
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<SearchResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchResult {
    artwork_url100: Option<String>,
    track_view_url: Option<String>,
}

/// Parse an iTunes Search JSON response body.
///
/// Returns `Ok(None)` when the response is valid JSON with no usable artwork
/// (which callers may cache as a definitive miss), and `Err(_)` when the body
/// is malformed (which callers must **not** cache).
pub fn parse_response(bytes: &[u8]) -> Result<Option<AlbumArt>, serde_json::Error> {
    let response: SearchResponse = serde_json::from_slice(bytes)?;
    let Some(first) = response.results.into_iter().next() else {
        return Ok(None);
    };
    let Some(thumbnail) = first
        .artwork_url100
        .as_deref()
        .and_then(crate::directory::sanitize_http_url)
    else {
        return Ok(None);
    };
    let track_view_url = first
        .track_view_url
        .as_deref()
        .and_then(crate::directory::sanitize_http_url);
    Ok(Some(AlbumArt {
        artwork_url: upscale(&thumbnail),
        track_view_url,
    }))
}

/// Bounded LRU cache of `(TrackKey -> Option<AlbumArt>)` memoizing both hits
/// and definitive misses so repeated ICY re-announcements do not re-query iTunes.
#[derive(Debug, Clone)]
pub struct AlbumArtCache {
    capacity: NonZeroUsize,
    entries: VecDeque<(TrackKey, Option<AlbumArt>)>,
}

impl Default for AlbumArtCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_SIZE)
    }
}

impl AlbumArtCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN),
            entries: VecDeque::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity.get()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Look up `key`, promoting it to most-recently-used on a cache hit.
    ///
    /// Returns `Some(Some(art))` for a cached hit, `Some(None)` for a cached
    /// miss, and `None` when not present in the cache.
    pub fn get(&mut self, key: &TrackKey) -> Option<Option<AlbumArt>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        if pos + 1 == self.entries.len() {
            return Some(self.entries[pos].1.clone());
        }
        let entry = self.entries.remove(pos)?;
        let value = entry.1.clone();
        self.entries.push_back(entry);
        Some(value)
    }

    pub fn insert(&mut self, key: TrackKey, value: Option<AlbumArt>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.capacity.get() {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }

    #[must_use]
    pub fn contains(&self, key: &TrackKey) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storefront_validates_two_letter_codes() {
        assert_eq!(storefront(Some("gb")), "GB");
        assert_eq!(storefront(Some(" us ")), "US");
        assert_eq!(storefront(Some("419")), "US");
        assert_eq!(storefront(Some("")), "US");
        assert_eq!(storefront(None), "US");
    }

    #[test]
    fn builds_encoded_search_url() {
        let url = search_url("Björk", "Jóga & Friends", Some("is")).unwrap();
        assert_eq!(url.host_str(), Some("itunes.apple.com"));
        let pairs: Vec<_> = url.query_pairs().collect();
        assert!(pairs.iter().any(|(k, v)| k == "media" && v == "music"));
        assert!(pairs.iter().any(|(k, v)| k == "entity" && v == "song"));
        assert!(pairs.iter().any(|(k, v)| k == "limit" && v == "1"));
        assert!(pairs.iter().any(|(k, v)| k == "country" && v == "IS"));
    }

    #[test]
    fn parses_and_upscales_first_result() {
        let body = br#"{
            "resultCount": 1,
            "results": [{
                "artworkUrl100": "https://is1-ssl.mzstatic.com/image/thumb/100x100bb.jpg",
                "trackViewUrl": "https://music.apple.com/us/album/id123"
            }]
        }"#;
        let art = parse_response(body).unwrap().unwrap();
        assert_eq!(
            art.artwork_url,
            "https://is1-ssl.mzstatic.com/image/thumb/600x600bb.jpg"
        );
        assert_eq!(
            art.track_view_url.as_deref(),
            Some("https://music.apple.com/us/album/id123")
        );
    }

    #[test]
    fn empty_results_are_ok_none_while_bad_json_errors() {
        assert_eq!(parse_response(br#"{"results":[]}"#).unwrap(), None);
        assert!(parse_response(b"<html>502</html>").is_err());
    }

    #[test]
    fn rejects_unsafe_artwork_and_track_view_urls() {
        for bad_artwork in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.test/100x100bb.jpg",
            "https://user:pass@example.test/100x100bb.jpg",
            "https://@example.test/100x100bb.jpg",
            "https:///no-host/100x100bb.jpg",
            "https:example.test/100x100bb.jpg",
            r"https://example.test\@evil.test/100x100bb.jpg",
            "https://example.test/100x100bb with spaces.jpg",
            "--output=/tmp/pwned",
            "https://example.test/100x100bb.jpg\nEvil: 1",
        ] {
            let body = serde_json::json!({
                "resultCount": 1,
                "results": [{
                    "artworkUrl100": bad_artwork,
                    "trackViewUrl": "https://music.apple.com/us/album/id123"
                }]
            })
            .to_string();
            assert_eq!(
                parse_response(body.as_bytes()).unwrap(),
                None,
                "unsafe artworkUrl100 must be rejected: {bad_artwork:?}"
            );
        }

        let bad_track_view = br#"{
            "resultCount": 1,
            "results": [{
                "artworkUrl100": "https://is1-ssl.mzstatic.com/image/thumb/100x100bb.jpg",
                "trackViewUrl": "javascript:alert(1)"
            }]
        }"#;
        let art = parse_response(bad_track_view).unwrap().unwrap();
        assert_eq!(
            art.artwork_url,
            "https://is1-ssl.mzstatic.com/image/thumb/600x600bb.jpg"
        );
        assert_eq!(art.track_view_url, None);
    }

    #[test]
    fn lru_cache_evicts_oldest_and_memoizes_misses() {
        let mut cache = AlbumArtCache::new(2);
        let k1 = TrackKey::of(Some("Artist A"), Some("Song 1")).unwrap();
        let k2 = TrackKey::of(Some("Artist B"), Some("Song 2")).unwrap();
        let k3 = TrackKey::of(Some("Artist C"), Some("Song 3")).unwrap();

        cache.insert(k1.clone(), None);
        cache.insert(k2.clone(), None);
        assert_eq!(cache.get(&k1), Some(None)); // promotes k1
        cache.insert(k3.clone(), None); // evicts k2
        assert!(cache.contains(&k1));
        assert!(!cache.contains(&k2));
        assert!(cache.contains(&k3));

        let mut zero_cap = AlbumArtCache::new(0);
        assert_eq!(zero_cap.capacity(), 1);
        zero_cap.insert(k1.clone(), None);
        zero_cap.insert(k2.clone(), None);
        assert_eq!(zero_cap.len(), 1);
        assert!(zero_cap.contains(&k2));
        zero_cap.clear();
        assert!(zero_cap.is_empty());
    }
}
