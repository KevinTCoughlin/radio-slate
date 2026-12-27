//! What in a station playlist may be played.
//!
//! Ported from the browser extension's `playlist.ts`
//! (shoutkit-browser-extension#287), shoutkit-android#383, shoutkit#327 and
//! smodr-winui3#58, so every client accepts and refuses the same entries; the
//! body formats themselves are [`super::parsers`].
//!
//! Every body is treated as hostile. The format is read from the body, not
//! the name, because servers mislabel playlists (a bare URL list at
//! `listen.pls`). Every entry must be an http(s) URL with a host and no
//! credentials; relative entries resolve against the playlist's own URL after
//! redirects, but only when they look like a path.

use std::collections::HashSet;

use url::Url;

use super::parsers::{self, PlaylistFormat};

/// Largest playlist body read. Real ones are a few hundred bytes.
pub const MAX_BYTES: usize = 64 * 1024;
/// Entries kept from one body; the rest are never looked at.
pub const MAX_PARSED_ENTRIES: usize = 100;
/// Longest entry, before and after resolving, in UTF-16 code units as the
/// extension counts them.
pub const MAX_ENTRY_LENGTH: usize = 2000;

/// A playlist body reduced to what may be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistEntries {
    /// The body is an HLS playlist: its URL is a stream, not a list.
    pub is_hls: bool,
    /// Absolute http(s) URLs without credentials, in playlist order,
    /// deduplicated.
    pub urls: Vec<String>,
}

/// How a stream URL has to be handled before the player can be given it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamUrlKind {
    /// A progressive stream, or a file, the player opens as it is.
    Direct,
    /// An HLS playlist (`.m3u8`), which mpv and ffplay also open as it is.
    Hls,
    /// A playlist (`.pls`, `.m3u`, `.xspf`, `.asx`, `.wax`, `.wvx`) whose
    /// entries name the real stream.
    Playlist,
}

/// Audio files named by extension, as the extension lists them. A station
/// URL ending in one is never checked for being an unnamed playlist.
const AUDIO_EXTENSIONS: [&str; 12] = [
    "aac", "aacp", "flac", "m4a", "mp3", "mp4", "oga", "ogg", "opus", "wav", "weba", "webm",
];

fn format_of_extension(extension: &str) -> Option<PlaylistFormat> {
    if extension.eq_ignore_ascii_case("pls") {
        Some(PlaylistFormat::Pls)
    } else if extension.eq_ignore_ascii_case("m3u") {
        Some(PlaylistFormat::M3u)
    } else if extension.eq_ignore_ascii_case("xspf") {
        Some(PlaylistFormat::Xspf)
    } else if extension.eq_ignore_ascii_case("asx")
        || extension.eq_ignore_ascii_case("wax")
        || extension.eq_ignore_ascii_case("wvx")
    {
        Some(PlaylistFormat::Asx)
    } else {
        None
    }
}

/// The playlist format `url`'s file extension names, ignoring query,
/// fragment and case. `.m3u8` is HLS and names none.
pub fn format_of_url(url: &str) -> Option<PlaylistFormat> {
    format_of_extension(path_extension(url))
}

/// The playlist format a Content-Type header names, ignoring parameters and
/// case.
pub fn format_of_content_type(content_type: Option<&str>) -> Option<PlaylistFormat> {
    let kind = media_type(content_type)?;
    if kind.eq_ignore_ascii_case("audio/x-scpls")
        || kind.eq_ignore_ascii_case("audio/scpls")
        || kind.eq_ignore_ascii_case("application/pls+xml")
    {
        Some(PlaylistFormat::Pls)
    } else if kind.eq_ignore_ascii_case("audio/x-mpegurl")
        || kind.eq_ignore_ascii_case("audio/mpegurl")
        || kind.eq_ignore_ascii_case("application/x-mpegurl")
        || kind.eq_ignore_ascii_case("application/vnd.apple.mpegurl")
    {
        Some(PlaylistFormat::M3u)
    } else if kind.eq_ignore_ascii_case("application/xspf+xml") {
        Some(PlaylistFormat::Xspf)
    } else if kind.eq_ignore_ascii_case("video/x-ms-asf")
        || kind.eq_ignore_ascii_case("video/x-ms-asx")
        || kind.eq_ignore_ascii_case("audio/x-ms-asx")
        || kind.eq_ignore_ascii_case("audio/x-ms-wax")
        || kind.eq_ignore_ascii_case("video/x-ms-wvx")
    {
        Some(PlaylistFormat::Asx)
    } else {
        None
    }
}

/// Audio or video that is not a playlist type: the server is sending the
/// stream itself. `application/ogg` counts, as Icecast serves Ogg under it.
pub fn is_media_content_type(content_type: Option<&str>) -> bool {
    if format_of_content_type(content_type).is_some() {
        return false;
    }
    media_type(content_type).is_some_and(|kind| {
        kind.get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("audio/"))
            || kind
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("video/"))
            || kind.eq_ignore_ascii_case("application/ogg")
    })
}

/// `text/html`: a login or error page where the playlist should have been.
pub fn is_html_content_type(content_type: Option<&str>) -> bool {
    media_type(content_type).is_some_and(|kind| kind.eq_ignore_ascii_case("text/html"))
}

/// Whether `url` may be handed to the player: absolute http(s), a host, and
/// no credentials.
pub fn is_playable_stream_url(url: &str) -> bool {
    Url::parse(url.trim()).is_ok_and(|url| is_playable(&url))
}

/// Whether a parsed URL is http(s) with a host and no credentials.
pub fn is_playable(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
}

/// How `url` has to be handled before the player can be given it, by the
/// extension of its path.
pub fn kind_of(url: &str) -> StreamUrlKind {
    let extension = path_extension(url);
    if format_of_extension(extension).is_some() {
        StreamUrlKind::Playlist
    } else if extension.eq_ignore_ascii_case("m3u8") {
        StreamUrlKind::Hls
    } else {
        StreamUrlKind::Direct
    }
}

/// Whether `url` names neither a playlist, HLS, nor an audio file by its
/// extension, so it could be a playlist served under a plain name
/// (`/listen` sent as `audio/x-scpls`).
pub fn may_be_unnamed_playlist(url: &str) -> bool {
    let extension = path_extension(url);
    format_of_extension(extension).is_none()
        && !extension.eq_ignore_ascii_case("m3u8")
        && !AUDIO_EXTENSIONS
            .iter()
            .any(|audio| extension.eq_ignore_ascii_case(audio))
}

/// One entry as an absolute stream URL, or `None`. Relative entries resolve
/// against `base`, the playlist's own URL after redirects, but only when
/// they look like a path: an HTML error page or a stray `key=value` line read
/// as M3U would otherwise become a URL on the playlist's host. As on iOS and
/// Windows, a bare word with no `/` or `.` (the last line of an error page) is
/// not a path.
pub fn entry_url(raw: &str, base: Option<&Url>) -> Option<String> {
    let value = raw.trim_matches(is_js_space);
    if value.is_empty() || utf16_len(value) > MAX_ENTRY_LENGTH || !is_safe(value) {
        return None;
    }
    let url = if has_scheme(value) {
        Url::parse(value).ok()?
    } else if looks_like_path(value) {
        let base = base.filter(|base| is_playable(base))?;
        base.join(value).ok()?
    } else {
        return None;
    };
    let text = url.as_str();
    (is_playable(&url) && text.len() <= MAX_ENTRY_LENGTH && is_safe(text)).then(|| text.to_string())
}

/// Parses `text` and keeps only entries that may be played, resolved against
/// `base`.
pub fn entries(text: &str, base: Option<&Url>) -> PlaylistEntries {
    let (format, is_hls, raw_entries) = parsers::sniff_and_parse(text);
    if format == PlaylistFormat::M3u && is_hls {
        return PlaylistEntries {
            is_hls: true,
            urls: Vec::new(),
        };
    }
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_entries {
        if urls.len() >= MAX_PARSED_ENTRIES {
            break;
        }
        if let Some(url) = entry_url(&raw, base)
            && !seen.contains(&url)
        {
            seen.insert(url.clone());
            urls.push(url);
        }
    }
    PlaylistEntries {
        is_hls: false,
        urls,
    }
}

/// `url` without its fragment, so `list.pls` and `list.pls#again` are the
/// same playlist.
pub fn key_of(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut parsed) => {
            parsed.set_fragment(None);
            parsed.into()
        }
        Err(_) => url.to_string(),
    }
}

/// The extension of the URL path's last segment (original case), or `""`.
fn path_extension(url: &str) -> &str {
    let trimmed = url.trim();
    let without_suffix = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path = match without_suffix.split_once("://") {
        Some((scheme, rest)) if is_scheme_name(scheme) => match rest.find(['/', '\\']) {
            Some(idx) => &rest[idx..],
            None => return "",
        },
        _ => without_suffix,
    };
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

fn media_type(content_type: Option<&str>) -> Option<&str> {
    let content_type = content_type?;
    let kind = content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim();
    (!kind.is_empty()).then_some(kind)
}

/// JavaScript's `\s` and `trim`: Unicode white space and the byte order mark.
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn utf16_len(value: &str) -> usize {
    value.chars().map(char::len_utf16).sum()
}

/// No white space (the byte order mark included), and none of `<>"'`\`.
fn is_safe(value: &str) -> bool {
    !value
        .chars()
        .any(|c| is_js_space(c) || matches!(c, '<' | '>' | '"' | '\'' | '`' | '\\'))
}

/// `^[a-z][a-z0-9+.-]*:`, ignoring case.
fn has_scheme(value: &str) -> bool {
    value
        .split_once(':')
        .is_some_and(|(scheme, _)| is_scheme_name(scheme))
}

fn is_scheme_name(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// `^(?:/|\.{1,2}/|[A-Za-z0-9_~-])`, no `://`, no `=` before any of `/?#`,
/// and a `/` or `.` somewhere.
fn looks_like_path(value: &str) -> bool {
    let starts_like_path = value.starts_with('/')
        || value.starts_with("./")
        || value.starts_with("../")
        || value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '~' | '-'));
    let key = value.split(['/', '?', '#']).next().unwrap_or(value);
    starts_like_path && !value.contains("://") && !key.contains('=') && value.contains(['/', '.'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_words_are_not_paths() {
        let base = Url::parse("https://radio.example/playlists/live.m3u").ok();
        assert_eq!(entry_url("Forbidden", base.as_ref()), None);
        assert_eq!(
            entry_url("./live", base.as_ref()).as_deref(),
            Some("https://radio.example/playlists/live")
        );
        assert_eq!(entry_url(".hidden/x", base.as_ref()), None);
    }

    #[test]
    fn relative_entries_need_a_playable_base() {
        let file = Url::parse("file:///tmp/list.m3u").ok();
        assert_eq!(entry_url("stream.mp3", file.as_ref()), None);
        assert_eq!(entry_url("stream.mp3", None), None);
        assert_eq!(
            entry_url("https://a.example/s", None).as_deref(),
            Some("https://a.example/s")
        );
    }

    #[test]
    fn counts_entry_length_in_utf16_units() {
        let base = Url::parse("https://a.example/").ok();
        // 999 two-unit characters plus the prefix is over 2000 units but
        // under 2000 chars.
        let long = format!("https://a.example/{}", "😀".repeat(995));
        assert!(long.chars().count() <= MAX_ENTRY_LENGTH);
        assert_eq!(entry_url(&long, base.as_ref()), None);
    }

    #[test]
    fn keys_ignore_the_fragment() {
        assert_eq!(
            key_of("https://a.example/l.pls#again"),
            "https://a.example/l.pls"
        );
        assert_eq!(key_of("not a url"), "not a url");
    }

    #[test]
    fn classifies_station_urls() {
        assert_eq!(
            kind_of("https://a.example/live.PLS?x=1"),
            StreamUrlKind::Playlist
        );
        assert_eq!(kind_of("https://a.example/live.m3u8"), StreamUrlKind::Hls);
        assert_eq!(kind_of("https://a.example/live"), StreamUrlKind::Direct);
        assert!(may_be_unnamed_playlist("https://a.example/listen"));
        assert!(!may_be_unnamed_playlist("https://a.example/live.mp3"));
        assert!(!may_be_unnamed_playlist("https://a.example/live.m3u8"));
        assert!(!may_be_unnamed_playlist("https://a.example/live.pls"));
    }
}
