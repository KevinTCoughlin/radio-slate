//! The four playlist body formats, read with bounded, linear scans.
//!
//! Ported from the browser extension's `playlist.ts`
//! (shoutkit-browser-extension#287, with #289's linear tag scans),
//! shoutkit-android#383 and smodr-winui3#58, so every client reads the same
//! files the same way.
//!
//! XML is not handed to an XML parser: no DTD is processed, only the five
//! predefined entities and numeric references are decoded, and comments are
//! skipped, so an XXE or billion-laughs body is just text. Each parser
//! returns raw entries; [`super::entries`] decides which of them may be
//! played. No regular expression runs over a body, and every scan moves
//! forward, so each parser is linear in the length of the body.
//!
//! Positions are byte offsets. Every literal searched for is ASCII, so a
//! match always falls on a character boundary. The tag limits
//! ([`MAX_ASX_ATTRIBUTES`], [`MAX_LOCATION_ATTRIBUTES`]) count bytes, which is
//! the extension's character count for ASCII attributes.

/// The playlist formats a station URL can point at instead of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaylistFormat {
    /// `[playlist]` with `FileN=` keys (SHOUTcast, Icecast, SomaFM).
    Pls,
    /// A plain list of URLs, extended (`#EXTM3U`) or not. Never HLS.
    M3u,
    /// XML Shareable Playlist Format: each track's `<location>`.
    Xspf,
    /// Windows Media metafile (`.asx`, `.wax`, `.wvx`): `<ref href>` and
    /// `<entryref href>`.
    Asx,
}

/// Characters a format is sniffed from, as in the extension.
pub const SNIFF_LENGTH: usize = 1024;
/// Most bytes between `<ref ` or `<entryref ` and its `>`.
pub const MAX_ASX_ATTRIBUTES: usize = 2000;
/// Most bytes between `<location` and its `>`.
pub const MAX_LOCATION_ATTRIBUTES: usize = 200;

const BOM: &str = "\u{feff}";

/// Real HLS, master or media playlist: a line that starts with an `#EXT-X-`
/// tag (any case) after spaces or tabs.
pub fn is_hls(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = skip_bom(text);
    while index < bytes.len() {
        let tag = skip_blanks(bytes, index, bytes.len());
        if has_literal(bytes, tag, b"#ext-x-") {
            return true;
        }
        match find_line_end(bytes, tag) {
            Some(end) => index = end + 1,
            None => return false,
        }
    }
    false
}

/// `FileN=` values from `[playlist]` (or a headerless playlist), ordered by N
/// and then by line. Keys are case-insensitive and blank values are skipped.
pub fn parse_pls(text: &str) -> Vec<String> {
    let mut found: Vec<(u32, usize, &str)> = Vec::new();
    for (line, range) in pls_lines(text).enumerate() {
        if let Some((number, value)) = pls_entry(text, range) {
            found.push((number, line, value));
        }
    }
    // Stable, and the line breaks ties, as in the extension.
    found.sort_by_key(|&(number, line, _)| (number, line));
    found
        .into_iter()
        .map(|(_, _, value)| value.to_string())
        .collect()
}

/// Plain and extended M3U: every line that is not blank or a `#` comment.
pub fn parse_m3u(text: &str) -> Vec<String> {
    lines(text)
        .map(|(start, end)| text[start..end].trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Each track's `<location>`, not the playlist's own (which says where the
/// list lives). An unclosed one ends the list.
pub fn parse_xspf(text: &str) -> Vec<String> {
    let body = strip_xml_comments(text);
    parse_xspf_stripped(&body)
}

fn parse_xspf_stripped(body: &str) -> Vec<String> {
    let bytes = body.as_bytes();
    let (mut cursor, limit) = match first_tag(bytes, b"<tracklist", 0, bytes.len()) {
        Some(open) => {
            let mut open_end = NextByte::new(b'>', bytes.len());
            let Some(end) = open_end.index_from(bytes, open + b"<tracklist".len()) else {
                return Vec::new();
            };
            if bytes[end - 1] == b'/' {
                return Vec::new();
            }
            let start = end + 1;
            let limit = next_close_tag(bytes, b"</tracklist", start)
                .map_or(bytes.len(), |(close_start, _)| close_start);
            (start, limit)
        }
        // A <playlist> without a <trackList> has no tracks; do not fall back to
        // scanning the playlist-level <location> element.
        None if first_tag(bytes, b"<playlist", 0, bytes.len()).is_some() => return Vec::new(),
        None => (0, bytes.len()),
    };
    let slice = &bytes[..limit];
    let mut tag_end = NextByte::new(b'>', limit);
    let mut urls = Vec::new();
    while let Some(content_start) = next_location_open(slice, cursor, &mut tag_end) {
        let Some((close_start, close_end)) = next_close_tag(slice, b"</location", content_start)
        else {
            break;
        };
        let url = unwrap_cdata(&body[content_start..close_start]);
        if !url.is_empty() {
            urls.push(url);
        }
        cursor = close_end;
    }
    urls
}

/// `<ref href>` and `<entryref href>` in document order; ASX names are not
/// case-sensitive. A tag ends at the first `>`, at most
/// [`MAX_ASX_ATTRIBUTES`] bytes on, and a tag start inside a matched tag is
/// skipped: the matches of the extension's
/// `/<(?:ref|entryref)\s([^>]{0,2000})>/gi`, found in one pass.
pub fn parse_asx(text: &str) -> Vec<String> {
    let body = strip_xml_comments(text);
    parse_asx_stripped(&body)
}

fn parse_asx_stripped(body: &str) -> Vec<String> {
    let bytes = body.as_bytes();
    let mut tag_end = NextByte::new(b'>', bytes.len());
    let mut urls = Vec::new();
    let mut search = 0;
    while let Some(attributes) = next_asx_attributes(bytes, search) {
        // No '>' from here on, so no later tag can close either.
        let Some(end) = tag_end.index_from(bytes, attributes) else {
            break;
        };
        if end - attributes > MAX_ASX_ATTRIBUTES {
            search = attributes;
            continue;
        }
        search = end + 1;
        if let Some(url) = href(body, attributes, end) {
            urls.push(url);
        }
    }
    urls
}

/// XML's five predefined entities and numeric references. Anything else,
/// including entities a DOCTYPE declares, is left as text: nothing is ever
/// loaded or expanded.
pub fn decode_xml_text(text: &str) -> String {
    decode_xml_cow(text).into_owned()
}

fn decode_xml_cow(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('&') {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    let mut rest = 0;
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        if bytes[index] == b'&'
            && let Some((decoded, end)) = reference(text, index)
        {
            output.push_str(&text[rest..index]);
            match decoded {
                Some(decoded) => output.push(decoded),
                None => output.push_str(&text[index..end]),
            }
            index = end;
            rest = end;
        } else {
            index += 1;
        }
    }
    output.push_str(&text[rest..]);
    std::borrow::Cow::Owned(output)
}

/// The format `text` is written in, read from the body alone: servers often
/// send a playlist under the wrong name. M3U when nothing else fits. A byte
/// order mark is dropped first.
pub fn sniff_format(text: &str) -> PlaylistFormat {
    sniff_format_with_xml(text).0
}

fn sniff_format_with_xml(text: &str) -> (PlaylistFormat, Option<std::borrow::Cow<'_, str>>) {
    let bytes = text.as_bytes();
    let start = skip_bom(text);
    let head_end = text[start..]
        .char_indices()
        .nth(SNIFF_LENGTH)
        .map_or(text.len(), |(offset, _)| start + offset);
    // Leading PLS comments can mention XML tags without changing the format.
    // Only match a complete header line, not a path that starts with it.
    let pls_head = lines(&text[..head_end])
        .filter(|&(_, end)| matches!(bytes.get(end), None | Some(b'\r' | b'\n')))
        .map(|(start, end)| text[start..end].trim())
        .find(|line| !line.is_empty() && !line.starts_with(';'));
    if pls_head.is_some_and(|line| line.eq_ignore_ascii_case("[playlist]")) {
        return (PlaylistFormat::Pls, None);
    }
    let head = text[start..head_end]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map_or(head_end, |(offset, _)| start + offset);
    if has_literal(bytes, head, b"#extm3u") && head + 7 <= head_end {
        return (PlaylistFormat::M3u, None);
    }
    // Like the XML parsers, ignore commented-out markup when choosing a format.
    let xml = strip_xml_comments(&text[start..]);
    let xml_head_end = xml
        .char_indices()
        .nth(SNIFF_LENGTH)
        .map_or(xml.len(), |(offset, _)| offset);
    let xml_bytes = xml.as_bytes();
    if first_tag(xml_bytes, b"<asx", 0, xml_head_end).is_some() {
        return (PlaylistFormat::Asx, Some(xml));
    }
    if first_tag(xml_bytes, b"<playlist", 0, xml_head_end).is_some() {
        return (PlaylistFormat::Xspf, Some(xml));
    }
    if has_pls_key_line(bytes, start) {
        return (PlaylistFormat::Pls, None);
    }
    if next_asx_attributes(xml_bytes, 0).is_some() {
        return (PlaylistFormat::Asx, Some(xml));
    }
    if first_tag(xml_bytes, b"<location", 0, xml_bytes.len()).is_some() {
        return (PlaylistFormat::Xspf, Some(xml));
    }
    (PlaylistFormat::M3u, None)
}

/// Sniff format and parse raw entries in one pass without stripping XML
/// comments twice.
pub(crate) fn sniff_and_parse(text: &str) -> (PlaylistFormat, bool, Vec<String>) {
    let (format, stripped_xml) = sniff_format_with_xml(text);
    if format == PlaylistFormat::M3u && is_hls(text) {
        return (PlaylistFormat::M3u, true, Vec::new());
    }
    let urls = match format {
        PlaylistFormat::Pls => parse_pls(text),
        PlaylistFormat::M3u => parse_m3u(text),
        PlaylistFormat::Xspf => match stripped_xml {
            Some(xml) => parse_xspf_stripped(&xml),
            None => parse_xspf(text),
        },
        PlaylistFormat::Asx => match stripped_xml {
            Some(xml) => parse_asx_stripped(&xml),
            None => parse_asx(text),
        },
    };
    (format, false, urls)
}

/// The raw entries of `text` read as `format`, before any URL rule applies.
pub fn parse(text: &str, format: PlaylistFormat) -> Vec<String> {
    match format {
        PlaylistFormat::Pls => parse_pls(text),
        PlaylistFormat::M3u => parse_m3u(text),
        PlaylistFormat::Xspf => parse_xspf(text),
        PlaylistFormat::Asx => parse_asx(text),
    }
}

/// The text without `<!-- … -->`, so a commented-out entry is not played.
/// Linear; an unclosed comment ends the text.
pub fn strip_xml_comments(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("<!--") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut output = String::with_capacity(text.len());
    let mut cursor = 0;
    while cursor < text.len() {
        let Some(open) = text[cursor..].find("<!--").map(|found| cursor + found) else {
            output.push_str(&text[cursor..]);
            break;
        };
        output.push_str(&text[cursor..open]);
        let Some(close) = text[open + 4..].find("-->").map(|found| open + 4 + found) else {
            break;
        };
        cursor = close + 3;
    }
    std::borrow::Cow::Owned(output)
}

// ── Scanning helpers ──────────────────────────────────────────────────────────

/// The ASCII white space a tag or key may contain: Java's and the regex
/// engines' ASCII `\s`.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn skip_bom(text: &str) -> usize {
    if text.starts_with(BOM) { BOM.len() } else { 0 }
}

fn skip_blanks(bytes: &[u8], mut index: usize, end: usize) -> usize {
    while index < end && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    index
}

fn skip_spaces(bytes: &[u8], mut index: usize, end: usize) -> usize {
    while index < end && is_space(bytes[index]) {
        index += 1;
    }
    index
}

/// Whether the ASCII `literal` (lowercase) is at `index`, ignoring ASCII case.
fn has_literal(bytes: &[u8], index: usize, literal: &[u8]) -> bool {
    bytes
        .get(index..index.saturating_add(literal.len()))
        .is_some_and(|slice| slice.eq_ignore_ascii_case(literal))
}

/// The first `literal` (lowercase ASCII) in `[start, end)`, ignoring ASCII
/// case. Linear: the literals are at most ten bytes.
fn index_of(bytes: &[u8], literal: &[u8], start: usize, end: usize) -> Option<usize> {
    let end = end.min(bytes.len());
    if start >= end || end - start < literal.len() {
        return None;
    }
    let first = literal[0];
    (start..=end - literal.len()).find(|&index| {
        bytes[index].to_ascii_lowercase() == first
            && bytes[index..index + literal.len()].eq_ignore_ascii_case(literal)
    })
}

/// The first `name` followed by white space, `>`, or `/>`, in `[start, end)`.
fn first_tag(bytes: &[u8], name: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut search = start;
    while let Some(open) = index_of(bytes, name, search, end) {
        let after = open + name.len();
        if after < end
            && (bytes[after] == b'>'
                || is_space(bytes[after])
                || (bytes[after] == b'/' && after + 1 < end && bytes[after + 1] == b'>'))
        {
            return Some(open);
        }
        search = open + 1;
    }
    None
}

fn find_line_end(bytes: &[u8], from: usize) -> Option<usize> {
    bytes[from..]
        .iter()
        .position(|&byte| byte == b'\r' || byte == b'\n')
        .map(|offset| from + offset)
}

/// Line ranges after a leading byte order mark, split at CRLF, CR or LF.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let bytes = text.as_bytes();
    let mut start = Some(skip_bom(text));
    std::iter::from_fn(move || {
        let line_start = start?;
        match find_line_end(bytes, line_start) {
            Some(end) => {
                let next = if bytes[end] == b'\r' && bytes.get(end + 1) == Some(&b'\n') {
                    end + 2
                } else {
                    end + 1
                };
                start = Some(next);
                Some((line_start, end))
            }
            None => {
                start = None;
                Some((line_start, bytes.len()))
            }
        }
    })
}

/// Lines inside the first `[playlist]` section, or all lines if the file has
/// no section headers. Both playback resolution and local import use this.
pub(crate) fn pls_lines(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let section = move |(start, end): (usize, usize)| {
        text[start..end].trim().strip_prefix('[')?.strip_suffix(']')
    };
    let mut ranges = lines(text);
    match ranges.find_map(section) {
        None => ranges = lines(text),
        Some(name) if !name.eq_ignore_ascii_case("playlist") => {
            // If no playlist section follows, this exhausts the iterator.
            let _ = ranges.find(|&range| {
                section(range).is_some_and(|name| name.eq_ignore_ascii_case("playlist"))
            });
        }
        Some(_) => {}
    }
    ranges.take_while(move |&range| section(range).is_none())
}

/// `^\s*file([1-9]\d{0,8})\s*=(.*)$` on one line: the number and the trimmed value.
fn pls_entry(text: &str, (start, end): (usize, usize)) -> Option<(u32, &str)> {
    let bytes = text.as_bytes();
    let key = skip_spaces(bytes, start, end);
    if key + 4 > end || !has_literal(bytes, key, b"file") {
        return None;
    }
    let digits_start = key + 4;
    let digits_end = pls_index_end(&bytes[..end], digits_start)?;
    let equals = skip_spaces(bytes, digits_end, end);
    if equals >= end || bytes[equals] != b'=' {
        return None;
    }
    let value = text[equals + 1..end].trim();
    if value.is_empty() {
        return None;
    }
    let number = text[digits_start..digits_end].parse().ok()?;
    Some((number, value))
}

/// End of a canonical one-based PLS index, capped at nine digits for playback.
fn pls_index_end(bytes: &[u8], start: usize) -> Option<usize> {
    if !matches!(bytes.get(start), Some(b'1'..=b'9')) {
        return None;
    }
    let mut end = start + 1;
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    (end - start <= 9).then_some(end)
}

/// A line matching `^[ \t]*file[1-9]\d{0,8}[ \t]*=` (any case).
fn has_pls_key_line(bytes: &[u8], start: usize) -> bool {
    let mut search = start;
    while let Some(key) = index_of(bytes, b"file", search, bytes.len()) {
        search = key + 1;
        let mut line_start = key;
        while line_start > start && matches!(bytes[line_start - 1], b' ' | b'\t') {
            line_start -= 1;
        }
        if line_start != start && !matches!(bytes[line_start - 1], b'\r' | b'\n') {
            continue;
        }
        let Some(digits_end) = pls_index_end(bytes, key + 4) else {
            continue;
        };
        let equals = skip_blanks(bytes, digits_end, bytes.len());
        if equals < bytes.len() && bytes[equals] == b'=' {
            return true;
        }
    }
    false
}

/// Just past the `>` of the next non-self-closing `<location>` open tag at or
/// after `start`, without rescanning from every `<location `.
fn next_location_open(bytes: &[u8], start: usize, tag_end: &mut NextByte) -> Option<usize> {
    let mut search = start;
    while let Some(open) = index_of(bytes, b"<location", search, bytes.len()) {
        let after = open + 9;
        // No '>' from here on, so no later tag can close either.
        let end = tag_end.index_from(bytes, after)?;
        if end == after {
            return Some(end + 1);
        }
        if is_space(bytes[after]) && end - (after + 1) <= MAX_LOCATION_ATTRIBUTES {
            if bytes[end - 1] != b'/' {
                return Some(end + 1);
            }
            // An empty element has no text or closing tag to scan for.
            search = end + 1;
        } else {
            search = after;
        }
    }
    None
}

/// The next closing `tag` (such as `</location` or `</tracklist`) followed by
/// optional ASCII white space and `>`, at or after `start`, as its start and
/// its end.
fn next_close_tag(bytes: &[u8], tag: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut search = start;
    while let Some(close) = index_of(bytes, tag, search, bytes.len()) {
        let end = skip_spaces(bytes, close + tag.len(), bytes.len());
        if end < bytes.len() && bytes[end] == b'>' {
            return Some((close, end + 1));
        }
        search = end;
    }
    None
}

/// Where the attributes of the next `<ref ` or `<entryref ` start.
fn next_asx_attributes(bytes: &[u8], start: usize) -> Option<usize> {
    let mut search = start;
    while search < bytes.len() {
        let open = search + bytes[search..].iter().position(|&byte| byte == b'<')?;
        for name in [&b"ref"[..], &b"entryref"[..]] {
            let space = open + 1 + name.len();
            if has_literal(bytes, open + 1, name) && space < bytes.len() && is_space(bytes[space]) {
                return Some(space + 1);
            }
        }
        search = open + 1;
    }
    None
}

/// `(?:^|\s)href\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))` in one tag's
/// attributes `[start, end)`, decoded and trimmed.
fn href(body: &str, start: usize, end: usize) -> Option<String> {
    let bytes = body.as_bytes();
    let mut double_quote = NextByte::new(b'"', end);
    let mut single_quote = NextByte::new(b'\'', end);
    let mut search = start;
    while let Some(name) = index_of(bytes, b"href", search, end) {
        search = name + 1;
        if name != start && !is_space(bytes[name - 1]) {
            continue;
        }
        let equals = skip_spaces(bytes, name + 4, end);
        if equals >= end || bytes[equals] != b'=' {
            continue;
        }
        let value = skip_spaces(bytes, equals + 1, end);
        let Some((value_start, value_end)) =
            attribute_value(bytes, value, end, &mut double_quote, &mut single_quote)
        else {
            continue;
        };
        let url = decode_xml_cow(&body[value_start..value_end]);
        let url = url.trim();
        return (!url.is_empty()).then(|| url.to_string());
    }
    None
}

fn attribute_value(
    bytes: &[u8],
    start: usize,
    end: usize,
    double_quote: &mut NextByte,
    single_quote: &mut NextByte,
) -> Option<(usize, usize)> {
    if start >= end {
        return None;
    }
    match bytes[start] {
        b'"' => double_quote
            .index_from(bytes, start + 1)
            .map(|close| (start + 1, close)),
        b'\'' => single_quote
            .index_from(bytes, start + 1)
            .map(|close| (start + 1, close)),
        _ => {
            let mut stop = start;
            while stop < end
                && !is_space(bytes[stop])
                && !matches!(bytes[stop], b'"' | b'\'' | b'>')
            {
                stop += 1;
            }
            (stop > start).then_some((start, stop))
        }
    }
}

/// A `<location>`'s text: the trimmed inside of a CDATA section as it is, or
/// anything else with its references decoded and trimmed.
fn unwrap_cdata(text: &str) -> String {
    let trimmed = text.trim();
    // Case-sensitive, as XML is.
    match trimmed
        .strip_prefix("<![CDATA[")
        .and_then(|inner| inner.strip_suffix("]]>"))
    {
        Some(inner) => inner.trim().to_string(),
        None => decode_xml_cow(trimmed).trim().to_string(),
    }
}

/// `&(#x[0-9a-f]{1,6}|#[0-9]{1,7}|[a-z]{2,4});` at `index`, ignoring case:
/// what it decodes to (`None` when it names nothing, so it stays as text)
/// and where it ends.
fn reference(text: &str, index: usize) -> Option<(Option<char>, usize)> {
    let bytes = text.as_bytes();
    let numeric = bytes.get(index + 1) == Some(&b'#');
    let hex = numeric && matches!(bytes.get(index + 2), Some(b'x' | b'X'));
    let name_start = if hex {
        index + 3
    } else if numeric {
        index + 2
    } else {
        index + 1
    };
    let mut name_end = name_start;
    // Seven characters is the longest a reference may have, so this never
    // runs far.
    while name_end < bytes.len() && name_end - name_start <= 7 {
        let byte = bytes[name_end];
        let accepted = if hex {
            byte.is_ascii_hexdigit()
        } else if numeric {
            byte.is_ascii_digit()
        } else {
            byte.is_ascii_alphabetic()
        };
        if !accepted {
            break;
        }
        name_end += 1;
    }
    let length = name_end - name_start;
    let allowed = if hex {
        (1..=6).contains(&length)
    } else if numeric {
        (1..=7).contains(&length)
    } else {
        (2..=4).contains(&length)
    };
    if !allowed || bytes.get(name_end) != Some(&b';') {
        return None;
    }
    let name = &text[name_start..name_end];
    let decoded = if numeric {
        u32::from_str_radix(name, if hex { 16 } else { 10 })
            .ok()
            .filter(|&code| code >= 1)
            .and_then(char::from_u32)
    } else {
        match name.to_ascii_lowercase().as_str() {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => None,
        }
    };
    Some((decoded, name_end + 1))
}

/// The next occurrence of one byte at or after a position that only moves
/// forward, remembered so that many tag starts sharing one `>` (or one quote)
/// find it once: the scans stay linear.
struct NextByte {
    value: u8,
    end: usize,
    /// `None` before the first search; `Some(None)` once none is left.
    found: Option<Option<usize>>,
}

impl NextByte {
    fn new(value: u8, end: usize) -> Self {
        Self {
            value,
            end,
            found: None,
        }
    }

    fn index_from(&mut self, bytes: &[u8], start: usize) -> Option<usize> {
        match self.found {
            Some(None) => return None,
            Some(Some(found)) if found >= start => return Some(found),
            _ => {}
        }
        let end = self.end.min(bytes.len());
        let found = if start >= end {
            None
        } else {
            bytes[start..end]
                .iter()
                .position(|&byte| byte == self.value)
                .map(|offset| start + offset)
        };
        self.found = Some(found);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_at_crlf_cr_and_lf_after_a_bom() {
        let text = "\u{feff}a\r\nb\rc\nd";
        let got: Vec<&str> = lines(text).map(|(s, e)| &text[s..e]).collect();
        assert_eq!(got, ["a", "b", "c", "d"]);
        let got: Vec<&str> = lines("x\n").map(|(s, e)| &"x\n"[s..e]).collect();
        assert_eq!(got, ["x", ""]);
    }

    #[test]
    fn index_of_ignores_ascii_case_only() {
        assert_eq!(index_of(b"xx<LoCaTiOn>", b"<location", 0, 12), Some(2));
        assert_eq!(index_of(b"<locatio", b"<location", 0, 8), None);
        assert_eq!(index_of(b"abc", b"b", 2, 3), None);
    }

    #[test]
    fn next_byte_remembers_a_forward_answer() {
        let bytes = b"a>b>c";
        let mut next = NextByte::new(b'>', bytes.len());
        assert_eq!(next.index_from(bytes, 0), Some(1));
        assert_eq!(next.index_from(bytes, 1), Some(1));
        assert_eq!(next.index_from(bytes, 2), Some(3));
        assert_eq!(next.index_from(bytes, 4), None);
        assert_eq!(next.index_from(bytes, 4), None);
    }

    #[test]
    fn references_decode_or_stay_as_text() {
        assert_eq!(decode_xml_text("&AMP;&Apos;"), "&'");
        assert_eq!(
            decode_xml_text("&#x110000;&#1114111;"),
            "&#x110000;\u{10FFFF}"
        );
        assert_eq!(decode_xml_text("&#;&x;&;&"), "&#;&x;&;&");
        assert_eq!(decode_xml_text("é&amp;é"), "é&é");
    }

    #[test]
    fn sniff_reads_the_head_only_for_leading_markers() {
        let padded = format!("{}[playlist]", " ".repeat(SNIFF_LENGTH));
        // Past the head, [playlist] is not a marker, and nothing else fits.
        assert_eq!(sniff_format(&padded), PlaylistFormat::M3u);
        let late_location = format!("{}<location>", "x".repeat(4000));
        assert_eq!(sniff_format(&late_location), PlaylistFormat::Xspf);
    }
}
