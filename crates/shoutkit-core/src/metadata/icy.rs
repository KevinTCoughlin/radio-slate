//! Parses ICY (SHOUTcast/Icecast) and broadcaster-HLS stream metadata into
//! structured track info.
//!
//! Ported from ShoutKit iOS's `ICYMetadataParser.swift`: handles classic
//! `StreamTitle='Artist - Song';`, comma-separated HLS (`title="...",artist=...`),
//! Triton Digital cue blocks (`text="Spot Block End" amgTrackId="..."`), and
//! nested dialects, while suppressing ad-break cues and raw `key="value"` soup.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Parsed artist and title from a live radio stream's metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AudioTrackInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
}

impl AudioTrackInfo {
    pub fn new(title: Option<String>, artist: Option<String>) -> Self {
        Self { title, artist }
    }

    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.artist.is_none()
    }
}

/// Keys recognized on their own even as the only field in a block.
const RECOGNIZED_SINGLE_FIELD_KEYS: &[&str] = &[
    "streamtitle",
    "streamurl",
    "title",
    "artist",
    "album",
    "text",
];

/// Keys whose value bundles `"Artist - Title"` together, checked in priority order.
const COMBINED_TITLE_KEYS: &[&str] = &["streamtitle", "text"];

/// Triton Digital ad-break cue markers delivered in the `text` field.
const AD_CUE_MARKERS: &[&str] = &["spot block start", "spot block end"];

/// Backstop against pathological self-referencing metadata blocks.
const MAX_NESTING_DEPTH: usize = 4;

/// Parse raw ICY or broadcaster-HLS metadata into structured [`AudioTrackInfo`].
pub fn parse_track(raw_metadata: &str) -> AudioTrackInfo {
    parse(raw_metadata, 0)
}

fn parse(raw_metadata: &str, depth: usize) -> AudioTrackInfo {
    let suppressed = AudioTrackInfo::default();
    if depth >= MAX_NESTING_DEPTH {
        return suppressed;
    }

    if let Some(parsed_fields) = parse_fields_borrowed(raw_metadata) {
        let field = |target: &str| {
            parsed_fields
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(target))
                .map(|(_, v)| *v)
        };
        for key in COMBINED_TITLE_KEYS {
            if let Some(combined) = field(key).filter(|s| !is_blank_combined(s)) {
                return parse(combined, depth + 1);
            }
        }

        let title_field = field("title");
        let artist_field = field("artist");
        if title_field.is_some() || artist_field.is_some() {
            let title = title_field
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let artist = artist_field
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return finalize(AudioTrackInfo::new(title, artist), depth);
        }

        // Recognized wire format (e.g. cue metadata with only TrackId/length),
        // but no title-bearing key — suppress rather than leak raw key soup.
        return suppressed;
    }

    if is_blank_combined(raw_metadata) {
        return suppressed;
    }
    finalize(split_artist_title(raw_metadata), depth)
}

fn finalize(info: AudioTrackInfo, depth: usize) -> AudioTrackInfo {
    let suppressed = AudioTrackInfo::default();
    if info.is_empty() {
        return suppressed;
    }

    // A leading or trailing " - " (or an HLS title/artist field) can hide a
    // nested block from the outer tokenizer
    // (e.g. `StreamTitle=' - text="Spot Block End" ...'`).
    if let Some(nested) = info
        .title
        .as_deref()
        .filter(|s| parse_fields_borrowed(s).is_some())
        .or_else(|| {
            info.artist
                .as_deref()
                .filter(|s| parse_fields_borrowed(s).is_some())
        })
    {
        return parse(nested, depth + 1);
    }

    if (info.artist.is_none() && info.title.as_deref().is_some_and(is_ad_cue_marker))
        || (info.title.is_none() && info.artist.as_deref().is_some_and(is_ad_cue_marker))
    {
        return suppressed;
    }

    // Last-resort guard for dialects the tokenizer cannot decompose:
    // `key="value"` / `key='value'` soup must never be displayed, while a bare
    // `=` stays allowed for legitimate titles like `"E=MC²"`.
    if info.title.as_deref().is_some_and(contains_soup_marker)
        || info.artist.as_deref().is_some_and(contains_soup_marker)
    {
        return suppressed;
    }

    info
}

fn is_blank_combined(text: &str) -> bool {
    let mut tokens = text.split_whitespace();
    match tokens.next() {
        None => true,
        Some("-") => match tokens.next() {
            // A lone dash is a placeholder only when padded like the artist/title separator.
            None => text.contains(" - "),
            Some("-") => tokens.all(|token| token == "-"),
            Some(_) => false,
        },
        Some(_) => false,
    }
}

fn is_ad_cue_marker(text: &str) -> bool {
    AD_CUE_MARKERS
        .iter()
        .any(|marker| text.eq_ignore_ascii_case(marker))
}

fn contains_soup_marker(text: &str) -> bool {
    text.split('=')
        .skip(1)
        .any(|value| value.trim_start().starts_with(['"', '\'']))
}

fn parse_fields_borrowed(raw_metadata: &str) -> Option<Vec<(&str, &str)>> {
    let mut parsed: Vec<(&str, &str)> = Vec::new();
    let mut rest = raw_metadata;

    loop {
        rest = rest.trim_start_matches(|c: char| c == ';' || c == ',' || c.is_whitespace());
        if rest.is_empty() {
            break;
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        if key.is_empty() || !key.chars().all(is_key_char) {
            return None;
        }
        let after_eq = &rest[eq + 1..];
        let trimmed_after_eq = after_eq.trim_start();

        let value = if let Some(quote) = trimmed_after_eq
            .chars()
            .next()
            .filter(|&c| c == '\'' || c == '"')
            && let Some((start, end)) = closing_quote(&trimmed_after_eq[quote.len_utf8()..], quote)
        {
            let body = &trimmed_after_eq[quote.len_utf8()..];
            let val = &body[..start];
            rest = &body[end..];
            val
        } else if let Some(sep) = unquoted_separator(after_eq) {
            let val = &after_eq[..sep];
            rest = &after_eq[sep..];
            val
        } else {
            let val = after_eq;
            rest = "";
            val
        };

        if let Some((_, existing)) = parsed.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            *existing = value;
        } else {
            parsed.push((key, value));
        }
    }

    if parsed.len() >= 2
        || parsed.iter().any(|(k, _)| {
            RECOGNIZED_SINGLE_FIELD_KEYS
                .iter()
                .any(|known| k.eq_ignore_ascii_case(known))
        })
    {
        Some(parsed)
    } else {
        None
    }
}

/// Tokenize a wire-format metadata block into lowercased-key fields.
///
/// Returns `None` when the string does not fully decompose into `key=value`
/// pairs, or decomposes into a single pair whose key is not independently
/// recognizable (keeping legitimate titles like `"E=MC² - Song"` intact).
pub fn fields(raw_metadata: &str) -> Option<HashMap<String, String>> {
    let borrowed = parse_fields_borrowed(raw_metadata)?;
    let mut parsed = HashMap::with_capacity(borrowed.len());
    for (k, v) in borrowed {
        parsed.insert(k.to_lowercase(), v.to_owned());
    }
    Some(parsed)
}

fn is_field_separator_char(c: char) -> bool {
    c == ';' || c == ',' || c.is_whitespace()
}

fn unquoted_separator(text: &str) -> Option<usize> {
    let mut offset = 0;
    while offset < text.len() {
        let rel = text[offset..].find([';', ','])?;
        let idx = offset + rel;
        let next = idx + 1;
        if looks_like_field_boundary(&text[next..]) {
            return Some(idx);
        }
        // Skip the entire contiguous run of `;`/`,`/whitespace so long
        // separator runs never trigger quadratic rescanning.
        let rest = &text[next..];
        let trimmed = rest.trim_start_matches(is_field_separator_char);
        offset = next + (rest.len() - trimmed.len());
    }
    None
}

fn closing_quote(text: &str, quote: char) -> Option<(usize, usize)> {
    let mut offset = 0;
    while let Some(rel) = text[offset..].find(quote) {
        let start = offset + rel;
        let end = start + quote.len_utf8();
        let after = &text[end..];
        let separated = after.is_empty() || after.starts_with(is_field_separator_char);
        if separated && looks_like_field_boundary(after) {
            return Some((start, end));
        }
        if separated {
            let trimmed = after.trim_start_matches(is_field_separator_char);
            offset = end + (after.len() - trimmed.len());
        } else {
            offset = end;
        }
    }
    None
}

fn looks_like_field_boundary(after: &str) -> bool {
    let trimmed = after.trim_start_matches(is_field_separator_char);
    if trimmed.is_empty() {
        return true;
    }
    let key_len = trimmed
        .char_indices()
        .take_while(|(_, c)| is_key_char(*c))
        .last()
        .map_or(0, |(idx, c)| idx + c.len_utf8());
    key_len > 0 && trimmed[key_len..].trim_start().starts_with('=')
}

fn is_key_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Split `"Artist - Title"` on the first `" - "` separator without trimming
/// before searching, so leading empty-artist separators like `" - Orphan"`
/// are preserved and stripped cleanly.
fn split_artist_title(stream_title: &str) -> AudioTrackInfo {
    let Some((artist_raw, title_raw)) = stream_title.split_once(" - ") else {
        let trimmed = stream_title.trim();
        return AudioTrackInfo::new((!trimmed.is_empty()).then(|| trimmed.to_owned()), None);
    };

    let artist = artist_raw.trim();
    let title = title_raw.trim();
    AudioTrackInfo::new(
        (!title.is_empty()).then(|| title.to_owned()),
        (!artist.is_empty()).then(|| artist.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_unquoted_fields_with_spaces_around_equals() {
        let expected = AudioTrackInfo::new(Some("Don't Stop".into()), Some("Fleetwood Mac".into()));
        assert_eq!(
            parse_track(r#"title = "Don't Stop", artist = "Fleetwood Mac""#),
            expected
        );
        assert_eq!(
            parse_track(r#"title=Don't Stop, artist = "Fleetwood Mac""#),
            expected
        );
        assert_eq!(
            parse_track("StreamTitle = 'Fleetwood Mac - Don't Stop'; StreamUrl = '';"),
            expected
        );
    }

    #[test]
    fn parses_plain_artist_and_title() {
        assert_eq!(
            parse_track("Radiohead - Weird Fishes"),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
    }

    #[test]
    fn parses_classic_icy_with_apostrophe_in_title() {
        assert_eq!(
            parse_track("StreamTitle='Fleetwood Mac - Don't Stop';StreamUrl='';"),
            AudioTrackInfo::new(Some("Don't Stop".into()), Some("Fleetwood Mac".into()))
        );
    }

    #[test]
    fn parses_hls_separate_title_and_artist_with_comma_in_artist() {
        assert_eq!(
            parse_track(r#"title="EARFQUAKE",artist=Tyler, The Creator"#),
            AudioTrackInfo::new(Some("EARFQUAKE".into()), Some("Tyler, The Creator".into()))
        );
    }

    #[test]
    fn suppresses_triton_ad_cue_and_nested_iheart_blocks() {
        assert_eq!(
            parse_track(
                r#"StreamTitle=' - text="Spot Block End" amgTrackId="9876543" length="00:00:00"';"#
            ),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"TrackId="123" length="00:03:00""#),
            AudioTrackInfo::default()
        );
    }

    #[test]
    fn preserves_bare_equals_but_suppresses_quoted_key_soup() {
        assert_eq!(
            parse_track("Mariah Carey - E=MC²"),
            AudioTrackInfo::new(Some("E=MC²".into()), Some("Mariah Carey".into()))
        );
        assert_eq!(
            parse_track(r#"bad-key="value" - Song"#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"bad-key = "value" - Song"#),
            AudioTrackInfo::default()
        );
    }

    #[test]
    fn handles_leading_empty_artist_separator() {
        assert_eq!(
            parse_track(" - Orphan Title"),
            AudioTrackInfo::new(Some("Orphan Title".into()), None)
        );
    }

    #[test]
    fn suppresses_ad_cues_and_soup_with_trailing_separator() {
        assert_eq!(
            parse_track(r#"bad-key="value" - "#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"bad-key = 'value' - "#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"StreamTitle='TrackId="123" bad-key="456" - ';"#),
            AudioTrackInfo::default()
        );
        assert_eq!(parse_track("Spot Block End - "), AudioTrackInfo::default());
        assert_eq!(
            parse_track("Radiohead - "),
            AudioTrackInfo::new(None, Some("Radiohead".into()))
        );
    }

    #[test]
    fn suppresses_ad_cues_and_soup_in_hls_title_and_artist_fields() {
        assert_eq!(
            parse_track(r#"title="Spot Block End""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title="Spot Block Start",artist="""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"artist="Spot Block End""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title='bad-key="value"',artist="Station""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title="Song",artist='bad-key = "value"'"#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title='text="Spot Block End" amgTrackId="9876543"'"#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"artist='text="Spot Block End" amgTrackId="9876543"'"#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title="E=MC²",artist="Mariah Carey""#),
            AudioTrackInfo::new(Some("E=MC²".into()), Some("Mariah Carey".into()))
        );
    }

    #[test]
    fn inspects_nested_wire_blocks_in_artist_when_title_is_present() {
        assert_eq!(
            parse_track(r#"title="Live",artist="TrackId=123, length=00:00:00""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title="Live",artist="text=Spot Block End, amgTrackId=9876543""#),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track("TrackId=123, length=00:00:00 - Song"),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track(r#"title="Live",artist="StreamTitle=Radiohead - Weird Fishes""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
    }

    #[test]
    fn preserves_embedded_quote_before_equals_without_field_separator() {
        assert_eq!(
            parse_track("StreamTitle='Artist - Don't = Stop';StreamUrl='';"),
            AudioTrackInfo::new(Some("Don't = Stop".into()), Some("Artist".into()))
        );
        assert_eq!(
            parse_track("StreamTitle='Mariah Carey - It's=MC²';StreamUrl='';"),
            AudioTrackInfo::new(Some("It's=MC²".into()), Some("Mariah Carey".into()))
        );
        assert_eq!(
            parse_track("title='Rock'n=Roll',artist='The Band'"),
            AudioTrackInfo::new(Some("Rock'n=Roll".into()), Some("The Band".into()))
        );
    }

    #[test]
    fn preserves_leading_empty_artist_separator_in_unquoted_fields() {
        assert_eq!(
            parse_track("StreamTitle= - Orphan Title; StreamUrl=;"),
            AudioTrackInfo::new(Some("Orphan Title".into()), None)
        );
        assert_eq!(
            parse_track("StreamTitle =  - Orphan Title"),
            AudioTrackInfo::new(Some("Orphan Title".into()), None)
        );
        assert_eq!(
            parse_track("StreamTitle= - Spot Block End; StreamUrl=;"),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track("text= - Spot Block Start"),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track("StreamTitle= - text=Spot Block End, amgTrackId=9876543"),
            AudioTrackInfo::default()
        );
        assert_eq!(
            parse_track("title = Don't Stop, artist = Fleetwood Mac"),
            AudioTrackInfo::new(Some("Don't Stop".into()), Some("Fleetwood Mac".into()))
        );
        assert_eq!(
            parse_track("StreamTitle = Fleetwood Mac - Don't Stop; StreamUrl = ;"),
            AudioTrackInfo::new(Some("Don't Stop".into()), Some("Fleetwood Mac".into()))
        );
    }

    #[test]
    fn preserves_unquoted_fields_starting_with_a_quote() {
        assert_eq!(
            parse_track("title='74-'75,artist=The Connells"),
            AudioTrackInfo::new(Some("'74-'75".into()), Some("The Connells".into()))
        );
        assert_eq!(
            parse_track("artist='Til Tuesday,title=Voices Carry"),
            AudioTrackInfo::new(Some("Voices Carry".into()), Some("'Til Tuesday".into()))
        );
        assert_eq!(
            parse_track("title='Round Midnight, artist=Thelonious Monk"),
            AudioTrackInfo::new(
                Some("'Round Midnight".into()),
                Some("Thelonious Monk".into())
            )
        );
        assert_eq!(
            parse_track("title=Voices Carry,artist='Til Tuesday"),
            AudioTrackInfo::new(Some("Voices Carry".into()), Some("'Til Tuesday".into()))
        );
        assert_eq!(
            parse_track("StreamTitle='Round Midnight; StreamUrl=;"),
            AudioTrackInfo::new(Some("'Round Midnight".into()), None)
        );
        assert_eq!(
            parse_track(r#"title="Hello,artist=The Band"#),
            AudioTrackInfo::new(Some("\"Hello".into()), Some("The Band".into()))
        );
    }

    #[test]
    fn falls_through_blank_combined_fields_to_other_track_keys() {
        assert_eq!(
            parse_track(r#"text="",title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"StreamTitle='',title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"StreamTitle='   ';text="Radiohead - Weird Fishes""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        // Empty StreamTitle with no fallback track fields remains suppressed.
        assert_eq!(
            parse_track("StreamTitle='';StreamUrl='';"),
            AudioTrackInfo::default()
        );
        // Non-empty ad cue in text still suppresses the block even when title/artist are present.
        assert_eq!(
            parse_track(r#"text="Spot Block End",title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::default()
        );
    }

    #[test]
    fn falls_through_separator_only_combined_fields_to_other_track_keys() {
        assert_eq!(
            parse_track(r#"StreamTitle=' - ',title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"text=" - ",title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"StreamTitle='  -  ';text="Radiohead - Weird Fishes""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        // Separator-only StreamTitle with no fallback track fields remains suppressed.
        assert_eq!(
            parse_track("StreamTitle=' - ';StreamUrl='';"),
            AudioTrackInfo::default()
        );
        // Ad cues still suppress the block even when title/artist are present.
        assert_eq!(
            parse_track(r#"StreamTitle='Spot Block End',title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::default()
        );
    }

    #[test]
    fn treats_repeated_dash_placeholders_without_padding_as_blank() {
        let expected = AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()));
        for placeholder in ["- -", " - -", "- - ", "-\t-"] {
            assert_eq!(
                parse_track(&format!(
                    "StreamTitle='{placeholder}';title=\"Weird Fishes\",artist=\"Radiohead\""
                )),
                expected,
                "placeholder: {placeholder:?}"
            );
            assert_eq!(parse_track(placeholder), AudioTrackInfo::default());
        }
        assert_eq!(
            parse_track("StreamTitle=- -;title=Weird Fishes;artist=Radiohead"),
            expected
        );
        assert_eq!(
            parse_track("Band - - Song"),
            AudioTrackInfo::new(Some("- Song".into()), Some("Band".into()))
        );
    }

    #[test]
    fn falls_through_repeated_separator_combined_fields_to_other_track_keys() {
        assert_eq!(
            parse_track(r#"StreamTitle=' - - ',title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"text=" - - - ",title="Weird Fishes",artist="Radiohead""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        assert_eq!(
            parse_track(r#"StreamTitle=' - - ';text="Radiohead - Weird Fishes""#),
            AudioTrackInfo::new(Some("Weird Fishes".into()), Some("Radiohead".into()))
        );
        // Repeated-separator StreamTitle or bare value with no fallback remains suppressed.
        assert_eq!(
            parse_track("StreamTitle=' - - ';StreamUrl='';"),
            AudioTrackInfo::default()
        );
        assert_eq!(parse_track(" - - "), AudioTrackInfo::default());
        // A single literal dash without `" - "` stays intact.
        assert_eq!(
            parse_track("-"),
            AudioTrackInfo::new(Some("-".into()), None)
        );
    }
}
