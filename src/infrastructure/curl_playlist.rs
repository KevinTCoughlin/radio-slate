//! [`PlaylistSource`] over the `curl` command.
//!
//! radio-slate already hands streams to `mpv` or `ffplay` and notifications to
//! `notify-send`, so a playlist request goes to `curl` the same way: it brings
//! HTTPS, redirects and proxies with the system's certificates, and no TLS
//! stack is linked into the app. Without `curl` every request is
//! [`PlaylistResponse::Unreachable`], and the player is given the station's
//! own URL, as before playlists were read.
//!
//! The response is judged before its body is read: an HTTP error or an HTML
//! page is unreachable, and a media Content-Type that is not a playlist type
//! is the stream itself. The body is then read up to the cap and no further,
//! checked against Content-Length first; if its first bytes are binary, it is
//! a stream mislabelled as a playlist. The timeout bounds the whole call, so a
//! server that answers a `.pls` path with endless audio cannot hold it open.

use std::ffi::OsString;
use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use url::Url;

use crate::application::playlist::{
    PlaylistResolver, PlaylistResponse, PlaylistSource, StreamResolver,
    entries::{self, MAX_BYTES},
};
use crate::infrastructure::{import_export::playlist_text, process::CurlRequest};

/// Most header bytes read across every response of one request, redirects
/// included.
const MAX_HEADER_BYTES: usize = 64 * 1024;
/// Bytes of the body checked for a NUL, which text never has and audio does.
const BINARY_SNIFF_BYTES: usize = 512;
/// Time `curl` gets past the deadline to exit on its own before it is killed.
const KILL_GRACE: Duration = Duration::from_millis(250);
/// How often the watchdog checks whether the request was abandoned.
const ABANDON_POLL: Duration = Duration::from_millis(50);

/// Fetches playlists with the `curl` command.
#[derive(Debug, Clone)]
pub struct CurlPlaylistSource {
    program: Option<OsString>,
    max_bytes: usize,
    user_agent: String,
}

impl Default for CurlPlaylistSource {
    fn default() -> Self {
        Self {
            program: None,
            max_bytes: MAX_BYTES,
            user_agent: format!("radio-slate/{}", env!("CARGO_PKG_VERSION")),
        }
    }
}

/// The resolver the apps use: playlists fetched with `curl`.
#[must_use]
pub fn curl_resolver() -> Arc<dyn StreamResolver> {
    Arc::new(PlaylistResolver::new(Arc::new(
        CurlPlaylistSource::default(),
    )))
}

impl CurlPlaylistSource {
    /// A source that runs `program` instead of the default `curl`.
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: Some(program.into()),
            ..Self::default()
        }
    }

    fn command(&self, url: &Url, timeout: Duration) -> std::io::Result<Command> {
        let request = CurlRequest {
            url: url.as_str(),
            allow_http: true,
            follow_redirects: true,
            timeout,
            user_agent: &self.user_agent,
        };
        let mut command = match &self.program {
            Some(program) => request.command_for(program),
            None => request.command()?,
        };
        // No `--fail`: the response is judged by its headers.
        // `--http0.9` allows legacy SHOUTcast v1 `ICY 200 OK` responses;
        // `parse_head` still rejects non-HTTP/non-ICY responses.
        command
            .args([
                "--http0.9",
                "--suppress-connect-headers",
                "--dump-header",
                "-",
                "--output",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        Ok(command)
    }
}

impl PlaylistSource for CurlPlaylistSource {
    fn fetch(&self, url: &Url, timeout: Duration) -> PlaylistResponse {
        self.fetch_until(url, timeout, &AtomicBool::new(false))
    }

    /// Kills `curl`, closing its connection, once `abandon` is set or the
    /// timeout has passed, whichever comes first.
    fn fetch_until(&self, url: &Url, timeout: Duration, abandon: &AtomicBool) -> PlaylistResponse {
        let Ok(mut child) = self.command(url, timeout).and_then(|mut cmd| cmd.spawn()) else {
            return PlaylistResponse::Unreachable;
        };
        let Some(stdout) = child.stdout.take() else {
            finish(child, false);
            return PlaylistResponse::Unreachable;
        };
        let child = Mutex::new(Some(child));
        let (done, finished) = mpsc::channel::<()>();
        let deadline = Instant::now() + timeout + KILL_GRACE;
        let child_ref = &child;
        let read = std::thread::scope(|scope| {
            let _watchdog = std::thread::Builder::new()
                .name("playlist-curl-watchdog".to_string())
                .spawn_scoped(scope, move || {
                    loop {
                        let left = deadline.saturating_duration_since(Instant::now());
                        if finished.recv_timeout(left.min(ABANDON_POLL))
                            != Err(RecvTimeoutError::Timeout)
                        {
                            return;
                        }
                        if abandon.load(Ordering::Relaxed) || Instant::now() >= deadline {
                            if let Some(child) = child_ref
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .as_mut()
                            {
                                let _ = child.kill();
                            }
                            return;
                        }
                    }
                });
            let read = read_response(stdout, url, self.max_bytes);
            drop(done);
            read
        });
        let child = child.into_inner().unwrap_or_else(PoisonError::into_inner);
        let Some(child) = child else {
            return PlaylistResponse::Unreachable;
        };
        match read {
            Outcome::Done(response) => {
                finish(child, false);
                response
            }
            Outcome::Complete { body, final_url } => {
                // A transfer curl gave up on (timeout, reset) is not a whole
                // playlist.
                if finish(child, true) {
                    PlaylistResponse::Body {
                        text: playlist_text(body),
                        final_url,
                    }
                } else {
                    PlaylistResponse::Unreachable
                }
            }
        }
    }
}

/// Reap `child`. When `wait` is false it is killed first. Returns whether it
/// exited successfully.
fn finish(mut child: Child, wait: bool) -> bool {
    if !wait {
        let _ = child.kill();
    }
    child.wait().is_ok_and(|status| status.success())
}

enum Outcome {
    /// Decided without the rest of the output.
    Done(PlaylistResponse),
    /// The whole body, once curl closed its output.
    Complete { body: Vec<u8>, final_url: Url },
}

struct Response {
    status: u16,
    content_type: Option<String>,
    content_length: Option<u64>,
    location: Option<String>,
}

/// Reads curl's output: every response's headers (`--dump-header -`), then
/// the final response's body.
fn read_response(stdout: ChildStdout, url: &Url, max_bytes: usize) -> Outcome {
    let mut output = Output {
        stdout,
        buffer: Vec::new(),
        eof: false,
    };
    let mut final_url = url.clone();
    let mut header_bytes = 0usize;
    let response = loop {
        let Some(block) =
            output.header_block(MAX_HEADER_BYTES - header_bytes.min(MAX_HEADER_BYTES))
        else {
            return Outcome::Done(PlaylistResponse::Unreachable);
        };
        header_bytes += block.len();
        let Some(response) = parse_head(&block) else {
            return Outcome::Done(PlaylistResponse::Unreachable);
        };
        match response.status {
            100..=199 => continue,
            300..=399 if output.next_is_head() => {
                // curl followed the redirect: the next response is the new
                // URL's. Relative entries resolve against where it ended.
                if let Some(next) = response
                    .location
                    .as_deref()
                    .and_then(|location| final_url.join(location).ok())
                {
                    final_url = next;
                }
            }
            _ => break response,
        }
    };
    if !(200..=299).contains(&response.status) {
        return Outcome::Done(PlaylistResponse::Unreachable);
    }
    let content_type = response.content_type.as_deref();
    let typed = entries::format_of_content_type(content_type).is_some();
    if !typed && entries::is_media_content_type(content_type) {
        return Outcome::Done(PlaylistResponse::Media);
    }
    if !typed && entries::is_html_content_type(content_type) {
        return Outcome::Done(PlaylistResponse::Unreachable);
    }
    if response
        .content_length
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Outcome::Done(PlaylistResponse::TooLarge);
    }
    match output.body(max_bytes) {
        Body::Binary => Outcome::Done(PlaylistResponse::Media),
        Body::TooLarge => Outcome::Done(PlaylistResponse::TooLarge),
        Body::Complete(body) => Outcome::Complete {
            body,
            final_url: if entries::is_playable(&final_url) {
                final_url
            } else {
                url.clone()
            },
        },
    }
}

enum Body {
    Complete(Vec<u8>),
    Binary,
    TooLarge,
}

struct Output {
    stdout: ChildStdout,
    buffer: Vec<u8>,
    eof: bool,
}

impl Output {
    /// Reads more output into the buffer. `false` at the end or on an error.
    fn fill(&mut self) -> bool {
        if self.eof {
            return false;
        }
        let mut chunk = [0u8; 8192];
        match self.stdout.read(&mut chunk) {
            Ok(0) | Err(_) => {
                self.eof = true;
                false
            }
            Ok(read) => {
                self.buffer.extend_from_slice(&chunk[..read]);
                true
            }
        }
    }

    /// The next header block, without its blank line, taken out of the
    /// buffer. `None` at the end of the output or past `limit` bytes.
    fn header_block(&mut self, limit: usize) -> Option<Vec<u8>> {
        let mut scanned = 0;
        loop {
            if let Some((length, consumed)) = header_end(&self.buffer, scanned) {
                if length > limit {
                    return None;
                }
                let block = self.buffer[..length].to_vec();
                self.buffer.drain(..consumed);
                return Some(block);
            }
            if self.buffer.len() > limit {
                return None;
            }
            // A terminator can straddle the read boundary by three bytes.
            scanned = self.buffer.len().saturating_sub(3);
            if !self.fill() {
                return None;
            }
        }
    }

    /// Whether another response's headers follow: curl printed a redirect's
    /// headers and went on to the next URL.
    fn next_is_head(&mut self) -> bool {
        while self.buffer.len() < 5 && self.fill() {}
        self.buffer.starts_with(b"HTTP/") || self.buffer.starts_with(b"ICY ")
    }

    /// The body, at most `max_bytes` of it.
    fn body(&mut self, max_bytes: usize) -> Body {
        let mut checked = false;
        loop {
            if !checked && (self.buffer.len() >= BINARY_SNIFF_BYTES || self.eof) {
                checked = true;
                let head = &self.buffer[..self.buffer.len().min(BINARY_SNIFF_BYTES)];
                if head.contains(&0) {
                    return Body::Binary;
                }
            }
            if self.buffer.len() > max_bytes {
                return Body::TooLarge;
            }
            if self.eof {
                return Body::Complete(std::mem::take(&mut self.buffer));
            }
            self.fill();
        }
    }
}

/// Where the header block that starts the buffer ends: its length, and the
/// bytes it takes with its blank line. Accepts CRLF or bare LF lines.
fn header_end(buffer: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut index = from;
    while index < buffer.len() {
        let newline = index + buffer[index..].iter().position(|&byte| byte == b'\n')?;
        match (buffer.get(newline + 1), buffer.get(newline + 2)) {
            (Some(b'\n'), _) => return Some((newline, newline + 2)),
            (Some(b'\r'), Some(b'\n')) => return Some((newline, newline + 3)),
            _ => index = newline + 1,
        }
    }
    None
}

/// The status line and the headers the reader needs, from one block.
fn parse_head(block: &[u8]) -> Option<Response> {
    let text = String::from_utf8_lossy(block);
    let mut lines = text.lines();
    let status_line = lines.next()?.trim();
    let mut parts = status_line.split_whitespace();
    let protocol = parts.next()?;
    if !(protocol.starts_with("HTTP/") || protocol == "ICY") {
        return None;
    }
    let status = parts.next()?.parse().ok()?;
    let mut response = Response {
        status,
        content_type: None,
        content_length: None,
        location: None,
    };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-type" => response.content_type = Some(value.to_string()),
            "content-length" => response.content_length = value.parse().ok(),
            "location" => response.location = Some(value.to_string()),
            _ => {}
        }
    }
    Some(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_header_ends_with_crlf_or_lf() {
        assert_eq!(
            header_end(b"HTTP/1.1 200\r\nA: b\r\n\r\nbody", 0),
            Some((19, 22))
        );
        assert_eq!(header_end(b"HTTP/1.1 200\nA: b\n\nbody", 0), Some((17, 19)));
        assert_eq!(header_end(b"HTTP/1.1 200\r\nA: b\r\n", 0), None);
    }

    #[test]
    fn parses_status_and_the_headers_it_needs() {
        let response = parse_head(
            b"HTTP/2 302\r\nLocation: /next.pls\r\ncontent-type: Audio/X-SCPLS\r\nContent-Length: 12",
        )
        .unwrap();
        assert_eq!(response.status, 302);
        assert_eq!(response.location.as_deref(), Some("/next.pls"));
        assert_eq!(response.content_type.as_deref(), Some("Audio/X-SCPLS"));
        assert_eq!(response.content_length, Some(12));
        assert_eq!(parse_head(b"ICY 200 OK").unwrap().status, 200);
        assert!(parse_head(b"<html>").is_none());
    }

    #[test]
    fn a_missing_curl_is_unreachable() {
        let source = CurlPlaylistSource::with_program("radio-slate-no-such-curl");
        let url = Url::parse("http://127.0.0.1:9/list.pls").unwrap();
        assert_eq!(
            source.fetch(&url, Duration::from_secs(1)),
            PlaylistResponse::Unreachable
        );
    }
}
