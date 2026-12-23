//! Redacted diagnostics snapshot generation and file manager reveal helpers.

use std::{
    env,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Context;

use crate::{
    config::AppConfig,
    infrastructure::{
        process::background_command,
        redact::redact_url,
        storage::{APP_DIR, config_root, state_root},
        telemetry::{log_file_path, read_recent_logs},
    },
};

/// Default tail size of recent logs included in a diagnostics report.
pub const DEFAULT_DIAGNOSTIC_LOG_BYTES: usize = 16 * 1024;

/// Inputs used to assemble a redacted support/diagnostics report.
#[derive(Debug, Clone)]
pub struct DiagnosticsContext {
    pub app_name: String,
    pub app_version: String,
    pub config_path: Option<PathBuf>,
    pub state_path: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
    pub config: AppConfig,
    pub library_count: usize,
    pub recent_count: usize,
    pub heard_count: usize,
    pub playback_state: String,
    pub current_station_name: Option<String>,
    pub current_station_url: Option<String>,
    pub last_error: Option<String>,
    pub audio_backend_override: Option<String>,
    pub recent_logs_override: Option<String>,
    pub max_log_bytes: usize,
}

impl Default for DiagnosticsContext {
    fn default() -> Self {
        Self {
            app_name: "ShoutKit".to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            config_path: config_root()
                .ok()
                .map(|root| root.join(APP_DIR).join("config.json")),
            state_path: state_root()
                .ok()
                .map(|root| root.join(APP_DIR).join("state.json")),
            log_path: log_file_path(),
            config: AppConfig::default(),
            library_count: 0,
            recent_count: 0,
            heard_count: 0,
            playback_state: "Idle".to_owned(),
            current_station_name: None,
            current_station_url: None,
            last_error: None,
            audio_backend_override: None,
            recent_logs_override: None,
            max_log_bytes: DEFAULT_DIAGNOSTIC_LOG_BYTES,
        }
    }
}

/// Build a plain-text, credential-redacted diagnostics report suitable for
/// copying to the clipboard or attaching to a bug report.
pub fn build_diagnostics_report(ctx: &DiagnosticsContext) -> String {
    let mut out = String::new();
    let os_label = os_version_detail().unwrap_or_else(|| env::consts::OS.to_owned());
    let backend = ctx
        .audio_backend_override
        .clone()
        .unwrap_or_else(detect_audio_backends);
    let raw_logs = ctx
        .recent_logs_override
        .clone()
        .unwrap_or_else(|| read_recent_logs(ctx.max_log_bytes));
    let redacted_logs = sanitize_diagnostic_text(raw_logs.trim());

    let _ = writeln!(out, "{} Diagnostics", ctx.app_name);
    let _ = writeln!(out, "Version: {}", ctx.app_version);
    let _ = writeln!(out, "OS: {os_label} ({})", env::consts::ARCH);
    let _ = writeln!(out, "Audio Backend: {backend}");
    let _ = writeln!(out);

    let _ = writeln!(out, "Paths:");
    let _ = writeln!(
        out,
        "  config: {}",
        display_opt_path(ctx.config_path.as_deref())
    );
    let _ = writeln!(
        out,
        "  state: {}",
        display_opt_path(ctx.state_path.as_deref())
    );
    let _ = writeln!(out, "  log: {}", display_opt_path(ctx.log_path.as_deref()));
    let _ = writeln!(out);

    let _ = writeln!(out, "Configuration:");
    let _ = writeln!(out, "  volume_percent: {}", ctx.config.volume_percent);
    let _ = writeln!(
        out,
        "  default_station_url: {}",
        redact_url(&ctx.config.default_station_url)
    );
    let _ = writeln!(out, "  tray_autoplay: {}", ctx.config.tray_autoplay);
    let _ = writeln!(
        out,
        "  fetch_album_artwork: {}",
        ctx.config.fetch_album_artwork
    );
    let _ = writeln!(
        out,
        "  equalizer_preset: {}",
        ctx.config.equalizer_preset.label()
    );
    let _ = writeln!(out, "  appearance: {}", ctx.config.appearance.label());
    let _ = writeln!(out, "  window_glass: {}", ctx.config.window_glass);
    let _ = writeln!(out, "  hide_titlebar: {}", ctx.config.hide_titlebar);
    let _ = writeln!(
        out,
        "  include_prereleases: {}",
        ctx.config.include_prereleases
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "Library:");
    let _ = writeln!(out, "  stations: {}", ctx.library_count);
    let _ = writeln!(out, "  recent_stations: {}", ctx.recent_count);
    let _ = writeln!(out, "  heard_tracks: {}", ctx.heard_count);
    let _ = writeln!(out);

    let _ = writeln!(out, "Playback:");
    let _ = writeln!(out, "  state: {}", ctx.playback_state);
    if let Some(name) = ctx.current_station_name.as_deref() {
        let _ = writeln!(out, "  station: {}", sanitize_diagnostic_text(name));
    }
    if let Some(url) = ctx.current_station_url.as_deref() {
        let _ = writeln!(out, "  station_url: {}", redact_url(url));
    }
    let last_error = ctx
        .last_error
        .as_deref()
        .map_or_else(|| "none".to_owned(), sanitize_diagnostic_text);
    let _ = writeln!(out, "  last_error: {last_error}");
    let _ = writeln!(out);

    let _ = writeln!(out, "Recent Logs:");
    if redacted_logs.is_empty() {
        let _ = writeln!(out, "  (empty)");
    } else {
        for line in redacted_logs.lines() {
            let _ = writeln!(out, "  {line}");
        }
    }

    out
}

/// Sanitize arbitrary diagnostic/log text so embedded URL credentials,
/// query tokens, secret path segments, and bearer tokens never leak.
pub fn sanitize_diagnostic_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for chunk in text.split_inclusive('\n') {
        let (line, newline) = chunk
            .strip_suffix('\n')
            .map_or((chunk, ""), |stripped| (stripped, "\n"));
        out.push_str(&sanitize_line(line));
        out.push_str(newline);
    }
    out
}

fn sanitize_line(line: &str) -> String {
    let needle = "authorization:";
    if let Some(idx) = line
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
        && line.is_char_boundary(idx + needle.len())
    {
        let prefix = sanitize_tokens(&line[..idx + needle.len()]);
        return format!("{prefix} [redacted]");
    }

    sanitize_tokens(line)
}

fn sanitize_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token_start = 0;
    for (idx, ch) in text.char_indices() {
        if matches!(ch, ' ' | '\t') {
            if token_start < idx {
                out.push_str(&sanitize_token(&text[token_start..idx]));
            }
            out.push(ch);
            token_start = idx + ch.len_utf8();
        }
    }
    if token_start < text.len() {
        out.push_str(&sanitize_token(&text[token_start..]));
    }
    out
}

fn sanitize_token(token: &str) -> String {
    let mut remaining = token;
    let mut out = String::with_capacity(token.len());
    while let Some(scheme_idx) = find_url_start(remaining) {
        let prefix = &remaining[..scheme_idx];
        let rest = &remaining[scheme_idx..];
        let end = find_url_end(rest);
        let (raw_url, suffix) = rest.split_at(end);
        let trimmed_url = raw_url.trim_end_matches(['.', ',']);
        let trailing_punct = &raw_url[trimmed_url.len()..];
        out.push_str(&redact_bare_credentials(prefix));
        out.push_str(&redact_url(trimmed_url));
        out.push_str(trailing_punct);
        remaining = suffix;
    }
    out.push_str(&redact_bare_credentials(remaining));
    out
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

fn redact_bare_credentials(segment: &str) -> String {
    if !segment.contains('@') {
        return segment.to_owned();
    }
    let mut out = String::with_capacity(segment.len());
    let mut chunk_start = 0;
    for (idx, ch) in segment.char_indices() {
        if is_bare_credential_delimiter(ch) {
            if chunk_start < idx {
                redact_bare_credential_chunk(&segment[chunk_start..idx], &mut out);
            }
            out.push(ch);
            chunk_start = idx + ch.len_utf8();
        }
    }
    if chunk_start < segment.len() {
        redact_bare_credential_chunk(&segment[chunk_start..], &mut out);
    }
    out
}

fn redact_bare_credential_chunk(chunk: &str, out: &mut String) {
    if let Some((before_at, host)) = chunk.rsplit_once('@')
        && !host.is_empty()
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
        let scheme_start = before
            .char_indices()
            .rev()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |(idx, c)| idx + c.len_utf8());
        let scheme = &before[scheme_start..];
        let mut chars = scheme.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if valid {
            return Some(scheme_start);
        }
    }
    None
}

/// Reveal `path` in the native file manager (Finder on macOS, Explorer on
/// Windows, `xdg-open` on the containing directory on Linux/other Unix).
pub fn reveal_in_file_manager(path: &Path) -> anyhow::Result<()> {
    let target = if path.exists() {
        path
    } else {
        path.parent()
            .filter(|parent| parent.exists())
            .unwrap_or(path)
    };

    #[cfg(target_os = "macos")]
    {
        background_command("open")
            .arg("-R")
            .arg(target)
            .spawn()
            .with_context(|| format!("failed to reveal {} in Finder", target.display()))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let mut cmd = background_command("explorer");
        if target.is_file() {
            cmd.arg(format!("/select,{}", target.display()));
        } else {
            cmd.arg(target);
        }
        cmd.spawn()
            .with_context(|| format!("failed to reveal {} in Explorer", target.display()))?;
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let dir = if target.is_dir() {
            target
        } else {
            target
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
        };
        background_command("xdg-open")
            .arg(dir)
            .spawn()
            .with_context(|| format!("failed to open {} with xdg-open", dir.display()))?;
        Ok(())
    }
}

fn display_opt_path(path: Option<&Path>) -> String {
    path.map_or_else(|| "(unavailable)".to_owned(), |p| p.display().to_string())
}

fn detect_audio_backends() -> String {
    let mpv = resolve_executable("mpv");
    let ffplay = resolve_executable("ffplay");
    match (mpv, ffplay) {
        (Some(mpv_path), Some(ffplay_path)) => {
            format!(
                "mpv ({}), ffplay ({})",
                mpv_path.display(),
                ffplay_path.display()
            )
        }
        (Some(mpv_path), None) => format!("mpv ({}), ffplay (not found)", mpv_path.display()),
        (None, Some(ffplay_path)) => {
            format!("mpv (not found), ffplay ({})", ffplay_path.display())
        }
        (None, None) => "none found (install mpv or ffplay)".to_owned(),
    }
}

fn resolve_executable(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let path_var = env::var_os("PATH");
    let macos_fallbacks = if cfg!(target_os = "macos") {
        &["/opt/homebrew/bin", "/usr/local/bin"][..]
    } else {
        &[][..]
    };
    path_var
        .as_deref()
        .into_iter()
        .flat_map(env::split_paths)
        .chain(macos_fallbacks.iter().map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

#[cfg(target_os = "macos")]
fn os_version_detail() -> Option<String> {
    let output = background_command("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!version.is_empty()).then(|| format!("macOS {version}"))
}

#[cfg(not(target_os = "macos"))]
fn os_version_detail() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::{DiagnosticsContext, build_diagnostics_report, sanitize_diagnostic_text};
    use crate::config::{AppConfig, AppearanceMode};
    use std::path::PathBuf;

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
    fn build_diagnostics_report_includes_sections_and_redacts_sensitive_fields() {
        let ctx = DiagnosticsContext {
            app_name: "ShoutKit".to_owned(),
            app_version: "0.2.0".to_owned(),
            config_path: Some(PathBuf::from("/tmp/config.json")),
            state_path: Some(PathBuf::from("/tmp/state.json")),
            log_path: Some(PathBuf::from("/tmp/shoutkit.log")),
            config: AppConfig {
                volume_percent: 65,
                default_station_url: "https://alice:secret@example.test/stream?key=123".to_owned(),
                appearance: AppearanceMode::Dark,
                include_prereleases: true,
                ..AppConfig::default()
            },
            library_count: 12,
            recent_count: 4,
            heard_count: 9,
            playback_state: "Playing".to_owned(),
            current_station_name: Some("KEXP".to_owned()),
            current_station_url: Some("https://u:p@kexp.example/live?sig=xyz".to_owned()),
            last_error: Some("failed opening https://u:p@bad.example/s?t=1".to_owned()),
            audio_backend_override: Some("mpv (/opt/homebrew/bin/mpv)".to_owned()),
            recent_logs_override: Some(
                "WARN play url=https://bob:pass@cdn.example/live?token=999\n".to_owned(),
            ),
            max_log_bytes: 1024,
        };

        let report = build_diagnostics_report(&ctx);

        assert!(report.contains("ShoutKit Diagnostics"));
        assert!(report.contains("Version: 0.2.0"));
        assert!(report.contains("Audio Backend: mpv (/opt/homebrew/bin/mpv)"));
        assert!(report.contains("appearance: Dark"));
        assert!(report.contains("include_prereleases: true"));
        assert!(report.contains("stations: 12"));
        assert!(report.contains("recent_stations: 4"));
        assert!(report.contains("heard_tracks: 9"));
        assert!(report.contains("state: Playing"));

        for secret in [
            "alice:secret",
            "key=123",
            "u:p@",
            "sig=xyz",
            "t=1",
            "bob:pass",
            "token=999",
        ] {
            assert!(
                !report.contains(secret),
                "leaked secret {secret:?} in:\n{report}"
            );
        }
        assert!(report.contains("https://example.test/stream"));
        assert!(report.contains("https://kexp.example/live"));
        assert!(report.contains("https://bad.example/s"));
        assert!(report.contains("https://cdn.example/live"));
    }

    #[test]
    fn build_diagnostics_report_handles_empty_logs_and_no_error() {
        let ctx = DiagnosticsContext {
            audio_backend_override: Some("none found".to_owned()),
            recent_logs_override: Some(String::new()),
            ..DiagnosticsContext::default()
        };
        let report = build_diagnostics_report(&ctx);
        assert!(report.contains("last_error: none"));
        assert!(report.contains("(empty)"));
    }
}
