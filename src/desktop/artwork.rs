//! Non-blocking station favicon and live iTunes album-art loader for ShoutKit.
//!
//! Uses the OS `curl` adapter with strict byte and time caps, rejects HTML
//! maintenance/parking pages via `radio_slate::core::artwork::is_web_page`,
//! memoizes iTunes hits and misses in `AlbumArtCache`, and kills/reaps every
//! in-flight subprocess on cancel or drop.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Read,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

use anyhow::{Result, ensure};
use gpui::{Image, ImageFormat};
use radio_slate::{
    core::{
        artwork::{AlbumArtCache, TrackKey, is_web_page, parse_response, search_url},
        metadata::AudioTrackInfo,
    },
    infrastructure::process::curl_command,
};

const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ITUNES_BYTES: usize = 256 * 1024;
const MAX_IMAGE_CACHE_ENTRIES: usize = 64;
const MAX_ATTEMPTED_URLS: usize = 512;
const MAX_CONCURRENT_ROW_FETCHES: usize = 4;

struct Fetch {
    child: Child,
    output: Receiver<Result<Vec<u8>>>,
    bytes: Option<Vec<u8>>,
}

impl Fetch {
    fn image(url: &str) -> Result<Self> {
        let mut command = curl_command()?;
        command
            .args([
                "--disable",
                "--silent",
                "--fail",
                "--location",
                "--max-redirs",
                "5",
                "--globoff",
                "--proto",
                "=https,http",
                "--max-time",
                "8",
                "--max-filesize",
            ])
            .arg(MAX_IMAGE_BYTES.to_string())
            .args([
                "--user-agent",
                concat!("ShoutKitDesktop/", env!("CARGO_PKG_VERSION")),
            ])
            .arg(url);
        Self::spawn(command, MAX_IMAGE_BYTES)
    }

    fn itunes(url: &str) -> Result<Self> {
        let mut command = curl_command()?;
        command
            .args([
                "--disable",
                "--silent",
                "--fail",
                "--globoff",
                "--proto",
                "=https",
                "--max-time",
                "8",
                "--max-filesize",
            ])
            .arg(MAX_ITUNES_BYTES.to_string())
            .args([
                "--user-agent",
                concat!("ShoutKitDesktop/", env!("CARGO_PKG_VERSION")),
            ])
            .arg(url);
        Self::spawn(command, MAX_ITUNES_BYTES)
    }

    fn spawn(mut command: Command, max_bytes: usize) -> Result<Self> {
        let (stdout, writer) = std::io::pipe()?;
        let output = read_bounded(stdout, max_bytes)?;
        let child = command
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            output,
            bytes: None,
        })
    }

    fn poll(&mut self) -> Result<Option<Vec<u8>>> {
        if self.bytes.is_none() {
            match self.output.try_recv() {
                Ok(result) => self.bytes = Some(result?),
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => anyhow::bail!("artwork reader stopped"),
            }
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        ensure!(status.success(), "artwork request failed");
        Ok(self.bytes.take())
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_bounded(
    stdout: impl Read + Send + 'static,
    max_bytes: usize,
) -> std::io::Result<Receiver<Result<Vec<u8>>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("artwork-curl-output".into())
        .spawn(move || {
            let result = (|| {
                let mut bytes = Vec::new();
                stdout
                    .take((max_bytes + 1) as u64)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= max_bytes, "artwork response too large");
                Ok(bytes)
            })();
            let _ = tx.send(result);
        })?;
    Ok(rx)
}

/// Detect the image format from magic bytes, rejecting HTML documents first.
/// For `.ico` containers, extracts the largest embedded PNG frame if present.
pub(crate) fn decode_image(bytes: Vec<u8>) -> Option<Arc<Image>> {
    if bytes.is_empty() || is_web_page(None, &bytes) {
        return None;
    }
    if let Some(format) = sniff_image_format(&bytes) {
        return Some(Arc::new(Image::from_bytes(format, bytes)));
    }
    if let Some(png) = extract_ico_png(&bytes) {
        return Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }
    None
}

/// Extract the largest embedded PNG frame from a Windows `.ico` container.
fn extract_ico_png(bytes: &[u8]) -> Option<Vec<u8>> {
    // ICONDIR header: reserved (2B = 0), type (2B = 1 for ICO), count (2B).
    if bytes.len() < 6 || bytes[0..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    let mut best: Option<&[u8]> = None;
    for i in 0..count {
        let entry = 6usize.checked_add(i.checked_mul(16)?)?;
        let end = entry.checked_add(16)?;
        if end > bytes.len() {
            break;
        }
        let size = usize::try_from(u32::from_le_bytes([
            bytes[entry + 8],
            bytes[entry + 9],
            bytes[entry + 10],
            bytes[entry + 11],
        ]))
        .ok()?;
        let offset = usize::try_from(u32::from_le_bytes([
            bytes[entry + 12],
            bytes[entry + 13],
            bytes[entry + 14],
            bytes[entry + 15],
        ]))
        .ok()?;
        let data_end = offset.checked_add(size)?;
        let Some(slice) = bytes.get(offset..data_end) else {
            continue;
        };
        if slice.starts_with(b"\x89PNG\r\n\x1a\n")
            && best.is_none_or(|prev| slice.len() > prev.len())
        {
            best = Some(slice);
        }
    }
    best.map(<[u8]>::to_vec)
}

fn sniff_image_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormat::Bmp);
    }
    let head = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let prefix = std::str::from_utf8(&head[..head.len().min(256)])
        .ok()?
        .trim_start()
        .to_ascii_lowercase();
    if prefix.starts_with("<svg") || (prefix.starts_with("<?xml") && prefix.contains("<svg")) {
        return Some(ImageFormat::Svg);
    }
    None
}

#[derive(Default)]
pub(crate) struct ArtworkManager {
    album_cache: AlbumArtCache,
    images: HashMap<String, Arc<Image>>,
    image_order: VecDeque<String>,
    attempted_urls: HashSet<String>,
    active_album_url: Option<String>,
    pending_itunes: Option<(TrackKey, Fetch)>,
    pending_deck_image: Option<(String, Fetch)>,
    pending_row_images: Vec<(String, Fetch)>,
}

impl ArtworkManager {
    pub(crate) fn station_image(&self, favicon: &str) -> Option<Arc<Image>> {
        self.images.get(favicon).cloned()
    }

    pub(crate) fn deck_image(&self, station_favicon: Option<&str>) -> Option<Arc<Image>> {
        if let Some(url) = &self.active_album_url
            && let Some(img) = self.images.get(url)
        {
            return Some(Arc::clone(img));
        }
        station_favicon.and_then(|url| self.images.get(url).cloned())
    }

    pub(crate) fn clear_album_art(&mut self) {
        self.active_album_url = None;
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
                Some(art) => self.set_active_album_url(art.artwork_url),
                None => {
                    self.active_album_url = None;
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
        self.pending_deck_image = None;
        let (Some(artist), Some(title)) = (track.artist.as_deref(), track.title.as_deref()) else {
            return;
        };
        let Some(url) = search_url(artist, title, None) else {
            return;
        };
        self.pending_itunes = Fetch::itunes(url.as_str()).ok().map(|fetch| (key, fetch));
    }

    pub(crate) fn request_station_favicon(&mut self, url: &str) {
        if self.images.contains_key(url)
            || self.attempted_urls.contains(url)
            || self.pending_row_images.len() >= MAX_CONCURRENT_ROW_FETCHES
            || self.pending_row_images.iter().any(|(u, _)| u == url)
        {
            return;
        }
        if self.attempted_urls.len() >= MAX_ATTEMPTED_URLS {
            self.attempted_urls.clear();
        }
        self.attempted_urls.insert(url.to_owned());
        if let Ok(fetch) = Fetch::image(url) {
            self.pending_row_images.push((url.to_owned(), fetch));
        }
    }

    pub(crate) fn poll(&mut self) -> (bool, bool, Vec<Arc<Image>>) {
        let mut changed = false;
        let mut slot_freed = false;
        let mut evicted = Vec::new();

        if let Some((key, mut fetch)) = self.pending_itunes.take() {
            match fetch.poll() {
                Ok(None) => self.pending_itunes = Some((key, fetch)),
                Ok(Some(bytes)) => match parse_response(&bytes) {
                    Ok(art) => {
                        let url = art.as_ref().map(|a| a.artwork_url.clone());
                        self.album_cache.insert(key, art);
                        if let Some(url) = url {
                            self.set_active_album_url(url);
                            changed = true;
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
                        changed = true;
                    }
                }
                Err(_) => {}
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
                        changed = true;
                    }
                }
                Err(_) => {
                    slot_freed = true;
                }
            }
        }
        self.pending_row_images = remaining;

        (changed, slot_freed, evicted)
    }

    fn set_active_album_url(&mut self, url: String) {
        self.active_album_url = Some(url.clone());
        if self.images.contains_key(&url) {
            self.pending_deck_image = None;
            return;
        }
        if self
            .pending_deck_image
            .as_ref()
            .is_some_and(|(pending, _)| pending == &url)
        {
            return;
        }
        self.pending_deck_image = Fetch::image(&url).ok().map(|fetch| (url, fetch));
    }

    fn insert_image(&mut self, url: String, image: Arc<Image>) -> Option<Arc<Image>> {
        let mut evicted_image = None;
        if !self.images.contains_key(&url) {
            if self.image_order.len() >= MAX_IMAGE_CACHE_ENTRIES
                && let Some(evicted_key) = self.image_order.pop_front()
            {
                evicted_image = self.images.remove(&evicted_key);
            }
            self.image_order.push_back(url.clone());
        }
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
}
