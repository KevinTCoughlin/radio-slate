//! Turning a station's playlist URL into the stream URLs to try.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use url::Url;

use super::entries::{self, StreamUrlKind};

/// Entries tried per play, nested playlists included.
pub const MAX_ENTRIES: usize = 5;
/// A playlist may point to a playlist that points to a playlist; no deeper.
pub const MAX_NESTING: usize = 2;
/// Deadline for the whole resolution, every request included. The extension
/// allows 8 s; the apps keep Android's 10 s.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// How often a request in flight checks for a cancel.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// What one playlist request answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistResponse {
    /// A text body of at most [`entries::MAX_BYTES`], and the URL it came
    /// from after redirects.
    Body { text: String, final_url: Url },
    /// The server sent audio (a media Content-Type, or binary first bytes):
    /// the URL is the stream.
    Media,
    /// Larger than [`entries::MAX_BYTES`], by Content-Length or by what was
    /// read.
    TooLarge,
    /// No answer, an HTTP error, an HTML page, or the deadline passed.
    Unreachable,
}

/// Fetches a playlist. Blocking: the resolver calls it from a worker thread
/// and stops waiting at the deadline even if the source does not.
pub trait PlaylistSource: Send + Sync {
    /// Requests `url`, giving up after `timeout`.
    fn fetch(&self, url: &Url, timeout: Duration) -> PlaylistResponse;

    /// [`fetch`](Self::fetch), but stops early and closes the request once
    /// `abandon` is set: the play request was stopped or replaced, or the
    /// deadline passed. The default ignores it, and the resolver stops
    /// waiting either way.
    fn fetch_until(&self, url: &Url, timeout: Duration, abandon: &AtomicBool) -> PlaylistResponse {
        let _ = abandon;
        self.fetch(url, timeout)
    }
}

/// Why a playlist gave the player nothing to try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistFailure {
    /// Every entry was refused (scheme, credentials, not a URL) or led
    /// nowhere.
    NoStream,
    /// The playlist was over [`entries::MAX_BYTES`].
    TooLarge,
    /// The playlist, or every nested one, could not be loaded in time.
    Unreachable,
}

/// What a station URL turned out to be once its playlist was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistResolution {
    /// Stream URLs to try in order, at most [`MAX_ENTRIES`]. Never empty.
    Streams(Vec<String>),
    /// The server answered with audio: the URL is the stream itself.
    NotPlaylist,
    /// The body is HLS (`#EXT-X-` tags): the URL is an HLS stream.
    Hls,
    /// The playlist yielded nothing to try.
    Failed(PlaylistFailure),
}

/// Something that reads a station URL as a playlist. The playback service
/// holds one; tests substitute fakes.
pub trait StreamResolver: Send + Sync {
    /// Resolves `url`. `cancel` is checked between requests; once it is set
    /// the result is ignored, so any answer will do.
    fn resolve(&self, url: &str, cancel: &AtomicBool) -> PlaylistResolution;
}

/// Turns a station's playlist URL into the stream URLs to try, following
/// nested playlists.
///
/// The limits are the browser extension's, Android's and Windows'
/// (shoutkit-browser-extension#287, shoutkit-android#383, smodr-winui3#58):
/// nesting at most [`MAX_NESTING`] levels below the station's own playlist;
/// [`MAX_ENTRIES`] entries tried in all, nested ones included, so at most
/// `1 + MAX_ENTRIES` requests; one [`TIMEOUT`] for every request together; a
/// playlist that points to itself, or a loop between playlists, is skipped.
/// HLS plays here, as on Android and Windows: an `.m3u8` entry is a stream
/// without a request, and a nested playlist whose body is HLS is played by
/// its URL. A plain list is never treated as HLS, and HLS is never read as a
/// plain list.
pub struct PlaylistResolver {
    source: Arc<dyn PlaylistSource>,
    timeout: Duration,
    max_entries: usize,
}

impl PlaylistResolver {
    pub fn new(source: Arc<dyn PlaylistSource>) -> Self {
        Self {
            source,
            timeout: TIMEOUT,
            max_entries: MAX_ENTRIES,
        }
    }

    /// The same resolver with a different deadline (tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The same resolver trying at most `max_entries` entries (at least one).
    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }

    /// Resolves playlist `url`.
    pub fn resolve_url(&self, url: &str, cancel: &AtomicBool) -> PlaylistResolution {
        let Some(url) = Url::parse(url.trim()).ok().filter(entries::is_playable) else {
            return PlaylistResolution::NotPlaylist;
        };
        let mut walk = Walk {
            resolver: self,
            deadline: Instant::now() + self.timeout,
            cancel,
            budget: self.max_entries,
            seen: HashSet::new(),
            streams: Vec::new(),
            unreachable: false,
            too_large: false,
        };
        match walk.fetch(&url) {
            PlaylistResponse::Body { text, final_url } => walk.root(&url, &text, &final_url),
            PlaylistResponse::Media => PlaylistResolution::NotPlaylist,
            PlaylistResponse::TooLarge => PlaylistResolution::Failed(PlaylistFailure::TooLarge),
            PlaylistResponse::Unreachable => {
                PlaylistResolution::Failed(PlaylistFailure::Unreachable)
            }
        }
    }
}

impl StreamResolver for PlaylistResolver {
    fn resolve(&self, url: &str, cancel: &AtomicBool) -> PlaylistResolution {
        self.resolve_url(url, cancel)
    }
}

/// The state of one resolution's walk through nested playlists.
struct Walk<'a> {
    resolver: &'a PlaylistResolver,
    deadline: Instant,
    cancel: &'a AtomicBool,
    budget: usize,
    seen: HashSet<String>,
    streams: Vec<String>,
    unreachable: bool,
    too_large: bool,
}

impl Walk<'_> {
    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn root(&mut self, url: &Url, text: &str, final_url: &Url) -> PlaylistResolution {
        let found = entries::entries(text, Some(final_url));
        if found.is_hls {
            return PlaylistResolution::Hls;
        }
        self.seen.insert(entries::key_of(url.as_str()));
        self.seen.insert(entries::key_of(final_url.as_str()));
        self.visit(&found.urls, 1);
        if !self.streams.is_empty() {
            return PlaylistResolution::Streams(std::mem::take(&mut self.streams));
        }
        PlaylistResolution::Failed(if self.unreachable || self.expired() || self.cancelled() {
            PlaylistFailure::Unreachable
        } else if self.too_large {
            PlaylistFailure::TooLarge
        } else {
            PlaylistFailure::NoStream
        })
    }

    fn visit(&mut self, urls: &[String], depth: usize) {
        for url in urls {
            if self.budget == 0 || self.expired() || self.cancelled() {
                return;
            }
            // The playlist itself, or one that led here.
            if !self.seen.insert(entries::key_of(url)) {
                continue;
            }
            self.budget -= 1;
            match entries::kind_of(url) {
                StreamUrlKind::Direct | StreamUrlKind::Hls => self.streams.push(url.clone()),
                StreamUrlKind::Playlist if depth <= MAX_NESTING => self.follow(url, depth),
                StreamUrlKind::Playlist => {}
            }
        }
    }

    fn follow(&mut self, url: &str, depth: usize) {
        let Ok(parsed) = Url::parse(url) else {
            return;
        };
        match self.fetch(&parsed) {
            PlaylistResponse::Body { text, final_url } => {
                self.seen.insert(entries::key_of(final_url.as_str()));
                let found = entries::entries(&text, Some(&final_url));
                if found.is_hls {
                    self.streams.push(url.to_string());
                } else {
                    self.visit(&found.urls, depth + 1);
                }
            }
            PlaylistResponse::Media => self.streams.push(url.to_string()),
            PlaylistResponse::TooLarge => self.too_large = true,
            PlaylistResponse::Unreachable => self.unreachable = true,
        }
    }

    /// One request, bounded by the deadline even if the source overruns it:
    /// the request runs on its own thread, and an answer after the deadline
    /// or a cancel is dropped, the source told to abandon it.
    fn fetch(&self, url: &Url) -> PlaylistResponse {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || self.cancelled() {
            return PlaylistResponse::Unreachable;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let source = Arc::clone(&self.resolver.source);
        let request = url.clone();
        let abandon = Arc::new(AtomicBool::new(false));
        let worker_abandon = Arc::clone(&abandon);
        let spawned = std::thread::Builder::new()
            .name("playlist-fetch".to_string())
            .spawn(move || {
                let _ = sender.send(source.fetch_until(&request, remaining, &worker_abandon));
            });
        if spawned.is_err() {
            return PlaylistResponse::Unreachable;
        }
        // Wait in short steps, so a cancel closes the request at once rather
        // than at the deadline.
        loop {
            if self.cancelled() || self.expired() {
                abandon.store(true, Ordering::Relaxed);
                return PlaylistResponse::Unreachable;
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(left.min(CANCEL_POLL)) {
                Ok(response) => return response,
                Err(mpsc::RecvTimeoutError::Disconnected) => return PlaylistResponse::Unreachable,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}
