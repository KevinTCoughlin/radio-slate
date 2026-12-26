//! Rejects 2xx HTTP artwork responses that are actually HTML web pages
//! (maintenance pages, parked domains) before caching or image decoding.
//!
//! Ported from ShoutKit Android's `WebPageArtworkGuard.kt`.

const HTML_MIME_TYPES: &[&str] = &["text/html", "application/xhtml+xml"];
const HTML_PREFIXES: &[&str] = &["<!doctype html", "<html"];
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// Return `true` when `mime_type` or the leading bytes of the body (`head`,
/// 64 bytes is plenty) indicate an HTML document rather than an image.
///
/// Deliberately narrow: radio-browser favicons frequently arrive as
/// `application/octet-stream`, `text/plain`, or untyped.
pub fn is_web_page(mime_type: Option<&str>, head: &[u8]) -> bool {
    if let Some(mime) = mime_type {
        let base = mime.split(';').next().unwrap_or(mime).trim().to_lowercase();
        if HTML_MIME_TYPES.contains(&base.as_str()) {
            return true;
        }
    }

    let bytes = head.strip_prefix(UTF8_BOM).unwrap_or(head);
    let prefix: String = bytes
        .iter()
        .take(64)
        .map(|&b| char::from(b))
        .collect::<String>()
        .trim_start()
        .to_ascii_lowercase();

    HTML_PREFIXES.iter().any(|tag| prefix.starts_with(tag))
}

/// Canonical image formats recognized across desktop & mobile artwork loaders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageKind {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Svg,
}

/// Inspect `bytes` for a supported image format, rejecting HTML error/parked
/// pages first. For `.ico` containers, extracts the largest embedded PNG frame.
#[must_use]
pub fn detect_image(bytes: &[u8]) -> Option<(ImageKind, Vec<u8>)> {
    if bytes.is_empty() || is_web_page(None, bytes) {
        return None;
    }
    if let Some(kind) = sniff_image_format(bytes) {
        return Some((kind, bytes.to_vec()));
    }
    extract_ico_png(bytes).map(|png| (ImageKind::Png, png))
}

/// Extract the largest embedded PNG frame from a Windows `.ico` container.
#[must_use]
pub fn extract_ico_png(bytes: &[u8]) -> Option<Vec<u8>> {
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

#[must_use]
pub fn sniff_image_format(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageKind::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageKind::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageKind::Webp);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageKind::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageKind::Bmp);
    }
    let head = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let window = &head[..head.len().min(256)];
    let valid = match std::str::from_utf8(window) {
        Ok(text) => text,
        // Truncating at 256 bytes can split a multi-byte UTF-8 character;
        // accept the valid prefix before the split while still rejecting
        // genuinely malformed UTF-8 or a truncated short input.
        Err(err) if head.len() > window.len() && err.error_len().is_none() => {
            std::str::from_utf8(&window[..err.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    let prefix = valid.trim_start().to_ascii_lowercase();
    if prefix.starts_with("<svg") || (prefix.starts_with("<?xml") && prefix.contains("<svg")) {
        return Some(ImageKind::Svg);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_formats_extracts_ico_and_rejects_html() {
        assert!(detect_image(b"<!DOCTYPE html><html>hi</html>").is_none());
        assert!(detect_image(b"random garbage").is_none());
        assert_eq!(
            detect_image(b"\x89PNG\r\n\x1a\nrest").map(|(k, _)| k),
            Some(ImageKind::Png)
        );
        assert_eq!(
            detect_image(b"\xFF\xD8\xFF\xE0rest").map(|(k, _)| k),
            Some(ImageKind::Jpeg)
        );
        assert_eq!(
            detect_image(b"RIFF\x00\x00\x00\x00WEBPdata").map(|(k, _)| k),
            Some(ImageKind::Webp)
        );
        assert_eq!(
            detect_image(b"<svg viewBox=\"0 0 10 10\"></svg>").map(|(k, _)| k),
            Some(ImageKind::Svg)
        );

        let png_payload = b"\x89PNG\r\n\x1a\npayload";
        let mut ico = vec![0, 0, 1, 0, 1, 0];
        ico.extend_from_slice(&[32, 32, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(png_payload.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(22u32).to_le_bytes());
        ico.extend_from_slice(png_payload);
        assert_eq!(
            detect_image(&ico),
            Some((ImageKind::Png, png_payload.to_vec()))
        );
    }

    #[test]
    fn rejects_html_mime_types_and_html_bodies() {
        assert!(is_web_page(Some("text/html; charset=utf-8"), b"anything"));
        assert!(is_web_page(Some("application/xhtml+xml"), b""));
        assert!(is_web_page(None, b"  <!DOCTYPE html><html>"));
        assert!(is_web_page(
            Some("application/octet-stream"),
            b"\xEF\xBB\xBF\n<HTML lang=\"en\">"
        ));
    }

    #[test]
    fn allows_images_and_untyped_or_svg_bodies() {
        assert!(!is_web_page(Some("image/png"), b"\x89PNG\r\n\x1a\n"));
        assert!(!is_web_page(
            Some("application/octet-stream"),
            b"\xFF\xD8\xFF\xE0"
        ));
        assert!(!is_web_page(
            Some("text/plain"),
            b"<svg viewBox=\"0 0 24 24\">"
        ));
    }

    #[test]
    fn sniffs_utf8_svg_when_multibyte_char_straddles_256_byte_window() {
        // Place a 3-byte UTF-8 em-dash ('—') at byte index 255..258 so slicing
        // at byte 256 cuts right through the middle of the character.
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"><!-- ");
        svg.push_str(&"a".repeat(255 - svg.len()));
        svg.push('—');
        svg.push_str(" --><rect width=\"10\" height=\"10\"/></svg>");
        assert!(svg.len() > 256);
        assert!(!svg.is_char_boundary(256));

        assert_eq!(
            detect_image(svg.as_bytes()).map(|(kind, _)| kind),
            Some(ImageKind::Svg)
        );

        // XML-prolog SVG with a UTF-8 BOM and a 4-byte emoji straddling byte 256.
        let mut xml_svg = Vec::from(UTF8_BOM);
        let mut body = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?><svg><!-- ");
        body.push_str(&"b".repeat(254 - body.len()));
        body.push('🎵');
        body.push_str(" --></svg>");
        assert!(!body.is_char_boundary(256));
        xml_svg.extend_from_slice(body.as_bytes());
        assert_eq!(
            detect_image(&xml_svg).map(|(kind, _)| kind),
            Some(ImageKind::Svg)
        );

        // Genuinely invalid UTF-8 bytes or a short truncated sequence must still be rejected.
        let mut invalid = b"<svg><!-- ".to_vec();
        invalid.extend_from_slice(&[0xFF, 0xFE]);
        invalid.extend_from_slice(&vec![b'x'; 300]);
        assert!(detect_image(&invalid).is_none());

        let short_truncated = b"<svg><!-- \xE2\x80";
        assert!(detect_image(short_truncated).is_none());
    }
}
