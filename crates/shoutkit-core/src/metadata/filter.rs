//! Conservative gate for whether parsed ICY track info looks like an actual
//! song before surfacing it in Now Playing or triggering an album-art lookup.
//!
//! Ported from ShoutKit iOS's `SongTitleFilter.swift`.

use super::AudioTrackInfo;

/// Substrings seen in broadcaster promo copy that leaks into `StreamTitle`.
const PROMO_PHRASES: &[&str] = &[
    "now playing",
    "listen live",
    "on air",
    "follow us",
    "like us",
    "text the word",
    "text to win",
    "call now",
    "visit us",
    "check us out",
    "download our app",
    "commercial break",
    "stay tuned",
    "coming up next",
    "back after this",
    "brought to you by",
];

/// Bare single-word placeholders broadcasters send when no track is known.
const JUNK_SINGLE_WORDS: &[&str] = &[
    "unknown",
    "stream",
    "live",
    "offline",
    "test",
    "advertisement",
];

const KNOWN_TLDS: &[&str] = &[".com", ".org", ".net", ".fm", ".io", ".co"];

/// Return `true` when `info` looks like a real song title rather than a URL,
/// station plug, promo phrase, or placeholder ID.
pub fn is_likely_song_title(info: &AudioTrackInfo, station_name: &str) -> bool {
    let Some(title) = info
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };

    let artist = info
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    for text in [Some(title), artist].into_iter().flatten() {
        if looks_like_url(text)
            || matches_station_name(text, station_name)
            || contains_promo_phrasing(text)
        {
            return false;
        }
    }

    !(artist.is_none() && is_bare_single_word_id(title))
}

fn looks_like_url(text: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("http://") || lower.contains("https://") || lower.contains("www.") {
        return true;
    }
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = lower
        .split_once('/')
        .map_or(lower.as_str(), |(authority, _)| authority);
    let host = strip_port(authority);
    KNOWN_TLDS.iter().any(|tld| host.ends_with(tld))
}

fn strip_port(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((host, port))
            if port.len() <= 5
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|p| p > 0) =>
        {
            host
        }
        _ => authority,
    }
}

fn matches_station_name(text: &str, station_name: &str) -> bool {
    let normalized_station = normalize_alnum(station_name);
    if normalized_station.is_empty() {
        return false;
    }
    normalize_alnum(text) == normalized_station
}

fn normalize_alnum(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn contains_promo_phrasing(text: &str) -> bool {
    let lower = text.to_lowercase();
    PROMO_PHRASES.iter().any(|phrase| lower.contains(phrase))
}

fn is_bare_single_word_id(title: &str) -> bool {
    if title.chars().any(char::is_whitespace) {
        return false;
    }
    JUNK_SINGLE_WORDS.contains(&title.to_lowercase().as_str())
        || title.chars().any(char::is_numeric)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_real_songs_including_one_word_titles() {
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Paranoid Android".into()), Some("Radiohead".into())),
            "KEXP 90.3 FM"
        ));
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Dreams".into()), None),
            "Radio Paradise"
        ));
    }

    #[test]
    fn rejects_urls_station_plugs_promos_and_junk_ids() {
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("kexp.org".into()), None),
            "KEXP"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("KEXP903FM".into()), None),
            "KEXP 90.3 FM"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Commercial Break - Stay Tuned".into()), None),
            "WBEZ"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Unknown".into()), None),
            "WQXR"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("ID12345".into()), None),
            "WQXR"
        ));
    }

    #[test]
    fn normalizes_blank_and_padded_artist_before_filtering() {
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Unknown".into()), Some("   ".into())),
            "WQXR"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("ID12345".into()), Some("".into())),
            "WQXR"
        ));
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Live Session".into()), Some(" kexp.org ".into())),
            "Station"
        ));
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Dreams".into()), Some("   ".into())),
            "Radio Paradise"
        ));
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Paranoid Android".into()), Some(" Radiohead ".into())),
            "KEXP 90.3 FM"
        ));
    }

    #[test]
    fn rejects_bare_domain_urls_with_ports() {
        for raw in [
            "kexp.org:8000",
            "kexp.org:8000/live",
            "somafm.com:443/groovesalad",
            "stream.radio.net:8080",
        ] {
            assert!(
                !is_likely_song_title(
                    &AudioTrackInfo::new(Some("Live Session".into()), Some(raw.into())),
                    "Station"
                ),
                "expected artist {raw:?} to be rejected as URL"
            );
            assert!(
                !is_likely_song_title(
                    &AudioTrackInfo::new(Some(raw.into()), Some("DJ".into())),
                    "Station"
                ),
                "expected title {raw:?} to be rejected as URL"
            );
        }
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Midnight.fm:0".into()), Some("DJ".into())),
            "Station"
        ));
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Midnight.fm:99999".into()), Some("DJ".into())),
            "Station"
        ));
        assert!(is_likely_song_title(
            &AudioTrackInfo::new(Some("Midnight.fm:intro".into()), Some("DJ".into())),
            "Station"
        ));
    }
}
