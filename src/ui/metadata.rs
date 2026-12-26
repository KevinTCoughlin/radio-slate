#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StationMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

pub fn parse_stream_title(value: &str) -> Option<StationMetadata> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((artist, title)) = trimmed.split_once(" - ") {
        let artist = artist.trim();
        let title = title.trim();
        return Some(StationMetadata {
            title: (!title.is_empty()).then(|| title.to_string()),
            artist: (!artist.is_empty()).then(|| artist.to_string()),
            bitrate_kbps: None,
        });
    }

    Some(StationMetadata {
        title: Some(trimmed.to_string()),
        artist: None,
        bitrate_kbps: None,
    })
}

/// Guess a stream's bitrate from its URL: the last run of digits in
/// `8..=1024`, as in `kexp128.mp3` or `groovesalad-128-mp3`. The port,
/// userinfo, IP-address host, and URL fragment are ignored.
pub fn parse_bitrate_from_url(url: &str) -> Option<u32> {
    let without_fragment = url.split_once('#').map_or(url, |(prefix, _)| prefix);
    let (host, rest) = bitrate_search_parts(without_fragment);
    last_bitrate(rest).or_else(|| last_bitrate(host))
}

/// Split `url` into the host, minus any IP literal, and everything after
/// the authority. Recognize both absolute and scheme-relative URLs.
fn bitrate_search_parts(url: &str) -> (&str, &str) {
    let Some(after_scheme) = url
        .strip_prefix("//")
        .or_else(|| url.split_once("://").map(|(_, rest)| rest))
    else {
        return ("", url);
    };
    let end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let (authority, rest) = after_scheme.split_at(end);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if host_port.starts_with('[') {
        return ("", rest);
    }
    let host = host_port.split(':').next().unwrap_or(host_port);
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return ("", rest);
    }
    (host, rest)
}

/// The last run of ASCII digits in `text` whose value is in `8..=1024`.
fn last_bitrate(text: &str) -> Option<u32> {
    text.rsplit(|c: char| !c.is_ascii_digit())
        .find_map(|digits| {
            digits
                .parse::<u32>()
                .ok()
                .filter(|value| (8..=1024).contains(value))
        })
}

pub fn format_metadata(metadata: &StationMetadata) -> String {
    let mut parts = Vec::new();

    if let Some(title) = &metadata.title {
        parts.push(format!("title: {title}"));
    }
    if let Some(artist) = &metadata.artist {
        parts.push(format!("artist: {artist}"));
    }
    if let Some(bitrate) = metadata.bitrate_kbps {
        parts.push(format!("bitrate: {bitrate} kbps"));
    }

    if parts.is_empty() {
        "unavailable".to_string()
    } else {
        parts.join(" | ")
    }
}

#[cfg(test)]
mod tests {
    use super::{format_metadata, parse_bitrate_from_url, parse_stream_title};

    #[test]
    fn parses_artist_and_title_metadata() {
        let metadata = parse_stream_title("Boards of Canada - Dayvan Cowboy").unwrap();
        assert_eq!(metadata.artist.as_deref(), Some("Boards of Canada"));
        assert_eq!(metadata.title.as_deref(), Some("Dayvan Cowboy"));
    }

    #[test]
    fn parses_bitrate_from_station_url() {
        assert_eq!(
            parse_bitrate_from_url("http://live-mp3-128.kexp.org/kexp128.mp3"),
            Some(128)
        );
    }

    #[test]
    fn bitrate_ignores_url_fragments() {
        assert_eq!(
            parse_bitrate_from_url("https://radio.example/live-128.mp3#chapter-64"),
            Some(128)
        );
        assert_eq!(parse_bitrate_from_url("https://radio.example#64"), None);
        assert_eq!(parse_bitrate_from_url("live-96.aac#chapter-64"), Some(96));
        assert_eq!(
            parse_bitrate_from_url("https://radio.example/live?bitrate=192#64"),
            Some(192)
        );
    }

    #[test]
    fn bitrate_ignores_port_userinfo_and_ip_hosts() {
        for url in [
            "http://192.168.1.10:8000/live",
            "http://10.0.0.64/stream",
            "http://wfmu.example:80/live",
            "//radio.example:80/live",
            "http://dj:secret64@radio.example/live",
            "http://[2001:db8::80]:8000/live",
        ] {
            assert_eq!(parse_bitrate_from_url(url), None, "{url}");
        }
        assert_eq!(
            parse_bitrate_from_url("http://192.168.1.10:8000/live-96.aac"),
            Some(96)
        );
        assert_eq!(
            parse_bitrate_from_url("https://ice6.somafm.example:443/u80s-128-mp3"),
            Some(128)
        );
        assert_eq!(
            parse_bitrate_from_url("http://mp3-128.radio.example:8000/"),
            Some(128)
        );
        assert_eq!(parse_bitrate_from_url("kexp128.mp3"), Some(128));
    }

    #[test]
    fn formats_metadata_with_fallback() {
        let unavailable = format_metadata(&Default::default());
        assert_eq!(unavailable, "unavailable");
    }

    mod properties {
        use super::super::{format_metadata, parse_bitrate_from_url, parse_stream_title};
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

        fn ipv4() -> impl Strategy<Value = String> {
            prop::array::uniform4(any::<u8>()).prop_map(|[a, b, c, d]| format!("{a}.{b}.{c}.{d}"))
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn bitrate_is_in_range_for_any_input(url in any::<String>()) {
                if let Some(bitrate) = parse_bitrate_from_url(&url) {
                    prop_assert!((8..=1024).contains(&bitrate));
                }
            }

            /// The port, userinfo and an IP host never change the answer.
            #[test]
            fn bitrate_depends_only_on_host_name_and_path(
                scheme in prop_oneof![Just("http"), Just("https")],
                host in prop_oneof![regex(r"[a-z]{1,8}(-[0-9]{1,4})?\.example"), ipv4()],
                port in any::<u16>(),
                user in regex(r"[a-z0-9]{1,8}(:[a-z0-9]{1,8})?"),
                path in regex(r"(/[a-z0-9._-]{0,12}){0,3}(\?[a-z]{1,4}=[0-9]{1,5})?"),
            ) {
                let plain = format!("{scheme}://{host}{path}");
                let decorated = format!("{scheme}://{user}@{host}:{port}{path}");
                prop_assert_eq!(parse_bitrate_from_url(&decorated), parse_bitrate_from_url(&plain));

                let host_is_ip = host.chars().all(|c| c.is_ascii_digit() || c == '.');
                if host_is_ip {
                    prop_assert_eq!(
                        parse_bitrate_from_url(&plain),
                        parse_bitrate_from_url(&format!("{scheme}://radio.example{path}"))
                    );
                }
            }

            #[test]
            fn stream_title_parts_are_trimmed_and_non_empty(value in any::<String>()) {
                let Some(metadata) = parse_stream_title(&value) else {
                    prop_assert!(value.trim().is_empty());
                    return Ok(());
                };
                prop_assert!(metadata.title.is_some() || metadata.artist.is_some());
                for part in [&metadata.title, &metadata.artist].into_iter().flatten() {
                    prop_assert!(!part.is_empty());
                    prop_assert_eq!(part.trim(), part.as_str());
                }
                prop_assert_ne!(format_metadata(&metadata), "unavailable");
            }
        }
    }
}
