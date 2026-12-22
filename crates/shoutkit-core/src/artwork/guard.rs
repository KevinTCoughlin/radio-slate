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

#[cfg(test)]
mod tests {
    use super::*;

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
}
