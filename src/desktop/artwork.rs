//! Non-blocking station favicon and live iTunes album-art loader for ShoutKit.
//!
//! Uses the OS `curl` adapter with strict byte and time caps, rejects HTML
//! maintenance/parking pages via `radio_slate::core::artwork::is_web_page`,
//! memoizes iTunes hits and misses in `AlbumArtCache`, and kills/reaps every
//! in-flight subprocess on cancel or drop.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use gpui::{Image, ImageFormat};
use radio_slate::core::{
    artwork::{AlbumArtCache, ImageKind, TrackKey, detect_image_owned, parse_response, search_url},
    metadata::AudioTrackInfo,
};

use super::http::{BoundedFetch, FetchPolicy};

const MAX_IMAGE_CACHE_ENTRIES: usize = 64;
const MAX_FAILED_URLS: usize = 256;
const MAX_CONCURRENT_ROW_FETCHES: usize = 4;

/// Detect the image format from magic bytes, rejecting HTML documents first.
/// For `.ico` containers, extracts the largest embedded PNG frame if present.
/// Takes `bytes` by value to avoid copying up to 2 MiB image payloads.
pub(crate) fn decode_image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let (kind, payload) = detect_image_owned(bytes)?;
    let format = match kind {
        ImageKind::Png => ImageFormat::Png,
        ImageKind::Jpeg => ImageFormat::Jpeg,
        ImageKind::Webp => ImageFormat::Webp,
        ImageKind::Gif => ImageFormat::Gif,
        ImageKind::Bmp => ImageFormat::Bmp,
        ImageKind::Svg => ImageFormat::Svg,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(format, payload)))
}

pub(crate) struct ArtworkPoll {
    pub(crate) redraw: bool,
    pub(crate) deck_art_changed: bool,
    pub(crate) slot_freed: bool,
    pub(crate) evicted: Vec<Arc<Image>>,
}

#[derive(Default)]
pub(crate) struct ArtworkManager {
    album_cache: AlbumArtCache,
    images: HashMap<String, Arc<Image>>,
    image_order: VecDeque<String>,
    failed_urls: HashSet<String>,
    failed_order: VecDeque<String>,
    active_album_url: Option<String>,
    active_track_view_url: Option<String>,
    pending_itunes: Option<(TrackKey, BoundedFetch)>,
    pending_deck_image: Option<(String, BoundedFetch)>,
    pending_row_images: Vec<(String, BoundedFetch)>,
}

impl ArtworkManager {
    pub(crate) fn has_pending(&self) -> bool {
        self.pending_itunes.is_some()
            || self.pending_deck_image.is_some()
            || !self.pending_row_images.is_empty()
    }

    pub(crate) fn drain_cached_images(&mut self) -> Vec<Arc<Image>> {
        self.image_order.clear();
        self.images.drain().map(|(_, image)| image).collect()
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn active_album_url(&self) -> Option<&str> {
        self.active_album_url.as_deref()
    }

    pub(crate) fn active_track_view_url(&self) -> Option<&str> {
        self.active_track_view_url.as_deref()
    }

    pub(crate) fn station_image(&self, favicon: &str) -> Option<Arc<Image>> {
        self.images.get(favicon).cloned()
    }

    /// The cover of the track playing now, once it has loaded.
    pub(crate) fn album_image(&self) -> Option<Arc<Image>> {
        self.images.get(self.active_album_url.as_ref()?).cloned()
    }

    pub(crate) fn clear_album_art(&mut self) {
        self.active_album_url = None;
        self.active_track_view_url = None;
        self.pending_itunes = None;
        self.pending_deck_image = None;
    }

    pub(crate) fn cancel_all(&mut self) {
        self.clear_album_art();
        self.pending_row_images.clear();
    }

    pub(crate) fn request_album_art(&mut self, track: &AudioTrackInfo) {
        let Some(key) = TrackKey::of(track.artist.as_deref(), track.title.as_deref()) else {
            self.clear_album_art();
            return;
        };

        if let Some(cached) = self.album_cache.get(&key) {
            self.pending_itunes = None;
            match cached {
                Some(art) => {
                    self.active_track_view_url = art.track_view_url;
                    self.set_active_album_url(art.artwork_url);
                }
                None => {
                    self.active_album_url = None;
                    self.active_track_view_url = None;
                    self.pending_deck_image = None;
                }
            }
            return;
        }

        if self
            .pending_itunes
            .as_ref()
            .is_some_and(|(pending_key, _)| pending_key == &key)
        {
            return;
        }

        self.active_album_url = None;
        self.active_track_view_url = None;
        self.pending_deck_image = None;
        let (Some(artist), Some(title)) = (track.artist.as_deref(), track.title.as_deref()) else {
            return;
        };
        let Some(url) = search_url(artist, title, None) else {
            return;
        };
        self.pending_itunes = BoundedFetch::start(url.as_str(), FetchPolicy::ITUNES_HTTPS)
            .ok()
            .map(|fetch| (key, fetch));
    }

    pub(crate) fn request_station_favicon(&mut self, url: &str) {
        if self.images.contains_key(url) {
            self.touch_image(url);
            return;
        }
        if self.failed_urls.contains(url)
            || self.pending_row_images.len() >= MAX_CONCURRENT_ROW_FETCHES
            || self.is_url_in_flight(url)
        {
            return;
        }
        if let Ok(fetch) = BoundedFetch::start(url, FetchPolicy::IMAGE) {
            self.pending_row_images.push((url.to_owned(), fetch));
        }
    }

    pub(crate) fn poll(&mut self) -> ArtworkPoll {
        let mut redraw = false;
        let mut deck_art_changed = false;
        let mut slot_freed = false;
        let mut evicted = Vec::new();

        if let Some((key, mut fetch)) = self.pending_itunes.take() {
            match fetch.poll() {
                Ok(None) => self.pending_itunes = Some((key, fetch)),
                Ok(Some(bytes)) => match parse_response(&bytes) {
                    Ok(art) => {
                        let url = art.as_ref().map(|a| a.artwork_url.clone());
                        let track_url = art.as_ref().and_then(|a| a.track_view_url.clone());
                        self.album_cache.insert(key, art);
                        if let Some(url) = url {
                            self.active_track_view_url = track_url;
                            self.set_active_album_url(url);
                            redraw = true;
                            deck_art_changed = true;
                        }
                    }
                    Err(_) => {
                        // Parse error: do not cache as a definitive miss.
                    }
                },
                Err(_) => {
                    // Transport error: do not cache as a definitive miss.
                }
            }
        }

        if let Some((url, mut fetch)) = self.pending_deck_image.take() {
            match fetch.poll() {
                Ok(None) => self.pending_deck_image = Some((url, fetch)),
                Ok(Some(bytes)) => {
                    if let Some(image) = decode_image(bytes) {
                        if let Some(old) = self.insert_image(url, image) {
                            evicted.push(old);
                        }
                        redraw = true;
                        deck_art_changed = true;
                    } else {
                        self.record_failed_url(url);
                    }
                }
                Err(_) => {
                    self.record_failed_url(url);
                }
            }
        }

        let mut remaining = Vec::with_capacity(self.pending_row_images.len());
        for (url, mut fetch) in std::mem::take(&mut self.pending_row_images) {
            match fetch.poll() {
                Ok(None) => remaining.push((url, fetch)),
                Ok(Some(bytes)) => {
                    slot_freed = true;
                    if let Some(image) = decode_image(bytes) {
                        if let Some(old) = self.insert_image(url, image) {
                            evicted.push(old);
                        }
                        redraw = true;
                    } else {
                        self.record_failed_url(url);
                    }
                }
                Err(_) => {
                    slot_freed = true;
                    self.record_failed_url(url);
                }
            }
        }
        self.pending_row_images = remaining;

        ArtworkPoll {
            redraw,
            deck_art_changed,
            slot_freed,
            evicted,
        }
    }

    fn is_url_in_flight(&self, url: &str) -> bool {
        self.pending_deck_image
            .as_ref()
            .is_some_and(|(pending, _)| pending == url)
            || self.pending_row_images.iter().any(|(u, _)| u == url)
    }

    fn record_failed_url(&mut self, url: String) {
        if self.failed_urls.contains(&url) {
            return;
        }
        if self.failed_order.len() >= MAX_FAILED_URLS
            && let Some(oldest) = self.failed_order.pop_front()
        {
            self.failed_urls.remove(&oldest);
        }
        self.failed_order.push_back(url.clone());
        self.failed_urls.insert(url);
    }

    fn touch_image(&mut self, url: &str) {
        if self.image_order.back().is_some_and(|back| back == url) {
            return;
        }
        if let Some(pos) = self.image_order.iter().position(|k| k == url)
            && let Some(key) = self.image_order.remove(pos)
        {
            self.image_order.push_back(key);
        }
    }

    fn set_active_album_url(&mut self, url: String) {
        self.active_album_url = Some(url.clone());
        if self.images.contains_key(&url) {
            self.touch_image(&url);
            self.pending_deck_image = None;
            return;
        }
        if self.is_url_in_flight(&url) {
            return;
        }
        self.pending_deck_image = BoundedFetch::start(&url, FetchPolicy::IMAGE)
            .ok()
            .map(|fetch| (url, fetch));
    }

    fn insert_image(&mut self, url: String, image: Arc<Image>) -> Option<Arc<Image>> {
        self.failed_urls.remove(&url);
        let mut evicted_image = None;
        if self.images.contains_key(&url) {
            self.touch_image(&url);
            return self.images.insert(url, image);
        }
        if self.image_order.len() >= MAX_IMAGE_CACHE_ENTRIES
            && let Some(evicted_key) = self.image_order.pop_front()
        {
            evicted_image = self.images.remove(&evicted_key);
        }
        self.image_order.push_back(url.clone());
        self.images.insert(url, image);
        evicted_image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_image_detects_formats_and_rejects_html() {
        assert!(decode_image(b"<!DOCTYPE html><html>hi</html>".to_vec()).is_none());
        assert!(decode_image(b"random garbage".to_vec()).is_none());

        let png = decode_image(b"\x89PNG\r\n\x1a\nrest".to_vec()).unwrap();
        assert_eq!(png.format(), ImageFormat::Png);

        let jpeg = decode_image(b"\xFF\xD8\xFF\xE0rest".to_vec()).unwrap();
        assert_eq!(jpeg.format(), ImageFormat::Jpeg);

        let webp = decode_image(b"RIFF\x00\x00\x00\x00WEBPdata".to_vec()).unwrap();
        assert_eq!(webp.format(), ImageFormat::Webp);

        let svg = decode_image(b"<svg viewBox=\"0 0 10 10\"></svg>".to_vec()).unwrap();
        assert_eq!(svg.format(), ImageFormat::Svg);

        let png_payload = b"\x89PNG\r\n\x1a\npayload";
        let mut ico = vec![0, 0, 1, 0, 1, 0]; // ICONDIR: 1 entry
        ico.extend_from_slice(&[32, 32, 0, 0, 1, 0, 32, 0]); // width, height, palette, res, planes, bpp
        ico.extend_from_slice(&(png_payload.len() as u32).to_le_bytes()); // size
        ico.extend_from_slice(&(22u32).to_le_bytes()); // offset = 6 + 16
        ico.extend_from_slice(png_payload);
        let decoded_ico = decode_image(ico).unwrap();
        assert_eq!(decoded_ico.format(), ImageFormat::Png);
        assert_eq!(decoded_ico.bytes(), png_payload);
    }

    #[test]
    fn request_album_art_refreshes_and_clears_across_tracks() {
        use shoutkit_core::artwork::AlbumArt;

        let mut mgr = ArtworkManager::default();
        let favicon = "https://station.example/icon.png";
        let fav_img = decode_image(b"\x89PNG\r\n\x1a\nfav".to_vec()).unwrap();
        let img1 = decode_image(b"\x89PNG\r\n\x1a\ntrack1".to_vec()).unwrap();
        let img2 = decode_image(b"\x89PNG\r\n\x1a\ntrack2".to_vec()).unwrap();
        let url1 = "https://is1-ssl.mzstatic.com/art1.jpg".to_owned();
        let url2 = "https://is1-ssl.mzstatic.com/art2.jpg".to_owned();

        mgr.insert_image(favicon.to_owned(), Arc::clone(&fav_img));
        mgr.insert_image(url1.clone(), Arc::clone(&img1));
        mgr.insert_image(url2.clone(), Arc::clone(&img2));

        let t1 = AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()));
        let t2 = AudioTrackInfo::new(Some("Time (You and I)".into()), Some("Khruangbin".into()));
        let t3 = AudioTrackInfo::new(Some("Unknown Track".into()), Some("Station".into()));

        mgr.album_cache.insert(
            TrackKey::of(t1.artist.as_deref(), t1.title.as_deref()).unwrap(),
            Some(AlbumArt {
                artwork_url: url1.clone(),
                track_view_url: Some("https://music.apple.com/us/album/id1".into()),
            }),
        );
        mgr.album_cache.insert(
            TrackKey::of(t2.artist.as_deref(), t2.title.as_deref()).unwrap(),
            Some(AlbumArt {
                artwork_url: url2,
                track_view_url: None,
            }),
        );
        mgr.album_cache.insert(
            TrackKey::of(t3.artist.as_deref(), t3.title.as_deref()).unwrap(),
            None,
        );

        mgr.request_album_art(&t1);
        assert_eq!(mgr.album_image().unwrap().bytes(), img1.bytes());
        assert_eq!(
            mgr.active_track_view_url(),
            Some("https://music.apple.com/us/album/id1")
        );

        mgr.request_album_art(&t2);
        assert_eq!(mgr.album_image().unwrap().bytes(), img2.bytes());
        assert_eq!(mgr.active_track_view_url(), None);

        mgr.request_album_art(&t3);
        assert!(mgr.album_image().is_none());
        assert_eq!(mgr.active_track_view_url(), None);
        assert_eq!(mgr.station_image(favicon).unwrap().bytes(), fav_img.bytes());

        mgr.request_album_art(&t1);
        assert_eq!(
            mgr.active_track_view_url(),
            Some("https://music.apple.com/us/album/id1")
        );
        mgr.clear_album_art();
        assert_eq!(mgr.active_track_view_url(), None);
    }
}
