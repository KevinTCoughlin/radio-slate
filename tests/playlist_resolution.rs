#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::dbg_macro,
    clippy::todo,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! Playlist station URLs at play time: the resolver's limits over a fake
//! network (ported from shoutkit-android#383's `PlaylistResolverTest`), the
//! `curl` source against a server on 127.0.0.1, and the playback service's
//! fall-over and reconnect rules with a scripted player.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_slate::application::playlist::entries::MAX_BYTES;
use radio_slate::application::playlist::resolver::{MAX_ENTRIES, TIMEOUT};
use radio_slate::application::playlist::{
    PlaylistFailure, PlaylistResolution, PlaylistResolver, PlaylistResponse, PlaylistSource,
    StreamResolver,
};
use radio_slate::application::{
    AudioPlayback, PlaybackService, PlayerExit, PlayerFault, ReconnectPolicy,
};
use radio_slate::domain::{PlaybackError, PlaybackState, Station};
use radio_slate::infrastructure::{CurlPlaylistSource, InMemoryStationRepository};
use url::Url;

const TOP: &str = "https://radio.example/listen.pls";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/playlists/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    String::from_utf8(std::fs::read(path).unwrap()).unwrap()
}

// ── resolver over a fake network ──────────────────────────────────────────────

/// Serves `routes`; an unknown URL is unreachable. Every request is recorded.
#[derive(Default)]
struct FakeNetwork {
    routes: HashMap<String, PlaylistResponse>,
    requests: Mutex<Vec<String>>,
    delay: Duration,
}

impl FakeNetwork {
    fn new(routes: impl IntoIterator<Item = (String, PlaylistResponse)>) -> Arc<Self> {
        Arc::new(Self {
            routes: routes.into_iter().collect(),
            ..Self::default()
        })
    }

    fn slow(
        routes: impl IntoIterator<Item = (String, PlaylistResponse)>,
        delay: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            routes: routes.into_iter().collect(),
            delay,
            ..Self::default()
        })
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl PlaylistSource for FakeNetwork {
    fn fetch(&self, url: &Url, _timeout: Duration) -> PlaylistResponse {
        self.requests.lock().unwrap().push(url.to_string());
        // Ignores the timeout on purpose: the resolver must not wait anyway.
        std::thread::sleep(self.delay);
        self.routes
            .get(url.as_str())
            .cloned()
            .unwrap_or(PlaylistResponse::Unreachable)
    }
}

fn body(text: &str, final_url: &str) -> PlaylistResponse {
    PlaylistResponse::Body {
        text: text.to_string(),
        final_url: Url::parse(final_url).unwrap(),
    }
}

fn route(url: &str, response: PlaylistResponse) -> (String, PlaylistResponse) {
    (url.to_string(), response)
}

fn resolve(network: &Arc<FakeNetwork>, url: &str) -> PlaylistResolution {
    let source: Arc<dyn PlaylistSource> = network.clone();
    PlaylistResolver::new(source).resolve_url(url, &AtomicBool::new(false))
}

fn streams(urls: &[&str]) -> PlaylistResolution {
    PlaylistResolution::Streams(urls.iter().map(ToString::to_string).collect())
}

#[test]
fn turns_a_pls_into_its_streams_at_most_five() {
    let network = FakeNetwork::new([route(TOP, body(&fixture("somafm-groovesalad.pls"), TOP))]);
    let PlaylistResolution::Streams(urls) = resolve(&network, TOP) else {
        panic!("expected streams");
    };
    assert_eq!(urls.len(), MAX_ENTRIES);
    assert_eq!(urls[0], "https://ice1.somafm.com/groovesalad-128-mp3");
}

#[test]
fn a_server_that_sends_audio_at_a_playlist_name_is_the_stream() {
    let network = FakeNetwork::new([route(TOP, PlaylistResponse::Media)]);
    assert_eq!(resolve(&network, TOP), PlaylistResolution::NotPlaylist);
}

#[test]
fn a_url_the_player_may_not_open_is_never_requested() {
    let network = FakeNetwork::new([]);
    for url in [
        "content://media/x.pls",
        "http://user:pw@a.example/x.pls",
        "not a url",
    ] {
        assert_eq!(
            resolve(&network, url),
            PlaylistResolution::NotPlaylist,
            "{url}"
        );
    }
    assert!(network.requests().is_empty());
}

#[test]
fn follows_nested_playlists_two_levels_deep_and_no_further() {
    let network = FakeNetwork::new([
        route(
            "https://a.example/0.m3u",
            body("https://a.example/1.pls", "https://a.example/0.m3u"),
        ),
        route(
            "https://a.example/1.pls",
            body(
                "[playlist]\nFile1=https://a.example/2.xspf",
                "https://a.example/1.pls",
            ),
        ),
        route(
            "https://a.example/2.xspf",
            body(
                "<playlist><trackList><track><location>https://a.example/3.asx</location></track>\
                 <track><location>https://a.example/two-deep.mp3</location></track></trackList></playlist>",
                "https://a.example/2.xspf",
            ),
        ),
        route(
            "https://a.example/3.asx",
            body(
                "<asx><entry><ref href=\"https://a.example/too-deep.mp3\"/></entry></asx>",
                "https://a.example/3.asx",
            ),
        ),
    ]);
    assert_eq!(
        resolve(&network, "https://a.example/0.m3u"),
        streams(&["https://a.example/two-deep.mp3"])
    );
    assert!(
        !network
            .requests()
            .contains(&"https://a.example/3.asx".to_string())
    );
}

#[test]
fn tries_at_most_five_entries_nested_ones_included() {
    let mut routes = vec![route(
        TOP,
        body(
            &(0..40)
                .map(|n| format!("https://a.example/nested-{n}.m3u"))
                .collect::<Vec<_>>()
                .join("\n"),
            TOP,
        ),
    )];
    for index in 0..40 {
        let url = format!("https://a.example/nested-{index}.m3u");
        let text = (0..10)
            .map(|n| format!("https://a.example/{index}-{n}.mp3"))
            .collect::<Vec<_>>()
            .join("\n");
        routes.push(route(&url, body(&text, &url)));
    }
    let network = FakeNetwork::new(routes);
    assert_eq!(
        resolve(&network, TOP),
        streams(&[
            "https://a.example/0-0.mp3",
            "https://a.example/0-1.mp3",
            "https://a.example/0-2.mp3",
            "https://a.example/0-3.mp3",
        ])
    );
    assert_eq!(network.requests().len(), 2);
}

#[test]
fn rejects_a_playlist_that_points_to_itself() {
    let network = FakeNetwork::new([route(
        TOP,
        body(
            &format!("[playlist]\nFile1={TOP}\nFile2={TOP}#again\nFile3=listen.pls"),
            TOP,
        ),
    )]);
    assert_eq!(
        resolve(&network, TOP),
        PlaylistResolution::Failed(PlaylistFailure::NoStream)
    );
    assert_eq!(network.requests(), [TOP]);
}

#[test]
fn a_playlist_redirected_elsewhere_is_not_fetched_again_from_its_new_home() {
    let moved = "https://cdn.example/listen.pls";
    let network = FakeNetwork::new([route(
        TOP,
        body(&format!("[playlist]\nFile1={moved}"), moved),
    )]);
    assert_eq!(
        resolve(&network, TOP),
        PlaylistResolution::Failed(PlaylistFailure::NoStream)
    );
    assert_eq!(network.requests(), [TOP]);
}

#[test]
fn stops_a_loop_between_two_playlists() {
    let network = FakeNetwork::new([
        route(
            "https://a.example/a.m3u",
            body("https://a.example/b.m3u", "https://a.example/a.m3u"),
        ),
        route(
            "https://a.example/b.m3u",
            body("https://a.example/a.m3u", "https://a.example/b.m3u"),
        ),
    ]);
    assert_eq!(
        resolve(&network, "https://a.example/a.m3u"),
        PlaylistResolution::Failed(PlaylistFailure::NoStream)
    );
    assert_eq!(network.requests().len(), 2);
}

#[test]
fn resolves_relative_entries_against_the_playlists_final_url() {
    let moved = "https://cdn.example/lists/live.m3u";
    let network = FakeNetwork::new([route(TOP, body("live.mp3\n/root.aac", moved))]);
    assert_eq!(
        resolve(&network, TOP),
        streams(&[
            "https://cdn.example/lists/live.mp3",
            "https://cdn.example/root.aac"
        ])
    );
}

#[test]
fn a_body_over_the_cap_is_too_large() {
    let network = FakeNetwork::new([route(TOP, PlaylistResponse::TooLarge)]);
    assert_eq!(
        resolve(&network, TOP),
        PlaylistResolution::Failed(PlaylistFailure::TooLarge)
    );
    let nested = "https://a.example/big.pls";
    let network = FakeNetwork::new([
        route(TOP, body(nested, TOP)),
        route(nested, PlaylistResponse::TooLarge),
    ]);
    assert_eq!(
        resolve(&network, TOP),
        PlaylistResolution::Failed(PlaylistFailure::TooLarge)
    );
}

#[test]
fn real_hls_at_a_playlist_name_is_played_as_hls_never_read_as_a_list() {
    let url = "https://a.example/bbc_radio_one.m3u";
    let network = FakeNetwork::new([route(url, body(&fixture("bbc-hls-master.m3u8"), url))]);
    assert_eq!(resolve(&network, url), PlaylistResolution::Hls);
    assert_eq!(network.requests(), [url]);
}

#[test]
fn hls_entries_are_streams_without_a_request() {
    let network = FakeNetwork::new([route(
        TOP,
        body("[playlist]\nFile1=https://a.example/live/master.m3u8", TOP),
    )]);
    assert_eq!(
        resolve(&network, TOP),
        streams(&["https://a.example/live/master.m3u8"])
    );
    assert_eq!(network.requests(), [TOP]);
}

#[test]
fn a_nested_playlist_that_is_hls_or_audio_is_a_stream() {
    let nested = "https://a.example/live.m3u";
    let network = FakeNetwork::new([
        route(TOP, body(nested, TOP)),
        route(nested, body(&fixture("bbc-hls-master.m3u8"), nested)),
    ]);
    assert_eq!(resolve(&network, TOP), streams(&[nested]));
    let network = FakeNetwork::new([
        route(TOP, body(nested, TOP)),
        route(nested, PlaylistResponse::Media),
    ]);
    assert_eq!(resolve(&network, TOP), streams(&[nested]));
}

#[test]
fn an_unreachable_playlist_is_unreachable() {
    assert_eq!(
        resolve(&FakeNetwork::new([]), TOP),
        PlaylistResolution::Failed(PlaylistFailure::Unreachable)
    );
    let nested = "https://a.example/gone.pls";
    assert_eq!(
        resolve(&FakeNetwork::new([route(TOP, body(nested, TOP))]), TOP),
        PlaylistResolution::Failed(PlaylistFailure::Unreachable)
    );
}

#[test]
fn gives_up_once_the_deadline_has_passed_even_if_the_source_does_not() {
    let routes: Vec<_> = (0..5)
        .map(|n| {
            let url = format!("https://a.example/{n}.m3u");
            let text = format!(
                "https://a.example/{}.m3u\nhttps://a.example/s{n}.mp3",
                n + 1
            );
            route(&url, body(&text, &url))
        })
        .collect();
    // Each request takes 60% of the deadline and ignores its timeout.
    let network = FakeNetwork::slow(routes, Duration::from_millis(240));
    let source: Arc<dyn PlaylistSource> = network.clone();
    let resolver = PlaylistResolver::new(source).with_timeout(Duration::from_millis(400));
    let started = Instant::now();
    let result = resolver.resolve_url("https://a.example/0.m3u", &AtomicBool::new(false));
    let elapsed = started.elapsed();
    // The second request ends past the deadline; nothing it found is walked.
    assert_eq!(
        result,
        PlaylistResolution::Failed(PlaylistFailure::Unreachable)
    );
    assert_eq!(network.requests().len(), 2);
    assert!(elapsed < Duration::from_millis(700), "{elapsed:?}");
}

#[test]
fn entries_found_before_the_deadline_are_kept() {
    #[derive(Default)]
    struct SlowChild(AtomicBool);

    impl PlaylistSource for SlowChild {
        fn fetch(&self, url: &Url, timeout: Duration) -> PlaylistResponse {
            if url.as_str() == TOP {
                // Give the first entry the full budget even on busy runners.
                body("https://a.example/s.mp3\nhttps://a.example/slow.pls", TOP)
            } else {
                self.0.store(true, Ordering::Relaxed);
                // Make only the nested response arrive after the deadline.
                std::thread::sleep(timeout + Duration::from_millis(10));
                body("https://a.example/too-late.mp3", url.as_str())
            }
        }
    }

    let source = Arc::new(SlowChild::default());
    let resolver = PlaylistResolver::new(source.clone()).with_timeout(Duration::from_secs(1));
    assert_eq!(
        resolver.resolve_url(TOP, &AtomicBool::new(false)),
        streams(&["https://a.example/s.mp3"])
    );
    assert!(source.0.load(Ordering::Relaxed));
}

#[test]
fn a_cancelled_resolution_stops_between_requests() {
    let network = FakeNetwork::new([route(TOP, body("https://a.example/a.pls", TOP))]);
    let source: Arc<dyn PlaylistSource> = network.clone();
    let cancel = AtomicBool::new(true);
    assert_eq!(
        PlaylistResolver::new(source).resolve_url(TOP, &cancel),
        PlaylistResolution::Failed(PlaylistFailure::Unreachable)
    );
    assert!(network.requests().is_empty());
}

// ── curl against a server on 127.0.0.1 ────────────────────────────────────────

enum Reply {
    Raw(Vec<u8>),
    /// Headers, then `chunk` until the client goes away (at most 20 s).
    Endless(String, Vec<u8>),
    /// Accept and never answer.
    Hang,
}

type Handler = dyn Fn(&str) -> Reply + Send + Sync;

/// A tiny HTTP/1.1 server on 127.0.0.1 that answers by path. Returns its
/// base URL and the paths it was asked for.
fn serve(handler: Arc<Handler>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let handler = Arc::clone(&handler);
            let seen = Arc::clone(&seen);
            std::thread::spawn(move || answer(stream, &*handler, &seen));
        }
    });
    (base, requests)
}

fn answer(mut stream: TcpStream, handler: &Handler, seen: &Mutex<Vec<String>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head);
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    seen.lock().unwrap().push(path.clone());
    match handler(&path) {
        Reply::Raw(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Endless(headers, chunk) => {
            let started = Instant::now();
            if stream.write_all(headers.as_bytes()).is_err() {
                return;
            }
            while started.elapsed() < Duration::from_secs(20) {
                if stream.write_all(&chunk).is_err() {
                    return;
                }
            }
        }
        Reply::Hang => std::thread::sleep(Duration::from_secs(15)),
    }
}

fn http(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut out = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut bytes = out.into_bytes();
    bytes.extend_from_slice(body);
    Reply::Raw(bytes)
}

fn have_curl() -> bool {
    let found = Command::new("curl")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !found {
        eprintln!("skipping: curl is not installed");
    }
    found
}

fn playlist_server() -> (String, Arc<Mutex<Vec<String>>>) {
    serve(Arc::new(|path: &str| match path {
        "/listen.pls" => http("302 Found", &[("Location", "/lists/real.pls")], b""),
        "/lists/real.pls" => http(
            "200 OK",
            &[("Content-Type", "audio/x-scpls")],
            b"[playlist]\r\nFile1=dead.mp3\r\nFile2=/live.mp3\r\nNumberOfEntries=2\r\n",
        ),
        "/huge-declared.pls" => Reply::Raw(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: audio/x-scpls\r\nContent-Length: {}\r\n\r\n",
                MAX_BYTES + 1
            )
            .into_bytes(),
        ),
        "/endless.pls" => Reply::Endless(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n".to_string(),
            b"http://127.0.0.1/x.mp3\n".repeat(64),
        ),
        "/audio.pls" => Reply::Endless(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\n\r\n".to_string(),
            vec![0xFF; 4096],
        ),
        "/binary.pls" => Reply::Endless(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n".to_string(),
            vec![0x49, 0x44, 0x33, 0x00, 0x01, 0x02],
        ),
        "/page.pls" => http(
            "200 OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            b"<html>Sign in</html>",
        ),
        "/hang.pls" => Reply::Hang,
        "/listen" => http(
            "200 OK",
            &[("Content-Type", "application/octet-stream")],
            b"<asx><ref href=\"/live.mp3\"/></asx>",
        ),
        _ => http("404 Not Found", &[("Content-Type", "text/plain")], b"gone"),
    }))
}

fn fetch(base: &str, path: &str, timeout: Duration) -> PlaylistResponse {
    let url = Url::parse(&format!("{base}{path}")).unwrap();
    CurlPlaylistSource::default().fetch(&url, timeout)
}

#[test]
fn curl_follows_redirects_and_reports_the_final_url() {
    if !have_curl() {
        return;
    }
    let (base, _) = playlist_server();
    let PlaylistResponse::Body { text, final_url } =
        fetch(&base, "/listen.pls", Duration::from_secs(5))
    else {
        panic!("expected a body");
    };
    assert!(text.contains("File1=dead.mp3"), "{text}");
    assert_eq!(final_url.as_str(), format!("{base}/lists/real.pls"));
}

#[test]
fn curl_refuses_what_is_not_a_playlist() {
    if !have_curl() {
        return;
    }
    let (base, _) = playlist_server();
    let timeout = Duration::from_secs(5);
    assert_eq!(
        fetch(&base, "/huge-declared.pls", timeout),
        PlaylistResponse::TooLarge
    );
    assert_eq!(
        fetch(&base, "/page.pls", timeout),
        PlaylistResponse::Unreachable
    );
    assert_eq!(
        fetch(&base, "/missing.pls", timeout),
        PlaylistResponse::Unreachable
    );
    let started = Instant::now();
    assert_eq!(
        fetch(&base, "/endless.pls", timeout),
        PlaylistResponse::TooLarge
    );
    assert_eq!(fetch(&base, "/audio.pls", timeout), PlaylistResponse::Media);
    assert_eq!(
        fetch(&base, "/binary.pls", timeout),
        PlaylistResponse::Media
    );
    // None of the endless bodies is read to the timeout.
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn curl_gives_up_on_a_server_that_never_answers() {
    if !have_curl() {
        return;
    }
    let (base, _) = playlist_server();
    let started = Instant::now();
    assert_eq!(
        fetch(&base, "/hang.pls", Duration::from_millis(800)),
        PlaylistResponse::Unreachable
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn curl_resolver_reads_relative_entries_against_the_redirected_url() {
    if !have_curl() {
        return;
    }
    let (base, requests) = playlist_server();
    let resolver = PlaylistResolver::new(Arc::new(CurlPlaylistSource::default()));
    assert_eq!(
        resolver.resolve_url(&format!("{base}/listen.pls"), &AtomicBool::new(false)),
        PlaylistResolution::Streams(vec![
            format!("{base}/lists/dead.mp3"),
            format!("{base}/live.mp3"),
        ])
    );
    assert_eq!(
        *requests.lock().unwrap(),
        ["/listen.pls", "/lists/real.pls"]
    );
}

/// Stopping, or playing another station, while a playlist is being read
/// closes that request at once, rather than leaving `curl` connected until
/// its deadline (sir-ios#6: an old connection left open beside the new).
#[test]
fn stopping_while_a_playlist_is_fetched_closes_its_connection() {
    if !have_curl() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (accepted_tx, accepted) = std::sync::mpsc::channel();
    let (closed_tx, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = accepted_tx.send(());
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let mut buffer = [0u8; 1024];
        // Read the request, never answer, and note when the client leaves.
        while matches!(stream.read(&mut buffer), Ok(read) if read > 0) {}
        let _ = closed_tx.send(Instant::now());
    });
    let resolver: Arc<dyn StreamResolver> = Arc::new(PlaylistResolver::new(Arc::new(
        CurlPlaylistSource::default(),
    )));
    let mut h = harness(
        &format!("{base}/held.pls"),
        ScriptedPlayer::default(),
        resolver,
        policy(0),
    );
    h.service.play_selected().unwrap();
    accepted.recv_timeout(Duration::from_secs(5)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let stopped = Instant::now();
    assert_eq!(h.service.stop().unwrap(), PlaybackState::Stopped);
    let closed = closed.recv_timeout(Duration::from_secs(14)).unwrap();
    let open_for = closed.saturating_duration_since(stopped);
    assert!(
        open_for < Duration::from_secs(2),
        "open {open_for:?} after stop"
    );
    assert!(h.plays().is_empty());
}

// ── the playback service ──────────────────────────────────────────────────────

/// A player whose processes end as scripted per URL: each play of a URL takes
/// the next exit from its queue, and `None` (or an empty queue) keeps it
/// running.
#[derive(Default)]
struct ScriptedPlayer {
    script: Mutex<HashMap<String, VecDeque<Option<PlayerExit>>>>,
    plays: Arc<Mutex<Vec<String>>>,
    running: Mutex<Option<Option<PlayerExit>>>,
    last_exit: Mutex<Option<PlayerExit>>,
    fault_details: Option<String>,
    fail_start: bool,
    /// URLs that report when they start: this long after each play, or
    /// never for `Duration::MAX`. Other URLs cannot tell.
    start_after: HashMap<String, Duration>,
    current: Mutex<Option<(String, Instant)>>,
}

impl ScriptedPlayer {
    fn new(script: &[(&str, &[Option<PlayerExit>])]) -> Self {
        Self {
            script: Mutex::new(
                script
                    .iter()
                    .map(|(url, exits)| (url.to_string(), exits.iter().copied().collect()))
                    .collect(),
            ),
            ..Self::default()
        }
    }
}

impl AudioPlayback for ScriptedPlayer {
    fn play_station(&self, station: &Station) -> Result<(), PlaybackError> {
        if self.fail_start {
            return Err(PlaybackError::PlayerUnavailable("no player".into()));
        }
        self.plays.lock().unwrap().push(station.url.clone());
        let exit = self
            .script
            .lock()
            .unwrap()
            .get_mut(&station.url)
            .and_then(VecDeque::pop_front)
            .flatten();
        *self.running.lock().unwrap() = Some(exit);
        *self.current.lock().unwrap() = Some((station.url.clone(), Instant::now()));
        Ok(())
    }

    fn stop_playback(&self) -> Result<(), PlaybackError> {
        *self.running.lock().unwrap() = None;
        Ok(())
    }

    fn playback_started(&self) -> Option<bool> {
        let current = self.current.lock().unwrap();
        let (url, since) = current.as_ref()?;
        let after = self.start_after.get(url)?;
        Some(since.elapsed() >= *after)
    }

    fn is_active(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        match *running {
            Some(None) => true,
            Some(Some(exit)) => {
                *running = None;
                *self.last_exit.lock().unwrap() = Some(exit);
                false
            }
            None => false,
        }
    }

    fn last_exit(&self) -> Option<PlayerExit> {
        *self.last_exit.lock().unwrap()
    }

    fn fault_details(&self) -> Option<String> {
        self.fault_details.clone()
    }
}

/// Answers each read with the next scripted resolution, counting reads.
struct ScriptedResolver {
    answers: Mutex<VecDeque<PlaylistResolution>>,
    calls: AtomicUsize,
    delay: Duration,
}

impl ScriptedResolver {
    fn new(answers: Vec<PlaylistResolution>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.into()),
            calls: AtomicUsize::new(0),
            delay: Duration::ZERO,
        })
    }
}

impl StreamResolver for ScriptedResolver {
    fn resolve(&self, _url: &str, _cancel: &AtomicBool) -> PlaylistResolution {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(PlaylistResolution::Failed(PlaylistFailure::Unreachable))
    }
}

const FAILED: Option<PlayerExit> = Some(PlayerExit::Failed);
const PLAYED: Option<PlayerExit> = Some(PlayerExit::Played);
const RUNS: Option<PlayerExit> = None;

fn policy(max_reconnects: u32) -> ReconnectPolicy {
    ReconnectPolicy {
        max_reconnects,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        outage_limit: Duration::ZERO,
        stable_after: Duration::from_secs(3600),
        start_timeout: Duration::from_secs(3600),
    }
}

struct Harness {
    service: PlaybackService<InMemoryStationRepository, ScriptedPlayer>,
    plays: Arc<Mutex<Vec<String>>>,
}

fn harness(
    url: &str,
    player: ScriptedPlayer,
    resolver: Arc<dyn StreamResolver>,
    reconnect: ReconnectPolicy,
) -> Harness {
    let station = Station::new("Test FM", url, "test").unwrap();
    let repository = InMemoryStationRepository::with_seed_stations(vec![station.clone()]);
    let plays = Arc::clone(&player.plays);
    let mut service =
        PlaybackService::new(repository, player, resolver).with_reconnect_policy(reconnect);
    service.select_station(&station.id).unwrap();
    Harness { service, plays }
}

impl Harness {
    /// Poll until playback settles: stopped, or playing with the player
    /// still running for a few polls in a row.
    fn settle(&mut self) -> PlaybackState {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut steady = 0;
        while Instant::now() < deadline {
            let state = self.service.reconcile_playback();
            match state {
                PlaybackState::Stopped => return state,
                PlaybackState::Playing(_) => {
                    steady += 1;
                    if steady >= 5 {
                        return state;
                    }
                }
                PlaybackState::Buffering(_) => steady = 0,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("playback did not settle");
    }

    fn plays(&self) -> Vec<String> {
        self.plays.lock().unwrap().clone()
    }

    /// Poll for `duration`, or until playback stops.
    fn run_for(&mut self, duration: Duration) -> PlaybackState {
        let deadline = Instant::now() + duration;
        loop {
            let state = self.service.reconcile_playback();
            if state == PlaybackState::Stopped || Instant::now() >= deadline {
                return state;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A player that knows when each URL starts: `starts` lists how long after
/// a play each one does, `Duration::MAX` for never.
fn starting_player(
    script: &[(&str, &[Option<PlayerExit>])],
    starts: &[(&str, Duration)],
) -> ScriptedPlayer {
    ScriptedPlayer {
        start_after: starts
            .iter()
            .map(|(url, after)| (url.to_string(), *after))
            .collect(),
        ..ScriptedPlayer::new(script)
    }
}

fn ceiling(max_reconnects: u32, start_timeout: Duration) -> ReconnectPolicy {
    ReconnectPolicy {
        start_timeout,
        ..policy(max_reconnects)
    }
}

const NEVER: Duration = Duration::MAX;

const S1: &str = "https://a.example/1.mp3";
const S2: &str = "https://a.example/2.mp3";
const S3: &str = "https://a.example/3.mp3";

#[test]
fn falls_over_through_a_playlist_without_spending_the_reconnect_budget() {
    let player = ScriptedPlayer::new(&[(S1, &[FAILED]), (S2, &[FAILED]), (S3, &[RUNS])]);
    let resolver = ScriptedResolver::new(vec![streams(&[S1, S2, S3])]);
    // No reconnects at all: only fall-over can reach the third entry.
    let mut h = harness(TOP, player, resolver, policy(0));
    assert!(matches!(
        h.service.play_selected().unwrap(),
        PlaybackState::Buffering(_)
    ));
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [S1, S2, S3]);
}

#[test]
fn after_the_last_entry_one_reconnect_retries_the_list() {
    let player = ScriptedPlayer::new(&[(S1, &[FAILED; 4]), (S2, &[FAILED; 4])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2])]),
        policy(1),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.plays(), [S1, S2, S1, S2]);

    let player = ScriptedPlayer::new(&[(S1, &[FAILED; 4]), (S2, &[FAILED; 4])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2])]),
        policy(0),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.plays(), [S1, S2]);
}

#[test]
fn once_an_entry_has_played_reconnects_go_to_that_entry_only() {
    let player = ScriptedPlayer::new(&[
        (S1, &[FAILED; 4]),
        (S2, &[PLAYED, FAILED, FAILED]),
        (S3, &[RUNS]),
    ]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2, S3])]),
        policy(2),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    // S2 played, so its later failures never fall over to S3.
    assert_eq!(h.plays(), [S1, S2, S2, S2]);
}

#[test]
fn a_station_that_played_is_tried_through_an_outage() {
    let outage = |outage_limit| ReconnectPolicy {
        outage_limit,
        ..policy(1)
    };
    let mut exits = vec![PLAYED];
    exits.extend([FAILED; 20]);
    exits.push(RUNS);
    let player = ScriptedPlayer::new(&[(S1, &exits)]);
    let mut h = harness(
        S1,
        player,
        ScriptedResolver::new(vec![]),
        outage(Duration::from_secs(3600)),
    );
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays().len(), 22);

    // It ends once the limit has passed.
    let player = ScriptedPlayer::new(&[(S1, &[&[PLAYED][..], &[FAILED; 2000]].concat())]);
    let mut h = harness(
        S1,
        player,
        ScriptedResolver::new(vec![]),
        outage(Duration::from_millis(100)),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    let error = h.service.take_playback_error().unwrap();
    assert!(error.to_string().contains("reached again"), "{error}");

    // A station that never played, and one that keeps dropping, do not get it.
    for exit in [FAILED, PLAYED] {
        let player = ScriptedPlayer::new(&[(S1, &[exit; 20])]);
        let mut h = harness(
            S1,
            player,
            ScriptedResolver::new(vec![]),
            outage(Duration::from_secs(3600)),
        );
        h.service.play_selected().unwrap();
        assert_eq!(h.settle(), PlaybackState::Stopped);
        assert_eq!(h.plays().len(), 2, "{exit:?}");
    }
}

#[test]
fn an_unusable_player_stops_at_once_unless_it_worked_before() {
    let no_device = Some(PlayerExit::Unusable(PlayerFault::NoSoundDevice));
    let player = ScriptedPlayer::new(&[(S1, &[no_device]), (S2, &[RUNS])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2])]),
        policy(3),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(
        h.service.take_playback_error(),
        Some(PlaybackError::NoSoundDevice)
    );
    assert_eq!(h.plays(), [S1], "another entry would fail the same way");

    let player = ScriptedPlayer::new(&[(S1, &[PLAYED, no_device, RUNS])]);
    let mut h = harness(S1, player, ScriptedResolver::new(vec![]), policy(3));
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [S1, S1, S1]);
}

#[test]
fn an_unusable_player_after_a_drop_still_reports_the_player_fault_when_retries_end() {
    let no_device = Some(PlayerExit::Unusable(PlayerFault::NoSoundDevice));
    let player = ScriptedPlayer::new(&[(S1, &[PLAYED, no_device, no_device])]);
    let mut h = harness(S1, player, ScriptedResolver::new(vec![]), policy(2));
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(
        h.service.take_playback_error(),
        Some(PlaybackError::NoSoundDevice)
    );
    assert_eq!(h.plays(), [S1, S1, S1]);

    let could_not_run = Some(PlayerExit::Unusable(PlayerFault::CouldNotRun));
    let exits = [&[PLAYED][..], &[could_not_run; 2000]].concat();
    let player = ScriptedPlayer {
        fault_details: Some("libmpv.so: cannot open shared object file".into()),
        ..ScriptedPlayer::new(&[(S1, &exits)])
    };
    let mut h = harness(
        S1,
        player,
        ScriptedResolver::new(vec![]),
        ReconnectPolicy {
            outage_limit: Duration::from_millis(40),
            ..policy(1)
        },
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(
        h.service.take_playback_error(),
        Some(PlaybackError::PlayerBroken(Some(
            "libmpv.so: cannot open shared object file".into()
        )))
    );
}

#[test]
fn a_stream_that_played_long_enough_gets_the_budget_back() {
    let player = ScriptedPlayer::new(&[(S1, &[PLAYED, PLAYED, PLAYED, PLAYED, RUNS])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1])]),
        ReconnectPolicy {
            stable_after: Duration::ZERO,
            ..policy(1)
        },
    );
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [S1, S1, S1, S1, S1]);
}

#[test]
fn an_unnamed_url_the_player_cannot_play_is_read_as_a_playlist_once() {
    let station = "https://radio.example/listen";
    let player = ScriptedPlayer::new(&[
        (station, &[FAILED]),
        (S1, &[FAILED, FAILED]),
        (S2, &[FAILED, FAILED]),
    ]);
    let resolver = ScriptedResolver::new(vec![streams(&[S1, S2])]);
    let mut h = harness(station, player, resolver.clone(), policy(1));
    // Not named as a playlist: played at once, with no read first.
    assert!(matches!(
        h.service.play_selected().unwrap(),
        PlaybackState::Playing(_)
    ));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.plays(), [station, S1, S2, S1, S2]);
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn an_unnamed_url_that_is_no_playlist_spends_the_budget_as_before() {
    let station = "https://radio.example/listen";
    let player = ScriptedPlayer::new(&[(station, &[FAILED, FAILED, FAILED])]);
    let resolver = ScriptedResolver::new(vec![PlaylistResolution::NotPlaylist]);
    let mut h = harness(station, player, resolver.clone(), policy(2));
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.plays(), [station, station, station]);
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn audio_and_hls_urls_are_never_read_as_playlists() {
    for station in [
        "https://radio.example/live.mp3",
        "https://radio.example/live.m3u8",
    ] {
        let player = ScriptedPlayer::new(&[(station, &[FAILED, FAILED])]);
        let resolver = ScriptedResolver::new(vec![streams(&[S1])]);
        let mut h = harness(station, player, resolver.clone(), policy(1));
        h.service.play_selected().unwrap();
        assert_eq!(h.settle(), PlaybackState::Stopped);
        assert_eq!(h.plays(), [station, station], "{station}");
        assert_eq!(resolver.calls.load(Ordering::SeqCst), 0, "{station}");
    }
}

#[test]
fn an_unreachable_playlist_plays_the_station_url_and_is_read_again_on_reconnect() {
    let player = ScriptedPlayer::new(&[(TOP, &[FAILED]), (S1, &[RUNS])]);
    let resolver = ScriptedResolver::new(vec![
        PlaylistResolution::Failed(PlaylistFailure::Unreachable),
        streams(&[S1]),
    ]);
    let mut h = harness(TOP, player, resolver.clone(), policy(1));
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [TOP, S1]);
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_playlist_with_nothing_playable_falls_back_to_the_station_url() {
    for failure in [PlaylistFailure::NoStream, PlaylistFailure::TooLarge] {
        let player = ScriptedPlayer::new(&[(TOP, &[RUNS])]);
        let resolver = ScriptedResolver::new(vec![PlaylistResolution::Failed(failure)]);
        let mut h = harness(TOP, player, resolver, policy(0));
        h.service.play_selected().unwrap();
        assert!(matches!(h.settle(), PlaybackState::Playing(_)));
        assert_eq!(h.plays(), [TOP], "{failure:?}");
    }
}

#[test]
fn stopping_while_the_playlist_is_read_drops_the_result() {
    let resolver = Arc::new(ScriptedResolver {
        answers: Mutex::new(VecDeque::from([streams(&[S1])])),
        calls: AtomicUsize::new(0),
        delay: Duration::from_millis(150),
    });
    let mut h = harness(TOP, ScriptedPlayer::default(), resolver, policy(1));
    h.service.play_selected().unwrap();
    assert_eq!(h.service.stop().unwrap(), PlaybackState::Stopped);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(h.service.reconcile_playback(), PlaybackState::Stopped);
    assert!(h.plays().is_empty());
}

#[test]
fn someone_else_stopping_the_player_stops_playback() {
    let player = ScriptedPlayer::new(&[(S1, &[Some(PlayerExit::Interrupted)]), (S2, &[RUNS])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2])]),
        policy(3),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.plays(), [S1]);
}

#[test]
fn a_player_that_cannot_start_after_the_read_reports_why() {
    let player = ScriptedPlayer {
        fail_start: true,
        ..ScriptedPlayer::default()
    };
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1])]),
        policy(1),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(
        h.service.take_playback_error(),
        Some(PlaybackError::PlayerUnavailable("no player".into()))
    );
    assert_eq!(h.service.take_playback_error(), None);
}

#[test]
fn a_source_that_never_starts_gives_way_at_the_ceiling_without_spending_the_budget() {
    // S1 and S2 accept the connection and never send audio; S3 plays.
    let player = starting_player(
        &[(S1, &[RUNS]), (S2, &[RUNS]), (S3, &[RUNS])],
        &[(S1, NEVER), (S2, NEVER), (S3, Duration::ZERO)],
    );
    let resolver = ScriptedResolver::new(vec![streams(&[S1, S2, S3])]);
    // No reconnects: only fall-over can reach the third entry.
    let mut h = harness(TOP, player, resolver, ceiling(0, Duration::from_millis(40)));
    h.service.play_selected().unwrap();
    let state = h.run_for(Duration::from_millis(600));
    assert!(matches!(state, PlaybackState::Playing(_)), "{state:?}");
    assert_eq!(h.plays(), [S1, S2, S3]);
}

#[test]
fn a_station_that_never_starts_stops_with_an_error_in_bounded_time() {
    let station = "https://dj:s3cret@radio.example/live.mp3?token=TOPSECRET";
    let player = starting_player(&[(station, &[RUNS, RUNS])], &[(station, NEVER)]);
    let resolver = ScriptedResolver::new(vec![]);
    let mut h = harness(
        station,
        player,
        resolver.clone(),
        ceiling(1, Duration::from_millis(40)),
    );
    let started = Instant::now();
    h.service.play_selected().unwrap();
    assert_eq!(h.run_for(Duration::from_secs(3)), PlaybackState::Stopped);
    assert!(started.elapsed() < Duration::from_secs(2));
    // One pass, then the one reconnect the policy allows.
    assert_eq!(h.plays(), [station, station]);
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
    let error = h.service.take_playback_error().expect("an error");
    assert!(matches!(error, PlaybackError::StreamFailed(_)), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("Test FM"), "{message}");
    for secret in ["s3cret", "TOPSECRET", "radio.example"] {
        assert!(!message.contains(secret), "{message}");
    }
}

#[test]
fn the_ceiling_starts_at_hand_off_not_before_the_playlist_is_read() {
    // The read takes longer than the ceiling; the entry then starts well
    // within its own window.
    let player = starting_player(&[(S1, &[RUNS])], &[(S1, Duration::from_millis(60))]);
    let resolver = Arc::new(ScriptedResolver {
        answers: Mutex::new(VecDeque::from([streams(&[S1, S2])])),
        calls: AtomicUsize::new(0),
        delay: Duration::from_millis(250),
    });
    let mut h = harness(
        TOP,
        player,
        resolver,
        ceiling(0, Duration::from_millis(150)),
    );
    h.service.play_selected().unwrap();
    let state = h.run_for(Duration::from_millis(700));
    assert!(matches!(state, PlaybackState::Playing(_)), "{state:?}");
    assert_eq!(h.plays(), [S1]);
}

#[test]
fn a_stream_that_started_is_never_cut_by_the_ceiling() {
    let player = starting_player(&[(S1, &[RUNS])], &[(S1, Duration::from_millis(5))]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1, S2])]),
        ceiling(0, Duration::from_millis(30)),
    );
    h.service.play_selected().unwrap();
    let state = h.run_for(Duration::from_millis(300));
    assert!(matches!(state, PlaybackState::Playing(_)), "{state:?}");
    assert_eq!(h.plays(), [S1]);
}

#[test]
fn reconnects_running_out_reports_why_without_the_url() {
    let token_entry = "https://cdn.example/live.mp3?token=TOPSECRET";
    let player = ScriptedPlayer::new(&[(token_entry, &[FAILED, FAILED])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[token_entry])]),
        policy(1),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    let error = h.service.take_playback_error().expect("an error");
    let message = error.to_string();
    assert!(message.contains("Test FM"), "{message}");
    assert!(!message.contains("TOPSECRET"), "{message}");
    assert!(!message.contains("cdn.example"), "{message}");

    // Someone else stopping the player is not an error.
    let player = ScriptedPlayer::new(&[(S1, &[Some(PlayerExit::Interrupted)])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[S1])]),
        policy(1),
    );
    h.service.play_selected().unwrap();
    assert_eq!(h.settle(), PlaybackState::Stopped);
    assert_eq!(h.service.take_playback_error(), None);
}

#[test]
fn the_library_keeps_the_playlist_link_not_its_tokenised_entry() {
    // The entry a playlist resolves to may carry a short-lived token. It
    // lives in the play request only; the station, and so the library,
    // the tray and MPRIS, keep the link the user added.
    let token_entry = "https://cdn.example/live.mp3?token=TOPSECRET";
    let player = ScriptedPlayer::new(&[(token_entry, &[RUNS])]);
    let mut h = harness(
        TOP,
        player,
        ScriptedResolver::new(vec![streams(&[token_entry])]),
        policy(0),
    );
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [token_entry]);
    let selected = h.service.selected_station().unwrap();
    let station = h.service.preview_station(selected.station_id()).unwrap();
    assert_eq!(station.url, TOP);
    assert_eq!(h.service.list_stations()[0].url, TOP);
}

/// The whole path over a real socket: `curl` follows the redirect, relative
/// entries resolve against the new URL, the dead first entry falls over to
/// the second, and an unnamed ASX is read once after the player fails on it.
#[test]
fn plays_a_redirected_playlist_from_a_local_server_end_to_end() {
    if !have_curl() {
        return;
    }
    let (base, _) = playlist_server();
    let resolver: Arc<dyn StreamResolver> = Arc::new(PlaylistResolver::new(Arc::new(
        CurlPlaylistSource::default(),
    )));
    let dead = format!("{base}/lists/dead.mp3");
    let live = format!("{base}/live.mp3");

    let station = format!("{base}/listen.pls");
    let player = ScriptedPlayer::new(&[(&dead, &[FAILED]), (&live, &[RUNS])]);
    let mut h = harness(&station, player, Arc::clone(&resolver), policy(0));
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [dead.clone(), live.clone()]);
    assert_eq!(
        h.service.stream_candidates().unwrap().urls(),
        [dead.clone(), live.clone()]
    );

    let station = format!("{base}/listen");
    let player = ScriptedPlayer::new(&[(&station, &[FAILED]), (&live, &[RUNS])]);
    let mut h = harness(&station, player, resolver, policy(0));
    h.service.play_selected().unwrap();
    assert!(matches!(h.settle(), PlaybackState::Playing(_)));
    assert_eq!(h.plays(), [station, live]);
}

#[test]
fn the_default_deadline_is_ten_seconds() {
    assert_eq!(TIMEOUT, Duration::from_secs(10));
}

// ── properties ────────────────────────────────────────────────────────────────

mod properties {
    use super::*;
    use proptest::prelude::*;
    use radio_slate::application::playlist::entries::is_playable_stream_url;

    fn config() -> ProptestConfig {
        ProptestConfig {
            failure_persistence: None,
            cases: 64,
            ..ProptestConfig::default()
        }
    }

    const PLACES: [&str; 5] = [
        "https://pl.example/top.pls",
        "https://c.example/next.pls",
        "https://pl.example/dir/next.pls",
        "https://pl.example/top.m3u",
        "https://pl.example/dir/list.xspf",
    ];

    fn playlist_body() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                prop::sample::select(PLACES.to_vec()).prop_map(str::to_string),
                prop::sample::select(vec![
                    "[playlist]\n",
                    "File1=",
                    "File2=",
                    "#EXTM3U\n",
                    "#EXT-X-STREAM-INF:\n",
                    "<asx><ref href=\"",
                    "<playlist><trackList><location>",
                    "</location>",
                    "\"/>",
                    "\n",
                    "next.pls",
                    "../dir/next.pls",
                    "https://s.example/a.mp3",
                    "https://s.example/b",
                    "https://s.example/hls.m3u8",
                    "http://user:pw@s.example/x",
                    "file:///etc/passwd",
                ])
                .prop_map(str::to_string),
                "[ -~]{0,12}",
            ],
            0..24,
        )
        .prop_map(|parts| parts.concat())
    }

    fn response() -> impl Strategy<Value = Option<PlaylistResponse>> {
        prop_oneof![
            4 => (playlist_body(), prop::sample::select(PLACES.to_vec()))
                .prop_map(|(text, final_url)| Some(body(&text, final_url))),
            1 => Just(Some(PlaylistResponse::Media)),
            1 => Just(Some(PlaylistResponse::TooLarge)),
            1 => Just(None),
        ]
    }

    proptest! {
        #![proptest_config(config())]

        /// Whatever the network says, the resolution stays within its
        /// limits: at most five playable streams, at most six requests.
        #[test]
        fn resolution_over_any_network_stays_within_its_limits(
            answers in prop::collection::vec(response(), PLACES.len()),
            start in 0..PLACES.len(),
        ) {
            let routes = PLACES
                .iter()
                .zip(answers)
                .filter_map(|(url, answer)| answer.map(|answer| route(url, answer)));
            let network = FakeNetwork::new(routes);
            let source: Arc<dyn PlaylistSource> = network.clone();
            let resolver = PlaylistResolver::new(source).with_timeout(Duration::from_millis(500));
            let result = resolver.resolve_url(PLACES[start], &AtomicBool::new(false));
            if let PlaylistResolution::Streams(urls) = &result {
                prop_assert!((1..=MAX_ENTRIES).contains(&urls.len()), "{urls:?}");
                for url in urls {
                    prop_assert!(is_playable_stream_url(url), "{url}");
                }
            }
            let requests = network.requests();
            prop_assert!(requests.len() <= 1 + MAX_ENTRIES, "{requests:?}");
            let unique: std::collections::HashSet<_> = requests.iter().collect();
            prop_assert_eq!(unique.len(), requests.len(), "a playlist was fetched twice");
        }

        /// Whatever the entries do, the service keeps the shared rules:
        /// nothing falls over after an entry played, each pass through a list
        /// that played nothing costs one reconnect, reaching the station again
        /// returns what an outage cost, and playback ends.
        #[test]
        fn the_service_keeps_the_fall_over_rules(
            exits in prop::collection::vec(
                prop::collection::vec(
                    prop_oneof![3 => Just(FAILED), 1 => Just(PLAYED)],
                    12,
                ),
                1..4,
            ),
            max_reconnects in 0u32..3,
        ) {
            let urls: Vec<String> = (0..exits.len()).map(|n| format!("https://s.example/{n}.mp3")).collect();
            let script: Vec<(&str, &[Option<PlayerExit>])> = urls
                .iter()
                .zip(&exits)
                .map(|(url, exits)| (url.as_str(), exits.as_slice()))
                .collect();
            let player = ScriptedPlayer::new(&script);
            let resolver = ScriptedResolver::new(vec![PlaylistResolution::Streams(urls.clone())]);
            let mut h = harness(TOP, player, resolver, policy(max_reconnects));
            h.service.play_selected().unwrap();
            prop_assert_eq!(h.settle(), PlaybackState::Stopped);

            let plays = h.plays();
            let mut taken = vec![0usize; urls.len()];
            let mut played: Option<&str> = None;
            let mut reconnects = 0u32;
            // Those that could not reach the entry since it last played.
            let mut unreached = 0u32;
            let mut previous: Option<usize> = None;
            for url in &plays {
                let index = urls.iter().position(|u| u == url).unwrap();
                if let Some(played) = played {
                    prop_assert_eq!(url.as_str(), played, "fell over after an entry played");
                    reconnects += 1;
                } else if let Some(previous) = previous
                    && index != previous + 1
                {
                    // Back to the top: a reconnect, which starts the list again.
                    prop_assert_eq!(index, 0);
                    prop_assert_eq!(previous, urls.len() - 1);
                    reconnects += 1;
                }
                if exits[index][taken[index]] == PLAYED {
                    played = Some(url.as_str());
                    reconnects -= unreached;
                    unreached = 0;
                } else if played.is_some() {
                    unreached += 1;
                }
                taken[index] += 1;
                previous = Some(index);
            }
            // Playback stops only once the whole budget is spent.
            prop_assert_eq!(reconnects, max_reconnects, "{:?}", plays);
        }
    }
}
