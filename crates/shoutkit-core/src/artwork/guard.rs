//! Rejects 2xx HTTP artwork responses that are actually HTML web pages
//! (maintenance pages, parked domains) before caching or image decoding.
//!
//! Ported from ShoutKit Android's `WebPageArtworkGuard.kt`.

const HTML_MIME_TYPES: &[&str] = &["text/html", "application/xhtml+xml"];
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// Return `true` when `mime_type` or the leading bytes of the body (`head`,
/// 64 bytes is plenty) indicate an HTML document rather than an image.
///
/// Deliberately narrow: radio-browser favicons frequently arrive as
/// `application/octet-stream`, `text/plain`, or untyped.
pub fn is_web_page(mime_type: Option<&str>, head: &[u8]) -> bool {
    if let Some(mime) = mime_type {
        let base = mime.split(';').next().unwrap_or(mime).trim();
        if HTML_MIME_TYPES
            .iter()
            .any(|html| base.eq_ignore_ascii_case(html))
        {
            return true;
        }
    }

    let bytes = head.strip_prefix(UTF8_BOM).unwrap_or(head);
    let window = &bytes[..bytes.len().min(256)];
    let trimmed = strip_xml_prolog(strip_leading_comments(strip_leading_ws(window)));

    starts_html_doctype(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"<html"))
}

/// Match `<!doctype <ws> html` with any amount or kind of whitespace between
/// `<!doctype` and `html`, and a tag boundary (or end of `head`) after `html`.
fn starts_html_doctype(bytes: &[u8]) -> bool {
    let Some(rest) = bytes
        .get(..9)
        .filter(|head| head.eq_ignore_ascii_case(b"<!doctype"))
        .map(|_| &bytes[9..])
    else {
        return false;
    };
    let after_ws = strip_leading_ws(rest);
    after_ws.len() < rest.len()
        && after_ws
            .get(..4)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"html"))
        && after_ws
            .get(4)
            .is_none_or(|&b| b == b'>' || char::from(b).is_whitespace())
}

/// Skip leading bytes matching `char::from(b).is_whitespace()` (ASCII
/// whitespace plus Latin-1 `0x85` NEL and `0xA0` NBSP) without allocating.
fn strip_leading_ws(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&b| !char::from(b).is_whitespace())
        .unwrap_or(bytes.len());
    &bytes[start..]
}

/// Skip leading HTML/XML comments (`<!-- ... -->`) and following whitespace.
fn strip_leading_comments(mut rest: &[u8]) -> &[u8] {
    while let Some(after_open) = rest.strip_prefix(b"<!--") {
        let Some(comment_end) = after_open.windows(3).position(|tri| tri == b"-->") else {
            break;
        };
        rest = strip_leading_ws(&after_open[comment_end + 3..]);
    }
    rest
}

/// Skip an optional leading `<?xml ...?>` declaration plus any following
/// whitespace and XML comments (`<!-- ... -->`) so XHTML/HTML documents with
/// an XML prolog and leading comments are still caught by [`is_web_page`].
/// Does not skip `<?xml-stylesheet ...?>` or other PIs.
fn strip_xml_prolog(bytes: &[u8]) -> &[u8] {
    let has_xml_pi = bytes.get(..6).is_some_and(|head| {
        head[..5].eq_ignore_ascii_case(b"<?xml") && char::from(head[5]).is_whitespace()
    });
    if !has_xml_pi {
        return bytes;
    }
    let Some(end) = bytes[6..].windows(2).position(|pair| pair == b"?>") else {
        return bytes;
    };
    strip_leading_comments(strip_leading_ws(&bytes[6 + end + 2..]))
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

/// Like [`detect_image`], moving `bytes` without copying when it is already a
/// directly supported image format.
#[must_use]
pub fn detect_image_owned(bytes: Vec<u8>) -> Option<(ImageKind, Vec<u8>)> {
    if bytes.is_empty() || is_web_page(None, &bytes) {
        return None;
    }
    if let Some(kind) = sniff_image_format(&bytes) {
        return Some((kind, bytes));
    }
    extract_ico_png(&bytes).map(|png| (ImageKind::Png, png))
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
    let prefix = valid.trim_start().as_bytes();
    let root = strip_xml_prolog(strip_leading_comments(prefix));
    let starts_ascii_ci = |bytes: &[u8], tag: &[u8]| {
        bytes
            .get(..tag.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(tag))
    };
    let is_svg_tag = starts_ascii_ci(root, b"<svg")
        && root
            .get(4)
            .is_some_and(|&b| b == b'>' || b == b'/' || char::from(b).is_whitespace());
    let is_svg_doctype = starts_ascii_ci(root, b"<!doctype svg")
        && root
            .get(13)
            .is_some_and(|&b| b == b'>' || b == b'[' || char::from(b).is_whitespace());
    if is_svg_tag || is_svg_doctype {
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

    #[test]
    fn rejects_xhtml_and_html_documents_after_xml_prolog() {
        for body in [
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html><html><svg></svg></html>"
                .as_slice(),
            b"<?xml version=\"1.0\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><svg></svg></html>"
                .as_slice(),
            b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>  <!DOCTYPE html><html><svg/></html>"
                .as_slice(),
        ] {
            assert!(
                is_web_page(Some("application/octet-stream"), body),
                "expected XML-prolog HTML/XHTML to be rejected: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image(body).is_none(),
                "XML-prolog HTML/XHTML with inline <svg> must not be detected as SVG: {:?}",
                String::from_utf8_lossy(body)
            );
        }

        // Valid XML-prolog SVG must continue to be accepted.
        let valid_svg =
            br#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
        assert!(!is_web_page(Some("image/svg+xml"), valid_svg));
        assert_eq!(
            detect_image(valid_svg).map(|(kind, _)| kind),
            Some(ImageKind::Svg)
        );
    }

    #[test]
    fn rejects_xhtml_and_html_with_comments_after_xml_prolog() {
        for body in [
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- generated -->\n<!DOCTYPE html><html><svg></svg></html>"
                .as_slice(),
            b"<?xml version=\"1.0\"?><!-- a --><!-- b -->  <html xmlns=\"http://www.w3.org/1999/xhtml\"><svg/></html>"
                .as_slice(),
            b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- notice -->\n<HTML><svg></svg></HTML>"
                .as_slice(),
        ] {
            assert!(
                is_web_page(Some("application/octet-stream"), body),
                "expected XML-prolog HTML/XHTML with leading comment to be rejected: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image(body).is_none(),
                "XML-prolog HTML/XHTML with leading comment and inline <svg> must not be detected as SVG: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image_owned(body.to_vec()).is_none(),
                "detect_image_owned must reject XML-prolog HTML/XHTML with leading comment: {:?}",
                String::from_utf8_lossy(body)
            );
        }

        // Valid XML-prolog SVG preceded by XML comments must continue to be accepted.
        let valid_svg = br#"<?xml version="1.0" encoding="UTF-8"?><!-- Generator: Test --><svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
        assert!(!is_web_page(Some("image/svg+xml"), valid_svg));
        assert_eq!(
            detect_image(valid_svg).map(|(kind, _)| kind),
            Some(ImageKind::Svg)
        );

        // Unclosed comment must not panic or misclassify as HTML.
        let unclosed = b"<?xml version=\"1.0\"?><!-- <!DOCTYPE html><svg></svg>";
        assert!(!is_web_page(Some("application/octet-stream"), unclosed));
    }

    #[test]
    fn rejects_html_documents_preceded_by_comments_without_xml_prolog() {
        for body in [
            b"<!-- proxy error page -->\n<!DOCTYPE html><html><body>503</body></html>".as_slice(),
            b"<!-- a --><!-- b -->  <html lang=\"en\"><body>down</body></html>".as_slice(),
            b"\xEF\xBB\xBF<!-- notice -->\n<HTML><body>parked</body></HTML>".as_slice(),
        ] {
            assert!(
                is_web_page(Some("application/octet-stream"), body),
                "expected HTML preceded by comments to be rejected: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image(body).is_none(),
                "HTML preceded by comments must not be detected as an image: {:?}",
                String::from_utf8_lossy(body)
            );
        }

        // Unclosed comment must not panic or misclassify as HTML.
        let unclosed = b"<!-- <!DOCTYPE html><html></html>";
        assert!(!is_web_page(Some("application/octet-stream"), unclosed));
    }

    #[test]
    fn rejects_html_documents_with_comments_before_xml_prolog() {
        for body in [
            b"<!-- notice -->\n<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html><html><svg></svg></html>"
                .as_slice(),
            b"<!-- a --><!-- b --><?xml version=\"1.0\"?><!-- c -->  <html xmlns=\"http://www.w3.org/1999/xhtml\"><svg/></html>"
                .as_slice(),
            b"\xEF\xBB\xBF<!-- proxy -->\n<?xml version=\"1.0\"?>\n<HTML><svg></svg></HTML>"
                .as_slice(),
        ] {
            assert!(
                is_web_page(Some("application/octet-stream"), body),
                "expected HTML with comments before XML prolog to be rejected: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image(body).is_none(),
                "HTML with comments before XML prolog must not be detected as an image: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image_owned(body.to_vec()).is_none(),
                "detect_image_owned must reject HTML with comments before XML prolog: {:?}",
                String::from_utf8_lossy(body)
            );
        }

        // Valid SVG preceded by comment + XML prolog is not classified as a web page.
        let svg_with_comment_before_prolog =
            br#"<!-- note --><?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
        assert!(!is_web_page(
            Some("image/svg+xml"),
            svg_with_comment_before_prolog
        ));
    }

    #[test]
    fn sniff_svg_requires_svg_root_instead_of_any_xml_with_inline_svg() {
        for not_svg in [
            br#"<?xml-stylesheet type="text/xsl" href="style.xsl"?><!DOCTYPE html><html><svg></svg></html>"#.as_slice(),
            br#"<?xml version="1.0"?><?xml-stylesheet type="text/xsl" href="style.xsl"?><!DOCTYPE html><html><svg></svg></html>"#.as_slice(),
            br#"<?xml version="1.0"?><rss><channel><item><description><svg/></description></item></channel></rss>"#.as_slice(),
        ] {
            assert_eq!(
                detect_image(not_svg),
                None,
                "non-SVG XML/HTML document must not be detected as SVG: {:?}",
                String::from_utf8_lossy(not_svg)
            );
            assert_eq!(
                detect_image_owned(not_svg.to_vec()),
                None,
                "detect_image_owned must reject non-SVG XML/HTML document: {:?}",
                String::from_utf8_lossy(not_svg)
            );
        }

        for valid_svg in [
            br#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg"></svg>"#.as_slice(),
            br#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg></svg>"#.as_slice(),
            br#"<!-- note --><?xml version="1.0" encoding="UTF-8"?><!-- gen --><svg xmlns="http://www.w3.org/2000/svg"></svg>"#.as_slice(),
        ] {
            assert_eq!(
                detect_image(valid_svg).map(|(kind, _)| kind),
                Some(ImageKind::Svg),
                "valid SVG must be detected: {:?}",
                String::from_utf8_lossy(valid_svg)
            );
        }
    }

    #[test]
    fn sniff_svg_requires_tag_boundary_after_svg_name() {
        for not_svg in [
            b"<svgviewer><title>error</title></svgviewer>".as_slice(),
            b"<svg-error>503</svg-error>".as_slice(),
            b"<?xml version=\"1.0\"?><svgx/>".as_slice(),
            b"<svg_meta/>".as_slice(),
            b"<svg".as_slice(),
        ] {
            assert_eq!(
                detect_image(not_svg),
                None,
                "non-SVG element starting with '<svg' must not be detected as SVG: {:?}",
                String::from_utf8_lossy(not_svg)
            );
            assert_eq!(
                detect_image_owned(not_svg.to_vec()),
                None,
                "detect_image_owned must reject non-SVG element starting with '<svg': {:?}",
                String::from_utf8_lossy(not_svg)
            );
        }

        for valid_svg in [
            b"<svg>".as_slice(),
            b"<svg/>".as_slice(),
            b"<svg\nxmlns=\"http://www.w3.org/2000/svg\"></svg>".as_slice(),
            b"<SVG viewBox=\"0 0 10 10\"></SVG>".as_slice(),
        ] {
            assert_eq!(
                detect_image(valid_svg).map(|(kind, _)| kind),
                Some(ImageKind::Svg),
                "valid SVG open tag must be detected: {:?}",
                String::from_utf8_lossy(valid_svg)
            );
        }
    }

    #[test]
    fn rejects_html_doctype_with_varied_whitespace() {
        for body in [
            b"<!DOCTYPE\thtml><html><body>503</body></html>".as_slice(),
            b"<!DOCTYPE\nhtml><html><body>parked</body></html>".as_slice(),
            b"<!doctype  HTML><html><svg></svg></html>".as_slice(),
            b"<?xml version=\"1.0\"?><!-- note --><!DOCTYPE\r\nhtml><html></html>".as_slice(),
            b"<!DOCTYPE html".as_slice(),
        ] {
            assert!(
                is_web_page(Some("application/octet-stream"), body),
                "expected HTML doctype with varied whitespace to be rejected: {:?}",
                String::from_utf8_lossy(body)
            );
            assert!(
                detect_image(body).is_none(),
                "HTML doctype with varied whitespace must not be detected as image: {:?}",
                String::from_utf8_lossy(body)
            );
        }

        assert!(!is_web_page(
            Some("application/octet-stream"),
            b"<!DOCTYPE htmlx>"
        ));
        assert!(!is_web_page(
            Some("image/svg+xml"),
            b"<!DOCTYPE\nsvg><svg></svg>"
        ));
    }
}
