use crate::infrastructure::playlist::{PlaylistFailure, PlaylistResolution};

/// The streams one station resolved to, tried in order until one plays.
///
/// The rule of shoutkit-android#383's, shoutkit#327's and smodr-winui3#58's
/// `StreamCandidates`. A playlist usually lists a primary and its mirrors
/// (SomaFM lists five). While nothing has played yet, a failure moves to the
/// next entry without spending the reconnect budget. After the last entry
/// the list rewinds to the first and [`StreamCandidates::fall_over`] returns
/// `None`: the caller then spends one reconnect on the failure, and that
/// reconnect tries the list again from the top. Once an entry has played,
/// the list stays on it, and later drops go to the reconnect budget alone.
///
/// Pure bookkeeping; the playback service gives the player
/// [`StreamCandidates::current`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamCandidates {
    urls: Vec<String>,
    index: usize,
    played: bool,
    from_playlist: bool,
    provisional: bool,
}

impl StreamCandidates {
    /// The station's own URL, needing no playlist.
    pub fn of(url: &str) -> Self {
        Self {
            urls: vec![url.to_string()],
            index: 0,
            played: false,
            from_playlist: false,
            provisional: false,
        }
    }

    /// What to play for `url` once it has been read. Anything that yields no
    /// stream falls back to the URL itself: playing it is no worse than
    /// before playlists were read, and mpv reads PLS and M3U on its own. An
    /// unreachable playlist is provisional, so a reconnect reads it again.
    pub fn from_resolution(url: &str, resolution: &PlaylistResolution) -> Self {
        match resolution {
            PlaylistResolution::Streams(urls) if !urls.is_empty() => Self {
                urls: urls.clone(),
                index: 0,
                played: false,
                from_playlist: true,
                provisional: false,
            },
            PlaylistResolution::Failed(PlaylistFailure::Unreachable) => Self {
                provisional: true,
                ..Self::of(url)
            },
            _ => Self::of(url),
        }
    }

    /// The entry the player should be given.
    #[must_use]
    pub fn current(&self) -> &str {
        self.urls.get(self.index).map_or("", String::as_str)
    }

    /// Every entry, in the order they are tried.
    #[must_use]
    pub fn urls(&self) -> &[String] {
        &self.urls
    }

    /// Whether an entry has played, which ends the fall-over for this
    /// station.
    #[must_use]
    pub fn has_played(&self) -> bool {
        self.played
    }

    /// Whether the URLs came out of a playlist, rather than being the
    /// station's own URL.
    #[must_use]
    pub fn is_from_playlist(&self) -> bool {
        self.from_playlist
    }

    /// The playlist could not be loaded, so the station's own URL stands in:
    /// a reconnect reads the playlist again rather than reusing this.
    #[must_use]
    pub fn is_provisional(&self) -> bool {
        self.provisional
    }

    /// The current entry is playing: it is the station's stream from now on.
    pub fn mark_played(&mut self) {
        self.played = true;
    }

    /// The current entry failed. Returns the next entry to try, or `None`
    /// when there is none: an entry already played, there is only one, or
    /// every entry failed, in which case [`StreamCandidates::current`] is the
    /// first again.
    pub fn fall_over(&mut self) -> Option<&str> {
        if self.played || self.urls.len() < 2 {
            return None;
        }
        self.index = (self.index + 1) % self.urls.len();
        (self.index != 0).then(|| self.current())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(urls: &[&str]) -> StreamCandidates {
        StreamCandidates::from_resolution(
            "https://pl.example/l.pls",
            &PlaylistResolution::Streams(urls.iter().map(ToString::to_string).collect()),
        )
    }

    #[test]
    fn falls_over_through_the_list_then_rewinds() {
        let mut candidates = streams(&["https://a/1", "https://a/2", "https://a/3"]);
        assert_eq!(candidates.current(), "https://a/1");
        assert_eq!(candidates.fall_over(), Some("https://a/2"));
        assert_eq!(candidates.fall_over(), Some("https://a/3"));
        assert_eq!(candidates.fall_over(), None);
        assert_eq!(candidates.current(), "https://a/1");
        // The reconnect walks the list again.
        assert_eq!(candidates.fall_over(), Some("https://a/2"));
    }

    #[test]
    fn stays_on_an_entry_that_played() {
        let mut candidates = streams(&["https://a/1", "https://a/2"]);
        assert_eq!(candidates.fall_over(), Some("https://a/2"));
        candidates.mark_played();
        assert_eq!(candidates.fall_over(), None);
        assert_eq!(candidates.current(), "https://a/2");
        assert!(candidates.has_played());
    }

    #[test]
    fn a_single_url_never_falls_over() {
        let mut candidates = StreamCandidates::of("https://a/live");
        assert_eq!(candidates.fall_over(), None);
        assert_eq!(candidates.current(), "https://a/live");
        assert!(!candidates.is_from_playlist());
    }

    #[test]
    fn failures_fall_back_to_the_station_url() {
        let url = "https://pl.example/l.pls";
        for (resolution, provisional) in [
            (PlaylistResolution::NotPlaylist, false),
            (PlaylistResolution::Hls, false),
            (PlaylistResolution::Failed(PlaylistFailure::NoStream), false),
            (PlaylistResolution::Failed(PlaylistFailure::TooLarge), false),
            (
                PlaylistResolution::Failed(PlaylistFailure::Unreachable),
                true,
            ),
            (PlaylistResolution::Streams(Vec::new()), false),
        ] {
            let candidates = StreamCandidates::from_resolution(url, &resolution);
            assert_eq!(candidates.urls(), [url], "{resolution:?}");
            assert_eq!(candidates.is_provisional(), provisional, "{resolution:?}");
            assert!(!candidates.is_from_playlist());
        }
        assert!(streams(&["https://a/1"]).is_from_playlist());
    }
}
