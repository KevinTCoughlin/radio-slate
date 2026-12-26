#![allow(
    clippy::unwrap_used,
    reason = "integration tests use unwrap to turn setup failures into test panics"
)]

//! The mpv on this computer plays every format that radio stations use, in
//! full. A build without all of HE-AAC reports no error: it plays the lower
//! half of the sound, or one channel, so the sound itself is checked.
//!
//! These need a real mpv 0.32 or newer, so they are ignored by default:
//!
//! ```sh
//! cargo test --test audio_formats -- --ignored
//! ```
//!
//! Each test runs [`driver`] in a process of its own, where mpv writes to a
//! file instead of a sound device. The stream comes from this computer.
//! `fixtures/audio/README.md` says what the recordings are.

use std::{
    env, fs,
    io::{BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use radio_slate::{
    application::AudioPlayback as _, domain::Station, infrastructure::HttpAudioPlayer,
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audio");
const DRIVER_URL: &str = "AUDIO_FORMATS_URL";

#[test]
#[ignore = "needs a real mpv"]
fn mp3() {
    plays_in_full("mp3.mp3", "audio/mpeg", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn aac_lc() {
    plays_in_full("aac-lc.aac", "audio/aac", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn he_aac_v1() {
    plays_in_full("he-aac-v1.aac", "audio/aacp", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn he_aac_v2() {
    plays_in_full("he-aac-v2.aac", "audio/aacp", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn vorbis() {
    plays_in_full("vorbis.ogg", "application/ogg", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn opus() {
    plays_in_full("opus.opus", "audio/ogg", 48_000);
}

#[test]
#[ignore = "needs a real mpv"]
fn flac() {
    plays_in_full("flac.flac", "audio/flac", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn ogg_flac() {
    plays_in_full("flac.ogg", "application/ogg", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn hls_aac_lc() {
    plays_in_full("hls-aac-lc.m3u8", "application/vnd.apple.mpegurl", 44_100);
}

#[test]
#[ignore = "needs a real mpv"]
fn hls_he_aac() {
    plays_in_full(
        "hls-he-aac-v1.m3u8",
        "application/vnd.apple.mpegurl",
        44_100,
    );
}

/// Play the fixture `name` as a station and check what came out.
fn plays_in_full(name: &str, content_type: &'static str, rate: u32) {
    let root = tempfile::tempdir().unwrap();
    let recording = root.path().join("sound.wav");
    fs::write(
        root.path().join("mpv.conf"),
        format!(
            "ao=pcm\nao-pcm-file={}\naudio-format=s16\n",
            recording.display()
        ),
    )
    .unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "--nocapture", "driver"])
        .env("MPV_HOME", root.path())
        .env(DRIVER_URL, format!("{}/{name}", serve(content_type)))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{name}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let sound = Sound::read(&recording);
    assert_eq!(sound.rate, rate, "{name}: sample rate");
    assert_eq!(sound.channels.len(), 2, "{name}: channels");
    let [left, right] = [0, 1].map(|channel| sound.loudness(channel));
    // The right channel was recorded at a quarter of the left.
    assert!(
        left > 0.01 && (0.1..0.5).contains(&(right / left)),
        "{name}: left {left}, right {right}"
    );
    let treble = sound.band(12_000..15_000) / sound.band(2_000..5_000);
    println!(
        "{name}: {rate} Hz, right/left {:.3}, treble {treble:.3}",
        right / left
    );
    assert!(treble > 0.1, "{name}: the treble is missing ({treble})");
}

/// Plays [`DRIVER_URL`] to its end, as the apps do.
#[test]
#[ignore = "subprocess of the tests above"]
fn driver() {
    let Ok(url) = env::var(DRIVER_URL) else {
        return;
    };
    let player = HttpAudioPlayer::new();
    player
        .play_station(&Station::new("Test", &url, "test").unwrap())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while player.is_active() {
        assert!(Instant::now() < deadline, "mpv did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        player.playback_started(),
        Some(true),
        "nothing played: {:?}",
        player.last_exit()
    );
}

/// Serves the fixtures and returns the address. HLS segments go out with the
/// playlist's type, which players ignore.
fn serve(content_type: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            // A player may hang up early, which is not an error here.
            std::thread::spawn(move || answer(&connection, content_type));
        }
    });
    address
}

fn answer(connection: &TcpStream, content_type: &str) -> std::io::Result<()> {
    let mut request = String::new();
    let mut reader = BufReader::new(connection);
    reader.read_line(&mut request)?;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        header.clear();
    }
    let name = request.split(['/', ' ']).nth(2).unwrap_or_default();
    let body = fs::read(Path::new(FIXTURES).join(name))?;
    let mut out = connection;
    write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    out.write_all(&body)
}

/// A 16-bit WAV file, as mpv writes it.
struct Sound {
    rate: u32,
    channels: Vec<Vec<f64>>,
}

impl Sound {
    fn read(path: &Path) -> Self {
        let bytes = fs::read(path).unwrap();
        let chunk = |id: &[u8]| {
            let at = bytes.windows(4).position(|part| part == id).unwrap();
            &bytes[at + 8..]
        };
        let format = chunk(b"fmt ");
        let count = usize::from(u16::from_le_bytes([format[2], format[3]]));
        let rate = u32::from_le_bytes([format[4], format[5], format[6], format[7]]);
        let samples: Vec<f64> = chunk(b"data")
            .as_chunks()
            .0
            .iter()
            .map(|pair| f64::from(i16::from_le_bytes(*pair)) / 32_768.0)
            .collect();
        let channels = (0..count)
            .map(|channel| {
                samples
                    .iter()
                    .skip(channel)
                    .step_by(count)
                    .copied()
                    .collect()
            })
            .collect();
        Self { rate, channels }
    }

    /// Root mean square.
    fn loudness(&self, channel: usize) -> f64 {
        let samples = &self.channels[channel];
        (samples.iter().map(|sample| sample * sample).sum::<f64>() / samples.len() as f64).sqrt()
    }

    /// How much of the left channel is within `hertz`, by Goertzel's
    /// algorithm at every 250 Hz.
    fn band(&self, hertz: std::ops::Range<u32>) -> f64 {
        const BLOCK: usize = 1024;
        let mut power = 0.0;
        for frequency in hertz.step_by(250) {
            let turn = std::f64::consts::TAU * f64::from(frequency) / f64::from(self.rate);
            let factor = 2.0 * turn.cos();
            for block in self.channels[0].as_chunks::<BLOCK>().0 {
                let (mut last, mut before) = (0.0, 0.0);
                for (index, sample) in block.iter().enumerate() {
                    // A Hann window, so loud bass does not leak into the treble.
                    let phase = std::f64::consts::TAU * index as f64 / BLOCK as f64;
                    let next = sample * (0.5 - 0.5 * phase.cos()) + factor * last - before;
                    (last, before) = (next, last);
                }
                power += last * last + before * before - factor * last * before;
            }
        }
        power.sqrt()
    }
}
