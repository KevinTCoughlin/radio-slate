//! Conservative gate for whether parsed ICY track info looks like an actual
//! song before surfacing it in Now Playing or triggering an album-art lookup.
//!
//! Ported from ShoutKit iOS's `SongTitleFilter.swift`.

use std::borrow::Cow;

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

    let title_lower = to_lowercase_cow(title);
    if looks_like_url(title, &title_lower)
        || matches_station_name(title, station_name)
        || contains_promo_phrasing(&title_lower)
    {
        return false;
    }

    if let Some(artist) = artist {
        let artist_lower = to_lowercase_cow(artist);
        if looks_like_url(artist, &artist_lower)
            || matches_station_name(artist, station_name)
            || contains_promo_phrasing(&artist_lower)
        {
            return false;
        }
        return true;
    }

    !is_bare_single_word_id(title, &title_lower)
}

fn to_lowercase_cow(text: &str) -> Cow<'_, str> {
    if text
        .bytes()
        .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
    {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.to_lowercase())
    }
}

fn looks_like_url(text: &str, lower: &str) -> bool {
    if lower.contains("http://") || lower.contains("https://") || lower.contains("www.") {
        return true;
    }
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = lower.strip_prefix("//").unwrap_or(lower);
    let authority = lower
        .split_once(['/', '\\', '?', '#'])
        .map_or(lower, |(host, _)| host);
    let host = match authority.rsplit_once(':') {
        Some((h, port))
            if !port.is_empty()
                && !port.starts_with('0')
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok() =>
        {
            h
        }
        _ => authority,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    KNOWN_TLDS.iter().any(|tld| host.ends_with(tld))
}

fn normalized_alnum_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
}

fn matches_station_name(text: &str, station_name: &str) -> bool {
    let mut station_chars = normalized_alnum_chars(station_name).peekable();
    if station_chars.peek().is_none() {
        return false;
    }
    normalized_alnum_chars(text).eq(station_chars)
}

fn contains_promo_phrasing(lower: &str) -> bool {
    PROMO_PHRASES.iter().any(|phrase| lower.contains(phrase))
}

fn is_bare_single_word_id(title: &str, lower: &str) -> bool {
    if title.chars().any(char::is_whitespace) {
        return false;
    }
    JUNK_SINGLE_WORDS.contains(&lower) || title.chars().any(char::is_numeric)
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
        for title in [
            "kexp.org:8000",
            "kexp.org:8000/live",
            "//kexp.org:8000/live",
            "kexp.org:443?listen=true",
            "KEXP.ORG:8000#stream",
        ] {
            assert!(
                !is_likely_song_title(
                    &AudioTrackInfo::new(Some(title.into()), Some("Artist".into())),
                    "Station"
                ),
                "bare domain URL with port must be rejected: {title:?}"
            );
        }
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Live Session".into()), Some("kexp.org:8000".into())),
            "Station"
        ));
        for title in ["My.Co:Intro", "Part:1", "my.co:0", "my.co:99999"] {
            assert!(
                is_likely_song_title(
                    &AudioTrackInfo::new(Some(title.into()), Some("Artist".into())),
                    "Station"
                ),
                "non-port colon title must remain accepted: {title:?}"
            );
        }
    }

    #[test]
    fn rejects_bare_domain_urls_with_backslash_path() {
        for title in [
            r"kexp.org\live",
            r"kexp.org:8000\live",
            r"//kexp.org\live",
            r"//kexp.org:8000\live",
            r"KEXP.ORG\stream",
        ] {
            assert!(
                !is_likely_song_title(
                    &AudioTrackInfo::new(Some(title.into()), Some("Artist".into())),
                    "Station"
                ),
                "bare domain URL with backslash path must be rejected: {title:?}"
            );
        }
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Live Session".into()), Some(r"kexp.org\live".into())),
            "Station"
        ));
    }

    #[test]
    fn rejects_bare_domain_urls_with_trailing_fqdn_dot() {
        for title in [
            "kexp.org.",
            "kexp.org./live",
            "kexp.org.:8000/live",
            "//kexp.org.:8000/live",
            r"KEXP.ORG.\stream",
        ] {
            assert!(
                !is_likely_song_title(
                    &AudioTrackInfo::new(Some(title.into()), Some("Artist".into())),
                    "Station"
                ),
                "bare domain URL with trailing FQDN dot must be rejected: {title:?}"
            );
        }
        assert!(!is_likely_song_title(
            &AudioTrackInfo::new(Some("Live Session".into()), Some("kexp.org.".into())),
            "Station"
        ));
        for title in ["Dreams.", "my.co.."] {
            assert!(
                is_likely_song_title(
                    &AudioTrackInfo::new(Some(title.into()), Some("Artist".into())),
                    "Station"
                ),
                "non-FQDN trailing dot title must remain accepted: {title:?}"
            );
        }
    }
}
