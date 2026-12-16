//! Stream and playlist URLs as they may be shown or logged.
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
    let url = url.trim();
    let (prefix, rest) = match url.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => {
            let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
            let (authority, rest) = rest.split_at(end);
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            // No real host has these; a malformed one is not shown.
            let host_port = if host_port.contains([';', '=']) {
                HIDDEN
            } else {
                host_port
            };
            (
                format!("{}://{host_port}", scheme.to_ascii_lowercase()),
                rest,
            )
        }
        _ => (String::new(), url),
    };
    // Trimmed first, so the last segment is judged as it will be shown.
    let path = rest.split(['?', '#']).next().unwrap_or("").trim_end();
    let mut redacted = prefix;
    let mut first = true;
    for segment in path.split(['/', '\\']) {
        if !first {
            redacted.push('/');
        }
        first = false;
        redacted.push_str(if looks_secret(segment) {
            HIDDEN
        } else {
            segment
        });
    }
    // What was trimmed off the input may now end the output.
    redacted.trim_end().to_string()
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
    let hex = segment.chars().filter(char::is_ascii_hexdigit).count();
    if hex >= 32
        && segment
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '-' | '.'))
    {
        return true;
    }
    segment.split(|c: char| !c.is_alphanumeric()).any(|run| {
        run.chars().count() >= 16
            && run.chars().any(char::is_numeric)
            && run.chars().any(char::is_alphabetic)
    })
}

#[cfg(test)]
mod tests {
    use super::redact_url;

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
                let port = port.map(|p| format!(":{p}")).unwrap_or_default();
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
}
