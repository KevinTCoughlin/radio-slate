//! Text and URLs as they may be shown or logged.
//!
//! A station URL can carry a secret: `user:pass@` in the authority, a
//! `?token=` query, or a key as a path segment. Anything that leaves the
//! library file, such as the MPRIS `xesam:url`, a warning or an error,
//! shows [`redact_url`] instead. The rule is shared with the other ShoutKit
//! clients (shoutkit#328, shoutkit-android#384, podr#233).

/// What a dropped path segment is replaced with.
const HIDDEN: &str = "…";

/// `url` without its secrets: the scheme, the host and the port, then the
/// path with any segment that looks like a key replaced by `…`. The
/// userinfo, the query and the fragment are dropped.
///
/// It reads the text as it is, without parsing it as a URL, so it also
/// works on the malformed URLs that import warnings name. Text without a
/// `scheme://` is read as a path.
pub fn redact_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    redact_url_into(url, &mut out);
    out
}

fn redact_url_into(url: &str, out: &mut String) {
    let url = url.trim();
    let start_len = out.len();
    let rest = match url.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => {
            let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
            let (authority, rest) = rest.split_at(end);
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            // No real host has these; a malformed one is not shown.
            let host_port = if host_port.contains([';', '=']) || may_hold_password(authority, rest)
            {
                HIDDEN
            } else {
                host_port
            };
            for b in scheme.bytes() {
                out.push(char::from(b.to_ascii_lowercase()));
            }
            out.push_str("://");
            out.push_str(host_port);
            rest
        }
        _ => url,
    };
    // Trimmed first, so the last segment is judged as it will be shown.
    let path = rest.split(['?', '#']).next().unwrap_or("").trim_end();
    let mut first = true;
    for segment in path.split(['/', '\\']) {
        if !first {
            out.push('/');
        }
        first = false;
        out.push_str(if looks_secret(segment) {
            HIDDEN
        } else {
            segment
        });
    }
    // What was trimmed off the input may now end the output.
    let trimmed_len = out[start_len..].trim_end().len();
    out.truncate(start_len + trimmed_len);
}

/// Whether the authority may really be `user:password`, cut short by a slash
/// in the password: its port is not digits, or it has no `@` of its own and
/// the path after it does. A colon inside an IPv6 literal (`[::1]`) is not a
/// port separator.
fn may_hold_password(authority: &str, rest: &str) -> bool {
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let Some((_, port)) = host_port.rsplit_once(':') else {
        return false;
    };
    let path = rest.split(['?', '#']).next().unwrap_or("");
    !port.contains(']')
        && (!port.bytes().all(|b| b.is_ascii_digit())
            || (!authority.contains('@') && path.contains('@')))
}

fn is_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Whether a path segment may be a key: it holds `@`, `:`, `;` or `=` (a
/// login, or a parameter such as `;jsessionid=`), a UUID or other run of
/// 32 hex digits, or a run of 16 or more letters and digits with both in
/// it. Words such as `groovesalad-128-mp3` or `kexp128.mp3` are kept.
fn looks_secret(segment: &str) -> bool {
    if segment.contains(['@', ':', ';', '=']) {
        return true;
    }
    if segment.len() < 16 {
        return false;
    }
    let mut hex_count = 0usize;
    let mut all_hex_or_sep = true;
    for c in segment.chars() {
        if c.is_ascii_hexdigit() {
            hex_count += 1;
        } else if !matches!(c, '-' | '.') {
            all_hex_or_sep = false;
        }
    }
    if hex_count >= 32 && all_hex_or_sep {
        return true;
    }
    segment.split(|c: char| !c.is_alphanumeric()).any(|run| {
        let mut len = 0usize;
        let mut has_num = false;
        let mut has_alpha = false;
        for c in run.chars() {
            len += 1;
            has_num |= c.is_numeric();
            has_alpha |= c.is_alphabetic();
        }
        len >= 16 && has_num && has_alpha
    })
}

/// Sanitize arbitrary diagnostic/log text so embedded URL credentials,
/// query tokens, secret path segments, and bearer tokens never leak.
pub fn sanitize_diagnostic_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for chunk in text.split_inclusive('\n') {
        let (line, newline) = chunk
            .strip_suffix('\n')
            .map_or((chunk, ""), |stripped| (stripped, "\n"));
        sanitize_line_into(line, &mut out);
        out.push_str(newline);
    }
    out
}

fn find_authorization_header_end(line: &str) -> Option<usize> {
    const NEEDLE: &[u8] = b"authorization";
    let bytes = line.as_bytes();
    let mut offset = 0;
    while offset + NEEDLE.len() < bytes.len() {
        let rel = bytes[offset..]
            .windows(NEEDLE.len())
            .position(|window| window.eq_ignore_ascii_case(NEEDLE))?;
        let after_word = offset + rel + NEEDLE.len();
        if line.is_char_boundary(after_word) {
            let rest = &line[after_word..];
            let after_quote = rest
                .strip_prefix(r#"\""#)
                .or_else(|| rest.strip_prefix(r"\'"))
                .or_else(|| rest.strip_prefix(['"', '\'']))
                .unwrap_or(rest);
            if let Some(after_delimiter) = after_quote
                .trim_start_matches([' ', '\t'])
                .strip_prefix([':', '='])
            {
                return Some(line.len() - after_delimiter.len());
            }
        }
        offset = after_word;
    }
    None
}

fn sanitize_line_into(line: &str, out: &mut String) {
    if let Some(header_end) = find_authorization_header_end(line) {
        sanitize_tokens_into(&line[..header_end], out);
        out.push_str(" [redacted]");
        return;
    }

    sanitize_tokens_into(line, out);
}

fn sanitize_tokens_into(text: &str, out: &mut String) {
    let mut token_start = 0;
    for (idx, ch) in text.char_indices() {
        if matches!(ch, ' ' | '\t') {
            if token_start < idx {
                sanitize_token_into(&text[token_start..idx], out);
            }
            out.push(ch);
            token_start = idx + ch.len_utf8();
        }
    }
    if token_start < text.len() {
        sanitize_token_into(&text[token_start..], out);
    }
}

fn sanitize_token_into(token: &str, out: &mut String) {
    let mut remaining = token;
    while let Some(scheme_idx) = find_url_start(remaining) {
        let prefix = &remaining[..scheme_idx];
        let rest = &remaining[scheme_idx..];
        let end = find_url_end(rest);
        let (raw_url, suffix) = rest.split_at(end);
        let trimmed_url = raw_url.trim_end_matches(['.', ',']);
        let trailing_punct = &raw_url[trimmed_url.len()..];
        redact_bare_credentials_into(prefix, true, out);
        redact_url_into(trimmed_url, out);
        out.push_str(trailing_punct);
        remaining = suffix;
    }
    redact_bare_credentials_into(remaining, false, out);
}

fn is_bare_credential_delimiter(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\''
            | ','
            | ';'
            | '('
            | ')'
            | '{'
            | '}'
            | '<'
            | '>'
            | '/'
            | '\\'
            | '\u{201c}'
            | '\u{201d}'
            | '\u{2018}'
            | '\u{2019}'
    )
}

fn redact_bare_credentials_into(segment: &str, before_url: bool, out: &mut String) {
    if !segment.contains('@') {
        out.push_str(segment);
        return;
    }
    let mut chunk_start = 0;
    for (idx, ch) in segment.char_indices() {
        if is_bare_credential_delimiter(ch) {
            if chunk_start < idx {
                redact_bare_credential_chunk(&segment[chunk_start..idx], false, out);
            }
            out.push(ch);
            chunk_start = idx + ch.len_utf8();
        }
    }
    if chunk_start < segment.len() {
        redact_bare_credential_chunk(&segment[chunk_start..], before_url, out);
    }
}

fn redact_bare_credential_chunk(chunk: &str, before_url: bool, out: &mut String) {
    if let Some((before_at, host)) = chunk.rsplit_once('@')
        && (!host.is_empty() || before_url)
        && let Some(colon_idx) = before_at.find(':')
    {
        let user_part = &before_at[..colon_idx];
        let prefix_end = user_part.rfind(['=', '[']).map_or(0, |idx| idx + 1);
        out.push_str(&before_at[..prefix_end]);
        out.push_str("[redacted]@");
        out.push_str(host);
        return;
    }
    out.push_str(chunk);
}

fn find_url_end(rest: &str) -> usize {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '"' | '\'' | '<' | '>' | '\u{201c}' | '\u{201d}' | '\u{2018}' | '\u{2019}' => {
                return idx;
            }
            '[' => bracket_depth += 1,
            ']' => {
                if bracket_depth == 0 {
                    return idx;
                }
                bracket_depth -= 1;
            }
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth == 0 {
                    return idx;
                }
                paren_depth -= 1;
            }
            _ => {}
        }
    }
    rest.len()
}

fn find_url_start(token: &str) -> Option<usize> {
    for (marker_idx, _) in token.match_indices("://") {
        let before = &token[..marker_idx];
        let raw_start = before
            .char_indices()
            .rev()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |(idx, c)| idx + c.len_utf8());
        let candidate = &before[raw_start..];
        if let Some(alpha_rel) = candidate.find(|c: char| c.is_ascii_alphabetic()) {
            let scheme_start = raw_start + alpha_rel;
            if is_scheme(&before[scheme_start..]) {
                return Some(scheme_start);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{redact_url, sanitize_diagnostic_text};

    #[test]
    fn keeps_scheme_host_port_and_a_plain_path() {
        assert_eq!(
            redact_url("http://live-mp3-128.kexp.org/kexp128.mp3"),
            "http://live-mp3-128.kexp.org/kexp128.mp3"
        );
        assert_eq!(
            redact_url("https://ice6.somafm.example:443/groovesalad-128-mp3"),
            "https://ice6.somafm.example:443/groovesalad-128-mp3"
        );
        assert_eq!(
            redact_url("HTTP://[2001:db8::1]:8000/"),
            "http://[2001:db8::1]:8000/"
        );
        assert_eq!(redact_url("http://radio.example"), "http://radio.example");
    }

    #[test]
    fn drops_userinfo_query_and_fragment() {
        assert_eq!(
            redact_url("http://dj:s3cret@radio.example:8000/live?token=abc&x=1#top"),
            "http://radio.example:8000/live"
        );
        assert_eq!(
            redact_url("https://user@cdn.example/a.pls?sig=1"),
            "https://cdn.example/a.pls"
        );
        // A backslash ends the authority, as browsers read it.
        assert_eq!(
            redact_url(r"http://u:p@radio.example\live?k=v"),
            "http://radio.example/live"
        );
    }

    #[test]
    fn hides_path_segments_that_look_like_keys() {
        assert_eq!(
            redact_url("https://cdn.example/listen/a8f3k29dk3l0qp7z/stream.mp3"),
            "https://cdn.example/listen/…/stream.mp3"
        );
        assert_eq!(
            redact_url("https://cdn.example/550e8400-e29b-41d4-a716-446655440000/live"),
            "https://cdn.example/…/live"
        );
        assert_eq!(
            redact_url("https://cdn.example/live;jsessionid=ABC123/x"),
            "https://cdn.example/…/x"
        );
        assert_eq!(
            redact_url("http://radio.example/us/er:pw@host/live"),
            "http://radio.example/us/…/live"
        );
    }

    #[test]
    fn reads_malformed_text_as_a_path() {
        assert_eq!(redact_url("not a url?token=x"), "not a url");
        assert_eq!(
            redact_url("rtsp://u:pw@cam.example/live?token=x"),
            "rtsp://cam.example/live"
        );
        assert_eq!(redact_url(""), "");
    }

    #[test]
    fn hides_a_malformed_authority_that_holds_a_password() {
        // A slash before the '@' ends the authority early, so "dj:s3cret"
        // reads as a host and port, whether or not the password is digits.
        for password in ["s3cret", "12345678"] {
            let url = format!("http://dj:{password}/pass@radio.example/live");
            assert_eq!(redact_url(&url), "http://…/…/live");
        }
        // A real port stays shown when the login is where it belongs.
        assert_eq!(
            redact_url("http://u:p@radio.example:8000/a@b"),
            "http://radio.example:8000/…"
        );
    }

    #[test]
    fn judges_the_last_segment_without_trailing_space() {
        // Found by fuzzing: trailing whitespace before the query kept a
        // 32-digit key, which a second pass then hid.
        let key = "7".repeat(40);
        assert_eq!(redact_url(&format!("x/{key}\t\t?tp:")), "x/…");
        assert_eq!(redact_url(&format!("http://h/{key} ")), "http://h/…");
    }

    mod properties {
        use super::super::redact_url;
        use proptest::prelude::*;
        use proptest::string::string_regex;

        fn config() -> ProptestConfig {
            ProptestConfig {
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }

        fn regex(pattern: &str) -> impl Strategy<Value = String> + use<'_> {
            string_regex(pattern).unwrap_or_else(|error| panic!("bad regex {pattern}: {error}"))
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn output_never_carries_a_query_fragment_or_login(url in any::<String>()) {
                let redacted = redact_url(&url);
                prop_assert!(!redacted.contains(['?', '#', '@', '=', ';']), "{redacted:?} from {url:?}");
                prop_assert_eq!(redact_url(&redacted), redacted.clone(), "not idempotent for {:?}", url);
            }

            /// The secrets in a station URL never survive, wherever they sit.
            #[test]
            fn secrets_never_survive(
                scheme in prop_oneof![Just("http"), Just("HTTPS"), Just("icy")],
                user in regex(r"[a-z]{1,6}"),
                host in regex(r"[a-z]{1,8}\.example"),
                port in prop::option::of(any::<u16>()),
                path in regex(r"(/[a-z0-9._-]{0,10}){0,3}"),
                key in regex(r"[A-Za-z]{8}[0-9]{8}"),
                place in 0u8..4,
            ) {
                let secret = format!("ZZ{key}");
                let port = port.map_or_default(|p| format!(":{p}"));
                let url = match place {
                    0 => format!("{scheme}://{user}:{secret}@{host}{port}{path}"),
                    1 => format!("{scheme}://{host}{port}{path}?token={secret}"),
                    2 => format!("{scheme}://{host}{port}/{secret}{path}"),
                    _ => format!("{scheme}://{host}{port}{path}#{secret}"),
                };
                let redacted = redact_url(&url);
                prop_assert!(!redacted.contains(&secret), "{redacted:?} from {url:?}");
                let host_port = format!("{scheme}://{host}{port}").to_ascii_lowercase();
                prop_assert!(redacted.to_ascii_lowercase().starts_with(&host_port), "{redacted:?} from {url:?}");
            }
        }
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_urls_and_credentials() {
        let raw = "connecting to \"https://dj:supersecret@radio.example:8000/listen/a8f3k29dk3l0qp7z/live?token=abc#top\",\n“https://u:pw@utf8.example/live?k=1”\nİ Authorization: Bearer topsecret123\nfallback user:pw@stream.example\n";
        let sanitized = sanitize_diagnostic_text(raw);

        assert!(!sanitized.contains("supersecret"));
        assert!(!sanitized.contains("token=abc"));
        assert!(!sanitized.contains("a8f3k29dk3l0qp7z"));
        assert!(!sanitized.contains("u:pw@"));
        assert!(!sanitized.contains("k=1"));
        assert!(!sanitized.contains("topsecret123"));
        assert!(!sanitized.contains("user:pw@"));
        assert!(sanitized.contains("\"https://radio.example:8000/listen/…/live\","));
        assert!(sanitized.contains("“https://utf8.example/live”"));
        assert!(sanitized.contains("Authorization: [redacted]"));
        assert!(sanitized.contains("[redacted]@stream.example"));
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_urls_before_authorization_and_multiple_urls_per_token() {
        let with_auth =
            "GET https://alice:secret@radio.example/live?token=abc Authorization: Bearer topsecret";
        let sanitized_auth = sanitize_diagnostic_text(with_auth);
        assert!(!sanitized_auth.contains("alice:secret"), "{sanitized_auth}");
        assert!(!sanitized_auth.contains("token=abc"), "{sanitized_auth}");
        assert!(!sanitized_auth.contains("topsecret"), "{sanitized_auth}");
        assert_eq!(
            sanitized_auth,
            "GET https://radio.example/live Authorization: [redacted]"
        );

        let json_urls = r#"{"primary":"https://u1:pw1@a.example/live?k=1","backup":"https://u2:pw2@b.example/live?k=2"}"#;
        let sanitized_json = sanitize_diagnostic_text(json_urls);
        for secret in ["u1:pw1", "k=1", "u2:pw2", "k=2"] {
            assert!(!sanitized_json.contains(secret), "{sanitized_json}");
        }
        assert_eq!(
            sanitized_json,
            r#"{"primary":"https://a.example/live","backup":"https://b.example/live"}"#
        );

        let after_invalid_scheme = r#"123://ignored"https://u3:pw3@c.example/live?sig=xyz""#;
        let sanitized_scheme = sanitize_diagnostic_text(after_invalid_scheme);
        assert!(!sanitized_scheme.contains("u3:pw3"), "{sanitized_scheme}");
        assert!(!sanitized_scheme.contains("sig=xyz"), "{sanitized_scheme}");
        assert_eq!(sanitized_scheme, r#"123://ignored"https://c.example/live""#);

        let tabbed = "WARN\thttps://u4:pw4@d.example/live?t=9\tuser:pw5@e.example";
        let sanitized_tabbed = sanitize_diagnostic_text(tabbed);
        assert!(!sanitized_tabbed.contains("u4:pw4"), "{sanitized_tabbed}");
        assert!(!sanitized_tabbed.contains("t=9"), "{sanitized_tabbed}");
        assert!(!sanitized_tabbed.contains("user:pw5"), "{sanitized_tabbed}");
        assert_eq!(
            sanitized_tabbed,
            "WARN\thttps://d.example/live\t[redacted]@e.example"
        );
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_ipv6_urls_and_bracketed_queries() {
        let ipv6_creds = "connecting to https://dj:supersecret@[2001:db8::1]:8000/listen/a8f3k29dk3l0qp7z/live?token=abc#top";
        let sanitized_ipv6 = sanitize_diagnostic_text(ipv6_creds);
        for secret in ["dj:supersecret", "a8f3k29dk3l0qp7z", "token=abc", "#top"] {
            assert!(!sanitized_ipv6.contains(secret), "{sanitized_ipv6}");
        }
        assert_eq!(
            sanitized_ipv6,
            "connecting to https://[2001:db8::1]:8000/listen/…/live"
        );

        let wrapped_ipv6 = "[https://u:pw@[::1]:8000/live?sig=xyz]";
        let sanitized_wrapped = sanitize_diagnostic_text(wrapped_ipv6);
        for secret in ["u:pw", "sig=xyz"] {
            assert!(!sanitized_wrapped.contains(secret), "{sanitized_wrapped}");
        }
        assert_eq!(sanitized_wrapped, "[https://[::1]:8000/live]");

        let bracket_query = "GET https://radio.example/live?filter[token]=topsecret&q=(hidden) (https://u2:pw2@b.example/s?k=1)";
        let sanitized_query = sanitize_diagnostic_text(bracket_query);
        for secret in ["topsecret", "hidden", "u2:pw2", "k=1"] {
            assert!(!sanitized_query.contains(secret), "{sanitized_query}");
        }
        assert_eq!(
            sanitized_query,
            "GET https://radio.example/live (https://b.example/s)"
        );

        let markdown = "[https://u3:pw3@a.example/live?t=1](https://u4:pw4@b.example/live?t=2)";
        let sanitized_markdown = sanitize_diagnostic_text(markdown);
        for secret in ["u3:pw3", "t=1", "u4:pw4", "t=2"] {
            assert!(!sanitized_markdown.contains(secret), "{sanitized_markdown}");
        }
        assert_eq!(
            sanitized_markdown,
            "[https://a.example/live](https://b.example/live)"
        );
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_bare_credentials_in_mixed_tokens() {
        let json_mixed =
            r#"{"url":"https://a.example/live","proxy":"alice:supersecret@proxy.example:8080"}"#;
        let sanitized_json = sanitize_diagnostic_text(json_mixed);
        assert!(
            !sanitized_json.contains("alice:supersecret"),
            "{sanitized_json}"
        );
        assert!(sanitized_json.contains("https://a.example/live"));
        assert!(sanitized_json.contains("[redacted]@proxy.example:8080"));

        let path_and_creds = "path=/var/log/app,proxy=bob:topsecret@relay.example:3128";
        let sanitized_path = sanitize_diagnostic_text(path_and_creds);
        assert!(
            !sanitized_path.contains("bob:topsecret"),
            "{sanitized_path}"
        );
        assert!(sanitized_path.contains("path=/var/log/app,proxy=[redacted]@relay.example:3128"));

        let multi_creds =
            r#"{"a":"u1:pw1@h1.example","b":"u2:pw=2@[::1]:8080","email":"alice@example.com"}"#;
        let sanitized_multi = sanitize_diagnostic_text(multi_creds);
        for secret in ["u1:pw1", "u2:pw=2"] {
            assert!(!sanitized_multi.contains(secret), "{sanitized_multi}");
        }
        assert!(sanitized_multi.contains("[redacted]@h1.example"));
        assert!(sanitized_multi.contains("[redacted]@[::1]:8080"));
        assert!(sanitized_multi.contains("\"email\":\"alice@example.com\""));
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_urls_after_punctuation_or_digits_and_json_auth() {
        for raw in [
            "...https://radio.example/listen/a8f3k29dk3l0qp7z/live?token=secret",
            "--https://u:pw@radio.example/live?token=secret",
            "1.https://u:pw@radio.example/live?token=secret",
        ] {
            let sanitized = sanitize_diagnostic_text(raw);
            assert!(!sanitized.contains("secret"), "{sanitized} from {raw}");
            assert!(!sanitized.contains("u:pw"), "{sanitized} from {raw}");
            assert!(!sanitized.contains("a8f3k29dk3l0qp7z"), "{sanitized}");
            assert!(sanitized.contains("https://radio.example/"), "{sanitized}");
        }

        let json_auth = r#"{"Authorization": "Bearer supersecret123"}"#;
        let sanitized_auth = sanitize_diagnostic_text(json_auth);
        assert!(
            !sanitized_auth.contains("supersecret123"),
            "{sanitized_auth}"
        );
        assert!(sanitized_auth.contains("[redacted]"), "{sanitized_auth}");
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_single_quoted_and_spaced_authorization_headers() {
        for raw in [
            "headers={'Authorization': 'Bearer supersecret123'}",
            "Authorization : Bearer supersecret123",
            "Authorization\t: Basic dXNlcjpwYXNz",
            r#"{"Authorization" : "Bearer supersecret123"}"#,
            "Proxy-Authorization : Basic dXNlcjpwYXNz",
        ] {
            let sanitized = sanitize_diagnostic_text(raw);
            assert!(
                !sanitized.contains("supersecret123") && !sanitized.contains("dXNlcjpwYXNz"),
                "leaked credential in {sanitized:?} from {raw:?}"
            );
            assert!(
                sanitized.contains("[redacted]"),
                "expected [redacted] in {sanitized:?} from {raw:?}"
            );
        }
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_escaped_quoted_authorization_headers() {
        for raw in [
            r#"error="{\"Authorization\": \"Bearer supersecret123\"}""#,
            r"headers={\'Authorization\': \'Bearer supersecret123\'}",
            r#"\"Proxy-Authorization\" : \"Basic dXNlcjpwYXNz\""#,
        ] {
            let sanitized = sanitize_diagnostic_text(raw);
            assert!(
                !sanitized.contains("supersecret123") && !sanitized.contains("dXNlcjpwYXNz"),
                "leaked credential in {sanitized:?} from {raw:?}"
            );
            assert!(
                sanitized.contains("[redacted]"),
                "expected [redacted] in {sanitized:?} from {raw:?}"
            );
        }
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_equals_delimited_authorization_values() {
        for raw in [
            "Authorization=Bearer supersecret123",
            "authorization=\"Bearer supersecret123\"",
            "Proxy-Authorization = Basic dXNlcjpwYXNz",
            r#"WARN request failed authorization=\"Bearer supersecret123\""#,
            "url=https://a.example/live?token=abc Authorization=Basic dXNlcjpwYXNz",
        ] {
            let sanitized = sanitize_diagnostic_text(raw);
            assert!(
                !sanitized.contains("supersecret123")
                    && !sanitized.contains("dXNlcjpwYXNz")
                    && !sanitized.contains("token=abc"),
                "leaked credential in {sanitized:?} from {raw:?}"
            );
            assert!(
                sanitized.contains("[redacted]"),
                "expected [redacted] in {sanitized:?} from {raw:?}"
            );
        }
    }

    #[test]
    fn sanitize_diagnostic_text_redacts_bare_credentials_before_url() {
        let bare = "failed connecting to user:supersecret@https://radio.example/live?token=abc";
        let sanitized = sanitize_diagnostic_text(bare);
        assert!(!sanitized.contains("user:supersecret"), "{sanitized}");
        assert!(!sanitized.contains("token=abc"), "{sanitized}");
        assert_eq!(
            sanitized,
            "failed connecting to [redacted]@https://radio.example/live"
        );

        let keyed = "upstream=alice:topsecret@https://relay.example:8080/stream";
        let sanitized_keyed = sanitize_diagnostic_text(keyed);
        assert!(
            !sanitized_keyed.contains("alice:topsecret"),
            "{sanitized_keyed}"
        );
        assert_eq!(
            sanitized_keyed,
            "upstream=[redacted]@https://relay.example:8080/stream"
        );

        // Trailing colon/at prose without a host or following URL stays intact.
        assert_eq!(sanitize_diagnostic_text("note:user@"), "note:user@");
        // A delimiter between `key:val@` and a URL means it is not directly before the URL.
        assert_eq!(
            sanitize_diagnostic_text(r#"note:user@"https://radio.example/live""#),
            r#"note:user@"https://radio.example/live""#
        );
    }
}
